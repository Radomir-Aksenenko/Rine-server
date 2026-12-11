//! Selector evaluation (vanilla `EntitySelector.findEntities` /
//! `findPlayers`) and text resolution (`ComponentUtils.updateForEntity`,
//! `MessageArgument.resolveComponent`).
//!
//! Volume- and distance-bounded selectors only scan the chunks they can
//! reach through the entity grid; type-restricted ones skip players or
//! entities entirely; `@p`/`@a` never touch the entity list.

use super::source::Source;
use crate::game::Game;
use rine_command::args::coords::SourcePose;
use rine_command::args::selector::{EntitySelector, Filter, MessageArg, ProfileArg, Sort};
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::{Content, Text};
use rine_world::ChunkPos;

/// Coordinates context of a source (anchor applied for `^`).
pub fn pose(g: &Game, src: &Source) -> SourcePose {
    // EntityAnchorArgument.Anchor.apply(source): source position, plus the
    // entity's eye height for EYES
    let anchor_pos = if src.anchor_eyes {
        match src.entity {
            Some(e) => [src.pos[0], src.pos[1] + eye_height(g, e), src.pos[2]],
            None => src.pos,
        }
    } else {
        src.pos
    };
    SourcePose { pos: src.pos, rot: src.rot, anchor_pos }
}

/// Collects distinct scoreboard tags present on entities/players for tab-completion.
pub fn all_entity_tags(g: &Game) -> Vec<String> {
    let mut out = Vec::new();
    for m in g.ent_meta.values() {
        for t in &m.tags {
            if !out.contains(t) {
                out.push(t.clone());
            }
        }
    }
    out
}

/// Dimension of a player or entity (defaults to Overworld if missing).
pub fn entity_dim(g: &Game, eid: i32) -> rine_world::DimensionId {
    if let Some(&slot) = g.by_eid.get(&eid) {
        if let Some(p) = g.players[slot].as_ref() {
            return p.dim;
        }
    }
    g.entities.get(eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim)
}

/// Feet position of a player or entity.
pub fn entity_pos(g: &Game, eid: i32) -> Option<[f64; 3]> {
    if let Some(&slot) = g.by_eid.get(&eid) {
        return g.players[slot].as_ref().map(|p| p.pos);
    }
    g.entities.get(eid).filter(|e| !e.removed).map(|e| e.pos)
}

/// (xRot, yRot) of a player or entity.
pub fn entity_rot(g: &Game, eid: i32) -> [f32; 2] {
    if let Some(&slot) = g.by_eid.get(&eid) {
        if let Some(p) = g.players[slot].as_ref() {
            return [p.pitch, p.yaw];
        }
    }
    g.entities.get(eid).map(|e| [e.rot[1], e.rot[0]]).unwrap_or([0.0, 0.0])
}

pub fn eye_height(g: &Game, eid: i32) -> f64 {
    if let Some(&slot) = g.by_eid.get(&eid) {
        let sneaking = g.players[slot].as_ref().is_some_and(|p| p.sneaking);
        return if sneaking { 1.27 } else { 1.62 };
    }
    g.entities.get(eid).map_or(0.0, |e| e.info().eye_height as f64)
}

/// (width, height) of the bounding box.
pub fn entity_size(g: &Game, eid: i32) -> (f64, f64) {
    if let Some(&slot) = g.by_eid.get(&eid) {
        let sneaking = g.players[slot].as_ref().is_some_and(|p| p.sneaking);
        return (0.6, if sneaking { 1.5 } else { 1.8 });
    }
    g.entities.get(eid).map_or((0.0, 0.0), |e| e.size())
}

fn is_alive(g: &Game, eid: i32) -> bool {
    if let Some(&slot) = g.by_eid.get(&eid) {
        return g.players[slot].as_ref().is_some_and(|p| !p.dead);
    }
    g.entities.get(eid).is_some_and(|e| {
        !e.removed
            && match &e.kind {
                crate::game::entity::Kind::Mob(m) => !m.dead && m.health > 0.0,
                _ => true,
            }
    })
}

/// `Entity.getScoreboardName()`: player name or entity UUID string.
pub fn scoreboard_name(g: &Game, eid: i32) -> String {
    if let Some(&slot) = g.by_eid.get(&eid) {
        return g.players[slot].as_ref().map(|p| p.name.clone()).unwrap_or_default();
    }
    g.entities.get(eid).map(|e| e.uuid.to_string()).unwrap_or_default()
}

pub fn entity_uuid(g: &Game, eid: i32) -> Option<uuid::Uuid> {
    if let Some(&slot) = g.by_eid.get(&eid) {
        return g.players[slot].as_ref().map(|p| p.uuid);
    }
    g.entities.get(eid).map(|e| e.uuid)
}

/// `Entity.getName().getString()` in English.
pub fn plain_name(g: &Game, eid: i32) -> String {
    if let Some(&slot) = g.by_eid.get(&eid) {
        return g.players[slot].as_ref().map(|p| p.name.clone()).unwrap_or_default();
    }
    rine_command::lang::plain(&super::feedback::entity_plain_name(g, eid))
}

fn wrap_degrees(v: f32) -> f32 {
    let mut f = v % 360.0;
    if f >= 180.0 {
        f -= 360.0;
    }
    if f < -180.0 {
        f += 360.0;
    }
    f
}

#[inline]
fn type_name_matches(ty: &str, id: &str) -> bool {
    if id.contains(':') {
        ty == id
    } else {
        ty.strip_prefix("minecraft:").is_some_and(|short| short == id)
    }
}

fn type_matches(g: &Game, eid: i32, id: &str) -> bool {
    let ty = super::feedback::entity_type_id(g, eid);
    if let Some(tag) = id.strip_prefix('#') {
        return g.cs.datapack.tag_contains("minecraft:entity_type", tag, ty);
    }
    type_name_matches(ty, id)
}

