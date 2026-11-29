//! /advancement (`AdvancementCommands`) and /recipe (`RecipeCommand`).

use super::lit;
use super::tracker::Tracker;
use crate::advancements;
use crate::game::cmd::{Commands, Ctx};
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::Text;

pub fn register(c: &mut Commands) {
    for action in ["grant", "revoke"] {
        for mode in ["only", "from", "until", "through"] {
            c.exec(&format!("advancement {action} targets {mode} advancement"), advancement);
        }
        c.exec(&format!("advancement {action} targets only advancement criterion"), advancement);
        c.exec(&format!("advancement {action} targets everything"), everything);
    }
    c.exec("recipe give targets recipe", recipe_give);
    c.exec("recipe give targets *", recipe_give_all);
    c.exec("recipe take targets recipe", recipe_take);
    c.exec("recipe take targets *", recipe_take_all);
}

/// `AdvancementCommands.Action` for the grant or revoke literal.
fn action(x: &Ctx) -> &'static str {
    x.lit(1)
}

fn lookup_adv(id: &str) -> CmdResult<u16> {
    advancements::registry()
        .by_id(id)
        .ok_or_else(|| CmdError::tr("advancement.advancementNotFound", vec![Text::plain(id.to_string())]))
}

fn msg_keys(grant: bool, single: bool) -> (&'static str, &'static str, &'static str, &'static str) {
    match (grant, single) {
        (true, true) => (
            "commands.advancement.grant.one.to.one.success",
            "commands.advancement.grant.one.to.many.success",
            "commands.advancement.grant.one.to.one.failure",
            "commands.advancement.grant.one.to.many.failure",
        ),
        (false, true) => (
            "commands.advancement.revoke.one.to.one.success",
            "commands.advancement.revoke.one.to.many.success",
            "commands.advancement.revoke.one.to.one.failure",
            "commands.advancement.revoke.one.to.many.failure",
        ),
        (true, false) => (
            "commands.advancement.grant.many.to.one.success",
            "commands.advancement.grant.many.to.many.success",
            "commands.advancement.grant.many.to.one.failure",
            "commands.advancement.grant.many.to.many.failure",
        ),
        (false, false) => (
            "commands.advancement.revoke.many.to.one.success",
            "commands.advancement.revoke.many.to.many.success",
            "commands.advancement.revoke.many.to.one.failure",
            "commands.advancement.revoke.many.to.many.failure",
        ),
    }
}

