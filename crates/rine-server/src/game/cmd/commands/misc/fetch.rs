//! `/fetchprofile` (`FetchProfileCommand`).
//!
//! Name and UUID lookups run asynchronously via `MojangClient` off the game
//! tick and deliver their formatted `ResolvableProfile` (with signed skin
//! properties) back to the requesting player or console.

use super::{brackets, lit};
use crate::game::cmd::{Commands, Ctx};
use crate::net::{ProfileQuery, ProfileReply};
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::{click_copy, click_run, Text};
use uuid::Uuid;

pub fn register(c: &mut Commands) {
    c.exec("fetchprofile name name", by_name);
    c.exec("fetchprofile id id", by_id);
    c.exec("fetchprofile entity entity", by_entity);
}

fn snbt_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c => out.push(c),
        }
    }
    out
}

fn encode_profile_snbt(uuid: Uuid, name: &str, props: &[(String, String, Option<String>)]) -> String {
    let u = uuid.as_u128();
    let parts = [(u >> 96) as i32, (u >> 64) as i32, (u >> 32) as i32, u as i32];
    let mut s = format!(
        "{{id:[I;{},{},{},{}],name:\"{}\"",
        parts[0],
        parts[1],
        parts[2],
        parts[3],
        snbt_escape(name)
    );
    if !props.is_empty() {
        s.push_str(",properties:[");
        for (i, (pname, pval, psig)) in props.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            s.push_str(&format!(
                "{{name:\"{}\",value:\"{}\"",
                snbt_escape(pname),
                snbt_escape(pval)
            ));
            if let Some(sig) = psig {
                s.push_str(&format!(",signature:\"{}\"", snbt_escape(sig)));
            }
            s.push('}');
        }
        s.push(']');
    }
    s.push('}');
    s
}

fn profile_action_buttons(name: &str, encoded: &str) -> Text {
    let items = [
        Text::tr("commands.fetchprofile.copy_component", vec![]).on_click(click_copy(encoded.to_string())),
        Text::tr("commands.fetchprofile.give_item", vec![])
            .on_click(click_run(format!("give @s minecraft:player_head[profile={encoded}]"))),
        Text::tr("commands.fetchprofile.summon_mannequin", vec![])
            .on_click(click_run(format!("summon minecraft:mannequin ~ ~ ~ {{profile:{encoded}}}"))),
        Text::tr("commands.fetchprofile.copy_text", vec![Text::plain(name.to_string()).color("white")])
            .on_click(click_copy(name.to_string())),
    ];
    let mut list = Text::empty();
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            list = list.push(Text::plain(" "));
        }
        list = list.push(brackets(item).color("green"));
    }
    list
}

/// Formats an asynchronous `/fetchprofile` reply without touching `Game`.
pub fn format_profile_reply(reply: ProfileReply) -> (Option<usize>, Text) {
    let msg = match (reply.query, reply.result) {
        (ProfileQuery::Name(_), Some(prof)) => {
            let encoded = encode_profile_snbt(prof.uuid, &prof.name, &prof.properties);
            let buttons = profile_action_buttons(&prof.name, &encoded);
            Text::tr("commands.fetchprofile.name.success", vec![lit(prof.name), buttons])
        }
        (ProfileQuery::Name(name), None) => {
            Text::tr("commands.fetchprofile.name.failure", vec![lit(name)]).color("red")
        }
        (ProfileQuery::Uuid(_), Some(prof)) => {
            let encoded = encode_profile_snbt(prof.uuid, &prof.name, &prof.properties);
            let buttons = profile_action_buttons(&prof.name, &encoded);
            Text::tr("commands.fetchprofile.id.success", vec![lit(prof.uuid), buttons])
        }
        (ProfileQuery::Uuid(uuid), None) => {
            Text::tr("commands.fetchprofile.id.failure", vec![lit(uuid)]).color("red")
        }
    };
    (reply.target_slot, msg)
}

/// Vanilla lookup is asynchronous and returns `SINGLE_SUCCESS` immediately.
fn by_name(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.str("name")?.to_string();
    let target_slot = x.src.entity.and_then(|eid| x.g.by_eid.get(&eid).copied());
    if !x.g.request_profile_lookup(target_slot, ProfileQuery::Name(name.clone())) {
        x.failure(Text::tr("commands.fetchprofile.name.failure", vec![lit(name)]));
    }
    Ok(1)
}

fn by_id(x: &mut Ctx) -> CmdResult<i32> {
    let id = match x.arg("id")? {
        Arg::Uuid(v) => Uuid::from_u128(*v),
        _ => return Err(CmdError::key("command.unknown.argument")),
    };
    let target_slot = x.src.entity.and_then(|eid| x.g.by_eid.get(&eid).copied());
    if !x.g.request_profile_lookup(target_slot, ProfileQuery::Uuid(id)) {
        x.failure(Text::tr("commands.fetchprofile.id.failure", vec![lit(id)]));
    }
    Ok(1)
}

/// `printForEntity`: players print their full profile (including skin properties), other entities fail.
fn by_entity(x: &mut Ctx) -> CmdResult<i32> {
    let eid = x.entity("entity")?;
    let Some(&slot) = x.g.by_eid.get(&eid) else {
        return Err(CmdError::tr("commands.fetchprofile.no_profile", vec![x.name_of(eid)]));
    };
    let Some(p) = x.g.players[slot].as_ref() else {
        return Err(CmdError::tr("commands.fetchprofile.no_profile", vec![x.name_of(eid)]));
    };
    let (name, uuid, props) = (p.name.clone(), p.uuid, p.props.clone());
    let encoded = encode_profile_snbt(uuid, &name, &props);
    let list = profile_action_buttons(&name, &encoded);
    let display = x.name_of(eid);
    x.success(Text::tr("commands.fetchprofile.entity.success", vec![display, list]), false);
    Ok(1)
}
