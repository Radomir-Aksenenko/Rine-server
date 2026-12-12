//! /execute (`ExecuteCommand`): source modifiers, conditions, stores.
//!
//! Stage layout: after a redirect the next stage's node list starts at
//! the child of `execute` (no `execute` literal), so literals are read
//! with `sub(x, i)` (0 = the subcommand literal). The commands packet
//! shares equal nodes: all `store (result|success) (entity|block|storage)
//! ... <type> scale` branches end in one node, and the bossbar `value` /
//! `max` nodes are shared by `result` and `success`; handlers read the
//! literals of the stage to know which branch was taken.

use super::super::{bossbar, data, itemcmd, scoreboard, stopwatch, summon};
use crate::game::cmd::exec::Callback;
use crate::game::cmd::source::Source;
use crate::game::cmd::{lit, select, Commands, Ctx};
use crate::game::Game;
use rine_command::args::block::BlockPredicate;
use rine_command::args::coords::facing;
use rine_command::args::selector::ScoreHolderArg;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use std::sync::{Arc, OnceLock};

const RELATIONS: [&str; 8] = ["owner", "leasher", "target", "attacker", "vehicle", "controller", "origin", "passengers"];
const OPS: [&str; 5] = ["=", "<", "<=", ">", ">="];
/// `ExecuteCommand.MAX_TEST_AREA`.
const MAX_TEST_AREA: i64 = 32768;

/// Literal `i` positions after `execute` in this stage.
fn sub(x: &Ctx, i: usize) -> &'static str {
    let off = usize::from(x.lit(0) == "execute");
    x.lit(off + i)
}

/// Last literal of the stage.
fn last(x: &Ctx) -> &'static str {
    x.lit(x.c.nodes.len() - 1)
}