/// Entity type tag membership (`#minecraft:skeletons`).
pub fn entity_tag_contains(tag: &str, ty: &str) -> bool {
    let regs = &rine_data::get().registries;
    let tag = tag.strip_prefix("minecraft:").unwrap_or(tag);
    regs.tag_contains("minecraft:entity_type", tag, ty.strip_prefix("minecraft:").unwrap_or(ty))
}

#[inline]
fn with_scoreboard_name<R>(g: &Game, player: Option<&crate::game::player::Player>, eid: i32, f: impl FnOnce(&str) -> R) -> R {
    if let Some(p) = player {
        return f(&p.name);
    }
    if let Some(e) = g.entities.get(eid) {
        let mut buf = [0u8; 36];
        return f(e.uuid.hyphenated().encode_lower(&mut buf));
    }
    f("")
}

fn filter_ok(g: &Game, eid: i32, f: &Filter) -> bool {
    let player = g.by_eid.get(&eid).and_then(|&s| g.players[s].as_ref());
    match f {
        Filter::Name { name, negated } => {
            let eq = match player {
                Some(p) => p.name == *name,
                None => plain_name(g, eid) == *name,
            };
            eq != *negated
        }
        Filter::Type { id, negated } => type_matches(g, eid, id) != *negated,
        Filter::Tag { tag, negated } => {
            let tags = g.ent_meta.get(&eid).map(|m| m.tags.as_slice()).unwrap_or(&[]);
            let has = if tag.is_empty() { tags.is_empty() } else { tags.iter().any(|t| t == tag) };
            has != *negated
        }
        Filter::Team { team, negated } => {
            let has = with_scoreboard_name(g, player, eid, |sn| {
                let cur = super::commands::scoreboard::team_of(g, sn);
                if team.is_empty() {
                    cur.is_none()
                } else {
                    cur.as_deref() == Some(team.as_str())
                }
            });
            has != *negated
        }
        Filter::GameMode { mode, negated } => match player {
            Some(p) => (p.gamemode == *mode) != *negated,
            None => false,
        },
        Filter::Level(r) => match player {
            Some(_) => r.matches(super::commands::experience::level_of(g, eid)),
            None => false,
        },
        Filter::XRot(r) => rot_matches(r, entity_rot(g, eid)[0]),
        Filter::YRot(r) => rot_matches(r, entity_rot(g, eid)[1]),
        Filter::Scores(list) => with_scoreboard_name(g, player, eid, |sn| {
            list.iter().all(|(obj, r)| match super::commands::scoreboard::score(g, sn, obj) {
                Some(v) => r.matches(v),
                None => false,
            })
        }),
        Filter::Nbt { tag, negated } => {
            let data = super::commands::data::entity_nbt(g, eid);
            super::commands::data::compare_nbt(tag, &data, true) != *negated
        }
        Filter::Advancements(checks) => {
            let Some(p) = player else { return false };
            let reg = crate::advancements::registry();
            checks.iter().all(|(adv_id, check)| {
                if let Some(idx) = reg.by_id(adv_id) {
                    return match check {
                        rine_command::args::selector::AdvancementCheck::Done(expected) => p.advancements.is_done(idx) == *expected,
                        rine_command::args::selector::AdvancementCheck::Criteria(crits) => {
                            let Some(def) = reg.get(idx) else { return false };
                            crits.iter().all(|(cname, expected)| {
                                def.criteria_names
                                    .iter()
                                    .position(|n| n == cname)
                                    .is_some_and(|ci| p.advancements.has_criterion(idx, ci as u16) == *expected)
                            })
                        }
                    };
                }
                match check {
                    rine_command::args::selector::AdvancementCheck::Done(expected) => {
                        g.cs.datapack.is_custom_adv_done(p.uuid, adv_id) == Some(*expected)
                    }
                    rine_command::args::selector::AdvancementCheck::Criteria(crits) => {
                        if !g.cs.datapack.has_custom_advancement(adv_id) {
                            return false;
                        }
                        crits.iter().all(|(cname, expected)| {
                            g.cs.datapack.has_custom_criterion(p.uuid, adv_id, cname) == Some(*expected)
                        })
                    }
                }
            })
        }
        Filter::Predicate { id, negated } => {
            let norm = if id.contains(':') { std::borrow::Cow::Borrowed(id.as_str()) } else { std::borrow::Cow::Owned(format!("minecraft:{id}")) };
            let cond = g
                .cs
                .datapack
                .predicates
                .get(norm.as_ref())
                .or_else(|| g.cs.predicates.get(norm.as_ref()));
            let matched = cond.is_some_and(|cond| {
                let dim = entity_dim(g, eid);
                let pos = entity_pos(g, eid).unwrap_or([0.0; 3]);
                eval_predicate(g, dim, pos, Some(eid), cond)
            });
            matched != *negated
        }
    }
}

/// Converts a command SNBT `Tag` to `serde_json::Value` for inline `CompiledCondition::parse`.
pub fn tag_to_json(t: &Tag) -> serde_json::Value {
    match t {
        Tag::Byte(b) => serde_json::Value::Bool(*b != 0),
        Tag::Short(v) => serde_json::Value::from(*v),
        Tag::Int(v) => serde_json::Value::from(*v),
        Tag::Long(v) => serde_json::Value::from(*v),
        Tag::Float(v) => serde_json::Number::from_f64(f64::from(*v)).map_or(serde_json::Value::Null, serde_json::Value::Number),
        Tag::Double(v) => serde_json::Number::from_f64(*v).map_or(serde_json::Value::Null, serde_json::Value::Number),
        Tag::String(s) => serde_json::Value::String(s.clone()),
        Tag::List(l) => serde_json::Value::Array(l.iter().map(tag_to_json).collect()),
        Tag::ByteArray(a) => serde_json::Value::Array(a.iter().map(|&v| serde_json::Value::from(v)).collect()),
        Tag::IntArray(a) => serde_json::Value::Array(a.iter().map(|&v| serde_json::Value::from(v)).collect()),
        Tag::LongArray(a) => serde_json::Value::Array(a.iter().map(|&v| serde_json::Value::from(v)).collect()),
        Tag::Compound(c) => {
            let mut m = serde_json::Map::with_capacity(c.len());
            for (k, v) in c {
                m.insert(k.clone(), tag_to_json(v));
            }
            serde_json::Value::Object(m)
        }
    }
}

