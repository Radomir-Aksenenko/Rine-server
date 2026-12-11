//! Scoreboard: objectives, scores, teams, display slots (`Scoreboard`,
//! `ServerScoreboard`, `PlayerTeam`), and the commands /scoreboard, /team,
//! /trigger, /teammsg (+ /tm, which shares the teammsg node in the tree).
//!
//! Every player is on one board, so board packets go to all players through
//! `g.broadcast`. Like `ServerScoreboard`, score updates are only sent for
//! objectives shown in a display slot ("tracked"). Save/load use the vanilla
//! `data/scoreboard.dat` layout (gzip NBT).

use crate::game::cmd::feedback;
use crate::game::cmd::select;
use crate::game::cmd::{lit, Commands, Ctx};
use crate::game::Game;
use crate::out;
use ahash::AHashMap;
use bytes::{Bytes, BytesMut};
use rine_command::args::misc::Operation;
use rine_command::args::selector::ScoreHolderArg;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{click_suggest, hover_text, Content, Text};
use rine_protocol::{Reader, Writer};
use std::collections::hash_map::Entry;
use std::path::Path;

// Clientbound play packet ids (protocol 777, vanilla packets.json). Not in
// `rine_protocol::ids::play` yet.
const C_DISGUISED_CHAT: i32 = 33;
const C_RESET_SCORE: i32 = 80;
const C_SET_DISPLAY_OBJECTIVE: i32 = 100;
const C_SET_OBJECTIVE: i32 = 108;
const C_SET_PLAYER_TEAM: i32 = 111;
const C_SET_SCORE: i32 = 112;

/// `DataVersion` of 26.3 saves (read from `vanilla-data/.../scoreboard.dat`).
const DATA_VERSION: i32 = 5023;

/// `DisplaySlot` serialized names, indexed by slot id.
pub const SLOT_NAMES: [&str; 19] = [
    "list",
    "sidebar",
    "below_name",
    "sidebar.team.black",
    "sidebar.team.dark_blue",
    "sidebar.team.dark_green",
    "sidebar.team.dark_aqua",
    "sidebar.team.dark_red",
    "sidebar.team.dark_purple",
    "sidebar.team.gold",
    "sidebar.team.gray",
    "sidebar.team.dark_gray",
    "sidebar.team.blue",
    "sidebar.team.green",
    "sidebar.team.aqua",
    "sidebar.team.red",
    "sidebar.team.light_purple",
    "sidebar.team.yellow",
    "sidebar.team.white",
];
/// `TeamColor` names, indexed by id (also the `ChatFormatting` colour ids).
const COLOR_NAMES: [&str; 16] = [
    "black",
    "dark_blue",
    "dark_green",
    "dark_aqua",
    "dark_red",
    "dark_purple",
    "gold",
    "gray",
    "dark_gray",
    "blue",
    "green",
    "aqua",
    "red",
    "light_purple",
    "yellow",
    "white",
];
/// `Team.Visibility` names, indexed by id.
const VIS_NAMES: [&str; 4] = ["always", "never", "hideForOtherTeams", "hideForOwnTeam"];
/// `Team.CollisionRule` names, indexed by id.
const COLL_NAMES: [&str; 4] = ["always", "never", "pushOtherTeams", "pushOwnTeam"];
/// `ObjectiveCriteria.RenderType` ids: 0 integer, 1 hearts.
const RENDER_NAMES: [&str; 2] = ["integer", "hearts"];

/// Team packet methods (`ClientboundSetPlayerTeamPacket`).
const TEAM_ADD: u8 = 0;
const TEAM_REMOVE: u8 = 1;
const TEAM_CHANGE: u8 = 2;
const TEAM_JOIN: u8 = 3;
const TEAM_LEAVE: u8 = 4;
/// Objective packet methods (`ClientboundSetObjectivePacket`).
const OBJ_ADD: u8 = 0;
const OBJ_REMOVE: u8 = 1;
const OBJ_CHANGE: u8 = 2;

mod handlers;
mod persist;

pub use handlers::register;
pub use persist::{load, on_join, save, save_async};

// ---------------------------------------------------------------------------
// Public types and hooks
// ---------------------------------------------------------------------------

/// `ScoreHolder`: scoreboard name plus the entity it came from (for the
/// feedback display name).
#[derive(Debug, Clone, PartialEq)]
pub struct Holder {
    pub name: String,
    pub entity: Option<i32>,
}

impl Holder {
    pub fn named(name: impl Into<String>) -> Self {
        Self { name: name.into(), entity: None }
    }
    /// `getFeedbackDisplayName()`: entity display name or the literal name.
    pub fn display(&self, g: &Game) -> Text {
        match self.entity {
            Some(e) => feedback::display_name(g, e).on_hover(hover_text(&Text::plain(self.name.clone()))),
            None => Text::plain(self.name.clone()),
        }
    }
}

/// Number format of a score or objective (`NumberFormat` implementations).
#[derive(Clone, Debug, PartialEq)]
pub enum NumFmt {
    Blank,
    Fixed(Text),
    /// Style compound (`StyledFormat`).
    Styled(Tag),
}

impl NumFmt {
    /// `NumberFormat.format(value)`.
    pub fn format(&self, value: i32) -> Text {
        match self {
            NumFmt::Blank => Text::empty(),
            NumFmt::Fixed(t) => t.clone(),
            NumFmt::Styled(tag) => {
                let mut t = select::text_from_tag(tag);
                t.content = Content::Text;
                t.text = value.to_string();
                t
            }
        }
    }
}

/// Compact numeric criterion classifier (`ObjectiveCriteria`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CriteriaKind {
    Dummy,
    Trigger,
    DeathCount,
    PlayerKillCount,
    TotalKillCount,
    Health,
    Food,
    Air,
    Armor,
    Xp,
    Level,
    TeamKill(u8),
    KilledByTeam(u8),
    Stat(crate::stats::StatKey),
}

pub const LIVE_HEALTH: u8 = 1 << 0;
pub const LIVE_FOOD: u8 = 1 << 1;
pub const LIVE_AIR: u8 = 1 << 2;
pub const LIVE_ARMOR: u8 = 1 << 3;
pub const LIVE_XP: u8 = 1 << 4;
pub const LIVE_LEVEL: u8 = 1 << 5;

#[inline]
fn live_bit(kind: CriteriaKind) -> u8 {
    match kind {
        CriteriaKind::Health => LIVE_HEALTH,
        CriteriaKind::Food => LIVE_FOOD,
        CriteriaKind::Air => LIVE_AIR,
        CriteriaKind::Armor => LIVE_ARMOR,
        CriteriaKind::Xp => LIVE_XP,
        CriteriaKind::Level => LIVE_LEVEL,
        _ => 0,
    }
}

