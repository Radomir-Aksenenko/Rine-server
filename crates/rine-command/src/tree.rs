//! The command graph. Loaded once from `assets/tree.json`, which is decoded
//! from the vanilla 26.3 server's `ClientboundCommandsPacket` at every op
//! level (tools/cmdtree/decode.py), so client and server see the same
//! grammar. Executors and redirect modifiers are attached by path.

use crate::args::ArgType;
use ahash::AHashMap;
use serde::Deserialize;

pub type NodeId = u32;
pub const ROOT: NodeId = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Root,
    Literal,
    Argument,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: Kind,
    /// Literal text or argument name.
    pub name: &'static str,
    /// Space-joined path from the root ("gamemode gamemode target").
    pub path: &'static str,
    pub children: Vec<NodeId>,
    /// Literal children by exact text (Brigadier `literals`).
    pub literals: AHashMap<&'static str, NodeId>,
    /// Argument children in declaration order (Brigadier `arguments`).
    pub arguments: Vec<NodeId>,
    pub redirect: Option<NodeId>,
    pub executable: bool,
    pub arg: Option<ArgType>,
    /// Suggestion provider id (minecraft:ask_server, ...).
    pub suggest: Option<&'static str>,
    /// Minimum op level that can see and use the node.
    pub level: u8,
    pub restricted: bool,
    pub enabled: bool,
    /// Raw parser id and properties, for re-serialising the packet.
    pub parser: Option<&'static str>,
    pub props: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct RawNode {
    kind: String,
    name: String,
    exec: bool,
    children: Vec<u32>,
    redirect: Option<u32>,
    parser: Option<String>,
    props: Option<serde_json::Value>,
    suggest: Option<String>,
    level: u8,
    restricted: bool,
    path: String,
}

#[derive(Clone)]
pub struct Tree {
    pub nodes: Vec<Node>,
    by_path: AHashMap<&'static str, NodeId>,
}

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

impl Tree {
    /// The vanilla 26.3 tree.
    pub fn vanilla() -> Self {
        let raw: Vec<RawNode> = serde_json::from_str(include_str!("../assets/tree.json")).expect("tree.json");
        let mut nodes = Vec::with_capacity(raw.len());
        for r in raw {
            let kind = match r.kind.as_str() {
                "root" => Kind::Root,
                "literal" => Kind::Literal,
                _ => Kind::Argument,
            };
            let arg = r.parser.as_deref().map(|p| ArgType::from_parser(p, r.props.as_ref()));
            nodes.push(Node {
                kind,
                name: leak(r.name),
                path: leak(r.path),
                children: r.children,
                literals: AHashMap::new(),
                arguments: Vec::new(),
                redirect: r.redirect,
                executable: r.exec,
                arg,
                suggest: r.suggest.map(leak),
                level: r.level,
                restricted: r.restricted,
                enabled: true,
                parser: r.parser.map(leak),
                props: r.props,
            });
        }
        let mut t = Tree { nodes, by_path: AHashMap::new() };
        t.reindex();
        t
    }

    fn reindex(&mut self) {
        self.by_path.clear();
        for i in 0..self.nodes.len() {
            let kids = self.nodes[i].children.clone();
            let mut lits = AHashMap::new();
            let mut args = Vec::new();
            for c in kids {
                let n = &self.nodes[c as usize];
                match n.kind {
                    Kind::Literal => {
                        lits.insert(n.name, c);
                    }
                    _ => args.push(c),
                }
            }
            self.nodes[i].literals = lits;
            self.nodes[i].arguments = args;
            // first path wins (redirect targets keep their own path)
            let p = self.nodes[i].path;
            self.by_path.entry(p).or_insert(i as NodeId);
        }
    }

    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    pub fn find(&self, path: &str) -> Option<NodeId> {
        self.by_path.get(path).copied()
    }

    /// Adds a top-level literal with a greedy string argument (plugin
    /// commands). No-op when the literal exists.
    pub fn add_plugin_command(&mut self, name: &str) {
        self.add_plugin_command_full(name, 0, &[], &[]);
    }

    /// Adds a plugin command with permission level, aliases, and typed subcommands.
    pub fn add_plugin_command_full(&mut self, name: &str, level: u8, aliases: &[&str], subcommands: &[&str]) {
        if !self.nodes[0].literals.contains_key(name) {
            let lit = self.push_literal(ROOT, name, level, true);
            for &sub in subcommands {
                let sub_id = self.push_literal(lit, sub, level, true);
                self.push_arg(
                    sub_id,
                    "args",
                    level,
                    true,
                    ArgType::String(crate::args::StringKind::Greedy),
                    "brigadier:string",
                    Some(serde_json::json!({"type": "greedy"})),
                    Some("minecraft:ask_server"),
                );
            }
            self.push_arg(
                lit,
                "args",
                level,
                true,
                ArgType::String(crate::args::StringKind::Greedy),
                "brigadier:string",
                Some(serde_json::json!({"type": "greedy"})),
                Some("minecraft:ask_server"),
            );
            for &alias in aliases {
                if !alias.is_empty() && !self.nodes[0].literals.contains_key(alias) {
                    let aid = self.push_literal(ROOT, alias, level, true);
                    self.nodes[aid as usize].redirect = Some(lit);
                }
            }
            self.reindex();
        }
    }