/// Evaluates a Vanilla 26.3 `LootItemCondition` against live `Game` state at `(dim, pos, entity)`,
/// including full `LootEvalCtx` (tool, block entity NBT, entity scores, custom name, player profile)
/// and recursive `reference` predicates loaded from datapacks.
pub fn eval_predicate(
    g: &Game,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    eid: Option<i32>,
    cond: &crate::components::loot_cond::CompiledCondition,
) -> bool {
    eval_predicate_depth(g, dim, pos, eid, cond, 0)
}

fn eval_predicate_depth(
    g: &Game,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    eid: Option<i32>,
    cond: &crate::components::loot_cond::CompiledCondition,
    depth: usize,
) -> bool {
    use crate::components::loot_cond::CompiledCondition;
    if depth >= 32 {
        return false;
    }
    match cond {
        CompiledCondition::AllOf(terms) => return terms.iter().all(|c| eval_predicate_depth(g, dim, pos, eid, c, depth + 1)),
        CompiledCondition::AnyOf(terms) => return terms.iter().any(|c| eval_predicate_depth(g, dim, pos, eid, c, depth + 1)),
        CompiledCondition::Inverted(inner) => return !eval_predicate_depth(g, dim, pos, eid, inner, depth + 1),
        _ => {}
    }
    let bp = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
    let w = g.dim_world(dim);
    let block_state = w.chunks.get(&rine_world::ChunkPos::of_block(bp[0], bp[2])).map(|s| s.chunk.get(bp[0] & 15, bp[1], bp[2] & 15));
    let biome_name: Option<&str> = w.chunks.get(&rine_world::ChunkPos::of_block(bp[0], bp[2])).and_then(|s| {
        let bid = s.chunk.biome_at(bp[0] & 15, bp[1], bp[2] & 15);
        rine_data::get().registries.synced("minecraft:worldgen/biome").name(u32::from(bid))
    });
    let block_entity_nbt = super::commands::data::block_entity_nbt_in(g, dim, bp);
    let mut entity_name: Option<String> = None;
    let mut entity_custom_name: Option<Tag> = None;
    let mut entity_on_fire = false;
    let mut entity_is_baby = false;
    let mut tool_tpl: Option<crate::components::ItemTemplate> = None;
    let mut player_prof_owned: Option<(String, [i32; 4])> = None;
    let mut score_pairs: Vec<(String, i32)> = Vec::new();
    if let Some(id) = eid {
        let holder = scoreboard_name(g, id);
        for obj in g.cs.scoreboard.objective_names() {
            if let Some(v) = super::commands::scoreboard::score(g, &holder, obj) {
                score_pairs.push((obj.to_string(), v));
            }
        }
        if let Some(&slot) = g.by_eid.get(&id) {
            if let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) {
                entity_name = Some("minecraft:player".to_string());
                entity_on_fire = p.fire_ticks > 0;
                let held = p.inv.hotbar(p.held);
                if !held.is_empty() {
                    tool_tpl = Some(crate::game::loot::stack_to_template(&held));
                }
                let b = p.uuid.as_u128();
                player_prof_owned = Some((p.name.clone(), [(b >> 96) as i32, (b >> 64) as i32, (b >> 32) as i32, b as i32]));
            }
        } else if let Some(e) = g.entities.get(id).filter(|e| !e.removed) {
            entity_name = rine_data::get().entities.list.get(e.ty as usize).map(|info| format!("minecraft:{}", info.name));
            if let Some(meta) = g.ent_meta.get(&id) {
                entity_on_fire = meta.fire > 0;
                entity_custom_name = meta.custom_name.as_ref().map(Text::to_nbt);
            }
            if let crate::game::entity::Kind::Mob(m) = &e.kind {
                entity_is_baby = m.baby_age < 0;
                if let Some(eq) = m.equip.as_deref() {
                    if !eq.slots[0].is_empty() {
                        tool_tpl = Some(crate::game::loot::stack_to_template(&eq.slots[0]));
                    }
                }
            }
        }
    }
    let score_refs: Vec<(&str, i32)> = score_pairs.iter().map(|(k, v)| (k.as_str(), *v)).collect();
    let player_profile = player_prof_owned.as_ref().map(|(n, u)| (n.as_str(), *u));
    let pred_lookup = |name: &str| {
        if let Some(c) = g.cs.datapack.predicates.get(name).or_else(|| g.cs.predicates.get(name)) {
            return Some(c);
        }
        if !name.contains(':') {
            let full = format!("minecraft:{name}");
            return g.cs.datapack.predicates.get(&full).or_else(|| g.cs.predicates.get(&full));
        }
        None
    };
    let storage_lookup = |id: &str| {
        if let Some(t) = g.cs.storage.get(id) {
            return Some(t.clone());
        }
        if !id.contains(':') {
            return g.cs.storage.get(&format!("minecraft:{id}")).cloned();
        }
        None
    };
    let ctx = crate::components::loot_cond::LootEvalCtx {
        tool: tool_tpl.as_ref(),
        block_state,
        block_entity_nbt: block_entity_nbt.as_ref(),
        time_of_day: g.day_time,
        is_raining: g.cs.world.weather.is_raining(),
        is_thundering: g.cs.world.weather.is_thundering(),
        biome: biome_name,
        dimension: Some(dim.key()),
        pos: Some(bp),
        entity_scores: &score_refs,
        entity_name: entity_name.as_deref(),
        entity_custom_name: entity_custom_name.as_ref(),
        entity_on_fire,
        entity_is_baby,
        player_profile,
        storage_lookup: Some(&storage_lookup),
        predicate_lookup: Some(&pred_lookup),
        ..Default::default()
    };
    let mut rng = g.cs.random.next_world_u32(g.world_seed, g.tick) as u64 ^ (bp[0] as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9) ^ (bp[2] as u64);
    cond.eval(&ctx, &mut rng)
}

