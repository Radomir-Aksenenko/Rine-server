//! /summon (`SummonCommand`). Every summonable type spawns; items, TNT and
//! falling blocks are simulated, other types carry their vanilla NBT and base
//! physics (`entity_data`).

use crate::game::cmd::commands::teleport::in_spawnable_bounds;
use crate::game::cmd::source::Source;
use crate::game::cmd::{Commands, Ctx, EntMeta};
use crate::game::entity::{Ent, Kind};
use crate::game::entity_data;
use crate::stack::Stack;
use crate::game::Game;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use uuid::Uuid;

pub fn register(c: &mut Commands) {
    c.exec("summon entity", |x| {
        let pos = x.src.pos;
        let ty = x.id("entity").to_string();
        spawn(x, &ty, pos, Tag::compound(), true)
    });
    c.exec("summon entity pos", |x| {
        let pos = x.vec3("pos");
        let ty = x.id("entity").to_string();
        spawn(x, &ty, pos, Tag::compound(), true)
    });
    c.exec("summon entity pos nbt", |x| {
        let pos = x.vec3("pos");
        let ty = x.id("entity").to_string();
        let nbt = x.nbt("nbt").clone();
        spawn(x, &ty, pos, nbt, false)
    });
}

fn spawn(x: &mut Ctx, ty: &str, pos: [f64; 3], nbt: Tag, finalize: bool) -> CmdResult<i32> {
    let eid = create_entity(x.g, x.src, ty, pos, &nbt, finalize)?;
    let name = x.name_of(eid);
    x.success(Text::tr("commands.summon.success", vec![name]), true);
    Ok(1)
}

/// `SummonCommand.createEntity`: bounds, peaceful check, `Entity.load` of
/// the given NBT on a fresh entity, then snap to the position. `finalize`
/// (`Mob.finalizeSpawn`: random equipment, variants) is not modelled yet.
pub fn create_entity(g: &mut Game, src: &Source, ty: &str, pos: [f64; 3], tag: &Tag, finalize: bool) -> CmdResult<i32> {
    let _ = (src, finalize);
    let types = &rine_data::get().entities;
    let Some(info) = types.by_name(ty) else { return Err(CmdError::key("commands.summon.failed")) };
    if !info.summon {
        return Err(CmdError::tr("entity.not_summonable", vec![Text::plain(format!("minecraft:{}", info.name))]));
    }
    if !in_spawnable_bounds(pos) {
        return Err(CmdError::key("commands.summon.invalidPosition"));
    }
    if !info.peaceful && super::world::difficulty(g) == 0 {
        return Err(CmdError::key("commands.summon.failed.peaceful"));
    }
    let ty = info.id as u16;
    let ids = entity_data::ids();
    let kind = if ty == ids.item {
        Kind::Item { stack: Stack::EMPTY, pickup_delay: 0 }
    } else if ty == ids.tnt {
        Kind::Tnt { fuse: 80 }
    } else if ty == ids.falling_block {
        Kind::Falling { state: 0 }
    } else {
        entity_data::other_kind(ty)
    };
    let eid = g.alloc_eid();
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, kind, pos, [0.0; 3]);
    let mut meta = EntMeta::default();
    entity_data::load(&mut e, &mut meta, tag);
    // snapTo(pos, yRot, xRot)
    e.pos = pos;
    e.sent_pos = pos;
    e.sent_vel = e.vel;
    if let Kind::Mob(m) = &mut e.kind {
        m.y_head_rot = e.rot[0];
        m.y_body_rot = e.rot[0];
        m.sent_rot = e.rot;
        m.sent_head_rot = e.rot[0];
    }
    if let Some(u) = tag.get_uuid("UUID") {
        let used = g.entities.list.iter().any(|x| x.uuid == u) || g.players.iter().flatten().any(|p| p.uuid == u);
        if used {
            return Err(CmdError::key("commands.summon.failed.uuid"));
        }
        e.uuid = u;
    }
    g.entities.spawn(e);
    g.ent_meta.insert(eid, meta);
    Ok(eid)
}