pub fn register(c: &mut Commands) {
    c.modifier("execute as targets", true, |x| {
        let ents = x.optional_entities("targets")?;
        Ok(ents.into_iter().map(|e| x.src.with_entity(x.g, e)).collect())
    });
    c.modifier("execute at targets", true, |x| {
        let ents = x.optional_entities("targets")?;
        Ok(ents
            .into_iter()
            .filter_map(|e| {
                let p = select::entity_pos(x.g, e)?;
                Some(x.src.with_dim(select::entity_dim(x.g, e).key()).with_pos(p).with_rot(select::entity_rot(x.g, e)))
            })
            .collect())
    });
    c.modifier("execute positioned pos", false, |x| {
        let p = x.vec3("pos")?;
        Ok(vec![x.src.with_pos(p).with_anchor(false)])
    });
    c.modifier("execute positioned as targets", true, |x| {
        let ents = x.optional_entities("targets")?;
        Ok(ents.into_iter().filter_map(|e| select::entity_pos(x.g, e).map(|p| x.src.with_pos(p))).collect())
    });
    c.modifier("execute positioned over heightmap", false, |x| {
        let p = x.src.pos;
        let w = src_world(x.g, &x.src);
        let (min_y, height) = (w.min_y(), w.height());
        let (bx, bz) = (p[0].floor() as i32, p[2].floor() as i32);
        if !w.is_loaded(bx, bz) {
            return Err(CmdError::key("argument.pos.unloaded"));
        }
        let h = height_world_bounds(w, min_y, min_y + height - 1, x.enum_("heightmap")?, bx, bz);
        Ok(vec![x.src.with_pos([p[0], h as f64, p[2]])])
    });
    c.modifier("execute rotated rot", false, |x| {
        let r = x.rotation("rot")?;
        Ok(vec![x.src.with_rot(r)])
    });
    c.modifier("execute rotated as targets", true, |x| {
        let ents = x.optional_entities("targets")?;
        Ok(ents.into_iter().map(|e| x.src.with_rot(select::entity_rot(x.g, e))).collect())
    });
    c.modifier("execute facing pos", false, |x| {
        let to = x.vec3("pos")?;
        let from = x.pose().anchor_pos;
        Ok(vec![x.src.with_rot(facing(from, to))])
    });
    c.modifier("execute facing entity targets anchor", true, |x| {
        let eyes = x.enum_("anchor")? == 1;
        let ents = x.optional_entities("targets")?;
        let from = x.pose().anchor_pos;
        Ok(ents
            .into_iter()
            .filter_map(|e| {
                let mut p = select::entity_pos(x.g, e)?;
                if eyes {
                    p[1] += select::eye_height(x.g, e);
                }
                Some(x.src.with_rot(facing(from, p)))
            })
            .collect())
    });
    c.modifier("execute align axes", false, |x| {
        let axes = match x.arg("axes")? {
            Arg::Swizzle(s) => *s,
            _ => 0,
        };
        let mut p = x.src.pos;
        for (i, v) in p.iter_mut().enumerate() {
            if axes & (1 << i) != 0 {
                *v = v.floor();
            }
        }
        Ok(vec![x.src.with_pos(p)])
    });
    c.modifier("execute anchored anchor", false, |x| {
        let eyes = x.enum_("anchor")? == 1;
        Ok(vec![x.src.with_anchor(eyes)])
    });
    c.modifier("execute in dimension", false, |x| {
        let d = x.id("dimension")?.to_string();
        match dimension(x.g, &d) {
            Some(dim) => Ok(vec![x.src.with_dim(dim)]),
            None => Err(CmdError::tr("argument.dimension.invalid", vec![lit(&d)])),
        }
    });
    c.modifier("execute summon entity", false, |x| {
        let ty = x.id("entity")?.to_string();
        let pos = x.src.pos;
        let src = x.src.clone();
        let e = summon::create_entity(x.g, &src, &ty, pos, &Tag::compound(), true)?;
        Ok(vec![x.src.with_entity(x.g, e)])
    });
    c.modifier("execute on owner", true, |x| execute_on_relation(x, "owner"));
    c.modifier("execute on leasher", true, |x| execute_on_relation(x, "leasher"));
    c.modifier("execute on target", true, |x| execute_on_relation(x, "target"));
    c.modifier("execute on attacker", true, |x| execute_on_relation(x, "attacker"));
    c.modifier("execute on vehicle", true, |x| execute_on_relation(x, "vehicle"));
    c.modifier("execute on controller", true, |x| execute_on_relation(x, "controller"));
    c.modifier("execute on origin", true, |x| execute_on_relation(x, "origin"));
    c.modifier("execute on passengers", true, |x| execute_on_relation(x, "passengers"));

    for kw in ["if", "unless"] {
        let mut boolean = vec![
            format!("execute {kw} block pos block"),
            format!("execute {kw} biome pos biome"),
            format!("execute {kw} loaded pos"),
            format!("execute {kw} dimension dimension"),
            format!("execute {kw} predicate predicate"),
            format!("execute {kw} stopwatch id range"),
            format!("execute {kw} score target targetObjective matches range"),
        ];
        for op in OPS {
            boolean.push(format!("execute {kw} score target targetObjective {op} source sourceObjective"));
        }
        for p in &boolean {
            c.modifier(p, true, |x| {
                let ok = bool_test(x)?;
                fork_if(x, ok)
            });
            c.exec(p, |x| {
                if bool_test(x)? == expected(x) {
                    x.success(Text::key("commands.execute.conditional.pass"), false);
                    Ok(1)
                } else {
                    Err(CmdError::key("commands.execute.conditional.fail"))
                }
            });
        }
        let mut counting = vec![format!("execute {kw} entity entities")];
        for k in ["entity", "block", "storage"] {
            counting.push(format!("execute {kw} data {k} source path"));
        }
        for k in ["entity", "block"] {
            counting.push(format!("execute {kw} items {k} source slots item_predicate"));
            counting.push(format!("execute {kw} slots {k} source slots"));
        }
        for p in &counting {
            c.modifier(p, true, |x| {
                let n = count_test(x)?;
                fork_if(x, n > 0)
            });
            c.exec(p, |x| {
                let n = count_test(x)?;
                numeric(x, n)
            });
        }
        for mode in ["all", "masked"] {
            let p = format!("execute {kw} blocks start end destination {mode}");
            c.modifier(&p, true, |x| {
                let r = check_regions(x)?;
                fork_if(x, r.is_some())
            });
            c.exec(&p, |x| match (check_regions(x)?, expected(x)) {
                (Some(n), true) => {
                    x.success(Text::tr("commands.execute.conditional.pass_count", vec![lit(n)]), false);
                    Ok(n)
                }
                (None, true) => Err(CmdError::key("commands.execute.conditional.fail")),
                (Some(n), false) => Err(CmdError::tr("commands.execute.conditional.fail_count", vec![lit(n)])),
                (None, false) => {
                    x.success(Text::key("commands.execute.conditional.pass"), false);
                    Ok(1)
                }
            });
        }
        c.modifier_custom(&format!("execute {kw} function name"), true, super::function::execute_if_function);
    }

    // stores: score and bossbar (bossbar nodes shared by result/success)
    for kind in ["result", "success"] {
        c.modifier(&format!("execute store {kind} score targets objective"), false, |x| {
            let holders = x.score_holders_wild("targets")?;
            let obj = x.objective("objective")?;
            let result = sub(x, 1) == "result";
            let cb: Callback = Some(Arc::new(move |g, ok, v| {
                let value = if result { v } else { i32::from(ok) };
                for h in &holders {
                    scoreboard::set_score(g, h, &obj, value);
                }
            }));
            Ok(vec![chain_store(x.src, cb)])
        });
    }
    for which in ["value", "max"] {
        c.modifier(&format!("execute store result bossbar id {which}"), false, |x| {
            let id = x.id("id")?.to_string();
            if !bossbar::exists(x.g, &id) {
                return Err(CmdError::tr("commands.bossbar.unknown", vec![lit(&id)]));
            }
            let result = sub(x, 1) == "result";
            let into_value = last(x) == "value";
            let cb: Callback = Some(Arc::new(move |g, ok, v| {
                let value = if result { v } else { i32::from(ok) };
                if into_value {
                    bossbar::set_value(g, &id, value);
                } else {
                    bossbar::set_max(g, &id, value);
                }
            }));
            Ok(vec![chain_store(x.src, cb)])
        });
    }
    c.modifier("execute store result entity target path int scale", false, store_data);
}

