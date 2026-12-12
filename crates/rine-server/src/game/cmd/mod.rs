//! Commands: vanilla 26.3 grammar (`rine-command`), executors attached by
//! tree path, the vanilla execution queue (`exec`), sources and output.
//!
//! Hot paths: the command tree packet is encoded once per op level; parse
//! results are source-independent and cached by (input, level), so command
//! blocks and functions never re-parse (vanilla re-parses command blocks on
//! every run).

pub mod cmdblock;
pub mod commands;
pub mod datapack_store;
pub mod exec;
pub mod feedback;
pub mod packs;
pub mod rules;
pub mod select;
pub mod source;
pub mod suggest_bridge;

use crate::game::Game;
use ahash::AHashMap;
use bytes::Bytes;
use exec::{Frame, Mods};
use rine_command::args::{Arg, ParseEnv};
use rine_command::dispatch::{Chain, Context};
use rine_command::{CmdError, CmdResult, NodeId, Tree};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{hover_text, Text};
use source::Source;
use std::sync::Arc;

pub use rine_command::error::lit;

/// `BlockEntity.saveWithFullMetadata` of the block entity at `pos` in `w`
/// (`dim` is `Some` for vanilla Overworld/Nether/End so live container tables merge in).
pub fn block_entity_full_nbt(
    w: &crate::game::world::World,
    dim: Option<rine_world::DimensionId>,
    pos: [i32; 3],
) -> Option<Tag> {
    let slot = w.chunks.get(&rine_world::ChunkPos::new(pos[0] >> 4, pos[2] >> 4))?;
    let be = slot
        .chunk
        .block_entities
        .iter()
        .find(|b| i32::from(b.x) == (pos[0] & 15) && i32::from(b.z) == (pos[2] & 15) && i32::from(b.y) == pos[1])?;
    let mut t = be.nbt.clone().unwrap_or_else(Tag::compound);
    let ty = crate::game::blockent::type_name_str(be.type_id);
    if let Tag::Compound(v) = &mut t {
        let comps = v.iter().find(|(k, _)| k == "components").map(|(_, c)| c.clone()).unwrap_or_else(Tag::compound);
        v.retain(|(k, _)| !matches!(k.as_str(), "x" | "y" | "z" | "id" | "components"));
        v.insert(0, ("components".into(), comps));
        if let Some(dim) = dim {
            let bp = rine_protocol::buf::BlockPos::new(pos[0], pos[1], pos[2]);
            if let Some(items) = crate::game::containers::block_items_in(dim, bp) {
                v.retain(|(k, _)| k != "Items");
                v.push(("Items".into(), crate::game::blockent::items_tag(&items)));
            }
            if let Some(last) = crate::game::containers::bookshelf_last_slot_in(dim, bp) {
                v.retain(|(k, _)| k != "last_interacted_slot");
                v.push(("last_interacted_slot".into(), Tag::Int(last)));
            }
            if let Some((disabled, trig, ticks)) = crate::game::containers::crafter_data_in(dim, bp) {
                v.retain(|(k, _)| !matches!(k.as_str(), "disabled_slots" | "triggered" | "crafting_ticks_remaining"));
                v.push(("crafting_ticks_remaining".into(), Tag::Int(ticks)));
                v.push(("disabled_slots".into(), Tag::IntArray(disabled)));
                v.push(("triggered".into(), Tag::Int(trig)));
            }
            if let Some((book_tag, page)) = crate::game::containers::lectern_data_in(dim, bp) {
                v.retain(|(k, _)| k != "Book" && k != "Page");
                if let Some(bt) = book_tag {
                    v.push(("Book".into(), bt));
                    v.push(("Page".into(), Tag::Int(page)));
                }
            }
            if let Some((levels, primary, secondary)) = crate::game::containers::beacon_data_in(dim, bp) {
                v.retain(|(k, _)| !matches!(k.as_str(), "Levels" | "primary_effect" | "secondary_effect"));
                v.push(("Levels".into(), Tag::Int(levels)));
                if let Some(p) = primary {
                    v.push(("primary_effect".into(), Tag::String(p.to_string())));
                }
                if let Some(s) = secondary {
                    v.push(("secondary_effect".into(), Tag::String(s.to_string())));
                }
            }
        }
        let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let defaults: &[(&str, fn() -> Tag)] = match short {
            "chest" | "trapped_chest" | "barrel" | "dispenser" | "dropper" => &[("Items", || Tag::List(Vec::new()))],
            "crafter" => &[
                ("crafting_ticks_remaining", || Tag::Int(0)),
                ("Items", || Tag::List(Vec::new())),
                ("disabled_slots", || Tag::IntArray(Vec::new())),
                ("triggered", || Tag::Int(0)),
            ],
            "hopper" => &[("TransferCooldown", || Tag::Int(-1)), ("Items", || Tag::List(Vec::new()))],
            "furnace" | "smoker" | "blast_furnace" => &[
                ("lit_total_time", || Tag::Int(0)),
                ("cooking_time_spent", || Tag::Int(0)),
                ("speed_multiplier", || Tag::Float(1.0)),
                ("cooking_total_time", || Tag::Int(0)),
                ("Items", || Tag::List(Vec::new())),
                ("lit_time_remaining", || Tag::Int(0)),
                ("RecipesUsed", Tag::compound),
            ],
            "sign" | "hanging_sign" => &[
                ("front_text", crate::game::blocks::signs::fresh_side_tag),
                ("back_text", crate::game::blocks::signs::fresh_side_tag),
                ("is_waxed", || Tag::Byte(0)),
            ],
            "chiseled_bookshelf" => &[
                ("Items", || Tag::List(Vec::new())),
                ("last_interacted_slot", || Tag::Int(-1)),
            ],
            "brewing_stand" => &[
                ("Fuel", || Tag::Int(0)),
                ("speed_multiplier", || Tag::Float(1.0)),
                ("Items", || Tag::List(Vec::new())),
                ("BrewTime", || Tag::Int(0)),
                ("total_brew_time", || Tag::Int(0)),
                ("total_fuel", || Tag::Int(0)),
            ],
            "beacon" => &[("Levels", || Tag::Int(0))],
            _ => &[],
        };
        for (k, f) in defaults {
            if !v.iter().any(|(n, _)| n == k) {
                v.push((k.to_string(), f()));
            }
        }
        v.push(("id".into(), Tag::String(ty.to_string())));
        v.push(("x".into(), Tag::Int(pos[0])));
        v.push(("y".into(), Tag::Int(pos[1])));
        v.push(("z".into(), Tag::Int(pos[2])));
    }
    Some(t)
}