#[derive(Clone, Debug)]
pub struct Criteria {
    pub name: String,
    pub kind: CriteriaKind,
    pub trigger: bool,
    pub read_only: bool,
    /// Default render type is hearts.
    pub hearts: bool,
}

fn color_id(name: &str) -> Option<u8> {
    COLOR_NAMES.iter().position(|&c| c == name).map(|i| i as u8)
}

/// `ObjectiveCriteria` by name (registered customs and stat criteria).
fn criteria_of(name: &str) -> Criteria {
    let kind = match name {
        "dummy" => CriteriaKind::Dummy,
        "trigger" => CriteriaKind::Trigger,
        "deathCount" => CriteriaKind::DeathCount,
        "playerKillCount" => CriteriaKind::PlayerKillCount,
        "totalKillCount" => CriteriaKind::TotalKillCount,
        "health" => CriteriaKind::Health,
        "food" => CriteriaKind::Food,
        "air" => CriteriaKind::Air,
        "armor" => CriteriaKind::Armor,
        "xp" => CriteriaKind::Xp,
        "level" => CriteriaKind::Level,
        _ => {
            if let Some(c) = name.strip_prefix("teamkill.").and_then(color_id) {
                CriteriaKind::TeamKill(c)
            } else if let Some(c) = name.strip_prefix("killedByTeam.").and_then(color_id) {
                CriteriaKind::KilledByTeam(c)
            } else if let Some(sk) = crate::stats::StatKey::parse_criteria(name) {
                CriteriaKind::Stat(sk)
            } else {
                CriteriaKind::Dummy
            }
        }
    };
    let (read_only, hearts) = match kind {
        CriteriaKind::Health => (true, true),
        CriteriaKind::Food | CriteriaKind::Air | CriteriaKind::Armor | CriteriaKind::Xp | CriteriaKind::Level => (true, false),
        _ => (false, false),
    };
    Criteria { name: name.to_string(), kind, trigger: kind == CriteriaKind::Trigger, read_only, hearts }
}

#[derive(Clone, Debug)]
pub struct Objective {
    pub name: String,
    pub criteria: Criteria,
    pub display: Text,
    /// 0 integer, 1 hearts.
    pub render: u8,
    pub auto_update: bool,
    pub format: Option<NumFmt>,
}

#[derive(Clone, Debug)]
pub struct Score {
    pub value: i32,
    pub locked: bool,
    pub display: Option<Text>,
    pub format: Option<NumFmt>,
}

impl Default for Score {
    fn default() -> Self {
        Self { value: 0, locked: true, display: None, format: None }
    }
}

#[derive(Clone, Debug)]
pub struct Team {
    pub name: String,
    pub display: Text,
    pub prefix: Text,
    pub suffix: Text,
    pub friendly_fire: bool,
    pub see_invisibles: bool,
    /// `Team.Visibility` id.
    pub name_tag: u8,
    /// `Team.Visibility` id.
    pub death_msg: u8,
    /// `Team.CollisionRule` id.
    pub collision: u8,
    /// `TeamColor` id.
    pub color: Option<u8>,
    pub members: Vec<String>,
}

impl Team {
    pub(crate) fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            display: Text::plain(name),
            prefix: Text::empty(),
            suffix: Text::empty(),
            friendly_fire: true,
            see_invisibles: true,
            name_tag: 0,
            death_msg: 0,
            collision: 0,
            color: None,
            members: Vec::new(),
        }
    }
}

/// Objectives, scores, teams, display slots (`Scoreboard` plus the
/// `ServerScoreboard` tracking state, which is derived from the slots).
#[derive(Default)]
pub struct State {
    objs: Vec<Option<Objective>>,
    obj_idx: AHashMap<String, u32>,
    holder_idx: AHashMap<String, u32>,
    holder_names: Vec<String>,
    scores: AHashMap<(u32, u32), Score>,
    /// Objectives with a score for each holder.
    holder_objs: AHashMap<u32, Vec<u32>>,
    /// Holders with a score in each objective (parallel to `objs`).
    obj_holders: Vec<Vec<u32>>,
    displays: [Option<u32>; 19],
    teams: Vec<Option<Team>>,
    team_idx: AHashMap<String, u32>,
    /// Holder name to team index.
    member_team: AHashMap<String, u32>,
    /// Secondary index: `Scoreboard.objectivesByCriteria` for O(1) criteria dispatch.
    by_criteria: AHashMap<CriteriaKind, Vec<u32>>,
    /// Bitmask of `LIVE_*` criteria that currently have >=1 objective.
    live_mask: u8,
    /// Count of objectives whose criterion is a `StatKey` (fast-path guard).
    stat_obj_count: u32,
}

