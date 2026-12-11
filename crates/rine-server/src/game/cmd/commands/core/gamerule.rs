//! /gamerule (`GameRuleCommand`).

use crate::game::cmd::rules::{rule_def, GameRules, Value, FEATURE_RULES, RULES};
use crate::game::cmd::{lit, Commands, Ctx, Executor};
use ahash::AHashMap;
use rine_command::args::ArgType;
use rine_command::tree::{Kind, Node, NodeId};
use rine_command::{CmdError, CmdResult};
use rine_data::flags::FeatureFlags;
use rine_protocol::text::Text;
use std::sync::Arc;

pub fn register(c: &mut Commands) {
    for r in RULES {
        for name in [r.name.to_string(), format!("minecraft:{}", r.name)] {
            c.exec(&format!("gamerule {name}"), query);
            c.exec(&format!("gamerule {name} value"), set);
        }
    }
    register_feature_rules(c);
}

fn feature_rule_static_strs(name: &'static str) -> (&'static str, &'static str, &'static str, &'static str, &'static str) {
    match name {
        "max_minecart_speed" => (
            "minecraft:max_minecart_speed",
            "gamerule max_minecart_speed",
            "gamerule max_minecart_speed value",
            "gamerule minecraft:max_minecart_speed",
            "gamerule minecraft:max_minecart_speed value",
        ),
        other => (
            Box::leak(format!("minecraft:{other}").into_boxed_str()),
            Box::leak(format!("gamerule {other}").into_boxed_str()),
            Box::leak(format!("gamerule {other} value").into_boxed_str()),
            Box::leak(format!("gamerule minecraft:{other}").into_boxed_str()),
            Box::leak(format!("gamerule minecraft:{other} value").into_boxed_str()),
        ),
    }
}

fn register_feature_rules(c: &mut Commands) {
    let Some(gamerule_id) = c.tree.find("gamerule") else {
        return;
    };
    let mut tree = (*c.tree).clone();
    let mut added: Vec<(NodeId, Executor)> = Vec::new();
    for r in FEATURE_RULES {
        let enabled = FeatureFlags::is_gamerule_enabled(r.name, FeatureFlags::DEFAULT_FLAGS);
        let (ns_name, path_short, path_short_val, path_ns, path_ns_val) = feature_rule_static_strs(r.name);
        for (lit_name, lit_path, val_path) in [
            (r.name, path_short, path_short_val),
            (ns_name, path_ns, path_ns_val),
        ] {
            if let Some(&existing) = tree.nodes[gamerule_id as usize].literals.get(lit_name) {
                tree.nodes[existing as usize].enabled = enabled;
                added.push((existing, Executor::Simple(query)));
                if let Some(&val_id) = tree.nodes[existing as usize].arguments.first() {
                    tree.nodes[val_id as usize].enabled = enabled;
                    added.push((val_id, Executor::Simple(set)));
                }
                continue;
            }
            let lit_id = tree.nodes.len() as NodeId;
            let val_id = lit_id + 1;
            let (arg, parser, props) = match r.default {
                Value::Bool(_) => (ArgType::Bool, "brigadier:bool", None),
                Value::Int(_) => (
                    ArgType::Integer { min: r.min, max: r.max },
                    "brigadier:integer",
                    Some(serde_json::json!({ "min": r.min, "max": r.max })),
                ),
            };
            tree.nodes.push(Node {
                kind: Kind::Literal,
                name: lit_name,
                path: lit_path,
                children: vec![val_id],
                literals: AHashMap::new(),
                arguments: vec![val_id],
                redirect: None,
                executable: true,
                arg: None,
                suggest: None,
                level: 2,
                restricted: false,
                enabled,
                parser: None,
                props: None,
            });
            tree.nodes.push(Node {
                kind: Kind::Argument,
                name: "value",
                path: val_path,
                children: Vec::new(),
                literals: AHashMap::new(),
                arguments: Vec::new(),
                redirect: None,
                executable: true,
                arg: Some(arg),
                suggest: None,
                level: 2,
                restricted: false,
                enabled,
                parser: Some(parser),
                props,
            });
            tree.nodes[gamerule_id as usize].children.push(lit_id);
            tree.nodes[gamerule_id as usize].literals.insert(lit_name, lit_id);
            added.push((lit_id, Executor::Simple(query)));
            added.push((val_id, Executor::Simple(set)));
        }
    }
    if added.is_empty() {
        return;
    }
    let n = tree.nodes.len();
    c.tree = Arc::new(tree);
    c.execs.resize(n, None);
    c.mods.resize(n, None);
    for (id, exec) in added {
        c.execs[id as usize] = Some(exec);
    }
    c.packets = Default::default();
    c.clear_cache();
}