/// Players first (`EntityArgument.getPlayers`), then the advancement lookup.
fn advancement(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let id = x.id("advancement").to_string();
    let target = lookup_adv(&id)?;
    let grant = action(x) == "grant";
    let reg = advancements::registry();

    if x.has("criterion") {
        let crit_name = x.str("criterion").to_string();
        let def = reg.get(target).ok_or_else(|| CmdError::tr("advancement.advancementNotFound", vec![Text::plain(id)]))?;
        let Some(cidx) = def.criteria_names.iter().position(|n| n == &crit_name) else {
            return Err(CmdError::tr("commands.advancement.criterionNotFound", vec![def.decorated_name(), Text::plain(crit_name)]));
        };
        let mut t = Tracker::new();
        for &slot in &slots {
            let mut changed = 0;
            let mut completed = Vec::new();
            if let Some(p) = x.g.player(slot) {
                if grant {
                    let (ch, comp) = p.advancements.award(target, cidx as u16);
                    if ch {
                        changed = 1;
                    }
                    if let Some(c) = comp {
                        completed.push(c);
                    }
                } else if p.advancements.revoke(target, cidx as u16) {
                    changed = 1;
                }
            }
            x.g.finish_advancements(slot, completed, true);
            t.track(slot, changed);
        }
        let cname = Text::plain(crit_name);
        let aname = def.decorated_name();
        let (ok1, okn, err1, errn) = if grant {
            (
                "commands.advancement.grant.criterion.to.one.success",
                "commands.advancement.grant.criterion.to.many.success",
                "commands.advancement.grant.criterion.to.one.failure",
                "commands.advancement.grant.criterion.to.many.failure",
            )
        } else {
            (
                "commands.advancement.revoke.criterion.to.one.success",
                "commands.advancement.revoke.criterion.to.many.success",
                "commands.advancement.revoke.criterion.to.one.failure",
                "commands.advancement.revoke.criterion.to.many.failure",
            )
        };
        if t.total == 0 {
            return Err(t.fail(x, err1, errn, &[cname, aname]));
        }
        return t.send(x, None, ok1, okn, &[cname, aname]);
    }

    let (parents, children) = match x.lit(3) {
        "from" => (false, true),
        "until" => (true, false),
        "through" => (true, true),
        _ => (false, false),
    };
    let advs = reg.collect_mode(target, parents, children);
    let mut t = Tracker::new();
    for &slot in &slots {
        let mut count = 0i32;
        let mut completed = Vec::new();
        for &idx in &advs {
            if let Some(p) = x.g.player(slot) {
                if grant {
                    let (ch, comp) = p.advancements.grant_all(idx);
                    if ch {
                        count += 1;
                    }
                    if let Some(c) = comp {
                        completed.push(c);
                    }
                } else if p.advancements.revoke_all(idx) {
                    count += 1;
                }
            }
        }
        x.g.finish_advancements(slot, completed, true);
        t.track(slot, count);
    }
    let (ok1, okn, err1, errn) = msg_keys(grant, advs.len() == 1);
    let arg = if advs.len() == 1 {
        reg.get(advs[0]).map(advancements::AdvDef::decorated_name).unwrap_or_else(|| Text::plain(""))
    } else {
        lit(advs.len() as i32)
    };
    if t.total == 0 {
        return Err(t.fail(x, err1, errn, &[arg]));
    }
    t.send(x, None, ok1, okn, &[arg])
}

/// `perform(..., everything)`: operates on every advancement in the registry.
fn everything(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let grant = action(x) == "grant";
    let show_toasts = !grant;
    let total = advancements::registry().defs.len() as u16;
    let mut t = Tracker::new();
    for &slot in &slots {
        let mut count = 0i32;
        let mut completed = Vec::new();
        if !show_toasts {
            if let Some(p) = x.g.player(slot) {
                if let Some(pkt) = p.advancements.flush_packet(true) {
                    p.send(pkt);
                }
            }
        }
        for idx in 0..total {
            if let Some(p) = x.g.player(slot) {
                if grant {
                    let (ch, comp) = p.advancements.grant_all(idx);
                    if ch {
                        count += 1;
                    }
                    if let Some(c) = comp {
                        completed.push(c);
                    }
                } else if p.advancements.revoke_all(idx) {
                    count += 1;
                }
            }
        }
        x.g.finish_advancements(slot, completed, show_toasts);
        t.track(slot, count);
    }
    let (ok1, okn, err1, errn) = msg_keys(grant, false);
    let n = lit(total as i32);
    if t.total == 0 {
        return Err(t.fail(x, err1, errn, &[n]));
    }
    t.send(x, None, ok1, okn, &[n])
}

fn recipe_give(x: &mut Ctx) -> CmdResult<i32> {
    let _ = x.players("targets")?;
    let id = x.id("recipe").to_string();
    Err(CmdError::tr("recipe.notFound", vec![Text::plain(id)]))
}

fn recipe_take(x: &mut Ctx) -> CmdResult<i32> {
    recipe_give(x)
}

/// `recipe give * `: no learnable recipes, so nothing is awarded.
fn recipe_give_all(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let mut t = Tracker::new();
    for slot in slots {
        t.track(slot, 0);
    }
    t.send(x, Some("commands.recipe.give.failed"), "commands.recipe.give.success.single", "commands.recipe.give.success.multiple", &[lit(0)])
}

fn recipe_take_all(x: &mut Ctx) -> CmdResult<i32> {
    let slots = x.players("targets")?;
    let mut t = Tracker::new();
    for slot in slots {
        t.track(slot, 0);
    }
    t.send(x, Some("commands.recipe.take.failed"), "commands.recipe.take.success.single", "commands.recipe.take.success.multiple", &[lit(0)])
}