impl State {
    fn obj_id(&self, name: &str) -> Option<u32> {
        self.obj_idx.get(name).copied()
    }
    fn obj(&self, id: u32) -> Option<&Objective> {
        self.objs.get(id as usize).and_then(|o| o.as_ref())
    }
    fn holder_id(&mut self, name: &str) -> u32 {
        if let Some(&i) = self.holder_idx.get(name) {
            return i;
        }
        let i = self.holder_names.len() as u32;
        self.holder_names.push(name.to_string());
        self.holder_idx.insert(name.to_string(), i);
        i
    }
    fn holder_name(&self, hid: u32) -> &str {
        self.holder_names.get(hid as usize).map(|s| s.as_str()).unwrap_or("")
    }
    pub fn objective_names(&self) -> Vec<&str> {
        self.obj_idx.keys().map(String::as_str).collect()
    }
    pub fn team_names(&self) -> Vec<&str> {
        self.team_idx.keys().map(String::as_str).collect()
    }
    #[inline]
    pub fn has_teams(&self) -> bool {
        !self.team_idx.is_empty()
    }
    fn display_count(&self, oid: u32) -> usize {
        self.displays.iter().filter(|d| **d == Some(oid)).count()
    }
    fn tracked(&self, oid: u32) -> bool {
        self.display_count(oid) > 0
    }
    fn any_tracked(&self) -> bool {
        self.displays.iter().any(|d| d.is_some())
    }
    fn team(&self, tid: u32) -> Option<&Team> {
        self.teams.get(tid as usize).and_then(|t| t.as_ref())
    }
    fn team_by_name(&self, name: &str) -> Option<u32> {
        self.team_idx.get(name).copied()
    }
    pub fn team_of_holder(&self, holder: &str) -> Option<&Team> {
        self.member_team.get(holder).and_then(|t| self.team(*t))
    }
    /// O(1) team id lookup for fast pair checks without borrowing `Team`.
    #[inline]
    pub fn team_id_of_holder(&self, holder: &str) -> Option<u32> {
        self.member_team.get(holder).copied()
    }
    /// True only when at least one team has `friendlyFire = false` and at least one member.
    #[inline]
    pub fn has_disabled_friendly_fire(&self) -> bool {
        !self.member_team.is_empty() && self.teams.iter().flatten().any(|t| !t.friendly_fire && !t.members.is_empty())
    }
    /// Vanilla `Player.canHarmPlayer` / `Team.isAllowFriendlyFire`:
    /// returns `false` only when both holders are on the same team and `friendly_fire == false`.
    #[inline]
    pub fn can_harm_player(&self, attacker: &str, victim: &str) -> bool {
        if attacker == victim {
            return true;
        }
        let Some(a_tid) = self.member_team.get(attacker) else { return true };
        let Some(v_tid) = self.member_team.get(victim) else { return true };
        if a_tid != v_tid {
            return true;
        }
        self.team(*a_tid).map_or(true, |t| t.friendly_fire)
    }
    /// Vanilla `EntitySelector.pushableBy` (`Team.CollisionRule`):
    /// `0 = always`, `1 = never`, `2 = pushOtherTeams`, `3 = pushOwnTeam`.
    #[inline]
    pub fn can_push_teams(&self, a_tid: Option<u32>, b_tid: Option<u32>) -> bool {
        let a_rule = a_tid.and_then(|id| self.team(id)).map_or(0, |t| t.collision);
        if a_rule == 1 {
            return false;
        }
        let b_rule = b_tid.and_then(|id| self.team(id)).map_or(0, |t| t.collision);
        if b_rule == 1 {
            return false;
        }
        let same_team = a_tid.is_some() && a_tid == b_tid;
        (a_rule != 3 && b_rule != 3 || !same_team) && (a_rule != 2 && b_rule != 2 || same_team)
    }
    /// Vanilla `EntitySelector.pushableBy` for two scoreboard holder names (player name or entity UUID string).
    #[inline]
    pub fn can_push_holders(&self, a: &str, b: &str) -> bool {
        self.can_push_teams(self.team_id_of_holder(a), self.team_id_of_holder(b))
    }
    fn objectives(&self) -> impl Iterator<Item = (u32, &Objective)> {
        self.objs.iter().enumerate().filter_map(|(i, o)| o.as_ref().map(|o| (i as u32, o)))
    }
    fn teams(&self) -> impl Iterator<Item = &Team> {
        self.teams.iter().flatten()
    }
    fn insert_objective(&mut self, o: Objective) -> u32 {
        let id = self.objs.len() as u32;
        let kind = o.criteria.kind;
        self.obj_idx.insert(o.name.clone(), id);
        self.objs.push(Some(o));
        self.obj_holders.push(Vec::new());
        self.by_criteria.entry(kind).or_default().push(id);
        self.live_mask |= live_bit(kind);
        if matches!(kind, CriteriaKind::Stat(_)) {
            self.stat_obj_count += 1;
        }
        id
    }
    /// Plain insert used by `load` (no packets, no clients yet).
    pub(crate) fn insert_team(&mut self, t: Team) -> u32 {
        let id = self.teams.len() as u32;
        self.team_idx.insert(t.name.clone(), id);
        for m in &t.members {
            self.member_team.insert(m.clone(), id);
        }
        self.teams.push(Some(t));
        id
    }
}

/// `Scoreboard.getTrackedPlayers()` (wildcard `*`): holders with scores.
pub fn tracked_holders(g: &Game) -> Vec<Holder> {
    let sb = &g.cs.scoreboard;
    let mut v: Vec<(u32, &String)> = sb.holder_objs.iter().filter(|(_, o)| !o.is_empty()).map(|(h, _)| (*h, &sb.holder_names[*h as usize])).collect();
    v.sort_by_key(|(h, _)| *h);
    v.into_iter().map(|(_, n)| Holder::named(n.clone())).collect()
}

/// Set a score, creating it (`getOrCreatePlayerScore(...).set(v)`).
pub fn set_score(g: &mut Game, holder: &Holder, objective: &str, value: i32) {
    let Some(oid) = g.cs.scoreboard.obj_id(objective) else { return };
    let mut a = acc(g, holder, oid);
    acc_set(g, holder, &mut a, value);
}

/// Bitmask of live player criteria (`LIVE_*`) that have active objectives.
#[inline]
pub fn live_criteria_mask(g: &Game) -> u8 {
    g.cs.scoreboard.live_mask
}

/// True if any objective tracks a `StatKey` criterion.
#[inline]
pub fn has_stat_objectives(g: &Game) -> bool {
    g.cs.scoreboard.stat_obj_count > 0
}

/// `ServerPlayer.updateScoreForCriteria(criteria, value)` (`forceWritable = true`).
pub fn update_criteria(g: &mut Game, holder_name: &str, holder_eid: Option<i32>, kind: CriteriaKind, value: i32) {
    let oids: Vec<u32> = match g.cs.scoreboard.by_criteria.get(&kind) {
        Some(v) if !v.is_empty() => v.clone(),
        _ => return,
    };
    let h = Holder { name: holder_name.to_string(), entity: holder_eid };
    for oid in oids {
        put_value(g, &h, oid, value);
    }
}

/// `Scoreboard.forAllObjectives(criteria, holder, s -> s.add(delta))` (`forceWritable = true`).
pub fn add_criteria(g: &mut Game, holder_name: &str, holder_eid: Option<i32>, kind: CriteriaKind, delta: i32) {
    let oids: Vec<u32> = match g.cs.scoreboard.by_criteria.get(&kind) {
        Some(v) if !v.is_empty() => v.clone(),
        _ => return,
    };
    let h = Holder { name: holder_name.to_string(), entity: holder_eid };
    for oid in oids {
        let mut a = acc(g, &h, oid);
        let cur = g.cs.scoreboard.scores.get(&(a.hid, oid)).map_or(0, |s| s.value);
        acc_set(g, &h, &mut a, cur.wrapping_add(delta));
    }
}

/// `ServerPlayer.die`: increments `deathCount` objectives.
pub fn on_player_death(g: &mut Game, victim_name: &str, victim_eid: i32) {
    add_criteria(g, victim_name, Some(victim_eid), CriteriaKind::DeathCount, 1);
}

/// `ServerPlayer.awardKillScore`: increments `totalKillCount`, `playerKillCount`,
/// `teamkill.<victim_team_color>`, and `killedByTeam.<killer_team_color>`.
pub fn on_player_kill(
    g: &mut Game,
    killer_name: &str,
    killer_eid: i32,
    victim_name: &str,
    victim_eid: Option<i32>,
    victim_is_player: bool,
) {
    add_criteria(g, killer_name, Some(killer_eid), CriteriaKind::TotalKillCount, 1);
    if victim_is_player {
        add_criteria(g, killer_name, Some(killer_eid), CriteriaKind::PlayerKillCount, 1);
    }
    let victim_color = g.cs.scoreboard.team_of_holder(victim_name).and_then(|t| t.color);
    if let Some(c) = victim_color {
        add_criteria(g, killer_name, Some(killer_eid), CriteriaKind::TeamKill(c), 1);
    }
    let killer_color = g.cs.scoreboard.team_of_holder(killer_name).and_then(|t| t.color);
    if let Some(c) = killer_color {
        add_criteria(g, victim_name, victim_eid, CriteriaKind::KilledByTeam(c), 1);
    }
}