pub type SimpleFn = fn(&mut Ctx) -> CmdResult<i32>;
/// `CustomCommandExecutor`: runs with access to the queue and frame.
pub type CustomExecFn = fn(&mut Game, Source, Arc<Chain>, Mods, Frame);
pub type ModifierFn = fn(&mut Ctx) -> CmdResult<Vec<Source>>;
/// `CustomModifierExecutor`: (original source, current sources, chain,
/// stage index of this modifier, modifiers, frame).
pub type CustomModFn = fn(&mut Game, Source, Vec<Source>, Arc<Chain>, usize, Mods, Frame);

#[derive(Clone, Copy)]
pub enum Executor {
    Simple(SimpleFn),
    Custom(CustomExecFn),
}

#[derive(Clone, Copy)]
pub enum Modifier {
    Simple { forks: bool, f: ModifierFn },
    Custom { forks: bool, f: CustomModFn },
}

const CACHE_MAX: usize = 16384;

/// Entity state that is rarely touched and stays out of the entity arrays:
/// the cold part of `Entity`'s base data (`entity_data::save`/`load`).
#[derive(Debug, Clone)]
pub struct EntMeta {
    /// Scoreboard tags (`/tag`, `Tags`).
    pub tags: Vec<String>,
    pub custom_name: Option<Text>,
    pub custom_name_visible: bool,
    pub silent: bool,
    pub glowing: bool,
    pub invulnerable: bool,
    pub fall_distance: f64,
    /// `remainingFireTicks` (`Fire`).
    pub fire: i16,
    /// Air supply (`Air`), 300 by default.
    pub air: i16,
    pub portal_cooldown: i32,
    pub invulnerable_time: i32,
    pub ticks_frozen: i32,
    pub visual_fire: bool,
    /// Custom data (`data`).
    pub data: Option<Tag>,
    /// Type data Rine does not simulate, kept as NBT (`entity_data::load`).
    pub extra: Option<Tag>,
}

impl Default for EntMeta {
    fn default() -> Self {
        EntMeta {
            tags: Vec::new(),
            custom_name: None,
            custom_name_visible: false,
            silent: false,
            glowing: false,
            invulnerable: false,
            fall_distance: 0.0,
            fire: 0,
            air: 300,
            portal_cooldown: 0,
            invulnerable_time: 0,
            ticks_frozen: 0,
            visual_fire: false,
            data: None,
            extra: None,
        }
    }
}

pub struct Commands {
    pub tree: Arc<Tree>,
    execs: Vec<Option<Executor>>,
    mods: Vec<Option<Modifier>>,
    packets: [Option<Bytes>; 5],
    /// Parse cache indexed by `(level.min(4) * 2 + selectors_allowed as usize)` (10 buckets).
    cache: [AHashMap<Box<str>, Result<Arc<Chain>, CmdError>>; 10],
    /// Dynamic datapack registries & tags overlay (updated on `/reload`, clears parse cache).
    dynamic_regs: Option<Arc<rine_command::args::DynamicRegistries>>,
}

