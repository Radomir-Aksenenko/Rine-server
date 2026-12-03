//! Command executors for /scoreboard, /team, /trigger, /teammsg.

use super::*;

pub fn register(c: &mut Commands) {
    c.exec("scoreboard objectives list", objectives_list);
    c.exec("scoreboard objectives add objective criteria", objectives_add);
    c.exec("scoreboard objectives add objective criteria displayName", objectives_add_named);
    c.exec("scoreboard objectives remove objective", objectives_remove);
    c.exec("scoreboard objectives modify objective displayname displayName", modify_displayname);
    c.exec("scoreboard objectives modify objective rendertype integer", |x| modify_rendertype(x, 0));
    c.exec("scoreboard objectives modify objective rendertype hearts", |x| modify_rendertype(x, 1));
    c.exec("scoreboard objectives modify objective displayautoupdate value", modify_autoupdate);
    c.exec("scoreboard objectives modify objective numberformat", |x| objective_format(x, None));
    c.exec("scoreboard objectives modify objective numberformat blank", |x| objective_format(x, Some(NumFmt::Blank)));
    c.exec("scoreboard objectives modify objective numberformat fixed contents", objective_format_fixed);
    c.exec("scoreboard objectives modify objective numberformat styled style", objective_format_styled);
    c.exec("scoreboard objectives setdisplay slot", display_clear);
    c.exec("scoreboard objectives setdisplay slot objective", display_set);

    c.exec("scoreboard players list", players_list);
    c.exec("scoreboard players list target", players_list_target);
    c.exec("scoreboard players set targets objective score", players_set);
    c.exec("scoreboard players get target objective", players_get);
    c.exec("scoreboard players add targets objective score", players_add);
    c.exec("scoreboard players remove targets objective score", players_remove);
    c.exec("scoreboard players reset targets", players_reset_all);
    c.exec("scoreboard players reset targets objective", players_reset);
    c.exec("scoreboard players enable targets objective", players_enable);
    c.exec("scoreboard players display name targets objective", display_name_clear);
    c.exec("scoreboard players display name targets objective name", display_name_set);
    c.exec("scoreboard players display numberformat targets objective", |x| score_format(x, None));
    c.exec("scoreboard players display numberformat targets objective blank", |x| score_format(x, Some(NumFmt::Blank)));
    c.exec("scoreboard players display numberformat targets objective fixed contents", score_format_fixed);
    c.exec("scoreboard players display numberformat targets objective styled style", score_format_styled);
    c.exec("scoreboard players operation targets targetObjective operation source sourceObjective", players_operation);

    c.exec("team list", team_list);
    c.exec("team list team", team_list_members);
    c.exec("team add team", team_add);
    c.exec("team add team displayName", team_add_named);
    c.exec("team remove team", team_remove);
    c.exec("team empty team", team_empty);
    c.exec("team join team", team_join_self);
    c.exec("team join team members", team_join);
    c.exec("team leave members", team_leave);
    c.exec("team modify team displayName displayName", team_set_display);
    c.exec("team modify team color reset", team_clear_color);
    c.exec("team modify team color value", team_set_color);
    c.exec("team modify team friendlyFire allowed", team_friendly_fire);
    c.exec("team modify team seeFriendlyInvisibles allowed", team_see_invisibles);
    c.exec("team modify team nametagVisibility never", |x| team_set_visibility(x, 1, 0));
    c.exec("team modify team nametagVisibility hideForOtherTeams", |x| team_set_visibility(x, 2, 0));
    c.exec("team modify team nametagVisibility hideForOwnTeam", |x| team_set_visibility(x, 3, 0));
    c.exec("team modify team nametagVisibility always", |x| team_set_visibility(x, 0, 0));
    c.exec("team modify team deathMessageVisibility never", |x| team_set_visibility(x, 1, 1));
    c.exec("team modify team deathMessageVisibility hideForOtherTeams", |x| team_set_visibility(x, 2, 1));
    c.exec("team modify team deathMessageVisibility hideForOwnTeam", |x| team_set_visibility(x, 3, 1));
    c.exec("team modify team deathMessageVisibility always", |x| team_set_visibility(x, 0, 1));
    c.exec("team modify team collisionRule never", |x| team_set_collision(x, 1));
    c.exec("team modify team collisionRule pushOwnTeam", |x| team_set_collision(x, 3));
    c.exec("team modify team collisionRule pushOtherTeams", |x| team_set_collision(x, 2));
    c.exec("team modify team collisionRule always", |x| team_set_collision(x, 0));
    c.exec("team modify team prefix prefix", team_prefix);
    c.exec("team modify team suffix suffix", team_suffix);

    c.exec("trigger objective", trigger_simple);
    c.exec("trigger objective add value", trigger_add);
    c.exec("trigger objective set value", trigger_set);

    c.exec("teammsg message", teammsg);
}


// ---------------------------------------------------------------------------
// Command helpers
// ---------------------------------------------------------------------------

/// `ObjectiveCriteria` display: `[name]` with hover, as `getFormattedDisplayName`.
fn fmt_obj(o: &Objective) -> Text {
    Text::tr("chat.square_brackets", vec![o.display.clone().on_hover(hover_text(&Text::plain(o.name.clone())))])
}

/// `PlayerTeam.getFormattedDisplayName`.
fn fmt_team(t: &Team) -> Text {
    let inner = t.display.clone().insertion(t.name.clone()).on_hover(hover_text(&Text::plain(t.name.clone())));
    let mut out = Text::tr("chat.square_brackets", vec![inner]);
    if let Some(c) = t.color {
        out = out.color(COLOR_NAMES[c as usize & 15]);
    }
    out
}

/// `ComponentUtils.formatList`: items joined with gray ", ".
fn join(items: Vec<Text>) -> Text {
    crate::game::cmd::feedback::format_list(items, &crate::game::cmd::feedback::list_sep())
}

fn oid_of(g: &Game, name: &str) -> CmdResult<u32> {
    g.cs.scoreboard.obj_id(name).ok_or_else(|| CmdError::tr("arguments.objective.notFound", vec![lit(name)]))
}

fn obj_of<'a>(g: &'a Game, name: &str) -> CmdResult<&'a Objective> {
    let oid = oid_of(g, name)?;
    g.cs.scoreboard.obj(oid).ok_or_else(|| CmdError::tr("arguments.objective.notFound", vec![lit(name)]))
}

/// `CommandResponseTracker`: totals and the only element (or none) for
/// both element types (ANY and NON_ZERO).
#[derive(Default)]
struct Track {
    total: i32,
    n: usize,
    only: Option<usize>,
    nz: usize,
    nz_only: Option<usize>,
}

impl Track {
    fn add(&mut self, i: usize, v: i32) {
        self.total = self.total.wrapping_add(v);
        self.n += 1;
        self.only = if self.n == 1 { Some(i) } else { None };
        if v != 0 {
            self.nz += 1;
            self.nz_only = if self.nz == 1 { Some(i) } else { None };
        }
    }
    fn pick(&self, any: bool) -> (usize, Option<usize>) {
        if any {
            (self.n, self.only)
        } else {
            (self.nz, self.nz_only)
        }
    }
}

fn fmt_obj_id(g: &Game, oid: u32) -> Text {
    g.cs.scoreboard.obj(oid).map_or_else(Text::empty, fmt_obj)
}