/// Cached `ServerPlayer.lastRecorded*` sentinels for live scoreboard criteria sync.
#[derive(Debug)]
pub struct PlayerCriteriaCache {
    health: f32,
    food: i32,
    air: i32,
    armor: i32,
    xp: i32,
    level: i32,
}

impl Default for PlayerCriteriaCache {
    fn default() -> Self {
        Self {
            health: f32::MIN,
            food: i32::MIN,
            air: i32::MIN,
            armor: i32::MIN,
            xp: i32::MIN,
            level: i32::MIN,
        }
    }
}

/// Vanilla `ServerPlayer.doTick` + `checkMovementStatistics` per-tick stat awards and live criteria sync.
#[allow(clippy::too_many_arguments)]
pub fn tick_player_stats_and_criteria(
    g: &mut Game,
    slot: usize,
    eid: i32,
    air: i32,
    sleeping: bool,
    jumped: bool,
    mflags: u8,
    move_delta: Option<(f64, f64, f64, f64, f64)>,
    cache: &mut PlayerCriteriaCache,
) {
    use crate::stats::custom;
    let swimming = mflags & (1 << 0) != 0;
    let eye_in_water = mflags & (1 << 1) != 0;
    let feet_in_water = mflags & (1 << 2) != 0;
    let feet_climbable = mflags & (1 << 3) != 0;
    let on_ground = mflags & (1 << 4) != 0;
    let sprinting = mflags & (1 << 5) != 0;
    let sneaking = mflags & (1 << 6) != 0;
    let fall_flying = mflags & (1 << 7) != 0;

    g.award_custom_stat(slot, custom::PLAY_TIME, 1);
    g.award_custom_stat(slot, custom::TOTAL_WORLD_TIME, 1);
    if g.player(slot).is_some_and(|p| !p.dead) {
        g.award_custom_stat(slot, custom::TIME_SINCE_DEATH, 1);
    }
    if sneaking {
        g.award_custom_stat(slot, custom::SNEAK_TIME, 1);
    }
    if !sleeping {
        g.award_custom_stat(slot, custom::TIME_SINCE_REST, 1);
    }
    if jumped {
        g.award_custom_stat(slot, custom::JUMP, 1);
    }
    if let Some((_, dy, _, horiz, dist)) = move_delta {
        if swimming {
            let d_cm = ((dist as f32) * 100.0).round() as i32;
            if d_cm > 0 { g.award_custom_stat(slot, custom::SWIM_ONE_CM, d_cm); }
        } else if eye_in_water {
            let d_cm = ((dist as f32) * 100.0).round() as i32;
            if d_cm > 0 { g.award_custom_stat(slot, custom::WALK_UNDER_WATER_ONE_CM, d_cm); }
        } else if feet_in_water {
            let h_cm = ((horiz as f32) * 100.0).round() as i32;
            if h_cm > 0 { g.award_custom_stat(slot, custom::WALK_ON_WATER_ONE_CM, h_cm); }
        } else if feet_climbable {
            if dy > 0.0 { g.award_custom_stat(slot, custom::CLIMB_ONE_CM, (dy * 100.0).round() as i32); }
        } else if on_ground {
            let h_cm = ((horiz as f32) * 100.0).round() as i32;
            if h_cm > 0 {
                let id = if sprinting { custom::SPRINT_ONE_CM } else if sneaking { custom::CROUCH_ONE_CM } else { custom::WALK_ONE_CM };
                g.award_custom_stat(slot, id, h_cm);
            }
        } else if fall_flying {
            let d_cm = ((dist as f32) * 100.0).round() as i32;
            if d_cm > 0 { g.award_custom_stat(slot, custom::AVIATE_ONE_CM, d_cm); }
        } else {
            let h_cm = ((horiz as f32) * 100.0).round() as i32;
            if h_cm > 25 { g.award_custom_stat(slot, custom::FLY_ONE_CM, h_cm); }
        }
    }

    if let Some((pname, hp_abs, food_lvl)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.health + p.absorption, p.food)) {
        let mask = live_criteria_mask(g);
        let armor_val = g.cs.effect.attr_value(eid, super::effect::ATTR_ARMOR).floor() as i32;
        let (xp_level, _, xp_total) = super::experience::snapshot(g, eid);

        if hp_abs != cache.health {
            cache.health = hp_abs;
            if mask & LIVE_HEALTH != 0 { update_criteria(g, &pname, Some(eid), CriteriaKind::Health, hp_abs.ceil() as i32); }
        }
        if food_lvl != cache.food {
            cache.food = food_lvl;
            if mask & LIVE_FOOD != 0 { update_criteria(g, &pname, Some(eid), CriteriaKind::Food, food_lvl); }
        }
        if air != cache.air {
            cache.air = air;
            if mask & LIVE_AIR != 0 { update_criteria(g, &pname, Some(eid), CriteriaKind::Air, air); }
        }
        if armor_val != cache.armor {
            cache.armor = armor_val;
            if mask & LIVE_ARMOR != 0 { update_criteria(g, &pname, Some(eid), CriteriaKind::Armor, armor_val); }
        }
        if xp_total != cache.xp {
            cache.xp = xp_total;
            if mask & LIVE_XP != 0 { update_criteria(g, &pname, Some(eid), CriteriaKind::Xp, xp_total); }
        }
        if xp_level != cache.level {
            cache.level = xp_level;
            if mask & LIVE_LEVEL != 0 { update_criteria(g, &pname, Some(eid), CriteriaKind::Level, xp_level); }
        }
    }
}

impl Game {
    pub fn save_all_stats(&mut self, sync: bool) {
        let dir = self.shared.config.world_dir.clone();
        for p in self.players.iter_mut().flatten() {
            crate::stats::save_for(&dir, p.uuid, &mut p.stats, sync, false, |job| {
                crate::game::world::spawn_background(job)
            });
        }
    }