fn intern_dim_key(key: &str) -> &'static str {
    static INTERNED: OnceLock<std::sync::Mutex<ahash::AHashSet<&'static str>>> = OnceLock::new();
    let set = INTERNED.get_or_init(|| std::sync::Mutex::new(ahash::AHashSet::new()));
    if let Ok(mut guard) = set.lock() {
        if let Some(&existing) = guard.get(key) {
            return existing;
        }
        let leaked: &'static str = Box::leak(key.to_owned().into_boxed_str());
        guard.insert(leaked);
        return leaked;
    }
    Box::leak(key.to_owned().into_boxed_str())
}

fn dimension(g: &Game, id: &str) -> Option<&'static str> {
    let norm = if id.contains(':') {
        std::borrow::Cow::Borrowed(id)
    } else {
        std::borrow::Cow::Owned(format!("minecraft:{id}"))
    };
    match norm.as_ref() {
        "minecraft:overworld" => Some("minecraft:overworld"),
        "minecraft:the_nether" => Some("minecraft:the_nether"),
        "minecraft:the_end" => Some("minecraft:the_end"),
        other => {
            if g.world_by_key(other).is_some()
                || g.dim_meta.world_dimensions.get(other).is_some()
                || g.cs.datapack.has_dynamic_entry("minecraft:dimension", other)
            {
                Some(intern_dim_key(other))
            } else {
                None
            }
        }
    }
}

fn src_world<'a>(g: &'a Game, src: &Source) -> &'a crate::game::world::World {
    g.world_by_key(src.dim).unwrap_or_else(|| g.dim_world(src.dim_id()))
}

fn expected(x: &Ctx) -> bool {
    sub(x, 0) == "if"
}

/// `source.withCallback(cb, CommandResultCallback::chain)`.
fn chain_store(src: &Source, cb: Callback) -> Source {
    src.with_callback(crate::game::cmd::exec::chain_cb(&src.callback, &cb))
}

fn fork_if(x: &Ctx, result: bool) -> CmdResult<Vec<Source>> {
    Ok(if result == expected(x) { vec![x.src.clone()] } else { Vec::new() })
}

/// `createNumericConditionalHandler`.
fn numeric(x: &mut Ctx, count: i32) -> CmdResult<i32> {
    if expected(x) {
        if count > 0 {
            x.success(Text::tr("commands.execute.conditional.pass_count", vec![lit(count)]), false);
            Ok(count)
        } else {
            Err(CmdError::key("commands.execute.conditional.fail"))
        }
    } else if count == 0 {
        x.success(Text::key("commands.execute.conditional.pass"), false);
        Ok(1)
    } else {
        Err(CmdError::tr("commands.execute.conditional.fail_count", vec![lit(count)]))
    }
}