fn aabb_of(sel: &EntitySelector, pos: [f64; 3]) -> Option<[f64; 6]> {
    if sel.dx.is_none() && sel.dy.is_none() && sel.dz.is_none() {
        return None;
    }
    let (dx, dy, dz) = (sel.dx.unwrap_or(0.0), sel.dy.unwrap_or(0.0), sel.dz.unwrap_or(0.0));
    Some([
        pos[0] + dx.min(0.0),
        pos[1] + dy.min(0.0),
        pos[2] + dz.min(0.0),
        pos[0] + dx.max(0.0) + 1.0,
        pos[1] + dy.max(0.0) + 1.0,
        pos[2] + dz.max(0.0) + 1.0,
    ])
}

/// Vanilla `EntitySelector.isWorldLimited()`: distance/volume/coord/proximity selectors restrict to source dimension.
fn is_world_limited(sel: &EntitySelector) -> bool {
    sel.x.is_some()
        || sel.y.is_some()
        || sel.z.is_some()
        || sel.dx.is_some()
        || sel.dy.is_some()
        || sel.dz.is_some()
        || sel.distance.is_some()
        || matches!(sel.sort, Sort::Nearest | Sort::Furthest)
}

fn matches(g: &Game, src_dim: rine_world::DimensionId, eid: i32, sel: &EntitySelector, pos: [f64; 3], aabb: Option<[f64; 6]>) -> bool {
    if sel.alive_only && !is_alive(g, eid) {
        return false;
    }
    if is_world_limited(sel) && entity_dim(g, eid) != src_dim {
        return false;
    }
    let Some(p) = entity_pos(g, eid) else { return false };
    if let Some(b) = aabb {
        let (w, h) = entity_size(g, eid);
        let e = [p[0] - w / 2.0, p[1], p[2] - w / 2.0, p[0] + w / 2.0, p[1] + h, p[2] + w / 2.0];
        if !(e[0] < b[3] && e[3] > b[0] && e[1] < b[4] && e[4] > b[1] && e[2] < b[5] && e[5] > b[2]) {
            return false;
        }
    }
    if let Some(r) = &sel.distance {
        let d2 = (p[0] - pos[0]).powi(2) + (p[1] - pos[1]).powi(2) + (p[2] - pos[2]).powi(2);
        if !r.matches_sqr(d2) {
            return false;
        }
    }
    sel.filters.iter().all(|f| filter_ok(g, eid, f))
}

fn check_permission(src: &Source, sel: &EntitySelector) -> CmdResult<()> {
    if sel.uses_selector && src.level < 2 {
        return Err(CmdError::key("argument.entity.selector.not_allowed"));
    }
    Ok(())
}

fn sel_pos(sel: &EntitySelector, src: &Source) -> [f64; 3] {
    [sel.x.unwrap_or(src.pos[0]), sel.y.unwrap_or(src.pos[1]), sel.z.unwrap_or(src.pos[2])]
}

fn sort_keyed_and_limit(
    v: Vec<i32>,
    sort: Sort,
    limit: usize,
    mut dist2: impl FnMut(i32) -> f64,
    mut next_rand: impl FnMut() -> u32,
) -> Vec<i32> {
    if limit == 0 || v.is_empty() {
        return Vec::new();
    }
    if v.len() > 1 {
        match sort {
            Sort::Arbitrary => {}
            Sort::Nearest | Sort::Furthest if limit == 1 => {
                let nearest = sort == Sort::Nearest;
                let mut best_eid = v[0];
                let mut best_d = dist2(best_eid);
                for &e in &v[1..] {
                    let d = dist2(e);
                    let better = if nearest { d.total_cmp(&best_d).is_lt() } else { d.total_cmp(&best_d).is_gt() };
                    if better {
                        best_d = d;
                        best_eid = e;
                    }
                }
                return vec![best_eid];
            }
            Sort::Nearest | Sort::Furthest => {
                let nearest = sort == Sort::Nearest;
                let mut keyed: Vec<(f64, i32)> = v.into_iter().map(|e| (dist2(e), e)).collect();
                keyed.sort_by(|a, b| if nearest { a.0.total_cmp(&b.0) } else { b.0.total_cmp(&a.0) });
                keyed.truncate(limit);
                return keyed.into_iter().map(|(_, e)| e).collect();
            }
            Sort::Random => {
                let mut out = v;
                // Fisher-Yates using the level/world RNG (no thread_local RNG).
                for i in (1..out.len()).rev() {
                    let j = (next_rand() as usize) % (i + 1);
                    out.swap(i, j);
                }
                out.truncate(limit);
                return out;
            }
        }
    }
    let mut out = v;
    out.truncate(limit);
    out
}

fn sort_and_limit(g: &Game, sel: &EntitySelector, pos: [f64; 3], v: Vec<i32>) -> Vec<i32> {
    let limit = sel.max_results.max(0) as usize;
    sort_keyed_and_limit(
        v,
        sel.sort,
        limit,
        |e| {
            let p = entity_pos(g, e).unwrap_or(pos);
            (p[0] - pos[0]).powi(2) + (p[1] - pos[1]).powi(2) + (p[2] - pos[2]).powi(2)
        },
        || g.cs.random.next_world_u32(g.world_seed, g.tick),
    )
}

