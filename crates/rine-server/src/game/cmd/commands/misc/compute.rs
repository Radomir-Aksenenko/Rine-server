//! /compute (`ComputeCommand`): evaluates inline and datapack-defined
//! `ContextFloatProvider` and `ContextIntProvider` with `default`, `block`,
//! and `entity` loot contexts.

use crate::game::cmd::{lit, select, Commands, Ctx};
use crate::game::Game;
use rine_command::args::misc::IdOrInline;
use rine_command::args::{nbt_path, Arg};
use rine_command::error::java_float;
use rine_command::{CmdError, CmdResult, Reader};
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_world::DimensionId;

pub fn register(c: &mut Commands) {
    c.exec("compute default float provider", |x| exec_float(x, ContextKind::Default));
    c.exec("compute default float provider scale", |x| exec_float(x, ContextKind::Default));
    c.exec("compute default integer provider", |x| exec_int(x, ContextKind::Default));
    c.exec("compute block computePos float provider", |x| exec_float(x, ContextKind::Block));
    c.exec("compute block computePos float provider scale", |x| exec_float(x, ContextKind::Block));
    c.exec("compute block computePos integer provider", |x| exec_int(x, ContextKind::Block));
    c.exec("compute entity computeTarget float provider", |x| exec_float(x, ContextKind::Entity));
    c.exec("compute entity computeTarget float provider scale", |x| exec_float(x, ContextKind::Entity));
    c.exec("compute entity computeTarget integer provider", |x| exec_int(x, ContextKind::Entity));
}

#[derive(Clone, Copy)]
enum ContextKind {
    Default,
    Block,
    Entity,
}

struct ComputeCtx {
    entity: Option<i32>,
    block: Option<(DimensionId, [i32; 3], u16, Option<Tag>)>,
    rng: u64,
}

impl ComputeCtx {
    fn from_cmd(x: &mut Ctx, kind: ContextKind) -> CmdResult<Self> {
        let (entity, block) = match kind {
            ContextKind::Default => (x.src.entity, None),
            ContextKind::Block => {
                let pos = x.block_pos("computePos")?;
                let dim = x.src.dim_id();
                let w = x.g.world_by_key(x.src.dim).unwrap_or_else(|| x.g.dim_world(dim));
                let state = w.get_block(pos[0], pos[1], pos[2]);
                let be = crate::game::cmd::block_entity_full_nbt(w, DimensionId::from_key(x.src.dim), pos);
                (x.src.entity, Some((dim, pos, state, be)))
            }
            ContextKind::Entity => (Some(x.entity("computeTarget")?), None),
        };
        let seed = x.g.cs.random.next_world_u32(x.g.world_seed, x.g.tick) as u64;
        Ok(Self { entity, block, rng: seed ^ 0x9E37_79B9_7F4A_7C15 })
    }

    fn next_f64(&mut self) -> f64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    fn context_enchantment_level(&self, g: &Game, tag: &Tag) -> i32 {
        if let Some(lvl) = tag.get("level").and_then(num_of) {
            return (lvl.floor() as i32).max(0);
        }
        let max_ench_on_stack = |s: &crate::stack::Stack| -> Option<i32> {
            let c = crate::components::ids();
            let comp = s.component_nbt(c.enchantments).or_else(|| s.component_nbt(c.stored_enchantments))?;
            let Tag::Compound(entries) = comp else { return None };
            entries.iter().filter_map(|(_, v)| num_of(v).map(|n| n as i32)).max()
        };
        if let Some((_, _, _, Some(be))) = &self.block {
            if let Some(lvl) = be.get("level").and_then(num_of) {
                return (lvl.floor() as i32).max(0);
            }
            if let Some(Tag::Compound(enchs)) = be
                .get("Book")
                .and_then(|b| b.get("components"))
                .and_then(|c| c.get("minecraft:stored_enchantments").or_else(|| c.get("minecraft:enchantments")))
            {
                if let Some(lvl) = enchs.iter().filter_map(|(_, v)| num_of(v).map(|n| n as i32)).max() {
                    return lvl.max(1);
                }
            }
        }
        if let Some(eid) = self.entity {
            if let Some(&slot) = g.by_eid.get(&eid) {
                if let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) {
                    if let Some(lvl) = max_ench_on_stack(&p.inv.hotbar(p.held)) {
                        return lvl.max(1);
                    }
                }
            } else if let Some(ent) = g.entities.get(eid).filter(|e| !e.removed) {
                if let crate::game::entity::Kind::Mob(m) = &ent.kind {
                    if let Some(eq) = m.equip.as_deref() {
                        if let Some(lvl) = max_ench_on_stack(&eq.slots[0]) {
                            return lvl.max(1);
                        }
                    }
                }
            }
        }
        1
    }
}