    /// Opt-in Vanilla 26.3 integrated-server commands (`/publish`, `/unpublish`,
    /// `Commands.java:315-318`). Not present in `Tree::vanilla()` dedicated tree.
    pub fn add_integrated_commands(&mut self) {
        if !self.nodes[0].literals.contains_key("publish") {
            let pub_lit = self.push_literal(ROOT, "publish", 4, true);
            let allow = self.push_arg(
                pub_lit,
                "allowCommands",
                4,
                true,
                ArgType::Bool,
                "brigadier:bool",
                None,
                None,
            );
            self.push_arg(
                allow,
                "port",
                4,
                true,
                ArgType::Integer { min: 0, max: 65535 },
                "brigadier:integer",
                Some(serde_json::json!({"min": 0, "max": 65535})),
                None,
            );
        }
        if !self.nodes[0].literals.contains_key("unpublish") {
            self.push_literal(ROOT, "unpublish", 4, true);
        }
        self.reindex();
    }

    /// Opt-in Vanilla 26.3 dev commands (`DEBUG_DEV_COMMANDS` / `DEBUG_CHASE_COMMAND`,
    /// `Commands.java:281-295`). Not present in `Tree::vanilla()` dedicated tree.
    pub fn add_dev_commands(&mut self) {
        if !self.nodes[0].literals.contains_key("chase") {
            let root = self.push_literal(ROOT, "chase", 4, false);
            self.push_literal(root, "stop", 4, true);
            let follow = self.push_literal(root, "follow", 4, true);
            let f_host = self.push_arg(
                follow,
                "host",
                4,
                true,
                ArgType::String(crate::args::StringKind::Phrase),
                "brigadier:string",
                Some(serde_json::json!({"type": "phrase"})),
                None,
            );
            self.push_arg(
                f_host,
                "port",
                4,
                true,
                ArgType::Integer { min: 1, max: 65535 },
                "brigadier:integer",
                Some(serde_json::json!({"min": 1, "max": 65535})),
                None,
            );
            let lead = self.push_literal(root, "lead", 4, true);
            let l_addr = self.push_arg(
                lead,
                "bind_address",
                4,
                true,
                ArgType::String(crate::args::StringKind::Phrase),
                "brigadier:string",
                Some(serde_json::json!({"type": "phrase"})),
                None,
            );
            self.push_arg(
                l_addr,
                "port",
                4,
                true,
                ArgType::Integer { min: 1024, max: 65535 },
                "brigadier:integer",
                Some(serde_json::json!({"min": 1024, "max": 65535})),
                None,
            );
        }
        if !self.nodes[0].literals.contains_key("serverpack") {
            let root = self.push_literal(ROOT, "serverpack", 2, false);
            let push = self.push_literal(root, "push", 2, false);
            let url = self.push_arg(
                push,
                "url",
                2,
                true,
                ArgType::String(crate::args::StringKind::Phrase),
                "brigadier:string",
                Some(serde_json::json!({"type": "phrase"})),
                None,
            );
            let u = self.push_arg(url, "uuid", 2, true, ArgType::Uuid, "minecraft:uuid", None, None);
            self.push_arg(
                u,
                "hash",
                2,
                true,
                ArgType::String(crate::args::StringKind::Word),
                "brigadier:string",
                Some(serde_json::json!({"type": "word"})),
                None,
            );
            let pop = self.push_literal(root, "pop", 2, false);
            self.push_arg(pop, "uuid", 2, true, ArgType::Uuid, "minecraft:uuid", None, None);
        }
        if !self.nodes[0].literals.contains_key("warden_spawn_tracker") {
            let root = self.push_literal(ROOT, "warden_spawn_tracker", 2, false);
            self.push_literal(root, "clear", 2, true);
            let set = self.push_literal(root, "set", 2, false);
            self.push_arg(
                set,
                "warning_level",
                2,
                true,
                ArgType::Integer { min: 0, max: 4 },
                "brigadier:integer",
                Some(serde_json::json!({"min": 0, "max": 4})),
                None,
            );
        }
        if !self.nodes[0].literals.contains_key("debugconfig") {
            let root = self.push_literal(ROOT, "debugconfig", 3, false);
            let cfg = self.push_literal(root, "config", 3, false);
            self.push_arg(
                cfg,
                "target",
                3,
                true,
                ArgType::Entity { single: true, players: true },
                "minecraft:entity",
                Some(serde_json::json!({"single": true, "players": true})),
                None,
            );
            let uncfg = self.push_literal(root, "unconfig", 3, false);
            self.push_arg(uncfg, "target", 3, true, ArgType::Uuid, "minecraft:uuid", None, Some("minecraft:ask_server"));
            let dlg = self.push_literal(root, "dialog", 3, false);
            let dt = self.push_arg(dlg, "target", 3, false, ArgType::Uuid, "minecraft:uuid", None, Some("minecraft:ask_server"));
            self.push_arg(dt, "dialog", 3, true, ArgType::Dialog, "minecraft:dialog", None, None);
        }
        if !self.nodes[0].literals.contains_key("raid") {
            let root = self.push_literal(ROOT, "raid", 3, false);
            let start = self.push_literal(root, "start", 3, false);
            self.push_arg(
                start,
                "omenlvl",
                3,
                true,
                ArgType::Integer { min: 0, max: i32::MAX },
                "brigadier:integer",
                Some(serde_json::json!({"min": 0})),
                None,
            );
            self.push_literal(root, "stop", 3, true);
            self.push_literal(root, "check", 3, true);
            let sound = self.push_literal(root, "sound", 3, false);
            self.push_arg(sound, "type", 3, true, ArgType::Component, "minecraft:component", None, None);
            self.push_literal(root, "spawnleader", 3, true);
            let setomen = self.push_literal(root, "setomen", 3, false);
            self.push_arg(
                setomen,
                "level",
                3,
                true,
                ArgType::Integer { min: 0, max: i32::MAX },
                "brigadier:integer",
                Some(serde_json::json!({"min": 0})),
                None,
            );
            self.push_literal(root, "glow", 3, true);
        }
        if !self.nodes[0].literals.contains_key("debugpath") {
            let root = self.push_literal(ROOT, "debugpath", 2, false);
            self.push_arg(root, "to", 2, true, ArgType::BlockPos, "minecraft:block_pos", None, None);
        }
        if !self.nodes[0].literals.contains_key("debugmobspawning") {
            let root = self.push_literal(ROOT, "debugmobspawning", 2, false);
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
                let c = self.push_literal(root, cat, 2, false);
                self.push_arg(c, "at", 2, true, ArgType::BlockPos, "minecraft:block_pos", None, None);
            }
        }
        if !self.nodes[0].literals.contains_key("spawn_armor_trims") {
            let root = self.push_literal(ROOT, "spawn_armor_trims", 2, false);
            self.push_literal(root, "*_lag_my_game", 2, true);
            self.push_arg(
                root,
                "pattern",
                2,
                true,
                ArgType::ResourceKey { registry: "minecraft:trim_pattern".to_string() },
                "minecraft:resource_key",
                Some(serde_json::json!({"registry": "minecraft:trim_pattern"})),
                None,
            );
        }
        self.reindex();
    }

    fn push_literal(&mut self, parent: NodeId, name: &str, level: u8, executable: bool) -> NodeId {
        let id = self.nodes.len() as NodeId;
        let parent_path = self.nodes[parent as usize].path;
        let path = if parent_path.is_empty() {
            leak(name.to_string())
        } else {
            leak(format!("{parent_path} {name}"))
        };
        let name_s = leak(name.to_string());
        self.nodes.push(Node {
            kind: Kind::Literal,
            name: name_s,
            path,
            children: Vec::new(),
            literals: AHashMap::new(),
            arguments: Vec::new(),
            redirect: None,
            executable,
            arg: None,
            suggest: None,
            level,
            restricted: false,
            enabled: true,
            parser: None,
            props: None,
        });
        self.nodes[parent as usize].children.push(id);
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn push_arg(
        &mut self,
        parent: NodeId,
        name: &str,
        level: u8,
        executable: bool,
        arg: ArgType,
        parser: &'static str,
        props: Option<serde_json::Value>,
        suggest: Option<&'static str>,
    ) -> NodeId {
        let id = self.nodes.len() as NodeId;
        let parent_path = self.nodes[parent as usize].path;
        let path = if parent_path.is_empty() {
            leak(name.to_string())
        } else {
            leak(format!("{parent_path} {name}"))
        };
        let name_s = leak(name.to_string());
        self.nodes.push(Node {
            kind: Kind::Argument,
            name: name_s,
            path,
            children: Vec::new(),
            literals: AHashMap::new(),
            arguments: Vec::new(),
            redirect: None,
            executable,
            arg: Some(arg),
            suggest,
            level,
            restricted: false,
            enabled: true,
            parser: Some(parser),
            props,
        });
        self.nodes[parent as usize].children.push(id);
        id
    }

    /// All executable paths (for coverage checks).
    pub fn executable_paths(&self) -> Vec<&'static str> {
        self.nodes.iter().filter(|n| n.executable).map(|n| n.path).collect()
    }
}