/// Candidate entity ids (non-players) that can match a bounded selector.
fn entity_candidates(g: &Game, src_dim: rine_world::DimensionId, sel: &EntitySelector, pos: [f64; 3], aabb: Option<[f64; 6]>) -> Vec<i32> {
    let dim_limited = is_world_limited(sel);
    let reach = match (aabb, sel.distance.and_then(|d| d.max)) {
        (Some(b), _) => Some((
            (b[0] - 2.0).floor() as i32,
            (b[2] - 2.0).floor() as i32,
            (b[3] + 2.0).floor() as i32,
            (b[5] + 2.0).floor() as i32,
        )),
        (None, Some(m)) if m < 512.0 => {
            let r = m + 2.0;
            Some((
                (pos[0] - r).floor() as i32,
                (pos[2] - r).floor() as i32,
                (pos[0] + r).floor() as i32,
                (pos[2] + r).floor() as i32,
            ))
        }
        _ => None,
    };
    match reach {
        Some((x0, z0, x1, z1)) => {
            let mut v = Vec::new();
            for cx in (x0 >> 4)..=(x1 >> 4) {
                for cz in (z0 >> 4)..=(z1 >> 4) {
                    if let Some(list) = g.entities.grid.get(&ChunkPos::new(cx, cz)) {
                        for &eid in list {
                            if !dim_limited || g.entities.get(eid).is_some_and(|e| e.dim == src_dim) {
                                v.push(eid);
                            }
                        }
                    }
                }
            }
            // the grid is rebuilt periodically: include fresh spawns
            for &eid in &g.entities.fresh {
                if !dim_limited || g.entities.get(eid).is_some_and(|e| e.dim == src_dim) {
                    v.push(eid);
                }
            }
            v.sort_unstable();
            v.dedup();
            v
        }
        None => g
            .entities
            .list
            .iter()
            .filter(|e| !e.removed && (!dim_limited || e.dim == src_dim))
            .map(|e| e.eid)
            .collect(),
    }
}

/// `EntitySelector.findEntities` (entity ids, players included).
pub fn find_entities(g: &Game, src: &Source, sel: &EntitySelector) -> CmdResult<Vec<i32>> {
    check_permission(src, sel)?;
    if !sel.includes_entities {
        return Ok(find_players(g, src, sel)?.into_iter().filter_map(|s| g.players[s].as_ref().map(|p| p.eid)).collect());
    }
    if let Some(name) = &sel.player_name {
        return Ok(g.find_player(name).and_then(|s| g.players[s].as_ref()).map(|p| vec![p.eid]).unwrap_or_default());
    }
    if let Some(u) = sel.entity_uuid {
        let u = uuid::Uuid::from_u128(u);
        if let Some(p) = g.players.iter().flatten().find(|p| p.uuid == u) {
            return Ok(vec![p.eid]);
        }
        return Ok(g.entities.list.iter().find(|e| e.uuid == u && !e.removed).map(|e| vec![e.eid]).unwrap_or_default());
    }
    let src_dim = src.dim_id();
    let pos = sel_pos(sel, src);
    let aabb = aabb_of(sel, pos);
    if sel.current_entity {
        return Ok(match src.entity {
            Some(e) if matches(g, src_dim, e, sel, pos, aabb) => vec![e],
            _ => vec![],
        });
    }
    let limit = if sel.sort == Sort::Arbitrary { sel.max_results.max(0) as usize } else { usize::MAX };
    let mut out = Vec::new();
    let want_players = sel.type_id.as_deref().is_none_or(|t| t == "minecraft:player");
    let want_entities = sel.type_id.as_deref() != Some("minecraft:player");
    if want_players {
        for p in g.players.iter().flatten() {
            if out.len() >= limit {
                break;
            }
            if matches(g, src_dim, p.eid, sel, pos, aabb) {
                out.push(p.eid);
            }
        }
    }
    if want_entities {
        for e in entity_candidates(g, src_dim, sel, pos, aabb) {
            if out.len() >= limit {
                break;
            }
            if matches(g, src_dim, e, sel, pos, aabb) {
                out.push(e);
            }
        }
    }
    Ok(sort_and_limit(g, sel, pos, out))
}

/// `EntitySelector.findPlayers` (player slots).
pub fn find_players(g: &Game, src: &Source, sel: &EntitySelector) -> CmdResult<Vec<usize>> {
    check_permission(src, sel)?;
    if let Some(name) = &sel.player_name {
        return Ok(g.find_player(name).into_iter().collect());
    }
    if let Some(u) = sel.entity_uuid {
        let u = uuid::Uuid::from_u128(u);
        return Ok(g.players.iter().flatten().find(|p| p.uuid == u).map(|p| vec![p.slot]).unwrap_or_default());
    }
    let src_dim = src.dim_id();
    let pos = sel_pos(sel, src);
    let aabb = aabb_of(sel, pos);
    if sel.current_entity {
        return Ok(match src.entity.and_then(|e| g.by_eid.get(&e).copied()) {
            Some(slot) if g.players[slot].as_ref().is_some_and(|p| matches(g, src_dim, p.eid, sel, pos, aabb)) => vec![slot],
            _ => vec![],
        });
    }
    let limit = if sel.sort == Sort::Arbitrary { sel.max_results.max(0) as usize } else { usize::MAX };
    let mut eids = Vec::new();
    for p in g.players.iter().flatten() {
        if eids.len() >= limit {
            break;
        }
        if matches(g, src_dim, p.eid, sel, pos, aabb) {
            eids.push(p.eid);
        }
    }
    let eids = sort_and_limit(g, sel, pos, eids);
    Ok(eids.into_iter().filter_map(|e| g.by_eid.get(&e).copied()).collect())
}