/// The boolean conditions (`addConditional` users).
fn bool_test(x: &mut Ctx) -> CmdResult<bool> {
    let dim = x.src.dim_id();
    match sub(x, 1) {
        "block" => {
            let pos = x.block_pos("pos")?;
            let pred = match x.c.arg("block").map(|a| &a.value) {
                Some(Arg::BlockPredicate(p)) => &**p,
                _ => return Ok(false),
            };
            Ok(block_test_in_world(
                src_world(x.g, &x.src),
                rine_world::DimensionId::from_key(x.src.dim),
                &x.g.cs.datapack,
                pred,
                pos,
            ))
        }
        "biome" => {
            let pos = x.block_pos("pos")?;
            let biome = biome_at_world(src_world(x.g, &x.src), pos);
            Ok(match x.arg("biome")? {
                Arg::ResourceOrTag(r) if r.tag => x.g.cs.datapack.tag_contains("minecraft:worldgen/biome", &r.id, biome),
                Arg::ResourceOrTag(r) => r.id == biome,
                _ => false,
            })
        }
        "loaded" => {
            // `isChunkLoaded`: the position must be inside the dimension
            let p = x.block_pos_unchecked("pos")?;
            let w = src_world(x.g, &x.src);
            if !(w.min_y()..w.min_y() + w.height()).contains(&p[1]) {
                return Err(CmdError::key("argument.pos.outofworld"));
            }
            Ok(w.is_loaded(p[0], p[2]))
        }
        "dimension" => {
            let d = x.id("dimension")?;
            match dimension(x.g, d) {
                Some(dim) => Ok(dim == x.src.dim),
                None => Err(CmdError::tr("argument.dimension.invalid", vec![lit(d)])),
            }
        }
        "predicate" => {
            use rine_command::args::misc::IdOrInline;
            match x.arg("predicate")? {
                Arg::IdOrInline(IdOrInline::Id(id)) => {
                    let norm = if id.contains(':') { id.clone() } else { format!("minecraft:{id}") };
                    let cond = x
                        .g
                        .cs
                        .datapack
                        .predicates
                        .get(&norm)
                        .or_else(|| x.g.cs.predicates.get(&norm));
                    Ok(cond.is_some_and(|cond| {
                        select::eval_predicate(x.g, dim, x.src.pos, x.src.entity, cond)
                    }))
                }
                Arg::IdOrInline(IdOrInline::Inline(tag)) => {
                    let json = select::tag_to_json(tag);
                    let cond = if let Some(arr) = json.as_array() {
                        crate::components::loot_cond::CompiledCondition::AllOf(
                            arr.iter().map(crate::components::loot_cond::CompiledCondition::parse).collect(),
                        )
                    } else {
                        crate::components::loot_cond::CompiledCondition::parse(&json)
                    };
                    Ok(select::eval_predicate(x.g, dim, x.src.pos, x.src.entity, &cond))
                }
                _ => Ok(false),
            }
        }
        "stopwatch" => {
            let id = x.id("id")?;
            let range = match x.arg("range")? {
                Arg::FloatRange(r) => *r,
                _ => return Ok(false),
            };
            match stopwatch::elapsed_seconds(x.g, id) {
                Some(s) => Ok(range.matches(s)),
                None => Err(CmdError::tr("commands.stopwatch.does_not_exist", vec![lit(id)])),
            }
        }
        _ => score_test(x),
    }
}

/// `checkScore` / `checkScore(range)`.
fn score_test(x: &mut Ctx) -> CmdResult<bool> {
    let op = sub(x, 4);
    let mut t_owned = None;
    let is_named_t = matches!(x.c.arg("target").map(|a| &a.value), Some(Arg::ScoreHolder(h)) if matches!(&**h, ScoreHolderArg::Name(_)));
    if !is_named_t {
        t_owned = Some(x.score_holder("target")?);
    }
    let toid = x.objective_id("targetObjective")?;
    let t_name = if let Some(ref h) = t_owned {
        h.name.as_str()
    } else if let Some(Arg::ScoreHolder(h)) = x.c.arg("target").map(|a| &a.value) {
        if let ScoreHolderArg::Name(n) = &**h { n.as_str() } else { "" }
    } else {
        ""
    };
    let t_val = scoreboard::score_by_id(x.g, t_name, toid);
    if op == "matches" {
        let range = match x.arg("range")? {
            Arg::IntRange(r) => *r,
            _ => return Ok(false),
        };
        return Ok(t_val.is_some_and(|v| range.matches(v)));
    }
    let mut s_owned = None;
    let is_named_s = matches!(x.c.arg("source").map(|a| &a.value), Some(Arg::ScoreHolder(h)) if matches!(&**h, ScoreHolderArg::Name(_)));
    if !is_named_s {
        s_owned = Some(x.score_holder("source")?);
    }
    let soid = x.objective_id("sourceObjective")?;
    let s_name = if let Some(ref h) = s_owned {
        h.name.as_str()
    } else if let Some(Arg::ScoreHolder(h)) = x.c.arg("source").map(|a| &a.value) {
        if let ScoreHolderArg::Name(n) = &**h { n.as_str() } else { "" }
    } else {
        ""
    };
    let (Some(a), Some(b)) = (t_val, scoreboard::score_by_id(x.g, s_name, soid)) else { return Ok(false) };
    Ok(match op {
        "=" => a == b,
        "<" => a < b,
        "<=" => a <= b,
        ">" => a > b,
        _ => a >= b,
    })
}

