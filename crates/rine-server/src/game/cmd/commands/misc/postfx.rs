//! /posteffect (`PostEffectCommand`). The list of post effects lives in
//! `Game.cs.postfx` per player UUID and is sent with `ClientboundPostEffectsPacket`
//! whenever it changes.

use super::tracker::Tracker;
use super::{lit, uuid_of};
use crate::game::cmd::{Commands, Ctx};
use rine_command::{CmdError, CmdResult};
use rine_protocol::frame::packet;
use rine_protocol::text::Text;
use rine_protocol::Writer;
use uuid::Uuid;

/// `minecraft:post_effects` in packets.json.
const C_POST_EFFECTS: i32 = 83;

pub fn register(c: &mut Commands) {
    c.exec("posteffect add targets posteffect", add);
    c.exec("posteffect remove targets posteffect", remove);
    c.exec("posteffect clear targets", clear);
    c.exec("posteffect list target", list);
}

/// `ClientboundPostEffectsPacket`: varint count, then the identifiers.
fn packet_for(list: &[String]) -> bytes::BytesMut {
    packet(C_POST_EFFECTS, |b| {
        b.w_varint(list.len() as i32);
        for s in list {
            b.w_str(s);
        }
    })
}

/// Send the current list to one player.
fn push(x: &mut Ctx, slot: usize, uuid: Uuid) {
    let list = x.g.cs.postfx.get(&uuid).cloned().unwrap_or_default();
    let body = packet_for(&list);
    if let Some(p) = x.g.player(slot) {
        p.send(body);
    }
}

fn add(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let id = x.id("posteffect")?.to_string();
    let mut t = Tracker::new();
    for slot in slots {
        let Some(uuid) = uuid_of(x, slot) else { continue };
        let v = x.g.cs.postfx.entry(uuid).or_default();
        let changed = if v.contains(&id) {
            false
        } else {
            v.push(id.clone());
            true
        };
        if changed {
            push(x, slot, uuid);
        }
        t.track_bool(slot, changed);
    }
    t.send(x, Some("commands.posteffect.add.failed"), "commands.posteffect.add.success.single", "commands.posteffect.add.success.multiple", &[lit(&id)])
}

fn remove(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let id = x.id("posteffect")?.to_string();
    let mut t = Tracker::new();
    for slot in slots {
        let Some(uuid) = uuid_of(x, slot) else { continue };
        let changed = match x.g.cs.postfx.get_mut(&uuid) {
            Some(v) => match v.iter().position(|e| *e == id) {
                Some(i) => {
                    v.remove(i);
                    true
                }
                None => false,
            },
            None => false,
        };
        if changed {
            push(x, slot, uuid);
        }
        t.track_bool(slot, changed);
    }
    t.send(x, Some("commands.posteffect.remove.failed"), "commands.posteffect.remove.success.single", "commands.posteffect.remove.success.multiple", &[lit(&id)])
}

fn clear(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let mut t = Tracker::new();
    for slot in slots {
        let Some(uuid) = uuid_of(x, slot) else { continue };
        let changed = match x.g.cs.postfx.get_mut(&uuid) {
            Some(v) if !v.is_empty() => {
                v.clear();
                true
            }
            _ => false,
        };
        if changed {
            push(x, slot, uuid);
        }
        t.track_bool(slot, changed);
    }
    t.send(x, Some("commands.posteffect.clear.failed"), "commands.posteffect.clear.success.single", "commands.posteffect.clear.success.multiple", &[])
}

/// `PostEffectCommand.listPostEffects`: returns the number of effects.
fn list(x: &mut Ctx) -> CmdResult<i32> {
    let slot = x.player("target")?;
    let Some(uuid) = uuid_of(x, slot) else {
        return Err(CmdError::key("argument.entity.notfound.player"));
    };
    let list = x.g.cs.postfx.get(&uuid).cloned().unwrap_or_default();
    let name = x.player_name(slot);
    if list.is_empty() {
        x.success(Text::tr("commands.posteffect.list.empty", vec![name]), false);
    } else {
        let names = list.join(", ");
        x.success(Text::tr("commands.posteffect.list.success", vec![name, lit(list.len()), Text::plain(names)]), false);
    }
    Ok(list.len() as i32)
}
