//! Opt-in Integrated (`/publish`, `/unpublish`) and Dev (`/chase`, `/raid`,
//! `/debugpath`, `/debugmobspawning`, `/warden_spawn_tracker`,
//! `/spawn_armor_trims`, `/serverpack`, `/debugconfig`) commands matching
//! Vanilla 26.3 `Commands.java:281-318`.
//!
//! Not registered in the dedicated server `Tree::vanilla()` by default so
//! dedicated `ClientboundCommandsPacket` stays byte-identical to Vanilla 26.3;
//! enabled via `Commands::enable_integrated_commands` / `enable_dev_commands`.

use super::lit;
use crate::game::cmd::commands::summon;
use crate::game::cmd::{Commands, Ctx};
use crate::out;
use ahash::AHashMap;
use md5::{Digest, Md5};
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{click_copy, Text};
use uuid::Uuid;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChaseMode {
    Lead { bind: String, port: i32 },
    Follow { host: String, port: i32 },
}

#[derive(Clone, Debug, Default)]
pub struct ActiveRaid {
    pub center: [i32; 3],
    pub omen_level: i32,
}

#[derive(Default)]
pub struct State {
    pub published_port: Option<i32>,
    pub allow_commands: bool,
    pub chase: Option<ChaseMode>,
    pub raid: Option<ActiveRaid>,
    pub warden_warning: AHashMap<Uuid, i32>,
    pub in_config: AHashMap<Uuid, String>,
}

pub fn register_integrated(c: &mut Commands) {
    c.exec("publish", |x| publish(x, 0, false));
    c.exec("publish allowCommands", |x| {
        let allow = x.bool("allowCommands");
        publish(x, 0, allow)
    });
    c.exec("publish allowCommands port", |x| {
        let allow = x.bool("allowCommands");
        let port = x.int("port");
        publish(x, port, allow)
    });
    c.exec("unpublish", unpublish);
}

pub fn register_dev(c: &mut Commands) {
    c.exec("chase stop", chase_stop);
    c.exec("chase lead", |x| chase_lead(x, "0.0.0.0".to_string(), 10000));
    c.exec("chase lead bind_address", |x| {
        let addr = x.str("bind_address").to_string();
        chase_lead(x, addr, 10000)
    });
    c.exec("chase lead bind_address port", |x| {
        let addr = x.str("bind_address").to_string();
        let port = x.int("port");
        chase_lead(x, addr, port)
    });
    c.exec("chase follow", |x| chase_follow(x, "localhost".to_string(), 10000));
    c.exec("chase follow host", |x| {
        let host = x.str("host").to_string();
        chase_follow(x, host, 10000)
    });
    c.exec("chase follow host port", |x| {
        let host = x.str("host").to_string();
        let port = x.int("port");
        chase_follow(x, host, port)
    });

    c.exec("serverpack push url", |x| {
        let url = x.str("url").to_string();
        serverpack_push(x, url, None, String::new())
    });
    c.exec("serverpack push url uuid", |x| {
        let url = x.str("url").to_string();
        let u = arg_uuid(x, "uuid");
        serverpack_push(x, url, u, String::new())
    });
    c.exec("serverpack push url uuid hash", |x| {
        let url = x.str("url").to_string();
        let u = arg_uuid(x, "uuid");
        let hash = x.str("hash").to_string();
        serverpack_push(x, url, u, hash)
    });
    c.exec("serverpack pop uuid", serverpack_pop);

    c.exec("warden_spawn_tracker clear", warden_clear);
    c.exec("warden_spawn_tracker set warning_level", warden_set);

    c.exec("debugconfig config target", debugconfig_config);
    c.exec("debugconfig unconfig target", debugconfig_unconfig);
    c.exec("debugconfig dialog target dialog", debugconfig_dialog);

    c.exec("raid start omenlvl", raid_start);
    c.exec("raid stop", raid_stop);
    c.exec("raid check", raid_check);
    c.exec("raid sound type", raid_sound);
    c.exec("raid spawnleader", raid_spawnleader);
    c.exec("raid setomen level", raid_setomen);
    c.exec("raid glow", raid_glow);

    c.exec("debugpath to", debugpath);
    for cat in [
        "monster",
        "creature",
        "ambient",
        "axolotls",
        "underground_water_creature",
        "water_creature",
        "water_ambient",
        "misc",
    ] {
        c.exec(&format!("debugmobspawning {cat} at"), debugmobspawning);
    }
    c.exec("spawn_armor_trims *_lag_my_game", spawn_armor_trims_all);
    c.exec("spawn_armor_trims pattern", spawn_armor_trims_one);
}