    /// `ServerPlayer.awardStat(stat, count)`: increments player stats and matching scoreboard objectives.
    #[inline]
    pub fn award_stat(&mut self, slot: usize, key: crate::stats::StatKey, count: i32) {
        if count == 0 {
            return;
        }
        let Some(p) = self.player(slot) else { return };
        p.stats.increment(key, count);
        if has_stat_objectives(self) {
            let Some((name, eid)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.eid)) else { return };
            add_criteria(self, &name, Some(eid), CriteriaKind::Stat(key), count);
        }
    }

    /// `ServerPlayer.awardStat(Identifier, count)` for custom stats.
    #[inline]
    pub fn award_custom_stat(&mut self, slot: usize, custom_id: u32, count: i32) {
        self.award_stat(slot, crate::stats::StatKey::custom(custom_id), count);
    }

    /// `ServerPlayer.resetStat(stat)`: resets stat to 0 and sets matching scoreboard objectives to 0.
    #[inline]
    pub fn reset_stat(&mut self, slot: usize, key: crate::stats::StatKey) {
        let Some(p) = self.player(slot) else { return };
        p.stats.set_value(key, 0);
        if has_stat_objectives(self) {
            let Some((name, eid)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.name.clone(), p.eid)) else { return };
            update_criteria(self, &name, Some(eid), CriteriaKind::Stat(key), 0);
        }
    }

    /// `ServerStatsCounter.sendStats(player)`: encodes dirty stats as `ClientboundAwardStatsPacket`.
    pub fn send_player_stats(&mut self, slot: usize) {
        let Some(p) = self.player(slot) else { return };
        let pkt = p.stats.encode_dirty_packet();
        p.send(pkt);
    }
}

/// Objective id lookup without allocating.
#[inline]
pub fn objective_id(g: &Game, objective: &str) -> Option<u32> {
    g.cs.scoreboard.obj_id(objective)
}

/// Writable check for an already resolved objective id.
#[inline]
pub fn objective_writable_id(g: &Game, oid: u32) -> bool {
    g.cs.scoreboard.obj(oid).is_some_and(|o| !o.criteria.read_only)
}

/// Score of a holder by already resolved objective id.
#[inline]
pub fn score_by_id(g: &Game, holder: &str, oid: u32) -> Option<i32> {
    let sb = &g.cs.scoreboard;
    let hid = *sb.holder_idx.get(holder)?;
    sb.scores.get(&(hid, oid)).map(|s| s.value)
}

/// Objective exists (`ObjectiveArgument.getObjective`: else
/// `arguments.objective.notFound`).
pub fn objective_exists(g: &Game, objective: &str) -> bool {
    g.cs.scoreboard.obj_id(objective).is_some()
}

/// `ObjectiveArgument.getWritableObjective`: read-only criteria error.
pub fn objective_writable(g: &Game, objective: &str) -> bool {
    g.cs.scoreboard.obj_id(objective).is_some_and(|o| objective_writable_id(g, o))
}

/// `PlayerTeam.formatNameForTeam(team of holder, name)`.
pub fn team_format(g: &Game, holder: &str, name: Text) -> Text {
    match g.cs.scoreboard.team_of_holder(holder) {
        None => name,
        Some(t) => {
            let mut out = Text::empty().push(t.prefix.clone()).push(name).push(t.suffix.clone());
            if let Some(c) = t.color {
                out = out.color(COLOR_NAMES[c as usize & 15]);
            }
            out
        }
    }
}

/// Team name of a score holder.
pub fn team_of(g: &Game, holder: &str) -> Option<String> {
    g.cs.scoreboard.team_of_holder(holder).map(|t| t.name.clone())
}

/// Score of a holder in an objective.
pub fn score(g: &Game, holder: &str, objective: &str) -> Option<i32> {
    let sb = &g.cs.scoreboard;
    let oid = sb.obj_id(objective)?;
    let hid = *sb.holder_idx.get(holder)?;
    sb.scores.get(&(hid, oid)).map(|s| s.value)
}

/// `score` text component value (`ScoreContents.getScore`): formatted
/// score or empty.
pub fn format_score(g: &Game, holder: &str, objective: &str) -> Text {
    let sb = &g.cs.scoreboard;
    let Some(oid) = sb.obj_id(objective) else { return Text::empty() };
    let Some(hid) = sb.holder_idx.get(holder).copied() else { return Text::empty() };
    let Some(s) = sb.scores.get(&(hid, oid)) else { return Text::empty() };
    let fmt = s.format.as_ref().or_else(|| sb.obj(oid).and_then(|o| o.format.as_ref()));
    match fmt {
        Some(f) => f.format(s.value),
        None => Text::plain(s.value.to_string()),
    }
}

// ---------------------------------------------------------------------------
// Packets
// ---------------------------------------------------------------------------

fn bcast(g: &mut Game, p: Bytes) {
    g.broadcast.push(p);
}

fn to_slot(g: &mut Game, slot: usize, p: Bytes) {
    if let Some(Some(pl)) = g.players.get_mut(slot) {
        pl.send_frame(p);
    }
}

fn write_fmt(b: &mut BytesMut, f: Option<&NumFmt>) {
    match f {
        None => b.w_bool(false),
        Some(f) => {
            b.w_bool(true);
            match f {
                NumFmt::Blank => b.w_varint(0),
                NumFmt::Styled(t) => {
                    b.w_varint(1);
                    t.write_network(b);
                }
                NumFmt::Fixed(t) => {
                    b.w_varint(2);
                    out::write_text(b, t);
                }
            }
        }
    }
}

fn set_score_pkt(owner: &str, obj: &str, s: &Score) -> Bytes {
    out::frame_packet(C_SET_SCORE, |b| {
        b.w_str(owner);
        b.w_str(obj);
        b.w_varint(s.value);
        match &s.display {
            Some(t) => {
                b.w_bool(true);
                out::write_text(b, t);
            }
            None => b.w_bool(false),
        }
        write_fmt(b, s.format.as_ref());
    })
}

fn reset_score_pkt(owner: &str, obj: Option<&str>) -> Bytes {
    out::frame_packet(C_RESET_SCORE, |b| {
        b.w_str(owner);
        match obj {
            Some(o) => {
                b.w_bool(true);
                b.w_str(o);
            }
            None => b.w_bool(false),
        }
    })
}

fn display_pkt(slot: usize, name: &str) -> Bytes {
    out::frame_packet(C_SET_DISPLAY_OBJECTIVE, |b| {
        b.w_varint(slot as i32);
        b.w_str(name);
    })
}

fn objective_pkt(o: &Objective, method: u8) -> Bytes {
    out::frame_packet(C_SET_OBJECTIVE, |b| {
        b.w_str(&o.name);
        b.w_u8(method);
        if method == OBJ_ADD || method == OBJ_CHANGE {
            out::write_text(b, &o.display);
            b.w_varint(o.render as i32);
            write_fmt(b, o.format.as_ref());
        }
    })
}