fn entity_alive(g: &Game, eid: i32) -> bool {
    if let Some(&slot) = g.by_eid.get(&eid) {
        return g.players.get(slot).and_then(|o| o.as_ref()).is_some();
    }
    g.entities.get(eid).is_some_and(|e| !e.removed)
}

fn attacker_of(g: &Game, eid: i32) -> Option<i32> {
    if let Some(&slot) = g.by_eid.get(&eid) {
        return g
            .players
            .get(slot)
            .and_then(|o| o.as_ref())
            .and_then(|p| p.last_hurt_by_eid)
            .filter(|&id| entity_alive(g, id));
    }
    let ent = g.entities.get(eid).filter(|e| !e.removed)?;
    let crate::game::entity::Kind::Mob(m) = &ent.kind else { return None };
    match m.last_hurt_by? {
        crate::game::entity::ai::sense::MobTarget::Player(slot) => {
            g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid)
        }
        crate::game::entity::ai::sense::MobTarget::Mob(id) => entity_alive(g, id).then_some(id),
    }
}

fn resolve_context_target(g: &Game, c: &ComputeCtx, target: &str) -> Option<i32> {
    match target {
        "this" => c.entity,
        "attacker" | "direct_attacker" => c.entity.and_then(|e| attacker_of(g, e)),
        "attacking_player" => c
            .entity
            .and_then(|e| attacker_of(g, e))
            .filter(|att| g.by_eid.contains_key(att)),
        _ => None,
    }
}

/// Evaluates Vanilla 26.3 `LevelBasedValue` (`constant`, `linear`, `clamped`, `fraction`,
/// `levels_squared`, `exponent`, `lookup`) at `level`.
fn eval_level_based_value(tag: &Tag, level: i32, depth: usize) -> Result<f64, String> {
    if depth >= 32 {
        return Err("LevelBasedValue nesting too deep".into());
    }
    if let Some(v) = num_of(tag) {
        return Ok(v);
    }
    let Tag::Compound(_) = tag else {
        return Err("Invalid LevelBasedValue".into());
    };
    let ty = tag
        .get("type")
        .and_then(|t| t.as_str())
        .map(|s| s.strip_prefix("minecraft:").unwrap_or(s))
        .unwrap_or("linear");
    match ty {
        "constant" => Ok(tag.get("value").and_then(num_of).unwrap_or(0.0)),
        "linear" => {
            let base = tag.get("base").and_then(num_of).unwrap_or(0.0);
            let per_lvl = tag.get("per_level_above_first").and_then(num_of).unwrap_or(0.0);
            Ok(base + per_lvl * ((level - 1) as f64))
        }
        "clamped" => {
            let inner = tag.get("value").ok_or_else(|| "Missing clamped value".to_string())?;
            let v = eval_level_based_value(inner, level, depth + 1)?;
            let lo = tag.get("min").and_then(num_of).unwrap_or(f64::NEG_INFINITY);
            let hi = tag.get("max").and_then(num_of).unwrap_or(f64::INFINITY);
            Ok(v.clamp(lo, hi))
        }
        "fraction" => {
            let num_t = tag.get("numerator").ok_or_else(|| "Missing fraction numerator".to_string())?;
            let den_t = tag.get("denominator").ok_or_else(|| "Missing fraction denominator".to_string())?;
            let den = eval_level_based_value(den_t, level, depth + 1)?;
            if den == 0.0 {
                Ok(0.0)
            } else {
                Ok(eval_level_based_value(num_t, level, depth + 1)? / den)
            }
        }
        "levels_squared" => {
            let added = tag.get("added").and_then(num_of).unwrap_or(0.0);
            Ok(((level as f64) * (level as f64)) + added)
        }
        "exponent" => {
            let base_t = tag.get("base").ok_or_else(|| "Missing exponent base".to_string())?;
            let pow_t = tag.get("power").ok_or_else(|| "Missing exponent power".to_string())?;
            let base = eval_level_based_value(base_t, level, depth + 1)?;
            let pow = eval_level_based_value(pow_t, level, depth + 1)?;
            Ok(base.powf(pow))
        }
        "lookup" => {
            let Tag::List(values) = tag.get("values").ok_or_else(|| "Missing lookup values".to_string())? else {
                return Err("'values' must be a list".into());
            };
            if level >= 1 && (level as usize) <= values.len() {
                Ok(values[(level - 1) as usize].as_double().or_else(|| num_of(&values[(level - 1) as usize])).unwrap_or(0.0))
            } else if let Some(fb) = tag.get("fallback") {
                eval_level_based_value(fb, level, depth + 1)
            } else {
                Ok(0.0)
            }
        }
        other => Err(format!("Unsupported LevelBasedValue '{other}'")),
    }
}