impl Commands {
    pub fn new() -> Self {
        let tree = Arc::new(Tree::vanilla());
        let n = tree.nodes.len();
        let mut c = Self {
            tree,
            execs: vec![None; n],
            mods: vec![None; n],
            packets: Default::default(),
            cache: Default::default(),
            dynamic_regs: None,
        };
        commands::register_all(&mut c);
        c
    }

    /// Updates dynamic datapack registries/tags for argument validation and invalidates the parse cache.
    pub fn set_dynamic_registries(&mut self, dyn_regs: Arc<rine_command::args::DynamicRegistries>) {
        self.dynamic_regs = Some(dyn_regs);
        self.clear_cache();
    }

    pub fn dynamic_registries(&self) -> Option<&Arc<rine_command::args::DynamicRegistries>> {
        self.dynamic_regs.as_ref()
    }

    fn node_of(&self, path: &str) -> Option<NodeId> {
        self.tree.find(path)
    }

    /// Attach an executor to an executable node.
    pub fn exec(&mut self, path: &str, f: SimpleFn) {
        let Some(id) = self.node_of(path) else {
            tracing::error!("command path not in the vanilla tree: {path:?}");
            return;
        };
        if !self.tree.node(id).executable {
            tracing::error!("command path not executable: {path:?}");
            return;
        }
        self.execs[id as usize] = Some(Executor::Simple(f));
    }
    pub fn exec_custom(&mut self, path: &str, f: CustomExecFn) {
        let Some(id) = self.node_of(path) else {
            tracing::error!("command path not in the vanilla tree: {path:?}");
            return;
        };
        if !self.tree.node(id).executable {
            tracing::error!("command path not executable: {path:?}");
            return;
        }
        self.execs[id as usize] = Some(Executor::Custom(f));
    }
    /// Attach a redirect modifier to a redirecting node.
    pub fn modifier(&mut self, path: &str, forks: bool, f: ModifierFn) {
        let Some(id) = self.node_of(path) else {
            tracing::error!("command path not in the vanilla tree: {path:?}");
            return;
        };
        if self.tree.node(id).redirect.is_none() {
            tracing::error!("command path not a redirect: {path:?}");
            return;
        }
        self.mods[id as usize] = Some(Modifier::Simple { forks, f });
    }
    pub fn modifier_custom(&mut self, path: &str, forks: bool, f: CustomModFn) {
        let Some(id) = self.node_of(path) else {
            tracing::error!("command path not in the vanilla tree: {path:?}");
            return;
        };
        if self.tree.node(id).redirect.is_none() {
            tracing::error!("command path not a redirect: {path:?}");
            return;
        }
        self.mods[id as usize] = Some(Modifier::Custom { forks, f });
    }

    pub fn executor(&self, node: NodeId) -> Option<Executor> {
        self.execs.get(node as usize).copied().flatten()
    }
    pub fn modifier_of(&self, node: NodeId) -> Option<Modifier> {
        self.mods.get(node as usize).copied().flatten()
    }
    pub fn is_forking(&self, node: NodeId) -> bool {
        matches!(self.modifier_of(node), Some(Modifier::Simple { forks: true, .. }) | Some(Modifier::Custom { forks: true, .. }))
    }

    /// Framed `commands` packet for an op level (encoded once).
    pub fn packet(&mut self, level: u8) -> Bytes {
        let l = level.min(4) as usize;
        if let Some(b) = &self.packets[l] {
            return b.clone();
        }
        let tree = &self.tree;
        let f = crate::out::frame_packet(rine_protocol::ids::play::C_COMMANDS, |b| {
            rine_command::packet::commands_packet_body(tree, l as u8, b);
        });
        self.packets[l] = Some(f.clone());
        f
    }

    /// Add plugin commands (literal + greedy string).
    pub fn add_plugin_command(&mut self, name: &str) {
        self.add_plugin_command_full(name, 0, &[], &[]);
    }

    /// Add a plugin command with permission level, aliases, and subcommands.
    pub fn add_plugin_command_full(&mut self, name: &str, level: u8, aliases: &[&str], subcommands: &[&str]) {
        let mut t = (*self.tree).clone();
        t.add_plugin_command_full(name, level, aliases, subcommands);
        self.tree = Arc::new(t);
        let n = self.tree.nodes.len();
        self.execs.resize(n, None);
        self.mods.resize(n, None);
        let paths: Vec<&'static str> = self
            .tree
            .nodes
            .iter()
            .filter(|nd| nd.executable && (nd.path == name || nd.path.starts_with(&format!("{name} "))))
            .map(|nd| nd.path)
            .collect();
        for p in paths {
            if let Some(id) = self.tree.find(p) {
                self.execs[id as usize] = Some(Executor::Simple(commands::plugin_command));
            }
        }
        for &alias in aliases {
            if let Some(id) = self.tree.find(alias) {
                self.execs[id as usize] = Some(Executor::Simple(commands::plugin_command));
            }
        }
        self.packets = Default::default();
        self.clear_cache();
    }