/// `CommandResponseTracker.sendFeedback`: single or multiple message.
fn respond(
    x: &mut Ctx,
    t: &Track,
    any: bool,
    zero_key: Option<&'static str>,
    bc: bool,
    single: impl FnOnce(&Game, usize, i32) -> Text,
    multi: impl FnOnce(&Game, usize, i32) -> Text,
) -> CmdResult<i32> {
    let (n, only) = t.pick(any);
    if n == 0 {
        if let Some(k) = zero_key {
            return Err(CmdError::key(k));
        }
    }
    if x.src.silent {
        return Ok(t.total);
    }
    let msg = match only {
        Some(i) => single(&*x.g, i, t.total),
        None => multi(&*x.g, n, t.total),
    };
    x.success(msg, bc);
    Ok(t.total)
}

// ---------------------------------------------------------------------------
// /scoreboard objectives
// ---------------------------------------------------------------------------

fn objectives_list(x: &mut Ctx) -> CmdResult<i32> {
    let (n, msg) = {
        let g = &*x.g;
        let items: Vec<Text> = g.cs.scoreboard.objectives().map(|(_, o)| fmt_obj(o)).collect();
        let n = items.len();
        let msg = if n == 0 {
            Text::key("commands.scoreboard.objectives.list.empty")
        } else {
            Text::tr("commands.scoreboard.objectives.list.success", vec![lit(n), join(items)])
        };
        (n, msg)
    };
    x.success(msg, false);
    Ok(n as i32)
}

fn objectives_add(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.str("objective").to_string();
    let crit = x.str("criteria").to_string();
    add_objective(x, name, crit, None)
}

fn objectives_add_named(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.str("objective").to_string();
    let crit = x.str("criteria").to_string();
    let display = x.component("displayName")?;
    add_objective(x, name, crit, Some(display))
}

fn add_objective(x: &mut Ctx, name: String, crit: String, display: Option<Text>) -> CmdResult<i32> {
    if x.g.cs.scoreboard.obj_id(&name).is_some() {
        return Err(CmdError::key("commands.scoreboard.objectives.add.duplicate"));
    }
    let criteria = criteria_of(&crit);
    let render = criteria.hearts as u8;
    let o = Objective { display: display.unwrap_or_else(|| Text::plain(name.clone())), name, criteria, render, auto_update: false, format: None };
    let msg = Text::tr("commands.scoreboard.objectives.add.success", vec![fmt_obj(&o)]);
    x.g.cs.scoreboard.insert_objective(o);
    let n = x.g.cs.scoreboard.objectives().count();
    x.success(msg, true);
    Ok(n as i32)
}

fn objectives_remove(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let oid = oid_of(x.g, &name)?;
    let msg = Text::tr("commands.scoreboard.objectives.remove.success", vec![fmt_obj(obj_of(x.g, &name)?)]);
    remove_objective(x.g, oid);
    let n = x.g.cs.scoreboard.objectives().count();
    x.success(msg, true);
    Ok(n as i32)
}

fn modify_displayname(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let display = x.component("displayName")?;
    let oid = oid_of(x.g, &name)?;
    let (changed, msg) = {
        let o = obj_of(x.g, &name)?;
        if o.display == display {
            (false, None)
        } else {
            (true, Some(Text::tr("commands.scoreboard.objectives.modify.displayname", vec![lit(&o.name), fmt_obj(o)])))
        }
    };
    if changed {
        if let Some(o) = x.g.cs.scoreboard.objs.get_mut(oid as usize).and_then(|o| o.as_mut()) {
            o.display = display;
        }
        objective_changed(x.g, oid);
        if let Some(m) = msg {
            x.success(m, true);
        }
    }
    Ok(0)
}

fn modify_rendertype(x: &mut Ctx, render: u8) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let oid = oid_of(x.g, &name)?;
    let msg = {
        let o = obj_of(x.g, &name)?;
        if o.render == render {
            None
        } else {
            Some(Text::tr("commands.scoreboard.objectives.modify.rendertype", vec![fmt_obj(o)]))
        }
    };
    if let Some(m) = msg {
        if let Some(o) = x.g.cs.scoreboard.objs.get_mut(oid as usize).and_then(|o| o.as_mut()) {
            o.render = render;
        }
        objective_changed(x.g, oid);
        x.success(m, true);
    }
    Ok(0)
}

fn modify_autoupdate(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let value = x.bool("value");
    let oid = oid_of(x.g, &name)?;
    let msg = {
        let o = obj_of(x.g, &name)?;
        if o.auto_update == value {
            None
        } else {
            let key = if value { "commands.scoreboard.objectives.modify.displayAutoUpdate.enable" } else { "commands.scoreboard.objectives.modify.displayAutoUpdate.disable" };
            Some(Text::tr(key, vec![lit(&o.name), fmt_obj(o)]))
        }
    };
    if let Some(m) = msg {
        if let Some(o) = x.g.cs.scoreboard.objs.get_mut(oid as usize).and_then(|o| o.as_mut()) {
            o.auto_update = value;
        }
        objective_changed(x.g, oid);
        x.success(m, true);
    }
    Ok(0)
}

fn set_objective_format(x: &mut Ctx, name: &str, fmt: Option<NumFmt>) -> CmdResult<i32> {
    let oid = oid_of(x.g, name)?;
    let set = fmt.is_some();
    if let Some(o) = x.g.cs.scoreboard.objs.get_mut(oid as usize).and_then(|o| o.as_mut()) {
        o.format = fmt;
    }
    objective_changed(x.g, oid);
    let key = if set { "commands.scoreboard.objectives.modify.objectiveFormat.set" } else { "commands.scoreboard.objectives.modify.objectiveFormat.clear" };
    x.success(Text::tr(key, vec![lit(name)]), true);
    Ok(0)
}

fn objective_format(x: &mut Ctx, fmt: Option<NumFmt>) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    set_objective_format(x, &name, fmt)
}

fn objective_format_fixed(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let t = x.component("contents")?;
    set_objective_format(x, &name, Some(NumFmt::Fixed(t)))
}

fn objective_format_styled(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let t = x.nbt("style").clone();
    set_objective_format(x, &name, Some(NumFmt::Styled(t)))
}

fn slot_of(x: &Ctx) -> usize {
    match x.arg("slot") {
        Arg::ScoreboardSlot(i) => (*i).clamp(0, 18) as usize,
        _ => 0,
    }
}

fn display_clear(x: &mut Ctx) -> CmdResult<i32> {
    let slot = slot_of(x);
    if x.g.cs.scoreboard.displays[slot].is_none() {
        return Err(CmdError::key("commands.scoreboard.objectives.display.alreadyEmpty"));
    }
    set_display(x.g, slot, None);
    x.success(Text::tr("commands.scoreboard.objectives.display.cleared", vec![lit(SLOT_NAMES[slot])]), true);
    Ok(0)
}

fn display_set(x: &mut Ctx) -> CmdResult<i32> {
    let slot = slot_of(x);
    let name = x.objective("objective")?;
    let oid = oid_of(x.g, &name)?;
    if x.g.cs.scoreboard.displays[slot] == Some(oid) {
        return Err(CmdError::key("commands.scoreboard.objectives.display.alreadySet"));
    }
    let disp = obj_of(x.g, &name)?.display.clone();
    set_display(x.g, slot, Some(oid));
    x.success(Text::tr("commands.scoreboard.objectives.display.set", vec![lit(SLOT_NAMES[slot]), disp]), true);
    Ok(0)
}

