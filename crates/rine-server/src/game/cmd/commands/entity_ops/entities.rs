//! /kill, /tag, /damage, /ride, /swing (`KillCommand`, `TagCommand`,
//! `DamageCommand`, `RideCommand`, `SwingCommand`).

use crate::game::cmd::{lit, Commands, Ctx};
use crate::game::interact;
use crate::game::Game;
use crate::out;
use rine_command::error::java_float;
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::Text;
use rine_protocol::Writer;
use std::collections::BTreeSet;

/// `ClientboundSwingAnimationPacket` (`minecraft:swing_animation`).
const C_SWING_ANIMATION: i32 = rine_protocol::ids::play::C_SWING_ANIMATION;

/// `Entity.MAX_ENTITY_TAG_COUNT` (SizeLimitedSet bound).
const MAX_TAGS: usize = 1024;

pub fn register(c: &mut Commands) {
    c.exec("kill", |x| {
        let eid = x.source_entity()?;
        kill(x, vec![eid])
    });
    c.exec("kill targets", |x| {
        let targets = x.entities("targets")?;
        kill(x, targets)
    });

    c.exec("tag targets add name", |x| {
        let targets = x.entities("targets")?;
        let name = x.str("name")?.to_string();
        tag_add(x, targets, &name)
    });
    c.exec("tag targets remove name", |x| {
        let targets = x.entities("targets")?;
        let name = x.str("name")?.to_string();
        tag_remove(x, targets, &name)
    });
    c.exec("tag targets list", |x| {
        let targets = x.entities("targets")?;
        tag_list(x, targets)
    });

    c.exec("damage target amount", |x| do_damage(x, "generic", None, None, None));
    c.exec("damage target amount damageType", |x| {
        let cause = damage_cause(x)?;
        do_damage(x, &cause, None, None, None)
    });
    c.exec("damage target amount damageType at location", |x| {
        let loc = x.vec3("location")?;
        let cause = damage_cause(x)?;
        do_damage(x, &cause, Some(loc), None, None)
    });
    c.exec("damage target amount damageType by entity", |x| {
        let direct = x.entity("entity")?;
        let cause = damage_cause(x)?;
        do_damage(x, &cause, None, Some(direct), Some(direct))
    });
    c.exec("damage target amount damageType by entity from cause", |x| {
        let direct = x.entity("entity")?;
        let attacker = x.entity("cause")?;
        let cause = damage_cause(x)?;
        do_damage(x, &cause, None, Some(direct), Some(attacker))
    });

    c.exec("ride target mount vehicle", |x| {
        let target = x.entity("target")?;
        let vehicle = x.entity("vehicle")?;
        mount(x, target, vehicle)
    });
    c.exec("ride target dismount", |x| {
        let target = x.entity("target")?;
        if !crate::game::entity::ai::effects::dismount_entity(&mut x.g.entities, target) {
            return Err(CmdError::tr("commands.ride.not_riding", vec![x.name_of(target)]));
        }
        x.success(Text::tr("commands.ride.dismount.success", vec![x.name_of(target)]), true);
        Ok(1)
    });

    c.exec("swing", |x| {
        let eid = x.source_entity()?;
        swing(x, vec![eid], 0, 1, 6)
    });
    c.exec("swing targets", |x| {
        let targets = x.entities("targets")?;
        swing(x, targets, 0, 1, 6)
    });
    c.exec("swing targets mainhand", |x| {
        let targets = x.entities("targets")?;
        swing(x, targets, 0, 1, 6)
    });
    c.exec("swing targets offhand", |x| {
        let targets = x.entities("targets")?;
        swing(x, targets, 1, 1, 6)
    });
    c.exec("swing targets mainhand animation", |x| {
        let targets = x.entities("targets")?;
        let anim = x.enum_("animation")?;
        swing(x, targets, 0, anim, 6)
    });
    c.exec("swing targets offhand animation", |x| {
        let targets = x.entities("targets")?;
        let anim = x.enum_("animation")?;
        swing(x, targets, 1, anim, 6)
    });
    c.exec("swing targets mainhand animation duration", |x| {
        let targets = x.entities("targets")?;
        let anim = x.enum_("animation")?;
        let dur = x.int("duration")?;
        swing(x, targets, 0, anim, dur)
    });
    c.exec("swing targets offhand animation duration", |x| {
        let targets = x.entities("targets")?;
        let anim = x.enum_("animation")?;
        let dur = x.int("duration")?;
        swing(x, targets, 1, anim, dur)
    });
}