fn team_pkt(t: &Team, method: u8, players: &[String]) -> Bytes {
    out::frame_packet(C_SET_PLAYER_TEAM, |b| {
        b.w_str(&t.name);
        b.w_u8(method);
        if method == TEAM_ADD || method == TEAM_CHANGE {
            out::write_text(b, &t.display);
            out::write_text(b, &t.prefix);
            out::write_text(b, &t.suffix);
            b.w_varint(t.name_tag as i32);
            b.w_varint(t.collision as i32);
            match t.color {
                Some(c) => {
                    b.w_bool(true);
                    b.w_varint(c as i32);
                }
                None => b.w_bool(false),
            }
            let options = (t.friendly_fire as u8) | ((t.see_invisibles as u8) << 1);
            b.w_u8(options);
        }
        if method == TEAM_ADD || method == TEAM_JOIN || method == TEAM_LEAVE {
            b.w_varint(players.len() as i32);
            for p in players {
                b.w_str(p);
            }
        }
    })
}

/// Packets of `ServerScoreboard.getStartTrackingPackets`.
fn start_packets(sb: &State, oid: u32) -> Vec<Bytes> {
    let Some(o) = sb.obj(oid) else { return Vec::new() };
    let mut v = vec![objective_pkt(o, OBJ_ADD)];
    for (slot, d) in sb.displays.iter().enumerate() {
        if *d == Some(oid) {
            v.push(display_pkt(slot, &o.name));
        }
    }
    if let Some(list) = sb.obj_holders.get(oid as usize) {
        let mut holders = list.clone();
        holders.sort_unstable();
        for h in holders {
            if let Some(s) = sb.scores.get(&(h, oid)) {
                v.push(set_score_pkt(sb.holder_name(h), &o.name, s));
            }
        }
    }
    v
}

// ---------------------------------------------------------------------------
// Tracking and display slots (`ServerScoreboard`)
// ---------------------------------------------------------------------------

fn start_tracking(g: &mut Game, oid: u32) {
    let pkts = start_packets(&g.cs.scoreboard, oid);
    for p in pkts {
        bcast(g, p);
    }
}

fn stop_tracking(g: &mut Game, oid: u32) {
    let pkt = match g.cs.scoreboard.obj(oid) {
        Some(o) => objective_pkt(o, OBJ_REMOVE),
        None => return,
    };
    bcast(g, pkt);
}

/// `ServerScoreboard.setDisplayObjective`.
fn set_display(g: &mut Game, slot: usize, new: Option<u32>) {
    let old = g.cs.scoreboard.displays[slot];
    if old == new {
        // Same objective again: vanilla only re-sends the slot packet.
        if let Some(name) = new.and_then(|n| g.cs.scoreboard.obj(n)).map(|o| o.name.clone()) {
            bcast(g, display_pkt(slot, &name));
        }
        return;
    }
    let was_tracked_new = new.is_some_and(|n| g.cs.scoreboard.displays.iter().enumerate().any(|(i, d)| i != slot && *d == Some(n)));
    g.cs.scoreboard.displays[slot] = new;
    let new_name = new.and_then(|n| g.cs.scoreboard.obj(n)).map(|o| o.name.clone()).unwrap_or_default();
    if let Some(o) = old {
        if g.cs.scoreboard.display_count(o) > 0 {
            bcast(g, display_pkt(slot, &new_name));
        } else {
            stop_tracking(g, o);
        }
    }
    if let Some(n) = new {
        if was_tracked_new {
            bcast(g, display_pkt(slot, &new_name));
        } else {
            start_tracking(g, n);
        }
    }
}

/// `onObjectiveChanged`: objective packet only when tracked.
fn objective_changed(g: &mut Game, oid: u32) {
    let pkt = {
        let sb = &g.cs.scoreboard;
        if !sb.tracked(oid) {
            return;
        }
        match sb.obj(oid) {
            Some(o) => objective_pkt(o, OBJ_CHANGE),
            None => return,
        }
    };
    bcast(g, pkt);
}

/// Remove an objective (`Scoreboard.removeObjective`).
fn remove_objective(g: &mut Game, oid: u32) {
    for slot in 0..19 {
        if g.cs.scoreboard.displays[slot] == Some(oid) {
            set_display(g, slot, None);
        }
    }
    let sb = &mut g.cs.scoreboard;
    let Some((name, kind)) = sb.obj(oid).map(|o| (o.name.clone(), o.criteria.kind)) else { return };
    sb.obj_idx.remove(&name);
    sb.objs[oid as usize] = None;
    if let Some(list) = sb.by_criteria.get_mut(&kind) {
        list.retain(|&o| o != oid);
        if list.is_empty() {
            sb.by_criteria.remove(&kind);
            sb.live_mask &= !live_bit(kind);
        }
    }
    if matches!(kind, CriteriaKind::Stat(_)) {
        sb.stat_obj_count = sb.stat_obj_count.saturating_sub(1);
    }
    let holders = sb.obj_holders.get_mut(oid as usize).map(std::mem::take).unwrap_or_default();
    for hid in holders {
        sb.scores.remove(&(hid, oid));
        if let Some(l) = sb.holder_objs.get_mut(&hid) {
            l.retain(|o| *o != oid);
        }
    }
}

// ---------------------------------------------------------------------------
// Scores (`Scoreboard.getOrCreatePlayerScore` and `ScoreAccess`)
// ---------------------------------------------------------------------------

/// Auto display name of a holder (`displayAutoUpdate`).
fn auto_display(g: &Game, h: &Holder, oid: u32) -> Option<Text> {
    let auto = g.cs.scoreboard.obj(oid).is_some_and(|o| o.auto_update);
    if !auto {
        return None;
    }
    h.entity.map(|e| feedback::display_name(g, e))
}

/// A score access: `requiresSync` is `created` until the first send.
struct Acc {
    hid: u32,
    oid: u32,
    created: bool,
}

fn acc(g: &mut Game, h: &Holder, oid: u32) -> Acc {
    let sb = &mut g.cs.scoreboard;
    let hid = sb.holder_id(&h.name);
    let created = match sb.scores.entry((hid, oid)) {
        Entry::Occupied(_) => false,
        Entry::Vacant(e) => {
            e.insert(Score::default());
            sb.holder_objs.entry(hid).or_default().push(oid);
            if let Some(oh) = sb.obj_holders.get_mut(oid as usize) {
                oh.push(hid);
            }
            true
        }
    };
    Acc { hid, oid, created }
}

fn acc_value(g: &Game, a: &Acc) -> i32 {
    g.cs.scoreboard.scores.get(&(a.hid, a.oid)).map(|s| s.value).unwrap_or(0)
}

/// `onScoreChanged`: score packet when the objective is tracked.
fn send_score(g: &mut Game, hid: u32, oid: u32) {
    let pkt = {
        let sb = &g.cs.scoreboard;
        if !sb.tracked(oid) {
            return;
        }
        match (sb.obj(oid), sb.scores.get(&(hid, oid))) {
            (Some(o), Some(s)) => set_score_pkt(sb.holder_name(hid), &o.name, s),
            _ => return,
        }
    };
    bcast(g, pkt);
}