    /// Enables opt-in Vanilla 26.3 integrated-server commands (`/publish`, `/unpublish`).
    pub fn enable_integrated_commands(&mut self) {
        let mut t = (*self.tree).clone();
        t.add_integrated_commands();
        self.tree = Arc::new(t);
        let n = self.tree.nodes.len();
        self.execs.resize(n, None);
        self.mods.resize(n, None);
        commands::misc::dev::register_integrated(self);
        self.packets = Default::default();
        self.clear_cache();
    }

    /// Enables opt-in Vanilla 26.3 dev commands (`DEBUG_DEV_COMMANDS` / `DEBUG_CHASE_COMMAND`).
    pub fn enable_dev_commands(&mut self) {
        let mut t = (*self.tree).clone();
        t.add_dev_commands();
        self.tree = Arc::new(t);
        let n = self.tree.nodes.len();
        self.execs.resize(n, None);
        self.mods.resize(n, None);
        commands::misc::dev::register_dev(self);
        self.packets = Default::default();
        self.clear_cache();
    }

    /// Updates feature-flagged command nodes (`rules::FEATURE_RULES`) to match `enabled_features`.
    pub fn sync_feature_rules(&mut self, enabled_features: rine_data::flags::FeatureFlagSet) {
        let Some(gamerule_id) = self.tree.find("gamerule") else {
            return;
        };
        let mut tree = (*self.tree).clone();
        let mut changed = false;
        let lit_ids: Vec<(&'static str, NodeId)> = tree.nodes[gamerule_id as usize]
            .literals
            .iter()
            .map(|(&name, &id)| (name, id))
            .collect();
        for r in rules::FEATURE_RULES {
            let enabled = rine_data::flags::FeatureFlags::is_gamerule_enabled(r.name, enabled_features);
            for &(lit_name, lit_id) in &lit_ids {
                if lit_name.strip_prefix("minecraft:").unwrap_or(lit_name) == r.name {
                    if tree.nodes[lit_id as usize].enabled != enabled {
                        tree.nodes[lit_id as usize].enabled = enabled;
                        changed = true;
                    }
                    if let Some(&val_id) = tree.nodes[lit_id as usize].arguments.first() {
                        if tree.nodes[val_id as usize].enabled != enabled {
                            tree.nodes[val_id as usize].enabled = enabled;
                            changed = true;
                        }
                    }
                }
            }
        }
        if changed {
            self.tree = Arc::new(tree);
            self.packets = Default::default();
            self.clear_cache();
        }
    }

    /// Runs tab completion over this command tree using `env`.
    pub fn complete_with(&self, command: &str, env: &rine_command::suggest::SuggestEnv<'_>) -> rine_command::suggest::SuggestOut {
        rine_command::suggest::complete(&self.tree, command, env)
    }

    pub fn clear_cache(&mut self) {
        for c in &mut self.cache {
            c.clear();
        }
    }

    /// Parse with caching (source-independent results, keyed by `(level, selectors_allowed)`).
    pub fn parse(&mut self, input: &str, level: u8) -> Result<Arc<Chain>, CmdError> {
        self.parse_with_perms(input, level, level >= 2)
    }

    /// Parse with explicit granular permission flags (`Permissions.COMMANDS_ENTITY_SELECTORS`).
    pub fn parse_with_perms(&mut self, input: &str, level: u8, selectors: bool) -> Result<Arc<Chain>, CmdError> {
        let l = level.min(4);
        let bucket = (l as usize) * 2 + usize::from(selectors);
        if let Some(r) = self.cache[bucket].get(input) {
            return r.clone();
        }
        let mut env = ParseEnv::with_permissions(l, selectors);
        if let Some(dyn_regs) = &self.dynamic_regs {
            env = env.with_dynamic(dyn_regs.clone());
        }
        let res = rine_command::parse(&self.tree, input, &env).into_chain().map(Arc::new);
        if self.cache[bucket].len() >= CACHE_MAX {
            self.cache[bucket].clear();
        }
        self.cache[bucket].insert(Box::from(input), res.clone());
        res
    }

    /// Executable paths with no executor (coverage).
    pub fn missing(&self) -> Vec<&'static str> {
        self.tree.nodes.iter().enumerate().filter(|(i, n)| n.executable && self.execs[*i].is_none()).map(|(_, n)| n.path).collect()
    }
}

impl Default for Commands {
    fn default() -> Self {
        Self::new()
    }
}

