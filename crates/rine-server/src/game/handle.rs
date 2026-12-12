//! Serverbound play packet dispatch (docs/spec/03 section 5).

use super::Game;
use crate::out;
use rine_protocol::ids::play::*;
use rine_protocol::text::Text;
use rine_protocol::{ProtoError, Reader};
use std::time::Instant;

const MAX_PACKETS_PER_TICK: usize = 400;

/// `ServerGamePacketListenerImpl.handleEditBook` (`updateBookContents` / `signBook`).
pub fn handle_edit_book(g: &mut Game, slot: usize, inv_index: i32, pages: &[String], title: Option<&str>) {
    let inv_slot = if (0..9).contains(&inv_index) {
        36 + inv_index as usize
    } else if inv_index == 40 {
        45
    } else {
        return;
    };
    let (author, current) = match g.player(slot) {
        Some(p) => (p.name.clone(), p.inv.slots[inv_slot].clone()),
        None => return,
    };
    let updated = match title {
        Some(t) => super::blocks::lectern::sign_writable_book(&current, t, &author, pages),
        None => super::blocks::lectern::update_writable_book(&current, pages),
    };
    let Some(next) = updated else { return };
    if let Some(p) = g.player(slot) {
        p.inv.slots[inv_slot] = next.clone();
        let sid = p.inv.state_id;
        p.send(out::container_slot(0, sid, inv_slot as i16, &next));
    }
    super::track::equipment_changed(g, slot);
}

pub fn process_inbound(g: &mut Game, slot: usize) {
    let intercept = g.plugins.as_ref().is_some_and(|h| h.wants_inbound_packets());
    for _ in 0..MAX_PACKETS_PER_TICK {
        let Some(p) = g.player(slot) else { return };
        if p.kick.is_some() {
            return;
        }
        if let Some(pk) = p.pop_injected_inbound() {
            if let Err(e) = handle(g, slot, &pk) {
                if let Some(p) = g.player(slot) {
                    tracing::debug!("{}: bad plugin-injected packet: {e}", p.name);
                }
            }
            if g.player(slot).is_some_and(|p| p.kick.is_some()) {
                return;
            }
            continue;
        }
        let Ok(pk) = p.inbound.try_recv() else { return };
        let res = if intercept {
            let verdict = g.players.get(slot).and_then(|o| o.as_ref()).map_or(
                rine_plugin::PacketInterceptResult::Allow,
                |p| super::plugins::intercept_inbound(g.plugins.as_ref(), &p.name, &pk),
            );
            match verdict {
                rine_plugin::PacketInterceptResult::Allow => handle(g, slot, &pk),
                rine_plugin::PacketInterceptResult::Cancel => Ok(()),
                rine_plugin::PacketInterceptResult::Replace(modified) => handle(g, slot, &modified),
            }
        } else {
            handle(g, slot, &pk)
        };
        if let Err(e) = res {
            if let Some(p) = g.player(slot) {
                tracing::debug!("{}: bad packet: {e}", p.name);
                p.kick = Some(format!("Ошибка протокола: {e}"));
            }
            return;
        }
        if g.player(slot).is_some_and(|p| p.kick.is_some()) {
            return;
        }
    }
}