/// `CommandResponseTracker` for (element, value) pairs: the non-zero
/// elements decide between the single and the multiple message.
fn nonzero(v: &[(i32, bool)]) -> Vec<i32> {
    v.iter().filter(|(_, b)| *b).map(|(e, _)| *e).collect()
}

/// `KillCommand.kill`. Players die through the damage path with the
/// `generic_kill` type; other entities are removed.
fn kill(x: &mut Ctx, eids: Vec<i32>) -> CmdResult<i32> {
    let single_name = if eids.len() == 1 { Some(x.name_of(eids[0])) } else { None };
    for &e in &eids {
        kill_one(x.g, e);
    }
    let n = eids.len();
    let t = match single_name {
        Some(name) => Text::tr("commands.kill.success.single", vec![name]),
        None => Text::tr("commands.kill.success.multiple", vec![lit(n)]),
    };
    x.success(t, true);
    Ok(n as i32)
}

fn kill_one(g: &mut Game, eid: i32) {
    if let Some(&slot) = g.by_eid.get(&eid) {
        // LivingEntity.kill uses generic_kill, which ignores creative and
        // spectator invulnerability: lift the mode check for this hit only.
        let Some(p) = g.player(slot) else { return };
        let saved = p.gamemode;
        p.gamemode = 0;
        interact::damage(g, slot, f32::MAX, "generic_kill");
        if let Some(p) = g.player(slot) {
            p.gamemode = saved;
        }
    } else if let Some(i) = g.entities.slot_of(eid) {
        let is_mob = matches!(g.entities.list[i].kind, crate::game::entity::Kind::Mob(_));
        if is_mob {
            if let crate::game::entity::Kind::Mob(m) = &mut g.entities.list[i].kind {
                m.hurt_cooldown = 0;
            }
            crate::game::entity::ai::systems::effects::hurt_mob_by_idx(g, i, f32::MAX, "generic_kill", 0, None);
        } else {
            g.entities.list[i].removed = true;
            g.ent_meta.remove(&eid);
        }
    }
}

/// `EntitySelector` tags of an entity, in insertion order.
fn tags_of(g: &Game, eid: i32) -> Vec<String> {
    g.ent_meta.get(&eid).map(|m| m.tags.clone()).unwrap_or_default()
}

/// `formatList(tags)`: sorted, green names, gray ", " separators.
fn format_tags(tags: &BTreeSet<String>) -> Text {
    let items = tags.iter().map(|n| Text::plain(n.clone()).color("green")).collect();
    crate::game::cmd::feedback::format_list(items, &crate::game::cmd::feedback::list_sep())
}

/// `Entity.addTag`: false when present or the set is full.
fn add_tag(g: &mut Game, eid: i32, name: &str) -> bool {
    let meta = g.ent_meta.entry(eid).or_default();
    if meta.tags.len() >= MAX_TAGS || meta.tags.iter().any(|t| t == name) {
        return false;
    }
    meta.tags.push(name.to_string());
    true
}

fn remove_tag(g: &mut Game, eid: i32, name: &str) -> bool {
    match g.ent_meta.get_mut(&eid) {
        Some(m) => match m.tags.iter().position(|t| t == name) {
            Some(i) => {
                m.tags.remove(i);
                true
            }
            None => false,
        },
        None => false,
    }
}

/// `TagCommand.addTag`.
fn tag_add(x: &mut Ctx, targets: Vec<i32>, name: &str) -> CmdResult<i32> {
    let mut resp = Vec::with_capacity(targets.len());
    for &e in &targets {
        resp.push((e, add_tag(x.g, e, name)));
    }
    let changed = nonzero(&resp);
    if changed.is_empty() {
        return Err(CmdError::key("commands.tag.add.failed"));
    }
    let t = if changed.len() == 1 {
        Text::tr("commands.tag.add.success.single", vec![lit(name), x.name_of(changed[0])])
    } else {
        Text::tr("commands.tag.add.success.multiple", vec![lit(name), lit(changed.len())])
    };
    x.success(t, true);
    Ok(changed.len() as i32)
}