/// The counting conditions (`createNumericConditionalHandler` users).
fn count_test(x: &mut Ctx) -> CmdResult<i32> {
    match sub(x, 1) {
        "entity" => Ok(x.optional_entities("entities")?.len() as i32),
        "data" => {
            let kind = sub(x, 2);
            let target = data::target(x, kind, "source")?;
            let path = match x.c.arg("path").map(|a| &a.value) {
                Some(Arg::NbtPath(p)) => &**p,
                _ => return Ok(0),
            };
            Ok(data::with_data(x.g, &target, |tag| data::path_count(path, tag)))
        }
        "items" => {
            let kind = sub(x, 2);
            let pred = match x.c.arg("item_predicate").map(|a| &a.value) {
                Some(Arg::ItemPredicate(p)) => p.clone(),
                _ => return Ok(0),
            };
            itemcmd::count_items(x, kind, &pred)
        }
        "slots" => {
            let kind = sub(x, 2);
            itemcmd::count_slots(x, kind)
        }
        _ => Ok(0),
    }
}

#[inline]
fn air_state() -> u16 {
    static AIR: OnceLock<u16> = OnceLock::new();
    *AIR.get_or_init(|| rine_data::get().blocks.block("minecraft:air").map_or(0, |b| b.default_state as u16))
}

/// `checkRegions`: matching block count, `None` on the first mismatch.
fn check_regions(x: &mut Ctx) -> CmdResult<Option<i32>> {
    use rine_world::ChunkPos;
    let skip_air = last(x) == "masked";
    let a = x.block_pos("start")?;
    let b = x.block_pos("end")?;
    let d = x.block_pos("destination")?;
    let min = [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])];
    let max = [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])];
    let area = (max[0] - min[0] + 1) as i64 * (max[1] - min[1] + 1) as i64 * (max[2] - min[2] + 1) as i64;
    if area > MAX_TEST_AREA {
        return Err(CmdError::tr("commands.execute.blocks.toobig", vec![lit(MAX_TEST_AREA as i32), lit(area as i32)]));
    }
    let off = [d[0] - min[0], d[1] - min[1], d[2] - min[2]];
    let air = air_state();
    let w = src_world(x.g, &x.src);
    let (min_y, height) = (w.min_y(), w.height());
    let max_y = min_y + height;
    let opt_dim = rine_world::DimensionId::from_key(x.src.dim);
    let mut count = 0;
    for z in min[2]..=max[2] {
        let sz = z >> 4;
        let dz = (z + off[2]) >> 4;
        for y in min[1]..=max[1] {
            let sy_in = (min_y..max_y).contains(&y);
            let dy = y + off[1];
            let dy_in = (min_y..max_y).contains(&dy);
            let mut cur_scx = i32::MIN;
            let mut src_slot = None;
            let mut cur_dcx = i32::MIN;
            let mut dst_slot = None;
            for xx in min[0]..=max[0] {
                let s = if sy_in {
                    let cx = xx >> 4;
                    if cx != cur_scx {
                        cur_scx = cx;
                        src_slot = w.chunks.get(&ChunkPos::new(cx, sz));
                    }
                    src_slot.map_or(0, |sl| sl.chunk.get(xx & 15, y, z & 15))
                } else {
                    0
                };
                if skip_air && s == air {
                    continue;
                }
                let qx = xx + off[0];
                let ds = if dy_in {
                    let dcx = qx >> 4;
                    if dcx != cur_dcx {
                        cur_dcx = dcx;
                        dst_slot = w.chunks.get(&ChunkPos::new(dcx, dz));
                    }
                    dst_slot.map_or(0, |sl| sl.chunk.get(qx & 15, dy, (z + off[2]) & 15))
                } else {
                    0
                };
                if s != ds {
                    return Ok(None);
                }
                if src_slot.is_some_and(|sl| !sl.chunk.block_entities.is_empty()) {
                    if let Some(be_a) = crate::game::cmd::block_entity_full_nbt(w, opt_dim, [xx, y, z]) {
                        let Some(be_b) = crate::game::cmd::block_entity_full_nbt(w, opt_dim, [qx, dy, z + off[2]]) else { return Ok(None) };
                        if strip_pos(be_a) != strip_pos(be_b) {
                            return Ok(None);
                        }
                    }
                }
                count += 1;
            }
        }
    }
    Ok(Some(count))
}