fn handle(g: &mut Game, slot: usize, data: &[u8]) -> Result<(), ProtoError> {
    let mut r = Reader::new(data);
    let id = r.varint()?;
    match id {
        S_ACCEPT_TELEPORTATION => {
            let tid = r.varint()?;
            let Some(p) = g.player(slot) else { return Ok(()) };
            if tid == p.tp_id {
                p.tp_pending = false;
            }
        }
        S_KEEP_ALIVE => {
            let kid = r.i64()?;
            let ok = {
                let Some(p) = g.player(slot) else { return Ok(()) };
                let matched = p.keep_alive.on_response(kid, Instant::now());
                if matched {
                    p.ping_ms = p.keep_alive.latency_ms();
                }
                matched
            };
            if !ok {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("disconnect.timeout"));
            }
        }
        S_MOVE_PLAYER_POS => {
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let f = r.u8()?;
            on_move(g, slot, Some((x, y, z)), None, f & 1 != 0, f & 2 != 0);
        }
        S_MOVE_PLAYER_POS_ROT => {
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let (yaw, pitch) = (r.f32()?, r.f32()?);
            let f = r.u8()?;
            on_move(g, slot, Some((x, y, z)), Some((yaw, pitch)), f & 1 != 0, f & 2 != 0);
        }
        S_MOVE_PLAYER_ROT => {
            let (yaw, pitch) = (r.f32()?, r.f32()?);
            let f = r.u8()?;
            on_move(g, slot, None, Some((yaw, pitch)), f & 1 != 0, f & 2 != 0);
        }
        S_MOVE_PLAYER_STATUS_ONLY => {
            let f = r.u8()?;
            on_move(g, slot, None, None, f & 1 != 0, f & 2 != 0);
        }
        S_CHUNK_BATCH_RECEIVED => {
            let d = r.f32()?;
            let Some(p) = g.player(slot) else { return Ok(()) };
            p.unacked = p.unacked.saturating_sub(1);
            p.desired = if d.is_nan() { 0.01 } else { d.clamp(0.01, 64.0) };
            p.max_unacked = 10;
            if p.unacked == 0 {
                p.quota = 1.0;
            }
        }
        S_CHAT => {
            let parsed = crate::net::play_session::ParsedChatPacket::read(&mut r)?;
            if crate::net::play_session::has_illegal_chat_chars(&parsed.message) {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("multiplayer.disconnect.illegal_characters"));
                return Ok(());
            }
            let enforce_secure = g.shared.config.online_mode && g.shared.config.enforce_secure_profile;
            let Some((unpacked, spam_exceeded, chat_hidden)) = (|| {
                let p_name = g.players.get(slot)?.as_ref()?.name.clone();
                let is_op = g.op_level_of(&p_name) > 0;
                let p = g.player(slot)?;
                p.last_action = Instant::now();
                let res = p.net_session.unpack_and_validate_chat(p.uuid, &parsed, enforce_secure);
                let spam = !matches!(res, Err(e) if e.should_disconnect()) && p.net_session.check_chat_spam(is_op);
                Some((res, spam, p.info.chat_mode == 2))
            })() else {
                return Ok(());
            };
            let mut verified = match unpacked {
                Ok(v) => v,
                Err(err) if err.should_disconnect() => {
                    super::cmd::commands::players::disconnect(g, slot, &Text::key(err.translation_key()));
                    return Ok(());
                }
                Err(err) => {
                    if spam_exceeded {
                        super::cmd::commands::players::disconnect(g, slot, &Text::key("disconnect.spam"));
                        return Ok(());
                    }
                    if let Some(p) = g.player(slot) {
                        p.send(out::system_chat(&Text::key(err.translation_key()).color("red"), false));
                    }
                    return Ok(());
                }
            };
            if spam_exceeded {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("disconnect.spam"));
                return Ok(());
            }
            if chat_hidden {
                if let Some(p) = g.player(slot) {
                    p.send(out::system_chat(&Text::key("chat.disabled.options").color("red"), false));
                }
                return Ok(());
            }
            let clean: String = verified.body.content.chars().filter(|c| !c.is_control() && *c != '§').collect();
            if clean.is_empty() {
                return Ok(());
            }
            let sender_name = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.name.clone()).unwrap_or_default();
            if super::plugins::check(g.plugins.as_ref(), rine_plugin::SyncKind::Chat, rine_plugin::Event::Chat { name: sender_name.clone(), message: clean.clone() }) {
                return Ok(());
            }
            if let Some(tf) = g.net.as_ref().and_then(|n| n.text_filter()) {
                let ft = tf.filter_message(&verified.body.content);
                verified.filter_mask = ft.mask().clone();
            }
            tracing::info!("<{sender_name}> {clean}");
            let display_name = super::cmd::feedback::player_display_name(g, slot);
            let idx = g.global_chat_index;
            g.global_chat_index = g.global_chat_index.wrapping_add(1);
            for o in g.players.iter_mut().flatten() {
                if o.info.chat_mode == 0 {
                    let pkt = o.net_session.format_player_chat_for_viewer(idx, &verified, o.info.text_filtering, &display_name);
                    o.send(pkt);
                }
            }
        }
        S_CHAT_COMMAND => {
            let cmd = r.string(32767)?;
            if crate::net::play_session::has_illegal_chat_chars(cmd) {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("multiplayer.disconnect.illegal_characters"));
                return Ok(());
            }
            let spam_exceeded = (|| {
                let p_name = g.players.get(slot)?.as_ref()?.name.clone();
                let is_op = g.op_level_of(&p_name) > 0;
                let p = g.player(slot)?;
                p.last_action = Instant::now();
                Some(p.net_session.check_cmd_spam(is_op))
            })()
            .unwrap_or(false);
            if spam_exceeded {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("disconnect.spam"));
                return Ok(());
            }
            super::cmd::player_command(g, slot, cmd);
        }
        S_CHAT_COMMAND_SIGNED => {
            let parsed = crate::net::play_session::ParsedSignedCommand::read(&mut r)?;
            if crate::net::play_session::has_illegal_chat_chars(&parsed.command) {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("multiplayer.disconnect.illegal_characters"));
                return Ok(());
            }
            let enforce_secure = g.shared.config.online_mode && g.shared.config.enforce_secure_profile;
            let expected_refs: Vec<(&str, &str)> = parsed
                .argument_signatures
                .iter()
                .map(|(k, _)| (k.as_str(), parsed.command.as_str()))
                .collect();
            let Some((validation_err, spam_exceeded)) = (|| {
                let p_name = g.players.get(slot)?.as_ref()?.name.clone();
                let is_op = g.op_level_of(&p_name) > 0;
                let p = g.player(slot)?;
                p.last_action = Instant::now();
                let val_err = p
                    .net_session
                    .verify_signed_command_arguments(p.uuid, &parsed, &expected_refs, enforce_secure)
                    .err();
                let spam = !matches!(val_err, Some(e) if e.should_disconnect()) && p.net_session.check_cmd_spam(is_op);
                Some((val_err, spam))
            })() else {
                return Ok(());
            };
            if let Some(err) = validation_err {
                if err.should_disconnect() {
                    super::cmd::commands::players::disconnect(g, slot, &Text::key(err.translation_key()));
                    return Ok(());
                }
                if let Some(p) = g.player(slot) {
                    p.send(out::system_chat(&Text::key(err.translation_key()).color("red"), false));
                }
                return Ok(());
            }
            if spam_exceeded {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("disconnect.spam"));
                return Ok(());
            }
            super::cmd::player_command(g, slot, &parsed.command);
        }
        S_CHAT_ACK => {
            let offset = r.varint()?;
            let err = g
                .player(slot)
                .and_then(|p| p.net_session.on_chat_ack(offset).err());
            if err.is_some() {
                super::cmd::commands::players::disconnect(
                    g,
                    slot,
                    &Text::key("multiplayer.disconnect.chat_validation_failed"),
                );
            }
        }
        S_CHAT_SESSION_UPDATE => {
            let data = crate::net::play_session::RemoteChatSessionData::read(&mut r)?;
            let online = g.shared.config.online_mode;
            let enforce = g.shared.config.enforce_secure_profile;
            let res = g.player(slot).map(|p| {
                let uuid = p.uuid;
                match p.net_session.on_chat_session_update_online(uuid, data, online, enforce) {
                    Ok(()) => Ok(p.net_session.chat_session_info().map(|s| {
                        out::frame(out::info_initialize_chat(
                            uuid,
                            s.session_id,
                            s.expires_at,
                            s.pub_key_der,
                            s.key_sig,
                        ))
                    })),
                    Err(key) => Err(key),
                }
            });
            match res {
                Some(Ok(Some(init_frame))) => {
                    for o in g.players.iter_mut().flatten() {
                        o.out.push(init_frame.clone());
                    }
                }
                Some(Err(key)) => {
                    super::cmd::commands::players::disconnect(g, slot, &Text::key(key));
                }
                _ => {}
            }
        }
        55 => {
            // set_command_block
            let pos = r.block_pos()?;
            let cmd = r.string(32767)?;
            let mode = r.varint()?;
            let flags = r.u8()?;
            super::cmd::cmdblock::handle_set(g, slot, pos, cmd, mode, flags);
        }
        S_SET_STRUCTURE_BLOCK => {
            let pos = r.block_pos()?;
            let update_type = r.varint()?;
            let mode = r.varint()?;
            let name = r.string(32767)?.to_string();
            let ox = (r.i8()? as i32).clamp(-48, 48);
            let oy = (r.i8()? as i32).clamp(-48, 48);
            let oz = (r.i8()? as i32).clamp(-48, 48);
            let sx = (r.i8()? as i32).clamp(0, 48);
            let sy = (r.i8()? as i32).clamp(0, 48);
            let sz = (r.i8()? as i32).clamp(0, 48);
            let mirror = rine_worldgen::structure::geom::Mirror::from_u8(r.varint()? as u8);
            let rotation = rine_worldgen::structure::geom::Rotation::from_u8(r.varint()? as u8);
            let data = r.string(128)?.to_string();
            let integrity = r.f32()?.clamp(0.0, 1.0);
            let seed = r.varlong()?;
            let flags = r.u8()?;
            super::structures::handle_set_structure_block(
                g,
                slot,
                super::structures::SetStructureBlock {
                    pos,
                    update_type,
                    mode,
                    name,
                    offset: (ox, oy, oz),
                    size: (sx, sy, sz),
                    mirror,
                    rotation,
                    data,
                    integrity,
                    seed,
                    ignore_entities: (flags & 1) != 0,
                    show_air: (flags & 2) != 0,
                    show_bounding_box: (flags & 4) != 0,
                    strict: (flags & 8) != 0,
                },
            );
        }
        S_SET_JIGSAW_BLOCK => {
            let pos = r.block_pos()?;
            let name = r.string(32767)?.to_string();
            let target = r.string(32767)?.to_string();
            let pool = r.string(32767)?.to_string();
            let final_state = r.string(32767)?.to_string();
            let joint = r.string(32767)?.to_string();
            let selection_priority = r.varint()?;
            let placement_priority = r.varint()?;
            super::structures::handle_set_jigsaw_block(
                g,
                slot,
                pos,
                name,
                target,
                pool,
                final_state,
                joint,
                selection_priority,
                placement_priority,
            );
        }
        S_JIGSAW_GENERATE => {
            let pos = r.block_pos()?;
            let levels = r.varint()?;
            let keep_jigsaws = r.bool()?;
            super::structures::handle_jigsaw_generate(g, slot, pos, levels, keep_jigsaws);
        }
        S_PLAYER_ACTION => {
            let action = r.varint()?;
            let pos = r.block_pos()?;
            let dir = r.u8()?;
            let seq = r.varint()?;
            if matches!(action, 0 | 2) {
                if let Some((dim, protected)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
                    let sp = rine_protocol::BlockPos::new(g.spawn[0].floor() as i32, g.spawn[1].floor() as i32, g.spawn[2].floor() as i32);
                    (p.dim, crate::net::services::lifecycle::is_under_spawn_protection(p.dim == rine_world::DimensionId::Overworld, !g.ops.is_empty(), g.op_level_of(&p.name) > 0, g.shared.config.spawn_protection, sp, pos))
                }) {
                    if protected {
                        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
                        if let Some(p) = g.player(slot) { p.send(out::block_update(pos, st)); p.ack_seq = p.ack_seq.max(seq); }
                        return Ok(());
                    }
                }
            }
            super::interact::player_action(g, slot, action, pos, dir, seq);
        }
        S_USE_ITEM_ON => {
            let hand = r.varint()?;
            let pos = r.block_pos()?;
            let face = r.varint()?;
            let (cx, cy, cz) = (r.f32()?, r.f32()?, r.f32()?);
            let inside = r.bool()?;
            let world_border_hit = r.bool()?;
            let seq = r.varint()?;
            if world_border_hit {
                // Vanilla `ServerGamePacketListenerImpl.handleUseItemOn`: if client hit the world border,
                // verify authoritative server border bounds and resync block state when outside.
                if let Some((dim, outside)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
                    (p.dim, !super::blocks::dig::within_world_border_in(g, p.dim, pos))
                }) {
                    if outside {
                        let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
                        if let Some(p) = g.player(slot) { p.send(out::block_update(pos, st)); p.ack_seq = p.ack_seq.max(seq); }
                        return Ok(());
                    }
                }
            }
            let _ = inside;
            if let Some((dim, protected)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
                let sp = rine_protocol::BlockPos::new(g.spawn[0].floor() as i32, g.spawn[1].floor() as i32, g.spawn[2].floor() as i32);
                (p.dim, crate::net::services::lifecycle::is_under_spawn_protection(p.dim == rine_world::DimensionId::Overworld, !g.ops.is_empty(), g.op_level_of(&p.name) > 0, g.shared.config.spawn_protection, sp, pos))
            }) {
                if protected {
                    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
                    if let Some(p) = g.player(slot) { p.send(out::block_update(pos, st)); p.ack_seq = p.ack_seq.max(seq); }
                    return Ok(());
                }
            }
            super::interact::use_item_on(g, slot, hand, pos, face as u8, (cx, cy, cz), seq);
        }
        S_USE_ITEM => {
            let hand = r.varint()?;
            let seq = r.varint()?;
            let (yaw, pitch) = (r.f32()?, r.f32()?);
            if yaw.is_finite() && pitch.is_finite() {
                if let Some(p) = g.player(slot) {
                    p.yaw = yaw;
                    p.pitch = pitch;
                }
            }
            super::survival::use_item(g, slot, hand, seq);
        }
        S_SIGN_UPDATE => {
            // ServerboundSignUpdatePacket: pos, four lines, SignTextSlot id
            let pos = r.block_pos()?;
            let mut lines = Vec::with_capacity(4);
            for _ in 0..4 {
                lines.push(r.string(384)?.to_string());
            }
            if lines.len() == 4 {
                if let Some(tf) = g.net.as_ref().and_then(|n| n.text_filter()) {
                    let arr: [String; 4] = [lines[0].clone(), lines[1].clone(), lines[2].clone(), lines[3].clone()];
                    let filtered = tf.filter_sign_lines(&arr);
                    for (dst, f) in lines.iter_mut().zip(filtered.iter()) {
                        *dst = f.for_viewer(true).unwrap_or_default();
                    }
                }
            }
            let side = r.varint()?;
            super::blocks::signs::handle_update(g, slot, pos, lines, side);
        }
        S_EDIT_BOOK => {
            // `ServerboundEditBookPacket`: slot, pages (max 100 x 1024), optional title (max 32)
            let book_slot = r.varint()?;
            let n_pages = r.varint()?;
            if !(0..=super::blocks::lectern::MAX_EDIT_PAGES as i32).contains(&n_pages) {
                return Err(ProtoError::Invalid("edit_book pages"));
            }
            let mut pages = Vec::with_capacity(n_pages as usize);
            for _ in 0..n_pages {
                pages.push(r.string(super::blocks::lectern::MAX_PAGE_EDIT_LENGTH)?.to_string());
            }
            let mut title = if r.bool()? {
                Some(r.string(super::blocks::lectern::MAX_TITLE_LENGTH)?.to_string())
            } else {
                None
            };
            if let Some(tf) = g.net.as_ref().and_then(|n| n.text_filter()) {
                pages = tf.filter_book_pages(&pages).into_iter().map(|f| f.for_viewer(true).unwrap_or_default()).collect();
                if let Some(ref mut t) = title {
                    *t = tf.filter_item_name(t).for_viewer(true).unwrap_or_default();
                }
            }
            handle_edit_book(g, slot, book_slot, &pages, title.as_deref());
        }
        S_SET_CARRIED_ITEM => {
            let s = r.i16()?;
            if (0..9).contains(&s) {
                let Some(p) = g.player(slot) else { return Ok(()) };
                p.held = s as u8;
                super::track::equipment_changed(g, slot);
            }
        }
        S_SET_CREATIVE_MODE_SLOT => {
            let s = r.i16()?;
            let count = r.varint()?;
            let Some(p) = g.player(slot) else { return Ok(()) };
            if p.gamemode != 1 {
                return Ok(());
            }
            let stack = if count > 0 {
                let item = r.varint()? as u32;
                // component patch (delimited)
                super::durability::read_creative_stack(&mut r, item, count)?
            } else {
                crate::stack::Stack::EMPTY
            };
            if (0..46).contains(&s) {
                p.inv.slots[s as usize] = stack;
                super::track::equipment_changed(g, slot);
                g.check_inventory_advancements(slot);
            } else if s == -1 && !stack.is_empty() {
                super::entity::drop_from_player(g, slot, stack, true);
            }
        }
        S_COMMAND_SUGGESTION => {
            let tx_id = r.varint()?;
            let command = r.string(32500)?;
            let res = super::cmd::suggest_bridge::complete(g, slot, command);
            if let Some(p) = g.player(slot) {
                p.send(out::command_suggestions(tx_id, res.start, res.length, &res.matches));
            }
        }
        S_CONTAINER_BUTTON_CLICK => {
            let window = r.varint()?;
            let button_id = r.varint()?;
            if super::containers::click_lectern_button(g, slot, window, button_id) {
                return Ok(());
            }
            if super::containers::click_enchanting_button(g, slot, window, button_id) {
                return Ok(());
            }
            if super::containers::click_loom_button(g, slot, window, button_id) {
                return Ok(());
            }
            let res = g
                .players
                .get(slot)
                .and_then(|o| o.as_ref())
                .and_then(|p| super::containers::apply_button_click(slot, window, button_id, &p.inv));
            if let Some((win_id, sel, state_id, slots)) = res {
                if let Some(p) = g.player(slot) {
                    let data_pk = rine_protocol::frame::packet(C_CONTAINER_SET_DATA, |b| {
                        use rine_protocol::Writer;
                        b.w_varint(win_id);
                        b.w_i16(0);
                        b.w_i16(sel.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
                    });
                    p.send(data_pk);
                    let content = out::container_content(win_id, state_id, &slots, &p.inv.cursor);
                    p.send(content);
                }
            }
        }
        S_CONTAINER_CLICK => {
            super::containers::click(g, slot, &mut r)?;
        }
        S_CONTAINER_CLOSE => {
            let w = r.varint()?;
            super::containers::close(g, slot, w);
        }
        S_CONTAINER_SLOT_STATE_CHANGED => {
            let slot_id = r.varint()?;
            let container_id = r.varint()?;
            let new_state = r.bool()?;
            super::containers::set_crafter_slot_state(g, slot, container_id, slot_id, new_state);
        }
        S_BUNDLE_ITEM_SELECTED => {
            let slot_id = r.varint()?;
            let selected_idx = r.varint()?;
            if selected_idx < -1 {
                return Err(ProtoError::Invalid("invalid selectedItemIndex"));
            }
            super::containers::select_bundle_item(g, slot, slot_id, selected_idx);
        }
        S_SELECT_TRADE => {
            let item = r.varint()?;
            super::containers::select_trade(g, slot, item);
        }
        S_RENAME_ITEM => {
            let name = r.string(32767)?;
            let filtered = g
                .net
                .as_ref()
                .and_then(|n| n.text_filter())
                .map(|tf| tf.filter_item_name(name).for_viewer(true).unwrap_or_default());
            super::containers::rename_item(g, slot, filtered.as_deref().unwrap_or(name));
        }
        S_SET_BEACON => {
            let primary = if r.bool()? { Some(r.varint()?) } else { None };
            let secondary = if r.bool()? { Some(r.varint()?) } else { None };
            super::containers::set_beacon(g, slot, primary, secondary);
        }
        S_PUNCH => {
            let Some(p) = g.player(slot) else { return Ok(()) };
            // Vanilla `ServerGamePacketListenerImpl.handleAnimate` (`ServerGamePacketListenerImpl.java:2759`)
            p.attack_ticks = 0;
            let eid = p.eid;
            let f = out::frame_swing(eid, 0);
            super::track::send_to_trackers(g, eid, &f);
        }
        S_ATTACK => {
            let target = r.varint()?;
            if !super::actions::attack_vehicle(g, slot, target) {
                super::interact::attack(g, slot, target);
            }
        }
        S_INTERACT => {
            let target = r.varint()?;
            let hand = r.varint()?;
            let location = out::read_lpvec3(&mut r)?;
            let secondary = r.bool()?;
            // Vanilla `ServerGamePacketListenerImpl.handleInteract`: update shift state before entity dispatch.
            if let Some(p) = g.player(slot) {
                p.last_action = Instant::now();
                p.sneaking = secondary;
            }
            g.interact_entity(slot, target, hand, location);
        }
        S_PLAYER_COMMAND => {
            let _eid = r.varint()?;
            let action = r.varint()?;
            let data = r.varint()?;
            if action == super::sleep::ACTION_STOP_SLEEPING {
                super::sleep::leave_bed(g, slot);
                return Ok(());
            }
            if action == 5 {
                let peid = g.player(slot).map(|p| {
                    p.net_session.on_open_mount_inventory();
                    p.eid
                });
                if let Some(peid) = peid {
                    if let Some(mount_eid) = super::survival::anticheat::vehicle_of_eid(g, peid) {
                        let mount_spec = g.entities.get(mount_eid).and_then(|e| {
                            let name = rine_data::get().entities.get(e.ty as u32)?.name.as_str();
                            let short = name.strip_prefix("minecraft:").unwrap_or(name);
                            let (cols, kind) = match short {
                                "horse" | "skeleton_horse" | "zombie_horse" | "camel" | "camel_husk" => (0u8, super::containers::MountInvKind::Horse),
                                "donkey" | "mule" => (5u8, super::containers::MountInvKind::Horse),
                                "llama" | "trader_llama" => (3u8, super::containers::MountInvKind::Llama),
                                "nautilus" | "zombie_nautilus" => (0u8, super::containers::MountInvKind::Nautilus),
                                _ => return None,
                            };
                            Some((cols, kind))
                        });
                        if let Some((cols, kind)) = mount_spec {
                            let _ = super::containers::open_mount_inventory(g, slot, mount_eid, cols, kind);
                        }
                    }
                }
                return Ok(());
            }
            let Some((eid, food, may_fly, dead)) = g
                .players
                .get(slot)
                .and_then(|o| o.as_ref())
                .map(|p| (p.eid, p.food, p.effective_abilities().1, p.dead))
            else {
                return Ok(());
            };
            let has_blindness = g
                .cs
                .effect
                .active_effects(eid)
                .iter()
                .any(|e| e.id == "minecraft:blindness" || e.id == "blindness");
            let can_sprint = !dead && (food > 6 || may_fly) && !has_blindness;
            let Some(p) = g.player(slot) else { return Ok(()) };
            let before = (p.sprinting, p.fall_flying);
            match action {
                1 => {
                    if can_sprint {
                        p.sprinting = true;
                    } else if p.sprinting {
                        p.sprinting = false;
                    }
                }
                2 => p.sprinting = false,
                3 => p.net_session.on_riding_jump_start(data),
                4 => p.net_session.on_riding_jump_stop(),
                5 => {}
                6 => {
                    // `ServerboundPlayerCommandPacket.Action.START_FALL_FLYING`
                    if !p.on_ground && !p.flying && !p.dead && !p.fall_flying && crate::item_use::can_elytra_glide(&p.inv.slots[crate::item_use::SLOT_CHEST]) {
                        p.fall_flying = true;
                        p.fall_flying_ticks = 0;
                    }
                }
                _ => {}
            }
            let after = (p.sprinting, p.fall_flying);
            if after != before {
                p.pose = p.desired_pose();
                super::track::flags_changed(g, slot);
            }
            if after.0 != before.0 {
                super::cmd::commands::effect::set_sprinting_mod(g, slot, after.0);
            }
        }
        S_PICK_ITEM_FROM_BLOCK => {
            let pos = r.block_pos()?;
            let inc = r.bool()?;
            super::actions::pick_block(g, slot, pos, inc);
        }
        S_PICK_ITEM_FROM_ENTITY => {
            let eid = r.varint()?;
            let inc = r.bool()?;
            super::actions::pick_entity(g, slot, eid, inc);
        }
        S_CHANGE_GAME_MODE => {
            let mode = r.varint()?;
            super::actions::change_game_mode(g, slot, mode);
        }
        S_SEEN_ADVANCEMENTS => {
            let action = r.varint()?;
            if action == 0 {
                let tab = r.string(32767)?.to_string();
                if let Some(p) = g.player(slot) {
                    if let Some(pkt) = p.advancements.set_selected_tab(Some(&tab)) {
                        p.send(pkt);
                    }
                }
            } else if action == 1 {
                if let Some(p) = g.player(slot) {
                    let _ = p.advancements.set_selected_tab(None);
                }
            }
        }
        S_PLAYER_INPUT => {
            let flags = r.u8()?;
            let prev_sneak = g.player(slot).map(|p| p.sneaking);
            if let Some(p) = g.player(slot) {
                let _ = p.net_session.on_player_input(flags);
            }
            super::survival::anticheat::handle_player_input(g, slot, flags);
            if g.plugins.is_some() {
                if let Some(prev) = prev_sneak {
                    if let Some((pname, now_sneak)) = g.player(slot).map(|p| (p.name.clone(), p.sneaking)) {
                        if prev != now_sneak {
                            let _ = super::plugins::emit_player_toggle_sneak(g.plugins.as_ref(), &pname, now_sneak);
                        }
                    }
                }
            }
        }
        S_MOVE_VEHICLE => {
            // `ServerboundMoveVehiclePacket`: `PositionAndRotation` (3*f64 + 2*f32) + `on_ground: bool`
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let (yaw, pitch) = (r.f32()?, r.f32()?);
            let _on_ground = r.bool()?;
            if !(x.is_finite() && y.is_finite() && z.is_finite() && yaw.is_finite() && pitch.is_finite())
                || x.abs() > 3.0e7
                || z.abs() > 3.0e7
            {
                super::cmd::commands::players::disconnect(
                    g,
                    slot,
                    &Text::key("multiplayer.disconnect.invalid_vehicle_movement"),
                );
                return Ok(());
            }
            // Vanilla `ServerGamePacketListenerImpl.handleMoveVehicle`: ignored when not riding a vehicle.
            let _ = super::survival::anticheat::validate_and_move_vehicle(g, slot, [x, y, z], yaw, pitch);
        }
        S_PADDLE_BOAT => {
            let left = r.bool()?;
            let right = r.bool()?;
            if let Some(p) = g.player(slot) {
                let _ = p.net_session.on_boat_paddles(left, right);
            }
            super::entity::handle_paddle_boat(g, slot, left, right);
            super::survival::anticheat::handle_paddle_boat(g, slot, left, right);
        }
        S_PLAYER_ABILITIES => {
            let f = r.u8()?;
            let Some(p) = g.player(slot) else { return Ok(()) };
            let fly = f & 0x02 != 0;
            let mut changed = false;
            if p.gamemode == 3 {
                // Vanilla: Spectator must stay flying (`GameType.SPECTATOR`).
                p.flying = true;
                if !fly {
                    let ab = p.abilities_packet();
                    p.send(ab);
                }
            } else if p.effective_abilities().1 {
                changed = fly != p.flying;
                p.flying = fly;
            } else if fly {
                p.flying = false;
                let ab = p.abilities_packet();
                p.send(ab);
            }
            if changed {
                super::track::flags_changed(g, slot);
            }
        }
        S_CLIENT_COMMAND => {
            let action = r.varint()?;
            if action == 0 {
                let was_dead = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.dead && !p.won_game);
                super::interact::respawn(g, slot);
                if was_dead && g.cs.world.hardcore {
                    if let Some(p) = g.player(slot) {
                        if p.gamemode != 3 {
                            p.previous_gamemode = Some(p.gamemode);
                        }
                    }
                    super::cmd::commands::apply_gamemode(g, slot, 3);
                    if let Some(p) = g.player(slot) {
                        p.sync_abilities_to_gamemode();
                        let ab = p.abilities_packet();
                        p.send(ab);
                    }
                }
            } else if action == 1 {
                g.send_player_stats(slot);
            } else if action == 2 {
                // `REQUEST_GAMERULE_VALUES` (`ServerGamePacketListenerImpl.sendGameRuleValues`)
                let op_ok = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| g.op_level_of(&p.name) >= 2);
                if op_ok {
                    let owned = g.rules.serialized_entries();
                    let pairs: Vec<(&str, &str)> = owned.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
                    if let Some(p) = g.player(slot) {
                        p.send(out::game_rule_values(&pairs));
                    }
                }
            }
        }
        S_TELEPORT_TO_ENTITY => {
            // `ServerGamePacketListenerImpl.handleTeleportToEntityPacket`
            let target_uuid = r.uuid()?;
            let Some((gm, p_dim)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.gamemode, p.dim)) else {
                return Ok(());
            };
            if gm != 3 {
                return Ok(());
            }
            let found = g
                .players
                .iter()
                .flatten()
                .find(|o| o.uuid == target_uuid)
                .map(|o| (o.dim, o.pos, o.yaw, o.pitch))
                .or_else(|| {
                    g.entities
                        .list
                        .iter()
                        .find(|e| !e.removed && e.uuid == target_uuid)
                        .map(|e| (e.dim, e.pos, e.rot[0], e.rot[1]))
                });
            if let Some((dim, pos, yaw, pitch)) = found {
                if dim != p_dim {
                    super::dimension::change_dimension(g, slot, dim, pos, yaw, pitch, super::dimension::KEEP_ALL_DATA, false, false);
                } else if let Some(p) = g.player(slot) {
                    p.teleport(pos[0], pos[1], pos[2], yaw, pitch);
                }
            }
        }
        S_PLAYER_LOADED => {
            // `ServerGamePacketListenerImpl.handleAcceptPlayerLoad`
            if let Some(p) = g.player(slot) {
                p.client_loaded = true;
                p.client_loaded_timeout = 0;
            }
        }
        S_CLIENT_TICK_END => {
            // `ServerGamePacketListenerImpl.handleClientTickEnd`
            if let Some(p) = g.player(slot) {
                if !p.received_movement_this_tick {
                    p.vel = [0.0; 3];
                }
                p.received_movement_this_tick = false;
                p.received_position_this_tick = false;
            }
        }
        S_PONG => {
            // `ServerCommonPacketListenerImpl.handlePong`
            let id = r.i32()?;
            if let Some(p) = g.player(slot) {
                let _ = p.net_session.on_pong(id);
            }
        }
        S_CONFIGURATION_ACKNOWLEDGED => {
            // `ServerGamePacketListenerImpl.handleConfigurationAcknowledged`
            let unrequested = g
                .player(slot)
                .is_some_and(|p| p.net_session.on_configuration_acknowledged().is_err());
            if unrequested {
                super::cmd::commands::players::disconnect(
                    g,
                    slot,
                    &Text::key("multiplayer.disconnect.unexpected_query_response"),
                );
            }
        }
        S_COOKIE_RESPONSE => {
            // `ServerCommonPacketListenerImpl.handleCookieResponse`
            let key = r.string(32767)?;
            let payload = if r.bool()? {
                Some(r.byte_array(out::MAX_COOKIE_PAYLOAD)?.to_vec())
            } else {
                None
            };
            let accepted = g
                .player(slot)
                .is_some_and(|p| p.net_session.on_cookie_response(key, payload));
            if !accepted {
                super::cmd::commands::players::disconnect(
                    g,
                    slot,
                    &Text::key("multiplayer.disconnect.unexpected_query_response"),
                );
            }
        }
        S_CUSTOM_PAYLOAD => {
            // `ServerCommonPacketListenerImpl.handleCustomPayload`
            let channel = r.string(32767)?;
            let data = r.rest();
            let pname = g.player(slot).map(|p| p.name.clone());
            if let Some(p) = g.player(slot) {
                if let Some(brand) = p.net_session.on_custom_payload(channel, data) {
                    p.info.brand = brand;
                }
            }
            if let Some(pn) = pname {
                super::plugins::emit_plugin_message(g.plugins.as_ref(), &pn, channel, data);
            }
        }
        S_RESOURCE_PACK => {
            // `ServerCommonPacketListenerImpl.handleResourcePackResponse`
            let id = r.uuid()?;
            let action_ord = r.varint()?;
            let Some(action) = crate::net::ResourcePackAction::from_ordinal(action_ord) else {
                tracing::warn!("unknown play resource pack action {action_ord} for pack {id}");
                return Ok(());
            };
            match action {
                crate::net::ResourcePackAction::FailedDownload
                | crate::net::ResourcePackAction::InvalidUrl
                | crate::net::ResourcePackAction::FailedReload
                | crate::net::ResourcePackAction::Discarded => {
                    tracing::info!("client reported play resource pack {id} status {action:?}");
                }
                _ => {}
            }
            let server_req = g.shared.config.require_resource_pack;
            let must_kick = g
                .player(slot)
                .is_some_and(|p| p.net_session.on_resource_pack(id, action, server_req));
            if must_kick {
                super::cmd::commands::players::disconnect(
                    g,
                    slot,
                    &Text::key("multiplayer.requiredTexturePrompt.disconnect"),
                );
            }
        }
        S_CUSTOM_CLICK_ACTION => {
            // `ServerCommonPacketListenerImpl.handleCustomClickAction`
            let (action_id, payload) = out::read_custom_click_action(&mut r)?;
            if let Some(p) = g.player(slot) {
                p.net_session.on_custom_click_action(action_id.clone(), payload.clone());
            }
            super::cmd::commands::misc::dialog::handle_custom_click_action(g, slot, &action_id, payload);
        }
        S_DEBUG_SUBSCRIPTION_REQUEST => {
            // `ServerGamePacketListenerImpl.handleDebugSubscriptionRequest` (max 32 entries)
            let subs = if let Some(p) = g.player(slot) {
                p.net_session.on_debug_subscription_request(&mut r)?;
                Some(p.net_session.debug_subscriptions().to_vec())
            } else {
                None
            };
            if let Some(subs) = subs {
                g.debug_subscribers.set_player_subscriptions(slot, &subs);
            }
        }
        S_SPECTATOR_ACTION => {
            // `ServerGamePacketListenerImpl.handleSpectatorAction` (26.3: OPTIONAL_VAR_INT)
            let raw = r.varint()?;
            let target_eid = if raw == 0 { None } else { Some(raw - 1) };
            let Some((loaded, gm, self_eid, p_dim, p_pos)) = g
                .players
                .get(slot)
                .and_then(|o| o.as_ref())
                .map(|p| (p.client_loaded, p.gamemode, p.eid, p.dim, p.pos))
            else {
                return Ok(());
            };
            if !loaded || gm != 3 {
                return Ok(());
            }
            if let Some(p) = g.player(slot) {
                p.last_action = Instant::now();
            }
            match target_eid {
                Some(teid) => {
                    let target_pos = g
                        .by_eid
                        .get(&teid)
                        .and_then(|&s| g.players.get(s))
                        .and_then(|o| o.as_ref())
                        .filter(|o| o.dim == p_dim && !o.dead)
                        .map(|o| o.pos)
                        .or_else(|| {
                            g.entities
                                .get(teid)
                                .filter(|e| !e.removed && e.dim == p_dim)
                                .map(|e| e.pos)
                        });
                    if let Some(tp) = target_pos {
                        let dx = tp[0] - p_pos[0];
                        let dy = tp[1] - p_pos[1];
                        let dz = tp[2] - p_pos[2];
                        if dx * dx + dy * dy + dz * dz <= 64.0 {
                            if super::survival::anticheat::set_spectator_camera(g, slot, Some(teid)) {
                                if let Some(p) = g.player(slot) {
                                    let _ = p.net_session.apply_spectator_camera(Some(teid), self_eid);
                                }
                            }
                        }
                    }
                }
                None => {
                    if super::survival::anticheat::set_spectator_camera(g, slot, None) {
                        if let Some(p) = g.player(slot) {
                            let _ = p.net_session.apply_spectator_camera(None, self_eid);
                        }
                    }
                }
            }
        }
        S_CHANGE_DIFFICULTY => {
            // `ServerGamePacketListenerImpl.handleChangeDifficulty` (`Difficulty.STREAM_CODEC` = VarInt)
            let diff = r.varint()?;
            let op_ok = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| g.op_level_of(&p.name) >= 2);
            if op_ok && (0..=3).contains(&diff) {
                super::cmd::commands::world::set_difficulty(g, diff as u8, false);
            }
        }
        S_LOCK_DIFFICULTY => {
            // `ServerGamePacketListenerImpl.handleLockDifficulty`
            let locked = r.bool()?;
            let op_ok = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| g.op_level_of(&p.name) >= 2);
            if op_ok {
                super::cmd::commands::world::set_difficulty_locked(g, locked);
            }
        }
        S_SET_GAME_RULE => {
            // `ServerGamePacketListenerImpl.handleSetGameRule`
            let count = r.varint()?;
            if !(0..=128).contains(&count) {
                return Err(ProtoError::Invalid("too many game rule entries"));
            }
            let mut entries = Vec::with_capacity(count as usize);
            for _ in 0..count {
                let key = r.string(32767)?.to_string();
                let val = r.string(32767)?.to_string();
                entries.push((key, val));
            }
            let op_ok = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| g.op_level_of(&p.name) >= 2);
            if op_ok {
                for (key, val_str) in entries {
                    let Some(idx) = super::cmd::rules::GameRules::index(&key) else { continue };
                    let Some(def) = super::cmd::rules::rule_def(idx) else { continue };
                    let Some(parsed) = super::cmd::rules::GameRules::parse_value(idx, &val_str) else { continue };
                    g.rules.set(idx, parsed);
                    super::cmd::commands::on_rule_changed(g, def.name);
                    let serialized = super::cmd::rules::GameRules::format_value(parsed);
                    let msg = Text::tr("commands.gamerule.set", vec![Text::plain(def.name), Text::plain(serialized)]);
                    for i in 0..g.players.len() {
                        let is_op = g.players[i].as_ref().is_some_and(|p| g.op_level_of(&p.name) >= 2);
                        if is_op {
                            if let Some(op) = g.player(i) {
                                op.msg(&msg);
                            }
                        }
                    }
                }
            }
        }
        S_BLOCK_ENTITY_TAG_QUERY => {
            // `ServerGamePacketListenerImpl.handleBlockEntityTagQuery` (F3+I)
            let tx_id = r.varint()?;
            let pos = r.block_pos()?;
            let Some((name, dim)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.dim)) else {
                return Ok(());
            };
            if g.op_level_of(&name) >= 2 {
                let nbt = super::cmd::commands::data::block_entity_nbt_in(g, dim, [pos.x, pos.y, pos.z]).map(|mut t| {
                    if let rine_protocol::nbt::Tag::Compound(ref mut v) = t {
                        v.retain(|(k, _)| !matches!(k.as_str(), "id" | "x" | "y" | "z"));
                    }
                    t
                });
                if let Some(p) = g.player(slot) {
                    p.send(out::tag_query(tx_id, nbt.as_ref()));
                }
            }
        }
        S_ENTITY_TAG_QUERY => {
            // `ServerGamePacketListenerImpl.handleEntityTagQuery` (F3+I)
            let tx_id = r.varint()?;
            let target_eid = r.varint()?;
            let Some((name, dim)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.dim)) else {
                return Ok(());
            };
            if g.op_level_of(&name) >= 2 {
                let exists_in_dim = g
                    .by_eid
                    .get(&target_eid)
                    .and_then(|&s| g.players.get(s))
                    .and_then(|o| o.as_ref())
                    .is_some_and(|p| p.dim == dim)
                    || g.entities.get(target_eid).is_some_and(|e| !e.removed && e.dim == dim);
                if exists_in_dim {
                    // Vanilla `ServerGamePacketListenerImpl.handleEntityTagQuery` calls `entity.saveWithoutId`.
                    let mut nbt = super::cmd::commands::data::entity_nbt(g, target_eid);
                    if let rine_protocol::nbt::Tag::Compound(ref mut v) = nbt {
                        v.retain(|(k, _)| k != "id");
                    }
                    if let Some(p) = g.player(slot) {
                        p.send(out::tag_query(tx_id, Some(&nbt)));
                    }
                }
            }
        }
        S_CLIENT_INFORMATION => {
            let lang = r.string(16)?.to_string();
            let vd = r.i8()?;
            let chat = r.varint()?;
            let colors = r.bool()?;
            let skin = r.u8()?;
            let main_hand = if r.remaining() > 0 { r.varint()? } else { 1 };
            let text_filtering = if r.remaining() > 0 { r.bool()? } else { false };
            let allows_listing = if r.remaining() > 0 { r.bool()? } else { true };
            let particle_status = if r.remaining() > 0 { r.varint()? } else { 0 };
            let max = g.shared.config.view_distance as i32;
            let (visual_changed, listing_changed, self_meta) = {
                let Some(p) = g.player(slot) else { return Ok(()) };
                let vis = p.info.skin_parts != skin || p.info.main_hand != main_hand;
                let lst = p.info.allows_listing != allows_listing;
                p.info.locale = lang;
                p.info.view_distance = vd;
                p.info.chat_mode = chat;
                p.net_session.set_chat_mode(chat);
                p.info.chat_colors = colors;
                p.info.skin_parts = skin;
                p.info.main_hand = main_hand;
                p.info.text_filtering = text_filtering;
                p.info.allows_listing = allows_listing;
                p.info.particle_status = particle_status;
                let nv = (vd as i32).clamp(2, max);
                if nv != p.view {
                    p.view = nv;
                    p.stream_dirty = true;
                }
                let meta = vis.then(|| {
                    out::Meta::new(p.eid)
                        .humanoid_arm(15, p.info.main_hand.clamp(0, 1))
                        .byte(16, p.info.skin_parts)
                        .finish()
                });
                (vis, lst, meta)
            };
            if visual_changed {
                if let (Some(meta), Some(p)) = (self_meta, g.player(slot)) {
                    p.send(meta);
                }
                super::track::flags_changed(g, slot);
            }
            if listing_changed {
                g.sync_player_snapshot();
            }
        }
        S_PLACE_RECIPE => {
            let pkt = crate::net::packets::ParsedPlaceRecipe::read(&mut r)?;
            let mut non_spec = false;
            if let Some(p) = g.player(slot) {
                p.last_action = Instant::now();
                if p.gamemode != 3 {
                    p.net_session.on_place_recipe(pkt);
                    non_spec = true;
                }
            }
            if non_spec && pkt.recipe_display_id >= 0 {
                super::containers::place_recipe(g, slot, pkt.container_id, pkt.recipe_display_id as u32, pkt.use_max_items);
            }
        }
        S_RECIPE_BOOK_CHANGE_SETTINGS => {
            let pkt = crate::net::packets::ParsedRecipeBookChangeSettings::read(&mut r)?;
            if let Some(p) = g.player(slot) {
                p.net_session.on_recipe_book_change_settings(pkt);
                if let Some(cat) = crate::components::recipe_book::BookCategory::from_wire(pkt.book_type as i32) {
                    p.recipe_book.set_settings(cat, pkt.is_open, pkt.is_filtering);
                }
            }
        }
        S_RECIPE_BOOK_SEEN_RECIPE => {
            let pkt = crate::net::packets::ParsedRecipeBookSeenRecipe::read(&mut r)?;
            let mut puuid = None;
            if let Some(p) = g.player(slot) {
                p.net_session.on_recipe_book_seen_recipe(pkt);
                if pkt.recipe_display_id >= 0 {
                    p.recipe_book.mark_seen(pkt.recipe_display_id as u32);
                }
                puuid = Some(p.uuid);
            }
            if let Some(uuid) = puuid {
                g.cs.recipes.on_seen_with_custom(&g.cs.datapack.recipes, uuid, pkt.recipe_display_id);
            }
        }
        S_SET_COMMAND_MINECART => {
            let pkt = crate::net::packets::ParsedSetCommandMinecart::read(&mut r)?;
            super::cmd::cmdblock::handle_set_minecart(g, slot, pkt.entity_id, &pkt.command, pkt.track_output);
        }
        S_SET_TEST_BLOCK => {
            let payload = &data[data.len() - r.remaining()..];
            let pkt = crate::net::packets::ParsedSetTestBlock::read(&mut r)?;
            let can_gm = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.gamemode == 1 && g.op_level_of(&p.name) >= 2);
            if !can_gm {
                return Ok(());
            }
            super::cmd::commands::misc::gametest::handle_set_test_block(g, slot, &pkt);
            super::redstone::handle_set_test_block(g, slot, payload);
        }
        S_TEST_INSTANCE_BLOCK_ACTION => {
            let payload = &data[data.len() - r.remaining()..];
            let pkt = crate::net::packets::ParsedTestInstanceBlockAction::read(&mut r)?;
            let can_gm = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.gamemode == 1 && g.op_level_of(&p.name) >= 2);
            if !can_gm {
                return Ok(());
            }
            super::cmd::commands::misc::gametest::handle_test_instance_block_action(g, slot, &pkt);
            super::redstone::handle_test_instance_block_action(g, slot, payload);
        }
        S_PING_REQUEST => {
            let t = r.i64()?;
            let Some(p) = g.player(slot) else { return Ok(()) };
            p.send_frame(out::frame_packet(63, |b| {
                use rine_protocol::Writer;
                b.w_i64(t);
            }));
        }
        _ => {} // chat_ack, session update, tick end, loaded, custom payload...
    }
    Ok(())
}