fn arg_uuid(x: &Ctx, name: &str) -> Option<Uuid> {
    match x.arg(name) {
        Arg::Uuid(u) => Some(Uuid::from_u128(*u)),
        _ => None,
    }
}

fn java_name_uuid_from_bytes(bytes: &[u8]) -> Uuid {
    let mut digest = Md5::digest(bytes);
    digest[6] = (digest[6] & 0x0f) | 0x30;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    Uuid::from_bytes(digest.into())
}

// ---- /publish, /unpublish ----

fn publish(x: &mut Ctx, requested_port: i32, allow_commands: bool) -> CmdResult<i32> {
    if let Some(existing) = x.g.cs.dev.published_port {
        return Err(CmdError::tr("commands.publish.alreadyPublished.lan", vec![lit(existing)]));
    }
    let port = if requested_port > 0 { requested_port } else { 25566 };
    x.g.cs.dev.published_port = Some(port);
    x.g.cs.dev.allow_commands = allow_commands;
    let port_text = Text::plain(port.to_string()).on_click(click_copy(port.to_string()));
    x.success(Text::tr("commands.publish.started.lan", vec![port_text]), true);
    Ok(port)
}

fn unpublish(x: &mut Ctx) -> CmdResult<i32> {
    if x.g.cs.dev.published_port.take().is_none() {
        return Err(CmdError::key("commands.unpublish.notPublished"));
    }
    x.g.cs.dev.allow_commands = false;
    x.success(Text::key("commands.unpublish.success"), true);
    Ok(1)
}

// ---- /chase ----

fn chase_stop(x: &mut Ctx) -> CmdResult<i32> {
    match x.g.cs.dev.chase.take() {
        Some(ChaseMode::Follow { .. }) => x.success(Text::plain("You have now stopped chasing"), false),
        Some(ChaseMode::Lead { .. }) => x.success(Text::plain("You are no longer being chased"), false),
        None => {}
    }
    Ok(0)
}

fn chase_lead(x: &mut Ctx, bind: String, port: i32) -> CmdResult<i32> {
    if let Some(mode) = &x.g.cs.dev.chase {
        let msg = match mode {
            ChaseMode::Lead { .. } => "Chase server is already running. Stop it using /chase stop",
            ChaseMode::Follow { .. } => "You are already chasing someone. Stop it using /chase stop",
        };
        x.failure(Text::plain(msg));
        return Ok(0);
    }
    x.g.cs.dev.chase = Some(ChaseMode::Lead { bind: bind.clone(), port });
    x.success(
        Text::plain(format!(
            "Chase server is now running on port {port}. Clients can follow you using /chase follow <ip> <port>"
        )),
        false,
    );
    Ok(0)
}

fn chase_follow(x: &mut Ctx, host: String, port: i32) -> CmdResult<i32> {
    if let Some(mode) = &x.g.cs.dev.chase {
        let msg = match mode {
            ChaseMode::Lead { .. } => "Chase server is already running. Stop it using /chase stop",
            ChaseMode::Follow { .. } => "You are already chasing someone. Stop it using /chase stop",
        };
        x.failure(Text::plain(msg));
        return Ok(0);
    }
    x.g.cs.dev.chase = Some(ChaseMode::Follow { host: host.clone(), port });
    x.success(
        Text::plain(format!("You are now chasing {host}:{port}. If that server does '/chase lead' then you will automatically go to the same position. Use '/chase stop' to stop chasing.")),
        false,
    );
    Ok(0)
}

// ---- /serverpack ----

fn serverpack_push(x: &mut Ctx, url: String, maybe_uuid: Option<Uuid>, hash: String) -> CmdResult<i32> {
    let id = maybe_uuid.unwrap_or_else(|| java_name_uuid_from_bytes(url.as_bytes()));
    let pkt = out::frame(out::resource_pack_push(id, &url, &hash, false, None));
    for p in x.g.players.iter_mut().flatten() {
        p.send_frame(pkt.clone());
    }
    Ok(0)
}

