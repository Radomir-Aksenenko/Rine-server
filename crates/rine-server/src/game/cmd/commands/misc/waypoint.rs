//! /waypoint (`WaypointCommand`). Players and living entities with a positive
//! `waypoint_transmit_range` are waypoint transmitters in their own dimension.
//! Icon state (colour, style) lives in `Game.cs.waypoint` per entity UUID; a
//! change is sent as UNTRACK then TRACK to players in the same dimension when
//! the `locator_bar` game rule is enabled.

use super::{hex_rgb, lit};
use crate::game::cmd::rules::IDX_LOCATOR_BAR;
use crate::game::cmd::select;
use crate::game::cmd::{Commands, Ctx};
use crate::game::Game;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::frame::packet;
use rine_protocol::text::{click_suggest, hover_text, Text};
use rine_protocol::Writer;
use rine_world::DimensionId;
use uuid::Uuid;

/// `minecraft:waypoint` in packets.json.
const C_WAYPOINT: i32 = 141;
const OP_TRACK: i32 = 0;
const OP_UNTRACK: i32 = 1;
/// `TrackedWaypoint.Type.VEC3I` (ordinal 1) and `EMPTY` (ordinal 0).
const TYPE_EMPTY: i32 = 0;
const TYPE_VEC3I: i32 = 1;
const DEFAULT_STYLE: &str = "minecraft:default";

/// `TeamColor` in ordinal order, with its `rgb()` value.
const TEAM_COLORS: [(&str, i32); 16] = [
    ("black", 0x000000),
    ("dark_blue", 0x0000AA),
    ("dark_green", 0x00AA00),
    ("dark_aqua", 0x00AAAA),
    ("dark_red", 0xAA0000),
    ("dark_purple", 0xAA00AA),
    ("gold", 0xFFAA00),
    ("gray", 0xAAAAAA),
    ("dark_gray", 0x555555),
    ("blue", 0x5555FF),
    ("green", 0x55FF55),
    ("aqua", 0x55FFFF),
    ("red", 0xFF5555),
    ("light_purple", 0xFF55FF),
    ("yellow", 0xFFFF55),
    ("white", 0xFFFFFF),
];

pub use crate::game::cmd::commands::WaypointIcon as Icon;

pub fn register(c: &mut Commands) {
    c.exec("waypoint list", list);
    c.exec("waypoint modify waypoint color color", set_team_color);
    c.exec("waypoint modify waypoint color hex color", set_hex_color);
    c.exec("waypoint modify waypoint color reset", reset_color);
    c.exec("waypoint modify waypoint style reset", reset_style);
    c.exec("waypoint modify waypoint style set style", set_style);
}

/// Icon of an entity in `g`, default when never changed.
pub fn icon_of(g: &Game, uuid: Uuid) -> Icon {
    g.cs.waypoint.get(&uuid).cloned().unwrap_or_default()
}

fn update(g: &mut Game, uuid: Uuid, f: impl FnOnce(&mut Icon)) -> Icon {
    let icon = g.cs.waypoint.entry(uuid).or_default();
    f(icon);
    icon.clone()
}

/// `ClientboundTrackedWaypointPacket`. Vec3i waypoints carry their block
/// position; UNTRACK carries an empty waypoint with the same identifier.
fn packet_for(op: i32, uuid: Uuid, icon: &Icon, pos: [i32; 3]) -> bytes::BytesMut {
    packet(C_WAYPOINT, |b| {
        b.w_varint(op);
        // Either<UUID, String>: left
        b.w_bool(true);
        b.w_uuid(uuid);
        // Waypoint.Icon: style key, optional RGB colour
        b.w_str(&icon.style);
        match icon.color {
            Some(c) => {
                b.w_bool(true);
                b.w_u8(((c >> 16) & 0xFF) as u8);
                b.w_u8(((c >> 8) & 0xFF) as u8);
                b.w_u8((c & 0xFF) as u8);
            }
            None => b.w_bool(false),
        }
        if op == OP_UNTRACK {
            b.w_varint(TYPE_EMPTY);
        } else {
            b.w_varint(TYPE_VEC3I);
            b.w_varint(pos[0]);
            b.w_varint(pos[1]);
            b.w_varint(pos[2]);
        }
    })
}

/// Re-track a transmitter's waypoint for players in `dim`: `untrackWaypoint` then `trackWaypoint`.
fn retrack(x: &mut Ctx, eid: i32, dim: DimensionId, uuid: Uuid, icon: &Icon) {
    if !x.g.rules.bool_at(IDX_LOCATOR_BAR) {
        return;
    }
    let tx_pos = select::entity_pos(x.g, eid).unwrap_or([0.0, 0.0, 0.0]);
    let pos = [tx_pos[0].floor() as i32, tx_pos[1].floor() as i32, tx_pos[2].floor() as i32];
    let tx_range = x.g.cs.effect.attr_value_by_name(eid, "minecraft:waypoint_transmit_range").unwrap_or(6.0E7);
    let untrack = packet_for(OP_UNTRACK, uuid, &Icon::default(), pos);
    let track = packet_for(OP_TRACK, uuid, icon, pos);
    for s in 0..x.g.players.len() {
        let Some((pdim, peid, ppos)) = x.g.players[s].as_ref().map(|p| (p.dim, p.eid, p.pos)) else { continue };
        if pdim != dim {
            continue;
        }
        let rx_range = x.g.cs.effect.attr_value_by_name(peid, "minecraft:waypoint_receive_range").unwrap_or(6.0E7);
        let max_range = tx_range.min(rx_range);
        let dx = ppos[0] - tx_pos[0];
        let dy = ppos[1] - tx_pos[1];
        let dz = ppos[2] - tx_pos[2];
        let in_range = max_range > 0.0 && (dx * dx + dy * dy + dz * dz) <= max_range * max_range;
        if let Some(p) = x.g.players[s].as_mut() {
            p.send(untrack.clone());
            if in_range {
                p.send(track.clone());
            }
        }
    }
}