/// `saveCustomOnly` comparison: block entity data without x/y/z/id.
fn strip_pos(mut t: Tag) -> Tag {
    if let Tag::Compound(v) = &mut t {
        v.retain(|(k, _)| !matches!(k.as_str(), "x" | "y" | "z" | "id"));
    }
    t
}

/// `storeData` for the shared `... <path> <type> <scale>` node.
fn store_data(x: &mut Ctx) -> CmdResult<Vec<Source>> {
    let result = sub(x, 1) == "result";
    let kind = sub(x, 2);
    let ty = x.lit(x.c.nodes.len() - 2);
    let scale = x.double("scale")?;
    let target = data::target(x, kind, "target")?;
    let path = match x.arg("path")? {
        Arg::NbtPath(p) => Arc::clone(p),
        _ => return Err(CmdError::key("command.unknown.argument")),
    };
    let cb: Callback = Some(Arc::new(move |g, ok, v| {
        let v = f64::from(if result { v } else { i32::from(ok) }) * scale;
        let tag = match ty {
            "int" => Tag::Int(v as i32),
            "float" => Tag::Float(v as f32),
            "short" => Tag::Short(v as i32 as i16),
            "long" => Tag::Long(v as i64),
            "double" => Tag::Double(v),
            _ => Tag::Byte(v as i32 as i8),
        };
        let _ = data::path_set_target(g, &target, &path, &tag);
    }));
    Ok(vec![chain_store(x.src, cb)])
}

/// `Level.getHeight(type, x, z)` for `Heightmap.Types` ordinals.
pub fn height(g: &Game, kind: u8, x: i32, z: i32) -> i32 {
    height_dim(g, rine_world::DimensionId::Overworld, kind, x, z)
}

pub fn height_dim(g: &Game, dim: rine_world::DimensionId, kind: u8, x: i32, z: i32) -> i32 {
    height_world_bounds(g.dim_world(dim), dim.min_y(), dim.max_y(), kind, x, z)
}

fn height_world_bounds(w: &crate::game::world::World, min_y: i32, max_y: i32, kind: u8, x: i32, z: i32) -> i32 {
    use rine_world::ChunkPos;
    let Some(slot) = w.chunks.get(&ChunkPos::new(x >> 4, z >> 4)) else { return min_y };
    let i = ((x & 15) + (z & 15) * 16) as usize;
    let ch = &slot.chunk;
    let v = match kind {
        0 | 1 => ch.world_surface[i],
        4 => ch.motion_blocking[i],
        5 => ch.motion_blocking_no_leaves[i],
        _ => {
            // OCEAN_FLOOR: highest motion-blocking block, fluids excluded
            let blocks = &rine_data::get().blocks;
            let mut y = (min_y + i32::from(ch.world_surface[i]) - 1).min(max_y);
            while y >= min_y {
                let sy = ((y - min_y) >> 4) as usize;
                let s = &ch.sections[sy];
                if s.blocks.is_none() && blocks.is_air(s.single) {
                    y = min_y + (sy as i32) * 16 - 1;
                    continue;
                }
                let st = ch.get(x & 15, y, z & 15);
                let f = blocks.state(st).flags;
                if f & flag::SOLID != 0 && f & (flag::WATER | flag::LAVA) == 0 {
                    break;
                }
                y -= 1;
            }
            return y + 1;
        }
    };
    min_y + i32::from(v)
}

fn biome_at_world(w: &crate::game::world::World, p: [i32; 3]) -> &'static str {
    use rine_world::ChunkPos;
    let Some(slot) = w.chunks.get(&ChunkPos::new(p[0] >> 4, p[2] >> 4)) else { return "" };
    let id = slot.chunk.biome_at(p[0] & 15, p[1], p[2] & 15);
    rine_data::get().registries.synced("minecraft:worldgen/biome").name(u32::from(id)).unwrap_or("")
}

