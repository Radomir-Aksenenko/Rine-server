//! Serverbound play packet dispatch (docs/spec/03 section 5).

use super::Game;
use crate::out;
use rine_protocol::ids::play::*;
use rine_protocol::text::Text;
use rine_protocol::{ProtoError, Reader};
use std::time::Instant;

const MAX_PACKETS_PER_TICK: usize = 400;

pub fn process_inbound(g: &mut Game, slot: usize) {
    for _ in 0..MAX_PACKETS_PER_TICK {
        let Some(p) = g.player(slot) else { return };
        let Ok(pk) = p.inbound.try_recv() else { return };
        if let Err(e) = handle(g, slot, &pk) {
            if let Some(p) = g.player(slot) {
                tracing::debug!("{}: bad packet: {e}", p.name);
                p.kick = Some(format!("Ошибка протокола: {e}"));
            }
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
            let Some(p) = g.player(slot) else { return Ok(()) };
            if kid == p.ka_id && p.ka_sent.is_some() {
                if let Some(t) = p.ka_sent.take() {
                    let rtt = t.elapsed().as_millis() as i32;
                    p.ping_ms = if p.ping_ms == 0 { rtt } else { (p.ping_ms * 3 + rtt) / 4 };
                }
                p.last_ka_reply = Instant::now();
            } else {
                super::cmd::commands::players::disconnect(g, slot, &Text::key("disconnect.timeout"));
            }
        }
        S_MOVE_PLAYER_POS => {
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let f = r.u8()?;
            on_move(g, slot, Some((x, y, z)), None, f & 1 != 0);
        }
        S_MOVE_PLAYER_POS_ROT => {
            let (x, y, z) = (r.f64()?, r.f64()?, r.f64()?);
            let (yaw, pitch) = (r.f32()?, r.f32()?);
            let f = r.u8()?;
            on_move(g, slot, Some((x, y, z)), Some((yaw, pitch)), f & 1 != 0);
        }
        S_MOVE_PLAYER_ROT => {
            let (yaw, pitch) = (r.f32()?, r.f32()?);
            let f = r.u8()?;
            on_move(g, slot, None, Some((yaw, pitch)), f & 1 != 0);
        }
        S_MOVE_PLAYER_STATUS_ONLY => {
            let f = r.u8()?;
            on_move(g, slot, None, None, f & 1 != 0);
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
            if let Some(p) = g.player(slot) {
                p.last_action = Instant::now();
            }
            let msg = r.string(256)?;
            chat(g, slot, msg);
        }
        S_CHAT_COMMAND | S_CHAT_COMMAND_SIGNED => {
            if let Some(p) = g.player(slot) {
                p.last_action = Instant::now();
            }
            let cmd = r.string(32767)?;
            super::cmd::player_command(g, slot, cmd);
        }
        55 => {
            // set_command_block
            let pos = r.block_pos()?;
            let cmd = r.string(32767)?;
            let mode = r.varint()?;
            let flags = r.u8()?;
            super::cmd::cmdblock::handle_set(g, slot, pos, cmd, mode, flags);
        }
        S_PLAYER_ACTION => {
            let action = r.varint()?;
            let pos = r.block_pos()?;
            let dir = r.u8()?;
            let seq = r.varint()?;
            super::interact::player_action(g, slot, action, pos, dir, seq);
        }
        S_USE_ITEM_ON => {
            let hand = r.varint()?;
            let pos = r.block_pos()?;
            let face = r.varint()?;
            let (cx, cy, cz) = (r.f32()?, r.f32()?, r.f32()?);
            let _inside = r.bool()?;
            let _border = r.bool()?;
            let seq = r.varint()?;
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
            let side = r.varint()?;
            super::blocks::signs::handle_update(g, slot, pos, lines, side);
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
            let Some((ppos, level)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.pos, g.op_level_of(&p.name))) else {
                return Ok(());
            };
            let pnames: Vec<&str> = g.players.iter().flatten().map(|p| p.name.as_str()).collect();
            let teams = g.cs.scoreboard.team_names();
            let objs = g.cs.scoreboard.objective_names();
            let bossbars: Vec<&str> = g.cs.bossbar.events.keys().map(String::as_str).collect();
            let funcs: Vec<&str> = g.cs.function.functions.keys().map(String::as_str).collect();
            let mut tags: Vec<&str> = g.ent_meta.values().flat_map(|m| m.tags.iter().map(String::as_str)).collect();
            tags.sort_unstable();
            tags.dedup();
            let env = crate::suggest::SuggestEnv {
                players: &pnames,
                teams: &teams,
                objectives: &objs,
                bossbars: &bossbars,
                functions: &funcs,
                tags: &tags,
                pos: ppos,
                level,
            };
            let res = crate::suggest::complete(&g.cmds.tree, command, &env);
            if let Some(p) = g.player(slot) {
                p.send(out::command_suggestions(tx_id, res.start, res.length, &res.matches));
            }
        }
        S_CONTAINER_BUTTON_CLICK => {
            let window = r.varint()?;
            let button_id = r.varint()?;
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
        S_PUNCH => {
            let Some(p) = g.player(slot) else { return Ok(()) };
            let eid = p.eid;
            let f = out::frame_swing(eid, 0);
            super::track::send_to_trackers(g, eid, &f);
        }
        S_ATTACK => {
            let target = r.varint()?;
            super::interact::attack(g, slot, target);
        }
        S_INTERACT => {
            let target = r.varint()?;
            let hand = r.varint()?;
            g.interact_entity(slot, target, hand);
        }
        S_PLAYER_COMMAND => {
            let _eid = r.varint()?;
            let action = r.varint()?;
            let _data = r.varint()?;
            if action == super::sleep::ACTION_STOP_SLEEPING {
                super::sleep::leave_bed(g, slot);
                return Ok(());
            }
            let Some(p) = g.player(slot) else { return Ok(()) };
            let before = (p.sprinting, p.fall_flying);
            match action {
                1 => p.sprinting = true,
                2 => p.sprinting = false,
                6 => {
                    // `ServerboundPlayerCommandPacket.Action.START_FALL_FLYING`
                    if !p.on_ground && !p.flying && !p.dead && !p.fall_flying && crate::item_use::can_elytra_glide(&p.inv.slots[crate::item_use::SLOT_CHEST]) {
                        p.fall_flying = true;
                        p.fall_flying_ticks = 0;
                    }
                }
                _ => {}
            }
            if (p.sprinting, p.fall_flying) != before {
                super::track::flags_changed(g, slot);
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
            }
        }
        S_PLAYER_INPUT => {
            let flags = r.u8()?;
            let Some(p) = g.player(slot) else { return Ok(()) };
            let sneak = flags & 0x20 != 0;
            if sneak != p.sneaking {
                p.sneaking = sneak;
                super::track::flags_changed(g, slot);
            }
        }
        S_PLAYER_ABILITIES => {
            let f = r.u8()?;
            let Some(p) = g.player(slot) else { return Ok(()) };
            let mut changed = false;
            if p.gamemode == 1 || p.gamemode == 3 {
                let fly = f & 0x02 != 0;
                changed = fly != p.flying;
                p.flying = fly;
            }
            if changed {
                super::track::flags_changed(g, slot);
            }
        }
        S_CLIENT_COMMAND => {
            let action = r.varint()?;
            if action == 0 {
                super::interact::respawn(g, slot);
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

fn on_move(g: &mut Game, slot: usize, pos: Option<(f64, f64, f64)>, rot: Option<(f32, f32)>, on_ground: bool) {
    let Some(p) = g.player(slot) else { return };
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
        // generous anti-teleport check (elytra/riptide can be fast)
        if d2 > 100.0 * 100.0 && p.gamemode != 1 {
            let (px, py, pz, yaw, pitch) = (p.pos[0], p.pos[1], p.pos[2], p.yaw, p.pitch);
            p.teleport(px, py, pz, yaw, pitch);
            return;
        }
        p.vel = [dx, dy, dz];
        p.pos = [x, y, z];
        p.on_ground = on_ground;
        // vanilla doCheckFallDamage: the client's move and onGround drive the fall
        super::survival::check_fall(g, slot, dy, on_ground);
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
    if on_ground && p.fall_flying {
        p.fall_flying = false;
        p.fall_flying_ticks = 0;
        landed_elytra = true;
    }
    if landed_elytra {
        super::track::flags_changed(g, slot);
    }
}

fn chat(g: &mut Game, slot: usize, msg: &str) {
    let Some(p) = g.player(slot) else { return };
    let name = p.name.clone();
    let clean: String = msg.chars().filter(|c| !c.is_control() && *c != '§').collect();
    if clean.is_empty() {
        return;
    }
    if super::plugins::check(g, rine_plugin::SyncKind::Chat, rine_plugin::Event::Chat { name: name.clone(), message: clean.clone() }) {
        return;
    }
    tracing::info!("<{name}> {clean}");
    let t = Text::plain("<").color("gray").push(Text::plain(name).color("white")).push(Text::plain("> ").color("gray")).push(Text::plain(clean).color("white"));
    g.broadcast_msg(&t);
}