/// `EntitySelector.findSingleEntity`.
pub fn find_single_entity(g: &Game, src: &Source, sel: &EntitySelector) -> CmdResult<i32> {
    let v = find_entities(g, src, sel)?;
    match v.len() {
        0 => Err(CmdError::key("argument.entity.notfound.entity")),
        1 => Ok(v[0]),
        _ => Err(CmdError::key("argument.entity.toomany")),
    }
}

/// `EntitySelector.findSinglePlayer`.
pub fn find_single_player(g: &Game, src: &Source, sel: &EntitySelector) -> CmdResult<usize> {
    let v = find_players(g, src, sel)?;
    match v.len() {
        0 => Err(CmdError::key("argument.entity.notfound.player")),
        1 => Ok(v[0]),
        _ => Err(CmdError::key("argument.player.toomany")),
    }
}

/// `GameProfileArgument`: online players by selector, or a name (online
/// player, else the user cache).
pub fn resolve_profiles(g: &Game, src: &Source, arg: &ProfileArg) -> CmdResult<Vec<(String, uuid::Uuid)>> {
    match arg {
        ProfileArg::Selector(sel) => {
            if sel.includes_entities {
                return Err(CmdError::key("argument.player.entities"));
            }
            let v: Vec<_> = find_players(g, src, sel)?
                .into_iter()
                .filter_map(|s| g.players[s].as_ref().map(|p| (p.name.clone(), p.uuid)))
                .collect();
            if v.is_empty() {
                return Err(CmdError::key("argument.entity.notfound.player"));
            }
            Ok(v)
        }
        ProfileArg::Name(name) => {
            if let Some(p) = g.find_player(name).and_then(|s| g.players[s].as_ref()) {
                return Ok(vec![(p.name.clone(), p.uuid)]);
            }
            match super::commands::players::cached_profile(g, name) {
                Some(p) => Ok(vec![p]),
                None => Err(CmdError::key("argument.player.unknown")),
            }
        }
    }
}

/// `ComponentUtils.formatList(entities, Entity::getDisplayName)`.
pub fn join_names(g: &Game, eids: &[i32], sep: Option<Text>) -> Text {
    match eids.len() {
        0 => Text::empty(),
        1 => super::feedback::display_name(g, eids[0]),
        _ => {
            let sep = sep.unwrap_or_else(|| Text::plain(", ").color("gray"));
            let mut t = Text::empty();
            for (i, e) in eids.iter().enumerate() {
                if i > 0 {
                    t = t.push(sep.clone());
                }
                t = t.push(super::feedback::display_name(g, *e));
            }
            t
        }
    }
}

/// `MessageArgument.resolveComponent`.
pub fn resolve_message(g: &Game, src: &Source, m: &MessageArg) -> CmdResult<Text> {
    if m.parts.is_empty() || src.level < 2 {
        return Ok(Text::plain(m.text.clone()));
    }
    let mut out = Text::plain(m.text[..m.parts[0].0].to_string());
    let mut cursor = m.parts[0].0;
    for (start, end, sel) in &m.parts {
        let ents = find_entities(g, src, sel)?;
        let names = join_names(g, &ents, None);
        if *start > cursor {
            out = out.push(Text::plain(m.text[cursor..*start].to_string()));
        }
        out = out.push(names);
        cursor = *end;
    }
    if cursor < m.text.len() {
        out = out.push(Text::plain(m.text[cursor..].to_string()));
    }
    Ok(out)
}

/// Decode an NBT text component (string, list, or compound).
pub fn text_from_tag(t: &Tag) -> Text {
    match t {
        Tag::String(s) => Text::plain(s.clone()),
        // heterogeneous-list wrapper {"": value}
        Tag::Compound(f) if f.len() == 1 && f[0].0.is_empty() => text_from_tag(&f[0].1),
        Tag::List(items) => {
            let mut it = items.iter();
            let Some(first) = it.next() else { return Text::empty() };
            let mut base = text_from_tag(first);
            for e in it {
                base.extra.push(text_from_tag(e));
            }
            base
        }
        Tag::Compound(_) => {
            let gs = |k: &str| match t.get(k) {
                Some(Tag::String(s)) => Some(s.clone()),
                _ => None,
            };
            let gb = |k: &str| match t.get(k) {
                Some(Tag::Byte(b)) => Some(*b != 0),
                _ => None,
            };
            let mut out = Text::empty();
            if let Some(s) = gs("text") {
                out.text = s;
            } else if let Some(k) = gs("translate") {
                let with = match t.get("with") {
                    Some(Tag::List(l)) => l.iter().map(text_from_tag).collect(),
                    _ => Vec::new(),
                };
                out.content = Content::Translate { key: k.into(), fallback: gs("fallback"), with };
            } else if let Some(k) = gs("keybind") {
                out.content = Content::Keybind(k);
            } else {
                // selector / score / nbt / object: kept raw until resolved
                const STYLE: &[&str] = &[
                    "color", "bold", "italic", "underlined", "strikethrough", "obfuscated", "font", "insertion", "shadow_color",
                    "click_event", "hover_event", "extra", "type",
                ];
                if let Tag::Compound(fields) = t {
                    let raw: Vec<(String, Tag)> = fields.iter().filter(|(k, _)| !STYLE.contains(&k.as_str())).cloned().collect();
                    if !raw.is_empty() {
                        out.content = Content::Raw(raw);
                    }
                }
            }
            out.color = gs("color").map(Into::into);
            out.bold = gb("bold");
            out.italic = gb("italic");
            out.underlined = gb("underlined");
            out.strikethrough = gb("strikethrough");
            out.obfuscated = gb("obfuscated");
            out.font = gs("font");
            out.insertion = gs("insertion");
            out.shadow_color = match t.get("shadow_color") {
                Some(Tag::Int(v)) => Some(*v),
                Some(Tag::List(items)) if items.len() == 4 => {
                    let ch = |idx: usize| -> Option<u32> {
                        let f = match &items[idx] {
                            Tag::Float(v) => f64::from(*v),
                            Tag::Double(v) => *v,
                            Tag::Int(v) => f64::from(*v),
                            Tag::Byte(v) => f64::from(*v),
                            _ => return None,
                        };
                        Some((f.clamp(0.0, 1.0) * 255.0).floor() as u32 & 0xFF)
                    };
                    if let (Some(r), Some(g), Some(b), Some(a)) = (ch(0), ch(1), ch(2), ch(3)) {
                        Some(((a << 24) | (r << 16) | (g << 8) | b) as i32)
                    } else {
                        None
                    }
                }
                _ => None,
            };
            out.click = t.get("click_event").cloned().map(Box::new);
            out.hover = t.get("hover_event").cloned().map(Box::new);
            if let Some(Tag::List(l)) = t.get("extra") {
                out.extra = l.iter().map(text_from_tag).collect();
            }
            out
        }
        Tag::Byte(v) => Text::plain(v.to_string()),
        Tag::Short(v) => Text::plain(v.to_string()),
        Tag::Int(v) => Text::plain(v.to_string()),
        Tag::Long(v) => Text::plain(v.to_string()),
        Tag::Float(v) => Text::plain(rine_command::error::java_float(*v)),
        Tag::Double(v) => Text::plain(rine_command::error::java_double(*v)),
        _ => Text::empty(),
    }
}