// ---------------------------------------------------------------------------
// /scoreboard players
// ---------------------------------------------------------------------------

fn players_list(x: &mut Ctx) -> CmdResult<i32> {
    let (n, msg) = {
        let g = &*x.g;
        let holders = tracked_holders(g);
        let n = holders.len();
        let msg = if n == 0 {
            Text::key("commands.scoreboard.players.list.empty")
        } else {
            Text::tr("commands.scoreboard.players.list.success", vec![lit(n), join(holders.iter().map(|h| h.display(g)).collect())])
        };
        (n, msg)
    };
    x.success(msg, false);
    Ok(n as i32)
}

fn players_list_target(x: &mut Ctx) -> CmdResult<i32> {
    let h = x.score_holder("target")?;
    let msgs: Vec<Text> = {
        let g = &*x.g;
        let disp = h.display(g);
        let scores = holder_scores(g, &h.name);
        if scores.is_empty() {
            vec![Text::tr("commands.scoreboard.players.list.entity.empty", vec![disp])]
        } else {
            let mut v = vec![Text::tr("commands.scoreboard.players.list.entity.success", vec![disp, lit(scores.len())])];
            for (oid, val) in &scores {
                if let Some(o) = g.cs.scoreboard.obj(*oid) {
                    v.push(Text::tr("commands.scoreboard.players.list.entity.entry", vec![fmt_obj(o), lit(val)]));
                }
            }
            v
        }
    };
    let n = holder_scores(x.g, &h.name).len();
    for m in msgs {
        x.success(m, false);
    }
    Ok(n as i32)
}

/// `ScoreboardCommand.performOperation` operator semantics.
pub(super) fn apply_op(op: Operation, a: i32, b: i32) -> CmdResult<(i32, Option<i32>)> {
    let div0 = || rine_command::CmdError::key("arguments.operation.div0");
    Ok(match op {
        Operation::Assign => (b, None),
        Operation::Add => (a.wrapping_add(b), None),
        Operation::Sub => (a.wrapping_sub(b), None),
        Operation::Mul => (a.wrapping_mul(b), None),
        Operation::Div => {
            if b == 0 {
                return Err(div0());
            }
            (floor_div(a, b), None)
        }
        Operation::Mod => {
            if b == 0 {
                return Err(div0());
            }
            // `Mth.positiveModulo` = `Math.floorMod` (sign of the divisor)
            ((a as i64).rem_euclid(b as i64) as i32 + if b < 0 && (a as i64).rem_euclid(b as i64) != 0 { b } else { 0 }, None)
        }
        Operation::Min => (a.min(b), None),
        Operation::Max => (a.max(b), None),
        Operation::Swap => (b, Some(a)),
    })
}

fn floor_div(a: i32, b: i32) -> i32 {
    let q = a.wrapping_div(b);
    if a.wrapping_rem(b) != 0 && ((a < 0) != (b < 0)) {
        q.wrapping_sub(1)
    } else {
        q
    }
}

fn named_holder<'a>(c: &'a rine_command::Context, arg: &str) -> Option<&'a str> {
    if let Some(Arg::ScoreHolder(h)) = c.arg(arg).map(|a| &a.value) {
        if let ScoreHolderArg::Name(name) = &**h {
            return Some(name.as_str());
        }
    }
    None
}

fn players_set(x: &mut Ctx) -> CmdResult<i32> {
    if let Some(name) = named_holder(x.c, "targets") {
        let hname = name.to_string();
        let oid = x.writable_objective_id("objective")?;
        let value = x.int("score");
        set_named_score(x.g, &hname, oid, value);
        if !x.src.silent {
            let msg = Text::tr(
                "commands.scoreboard.players.set.success.single",
                vec![fmt_obj_id(x.g, oid), Holder::named(hname).display(x.g), lit(value)],
            );
            x.success(msg, true);
        }
        return Ok(value);
    }
    let hs = x.score_holders_wild("targets")?;
    let oid = x.writable_objective_id("objective")?;
    let value = x.int("score");
    let mut t = Track::default();
    for (i, h) in hs.iter().enumerate() {
        put_value(x.g, h, oid, value);
        t.add(i, value);
    }
    respond(
        x,
        &t,
        false,
        None,
        true,
        |g, i, _| Text::tr("commands.scoreboard.players.set.success.single", vec![fmt_obj_id(g, oid), hs[i].display(g), lit(value)]),
        |g, n, _| Text::tr("commands.scoreboard.players.set.success.multiple", vec![fmt_obj_id(g, oid), lit(n), lit(value)]),
    )
}

/// Add or remove a constant from each holder's score (`addScore` / `removeScore`).
fn change_score(x: &mut Ctx, add: bool) -> CmdResult<i32> {
    let key_single = if add { "commands.scoreboard.players.add.success.single" } else { "commands.scoreboard.players.remove.success.single" };
    let key_multi = if add { "commands.scoreboard.players.add.success.multiple" } else { "commands.scoreboard.players.remove.success.multiple" };
    if let Some(name) = named_holder(x.c, "targets") {
        let hname = name.to_string();
        let oid = x.writable_objective_id("objective")?;
        let value = x.int("score");
        let new = add_named_score(x.g, &hname, oid, value, add);
        if !x.src.silent {
            let msg = Text::tr(key_single, vec![lit(value), fmt_obj_id(x.g, oid), Holder::named(hname).display(x.g), lit(new)]);
            x.success(msg, true);
        }
        return Ok(new);
    }
    let hs = x.score_holders_wild("targets")?;
    let oid = x.writable_objective_id("objective")?;
    let value = x.int("score");
    let mut t = Track::default();
    for (i, h) in hs.iter().enumerate() {
        let mut a = acc(x.g, h, oid);
        let cur = acc_value(x.g, &a);
        let new = if add { cur.wrapping_add(value) } else { cur.wrapping_sub(value) };
        acc_set(x.g, h, &mut a, new);
        t.add(i, new);
    }
    respond(
        x,
        &t,
        true,
        None,
        true,
        |g, i, total| Text::tr(key_single, vec![lit(value), fmt_obj_id(g, oid), hs[i].display(g), lit(total)]),
        |g, n, _| Text::tr(key_multi, vec![lit(value), fmt_obj_id(g, oid), lit(n)]),
    )
}

fn players_add(x: &mut Ctx) -> CmdResult<i32> {
    change_score(x, true)
}

fn players_remove(x: &mut Ctx) -> CmdResult<i32> {
    change_score(x, false)
}

fn players_get(x: &mut Ctx) -> CmdResult<i32> {
    let mut h_owned = None;
    if named_holder(x.c, "target").is_none() {
        h_owned = Some(x.score_holder("target")?);
    }
    let oid = x.objective_id("objective")?;
    let oname = x.str("objective");
    let h_name = h_owned.as_ref().map(|h| h.name.as_str()).or_else(|| named_holder(x.c, "target")).unwrap_or("");
    let val = score_by_id(x.g, h_name, oid);
    match val {
        None => {
            let disp = h_owned.as_ref().map_or_else(|| Holder::named(h_name).display(x.g), |h| h.display(x.g));
            Err(CmdError::tr("commands.scoreboard.players.get.null", vec![lit(oname), disp]))
        }
        Some(v) => {
            if !x.src.silent {
                let disp = h_owned.as_ref().map_or_else(|| Holder::named(h_name).display(x.g), |h| h.display(x.g));
                let msg = Text::tr("commands.scoreboard.players.get.success", vec![disp, lit(v), fmt_obj_id(x.g, oid)]);
                x.success(msg, false);
            }
            Ok(v)
        }
    }
}