/// `TagCommand.removeTag`.
fn tag_remove(x: &mut Ctx, targets: Vec<i32>, name: &str) -> CmdResult<i32> {
    let mut resp = Vec::with_capacity(targets.len());
    for &e in &targets {
        resp.push((e, remove_tag(x.g, e, name)));
    }
    let changed = nonzero(&resp);
    if changed.is_empty() {
        return Err(CmdError::key("commands.tag.remove.failed"));
    }
    let t = if changed.len() == 1 {
        Text::tr("commands.tag.remove.success.single", vec![lit(name), x.name_of(changed[0])])
    } else {
        Text::tr("commands.tag.remove.success.multiple", vec![lit(name), lit(changed.len())])
    };
    x.success(t, true);
    Ok(changed.len() as i32)
}

/// `TagCommand.listTags`. Mirrors the tracker: the "no tags" message counts
/// non-zero elements, which is 0 when nothing has a tag.
fn tag_list(x: &mut Ctx, targets: Vec<i32>) -> CmdResult<i32> {
    let mut all = BTreeSet::new();
    let mut resp = Vec::with_capacity(targets.len());
    for &e in &targets {
        let tags = tags_of(x.g, e);
        resp.push((e, !tags.is_empty()));
        all.extend(tags);
    }
    let nz = nonzero(&resp);
    if all.is_empty() {
        let t = if nz.len() == 1 {
            Text::tr("commands.tag.list.single.empty", vec![x.name_of(nz[0])])
        } else {
            Text::tr("commands.tag.list.multiple.empty", vec![lit(nz.len())])
        };
        x.success(t, false);
    } else {
        let t = if nz.len() == 1 {
            Text::tr("commands.tag.list.single.success", vec![x.name_of(nz[0]), lit(all.len()), format_tags(&all)])
        } else {
            Text::tr("commands.tag.list.multiple.success", vec![lit(nz.len()), lit(all.len()), format_tags(&all)])
        };
        x.success(t, false);
    }
    Ok(all.len() as i32)
}

/// Damage type name (`namespace:path` without the `minecraft:` prefix).
fn damage_cause(x: &Ctx) -> CmdResult<String> {
    let id = x.id("damageType")?;
    Ok(id.strip_prefix("minecraft:").unwrap_or(id).to_string())
}

pub(crate) fn static_damage_cause(cause: &str) -> &'static str {
    match cause {
        "arrow" => "arrow",
        "bad_respawn_point" => "bad_respawn_point",
        "cactus" => "cactus",
        "campfire" => "campfire",
        "cramming" => "cramming",
        "dragon_breath" => "dragon_breath",
        "drown" => "drown",
        "dry_out" => "dry_out",
        "ender_pearl" => "ender_pearl",
        "explosion" => "explosion",
        "fall" => "fall",
        "falling_anvil" => "falling_anvil",
        "falling_block" => "falling_block",
        "falling_stalactite" => "falling_stalactite",
        "fireball" => "fireball",
        "fireworks" => "fireworks",
        "fly_into_wall" => "fly_into_wall",
        "freeze" => "freeze",
        "generic" => "generic",
        "generic_kill" => "generic_kill",
        "hot_floor" => "hot_floor",
        "in_fire" => "in_fire",
        "in_wall" => "in_wall",
        "indirect_magic" => "indirect_magic",
        "lava" => "lava",
        "lightning_bolt" => "lightning_bolt",
        "mace_smash" => "mace_smash",
        "magic" => "magic",
        "mob_attack" => "mob_attack",
        "mob_attack_no_aggro" => "mob_attack_no_aggro",
        "mob_projectile" => "mob_projectile",
        "on_fire" => "on_fire",
        "out_of_world" => "out_of_world",
        "outside_border" => "outside_border",
        "player_attack" => "player_attack",
        "player_explosion" => "player_explosion",
        "sonic_boom" => "sonic_boom",
        "spear" => "spear",
        "spit" => "spit",
        "stalagmite" => "stalagmite",
        "starve" => "starve",
        "sting" => "sting",
        "sweet_berry_bush" => "sweet_berry_bush",
        "thorns" => "thorns",
        "thrown" => "thrown",
        "trident" => "trident",
        "unattributed_fireball" => "unattributed_fireball",
        "wind_charge" => "wind_charge",
        "wither" => "wither",
        "wither_skull" => "wither_skull",
        "" => "generic",
        custom => {
            use ahash::AHashSet;
            use std::sync::{Mutex, OnceLock};
            static CUSTOM_CAUSES: OnceLock<Mutex<AHashSet<&'static str>>> = OnceLock::new();
            let set = CUSTOM_CAUSES.get_or_init(|| Mutex::new(AHashSet::new()));
            if let Ok(mut guard) = set.lock() {
                if let Some(&existing) = guard.get(custom) {
                    return existing;
                }
                if guard.len() < 1024 {
                    let leaked: &'static str = Box::leak(custom.to_string().into_boxed_str());
                    guard.insert(leaked);
                    return leaked;
                }
            }
            "generic"
        }
    }
}