/// Executor context: the game, the executing source, the parsed context.
pub struct Ctx<'a> {
    pub g: &'a mut Game,
    pub src: &'a Source,
    pub c: &'a Context,
    pub chain: &'a Arc<Chain>,
    /// Index of this context in the chain (modifiers first).
    pub stage: usize,
}

#[inline]
fn arg_err() -> CmdError {
    CmdError::key("command.unknown.argument")
}

#[inline]
fn ctx_arg<'s>(c: &'s Context, name: &str) -> CmdResult<&'s Arg> {
    c.arg(name).map(|a| &a.value).ok_or_else(arg_err)
}

impl<'a> Ctx<'a> {
    pub fn arg(&self, name: &str) -> CmdResult<&Arg> {
        ctx_arg(self.c, name)
    }
    pub fn has(&self, name: &str) -> bool {
        self.c.has(name)
    }
    /// Literal at position `i` in this stage's node list.
    #[inline]
    pub fn lit(&self, i: usize) -> &'static str {
        let Some(&(id, _, _)) = self.c.nodes.get(i) else { return "" };
        self.g.cmds.tree.node(id).name
    }
    /// Path of the executing node.
    #[inline]
    pub fn path(&self) -> &'static str {
        let Some(id) = self.c.command.or(self.c.last) else { return "" };
        self.g.cmds.tree.node(id).path
    }
    pub fn int(&self, n: &str) -> CmdResult<i32> {
        match self.arg(n)? {
            Arg::Int(v) => Ok(*v),
            _ => Err(arg_err()),
        }
    }
    pub fn int_or(&self, n: &str, d: i32) -> i32 {
        self.int(n).unwrap_or(d)
    }
    pub fn long(&self, n: &str) -> CmdResult<i64> {
        match self.arg(n)? {
            Arg::Long(v) => Ok(*v),
            _ => Err(arg_err()),
        }
    }
    pub fn float(&self, n: &str) -> CmdResult<f32> {
        match self.arg(n)? {
            Arg::Float(v) => Ok(*v),
            _ => Err(arg_err()),
        }
    }
    pub fn double(&self, n: &str) -> CmdResult<f64> {
        match self.arg(n)? {
            Arg::Double(v) => Ok(*v),
            _ => Err(arg_err()),
        }
    }
    pub fn bool(&self, n: &str) -> CmdResult<bool> {
        match self.arg(n)? {
            Arg::Bool(v) => Ok(*v),
            _ => Err(arg_err()),
        }
    }
    pub fn str(&self, n: &str) -> CmdResult<&str> {
        match self.arg(n)? {
            Arg::Str(v) => Ok(v),
            Arg::Id(v) => Ok(v),
            _ => Err(arg_err()),
        }
    }
    pub fn id(&self, n: &str) -> CmdResult<&str> {
        match self.arg(n)? {
            Arg::Id(v) => Ok(v),
            Arg::Str(v) => Ok(v),
            _ => Err(arg_err()),
        }
    }
    pub fn enum_(&self, n: &str) -> CmdResult<u8> {
        match self.arg(n)? {
            Arg::Enum(v) => Ok(*v),
            _ => Err(arg_err()),
        }
    }
    pub fn nbt(&self, n: &str) -> CmdResult<&Tag> {
        match self.arg(n)? {
            Arg::Nbt(t) => Ok(t),
            _ => Err(arg_err()),
        }
    }
    pub fn coords(&self, n: &str) -> CmdResult<rine_command::args::Coords> {
        match self.arg(n)? {
            Arg::Coords(c) => Ok(*c),
            _ => Err(arg_err()),
        }
    }
    pub fn pose(&self) -> rine_command::args::coords::SourcePose {
        select::pose(self.g, self.src)
    }
    /// vec3 position.
    pub fn vec3(&self, n: &str) -> CmdResult<[f64; 3]> {
        let p = self.pose();
        Ok(self.coords(n)?.position(&p))
    }
    /// vec2 (x, z).
    pub fn vec2(&self, n: &str) -> CmdResult<[f32; 2]> {
        let p = self.coords(n)?.position(&self.pose());
        Ok([p[0] as f32, p[2] as f32])
    }
    /// rotation (xRot, yRot).
    pub fn rotation(&self, n: &str) -> CmdResult<[f32; 2]> {
        Ok(self.coords(n)?.rotation(&self.pose()))
    }
    /// `BlockPosArgument.getBlockPos` (no checks).
    pub fn block_pos_unchecked(&self, n: &str) -> CmdResult<[i32; 3]> {
        Ok(self.coords(n)?.block_pos(&self.pose()))
    }
    /// `getLoadedBlockPos`: loaded chunk and inside build height of the source dimension.
    pub fn block_pos(&self, n: &str) -> CmdResult<[i32; 3]> {
        let p = self.block_pos_unchecked(n)?;
        let w = self.g.world_by_key(self.src.dim).unwrap_or_else(|| self.g.dim_world(self.src.dim_id()));
        if !w.is_loaded(p[0], p[2]) {
            return Err(CmdError::key("argument.pos.unloaded"));
        }
        let (min_y, height) = (w.min_y(), w.height());
        if !(min_y..min_y + height).contains(&p[1]) {
            return Err(CmdError::key("argument.pos.outofworld"));
        }
        Ok(p)
    }
    /// `getSpawnablePos`: within ±30M horizontally and ±20M vertically.
    pub fn spawnable_pos(&self, n: &str) -> CmdResult<[i32; 3]> {
        let p = self.block_pos_unchecked(n)?;
        if p[0].abs() >= 30_000_000 || p[2].abs() >= 30_000_000 || p[1].abs() >= 20_000_000 {
            return Err(CmdError::key("argument.pos.outofbounds"));
        }
        Ok(p)
    }
    /// `column_pos` (x, z).
    pub fn column_pos(&self, n: &str) -> CmdResult<[i32; 2]> {
        let p = self.block_pos_unchecked(n)?;
        Ok([p[0], p[2]])
    }

    /// `EntityArgument.getEntities` (error when empty).
    pub fn entities(&mut self, n: &str) -> CmdResult<Vec<i32>> {
        let v = self.optional_entities(n)?;
        if v.is_empty() {
            return Err(CmdError::key("argument.entity.notfound.entity"));
        }
        Ok(v)
    }
    /// `EntityArgument.getOptionalEntities`.
    pub fn optional_entities(&mut self, n: &str) -> CmdResult<Vec<i32>> {
        let sel = match ctx_arg(self.c, n)? {
            Arg::Selector(s) => &**s,
            _ => return Err(arg_err()),
        };
        select::find_entities(self.g, self.src, sel)
    }
    /// `EntityArgument.getEntity` (exactly one).
    pub fn entity(&mut self, n: &str) -> CmdResult<i32> {
        let sel = match ctx_arg(self.c, n)? {
            Arg::Selector(s) => &**s,
            _ => return Err(arg_err()),
        };
        select::find_single_entity(self.g, self.src, sel)
    }
    /// `EntityArgument.getPlayers` (player slots, error when empty).
    pub fn players(&mut self, n: &str) -> CmdResult<Vec<usize>> {
        let v = self.optional_players(n)?;
        if v.is_empty() {
            return Err(CmdError::key("argument.entity.notfound.player"));
        }
        Ok(v)
    }
    pub fn optional_players(&mut self, n: &str) -> CmdResult<Vec<usize>> {
        let sel = match ctx_arg(self.c, n)? {
            Arg::Selector(s) => &**s,
            _ => return Err(arg_err()),
        };
        select::find_players(self.g, self.src, sel)
    }
    /// `EntityArgument.getPlayer` (exactly one player slot).
    pub fn player(&mut self, n: &str) -> CmdResult<usize> {
        let sel = match ctx_arg(self.c, n)? {
            Arg::Selector(s) => &**s,
            _ => return Err(arg_err()),
        };
        select::find_single_player(self.g, self.src, sel)
    }
    /// `GameProfileArgument.getGameProfiles`: (name, uuid).
    pub fn profiles(&mut self, n: &str) -> CmdResult<Vec<(String, uuid::Uuid)>> {
        let arg = match ctx_arg(self.c, n)? {
            Arg::Profile(p) => &**p,
            _ => return Err(arg_err()),
        };
        select::resolve_profiles(self.g, self.src, arg)
    }
    /// `MessageArgument.getMessage` resolved (selectors expanded).
    pub fn message(&mut self, n: &str) -> CmdResult<Text> {
        let m = match ctx_arg(self.c, n)? {
            Arg::Message(m) => &**m,
            _ => return Err(arg_err()),
        };
        select::resolve_message(self.g, self.src, m)
    }
    /// `ComponentArgument` resolved for this source.
    pub fn component(&mut self, n: &str) -> CmdResult<Text> {
        let t = match ctx_arg(self.c, n)? {
            Arg::Nbt(t) => &**t,
            _ => return Err(arg_err()),
        };
        select::resolve_component(self.g, self.src, t)
    }

    /// `sendSuccess`.
    pub fn success(&mut self, t: Text, broadcast: bool) {
        feedback::send_success(self.g, self.src, &t, broadcast);
    }
    /// `sendFailure` (most failures should be `Err(CmdError)` instead).
    pub fn failure(&mut self, t: Text) {
        feedback::send_failure(self.g, self.src, &t);
    }
    /// `sendSystemMessage`.
    pub fn system(&mut self, t: Text) {
        feedback::send_system(self.g, self.src, &t);
    }
    /// Display name of an entity / player.
    pub fn name_of(&self, eid: i32) -> Text {
        feedback::display_name(self.g, eid)
    }
    pub fn player_name(&self, slot: usize) -> Text {
        feedback::player_display_name(self.g, slot)
    }
}