fn rule_index(x: &Ctx) -> CmdResult<usize> {
    GameRules::index(x.lit(1)).ok_or_else(|| CmdError::key("command.unknown.argument"))
}

fn show(v: Value) -> String {
    match v {
        Value::Bool(b) => b.to_string(),
        Value::Int(i) => i.to_string(),
    }
}

fn result(v: Value) -> i32 {
    match v {
        Value::Bool(b) => b as i32,
        Value::Int(i) => i,
    }
}

fn query(x: &mut Ctx) -> CmdResult<i32> {
    let i = rule_index(x)?;
    let Some(def) = rule_def(i) else {
        return Err(CmdError::key("command.unknown.argument"));
    };
    if !FeatureFlags::is_gamerule_enabled(def.name, x.g.enabled_features) {
        return Err(CmdError::key("command.unknown.argument"));
    }
    let v = x.g.rules.get(i);
    x.success(Text::tr("commands.gamerule.query", vec![lit(def.name), lit(show(v))]), false);
    Ok(result(v))
}

fn set(x: &mut Ctx) -> CmdResult<i32> {
    let i = rule_index(x)?;
    let Some(def) = rule_def(i) else {
        return Err(CmdError::key("command.unknown.argument"));
    };
    if !FeatureFlags::is_gamerule_enabled(def.name, x.g.enabled_features) {
        return Err(CmdError::key("command.unknown.argument"));
    }
    let v = match def.default {
        Value::Bool(_) => Value::Bool(x.bool("value")?),
        Value::Int(_) => Value::Int(x.int("value")?.clamp(def.min, def.max)),
    };
    if x.g.rules.get(i) == v {
        return Err(CmdError::tr("commands.gamerule.not_set", vec![lit(def.name), lit(show(v))]));
    }
    x.g.rules.set(i, v);
    crate::game::cmd::commands::on_rule_changed(x.g, def.name);
    x.success(Text::tr("commands.gamerule.set", vec![lit(def.name), lit(show(v))]), true);
    Ok(result(v))
}

#[cfg(test)]
mod tests {
    use crate::game::cmd::exec;
    use crate::game::cmd::source::Source;
    use rine_data::flags::{FeatureFlagSet, FeatureFlags};
    use std::sync::Arc;

    fn run_console(g: &mut crate::game::Game, cmd: &str) -> (bool, i32) {
        let res = Arc::new(std::sync::Mutex::new((false, 0i32)));
        let res2 = res.clone();
        let mut s = Source::console(g);
        s.callback = Some(Arc::new(move |_g, ok, v| {
            *res2.lock().unwrap() = (ok, v);
        }));
        let Ok(ch) = g.cmds.parse(cmd, s.level) else {
            return (false, 0);
        };
        exec::in_context(g, |g| exec::queue_command(g, Arc::from(cmd), ch, s, None));
        let out = *res.lock().unwrap();
        out
    }

    #[test]
    fn max_minecart_speed_gated_by_minecart_improvements_feature_flag() {
        let mut g = crate::game::redstone::game_tests::setup("gamerule-minecart-flag");
        g.enabled_features = FeatureFlags::DEFAULT_FLAGS;
        g.cmds.sync_feature_rules(g.enabled_features);
        assert!(!run_console(&mut g, "gamerule max_minecart_speed").0);
        assert!(!run_console(&mut g, "gamerule max_minecart_speed 25").0);
        assert_eq!(g.rules.max_minecart_speed(), 8);

        g.enabled_features = FeatureFlags::DEFAULT_FLAGS.join(FeatureFlagSet::of(FeatureFlags::MINECART_IMPROVEMENTS));
        g.cmds.sync_feature_rules(g.enabled_features);
        assert_eq!(run_console(&mut g, "gamerule max_minecart_speed"), (true, 8));
        assert_eq!(run_console(&mut g, "gamerule max_minecart_speed 50"), (true, 50));
        assert_eq!(g.rules.max_minecart_speed(), 50);
        assert_eq!(run_console(&mut g, "gamerule minecraft:max_minecart_speed"), (true, 50));
        // Setting same value again returns vanilla `commands.gamerule.not_set` error
        assert!(!run_console(&mut g, "gamerule max_minecart_speed 50").0);
    }
}