/// `ScoreAccess.set` with auto display.
fn acc_set(g: &mut Game, h: &Holder, a: &mut Acc, value: i32) {
    let auto = auto_display(g, h, a.oid);
    let mut changed = a.created;
    if let Some(s) = g.cs.scoreboard.scores.get_mut(&(a.hid, a.oid)) {
        if let Some(nd) = auto {
            if s.display.as_ref() != Some(&nd) {
                s.display = Some(nd);
                changed = true;
            }
        }
        if value != s.value {
            s.value = value;
            changed = true;
        }
    }
    if changed {
        send_score(g, a.hid, a.oid);
    }
    a.created = false;
}

/// `ScoreAccess.display(display)`.
fn acc_display(g: &mut Game, a: &mut Acc, display: Option<Text>) {
    let mut send = a.created;
    if let Some(s) = g.cs.scoreboard.scores.get_mut(&(a.hid, a.oid)) {
        if s.display != display {
            send = true;
        }
        s.display = display;
    }
    if send {
        send_score(g, a.hid, a.oid);
    }
    a.created = false;
}

/// `ScoreAccess.numberFormatOverride`: always sends.
fn acc_format(g: &mut Game, a: &mut Acc, fmt: Option<NumFmt>) {
    if let Some(s) = g.cs.scoreboard.scores.get_mut(&(a.hid, a.oid)) {
        s.format = fmt;
    }
    send_score(g, a.hid, a.oid);
    a.created = false;
}

/// `ScoreAccess.locked()` / `unlock()` / `lock()`.
fn acc_lock(g: &mut Game, a: &mut Acc, locked: bool) {
    if let Some(s) = g.cs.scoreboard.scores.get_mut(&(a.hid, a.oid)) {
        s.locked = locked;
    }
    if a.created {
        send_score(g, a.hid, a.oid);
    }
    a.created = false;
}

fn acc_locked(g: &Game, a: &Acc) -> bool {
    g.cs.scoreboard.scores.get(&(a.hid, a.oid)).map(|s| s.locked).unwrap_or(true)
}

/// `ScoreAccess.set` on a holder with auto display (no access state kept).
fn put_value(g: &mut Game, h: &Holder, oid: u32, value: i32) {
    let mut a = acc(g, h, oid);
    acc_set(g, h, &mut a, value);
}

#[inline]
fn obj_at(objs: &[Option<Objective>], oid: u32) -> Option<&Objective> {
    objs.get(oid as usize).and_then(|o| o.as_ref())
}

/// Single-lookup set for a named holder (no `Holder` or `Vec` alloc).
fn set_named_score(g: &mut Game, hname: &str, oid: u32, value: i32) {
    let pkt = {
        let sb = &mut g.cs.scoreboard;
        let tracked = sb.tracked(oid);
        let hid = sb.holder_id(hname);
        let State { scores, objs, holder_names, holder_objs, obj_holders, .. } = sb;
        match scores.entry((hid, oid)) {
            Entry::Occupied(mut e) => {
                let s = e.get_mut();
                if s.value == value {
                    return;
                }
                s.value = value;
                if tracked {
                    obj_at(objs, oid).map(|o| set_score_pkt(&holder_names[hid as usize], &o.name, s))
                } else {
                    None
                }
            }
            Entry::Vacant(e) => {
                let s = e.insert(Score { value, ..Score::default() });
                let pkt = if tracked {
                    obj_at(objs, oid).map(|o| set_score_pkt(&holder_names[hid as usize], &o.name, s))
                } else {
                    None
                };
                holder_objs.entry(hid).or_default().push(oid);
                if let Some(oh) = obj_holders.get_mut(oid as usize) {
                    oh.push(hid);
                }
                pkt
            }
        }
    };
    if let Some(pkt) = pkt {
        bcast(g, pkt);
    }
}

/// Single-lookup add/remove for a named holder.
fn add_named_score(g: &mut Game, hname: &str, oid: u32, value: i32, add: bool) -> i32 {
    let (new, pkt) = {
        let sb = &mut g.cs.scoreboard;
        let tracked = sb.tracked(oid);
        let hid = sb.holder_id(hname);
        let State { scores, objs, holder_names, holder_objs, obj_holders, .. } = sb;
        match scores.entry((hid, oid)) {
            Entry::Occupied(mut e) => {
                let s = e.get_mut();
                let new = if add { s.value.wrapping_add(value) } else { s.value.wrapping_sub(value) };
                let changed = new != s.value;
                s.value = new;
                let pkt = if changed && tracked {
                    obj_at(objs, oid).map(|o| set_score_pkt(&holder_names[hid as usize], &o.name, s))
                } else {
                    None
                };
                (new, pkt)
            }
            Entry::Vacant(e) => {
                let new = if add { value } else { 0i32.wrapping_sub(value) };
                let s = e.insert(Score { value: new, ..Score::default() });
                let pkt = if tracked {
                    obj_at(objs, oid).map(|o| set_score_pkt(&holder_names[hid as usize], &o.name, s))
                } else {
                    None
                };
                holder_objs.entry(hid).or_default().push(oid);
                if let Some(oh) = obj_holders.get_mut(oid as usize) {
                    oh.push(hid);
                }
                (new, pkt)
            }
        }
    };
    if let Some(pkt) = pkt {
        bcast(g, pkt);
    }
    new
}

