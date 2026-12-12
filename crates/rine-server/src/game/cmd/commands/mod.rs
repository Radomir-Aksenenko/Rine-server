//! Executors, one module per vanilla command class
//! (`net/minecraft/server/commands/*.java`).

pub mod core;
pub mod entity_ops;
pub mod flow;
pub mod item_ops;
pub mod misc;
pub mod players;
pub mod scoreboard;
pub mod world;

pub use core::{bossbar, chat, effect, experience, gamemode, gamerule, random, rine, sound, stopwatch};
pub use entity_ops::{entities, summon, teleport};
pub use flow::{blocks, datapack, execute, function};
pub use item_ops::{data, itemcmd, items};

use crate::game::cmd::Commands;
use crate::game::Game;
use crate::out;
use rine_command::CmdResult;

pub fn register_all(c: &mut Commands) {
    gamemode::register(c);
    gamerule::register(c);
    data::register(c);
    experience::register(c);
    players::register(c);
    random::register(c);
    scoreboard::register(c);
    rine::register(c);
    execute::register(c);
    bossbar::register(c);
    function::register(c);
    datapack::register(c);
    itemcmd::register(c);
    misc::register(c);
    stopwatch::register(c);
    summon::register(c);
    blocks::register(c);
    chat::register(c);
    effect::register(c);
    entities::register(c);
    items::register(c);
    sound::register(c);
    teleport::register(c);
    world::register(c);
}

/// Vanilla `Waypoint.Icon` shared between `misc::waypoint` and `world` locator bar.
#[derive(Clone, Debug, PartialEq)]
pub struct WaypointIcon {
    pub style: String,
    pub color: Option<i32>,
}

impl Default for WaypointIcon {
    fn default() -> Self {
        Self { style: "minecraft:default".to_string(), color: None }
    }
}

/// State of command subsystems, one field per module that keeps any.
#[derive(Default)]
pub struct States {
    /// Command storage (`/data storage`).
    pub storage: ahash::AHashMap<String, rine_protocol::nbt::Tag>,
    pub bossbar: bossbar::State,
    pub stopwatch: stopwatch::State,
    pub random: random::State,
    pub function: function::State,
    pub world: world::State,
    pub effect: effect::State,
    pub experience: experience::State,
    pub scoreboard: scoreboard::State,
    pub players: parking_lot::Mutex<Option<players::State>>,
    pub postfx: ahash::AHashMap<uuid::Uuid, Vec<String>>,
    pub waypoint: ahash::AHashMap<uuid::Uuid, WaypointIcon>,
    pub profiling: misc::profiling::State,
    pub recipes: misc::advancement::RecipeState,
    pub gametest: misc::gametest::State,
    pub dev: misc::dev::State,
    pub dialog: misc::dialog::DialogState,
    /// Reloaded datapack loot predicates (`data/<ns>/predicate/*.json`).
    pub predicates: ahash::AHashMap<String, crate::components::loot_cond::CompiledCondition>,
    /// Unified off-tick datapack store (8 reloadable registries, 51 dynamic registries, 34 tag registries).
    pub datapack: crate::game::cmd::datapack_store::DatapackStore,
}

/// Change a player's game mode (state, abilities, creative reach modifiers, tab list), no message.
pub fn apply_gamemode(g: &mut Game, slot: usize, gm: u8) {
    let Some((eid, uuid)) = g.player(slot).map(|p| {
        p.gamemode = gm;
        p.flying = false;
        p.send(out::game_event(3, gm as f32));
        let ab = p.abilities_packet();
        p.send(ab);
        (p.eid, p.uuid)
    }) else { return };
    // Vanilla `ServerPlayer` creative reach attribute modifiers (`+0.5` block, `+2.0` entity).
    let blk_amt = (gm == 1).then_some(0.5);
    let ent_amt = (gm == 1).then_some(2.0);
    let blk_chg = g.cs.effect.set_transient_mod(
        eid,
        crate::game::blocks::dig::ATTR_BLOCK_INTERACTION_RANGE,
        "minecraft:creative_mode_block_range",
        blk_amt,
        0,
    );
    let ent_chg = g.cs.effect.set_transient_mod(
        eid,
        crate::game::blocks::dig::ATTR_ENTITY_INTERACTION_RANGE,
        "minecraft:creative_mode_entity_range",
        ent_amt,
        0,
    );
    if blk_chg {
        if let Some(f) = g.cs.effect.attr_frame(eid, crate::game::blocks::dig::ATTR_BLOCK_INTERACTION_RANGE) {
            if let Some(p) = g.player(slot) { p.out.push(f); }
        }
    }
    if ent_chg {
        if let Some(f) = g.cs.effect.attr_frame(eid, crate::game::blocks::dig::ATTR_ENTITY_INTERACTION_RANGE) {
            if let Some(p) = g.player(slot) { p.out.push(f); }
        }
    }
    let f = out::frame(out::info_gamemode(uuid, gm as i32));
    g.broadcast.push(f);
}