/// `WaypointArgument.getWaypoint`: players and living mobs are valid waypoint transmitters.
fn waypoint(x: &mut Ctx) -> CmdResult<(i32, DimensionId, Uuid)> {
    let eid = x.entity("waypoint")?;
    if let Some(&slot) = x.g.by_eid.get(&eid) {
        let Some(p) = x.g.players.get(slot).and_then(|p| p.as_ref()) else {
            return Err(CmdError::key("argument.waypoint.invalid"));
        };
        return Ok((eid, p.dim, p.uuid));
    }
    if let Some(e) = x.g.entities.list.iter().find(|e| !e.removed && e.eid == eid && matches!(e.kind, crate::game::entity::Kind::Mob(_))) {
        return Ok((eid, e.dim, e.uuid));
    }
    Err(CmdError::key("argument.waypoint.invalid"))
}

fn apply(x: &mut Ctx, eid: i32, dim: DimensionId, uuid: Uuid, f: impl FnOnce(&mut Icon)) {
    let icon = update(x.g, uuid, f);
    retrack(x, eid, dim, uuid, &icon);
}

/// `WaypointCommand.listWaypoints`: lists transmitters in the source's dimension.
fn list(x: &mut Ctx) -> CmdResult<i32> {
    let dim_id = x.src.dim_id();
    let dim = dim_id.key();
    let mut transmitters: Vec<(Uuid, String, [i32; 3])> = Vec::new();
    for p in x.g.players.iter().flatten() {
        if p.dim == dim_id {
            transmitters.push((
                p.uuid,
                p.name.clone(),
                [p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32],
            ));
        }
    }
    let mob_candidates: Vec<(i32, Uuid, [i32; 3])> = x
        .g
        .entities
        .list
        .iter()
        .filter(|e| !e.removed && e.dim == dim_id && matches!(e.kind, crate::game::entity::Kind::Mob(_)))
        .filter(|e| {
            let range = x.g.cs.effect.attr_value_by_name(e.eid, "minecraft:waypoint_transmit_range").unwrap_or(0.0);
            range > 0.0 || x.g.cs.waypoint.contains_key(&e.uuid)
        })
        .map(|e| (e.eid, e.uuid, [e.pos[0].floor() as i32, e.pos[1].floor() as i32, e.pos[2].floor() as i32]))
        .collect();
    for (eid, uuid, pos) in mob_candidates {
        let name = x.name_of(eid).plain_string();
        transmitters.push((uuid, name, pos));
    }
    if transmitters.is_empty() {
        x.success(Text::tr("commands.waypoint.list.empty", vec![Text::plain(dim)]), false);
        return Ok(0);
    }
    let mut names = Text::empty();
    for (i, (uuid, name, [bx, by, bz])) in transmitters.iter().enumerate() {
        if i > 0 {
            names = names.push(Text::plain(", ").color("gray"));
        }
        let colour = icon_of(x.g, *uuid).color.map(hex_rgb).unwrap_or_else(|| "#FFFFFF".to_string());
        let entry = Text::plain(name.clone())
            .color(colour)
            .on_click(click_suggest(format!("/execute in {dim} run tp @s {bx} {by} {bz}")))
            .on_hover(hover_text(&Text::key("chat.coordinates.tooltip")));
        names = names.push(entry);
    }
    let count = transmitters.len();
    x.success(Text::tr("commands.waypoint.list.success", vec![lit(count), Text::plain(dim), names]), false);
    Ok(count as i32)
}

fn set_team_color(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, dim, uuid) = waypoint(x)?;
    let idx = match x.arg("color")? {
        Arg::Color(v) => *v as usize,
        _ => return Err(CmdError::key("command.unknown.argument")),
    };
    let (name, rgb) = TEAM_COLORS[idx.min(15)];
    apply(x, eid, dim, uuid, |i| i.color = Some(rgb));
    x.success(Text::tr("commands.waypoint.modify.color", vec![Text::plain(name).color(hex_rgb(rgb))]), false);
    Ok(0)
}

fn set_hex_color(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, dim, uuid) = waypoint(x)?;
    let rgb = match x.arg("color")? {
        Arg::HexColor(v) => *v & 0xFF_FFFF,
        _ => return Err(CmdError::key("command.unknown.argument")),
    };
    apply(x, eid, dim, uuid, |i| i.color = Some(rgb));
    let digits = format!("{rgb:06X}");
    x.success(Text::tr("commands.waypoint.modify.color", vec![Text::plain(digits).color(hex_rgb(rgb))]), false);
    Ok(0)
}

fn reset_color(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, dim, uuid) = waypoint(x)?;
    apply(x, eid, dim, uuid, |i| i.color = None);
    x.success(Text::key("commands.waypoint.modify.color.reset"), false);
    Ok(0)
}

fn reset_style(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, dim, uuid) = waypoint(x)?;
    apply(x, eid, dim, uuid, |i| i.style = DEFAULT_STYLE.to_string());
    x.success(Text::key("commands.waypoint.modify.style"), false);
    Ok(0)
}

fn set_style(x: &mut Ctx) -> CmdResult<i32> {
    let (eid, dim, uuid) = waypoint(x)?;
    let style = x.id("style")?.to_string();
    apply(x, eid, dim, uuid, |i| i.style = style);
    x.success(Text::key("commands.waypoint.modify.style"), false);
    Ok(0)
}