const DEPTH_LIMIT: u32 = 100;

/// `ComponentUtils.updateForEntity` with the source's entity.
pub fn resolve_component(g: &Game, src: &Source, t: &Tag) -> CmdResult<Text> {
    resolve_text(g, src, &text_from_tag(t), src.entity, 0)
}

pub fn resolve_text(g: &Game, src: &Source, t: &Text, entity: Option<i32>, depth: u32) -> CmdResult<Text> {
    if depth > DEPTH_LIMIT {
        return Ok(Text::plain("..."));
    }
    let mut base = match &t.content {
        Content::Raw(fields) => resolve_raw(g, src, fields, entity, depth + 1)?,
        Content::Translate { key, fallback, with } => {
            let mut w = Vec::with_capacity(with.len());
            for a in with {
                w.push(resolve_text(g, src, a, entity, depth + 1)?);
            }
            Text { content: Content::Translate { key: key.clone(), fallback: fallback.clone(), with: w }, ..Text::empty() }
        }
        Content::Text => Text::plain(t.text.clone()),
        Content::Keybind(k) => Text { content: Content::Keybind(k.clone()), ..Text::empty() },
    };
    for e in &t.extra {
        base.extra.push(resolve_text(g, src, e, entity, depth + 1)?);
    }
    // style: component's own style wins over the resolved content's
    let mut style = t.clone();
    style.extra.clear();
    if let Some(h) = &t.hover {
        match h.get("action") {
            Some(Tag::String(act)) if act == "show_text" => {
                if let Some(v) = h.get("value") {
                    let r = resolve_text(g, src, &text_from_tag(v), entity, depth + 1)?;
                    style.hover = Some(Box::new(rine_protocol::text::hover_text(&r)));
                }
            }
            Some(Tag::String(act)) if act == "show_entity" => {
                if let Some(name_tag) = h.get("name") {
                    let r = resolve_text(g, src, &text_from_tag(name_tag), entity, depth + 1)?;
                    let mut updated = (**h).clone();
                    updated.put("name", r.to_nbt());
                    style.hover = Some(Box::new(updated));
                }
            }
            _ => {}
        }
    }
    let content = std::mem::take(&mut base.content);
    let text = std::mem::take(&mut base.text);
    let extra = std::mem::take(&mut base.extra);
    Ok(Text { content, text, extra, ..style }.with_style_from(&base))
}

fn resolve_raw(g: &Game, src: &Source, fields: &[(String, Tag)], entity: Option<i32>, depth: u32) -> CmdResult<Text> {
    let get = |k: &str| fields.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    if let Some(Tag::String(sel)) = get("selector") {
        let parsed = rine_command::args::selector::parse_selector(&mut rine_command::Reader::new(sel), true)?;
        let ents = find_entities(g, src, &parsed)?;
        let sep = match get("separator") {
            Some(s) => Some(resolve_text(g, src, &text_from_tag(s), entity, depth)?),
            None => None,
        };
        return Ok(join_names(g, &ents, sep));
    }
    if let Some(score) = get("score") {
        let name = match score.get("name") {
            Some(Tag::String(s)) => s.clone(),
            _ => return Ok(Text::empty()),
        };
        let obj = match score.get("objective") {
            Some(Tag::String(s)) => s.clone(),
            _ => return Ok(Text::empty()),
        };
        let holder = if name == "*" {
            match entity {
                Some(e) => scoreboard_name(g, e),
                None => return Ok(Text::empty()),
            }
        } else if name.starts_with('@') {
            let parsed = rine_command::args::selector::parse_selector(&mut rine_command::Reader::new(&name), true)?;
            let ents = find_entities(g, src, &parsed)?;
            if ents.len() != 1 {
                return Err(CmdError::key("argument.entity.toomany"));
            }
            scoreboard_name(g, ents[0])
        } else {
            name
        };
        return Ok(super::commands::scoreboard::format_score(g, &holder, &obj));
    }
    if get("nbt").is_some() {
        return super::commands::data::resolve_nbt_component(g, src, fields, entity, depth);
    }
    // `ObjectContents.resolve`: resolve `player` profile from online players / user cache
    // and resolve optional `fallback` component recursively.
    if get("object").is_some() || get("player").is_some() || get("sprite").is_some() {
        let mut out_fields: Vec<(String, Tag)> = Vec::with_capacity(fields.len());
        for (k, v) in fields {
            if k == "player" {
                out_fields.push((k.clone(), resolve_player_profile_tag(g, v)));
            } else if k == "fallback" {
                let resolved_fb = resolve_text(g, src, &text_from_tag(v), entity, depth)?;
                out_fields.push((k.clone(), resolved_fb.to_nbt()));
            } else {
                out_fields.push((k.clone(), v.clone()));
            }
        }
        return Ok(Text { content: Content::Raw(out_fields), ..Text::empty() });
    }
    // unknown content: pass through unchanged
    Ok(Text { content: Content::Raw(fields.to_vec()), ..Text::empty() })
}