/// Side effects of game rule changes (vanilla rule callbacks).
pub fn on_rule_changed(g: &mut Game, name: &str) {
    match name {
        "reduced_debug_info" => {
            let v = g.rules.bool("reduced_debug_info");
            for p in g.players.iter_mut().flatten() {
                let eid = p.eid;
                p.send(out::entity_event(eid, if v { 22 } else { 23 }));
            }
        }
        "immediate_respawn" => {
            let v = g.rules.bool("immediate_respawn");
            for p in g.players.iter_mut().flatten() {
                p.send(out::game_event(11, if v { 1.0 } else { 0.0 }));
            }
        }
        "limited_crafting" => {
            let v = g.rules.bool("limited_crafting");
            for p in g.players.iter_mut().flatten() {
                p.send(out::game_event(12, if v { 1.0 } else { 0.0 }));
            }
        }
        _ => {}
    }
}

/// Executor for plugin commands (checks permission/op level, passes typed
/// `CommandSender` for Player/Console/CommandBlock/Rcon, and returns 0/1).
pub fn plugin_command(x: &mut crate::game::cmd::Ctx) -> CmdResult<i32> {
    let line = x.c.input.to_string();
    let root_word = line
        .trim_start_matches('/')
        .split_whitespace()
        .next()
        .unwrap_or("");
    let sender = match &x.src.output {
        crate::game::cmd::source::Output::Player(eid) => {
            let uuid = x
                .g
                .by_eid
                .get(eid)
                .and_then(|&s| x.g.players.get(s))
                .and_then(|o| o.as_ref())
                .map(|p| p.uuid.to_string())
                .unwrap_or_default();
            rine_plugin::CommandSender::Player {
                name: x.src.text_name.to_string(),
                uuid,
                op_level: x.src.level,
            }
        }
        crate::game::cmd::source::Output::CommandBlock(pos) => {
            rine_plugin::CommandSender::CommandBlock { pos: *pos }
        }
        crate::game::cmd::source::Output::Rcon => rine_plugin::CommandSender::Rcon,
        _ => rine_plugin::CommandSender::Console,
    };
    if let Some(host) = &x.g.plugins {
        if let Some(spec) = host.command_spec(root_word) {
            if spec.min_op_level > 0 && sender.op_level() < spec.min_op_level {
                return Err(rine_command::CmdError::key("commands.help.failed"));
            }
        }
    }
    let cancelled = if matches!(sender, rine_plugin::CommandSender::Player { .. }) {
        crate::game::plugins::check(
            x.g.plugins.as_ref(),
            rine_plugin::SyncKind::Command,
            rine_plugin::Event::Command { name: sender.name().to_string(), line },
        )
    } else {
        crate::game::plugins::check(
            x.g.plugins.as_ref(),
            rine_plugin::SyncKind::Command,
            rine_plugin::Event::CommandFrom { sender, line },
        )
    };
    Ok(if cancelled { 0 } else { 1 })
}