fn players_reset_all(x: &mut Ctx) -> CmdResult<i32> {
    let hs = x.score_holders_wild("targets")?;
    let mut t = Track::default();
    for (i, h) in hs.iter().enumerate() {
        reset_all(x.g, &h.name);
        t.add(i, 1);
    }
    respond(
        x,
        &t,
        false,
        None,
        true,
        |g, i, _| Text::tr("commands.scoreboard.players.reset.all.single", vec![hs[i].display(g)]),
        |_, n, _| Text::tr("commands.scoreboard.players.reset.all.multiple", vec![lit(n)]),
    )
}

fn players_reset(x: &mut Ctx) -> CmdResult<i32> {
    let hs = x.score_holders_wild("targets")?;
    let oid = x.objective_id("objective")?;
    let mut t = Track::default();
    for (i, h) in hs.iter().enumerate() {
        reset_single(x.g, &h.name, oid);
        t.add(i, 1);
    }
    respond(
        x,
        &t,
        false,
        None,
        true,
        |g, i, _| Text::tr("commands.scoreboard.players.reset.specific.single", vec![fmt_obj_id(g, oid), hs[i].display(g)]),
        |g, n, _| Text::tr("commands.scoreboard.players.reset.specific.multiple", vec![fmt_obj_id(g, oid), lit(n)]),
    )
}

fn players_enable(x: &mut Ctx) -> CmdResult<i32> {
    let hs = x.score_holders_wild("targets")?;
    let oid = x.objective_id("objective")?;
    if !x.g.cs.scoreboard.obj(oid).is_some_and(|o| o.criteria.trigger) {
        return Err(CmdError::key("commands.scoreboard.players.enable.invalid"));
    }
    let mut t = Track::default();
    for (i, h) in hs.iter().enumerate() {
        let mut a = acc(x.g, h, oid);
        if acc_locked(x.g, &a) {
            acc_lock(x.g, &mut a, false);
            t.add(i, 1);
        }
    }
    respond(
        x,
        &t,
        false,
        Some("commands.scoreboard.players.enable.failed"),
        true,
        |g, i, _| Text::tr("commands.scoreboard.players.enable.success.single", vec![fmt_obj_id(g, oid), hs[i].display(g)]),
        |g, n, _| Text::tr("commands.scoreboard.players.enable.success.multiple", vec![fmt_obj_id(g, oid), lit(n)]),
    )
}

/// `setScoreDisplay` with an optional display name.
fn set_score_display(x: &mut Ctx, display: Option<Text>) -> CmdResult<i32> {
    let hs = x.score_holders_wild("targets")?;
    let oid = x.objective_id("objective")?;
    let mut t = Track::default();
    for (i, h) in hs.iter().enumerate() {
        let mut a = acc(x.g, h, oid);
        acc_display(x.g, &mut a, display.clone());
        t.add(i, 1);
    }
    match display {
        None => respond(
            x,
            &t,
            false,
            None,
            true,
            |g, i, _| Text::tr("commands.scoreboard.players.display.name.clear.success.single", vec![hs[i].display(g), fmt_obj_id(g, oid)]),
            |g, n, _| Text::tr("commands.scoreboard.players.display.name.clear.success.multiple", vec![lit(n), fmt_obj_id(g, oid)]),
        ),
        Some(d) => respond(
            x,
            &t,
            false,
            None,
            true,
            |g, i, _| Text::tr("commands.scoreboard.players.display.name.set.success.single", vec![d.clone(), hs[i].display(g), fmt_obj_id(g, oid)]),
            |g, n, _| Text::tr("commands.scoreboard.players.display.name.set.success.multiple", vec![d.clone(), lit(n), fmt_obj_id(g, oid)]),
        ),
    }
}

fn display_name_clear(x: &mut Ctx) -> CmdResult<i32> {
    set_score_display(x, None)
}

fn display_name_set(x: &mut Ctx) -> CmdResult<i32> {
    let d = x.component("name")?;
    set_score_display(x, Some(d))
}

/// `setScoreNumberFormat`.
fn set_score_format(x: &mut Ctx, fmt: Option<NumFmt>) -> CmdResult<i32> {
    let hs = x.score_holders_wild("targets")?;
    let oid = x.objective_id("objective")?;
    let mut t = Track::default();
    for (i, h) in hs.iter().enumerate() {
        let mut a = acc(x.g, h, oid);
        acc_format(x.g, &mut a, fmt.clone());
        t.add(i, 1);
    }
    match fmt {
        None => respond(
            x,
            &t,
            false,
            None,
            true,
            |g, i, _| Text::tr("commands.scoreboard.players.display.numberFormat.clear.success.single", vec![hs[i].display(g), fmt_obj_id(g, oid)]),
            |g, n, _| Text::tr("commands.scoreboard.players.display.numberFormat.clear.success.multiple", vec![lit(n), fmt_obj_id(g, oid)]),
        ),
        Some(_) => respond(
            x,
            &t,
            false,
            None,
            true,
            |g, i, _| Text::tr("commands.scoreboard.players.display.numberFormat.set.success.single", vec![hs[i].display(g), fmt_obj_id(g, oid)]),
            |g, n, _| Text::tr("commands.scoreboard.players.display.numberFormat.set.success.multiple", vec![lit(n), fmt_obj_id(g, oid)]),
        ),
    }
}

fn score_format(x: &mut Ctx, fmt: Option<NumFmt>) -> CmdResult<i32> {
    set_score_format(x, fmt)
}

fn score_format_fixed(x: &mut Ctx) -> CmdResult<i32> {
    let t = x.component("contents")?;
    set_score_format(x, Some(NumFmt::Fixed(t)))
}

fn score_format_styled(x: &mut Ctx) -> CmdResult<i32> {
    let t = x.nbt("style").clone();
    set_score_format(x, Some(NumFmt::Styled(t)))
}