fn num_of(t: &Tag) -> Option<f64> {
    match t {
        Tag::Byte(v) => Some(*v as f64),
        Tag::Short(v) => Some(*v as f64),
        Tag::Int(v) => Some(*v as f64),
        Tag::Long(v) => Some(*v as f64),
        Tag::Float(v) => Some(*v as f64),
        Tag::Double(v) => Some(*v),
        _ => None,
    }
}

fn eval_provider(g: &Game, c: &mut ComputeCtx, tag: &Tag, int_mode: bool, depth: usize) -> Result<f64, String> {
    if depth >= 32 {
        return Err("Provider nesting too deep".into());
    }
    if let Some(v) = num_of(tag) {
        return Ok(if int_mode { v.floor() } else { v });
    }
    let Tag::Compound(_) = tag else {
        return Err("Not a valid number provider".into());
    };
    let ty = match tag.get("type") {
        Some(Tag::String(s)) => s.strip_prefix("minecraft:").unwrap_or(s.as_str()),
        _ => return Err("Missing provider type".into()),
    };
    match ty {
        "constant" => {
            let v = tag.get("value").and_then(num_of).ok_or_else(|| "Missing constant value".to_string())?;
            Ok(if int_mode { v.floor() } else { v })
        }
        "uniform" => {
            let min_tag = tag.get("min").or_else(|| tag.get("min_inclusive")).ok_or_else(|| "Missing uniform min".to_string())?;
            let (max_tag, is_exclusive) = if let Some(t) = tag.get("max").or_else(|| tag.get("max_inclusive")) {
                (t, false)
            } else if let Some(t) = tag.get("max_exclusive") {
                (t, true)
            } else {
                return Err("Missing uniform max".to_string());
            };
            let lo = eval_provider(g, c, min_tag, int_mode, depth + 1)?;
            let hi = eval_provider(g, c, max_tag, int_mode, depth + 1)?;
            if int_mode {
                let lo_i = lo.floor() as i64;
                let raw_hi = hi.floor() as i64;
                let hi_i = if is_exclusive { raw_hi - 1 } else { raw_hi };
                if is_exclusive && lo_i > hi_i {
                    return Err(format!("Uniform min {lo_i} exceeds max_exclusive - 1 ({hi_i})"));
                }
                if hi_i <= lo_i {
                    Ok(lo_i as f64)
                } else {
                    let span = (hi_i - lo_i + 1) as f64;
                    Ok((lo_i + (c.next_f64() * span).floor() as i64) as f64)
                }
            } else if hi <= lo {
                Ok(lo)
            } else {
                Ok(lo + c.next_f64() * (hi - lo))
            }
        }
        "binomial" => {
            let n = tag.get("n").map(|t| eval_provider(g, c, t, true, depth + 1)).transpose()?.unwrap_or(0.0) as i32;
            let p = tag.get("p").map(|t| eval_provider(g, c, t, false, depth + 1)).transpose()?.unwrap_or(0.0);
            let mut acc = 0i32;
            for _ in 0..n.clamp(0, 100_000) {
                if c.next_f64() < p {
                    acc += 1;
                }
            }
            Ok(acc as f64)
        }
        "score" => {
            let obj = match tag.get("score") {
                Some(Tag::String(s)) => s.as_str(),
                _ => return Err("Missing score objective".into()),
            };
            let scale = tag.get("scale").and_then(num_of).unwrap_or(1.0);
            let holder = match tag.get("target") {
                Some(Tag::String(s)) => match s.as_str() {
                    "this" | "attacker" | "direct_attacker" | "attacking_player" => {
                        resolve_context_target(g, c, s.as_str()).map(|e| select::scoreboard_name(g, e))
                    }
                    fixed => Some(fixed.to_string()),
                },
                Some(Tag::Compound(f)) => {
                    let target_ty = f.iter().find(|(k, _)| k == "type").and_then(|(_, v)| v.as_str()).unwrap_or("");
                    match target_ty.strip_prefix("minecraft:").unwrap_or(target_ty) {
                        "fixed" => f.iter().find(|(k, _)| k == "name").and_then(|(_, v)| v.as_str()).map(str::to_string),
                        "context" => {
                            let ctx_target = f
                                .iter()
                                .find(|(k, _)| k == "target")
                                .and_then(|(_, v)| v.as_str())
                                .unwrap_or("this");
                            resolve_context_target(g, c, ctx_target).map(|e| select::scoreboard_name(g, e))
                        }
                        _ => resolve_context_target(g, c, "this").map(|e| select::scoreboard_name(g, e)),
                    }
                }
                _ => resolve_context_target(g, c, "this").map(|e| select::scoreboard_name(g, e)),
            };
            let val = holder
                .and_then(|h| crate::game::cmd::commands::scoreboard::score(g, &h, obj))
                .unwrap_or(0) as f64;
            let scaled = val * scale;
            Ok(if int_mode { scaled.round() } else { scaled })
        }
        "storage" => {
            let raw_id = match tag.get("storage") {
                Some(Tag::String(s)) => s.as_str(),
                _ => return Err("Missing storage id".into()),
            };
            let path_str = match tag.get("path") {
                Some(Tag::String(s)) => s.as_str(),
                _ => return Err("Missing storage path".into()),
            };
            let id = if raw_id.contains(':') { raw_id.to_string() } else { format!("minecraft:{raw_id}") };
            let root = g.cs.storage.get(&id).cloned().unwrap_or_else(Tag::compound);
            let path = nbt_path::parse(&mut Reader::new(path_str)).map_err(|_| "Invalid NBT path".to_string())?;
            let found = path.get(&root).unwrap_or_default();
            let v = found.first().and_then(num_of).unwrap_or(0.0);
            Ok(if int_mode { v.floor() } else { v })
        }
        "enchantment_level" => {
            let amt = tag.get("amount").ok_or_else(|| "Missing amount".to_string())?;
            let lvl = c.context_enchantment_level(g, tag);
            let v = eval_level_based_value(amt, lvl, depth + 1)?;
            Ok(if int_mode { v.floor() } else { v })
        }
        "block_entity" => {
            let path_str = match tag.get("path") {
                Some(Tag::String(s)) => s.as_str(),
                _ => return Err("Missing block_entity path".into()),
            };
            let root = c
                .block
                .as_ref()
                .and_then(|(_, _, _, be)| be.clone())
                .unwrap_or_else(Tag::compound);
            let path = nbt_path::parse(&mut Reader::new(path_str)).map_err(|_| "Invalid NBT path".to_string())?;
            let found = path.get(&root).unwrap_or_default();
            let v = found.first().and_then(num_of).unwrap_or(0.0);
            Ok(if int_mode { v.floor() } else { v })
        }
        "block_state" => {
            let prop = match tag.get("property") {
                Some(Tag::String(s)) => s.as_str(),
                _ => return Err("Missing block_state property".into()),
            };
            let v = c
                .block
                .as_ref()
                .and_then(|(_, _, st, _)| rine_data::get().blocks.get_prop(*st, prop))
                .and_then(|val| val.parse::<f64>().ok())
                .unwrap_or(0.0);
            Ok(if int_mode { v.floor() } else { v })
        }
        "sum" => {
            let Tag::List(items) = tag.get("summands").ok_or_else(|| "Missing summands".to_string())? else {
                return Err("'summands' must be a list".into());
            };
            let mut acc = 0.0;
            for it in items {
                acc += eval_provider(g, c, it, int_mode, depth + 1)?;
            }
            Ok(acc)
        }
        "clamped" => {
            let src = tag.get("source").ok_or_else(|| "Missing clamped source".to_string())?;
            let v = eval_provider(g, c, src, int_mode, depth + 1)?;
            let lo = tag.get("min_inclusive").or_else(|| tag.get("min")).and_then(num_of).unwrap_or(f64::NEG_INFINITY);
            let hi = tag.get("max_inclusive").or_else(|| tag.get("max")).and_then(num_of).unwrap_or(f64::INFINITY);
            Ok(v.clamp(lo, hi))
        }
        "clamped_normal" => {
            let mean = tag.get("mean").and_then(num_of).unwrap_or(0.0);
            let dev = tag.get("deviation").and_then(num_of).unwrap_or(1.0);
            let lo = tag.get("min").or_else(|| tag.get("min_inclusive")).and_then(num_of).unwrap_or(f64::NEG_INFINITY);
            let hi = tag.get("max").or_else(|| tag.get("max_inclusive")).and_then(num_of).unwrap_or(f64::INFINITY);
            // Box-Muller normal sample
            let u1 = c.next_f64().max(1e-12);
            let u2 = c.next_f64();
            let z = (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos();
            let v = (mean + z * dev).clamp(lo, hi);
            Ok(if int_mode { v.round() } else { v })
        }
        "trapezoid" => {
            let lo = tag.get("min").and_then(num_of).unwrap_or(0.0);
            let hi = tag.get("max").and_then(num_of).unwrap_or(1.0);
            let plateau = tag.get("plateau").and_then(num_of).unwrap_or(0.0);
            let range = (hi - lo).max(0.0);
            let slope = (range - plateau).max(0.0);
            let v = lo + c.next_f64() * (range - slope * 0.5) + c.next_f64() * (slope * 0.5);
            Ok(v.clamp(lo, hi))
        }
        "biased_to_bottom" => {
            let lo = tag.get("min_inclusive").and_then(num_of).unwrap_or(0.0) as i64;
            let hi = tag.get("max_inclusive").and_then(num_of).unwrap_or(0.0) as i64;
            if hi <= lo {
                Ok(lo as f64)
            } else {
                let first = (c.next_f64() * ((hi - lo + 1) as f64)).floor() as i64;
                let second = (c.next_f64() * ((first + 1) as f64)).floor() as i64;
                Ok((lo + second) as f64)
            }
        }
        "weighted_list" => {
            let Tag::List(dist) = tag.get("distribution").ok_or_else(|| "Missing distribution".to_string())? else {
                return Err("'distribution' must be a list".into());
            };
            let mut total_w = 0i64;
            for e in dist {
                total_w += e.get("weight").and_then(num_of).unwrap_or(1.0).max(0.0) as i64;
            }
            if total_w <= 0 {
                return Ok(0.0);
            }
            let mut pick = (c.next_f64() * (total_w as f64)).floor() as i64;
            for e in dist {
                let w = e.get("weight").and_then(num_of).unwrap_or(1.0).max(0.0) as i64;
                if pick < w {
                    if let Some(data) = e.get("data") {
                        return eval_provider(g, c, data, int_mode, depth + 1);
                    }
                    return Ok(0.0);
                }
                pick -= w;
            }
            Ok(0.0)
        }
        other => Err(format!("Unsupported number provider '{other}'")),
    }
}

fn resolve_provider_arg(x: &Ctx, int_mode: bool) -> CmdResult<(Option<String>, Tag)> {
    match x.arg("provider")? {
        Arg::IdOrInline(IdOrInline::Inline(t)) => Ok((None, t.clone())),
        Arg::IdOrInline(IdOrInline::Id(id)) => {
            // Bare numbers parse as Id (`minecraft:5` / `minecraft:1.5`) in `ResourceOrIdArgument`:
            // if not found in datapack registry, check if the short part is a numeric literal.
            if let Some(tag) = x.g.cs.datapack.provider(id, int_mode) {
                return Ok((Some(id.clone()), tag.clone()));
            }
            let short = id.strip_prefix("minecraft:").unwrap_or(id);
            if int_mode {
                if let Ok(v) = short.parse::<i32>() {
                    return Ok((None, Tag::Int(v)));
                }
            } else if let Ok(v) = short.parse::<f64>() {
                return Ok((None, Tag::Double(v)));
            }
            let reg = if int_mode { "minecraft:context_int_provider" } else { "minecraft:context_float_provider" };
            Err(CmdError::tr("argument.resource_or_id.no_such_element", vec![lit(id), lit(reg)]))
        }
        _ => Err(CmdError::key("command.failed")),
    }
}

fn invalid_err(name: Option<&str>, msg: String) -> CmdError {
    match name {
        Some(id) => CmdError::tr("command.compute.result.named.invalid", vec![lit(id), Text::plain(msg)]),
        None => CmdError::tr("command.compute.result.unnamed.invalid", vec![Text::plain(msg)]),
    }
}

/// Evaluates a `ContextFloatProvider` or `ContextIntProvider` (`default`, `block`, or `entity`)
/// for `/data modify ... compute` (`FloatTag` or `IntTag`), matching Vanilla `getFloat`/`getInt` 0 fallback.
pub fn eval_compute_tag(x: &mut Ctx, ctx_kind: &str, int_mode: bool) -> CmdResult<Tag> {
    let kind = match ctx_kind {
        "block" => ContextKind::Block,
        "entity" => ContextKind::Entity,
        _ => ContextKind::Default,
    };
    let mut ctx = ComputeCtx::from_cmd(x, kind)?;
    let (_name, tag) = resolve_provider_arg(x, int_mode)?;
    match eval_provider(x.g, &mut ctx, &tag, int_mode, 0) {
        Ok(val) if int_mode => {
            let f = val.floor();
            if f.is_finite() && f >= i32::MIN as f64 && f <= i32::MAX as f64 {
                Ok(Tag::Int(f as i32))
            } else {
                Ok(Tag::Int(0))
            }
        }
        Ok(val) => {
            let f = val as f32;
            Ok(Tag::Float(if f.is_finite() { f } else { 0.0 }))
        }
        Err(_) => Ok(if int_mode { Tag::Int(0) } else { Tag::Float(0.0) }),
    }
}

fn exec_float(x: &mut Ctx, kind: ContextKind) -> CmdResult<i32> {
    let mut ctx = ComputeCtx::from_cmd(x, kind)?;
    let (name, tag) = resolve_provider_arg(x, false)?;
    let scale = if x.has("scale") { x.float("scale")? } else { 1.0 };
    let val = eval_provider(x.g, &mut ctx, &tag, false, 0).map_err(|e| invalid_err(name.as_deref(), e))?;
    let original = val as f32;
    if !original.is_finite() {
        return Err(invalid_err(name.as_deref(), java_float(original)));
    }
    let result = (original * scale).floor() as i32;
    if result as f32 == original {
        match name {
            Some(id) => x.success(Text::tr("command.compute.result.named.exact", vec![lit(&id), Text::plain(result.to_string())]), false),
            None => x.success(Text::tr("command.compute.result.unnamed.exact", vec![Text::plain(result.to_string())]), false),
        }
    } else {
        match name {
            Some(id) => x.success(
                Text::tr(
                    "command.compute.result.named.rounded",
                    vec![lit(&id), Text::plain(java_float(original)), Text::plain(result.to_string())],
                ),
                false,
            ),
            None => x.success(
                Text::tr(
                    "command.compute.result.unnamed.rounded",
                    vec![Text::plain(java_float(original)), Text::plain(result.to_string())],
                ),
                false,
            ),
        }
    }
    Ok(result)
}

fn exec_int(x: &mut Ctx, kind: ContextKind) -> CmdResult<i32> {
    let mut ctx = ComputeCtx::from_cmd(x, kind)?;
    let (name, tag) = resolve_provider_arg(x, true)?;
    let val = eval_provider(x.g, &mut ctx, &tag, true, 0).map_err(|e| invalid_err(name.as_deref(), e))?;
    if !val.is_finite() {
        return Err(invalid_err(name.as_deref(), java_float(val as f32)));
    }
    let result = val.floor() as i32;
    match name {
        Some(id) => x.success(Text::tr("command.compute.result.named.exact", vec![lit(&id), Text::plain(result.to_string())]), false),
        None => x.success(Text::tr("command.compute.result.unnamed.exact", vec![Text::plain(result.to_string())]), false),
    }
    Ok(result)
}