/// Plain English rendering (console).
pub fn render_plain(t: &Text) -> String {
    rine_command::lang::plain(t)
}

/// `PlayerTeam.formatNameForTeam`: hook for the scoreboard teams.
pub fn team_format(g: &Game, holder: &str, name: Text) -> Text {
    commands::scoreboard::team_format(g, holder, name)
}

/// Failure for a tree path that Rine has no executor for yet.
pub fn unimplemented_error(g: &Game, node: NodeId) -> CmdError {
    let path = g.cmds.tree.node(node).path;
    CmdError::new(Text::key("command.failed").on_hover(hover_text(&Text::plain(format!("Rine: /{path} is not implemented yet")))))
}

/// Parse error output (vanilla `Commands.finishParsing`): the message,
/// then the context line `...input<--[HERE]` with a suggest click.
pub fn report_parse_error(g: &mut Game, src: &Source, e: &CmdError, line: &str) {
    feedback::send_failure(g, src, &e.msg);
    if let Some(input) = &e.input {
        let cursor = e.cursor.min(input.len());
        let mut ctx = Text::empty().color("gray").on_click(rine_protocol::text::click_suggest(format!("/{line}")));
        let before = &input[..cursor];
        let nchars = before.chars().count();
        if nchars > 10 {
            ctx = ctx.push(Text::plain("..."));
        }
        let start = before.char_indices().nth(nchars.saturating_sub(10)).map(|(i, _)| i).unwrap_or(0);
        let start = if nchars > 10 { start } else { 0 };
        ctx = ctx.push(Text::plain(&input[start..cursor]));
        if cursor < input.len() {
            ctx = ctx.push(Text::plain(&input[cursor..]).color("red").underlined());
        }
        ctx = ctx.push(Text::key("command.context.here").color("red").italic());
        feedback::send_failure(g, src, &ctx);
    }
}