fn players_operation(x: &mut Ctx) -> CmdResult<i32> {
    if let (Some(tn), Some(sn)) = (named_holder(x.c, "targets"), named_holder(x.c, "source")) {
        let tname = tn.to_string();
        let sname = sn.to_string();
        let toid = x.writable_objective_id("targetObjective")?;
        let op = match x.arg("operation") {
            Arg::Operation(o) => *o,
            _ => Operation::Assign,
        };
        let soid = x.objective_id("sourceObjective")?;
        let total = op_named_scores(x.g, &tname, toid, op, &sname, soid)?;
        if !x.src.silent {
            let msg = Text::tr(
                "commands.scoreboard.players.operation.success.single",
                vec![fmt_obj_id(x.g, toid), Holder::named(tname).display(x.g), lit(total)],
            );
            x.success(msg, true);
        }
        return Ok(total);
    }
    let targets = x.score_holders_wild("targets")?;
    let toid = x.writable_objective_id("targetObjective")?;
    let op = match x.arg("operation") {
        Arg::Operation(o) => *o,
        _ => Operation::Assign,
    };
    let sources = x.score_holders_wild("source")?;
    let soid = x.objective_id("sourceObjective")?;
    let mut t = Track::default();
    for (i, th) in targets.iter().enumerate() {
        let mut ta = acc(x.g, th, toid);
        for sh in &sources {
            let mut sa = acc(x.g, sh, soid);
            let a = acc_value(x.g, &ta);
            let b = acc_value(x.g, &sa);
            let (na, swap) = apply_op(op, a, b)?;
            acc_set(x.g, th, &mut ta, na);
            if let Some(sv) = swap {
                acc_set(x.g, sh, &mut sa, sv);
            }
        }
        t.add(i, acc_value(x.g, &ta));
    }
    respond(
        x,
        &t,
        true,
        None,
        true,
        |g, i, total| Text::tr("commands.scoreboard.players.operation.success.single", vec![fmt_obj_id(g, toid), targets[i].display(g), lit(total)]),
        |g, n, _| Text::tr("commands.scoreboard.players.operation.success.multiple", vec![fmt_obj_id(g, toid), lit(n)]),
    )
}

// ---------------------------------------------------------------------------
// /team
// ---------------------------------------------------------------------------

fn team_arg(x: &Ctx, n: &str) -> CmdResult<u32> {
    let name = x.str(n);
    x.g.cs.scoreboard.team_by_name(name).ok_or_else(|| CmdError::tr("team.notFound", vec![lit(name)]))
}

fn team_at(x: &Ctx, tid: u32) -> CmdResult<Team> {
    x.g.cs.scoreboard.team(tid).cloned().ok_or_else(|| CmdError::key("team.notFound"))
}

fn team_list(x: &mut Ctx) -> CmdResult<i32> {
    let (n, msg) = {
        let items: Vec<Text> = x.g.cs.scoreboard.teams().map(fmt_team).collect();
        let n = items.len();
        let msg = if n == 0 {
            Text::key("commands.team.list.teams.empty")
        } else {
            Text::tr("commands.team.list.teams.success", vec![lit(n), join(items)])
        };
        (n, msg)
    };
    x.success(msg, false);
    Ok(n as i32)
}

fn team_list_members(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let t = team_at(x, tid)?;
    let n = t.members.len();
    let msg = if n == 0 {
        Text::tr("commands.team.list.members.empty", vec![fmt_team(&t)])
    } else {
        Text::tr(
            "commands.team.list.members.success",
            vec![fmt_team(&t), lit(n), join(t.members.iter().map(|m| Text::plain(m.clone())).collect())],
        )
    };
    x.success(msg, false);
    Ok(n as i32)
}

fn create_team(x: &mut Ctx, name: String, display: Option<Text>) -> CmdResult<i32> {
    if x.g.cs.scoreboard.team_by_name(&name).is_some() {
        return Err(CmdError::key("commands.team.add.duplicate"));
    }
    let tid = add_team(x.g, &name);
    if let Some(d) = display {
        if let Some(t) = x.g.cs.scoreboard.teams.get_mut(tid as usize).and_then(|t| t.as_mut()) {
            t.display = d;
        }
        team_changed(x.g, tid);
    }
    let (msg, n) = {
        let t = team_at(x, tid)?;
        (Text::tr("commands.team.add.success", vec![fmt_team(&t)]), x.g.cs.scoreboard.teams().count())
    };
    x.success(msg, true);
    Ok(n as i32)
}

fn team_add(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.str("team").to_string();
    create_team(x, name, None)
}

fn team_add_named(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.str("team").to_string();
    let d = x.component("displayName")?;
    create_team(x, name, Some(d))
}

fn team_remove(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let t = team_at(x, tid)?;
    let msg = Text::tr("commands.team.remove.success", vec![fmt_team(&t)]);
    remove_team(x.g, tid);
    let n = x.g.cs.scoreboard.teams().count();
    x.success(msg, true);
    Ok(n as i32)
}

fn team_empty(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let t = team_at(x, tid)?;
    if t.members.is_empty() {
        return Err(CmdError::key("commands.team.empty.unchanged"));
    }
    for m in &t.members {
        leave_team(x.g, m);
    }
    x.success(Text::tr("commands.team.empty.success", vec![lit(t.members.len()), fmt_team(&t)]), true);
    Ok(t.members.len() as i32)
}

fn join_members(x: &mut Ctx, tid: u32, members: Vec<Holder>) -> CmdResult<i32> {
    let team = team_at(x, tid)?;
    let mut t = Track::default();
    for (i, m) in members.iter().enumerate() {
        let ok = join_team(x.g, &m.name, tid);
        t.add(i, ok as i32);
    }
    let ft = fmt_team(&team);
    respond(
        x,
        &t,
        false,
        None,
        true,
        |g, i, _| Text::tr("commands.team.join.success.single", vec![members[i].display(g), ft.clone()]),
        |_, n, _| Text::tr("commands.team.join.success.multiple", vec![lit(n), ft.clone()]),
    )
}

fn team_join_self(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let eid = x.source_entity()?;
    let name = select::scoreboard_name(x.g, eid);
    join_members(x, tid, vec![Holder { name, entity: Some(eid) }])
}

fn team_join(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let members = x.score_holders_wild("members")?;
    join_members(x, tid, members)
}

fn team_leave(x: &mut Ctx) -> CmdResult<i32> {
    let members = x.score_holders_wild("members")?;
    let mut t = Track::default();
    for (i, m) in members.iter().enumerate() {
        t.add(i, leave_team(x.g, &m.name) as i32);
    }
    respond(
        x,
        &t,
        false,
        None,
        true,
        |g, i, _| Text::tr("commands.team.leave.success.single", vec![members[i].display(g)]),
        |_, n, _| Text::tr("commands.team.leave.success.multiple", vec![lit(n)]),
    )
}

/// Apply a change to a team and send its CHANGE packet.
fn modify_team(x: &mut Ctx, tid: u32, f: impl FnOnce(&mut Team)) {
    if let Some(t) = x.g.cs.scoreboard.teams.get_mut(tid as usize).and_then(|t| t.as_mut()) {
        f(t);
    }
    team_changed(x.g, tid);
}

fn team_set_display(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let d = x.component("displayName")?;
    let t = team_at(x, tid)?;
    if t.display == d {
        return Err(CmdError::key("commands.team.option.name.unchanged"));
    }
    modify_team(x, tid, |t| t.display = d);
    let t = team_at(x, tid)?;
    x.success(Text::tr("commands.team.option.name.success", vec![fmt_team(&t)]), true);
    Ok(0)
}

fn team_clear_color(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let t = team_at(x, tid)?;
    if t.color.is_none() {
        return Err(CmdError::key("commands.team.option.color.unchanged"));
    }
    modify_team(x, tid, |t| t.color = None);
    x.success(Text::tr("commands.team.option.color.clear.success", vec![fmt_team(&t)]), true);
    Ok(0)
}

fn team_set_color(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let color = match x.arg("value") {
        Arg::Color(c) => *c & 15,
        _ => 15,
    };
    let t = team_at(x, tid)?;
    if t.color == Some(color) {
        return Err(CmdError::key("commands.team.option.color.unchanged"));
    }
    modify_team(x, tid, |t| t.color = Some(color));
    x.success(Text::tr("commands.team.option.color.success", vec![fmt_team(&t), lit(COLOR_NAMES[color as usize])]), true);
    Ok(0)
}