#[inline]
fn id_eq(qualified: &str, name: &str) -> bool {
    if name.contains(':') {
        qualified == name
    } else {
        qualified.strip_prefix("minecraft:").unwrap_or(qualified) == name
    }
}

/// `BlockPredicate.test(BlockInWorld)` in Overworld.
pub fn block_test(g: &Game, pred: &BlockPredicate, pos: [i32; 3]) -> bool {
    block_test_dim(g, rine_world::DimensionId::Overworld, pred, pos)
}

/// `BlockPredicate.test(BlockInWorld)` in `dim`.
pub fn block_test_dim(g: &Game, dim: rine_world::DimensionId, pred: &BlockPredicate, pos: [i32; 3]) -> bool {
    block_test_in_world(g.dim_world(dim), Some(dim), &g.cs.datapack, pred, pos)
}

/// `BlockPredicate.test(BlockInWorld)` on `w` without coupling to `Game`.
pub fn block_test_in_world(
    w: &crate::game::world::World,
    dim: Option<rine_world::DimensionId>,
    dp: &crate::game::cmd::datapack_store::DatapackStore,
    pred: &BlockPredicate,
    pos: [i32; 3],
) -> bool {
    let blocks = &rine_data::get().blocks;
    let s = w.get_block(pos[0], pos[1], pos[2]);
    let name = blocks.block_of(s).name.as_str();
    let (ok, props, nbt) = match pred {
        BlockPredicate::Block { block, props, nbt } => (id_eq(block, name), props, nbt),
        BlockPredicate::Tag { tag, props, nbt } => (dp.tag_contains("minecraft:block", tag, name), props, nbt),
    };
    if !ok {
        return false;
    }
    if props.iter().any(|(k, v)| blocks.get_prop(s, k) != Some(v.as_str())) {
        return false;
    }
    match nbt {
        None => true,
        Some(t) => crate::game::cmd::block_entity_full_nbt(w, dim, pos).is_some_and(|be| data::compare_nbt(t, &be, true)),
    }
}