/// Resolves a `ResolvableProfile` NBT tag (string name or `{name, id, properties}`)
/// against online players and the server profile cache (`PlayerSprite` / `ObjectContents`).
fn resolve_player_profile_tag(g: &Game, tag: &Tag) -> Tag {
    let uuid_ints = |u: uuid::Uuid| -> Tag {
        let b = u.as_u128();
        Tag::IntArray(vec![(b >> 96) as i32, (b >> 64) as i32, (b >> 32) as i32, b as i32])
    };
    let lookup_name = match tag {
        Tag::String(s) => Some(s.as_str()),
        Tag::Compound(_) => match tag.get("name") {
            Some(Tag::String(s)) => Some(s.as_str()),
            _ => None,
        },
        _ => None,
    };
    let lookup_uuid = match tag {
        Tag::Compound(_) => match tag.get("id") {
            Some(Tag::IntArray(a)) if a.len() == 4 => {
                let u = ((a[0] as u32 as u128) << 96)
                    | ((a[1] as u32 as u128) << 64)
                    | ((a[2] as u32 as u128) << 32)
                    | (a[3] as u32 as u128);
                Some(uuid::Uuid::from_u128(u))
            }
            _ => None,
        },
        _ => None,
    };
    // 1. Check online players (have full UUID + skin properties)
    let online = lookup_name
        .and_then(|n| g.find_player(n).and_then(|s| g.players[s].as_ref()))
        .or_else(|| lookup_uuid.and_then(|u| g.players.iter().flatten().find(|p| p.uuid == u)));
    if let Some(p) = online {
        let mut comp = Tag::compound()
            .with("name", Tag::String(p.name.clone()))
            .with("id", uuid_ints(p.uuid));
        if !p.props.is_empty() {
            let props: Vec<Tag> = p
                .props
                .iter()
                .map(|(name, value, signature)| {
                    let mut c = Tag::compound()
                        .with("name", Tag::String(name.clone()))
                        .with("value", Tag::String(value.clone()));
                    if let Some(sig) = signature {
                        c = c.with("signature", Tag::String(sig.clone()));
                    }
                    c
                })
                .collect();
            comp = comp.with("properties", Tag::List(props));
        }
        return comp;
    }
    // 2. Check cached offline profiles (`usercache.json`)
    if let Some(name) = lookup_name {
        if let Some((resolved_name, uuid)) = super::commands::players::cached_profile(g, name) {
            let mut comp = match tag {
                Tag::Compound(_) => tag.clone(),
                _ => Tag::compound(),
            };
            comp.put("name", Tag::String(resolved_name));
            comp.put("id", uuid_ints(uuid));
            return comp;
        }
    }
    tag.clone()
}

/// `EntitySelectorParser.createRotationPredicate` (bounds pre-wrapped).
fn rot_matches(r: &rine_command::args::misc::FloatRange, rot: f32) -> bool {
    let (min, max) = (r.min.unwrap_or(0.0) as f32, r.max.unwrap_or(359.0) as f32);
    let rot = wrap_degrees(rot);
    if min > max {
        rot >= min || rot <= max
    } else {
        rot >= min && rot <= max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_name_matches_with_and_without_namespace() {
        assert!(type_name_matches("minecraft:zombie", "zombie"));
        assert!(type_name_matches("minecraft:zombie", "minecraft:zombie"));
        assert!(!type_name_matches("minecraft:zombie", "skeleton"));
        assert!(!type_name_matches("minecraft:zombie", "minecraft:zombie_villager"));
        assert!(!type_name_matches("custom:mob", "mob"));
        assert!(type_name_matches("custom:mob", "custom:mob"));
    }

    #[test]
    fn sort_keyed_limit_one_matches_sort() {
        let ids = vec![10, 20, 30, 40, 50];
        let dist = |e: i32| match e {
            10 => 9.0,
            20 => 4.0,
            30 => 16.0,
            40 => 4.0,
            _ => 25.0,
        };
        let mut rng_state = 1u32;
        let mut rng = || {
            rng_state = rng_state.wrapping_mul(1664525).wrapping_add(1013904223);
            rng_state
        };
        assert_eq!(sort_keyed_and_limit(ids.clone(), Sort::Nearest, 1, dist, &mut rng), vec![20]);
        assert_eq!(sort_keyed_and_limit(ids.clone(), Sort::Nearest, 3, dist, &mut rng), vec![20, 40, 10]);
        assert_eq!(sort_keyed_and_limit(ids.clone(), Sort::Furthest, 1, dist, &mut rng), vec![50]);
        assert_eq!(sort_keyed_and_limit(ids.clone(), Sort::Arbitrary, 0, dist, &mut rng), Vec::<i32>::new());
        assert_eq!(sort_keyed_and_limit(ids.clone(), Sort::Arbitrary, 2, dist, &mut rng), vec![10, 20]);
        let rand_res = sort_keyed_and_limit(ids, Sort::Random, 3, dist, &mut rng);
        assert_eq!(rand_res.len(), 3);
    }

    #[test]
    fn recursive_reference_predicates_and_datapack_advancements_in_selectors() {
        use crate::components::loot_cond::CompiledCondition;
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

        // Custom datapack advancement check via DatapackStore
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