fn team_friendly_fire(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let allowed = x.bool("allowed");
    let t = team_at(x, tid)?;
    if t.friendly_fire == allowed {
        let key = if allowed { "commands.team.option.friendlyfire.alreadyEnabled" } else { "commands.team.option.friendlyfire.alreadyDisabled" };
        return Err(CmdError::key(key));
    }
    modify_team(x, tid, |t| t.friendly_fire = allowed);
    let key = if allowed { "commands.team.option.friendlyfire.enabled" } else { "commands.team.option.friendlyfire.disabled" };
    x.success(Text::tr(key, vec![fmt_team(&t)]), true);
    Ok(0)
}

fn team_see_invisibles(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let allowed = x.bool("allowed");
    let t = team_at(x, tid)?;
    if t.see_invisibles == allowed {
        let key = if allowed { "commands.team.option.seeFriendlyInvisibles.alreadyEnabled" } else { "commands.team.option.seeFriendlyInvisibles.alreadyDisabled" };
        return Err(CmdError::key(key));
    }
    modify_team(x, tid, |t| t.see_invisibles = allowed);
    let key = if allowed { "commands.team.option.seeFriendlyInvisibles.enabled" } else { "commands.team.option.seeFriendlyInvisibles.disabled" };
    x.success(Text::tr(key, vec![fmt_team(&t)]), true);
    Ok(0)
}

/// `which` 0 nametag, 1 death message.
fn team_set_visibility(x: &mut Ctx, vis: u8, which: u8) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let t = team_at(x, tid)?;
    let cur = if which == 0 { t.name_tag } else { t.death_msg };
    if cur == vis {
        let key = if which == 0 { "commands.team.option.nametagVisibility.unchanged" } else { "commands.team.option.deathMessageVisibility.unchanged" };
        return Err(CmdError::key(key));
    }
    modify_team(x, tid, |t| {
        if which == 0 {
            t.name_tag = vis
        } else {
            t.death_msg = vis
        }
    });
    let key = if which == 0 { "commands.team.option.nametagVisibility.success" } else { "commands.team.option.deathMessageVisibility.success" };
    let vis_key = format!("team.visibility.{}", VIS_NAMES[vis as usize]);
    x.success(Text::tr(key, vec![fmt_team(&t), Text::key(vis_key)]), true);
    Ok(0)
}

fn team_set_collision(x: &mut Ctx, rule: u8) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let t = team_at(x, tid)?;
    if t.collision == rule {
        return Err(CmdError::key("commands.team.option.collisionRule.unchanged"));
    }
    modify_team(x, tid, |t| t.collision = rule);
    let rule_key = format!("team.collision.{}", COLL_NAMES[rule as usize]);
    x.success(Text::tr("commands.team.option.collisionRule.success", vec![fmt_team(&t), Text::key(rule_key)]), true);
    Ok(0)
}

fn team_prefix(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let p = x.component("prefix")?;
    modify_team(x, tid, |t| t.prefix = p.clone());
    x.success(Text::tr("commands.team.option.prefix.success", vec![p]), false);
    Ok(1)
}

fn team_suffix(x: &mut Ctx) -> CmdResult<i32> {
    let tid = team_arg(x, "team")?;
    let p = x.component("suffix")?;
    modify_team(x, tid, |t| t.suffix = p.clone());
    x.success(Text::tr("commands.team.option.suffix.success", vec![p]), false);
    Ok(1)
}

// ---------------------------------------------------------------------------
// /trigger
// ---------------------------------------------------------------------------

/// `TriggerCommand.getScore`: the trigger must be primed (unlocked), then locked.
fn trigger_score(x: &mut Ctx, name: &str) -> CmdResult<(Holder, u32, i32)> {
    let slot = x.source_player()?;
    let (eid, pname) = match x.g.players.get(slot).and_then(|p| p.as_ref()) {
        Some(p) => (p.eid, p.name.clone()),
        None => return Err(CmdError::key("permissions.requires.player")),
    };
    let h = Holder { name: pname, entity: Some(eid) };
    let oid = oid_of(x.g, name)?;
    if !obj_of(x.g, name)?.criteria.trigger {
        return Err(CmdError::key("commands.trigger.failed.invalid"));
    }
    let primed = {
        let sb = &x.g.cs.scoreboard;
        sb.holder_idx.get(&h.name).and_then(|hid| sb.scores.get(&(*hid, oid))).is_some_and(|s| !s.locked)
    };
    if !primed {
        return Err(CmdError::key("commands.trigger.failed.unprimed"));
    }
    let mut a = acc(x.g, &h, oid);
    acc_lock(x.g, &mut a, true);
    Ok((h, oid, acc_value(x.g, &a)))
}

fn trigger_simple(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let (h, oid, cur) = trigger_score(x, &name)?;
    let new = cur.wrapping_add(1);
    put_value(x.g, &h, oid, new);
    let msg = Text::tr("commands.trigger.simple.success", vec![fmt_obj(obj_of(x.g, &name)?)]);
    x.success(msg, true);
    Ok(new)
}

fn trigger_add(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let amount = x.int("value");
    let (h, oid, cur) = trigger_score(x, &name)?;
    let new = cur.wrapping_add(amount);
    put_value(x.g, &h, oid, new);
    let msg = Text::tr("commands.trigger.add.success", vec![fmt_obj(obj_of(x.g, &name)?), lit(amount)]);
    x.success(msg, true);
    Ok(new)
}

fn trigger_set(x: &mut Ctx) -> CmdResult<i32> {
    let name = x.objective("objective")?;
    let amount = x.int("value");
    let (h, oid, _) = trigger_score(x, &name)?;
    put_value(x.g, &h, oid, amount);
    let msg = Text::tr("commands.trigger.set.success", vec![fmt_obj(obj_of(x.g, &name)?), lit(amount)]);
    x.success(msg, true);
    Ok(amount)
}

// ---------------------------------------------------------------------------
// /teammsg (and /tm)
// ---------------------------------------------------------------------------

fn teammsg(x: &mut Ctx) -> CmdResult<i32> {
    let eid = x.source_entity()?;
    let name = select::scoreboard_name(x.g, eid);
    let Some(tid) = x.g.cs.scoreboard.member_team.get(&name).copied() else {
        return Err(CmdError::key("commands.teammsg.failed.noteam"));
    };
    let team_name = match x.g.cs.scoreboard.team(tid) {
        Some(t) => t.name.clone(),
        None => return Err(CmdError::key("commands.teammsg.failed.noteam")),
    };
    let receivers: Vec<usize> = {
        let g = &*x.g;
        g.players
            .iter()
            .enumerate()
            .filter_map(|(s, p)| p.as_ref().filter(|p| p.eid == eid || team_of(g, &p.name).as_deref() == Some(team_name.as_str())).map(|_| s))
            .collect()
    };
    if receivers.is_empty() {
        return Ok(0);
    }
    let msg = x.message("message")?;
    let (sender, team_text, in_id, out_id) = {
        let g = &*x.g;
        let team = g.cs.scoreboard.team(tid).map(fmt_team).unwrap_or_else(|| Text::plain(team_name.clone()));
        let team_text = team.on_hover(hover_text(&Text::key("chat.type.team.hover"))).on_click(click_suggest("/teammsg "));
        let regs = &rine_data::get().registries;
        let reg = regs.synced("minecraft:chat_type");
        (
            (*x.src.display).clone(),
            team_text,
            reg.id("minecraft:team_msg_command_incoming"),
            reg.id("minecraft:team_msg_command_outgoing"),
        )
    };
    for slot in receivers {
        let outgoing = x.g.players.get(slot).and_then(|p| p.as_ref()).is_some_and(|p| p.eid == eid);
        let type_id = if outgoing { out_id } else { in_id };
        let Some(type_id) = type_id else { continue };
        let p = out::frame_packet(C_DISGUISED_CHAT, |b| {
            out::write_text(b, &msg);
            b.w_varint(type_id as i32 + 1);
            out::write_text(b, &sender);
            b.w_bool(true);
            out::write_text(b, &team_text);
        });
        to_slot(x.g, slot, p);
    }
    let n = x.g.players.iter().flatten().filter(|p| p.eid == eid || team_of(x.g, &p.name).as_deref() == Some(team_name.as_str())).count();
    Ok(n as i32)
}