fn on_move(
    g: &mut Game,
    slot: usize,
    pos: Option<(f64, f64, f64)>,
    rot: Option<(f32, f32)>,
    on_ground: bool,
    horizontal_collision: bool,
) {
    let Some(p) = g.player(slot) else { return };
    p.received_movement_this_tick = true;
    if pos.is_some() {
        p.received_position_this_tick = true;
    }
    if p.tp_pending {
        return; // ignore until the client confirmed our teleport
    }
    if p.sleep.is_some() {
        return; // asleep: the bed holds the position
    }
    if let Some((x, y, z)) = pos {
        if !(x.is_finite() && y.is_finite() && z.is_finite()) || x.abs() > 3.0e7 || z.abs() > 3.0e7 {
            p.kick = Some("Недопустимая позиция".into());
            return;
        }
        let dx = x - p.pos[0];
        let dy = y - p.pos[1];
        let dz = z - p.pos[2];
        if dx * dx + dy * dy + dz * dz > 1e-6 {
            p.last_action = Instant::now();
        }
        let d2 = dx * dx + dy * dy + dz * dz;
        if !super::survival::validate_player_move(g, slot, [x, y, z], on_ground) {
            return;
        }
        let has_plugins = g.plugins.is_some();
        let Some(p) = g.player(slot) else { return };
        let from_pos = p.pos;
        let (pyaw, ppitch) = rot.unwrap_or((p.yaw, p.pitch));
        let pname_for_plugin = if has_plugins && d2 > 1e-6 {
            Some((p.name.clone(), p.dim))
        } else {
            None
        };
        if let Some((pname, pdim)) = pname_for_plugin {
            let cancelled = super::plugins::check(
                g.plugins.as_ref(),
                rine_plugin::SyncKind::Move,
                rine_plugin::Event::Move {
                    name: pname,
                    dim: pdim.key().to_string(),
                    from: from_pos,
                    to: [x, y, z],
                    yaw: pyaw,
                    pitch: ppitch,
                },
            );
            if cancelled {
                if let Some(p) = g.player(slot) {
                    p.teleport(from_pos[0], from_pos[1], from_pos[2], pyaw, ppitch);
                }
                return;
            }
        }
        let Some(p) = g.player(slot) else { return };
        let was_on_ground = p.on_ground;
        let fall_dist = p.fall_distance;
        let dim = p.dim;
        let swimming = p.swimming;
        let moved_block = (p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32)
            != (x.floor() as i32, y.floor() as i32, z.floor() as i32);
        p.vel = [dx, dy, dz];
        p.pos = [x, y, z];
        p.on_ground = on_ground;
        p.horizontal_collision = horizontal_collision;
        // vanilla doCheckFallDamage: the client's move and onGround drive the fall
        super::survival::check_fall(g, slot, dy, on_ground);
        if on_ground || moved_block {
            super::item_behavior::frost_walker_tick(g, slot);
            super::item_behavior::soul_speed_tick(g, slot, moved_block);
        }
        if !g.blocks.sculk.is_empty(dim) || g.entities.world_events.has_vibration_listeners() {
            let below = g.dim_world(dim).get_block(x.floor() as i32, (y - 0.2).floor() as i32, z.floor() as i32);
            let ctx = super::blocks::sculk::EventContext::from_player(g, slot, Some(below));
            if !was_on_ground && on_ground && fall_dist > 0.0 {
                super::blocks::sculk::emit_game_event(g, dim, super::blocks::sculk::GameEvent::HitGround, [x, y, z], ctx);
            } else if swimming && d2 > 0.01 {
                super::blocks::sculk::emit_game_event(g, dim, super::blocks::sculk::GameEvent::Swim, [x, y, z], ctx);
            } else if on_ground && (dx * dx + dz * dz) > 0.01 {
                super::blocks::sculk::emit_game_event(g, dim, super::blocks::sculk::GameEvent::Step, [x, y, z], ctx);
            }
        }
        // movedUpwards (handleMovePlayer): an upward move clears the fall
        if dy > 0.0 {
            if let Some(p) = g.player(slot) {
                p.fall_distance = 0.0;
            }
        }
    }
    let mut landed_elytra = false;
    let Some(p) = g.player(slot) else { return };
    if let Some((yaw, pitch)) = rot {
        p.yaw = yaw;
        p.pitch = pitch.clamp(-90.0, 90.0);
    }
    p.on_ground = on_ground;
    p.horizontal_collision = horizontal_collision;
    if on_ground && p.fall_flying {
        p.fall_flying = false;
        p.fall_flying_ticks = 0;
        p.pose = p.desired_pose();
        landed_elytra = true;
    }
    if landed_elytra {
        super::track::flags_changed(g, slot);
    }
}