/// `DamageCommand.damage`: hurts players and living mobs with full `at`/`by`/`from` source metadata.
fn do_damage(
    x: &mut Ctx,
    cause: &str,
    source_pos: Option<[f64; 3]>,
    direct_eid: Option<i32>,
    cause_eid: Option<i32>,
) -> CmdResult<i32> {
    let target = x.entity("target")?;
    let amount = x.float("amount")?;
    let effective_pos = source_pos
        .or_else(|| direct_eid.and_then(|id| crate::game::cmd::select::entity_pos(x.g, id)))
        .or_else(|| cause_eid.and_then(|id| crate::game::cmd::select::entity_pos(x.g, id)));
    let applied = if let Some(&s) = x.g.by_eid.get(&target) {
        if direct_eid.is_some() || cause_eid.is_some() {
            interact::damage_with_source(x.g, s, amount, cause, cause_eid, direct_eid, effective_pos)
        } else if let Some(pos) = source_pos {
            interact::damage_at(x.g, s, amount, cause, pos)
        } else {
            interact::damage(x.g, s, amount, cause)
        }
    } else if let Some(midx) = x.g.entities.slot_of(target) {
        let owner = cause_eid.or(direct_eid).unwrap_or(0);
        crate::game::entity::ai::systems::effects::hurt_mob_by_idx(
            x.g,
            midx,
            amount,
            static_damage_cause(cause),
            owner,
            effective_pos,
        )
    } else {
        false
    };
    if !applied {
        return Err(CmdError::key("commands.damage.invulnerable"));
    }
    let name = x.name_of(target);
    x.success(Text::tr("commands.damage.success", vec![lit(java_float(amount)), name]), true);
    Ok(1)
}

/// `RideCommand.mount`: vanilla `startRiding(vehicle, true, true)` for non-player vehicles.
fn mount(x: &mut Ctx, target: i32, vehicle: i32) -> CmdResult<i32> {
    // rideCommandAllowPlayerAsVehicle defaults to false
    if x.g.by_eid.contains_key(&vehicle) {
        return Err(CmdError::key("commands.ride.mount.failure.cant_ride_players"));
    }
    if target == vehicle {
        return Err(CmdError::key("commands.ride.mount.failure.loop"));
    }
    let by_eid = &x.g.by_eid;
    if !crate::game::entity::ai::effects::mount_entity(&mut x.g.entities, |id| by_eid.contains_key(&id), target, vehicle) {
        return Err(CmdError::tr("commands.ride.mount.failure.generic", vec![x.name_of(target), x.name_of(vehicle)]));
    }
    x.success(Text::tr("commands.ride.mount.success", vec![x.name_of(target), x.name_of(vehicle)]), true);
    Ok(1)
}