#[cfg(test)]
mod tests {
    use super::super::persist::{gunzip, gzip_stored, read_root_file};
    use super::*;
    use crate::game::cmd::exec;
    use crate::game::cmd::source::Source;
    use crate::game::Game;

    fn test_game(tag: &str) -> (Game, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("rine_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        (Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true))), dir)
    }

    /// A vanilla-written file must inflate and parse to a `data` compound.
    #[test]
    fn vanilla_scoreboard_dat_parses() {
        let p = Path::new("E:/Projects/Rine-server/vanilla-data/run/world/data/minecraft/scoreboard.dat");
        if !p.exists() {
            return;
        }
        let root = read_root_file(p).expect("vanilla scoreboard.dat");
        assert!(root.iter().any(|(k, _)| k == "data"));
    }

    #[test]
    fn stored_gzip_round_trip() {
        let raw: Vec<u8> = (0..200_000u32).map(|i| (i * 31 % 251) as u8).collect();
        assert_eq!(gunzip(&gzip_stored(&raw)).unwrap(), raw);
        assert_eq!(gunzip(&gzip_stored(&[])).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn scoreboard_fast_paths_and_obj_holders_parity() {
        rine_data::init();
        let (mut g, dir) = test_game("sb_fast");
        let src = Source::game_loop(&g);
        let exec_one = |g: &mut Game, line: &str| -> CmdResult<i32> {
            use std::sync::{Arc, Mutex};
            let out = Arc::new(Mutex::new(Ok(0)));
            let out2 = out.clone();
            let s = src.with_callback(Some(Arc::new(move |_, ok, v| {
                if let Ok(mut guard) = out2.lock() {
                    *guard = if ok { Ok(v) } else { Err(CmdError::key("fail")) };
                }
            })));
            let ch = g.cmds.parse(line, 4)?;
            let inp: Arc<str> = Arc::from(line);
            exec::in_context(g, |g| exec::queue_command(g, inp, ch, s, None));
            let res = out.lock().unwrap().clone();
            res
        };
        assert_eq!(exec_one(&mut g, "scoreboard objectives add a dummy").unwrap(), 1);
        assert_eq!(exec_one(&mut g, "scoreboard objectives add b dummy").unwrap(), 2);
        assert_eq!(exec_one(&mut g, "scoreboard players set #x a 10").unwrap(), 10);
        assert_eq!(exec_one(&mut g, "scoreboard players add #x a 5").unwrap(), 15);
        assert_eq!(exec_one(&mut g, "scoreboard players remove #x a 3").unwrap(), 12);
        assert_eq!(exec_one(&mut g, "scoreboard players get #x a").unwrap(), 12);
        assert_eq!(exec_one(&mut g, "scoreboard players set #y b 7").unwrap(), 7);
        assert_eq!(exec_one(&mut g, "scoreboard players operation #x a += #y b").unwrap(), 19);
        assert_eq!(exec_one(&mut g, "scoreboard players operation #x a >< #y b").unwrap(), 7);
        assert_eq!(score(&g, "#x", "a"), Some(7));
        assert_eq!(score(&g, "#y", "b"), Some(19));
        assert_eq!(exec_one(&mut g, "scoreboard players operation #x a /= #x a").unwrap(), 1);
        assert_eq!(score(&g, "#x", "a"), Some(1));
        assert!(exec_one(&mut g, "scoreboard players operation #x a %= #z b").is_err());

        // `obj_holders` tracks only objective holders cleanly across set/reset/remove.
        let a_oid = g.cs.scoreboard.obj_id("a").unwrap();
        let b_oid = g.cs.scoreboard.obj_id("b").unwrap();
        assert_eq!(start_packets(&g.cs.scoreboard, a_oid).len(), 2);
        assert_eq!(start_packets(&g.cs.scoreboard, b_oid).len(), 3);
        exec_one(&mut g, "scoreboard players reset #x a").unwrap();
        assert_eq!(start_packets(&g.cs.scoreboard, a_oid).len(), 1);
        exec_one(&mut g, "scoreboard players reset #y").unwrap();
        assert_eq!(start_packets(&g.cs.scoreboard, b_oid).len(), 2);
        exec_one(&mut g, "scoreboard objectives remove a").unwrap();
        assert!(g.cs.scoreboard.obj_id("a").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn bench_datapack_scoreboard_100k() {
        use std::sync::Arc;
        rine_data::init();
        let (mut g, dir) = test_game("sb_bench");
        let src = Source::game_loop(&g);
        for cmd in [
            "scoreboard objectives add loop_i dummy",
            "scoreboard objectives add loop_sum dummy",
            "scoreboard players set #i loop_i 0",
            "scoreboard players set #sum loop_sum 0",
        ] {
            let ch = g.cmds.parse(cmd, 2).unwrap();
            let inp: Arc<str> = Arc::from(cmd);
            exec::in_context(&mut g, |g| exec::queue_command(g, inp, ch, src.clone(), None));
        }
        let c1 = "scoreboard players add #i loop_i 1";
        let c2 = "scoreboard players operation #sum loop_sum += #i loop_i";
        let t0 = std::time::Instant::now();
        for _ in 0..50_000 {
            let ch1 = g.cmds.parse(c1, 2).unwrap();
            exec::in_context(&mut g, |g| exec::queue_command(g, Arc::from(c1), ch1, src.clone(), None));
            let ch2 = g.cmds.parse(c2, 2).unwrap();
            exec::in_context(&mut g, |g| exec::queue_command(g, Arc::from(c2), ch2, src.clone(), None));
        }
        let dt = t0.elapsed();
        let sum = score(&g, "#sum", "loop_sum").unwrap();
        println!("datapack scoreboard 100k cmds: {:.3}ms (sum={})", dt.as_secs_f64() * 1e3, sum);
        assert_eq!(sum, (50_000i64 * 50_001 / 2) as i32);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn criteria_and_stats_tracking_parity() {
        use crate::game::player::Player;
        use crate::net::{ClientInfo, NewPlayer};
        use rine_protocol::ids::play::C_AWARD_STATS;
        use std::sync::Arc;
        rine_data::init();
        let (mut g, dir) = test_game("sb_criteria_stats");
        let run = |g: &mut Game, line: &str| {
            let src = Source::game_loop(g);
            let ch = g.cmds.parse(line, 4).unwrap();
            exec::in_context(g, |g| exec::queue_command(g, Arc::from(line), ch, src, None));
        };

        // Spawn two players: Alice (blue team) and Bob (red team).
        let spawn_player = |g: &mut Game, name: &str, eid: i32| -> usize {
            let (_in_tx, in_rx) = crossbeam_channel::unbounded();
            let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
            let np = NewPlayer {
                name: name.to_string(),
                uuid: uuid::Uuid::new_v4(),
                properties: Vec::new(),
                info: ClientInfo::default(),
                inbound: in_rx,
                outbound: out_tx,
                alive: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                backlog: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
                addr: "127.0.0.1:0".parse().unwrap(),
                saved: None,
            };
            let slot = g.players.len();
            let p = Player::new(np, slot, eid, [0.5, 64.0, 0.5], 0, 8);
            g.players.push(Some(p));
            g.by_eid.insert(eid, slot);
            slot
        };
        let alice = spawn_player(&mut g, "Alice", 101);
        let _bob = spawn_player(&mut g, "Bob", 102);

        // Register teams & objectives covering live, combat, teamkill, and stat criteria.
        for cmd in [
            "team add tblue",
            "team modify tblue color blue",
            "team join tblue Alice",
            "team add tred",
            "team modify tred color red",
            "team join tred Bob",
            "scoreboard objectives add hp health",
            "scoreboard objectives add fd food",
            "scoreboard objectives add ar air",
            "scoreboard objectives add arm armor",
            "scoreboard objectives add xpt xp",
            "scoreboard objectives add lvl level",
            "scoreboard objectives add deaths deathCount",
            "scoreboard objectives add pkills playerKillCount",
            "scoreboard objectives add tkills totalKillCount",
            "scoreboard objectives add tk_red teamkill.red",
            "scoreboard objectives add kbt_blue killedByTeam.blue",
            "scoreboard objectives add mined_st minecraft.mined:minecraft.stone",
            "scoreboard objectives add play minecraft.custom:minecraft.play_time",
            "scoreboard objectives add tsd minecraft.custom:minecraft.time_since_death",
        ] {
            run(&mut g, cmd);
        }
        assert_eq!(live_criteria_mask(&g), LIVE_HEALTH | LIVE_FOOD | LIVE_AIR | LIVE_ARMOR | LIVE_XP | LIVE_LEVEL);
        assert!(has_stat_objectives(&g));

        // 1. Live criteria sync on survival tick (health + absorption rounds up via ceil).
        if let Some(p) = g.player(alice) {
            p.health = 15.2;
            p.absorption = 2.0; // 17.2 -> ceil = 18
            p.food = 14;
        }
        let _ = crate::game::cmd::commands::experience::restore(&mut g, 101, 5, 0.5, 60);
        crate::game::survival::tick(&mut g);
        assert_eq!(score(&g, "Alice", "hp"), Some(18));
        assert_eq!(score(&g, "Alice", "fd"), Some(14));
        assert_eq!(score(&g, "Alice", "ar"), Some(300));
        assert_eq!(score(&g, "Alice", "arm"), Some(0));
        assert_eq!(score(&g, "Alice", "xpt"), Some(60));
        assert_eq!(score(&g, "Alice", "lvl"), Some(5));
        assert_eq!(score(&g, "Alice", "play"), Some(1));
        assert_eq!(score(&g, "Alice", "tsd"), Some(1));

        // 2. Stat award & reset propagate to matching scoreboard objectives.
        let stone_id = rine_data::get().blocks.block("stone").unwrap().id;
        g.award_stat(alice, crate::stats::StatKey::mined(stone_id), 4);
        assert_eq!(score(&g, "Alice", "mined_st"), Some(4));
        assert_eq!(g.player(alice).unwrap().stats.get(crate::stats::StatKey::mined(stone_id)), 4);
        g.reset_stat(alice, crate::stats::StatKey::custom(crate::stats::custom::TIME_SINCE_DEATH));
        assert_eq!(score(&g, "Alice", "tsd"), Some(0));
        assert_eq!(g.player(alice).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::TIME_SINCE_DEATH)), 0);

        // 3. Combat & teamkill criteria (Alice on blue kills Bob on red).
        on_player_death(&mut g, "Bob", 102);
        on_player_kill(&mut g, "Alice", 101, "Bob", Some(102), true);
        assert_eq!(score(&g, "Bob", "deaths"), Some(1));
        assert_eq!(score(&g, "Alice", "pkills"), Some(1));
        assert_eq!(score(&g, "Alice", "tkills"), Some(1));
        assert_eq!(score(&g, "Alice", "tk_red"), Some(1));
        assert_eq!(score(&g, "Bob", "kbt_blue"), Some(1));

        // 4. REQUEST_STATS sends C_AWARD_STATS with dirty entries, then 0 entries on repeat.
        g.player(alice).unwrap().out.clear();
        g.send_player_stats(alice);
        let frames = std::mem::take(&mut g.player(alice).unwrap().out);
        assert_eq!(frames.len(), 1);
        let mut r = Reader::new(&frames[0]);
        let _len = r.varint().unwrap();
        let _data_len = r.varint().unwrap();
        assert_eq!(r.varint().unwrap(), C_AWARD_STATS);
        let entry_count = r.varint().unwrap();
        assert!(entry_count >= 3, "expected dirty stats in first packet, got {entry_count}");

        g.send_player_stats(alice);
        let frames2 = std::mem::take(&mut g.player(alice).unwrap().out);
        let mut r2 = Reader::new(&frames2[0]);
        let _len2 = r2.varint().unwrap();
        let _data_len2 = r2.varint().unwrap();
        assert_eq!(r2.varint().unwrap(), C_AWARD_STATS);
        assert_eq!(r2.varint().unwrap(), 0);

        // 5. Removing objectives clears live_mask and stat_obj_count.
        for obj in ["hp", "fd", "ar", "arm", "xpt", "lvl", "mined_st", "play", "tsd"] {
            run(&mut g, &format!("scoreboard objectives remove {obj}"));
        }
        assert_eq!(live_criteria_mask(&g), 0);
        assert!(!has_stat_objectives(&g));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn team_friendly_fire_and_collision_helpers_match_vanilla() {
        let mut sb = State::default();
        let mut red = Team::new("red");
        red.friendly_fire = false;
        red.collision = 1; // never
        red.members.push("Alice".into());
        red.members.push("Bob".into());
        sb.insert_team(red);

        let mut blue = Team::new("blue");
        blue.friendly_fire = true;
        blue.members.push("Carol".into());
        sb.insert_team(blue);

        assert!(!sb.can_harm_player("Alice", "Bob"), "same team with friendlyFire=false blocks PvP");
        assert!(sb.can_harm_player("Alice", "Alice"), "self-damage is always allowed");
        assert!(sb.can_harm_player("Alice", "Carol"), "different teams can harm each other");
        assert!(sb.can_harm_player("Alice", "Outsider"), "team vs non-team allowed");
        assert!(!sb.can_push_holders("Alice", "Bob"), "collisionRule=never blocks pushing");
        assert!(!sb.can_push_holders("Alice", "Carol"), "collisionRule=never blocks pushing across teams");
    }
}