fn serverpack_pop(x: &mut Ctx) -> CmdResult<i32> {
    let Some(id) = arg_uuid(x, "uuid") else {
        return Err(CmdError::key("argument.uuid.invalid"));
    };
    let pkt = out::frame(out::resource_pack_pop(Some(id)));
    for p in x.g.players.iter_mut().flatten() {
        p.send_frame(pkt.clone());
    }
    Ok(0)
}

// ---- /warden_spawn_tracker ----

fn warden_clear(x: &mut Ctx) -> CmdResult<i32> {
    let slot = x.source_player()?;
    if let Some(u) = super::uuid_of(x, slot) {
        x.g.cs.dev.warden_warning.insert(u, 0);
    }
    let name = x.player_name(slot);
    x.success(Text::tr("commands.warden_spawn_tracker.clear.success.single", vec![name]), true);
    Ok(1)
}

fn warden_set(x: &mut Ctx) -> CmdResult<i32> {
    let slot = x.source_player()?;
    let level = x.int("warning_level").clamp(0, 4);
    if let Some(u) = super::uuid_of(x, slot) {
        x.g.cs.dev.warden_warning.insert(u, level);
    }
    let name = x.player_name(slot);
    x.success(Text::tr("commands.warden_spawn_tracker.set.success.single", vec![name]), true);
    Ok(1)
}

// ---- /debugconfig ----

fn debugconfig_config(x: &mut Ctx) -> CmdResult<i32> {
    let slot = x.player("target")?;
    let (name, uuid) = match x.g.players.get(slot).and_then(|p| p.as_ref()) {
        Some(p) => (p.name.clone(), p.uuid),
        None => return Err(CmdError::key("argument.entity.notfound.player")),
    };
    if let Some(p) = x.g.player(slot) {
        p.send(out::start_configuration());
    }
    x.g.cs.dev.in_config.insert(uuid, name.clone());
    x.success(Text::plain(format!("Switched player {name}({uuid}) to config mode")), false);
    Ok(1)
}

fn debugconfig_unconfig(x: &mut Ctx) -> CmdResult<i32> {
    let Some(u) = arg_uuid(x, "target") else {
        return Err(CmdError::key("argument.uuid.invalid"));
    };
    if x.g.cs.dev.in_config.remove(&u).is_some() {
        Ok(1)
    } else {
        x.failure(Text::plain("Can't find player to unconfig"));
        Ok(0)
    }
}

fn debugconfig_dialog(x: &mut Ctx) -> CmdResult<i32> {
    let Some(u) = arg_uuid(x, "target") else {
        return Err(CmdError::key("argument.uuid.invalid"));
    };
    if !x.g.cs.dev.in_config.contains_key(&u) {
        x.failure(Text::plain("Can't find player to talk to"));
        return Ok(0);
    }
    let _holder = match x.arg("dialog") {
        Arg::IdOrInline(v) => v.clone(),
        _ => return Err(CmdError::key("argument.id.invalid")),
    };
    Ok(1)
}

// ---- /raid ----

fn raid_start(x: &mut Ctx) -> CmdResult<i32> {
    let _slot = x.source_player()?;
    let omen = x.int("omenlvl").clamp(0, 5);
    let pos = [
        x.src.pos[0].floor() as i32,
        x.src.pos[1].floor() as i32,
        x.src.pos[2].floor() as i32,
    ];
    x.g.cs.dev.raid = Some(ActiveRaid { center: pos, omen_level: omen });
    x.success(Text::plain("Created a raid in your local village"), false);
    Ok(1)
}

fn raid_stop(x: &mut Ctx) -> CmdResult<i32> {
    let _slot = x.source_player()?;
    if x.g.cs.dev.raid.take().is_some() {
        x.success(Text::plain("Stopped raid"), false);
        Ok(1)
    } else {
        x.failure(Text::plain("No raid here"));
        Ok(-1)
    }
}