/// Vanilla `ExecuteCommand.createRelationOperations` (`owner`, `leasher`, `target`,
/// `attacker`, `vehicle`, `controller`, `origin`, `passengers`).
fn execute_on_relation(x: &mut Ctx, rel: &str) -> CmdResult<Vec<Source>> {
    use crate::game::entity::ai::sense::MobTarget;
    use crate::game::entity::Kind;

    let Some(eid) = x.src.entity else { return Ok(Vec::new()) };
    let resolve_mob_target = |g: &Game, t: MobTarget| -> Option<i32> {
        match t {
            MobTarget::Player(slot) => g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid),
            MobTarget::Mob(id) => g.entities.get(id).filter(|e| !e.removed).map(|e| e.eid),
        }
    };
    let entity_alive = |g: &Game, id: i32| -> bool {
        if g.by_eid.contains_key(&id) {
            return true;
        }
        g.entities.get(id).is_some_and(|e| !e.removed)
    };
    let find_by_uuid = |g: &Game, u: uuid::Uuid| -> Option<i32> {
        if let Some(p) = g.players.iter().flatten().find(|p| p.uuid == u) {
            return Some(p.eid);
        }
        g.entities.list.iter().find(|e| !e.removed && e.uuid == u).map(|e| e.eid)
    };

    let targets: Vec<i32> = match rel {
        "owner" => x
            .g
            .entities
            .get(eid)
            .filter(|e| !e.removed)
            .and_then(|e| match &e.kind {
                Kind::Mob(m) => m.owner_uuid.and_then(|u| find_by_uuid(x.g, u)),
                _ => None,
            })
            .into_iter()
            .collect(),
        "leasher" => {
            let leash_tag = x
                .g
                .ent_meta
                .get(&eid)
                .and_then(|m| m.extra.as_ref())
                .and_then(|t| t.get("leash").or_else(|| t.get("Leash")));
            let holder = leash_tag
                .and_then(crate::game::entity::ai::systems::riding::LeashManager::parse_leash_nbt)
                .and_then(|parsed| match parsed {
                    Ok(holder_uuid) => find_by_uuid(x.g, holder_uuid),
                    Err(fence_pos) => {
                        let dim = select::entity_dim(x.g, eid);
                        x.g.entities
                            .list
                            .iter()
                            .find(|e| {
                                !e.removed
                                    && e.dim == dim
                                    && e.info().name == "leash_knot"
                                    && e.pos[0].floor() as i32 == fence_pos.x
                                    && e.pos[1].floor() as i32 == fence_pos.y
                                    && e.pos[2].floor() as i32 == fence_pos.z
                            })
                            .map(|e| e.eid)
                    }
                });
            holder.into_iter().collect()
        }
        "target" => x
            .g
            .entities
            .get(eid)
            .filter(|e| !e.removed)
            .and_then(|e| match &e.kind {
                Kind::Mob(m) => m.target.and_then(|t| resolve_mob_target(x.g, t)),
                _ => None,
            })
            .into_iter()
            .collect(),
        "attacker" => {
            if let Some(&slot) = x.g.by_eid.get(&eid) {
                x.g.players
                    .get(slot)
                    .and_then(|o| o.as_ref())
                    .and_then(|p| p.last_hurt_by_eid)
                    .filter(|&id| entity_alive(x.g, id))
                    .into_iter()
                    .collect()
            } else {
                x.g.entities
                    .get(eid)
                    .filter(|e| !e.removed)
                    .and_then(|e| match &e.kind {
                        Kind::Mob(m) => m.last_hurt_by.and_then(|t| resolve_mob_target(x.g, t)),
                        _ => None,
                    })
                    .into_iter()
                    .collect()
            }
        }
        "vehicle" => {
            let from_ent = x
                .g
                .entities
                .get(eid)
                .filter(|e| !e.removed && e.vehicle_eid != 0 && entity_alive(x.g, e.vehicle_eid))
                .map(|e| e.vehicle_eid);
            let veh = from_ent.or_else(|| {
                x.g.entities
                    .passengers
                    .iter()
                    .find(|(&v, ps)| entity_alive(x.g, v) && ps.contains(&eid))
                    .map(|(&v, _)| v)
            });
            veh.into_iter().collect()
        }
        "controller" => {
            let first = x
                .g
                .entities
                .passengers
                .get(&eid)
                .and_then(|ps| ps.first().copied())
                .filter(|&p| entity_alive(x.g, p))
                .or_else(|| {
                    x.g.entities
                        .list
                        .iter()
                        .find(|e| !e.removed && e.vehicle_eid == eid)
                        .map(|e| e.eid)
                });
            first.into_iter().collect()
        }
        "origin" => {
            let meta_owner = || {
                x.g.ent_meta
                    .get(&eid)
                    .and_then(|m| m.extra.as_ref())
                    .and_then(|t| t.get_uuid("Owner").or_else(|| t.get_uuid("owner")))
                    .and_then(|u| find_by_uuid(x.g, u))
            };
            x.g.entities
                .get(eid)
                .filter(|e| !e.removed)
                .and_then(|e| match &e.kind {
                    Kind::Arrow { owner_eid, .. }
                    | Kind::Throwable { owner_eid, .. }
                    | Kind::HurtingProj { owner_eid, .. }
                    | Kind::SpecialProj { owner_eid, .. } => {
                        if *owner_eid != 0 && entity_alive(x.g, *owner_eid) {
                            Some(*owner_eid)
                        } else {
                            meta_owner()
                        }
                    }
                    Kind::AreaEffectCloud(c) => {
                        if c.owner_eid != 0 && entity_alive(x.g, c.owner_eid) {
                            Some(c.owner_eid)
                        } else {
                            meta_owner()
                        }
                    }
                    Kind::Tnt { .. } => meta_owner(),
                    Kind::Mob(m) if e.info().name == "vex" => {
                        m.owner_uuid.and_then(|u| find_by_uuid(x.g, u)).or_else(meta_owner)
                    }
                    _ => None,
                })
                .into_iter()
                .collect()
        }
        "passengers" => {
            let mut out: Vec<i32> = x
                .g
                .entities
                .passengers
                .get(&eid)
                .map(|ps| ps.iter().copied().filter(|&p| entity_alive(x.g, p)).collect())
                .unwrap_or_default();
            for e in &x.g.entities.list {
                if !e.removed && e.vehicle_eid == eid && !out.contains(&e.eid) {
                    out.push(e.eid);
                }
            }
            out
        }
        _ => Vec::new(),
    };
    Ok(targets.into_iter().map(|t| x.src.with_entity(x.g, t)).collect())
}