// ---------------------------------------------------------------------------
// Play-phase clientbound session helpers (wired through Player.net_session)
// ---------------------------------------------------------------------------

pub fn request_cookie(g: &mut Game, slot: usize, key: &str) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.request_cookie(key);
        p.send(pkt);
    }
}

pub fn store_cookie(g: &mut Game, slot: usize, key: &str, payload: &[u8]) {
    if let Some(p) = g.player(slot) {
        p.send(crate::net::PlaySession::store_cookie(key, payload));
    }
}

pub fn send_custom_payload(g: &mut Game, slot: usize, channel: &str, data: &[u8]) {
    if let Some(p) = g.player(slot) {
        p.send(crate::net::PlaySession::send_custom_payload(channel, data));
    }
}

pub fn send_ping(g: &mut Game, slot: usize, id: i32) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.send_ping(id, Instant::now());
        p.send(pkt);
    }
}

pub fn push_resource_pack(
    g: &mut Game,
    slot: usize,
    id: uuid::Uuid,
    url: &str,
    hash: &str,
    required: bool,
    prompt: Option<&Text>,
) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.push_resource_pack(id, url, hash, required, prompt);
        p.send(pkt);
    }
}

pub fn pop_resource_pack(g: &mut Game, slot: usize, id: Option<uuid::Uuid>) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.pop_resource_pack(id);
        p.send(pkt);
    }
}