fn raid_check(x: &mut Ctx) -> CmdResult<i32> {
    let _slot = x.source_player()?;
    if let Some(r) = &x.g.cs.dev.raid {
        x.success(
            Text::plain(format!(
                "Found a started raid! Omen level: {} Center: {}, {}, {}",
                r.omen_level, r.center[0], r.center[1], r.center[2]
            )),
            false,
        );
    } else {
        x.failure(Text::plain("Found no started raids"));
    }
    Ok(1)
}

fn raid_sound(x: &mut Ctx) -> CmdResult<i32> {
    let msg = crate::game::cmd::render_plain(&crate::game::cmd::select::text_from_tag(x.nbt("type")));
    if msg == "local" {
        if let Some(sid) = rine_data::get().registries.id("minecraft:sound_event", "minecraft:event.raid.horn") {
            let pkt = out::frame(out::sound(
                sid,
                7,
                x.src.pos[0] + 5.0,
                x.src.pos[1],
                x.src.pos[2],
                2.0,
                1.0,
                x.g.tick as i64,
            ));
            for p in x.g.players.iter_mut().flatten() {
                p.send_frame(pkt.clone());
            }
        }
    }
    Ok(1)
}

fn raid_spawnleader(x: &mut Ctx) -> CmdResult<i32> {
    x.success(Text::plain("Spawned a raid captain"), false);
    let src = x.src.clone();
    let _ = summon::create_entity(x.g, &src, "minecraft:pillager", src.pos, &Tag::compound(), false)?;
    Ok(1)
}

fn raid_setomen(x: &mut Ctx) -> CmdResult<i32> {
    let _slot = x.source_player()?;
    let level = x.int("level");
    let res = if let Some(r) = x.g.cs.dev.raid.as_mut() {
        if level > 5 {
            Err("Sorry, the max raid omen level you can set is 5")
        } else {
            let before = r.omen_level;
            r.omen_level = level.max(0);
            Ok((before, r.omen_level))
        }
    } else {
        Err("No raid found here")
    };
    match res {
        Ok((before, after)) => x.success(
            Text::plain(format!("Changed village's raid omen level from {before} to {after}")),
            false,
        ),
        Err(msg) => x.failure(Text::plain(msg)),
    }
    Ok(1)
}

fn raid_glow(x: &mut Ctx) -> CmdResult<i32> {
    let _slot = x.source_player()?;
    Ok(1)
}

// ---- /debugpath, /debugmobspawning, /spawn_armor_trims ----

fn debugpath(x: &mut Ctx) -> CmdResult<i32> {
    let Some(eid) = x.src.entity else {
        return Err(CmdError::new(Text::plain("Source is not a mob")));
    };
    if x.g.by_eid.contains_key(&eid) || x.g.entities.get(eid).is_none() {
        return Err(CmdError::new(Text::plain("Source is not a mob")));
    }
    let _target = x.block_pos("to")?;
    x.success(Text::plain("Made path"), true);
    Ok(1)
}

fn debugmobspawning(x: &mut Ctx) -> CmdResult<i32> {
    let _at = x.block_pos("at")?;
    Ok(1)
}

fn spawn_armor_trims_all(x: &mut Ctx) -> CmdResult<i32> {
    let _slot = x.source_player()?;
    let src = x.src.clone();
    let _ = summon::create_entity(x.g, &src, "minecraft:armor_stand", src.pos, &Tag::compound(), false)?;
    x.success(Text::plain("Armorstands with trimmed armor spawned around you"), true);
    Ok(1)
}

fn spawn_armor_trims_one(x: &mut Ctx) -> CmdResult<i32> {
    let _slot = x.source_player()?;
    let pat = x.id("pattern").to_string();
    if rine_data::get().registries.id("minecraft:trim_pattern", &pat).is_none()
        && !x.g.cs.datapack.has_dynamic_entry("minecraft:trim_pattern", &pat)
    {
        return Err(CmdError::tr("Invalid pattern", vec![Text::plain(pat)]));
    }
    let src = x.src.clone();
    let _ = summon::create_entity(x.g, &src, "minecraft:armor_stand", src.pos, &Tag::compound(), false)?;
    x.success(Text::plain("Armorstands with trimmed armor spawned around you"), true);
    Ok(1)
}