/// `performPrefixedCommand`: parse (cached) and execute for `src`.
pub fn perform(g: &mut Game, src: Source, line: &str) {
    let line = line.strip_prefix('/').unwrap_or(line);
    match g.cmds.parse(line, src.level) {
        Err(e) => report_parse_error(g, &src, &e, line),
        Ok(chain) => {
            let input: Arc<str> = Arc::from(line);
            exec::in_context(g, |g| exec::queue_command(g, input, chain, src, None));
        }
    }
}

/// Command typed by a player.
pub fn player_command(g: &mut Game, slot: usize, line: &str) {
    let Some(src) = Source::player(g, slot) else { return };
    tracing::info!("{} issued server command: /{line}", src.text_name);
    perform(g, src, line);
}

/// Command typed into the console.
pub fn console_command(g: &mut Game, line: &str) {
    let src = Source::console(g);
    perform(g, src, line.trim());
}

/// Send the command tree for the player's op level.
pub fn send_tree(g: &mut Game, slot: usize) {
    let Some(name) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.name.clone()) else { return };
    let level = g.op_level_of(&name);
    let f = g.cmds.packet(level);
    if let Some(p) = g.player(slot) {
        p.out.push(f);
    }
}

impl<'a> Ctx<'a> {
    /// `getPlayerOrException`: the executing player's slot.
    pub fn source_player(&self) -> CmdResult<usize> {
        self.src
            .entity
            .and_then(|e| self.g.by_eid.get(&e).copied())
            .ok_or_else(|| CmdError::key("permissions.requires.player"))
    }
    /// `ScoreHolderArgument.getNames` with a wildcard supplier.
    fn holders_with(&mut self, n: &str, wildcard: bool) -> CmdResult<Vec<commands::scoreboard::Holder>> {
        use commands::scoreboard::Holder;
        use rine_command::args::selector::ScoreHolderArg;
        let arg = match ctx_arg(self.c, n)? {
            Arg::ScoreHolder(h) => &**h,
            _ => return Err(arg_err()),
        };
        let v = match arg {
            ScoreHolderArg::Wildcard => {
                if wildcard {
                    commands::scoreboard::tracked_holders(self.g)
                } else {
                    Vec::new()
                }
            }
            ScoreHolderArg::Name(name) => vec![Holder::named(name.clone())],
            ScoreHolderArg::Selector(sel) => {
                let ents = select::find_entities(self.g, self.src, sel)?;
                if ents.is_empty() {
                    return Err(CmdError::key("argument.entity.notfound.entity"));
                }
                ents.into_iter().map(|e| Holder { name: select::scoreboard_name(self.g, e), entity: Some(e) }).collect()
            }
        };
        if v.is_empty() {
            return Err(CmdError::key("argument.entity.notfound.entity"));
        }
        Ok(v)
    }
    /// `ScoreHolderArgument.getName` (first of the resolved names).
    pub fn score_holder(&mut self, n: &str) -> CmdResult<commands::scoreboard::Holder> {
        use commands::scoreboard::Holder;
        use rine_command::args::selector::ScoreHolderArg;
        if let Ok(Arg::ScoreHolder(h)) = ctx_arg(self.c, n) {
            if let ScoreHolderArg::Name(name) = &**h {
                return Ok(Holder::named(name.clone()));
            }
        }
        let mut holders = self.holders_with(n, false)?;
        if holders.is_empty() {
            return Err(CmdError::key("argument.entity.notfound.entity"));
        }
        Ok(holders.swap_remove(0))
    }
    /// `ScoreHolderArgument.getNames`.
    pub fn score_holders(&mut self, n: &str) -> CmdResult<Vec<commands::scoreboard::Holder>> {
        self.holders_with(n, false)
    }
    /// `ScoreHolderArgument.getNamesWithDefaultWildcard`.
    pub fn score_holders_wild(&mut self, n: &str) -> CmdResult<Vec<commands::scoreboard::Holder>> {
        self.holders_with(n, true)
    }
    /// `ObjectiveArgument.getObjective` (returns internal objective id).
    pub fn objective_id(&self, n: &str) -> CmdResult<u32> {
        let name = self.str(n)?;
        commands::scoreboard::objective_id(self.g, name)
            .ok_or_else(|| CmdError::tr("arguments.objective.notFound", vec![lit(name)]))
    }
    /// `ObjectiveArgument.getWritableObjective` (returns internal objective id).
    pub fn writable_objective_id(&self, n: &str) -> CmdResult<u32> {
        let name = self.str(n)?;
        let oid = commands::scoreboard::objective_id(self.g, name)
            .ok_or_else(|| CmdError::tr("arguments.objective.notFound", vec![lit(name)]))?;
        if !commands::scoreboard::objective_writable_id(self.g, oid) {
            return Err(CmdError::tr("arguments.objective.readonly", vec![lit(name)]));
        }
        Ok(oid)
    }
    /// `ObjectiveArgument.getObjective`.
    pub fn objective(&self, n: &str) -> CmdResult<String> {
        let name = self.str(n)?.to_string();
        if !commands::scoreboard::objective_exists(self.g, &name) {
            return Err(CmdError::tr("arguments.objective.notFound", vec![lit(&name)]));
        }
        Ok(name)
    }
    /// `ObjectiveArgument.getWritableObjective`.
    pub fn writable_objective(&self, n: &str) -> CmdResult<String> {
        let name = self.objective(n)?;
        if !commands::scoreboard::objective_writable(self.g, &name) {
            return Err(CmdError::tr("arguments.objective.readonly", vec![lit(&name)]));
        }
        Ok(name)
    }
    /// `getEntityOrException`.
    pub fn source_entity(&self) -> CmdResult<i32> {
        self.src.entity.filter(|e| select::entity_pos(self.g, *e).is_some()).ok_or_else(|| CmdError::key("permissions.requires.entity"))
    }
}