pub fn show_dialog(g: &mut Game, slot: usize, dialog: &rine_protocol::nbt::Tag) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.show_dialog_inline(dialog);
        p.send(pkt);
    }
}

pub fn clear_dialog(g: &mut Game, slot: usize) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.clear_dialog();
        p.send(pkt);
    }
}

pub fn start_reconfigure(g: &mut Game, slot: usize) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.begin_reconfigure();
        p.send(pkt);
    }
}

pub fn send_server_links(g: &mut Game, slot: usize, links: &[out::ServerLink]) {
    if let Some(p) = g.player(slot) {
        p.send(out::server_links(links));
    }
}

pub fn broadcast_server_links(g: &mut Game, links: &[out::ServerLink]) {
    let f = out::frame(out::server_links(links));
    for p in g.players.iter_mut().flatten() {
        p.send_frame(f.clone());
    }
}

pub fn send_custom_report_details(g: &mut Game, slot: usize, details: &[(&str, &str)]) {
    if let Some(p) = g.player(slot) {
        p.send(out::custom_report_details(details));
    }
}

pub fn send_debug_sample(g: &mut Game, slot: usize, samples: &[i64], sample_type: i32) {
    if let Some(p) = g.player(slot) {
        p.send(out::debug_sample(samples, sample_type));
    }
}