impl super::select::SelectQuery for Game {
    #[inline]
    fn sq_team_of(&self, holder: &str) -> Option<String> {
        scoreboard::team_of(self, holder)
    }
    #[inline]
    fn sq_level_of(&self, eid: i32) -> i32 {
        experience::level_of(self, eid)
    }
    #[inline]
    fn sq_score(&self, holder: &str, objective: &str) -> Option<i32> {
        scoreboard::score(self, holder, objective)
    }
    #[inline]
    fn sq_format_score(&self, holder: &str, objective: &str) -> rine_protocol::text::Text {
        scoreboard::format_score(self, holder, objective)
    }
    #[inline]
    fn sq_entity_nbt(&self, eid: i32) -> rine_protocol::nbt::Tag {
        data::entity_nbt(self, eid)
    }
    #[inline]
    fn sq_compare_nbt(&self, expected: &rine_protocol::nbt::Tag, actual: &rine_protocol::nbt::Tag, partial_lists: bool) -> bool {
        data::compare_nbt(expected, actual, partial_lists)
    }
    #[inline]
    fn sq_block_entity_nbt_in(&self, dim: rine_world::DimensionId, pos: [i32; 3]) -> Option<rine_protocol::nbt::Tag> {
        data::block_entity_nbt_in(self, dim, pos)
    }
    #[inline]
    fn sq_cached_profile(&self, name: &str) -> Option<(String, uuid::Uuid)> {
        players::cached_profile(self, name)
    }
    #[inline]
    fn sq_resolve_nbt_component(
        &self,
        src: &super::source::Source,
        fields: &[(String, rine_protocol::nbt::Tag)],
        entity: Option<i32>,
        depth: u32,
    ) -> CmdResult<rine_protocol::text::Text> {
        data::resolve_nbt_component(self, src, fields, entity, depth)
    }
    #[inline]
    fn sq_datapack_tag_contains(&self, registry: &str, tag: &str, entry: &str) -> bool {
        self.cs.datapack.tag_contains(registry, tag, entry)
    }
    #[inline]
    fn sq_is_custom_adv_done(&self, uuid: uuid::Uuid, adv_id: &str) -> Option<bool> {
        self.cs.datapack.is_custom_adv_done(uuid, adv_id)
    }
    #[inline]
    fn sq_has_custom_advancement(&self, adv_id: &str) -> bool {
        self.cs.datapack.has_custom_advancement(adv_id)
    }
    #[inline]
    fn sq_has_custom_criterion(&self, uuid: uuid::Uuid, adv_id: &str, crit: &str) -> Option<bool> {
        self.cs.datapack.has_custom_criterion(uuid, adv_id, crit)
    }
    #[inline]
    fn sq_predicate(&self, name: &str) -> Option<&crate::components::loot_cond::CompiledCondition> {
        if let Some(c) = self.cs.datapack.predicates.get(name).or_else(|| self.cs.predicates.get(name)) {
            return Some(c);
        }
        if !name.contains(':') {
            let full = format!("minecraft:{name}");
            return self.cs.datapack.predicates.get(&full).or_else(|| self.cs.predicates.get(&full));
        }
        None
    }
    #[inline]
    fn sq_objective_names(&self) -> Vec<String> {
        self.cs.scoreboard.objective_names().into_iter().map(str::to_string).collect()
    }
    #[inline]
    fn sq_storage(&self, id: &str) -> Option<rine_protocol::nbt::Tag> {
        if let Some(t) = self.cs.storage.get(id) {
            return Some(t.clone());
        }
        if !id.contains(':') {
            return self.cs.storage.get(&format!("minecraft:{id}")).cloned();
        }
        None
    }
    #[inline]
    fn sq_weather(&self) -> (bool, bool) {
        (self.cs.world.weather.is_raining(), self.cs.world.weather.is_thundering())
    }
    #[inline]
    fn sq_next_world_u32(&self) -> u32 {
        self.cs.random.next_world_u32(self.world_seed, self.tick)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn recursive_reference_predicates_and_datapack_advancements_in_selectors() {
        use crate::components::loot_cond::CompiledCondition;
        use crate::game::cmd::select::eval_predicate;
        let mut g = crate::game::redstone::game_tests::setup("select-dp-pred-adv");
        g.cs.datapack.predicates.insert(
            "demo:is_rain".into(),
            CompiledCondition::parse(&serde_json::json!({
                "condition": "minecraft:weather_check",
                "raining": true
            })),
        );
        g.cs.datapack.predicates.insert(
            "demo:outer_ref".into(),
            CompiledCondition::parse(&serde_json::json!({
                "condition": "minecraft:reference",
                "name": "demo:is_rain"
            })),
        );
        let outer = g.cs.datapack.predicates.get("demo:outer_ref").unwrap().clone();
        g.cs.world.weather.rain_level = 0.0;
        assert!(!eval_predicate(&g, rine_world::DimensionId::Overworld, [0.0, 64.0, 0.0], None, &outer));
        g.cs.world.weather.rain_level = 1.0;
        assert!(eval_predicate(&g, rine_world::DimensionId::Overworld, [0.0, 64.0, 0.0], None, &outer));

        let uid = uuid::Uuid::new_v4();
        g.cs.datapack.advancements.insert(
            "demo:custom_root".into(),
            serde_json::json!({ "criteria": { "step": { "trigger": "minecraft:tick" } } }),
        );
        assert_eq!(g.cs.datapack.is_custom_adv_done(uid, "demo:custom_root"), Some(false));
        assert!(g.cs.datapack.grant_custom_criterion(uid, "demo:custom_root", "step"));
        assert_eq!(g.cs.datapack.is_custom_adv_done(uid, "demo:custom_root"), Some(true));
        assert_eq!(g.cs.datapack.has_custom_criterion(uid, "demo:custom_root", "step"), Some(true));
    }
}