/// `SwingCommand.swing`: all living entities (players and simulated mobs) swing.
fn swing(x: &mut Ctx, targets: Vec<i32>, hand: i32, anim: u8, dur: i32) -> CmdResult<i32> {
    let mut tracked = Vec::new();
    for &e in &targets {
        let is_living = x.g.by_eid.contains_key(&e)
            || x.g
                .entities
                .get(e)
                .is_some_and(|ent| !ent.removed && matches!(ent.kind, crate::game::entity::Kind::Mob(_)));
        if !is_living {
            continue;
        }
        send_swing(x.g, e, hand, anim, dur);
        tracked.push(e);
    }
    if tracked.is_empty() {
        return Err(CmdError::key("commands.swing.failed.notliving"));
    }
    let t = if tracked.len() == 1 {
        Text::tr("commands.swing.success.single", vec![x.name_of(tracked[0])])
    } else {
        Text::tr("commands.swing.success.multiple", vec![lit(tracked.len())])
    };
    x.success(t, true);
    Ok(tracked.len() as i32)
}

/// Swing packet to the swinging entity and everyone tracking it.
fn send_swing(g: &mut Game, eid: i32, hand: i32, anim: u8, dur: i32) {
    let f = out::frame(rine_protocol::frame::packet(C_SWING_ANIMATION, |b| {
        b.w_varint(eid);
        b.w_varint(hand);
        b.w_varint(anim as i32);
        b.w_varint(dur);
    }));
    crate::game::track::send_to_trackers(g, eid, &f);
    if let Some(&slot) = g.by_eid.get(&eid) {
        if let Some(p) = g.player(slot) {
            if !p.tracked.contains(&eid) {
                p.out.push(f);
            }
        }
    } else {
        // Broadcast standard C_ANIMATE swing action (0 = mainhand, 3 = offhand) for living mobs.
        let action: u8 = if hand == 0 { 0 } else { 3 };
        let af = out::frame(out::animate(eid, action));
        crate::game::track::send_to_trackers(g, eid, &af);
    }
}

#[cfg(test)]
mod batch2_tests {
    use crate::game::cmd::commands::sound::encode_particle_options;
    use crate::game::cmd::commands::summon;
    use crate::game::cmd::exec;
    use crate::game::cmd::select::{resolve_text, text_from_tag};
    use crate::game::cmd::source::Source;
    use crate::game::entity::Kind;
    use crate::game::player::Player;
    use crate::net::{ClientInfo, NewPlayer};
    use crate::stack::Stack;
    use rine_command::args::misc::parse_particle;
    use rine_command::Reader;
    use rine_protocol::nbt::Tag;
    use rine_protocol::BlockPos;
    use rine_world::{ChunkPos, DimensionId};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;
    use uuid::Uuid;

    fn add_player(g: &mut crate::game::Game, name: &str, pos: [f64; 3], dim: DimensionId) -> usize {
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let slot = g.players.len();
        let eid = g.alloc_eid();
        let uuid = Uuid::new_v3(&Uuid::NAMESPACE_OID, name.as_bytes());
        let np = NewPlayer {
            name: name.to_string(),
            uuid,
            properties: Vec::new(),
            info: ClientInfo::default(),
            inbound: in_rx,
            outbound: out_tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            addr: "127.0.0.1:0".parse().unwrap(),
            saved: None,
        };
        let mut p = Player::new(np, slot, eid, pos, 0, 8);
        p.dim = dim;
        g.ops.push(name.to_string());
        g.by_eid.insert(eid, slot);
        g.players.push(Some(p));
        slot
    }

    fn run_val(g: &mut crate::game::Game, src: Source, cmd: &str) -> (bool, i32) {
        let res = Arc::new(std::sync::Mutex::new((false, 0i32)));
        let res2 = res.clone();
        let mut s = src;
        s.callback = Some(Arc::new(move |_g, ok, v| {
            *res2.lock().unwrap() = (ok, v);
        }));
        let ch = g.cmds.parse(cmd, s.level).expect("parse cmd");
        exec::in_context(g, |g| exec::queue_command(g, Arc::from(cmd), ch, s, None));
        let out = *res.lock().unwrap();
        out
    }