pub fn delete_chat(g: &mut Game, slot: usize, sig: &crate::net::play_session::MessageSignature) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.build_delete_chat(sig);
        p.send(pkt);
    }
}

pub fn send_custom_chat_completions(
    g: &mut Game,
    slot: usize,
    action: out::ChatCompletionAction,
    entries: &[&str],
) {
    if let Some(p) = g.player(slot) {
        let pkt = p.net_session.apply_custom_chat_completions(action, entries);
        p.send(pkt);
    }
}

pub fn broadcast_update_tags(g: &mut Game, tags_payload: &[u8]) {
    let f = out::frame(out::update_tags(tags_payload));
    for p in g.players.iter_mut().flatten() {
        p.send_frame(f.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::BytesMut;
    use rine_protocol::frame::packet;
    use rine_protocol::nbt::Tag;
    use rine_protocol::Writer;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use uuid::Uuid;

    fn test_game_and_player(name: &str) -> (Game, usize, tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>) {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!(
            "rine_handle_test_{}_{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let mut cfg = crate::config::Config::default();
        cfg.online_mode = false;
        cfg.world_dir = dir.to_string_lossy().into_owned();
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
        let shared = Arc::new(crate::net::Shared {
            config: cfg,
            online: AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let running = Arc::new(AtomicBool::new(true));
        let mut g = Game::new(shared, new_rx, wake_rx, running);
        let (_in_tx, in_rx) = crossbeam_channel::bounded(64);
        let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: name.into(),
            uuid: crate::net::offline_uuid(name),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            addr: "127.0.0.1:25599".parse().unwrap(),
            inbound: in_rx,
            outbound: out_tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        };
        let slot = 0;
        let eid = g.alloc_eid();
        let mut p = crate::game::player::Player::new(np, slot, eid, [0.5, 64.0, 0.5], 0, 6);
        p.client_loaded = true;
        g.by_eid.insert(eid, slot);
        g.players.push(Some(p));
        (g, slot, out_rx)
    }

    fn drain_sent_ids(g: &mut Game, slot: usize, rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>) -> Vec<i32> {
        if let Some(p) = g.player(slot) {
            p.flush();
        }
        let mut dec = rine_protocol::FrameDecoder::default();
        dec.set_compression(out::THRESHOLD.load(Ordering::Relaxed));
        let mut ids = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            if let crate::net::Out::Batch(frames) = msg {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(pkt)) = dec.next() {
                        if let Ok(id) = Reader::new(&pkt).varint() {
                            ids.push(id);
                        }
                    }
                }
            }
        }
        ids
    }

    #[test]
    fn play_cookies_channels_pings_packs_dialogs_and_reconfig_wire_through_handle() {
        let (mut g, slot, mut rx) = test_game_and_player("ProtoPlay");

        // 1. Cookies in Play: store + request -> valid response; unsolicited -> disconnect
        store_cookie(&mut g, slot, "rinesrv:k", b"val");
        request_cookie(&mut g, slot, "rinesrv:k");
        let resp = packet(S_COOKIE_RESPONSE, |b| {
            b.w_str("rinesrv:k");
            b.w_bool(true);
            b.w_varint(3);
            b.w_slice(b"val");
        });
        handle(&mut g, slot, &resp).unwrap();
        assert_eq!(
            g.player(slot).unwrap().net_session.cookies(),
            &[("rinesrv:k".into(), Some(b"val".to_vec()))]
        );
        assert!(g.player(slot).unwrap().kick.is_none());

        // 2. Plugin channels in Play
        let reg = packet(S_CUSTOM_PAYLOAD, |b| {
            b.w_str("minecraft:register");
            b.w_slice(b"mod:chan1\0mod:chan2");
        });
        handle(&mut g, slot, &reg).unwrap();
        let unreg = packet(S_CUSTOM_PAYLOAD, |b| {
            b.w_str("minecraft:unregister");
            b.w_slice(b"mod:chan1");
        });
        handle(&mut g, slot, &unreg).unwrap();
        let custom = packet(S_CUSTOM_PAYLOAD, |b| {
            b.w_str("mod:chan2");
            b.w_slice(b"ping");
        });
        handle(&mut g, slot, &custom).unwrap();
        send_custom_payload(&mut g, slot, "mod:chan2", b"pong");
        assert_eq!(g.player(slot).unwrap().net_session.registered_channels(), &["mod:chan2"]);
        let mut got = Vec::new();
        g.player(slot).unwrap().net_session.for_each_received_payload(|ch, d| got.push((ch.to_string(), d.to_vec())));
        assert_eq!(got, vec![("mod:chan2".into(), b"ping".to_vec())]);

        // 3. Ping / Pong in Play
        send_ping(&mut g, slot, 1234);
        let pong = packet(S_PONG, |b| b.w_i32(1234));
        handle(&mut g, slot, &pong).unwrap();
        assert_eq!(g.player(slot).unwrap().net_session.acked_pings(), &[1234]);

        // 4. Dialogs & Custom Click Action in Play
        let dlg = Tag::compound().with("type", Tag::String("minecraft:notice".into()));
        show_dialog(&mut g, slot, &dlg);
        assert!(g.player(slot).unwrap().net_session.has_active_dialog());
        let click = packet(S_CUSTOM_CLICK_ACTION, |b| {
            b.w_str("rinesrv:ok");
            let mut nbt = BytesMut::new();
            Tag::compound().with("v", Tag::Int(1)).write_network(&mut nbt);
            b.w_varint(nbt.len() as i32);
            b.w_slice(&nbt);
        });
        handle(&mut g, slot, &click).unwrap();
        assert!(!g.player(slot).unwrap().net_session.has_active_dialog());
        assert_eq!(g.player(slot).unwrap().net_session.click_actions().len(), 1);
        clear_dialog(&mut g, slot);

        // 5. Server links, report details, debug sample, custom chat completions, update_tags
        send_server_links(&mut g, slot, &[out::ServerLink::known(out::KnownLinkType::Support, "https://example.com")]);
        send_custom_report_details(&mut g, slot, &[("build", "26.3")]);
        send_debug_sample(&mut g, slot, &[5_000_000], 0);
        send_custom_chat_completions(&mut g, slot, out::ChatCompletionAction::Add, &["hello"]);
        broadcast_update_tags(&mut g, &[0]);

        // 6. Debug subscriptions, PlayerInput (all 7 bits), PaddleBoat, MoveVehicle
        let dbg_sub = packet(S_DEBUG_SUBSCRIPTION_REQUEST, |b| {
            b.w_varint(2);
            b.w_varint(0);
            b.w_varint(1);
        });
        handle(&mut g, slot, &dbg_sub).unwrap();
        assert_eq!(g.player(slot).unwrap().net_session.debug_subscriptions(), &[0, 1]);

        let inp = packet(S_PLAYER_INPUT, |b| b.w_u8(0x01 | 0x10 | 0x20 | 0x40));
        handle(&mut g, slot, &inp).unwrap();
        let pi = g.player(slot).unwrap().net_session.input();
        assert!(pi.forward && pi.jump && pi.shift && pi.sprint && !pi.left);
        assert!(g.player(slot).unwrap().sneaking);

        let pb = packet(S_PADDLE_BOAT, |b| {
            b.w_bool(true);
            b.w_bool(false);
        });
        handle(&mut g, slot, &pb).unwrap();
        assert_eq!(g.player(slot).unwrap().net_session.boat_paddles(), (true, false));

        let mv = packet(S_MOVE_VEHICLE, |b| {
            b.w_f64(10.0);
            b.w_f64(65.0);
            b.w_f64(-4.0);
            b.w_f32(45.0);
            b.w_f32(0.0);
            b.w_bool(true);
        });
        handle(&mut g, slot, &mv).unwrap();
        // Vanilla `ServerGamePacketListenerImpl.handleMoveVehicle`: ignored when not riding a vehicle.
        assert_eq!(g.player(slot).unwrap().pos, [0.5, 64.0, 0.5]);

        // 7. Reconfiguration request + ack
        start_reconfigure(&mut g, slot);
        assert!(g.player(slot).unwrap().net_session.is_waiting_for_config());
        let ack = packet(S_CONFIGURATION_ACKNOWLEDGED, |_| {});
        handle(&mut g, slot, &ack).unwrap();
        assert!(!g.player(slot).unwrap().net_session.is_waiting_for_config());

        // 8. Resource packs in Play: push + pop + required decline kicks
        let rp_id = Uuid::new_v4();
        push_resource_pack(&mut g, slot, rp_id, "https://example.com/rp.zip", "", true, None);
        let rp_decline = packet(S_RESOURCE_PACK, |b| {
            b.w_uuid(rp_id);
            b.w_varint(1); // DECLINED
        });
        handle(&mut g, slot, &rp_decline).unwrap();
        assert!(g.player(slot).is_none(), "declining required resource pack must disconnect");

        let ids = drain_sent_ids(&mut g, slot, &mut rx);
        for expected in [
            C_STORE_COOKIE,
            C_COOKIE_REQUEST,
            C_CUSTOM_PAYLOAD,
            C_PING,
            C_SHOW_DIALOG,
            C_CLEAR_DIALOG,
            C_SERVER_LINKS,
            C_CUSTOM_REPORT_DETAILS,
            C_DEBUG_SAMPLE,
            C_CUSTOM_CHAT_COMPLETIONS,
            C_UPDATE_TAGS,
            C_START_CONFIGURATION,
            C_RESOURCE_PACK_PUSH,
            C_DISCONNECT,
        ] {
            assert!(ids.contains(&expected), "expected packet id {expected} in {ids:?}");
        }
    }

    #[test]
    fn play_chat_spam_last_seen_ack_delete_chat_and_spectator_action() {
        let (mut g, slot, mut rx) = test_game_and_player("ChatSpammer");

        // 1. Invalid S_CHAT_ACK offset disconnects with chat_validation_failed
        let bad_ack = packet(S_CHAT_ACK, |b| b.w_varint(5));
        handle(&mut g, slot, &bad_ack).unwrap();
        assert!(g.player(slot).is_none(), "invalid S_CHAT_ACK offset must disconnect");

        // 2. Delete chat uses MessageSignatureCache packing
        let (mut g2, slot2, mut rx2) = test_game_and_player("ChatUser2");
        let sig = crate::net::play_session::MessageSignature([0x33u8; 256]);
        g2.player(slot2).unwrap().net_session.last_seen_mut().add_pending(sig.clone());
        g2.player(slot2).unwrap().net_session.sig_cache_mut().push(&[sig.clone()], None);
        let good_ack = packet(S_CHAT_ACK, |b| b.w_varint(1));
        handle(&mut g2, slot2, &good_ack).unwrap();
        assert!(g2.player(slot2).unwrap().kick.is_none());
        delete_chat(&mut g2, slot2, &sig);

        // 3. Rapid chat messages trigger disconnect.spam (10th message kicks non-op)
        for i in 0..10 {
            let chat_pk = packet(S_CHAT, |b| {
                b.w_str(&format!("msg {i}"));
                b.w_i64(1_700_000_000_000 + i);
                b.w_i64(0);
                b.w_bool(false);
                b.w_varint(0);
                b.w_slice(&[0u8; 3]);
                b.w_i8(0);
            });
            handle(&mut g2, slot2, &chat_pk).unwrap();
        }
        assert!(g2.player(slot2).is_none(), "10th rapid chat must kick for spam");

        // 4. Spectator action sets camera to nearby target entity and clears on 0
        let (mut g3, slot3, mut rx3) = test_game_and_player("SpecUser");
        g3.player(slot3).unwrap().gamemode = 3;
        let target_eid = g3.alloc_eid();
        let (_in_tx, in_rx) = crossbeam_channel::bounded(8);
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let target_np = crate::net::NewPlayer {
            name: "Target".into(),
            uuid: crate::net::offline_uuid("Target"),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            addr: "127.0.0.1:25598".parse().unwrap(),
            inbound: in_rx,
            outbound: out_tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        };
        let target_p = crate::game::player::Player::new(target_np, 1, target_eid, [2.0, 64.0, 0.5], 0, 6);
        g3.by_eid.insert(target_eid, 1);
        g3.players.push(Some(target_p));

        let spec_on = packet(S_SPECTATOR_ACTION, |b| b.w_varint(target_eid + 1));
        handle(&mut g3, slot3, &spec_on).unwrap();
        assert_eq!(g3.player(slot3).unwrap().net_session.spectating_entity(), Some(target_eid));

        let spec_off = packet(S_SPECTATOR_ACTION, |b| b.w_varint(0));
        handle(&mut g3, slot3, &spec_off).unwrap();
        assert_eq!(g3.player(slot3).unwrap().net_session.spectating_entity(), None);

        let ids2 = drain_sent_ids(&mut g2, slot2, &mut rx2);
        assert!(ids2.contains(&C_DELETE_CHAT));
        assert!(ids2.contains(&C_DISCONNECT));
        let ids3 = drain_sent_ids(&mut g3, slot3, &mut rx3);
        assert!(ids3.contains(&C_SET_CAMERA));
        let _ = drain_sent_ids(&mut g, slot, &mut rx);
    }

    #[test]
    fn play_chat_session_signed_command_and_unsolicited_cookie_or_reconfig_checks() {
        // 1. S_CHAT_SESSION_UPDATE accepts valid future RSA key and rejects expired/regressed keys
        let (mut g, slot, mut rx) = test_game_and_player("SessionUser");
        let kp = rine_protocol::crypt::ServerKeyPair::generate().unwrap();
        let pub_der = kp.public_key_der();
        let future_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64
            + 3_600_000;
        let valid_sess = packet(S_CHAT_SESSION_UPDATE, |b| {
            b.w_uuid(Uuid::new_v4());
            b.w_i64(future_ms);
            b.w_varint(pub_der.len() as i32);
            b.w_slice(pub_der);
            b.w_varint(4);
            b.w_slice(&[1, 2, 3, 4]);
        });
        handle(&mut g, slot, &valid_sess).unwrap();
        assert!(g.player(slot).unwrap().kick.is_none());
        assert!(g.player(slot).unwrap().net_session.chat_session().is_some());

        // Expired key update disconnects with expired_public_key
        let expired_sess = packet(S_CHAT_SESSION_UPDATE, |b| {
            b.w_uuid(Uuid::new_v4());
            b.w_i64(1_000);
            b.w_varint(pub_der.len() as i32);
            b.w_slice(pub_der);
            b.w_varint(4);
            b.w_slice(&[5, 6, 7, 8]);
        });
        handle(&mut g, slot, &expired_sess).unwrap();
        assert!(g.player(slot).is_none(), "expired chat session key must disconnect");

        // 2. S_CHAT_COMMAND_SIGNED parses argument signatures + LastSeenMessages.Update
        let (mut g2, slot2, mut rx2) = test_game_and_player("CmdSignUser");
        let signed_cmd = packet(S_CHAT_COMMAND_SIGNED, |b| {
            b.w_str("say hello");
            b.w_i64(1_700_000_000_000);
            b.w_i64(999);
            b.w_varint(1); // 1 argument signature
            b.w_str("message");
            b.w_slice(&[0x5Au8; 256]);
            b.w_varint(0); // lastSeen offset
            b.w_slice(&[0u8; 3]); // acknowledged bitset
            b.w_i8(0); // ignore checksum
        });
        handle(&mut g2, slot2, &signed_cmd).unwrap();
        assert!(g2.player(slot2).unwrap().kick.is_none());

        // 3. Unsolicited S_COOKIE_RESPONSE disconnects with unexpected_query_response
        let bad_cookie = packet(S_COOKIE_RESPONSE, |b| {
            b.w_str("rinesrv:unsolicited");
            b.w_bool(false);
        });
        handle(&mut g2, slot2, &bad_cookie).unwrap();
        assert!(g2.player(slot2).is_none(), "unsolicited cookie response must disconnect");

        // 4. Unrequested S_CONFIGURATION_ACKNOWLEDGED disconnects
        let (mut g3, slot3, mut rx3) = test_game_and_player("BadReconf");
        let bad_ack = packet(S_CONFIGURATION_ACKNOWLEDGED, |_| {});
        handle(&mut g3, slot3, &bad_ack).unwrap();
        assert!(g3.player(slot3).is_none(), "unrequested configuration ack must disconnect");

        let _ = drain_sent_ids(&mut g, slot, &mut rx);
        let _ = drain_sent_ids(&mut g2, slot2, &mut rx2);
        let _ = drain_sent_ids(&mut g3, slot3, &mut rx3);
    }
}
