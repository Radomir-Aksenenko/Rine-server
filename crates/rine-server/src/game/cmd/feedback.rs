//! Command output (`sendSuccess`, `sendFailure`, admin broadcast) and
//! entity display names as vanilla builds them.

use super::source::{Output, Source};
pub use super::source::{display_name, entity_names, entity_plain_name, entity_type_id, item_description_id, player_display_name};
use crate::game::Game;
use rine_protocol::text::Text;

fn accepts_success(g: &Game, out: &Output) -> bool {
    match out {
        Output::Player(_) => g.rules.bool_at(super::rules::IDX_SEND_COMMAND_FEEDBACK),
        Output::Console | Output::Rcon => true,
        Output::CommandBlock(pos) => g.rules.bool_at(super::rules::IDX_SEND_COMMAND_FEEDBACK) && super::cmdblock::tracks_output(g, *pos),
        Output::CommandMinecart(eid) => g.rules.bool_at(super::rules::IDX_SEND_COMMAND_FEEDBACK) && super::cmdblock::minecart_tracks_output(g, *eid),
        Output::Null => false,
    }
}

fn accepts_failure(g: &Game, out: &Output) -> bool {
    match out {
        Output::Player(_) | Output::Console | Output::Rcon => true,
        Output::CommandBlock(pos) => super::cmdblock::tracks_output(g, *pos),
        Output::CommandMinecart(eid) => super::cmdblock::minecart_tracks_output(g, *eid),
        Output::Null => false,
    }
}

fn informs_admins(g: &Game, out: &Output) -> bool {
    match out {
        Output::Player(_) => true,
        Output::Console => g.shared.config.broadcast_console_to_ops,
        Output::Rcon => g.shared.config.broadcast_rcon_to_ops,
        Output::CommandBlock(pos) => g.rules.bool_at(super::rules::IDX_COMMAND_BLOCK_OUTPUT) && super::cmdblock::tracks_output(g, *pos),
        Output::CommandMinecart(eid) => g.rules.bool_at(super::rules::IDX_COMMAND_BLOCK_OUTPUT) && super::cmdblock::minecart_tracks_output(g, *eid),
        Output::Null => false,
    }
}

/// `CommandSource.sendSystemMessage` for an output sink.
pub fn output_message(g: &mut Game, out: &Output, t: &Text) {
    match out {
        Output::Player(eid) => {
            if let Some(&slot) = g.by_eid.get(eid) {
                if let Some(p) = g.player(slot) {
                    p.msg(t);
                }
            }
        }
        Output::Console => tracing::info!("{}", super::render_plain(t)),
        Output::Rcon => {
            if !g.rcon_buf.is_empty() {
                g.rcon_buf.push('\n');
            }
            g.rcon_buf.push_str(&super::render_plain(t));
        }
        Output::CommandBlock(pos) => super::cmdblock::set_last_output(g, *pos, t),
        Output::CommandMinecart(eid) => super::cmdblock::set_minecart_last_output(g, *eid, t),
        Output::Null => {}
    }
}

/// `CommandSourceStack.sendSystemMessage` (goes to the executing player
/// when there is one, else to the output).
pub fn send_system(g: &mut Game, src: &Source, t: &Text) {
    if src.silent {
        return;
    }
    if let Some(eid) = src.entity {
        if let Some(&slot) = g.by_eid.get(&eid) {
            if let Some(p) = g.player(slot) {
                p.msg(t);
            }
            return;
        }
    }
    output_message(g, &src.output, t);
}

/// `CommandSourceStack.sendSuccess`.
#[inline]
pub fn send_success(g: &mut Game, src: &Source, t: &Text, broadcast: bool) {
    if src.silent {
        return;
    }
    let send = accepts_success(g, &src.output);
    let bc = broadcast && informs_admins(g, &src.output);
    if send {
        output_message(g, &src.output, t);
    }
    if bc {
        broadcast_to_admins(g, src, t);
    }
}

fn broadcast_to_admins(g: &mut Game, src: &Source, t: &Text) {
    let send_fb = g.rules.bool_at(super::rules::IDX_SEND_COMMAND_FEEDBACK);
    let log_cmd = src.output != Output::Console && g.rules.bool_at(super::rules::IDX_LOG_ADMIN_COMMANDS);
    if !send_fb && !log_cmd {
        return;
    }
    let msg = Text::tr("chat.type.admin", vec![(*src.display).clone(), t.clone()]).color("gray").italic();
    if send_fb {
        let mut frame_color: Option<bytes::Bytes> = None;
        let mut frame_plain: Option<bytes::Bytes> = None;
        for slot in 0..g.players.len() {
            let Some((eid, accepts, colors, is_op)) = g.players[slot].as_ref().map(|p| {
                (p.eid, p.accepts_system(false), p.info.chat_colors, g.op_level_of(&p.name) >= 2)
            }) else {
                continue;
            };
            if !accepts || !is_op || Output::Player(eid) == src.output {
                continue;
            }
            if let Some(p) = g.players[slot].as_mut() {
                if colors {
                    let f = frame_color.get_or_insert_with(|| crate::out::frame(crate::out::system_chat(&msg, false)));
                    p.send_frame(f.clone());
                } else {
                    let f = frame_plain.get_or_insert_with(|| {
                        let mut stripped = msg.clone();
                        stripped.color = None;
                        crate::out::frame(crate::out::system_chat(&stripped, false))
                    });
                    p.send_frame(f.clone());
                }
            }
        }
    }
    if log_cmd {
        tracing::info!("{}", super::render_plain(&msg));
    }
}

/// `CommandSourceStack.sendFailure`: red wrapper around the message.
#[inline]
pub fn send_failure(g: &mut Game, src: &Source, t: &Text) {
    if src.silent {
        return;
    }
    if accepts_failure(g, &src.output) {
        let m = Text::empty().push(t.clone()).color("red");
        output_message(g, &src.output, &m);
    }
}

/// `ComponentUtils.DEFAULT_SEPARATOR`: gray ", ".
pub fn list_sep() -> Text {
    Text::plain(", ").color("gray")
}

/// `ComponentUtils.formatList`: nothing gives an empty component, one
/// element is returned as is, more become children of an empty root with
/// `sep` between them.
pub fn format_list(items: Vec<Text>, sep: &Text) -> Text {
    if items.len() == 1 {
        return items.into_iter().next().unwrap_or_else(Text::empty);
    }
    let mut out = Text::empty();
    for (i, t) in items.into_iter().enumerate() {
        if i > 0 {
            out.extra.push(sep.clone());
        }
        out.extra.push(t);
    }
    out
}