    fn run_console(g: &mut crate::game::Game, cmd: &str) -> (bool, i32) {
        let s = Source::console(g);
        run_val(g, s, cmd)
    }

    #[test]
    fn damage_kill_enchant_execute_on_selectors_text_and_particles() {
        let mut g = crate::game::redstone::game_tests::setup("cmd-batch2");
        g.world.ensure_chunk(ChunkPos::new(0, 0), 0);
        g.world.ensure_chunk(ChunkPos::new(-2, -2), 0);
        g.dim_world_mut(DimensionId::Nether).ensure_chunk(ChunkPos::new(0, 0), 0);
        let pslot = add_player(&mut g, "Alex", [2.5, 64.0, 2.5], DimensionId::Overworld);
        let peid = g.players[pslot].as_ref().unwrap().eid;

        // 1. `/damage` on mob with `by` source
        let csrc = Source::console(&g);
        let z_eid = summon::create_entity(&mut g, &csrc, "minecraft:zombie", [3.5, 64.0, 2.5], &Tag::compound(), false).unwrap();
        let mob_hp = |g: &crate::game::Game, eid: i32| -> f32 {
            let e = g.entities.list.iter().find(|e| e.eid == eid).unwrap();
            match &e.kind { Kind::Mob(m) => m.health, _ => 0.0 }
        };
        let hp_before = mob_hp(&g, z_eid);
        let (ok, _) = run_console(&mut g, "damage @e[type=zombie,limit=1] 5 player_attack by @p");
        assert!(ok, "/damage on zombie should succeed");
        assert!(mob_hp(&g, z_eid) < hp_before, "zombie health should decrease after /damage");

        // 2. `/kill` on pig triggers mob death and drops loot when mob_drops=true
        let csrc = Source::console(&g);
        let pig_eid = summon::create_entity(&mut g, &csrc, "minecraft:pig", [4.5, 64.0, 2.5], &Tag::compound(), false).unwrap();
        let items_before = g.entities.list.len();
        let (ok, _) = run_console(&mut g, "kill @e[type=pig]");
        assert!(ok, "/kill @e[type=pig] should succeed");
        let pig_e = g.entities.list.iter().find(|e| e.eid == pig_eid).unwrap();
        let pig_dead = pig_e.removed || matches!(&pig_e.kind, Kind::Mob(m) if m.health <= 0.0 || m.death_time > 0);
        assert!(pig_dead, "pig must enter death state");
        assert!(g.entities.list.len() > items_before, "pig should drop porkchop loot on /kill");

        // 3. `/enchant` validation: max level, incompatible item, exclusive conflict, living mob
        let stick = rine_data::get().items.by_name("minecraft:stick").unwrap().id;
        let sword = rine_data::get().items.by_name("minecraft:diamond_sword").unwrap().id;
        g.players[pslot].as_mut().unwrap().inv.slots[36] = Stack::new(stick, 1);
        g.players[pslot].as_mut().unwrap().held = 0;
        let psrc = Source::player(&g, pslot).unwrap();
        assert!(!run_val(&mut g, psrc.clone(), "enchant @s sharpness 1").0, "sharpness on stick must fail");
        g.players[pslot].as_mut().unwrap().inv.slots[36] = Stack::new(sword, 1);
        assert!(!run_val(&mut g, psrc.clone(), "enchant @s sharpness 10").0, "sharpness 10 (>5) must fail");
        assert!(run_val(&mut g, psrc.clone(), "enchant @s sharpness 5").0, "sharpness 5 on diamond sword must succeed");
        assert!(!run_val(&mut g, psrc.clone(), "enchant @s smite 1").0, "smite conflicts with sharpness");
        // Enchant living mob mainhand
        let z_idx = g.entities.slot_of(z_eid).unwrap();
        if let Kind::Mob(m) = &mut g.entities.list[z_idx].kind {
            m.equip.get_or_insert_with(Default::default).slots[0] = Stack::new(sword, 1);
        }
        assert!(run_console(&mut g, "enchant @e[type=zombie,limit=1] sharpness 2").0);

        // 4. Selector `advancements=`
        assert!(!run_console(&mut g, "execute if entity @a[advancements={minecraft:story/root=true}]").0);
        assert!(run_console(&mut g, "advancement grant Alex only minecraft:story/root").0);
        assert!(run_console(&mut g, "execute if entity @a[advancements={minecraft:story/root=true}]").0);

        // 5. Selector negative coords `(-16.1, 64, -16.1)` across chunk boundary
        let csrc = Source::console(&g);
        let _cow_eid = summon::create_entity(&mut g, &csrc, "minecraft:cow", [-16.1, 64.0, -16.1], &Tag::compound(), false).unwrap();
        let mut neg_src = Source::console(&g);
        neg_src.pos = [-16.1, 64.0, -16.1];
        let (ok, n) = run_val(&mut g, neg_src, "execute if entity @e[type=cow,distance=..3]");
        assert!(ok && n == 1, "negative-coord selector must find cow at (-16.1, 64, -16.1)");

        // 6. `execute on vehicle` and `execute on passengers`
        let csrc = Source::console(&g);
        let horse_eid = summon::create_entity(&mut g, &csrc, "minecraft:horse", [2.5, 64.0, 2.5], &Tag::compound(), false).unwrap();
        assert!(crate::game::entity::ai::effects::mount_entity(&mut g.entities, |id| id == peid, peid, horse_eid));
        let (ok_veh, _) = run_console(&mut g, "execute as @p on vehicle if entity @s[type=horse]");
        assert!(ok_veh, "execute on vehicle should select mounted horse");
        let (ok_pass, _) = run_console(&mut g, "execute as @e[type=horse,limit=1] on passengers if entity @s[type=player]");
        assert!(ok_pass, "execute on passengers should select riding player");

        // 7. `execute in minecraft:the_nether if block ... chest{...}`
        let chest_st = rine_data::get().blocks.default_state("chest");
        g.dim_world_mut(DimensionId::Nether).set_block(BlockPos::new(1, 64, 1), chest_st);
        let (ok_set, _) = run_console(&mut g, "execute in minecraft:the_nether run data merge block 1 64 1 {CustomName:'\"Vault\"'}");
        assert!(ok_set);
        let (ok_if, _) = run_console(&mut g, "execute in minecraft:the_nether if block 1 64 1 chest{CustomName:'\"Vault\"'}");
        assert!(ok_if, "execute if block NBT in Nether must match");

        // 8. Text `shadow_color` float array & `hover_event` `show_entity` `name` resolution
        let tag = Tag::compound()
            .with("text", Tag::String("hi".into()))
            .with("shadow_color", Tag::List(vec![Tag::Float(1.0), Tag::Float(0.0), Tag::Float(0.0), Tag::Float(1.0)]))
            .with(
                "hover_event",
                Tag::compound()
                    .with("action", Tag::String("show_entity".into()))
                    .with("id", Tag::String("minecraft:pig".into()))
                    .with("uuid", Tag::IntArray(vec![0, 0, 0, 0]))
                    .with("name", Tag::compound().with("selector", Tag::String("@s".into()))),
            );
        let txt = text_from_tag(&tag);
        assert_eq!(txt.shadow_color, Some(0xFFFF_0000u32 as i32));
        let psrc2 = Source::player(&g, pslot).unwrap();
        let resolved = resolve_text(&g, &psrc2, &txt, Some(peid), 0).unwrap();
        let hover = resolved.hover.expect("hover_event preserved");
        let resolved_name = hover.get("name").expect("resolved show_entity name");
        assert!(format!("{resolved_name:?}").contains("Alex"), "show_entity name selector must resolve to Alex");

        // 9. Parameterized `/particle dust{color:[1.0,0.0,0.0],scale:1.0}`
        let parsed = parse_particle(&mut Reader::new("dust{color:[1.0,0.0,0.0],scale:1.0}")).unwrap();
        let (_, payload) = encode_particle_options(&parsed).unwrap();
        assert_eq!(payload.len(), 8, "dust payload is 4-byte RGB + 4-byte f32 scale");
        assert!(run_val(&mut g, psrc2, "particle dust{color:[1.0,0.0,0.0],scale:1.0} ~ ~ ~ 0 0 0 0 1").0);
    }
}