#[cfg(test)]
mod tests {
    /// Every registered path exists and has the right node kind; prints
    /// the executable paths that still have no executor.
    #[test]
    fn registry_paths_valid() {
        rine_data::init();
        let c = super::Commands::new();
        let missing = c.missing();
        let total = c.tree.nodes.iter().filter(|n| n.executable).count();
        let mut by_cmd: std::collections::BTreeMap<&str, usize> = Default::default();
        for p in &missing {
            *by_cmd.entry(p.split(' ').next().unwrap_or("")).or_default() += 1;
        }
        println!("executors: {}/{} paths", total - missing.len(), total);
        println!("missing: {by_cmd:?}");
    }

    #[test]
    fn missing_command_paths_and_args_return_err_without_panicking() {
        rine_data::init();
        let mut c = super::Commands::new();
        // Registering on unknown / non-executable paths must log & return, never panic.
        c.exec("definitely_not_a_vanilla_command_path", |_| Ok(0));
        c.modifier("definitely_not_a_redirect_path", false, |_| Ok(Vec::new()));

        // ctx_arg on an empty parsed context must return Err(CmdError), never panic.
        let empty = rine_command::Context {
            input: std::sync::Arc::from(""),
            args: Vec::new(),
            nodes: Vec::new(),
            start: 0,
            end: 0,
            command: None,
            last: None,
            child: None,
        };
        assert!(super::ctx_arg(&empty, "missing_arg").is_err());

        // GameRules::index on an unknown rule must return None, never panic.
        assert!(super::rules::GameRules::index("not_a_real_gamerule").is_none());
    }
}