/// Named-to-named `scoreboard players operation` fast path.
fn op_named_scores(g: &mut Game, tname: &str, toid: u32, op: Operation, sname: &str, soid: u32) -> CmdResult<i32> {
    let (t_created, s_created, a, b, thid, shid) = {
        let sb = &mut g.cs.scoreboard;
        let thid = sb.holder_id(tname);
        let t_created = match sb.scores.entry((thid, toid)) {
            Entry::Occupied(_) => false,
            Entry::Vacant(e) => {
                e.insert(Score::default());
                sb.holder_objs.entry(thid).or_default().push(toid);
                if let Some(oh) = sb.obj_holders.get_mut(toid as usize) {
                    oh.push(thid);
                }
                true
            }
        };
        let shid = sb.holder_id(sname);
        let s_created = if thid == shid && toid == soid {
            false
        } else {
            match sb.scores.entry((shid, soid)) {
                Entry::Occupied(_) => false,
                Entry::Vacant(e) => {
                    e.insert(Score::default());
                    sb.holder_objs.entry(shid).or_default().push(soid);
                    if let Some(oh) = sb.obj_holders.get_mut(soid as usize) {
                        oh.push(shid);
                    }
                    true
                }
            }
        };
        let a = sb.scores.get(&(thid, toid)).map_or(0, |s| s.value);
        let b = sb.scores.get(&(shid, soid)).map_or(0, |s| s.value);
        (t_created, s_created, a, b, thid, shid)
    };
    let (na, swap) = handlers::apply_op(op, a, b)?;
    let (pkt1, pkt2) = {
        let sb = &mut g.cs.scoreboard;
        let t_tracked = sb.tracked(toid);
        let s_tracked = sb.tracked(soid);
        let State { scores, objs, holder_names, .. } = sb;
        let pkt1 = scores.get_mut(&(thid, toid)).and_then(|s| {
            let changed = t_created || na != s.value;
            s.value = na;
            if changed && t_tracked {
                obj_at(objs, toid).map(|o| set_score_pkt(&holder_names[thid as usize], &o.name, s))
            } else {
                None
            }
        });
        let pkt2 = if let Some(sv) = swap {
            if thid == shid && toid == soid {
                None
            } else {
                scores.get_mut(&(shid, soid)).and_then(|s| {
                    let changed = s_created || sv != s.value;
                    s.value = sv;
                    if changed && s_tracked {
                        obj_at(objs, soid).map(|o| set_score_pkt(&holder_names[shid as usize], &o.name, s))
                    } else {
                        None
                    }
                })
            }
        } else {
            None
        };
        (pkt1, pkt2)
    };
    if let Some(p) = pkt1 {
        bcast(g, p);
    }
    if let Some(p) = pkt2 {
        bcast(g, p);
    }
    Ok(na)
}

/// `Scoreboard.resetSinglePlayerScore`.
fn reset_single(g: &mut Game, hname: &str, oid: u32) {
    let Some(hid) = g.cs.scoreboard.holder_idx.get(hname).copied() else { return };
    if g.cs.scoreboard.scores.remove(&(hid, oid)).is_none() {
        return;
    }
    if let Some(oh) = g.cs.scoreboard.obj_holders.get_mut(oid as usize) {
        oh.retain(|h| *h != hid);
    }
    let empty = {
        let l = g.cs.scoreboard.holder_objs.entry(hid).or_default();
        l.retain(|o| *o != oid);
        l.is_empty()
    };
    if empty {
        g.cs.scoreboard.holder_objs.remove(&hid);
        if g.cs.scoreboard.any_tracked() {
            bcast(g, reset_score_pkt(hname, None));
        }
    } else if g.cs.scoreboard.tracked(oid) {
        let oname = g.cs.scoreboard.obj(oid).map(|o| o.name.clone()).unwrap_or_default();
        bcast(g, reset_score_pkt(hname, Some(&oname)));
    }
}

/// `Scoreboard.resetAllPlayerScores`.
fn reset_all(g: &mut Game, hname: &str) {
    let Some(hid) = g.cs.scoreboard.holder_idx.get(hname).copied() else { return };
    let Some(objs) = g.cs.scoreboard.holder_objs.remove(&hid) else { return };
    for o in objs {
        g.cs.scoreboard.scores.remove(&(hid, o));
        if let Some(oh) = g.cs.scoreboard.obj_holders.get_mut(o as usize) {
            oh.retain(|h| *h != hid);
        }
    }
    if g.cs.scoreboard.any_tracked() {
        bcast(g, reset_score_pkt(hname, None));
    }
}

/// Scores of a holder as (objective id, value), in objective order.
fn holder_scores(g: &Game, hname: &str) -> Vec<(u32, i32)> {
    let sb = &g.cs.scoreboard;
    let Some(hid) = sb.holder_idx.get(hname).copied() else { return Vec::new() };
    let mut v: Vec<(u32, i32)> = sb.holder_objs.get(&hid).map(|l| l.iter().filter_map(|o| sb.scores.get(&(hid, *o)).map(|s| (*o, s.value))).collect()).unwrap_or_default();
    v.sort_by_key(|(o, _)| *o);
    v
}

// ---------------------------------------------------------------------------
// Teams (`ServerScoreboard` team hooks)
// ---------------------------------------------------------------------------

fn add_team(g: &mut Game, name: &str) -> u32 {
    let t = Team::new(name);
    let pkt = team_pkt(&t, TEAM_ADD, &[]);
    let tid = g.cs.scoreboard.insert_team(t);
    bcast(g, pkt);
    tid
}

fn sync_push_team_cache(sb: &State) {
    crate::game::entity::ai::push::sync_team_collision_cache(sb.member_team.iter().filter_map(|(holder, &tid)| {
        let t = sb.team(tid)?;
        Some((holder.as_str(), tid, t.collision))
    }));
}

fn team_changed(g: &mut Game, tid: u32) {
    sync_push_team_cache(&g.cs.scoreboard);
    let pkt = match g.cs.scoreboard.team(tid) {
        Some(t) => team_pkt(t, TEAM_CHANGE, &[]),
        None => return,
    };
    bcast(g, pkt);
}

fn remove_team(g: &mut Game, tid: u32) {
    let Some(t) = g.cs.scoreboard.teams.get_mut(tid as usize).and_then(|t| t.take()) else { return };
    g.cs.scoreboard.team_idx.remove(&t.name);
    for m in &t.members {
        g.cs.scoreboard.member_team.remove(m);
    }
    sync_push_team_cache(&g.cs.scoreboard);
    bcast(g, team_pkt(&t, TEAM_REMOVE, &[]));
}

/// `Scoreboard.addPlayerToTeam` (leaves the old team first).
fn join_team(g: &mut Game, hname: &str, tid: u32) -> bool {
    if g.cs.scoreboard.member_team.contains_key(hname) {
        leave_team(g, hname);
    }
    let pkt = {
        let sb = &mut g.cs.scoreboard;
        let Some(t) = sb.teams.get_mut(tid as usize).and_then(|t| t.as_mut()) else { return false };
        t.members.push(hname.to_string());
        let pkt = team_pkt(t, TEAM_JOIN, &[hname.to_string()]);
        sb.member_team.insert(hname.to_string(), tid);
        pkt
    };
    sync_push_team_cache(&g.cs.scoreboard);
    bcast(g, pkt);
    true
}

/// `Scoreboard.removePlayerFromTeam(player)`.
fn leave_team(g: &mut Game, hname: &str) -> bool {
    let Some(tid) = g.cs.scoreboard.member_team.remove(hname) else { return false };
    let pkt = {
        let Some(t) = g.cs.scoreboard.teams.get_mut(tid as usize).and_then(|t| t.as_mut()) else { return false };
        t.members.retain(|m| m != hname);
        team_pkt(t, TEAM_LEAVE, &[hname.to_string()])
    };
    sync_push_team_cache(&g.cs.scoreboard);
    bcast(g, pkt);
    true
}

