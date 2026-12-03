//! Compiles the bundled `worldgen/material_rule` and `material_condition` JSON (overworld surface rules)
//! into arenas of `Rule` and `Cond` nodes. Density functions and noises are built through the shared
//! `density::build::Builder`, so they are the same instances as the router and aquifer.

use std::collections::HashMap;

use serde_json::Value;

use crate::density::build::{bundled, Builder};
use crate::overworld::blocks::{Blk, Interner};
use crate::random::Positional;

pub type RuleResult<T> = Result<T, String>;

/// `VerticalAnchor` resolved against the overworld `WorldGenerationContext`.
pub fn resolve_anchor(anchor: &Value, min_gen_y: i32, gen_depth: i32) -> RuleResult<i32> {
    if let Some(v) = anchor.get("absolute") {
        return Ok(v.as_i64().ok_or("absolute")? as i32);
    }
    if let Some(v) = anchor.get("above_bottom") {
        return Ok(min_gen_y + v.as_i64().ok_or("above_bottom")? as i32);
    }
    if let Some(v) = anchor.get("below_top") {
        return Ok(gen_depth - 1 + min_gen_y - v.as_i64().ok_or("below_top")? as i32);
    }
    Err(format!("unknown vertical anchor {anchor}"))
}

#[derive(Clone, Debug)]
pub struct BiomeSet {
    mask: u128,
    extra: Vec<u16>,
}

impl BiomeSet {
    fn from_ids(ids: Vec<u16>) -> Self {
        let mut mask = 0u128;
        let mut extra = Vec::new();
        for id in ids {
            if id < 128 {
                mask |= 1u128 << id;
            } else {
                extra.push(id);
            }
        }
        Self { mask, extra }
    }

    #[inline]
    pub fn contains(&self, id: u16) -> bool {
        if id < 128 {
            (self.mask & (1u128 << id)) != 0
        } else {
            self.extra.contains(&id)
        }
    }

    #[inline]
    pub fn mask(&self) -> u128 {
        self.mask
    }

    #[inline]
    pub fn is_empty_extra(&self) -> bool {
        self.extra.is_empty()
    }
}

#[derive(Clone, Debug)]
pub enum Cond {
    Biome(BiomeSet),
    NoiseThreshold { noise: usize, min: f64, max: f64, is_3d: bool },
    VerticalGradient { rng: Positional, true_at: i32, false_at: i32 },
    YAbove { anchor: i32, multiplier: i32, add_stone_depth: bool },
    Water { offset: i32, multiplier: i32, add_stone_depth: bool },
    Temperature,
    Steep,
    Hole,
    AbovePreliminary,
    StoneDepth { offset: i32, add_surface_depth: bool, secondary_range: i32, ceiling: bool },
    Not(u32),
}

#[derive(Clone, Copy, Debug)]
pub struct OreFastCheck {
    pub outer: u32,
    pub outer_min: f32,
    pub outer_max: f32,
    pub inner: u32,
    pub inner_min: f32,
    pub inner_max: f32,
    pub pos_val: f32,
    pub neg_val: f32,
    pub toggle_coarse: Option<(u32, bool)>,
}

#[derive(Clone, Copy, Debug)]
pub struct OreVein {
    pub ore: Blk,
    pub raw_ore: Blk,
    pub filler: Blk,
    pub raw_ore_chance: f32,
    pub density: u32,
    pub richness: u32,
    pub filler_gap: u32,
    pub rng: Positional,
    pub y_min: i32,
    pub y_max: i32,
    pub slot: u8,
    pub fast_check: Option<OreFastCheck>,
}

fn detect_toggle_coarse(nodes: &[crate::density::tree::Node], inner: u32, inner_min: f32, inner_max: f32) -> Option<(u32, bool)> {
    use crate::density::tree::{Node, UnaryOp};
    if inner_min != 0.0 || inner_max < 1000.0 {
        return None;
    }
    let peel = |mut n: u32| -> u32 {
        while let Node::Passthrough(x) = nodes[n as usize] {
            n = x;
        }
        n
    };
    let is_interp_4x8 = |mut n: u32| -> bool {
        loop {
            match nodes[n as usize] {
                Node::Passthrough(x) | Node::Cache { input: x, .. } => n = x,
                Node::Interpolated(ref info) => return info.cell_xz == 4 && info.cell_y == 8,
                _ => return false,
            }
        }
    };
    let is_nonpos_taper = |n: u32| -> bool {
        let Node::AddC(mul_id, bias) = nodes[peel(n) as usize] else {
            return false;
        };
        let Node::MulC(clamp_id, factor) = nodes[peel(mul_id) as usize] else {
            return false;
        };
        let Node::Clamp(_, _, cmax) = nodes[peel(clamp_id) as usize] else {
            return false;
        };
        cmax.is_finite() && factor.is_finite() && bias.is_finite() && (cmax * factor + bias) <= 1e-5
    };
    let Node::Add(l, r) = nodes[peel(inner) as usize] else {
        return None;
    };
    let toggle_side = if is_nonpos_taper(r) {
        l
    } else if is_nonpos_taper(l) {
        r
    } else {
        return None;
    };
    let Node::AddC(t_node, off) = nodes[peel(toggle_side) as usize] else {
        return None;
    };
    if off > -0.39 {
        return None;
    }
    let pt = peel(t_node);
    if let Node::Unary(UnaryOp::Negate, raw_t) = nodes[pt as usize] {
        is_interp_4x8(raw_t).then_some((raw_t, false))
    } else {
        is_interp_4x8(t_node).then_some((t_node, true))
    }
}

fn detect_ore_fast_check(nodes: &[crate::density::tree::Node], id: u32) -> Option<OreFastCheck> {
    use crate::density::tree::{Axis, Node, Tiling};
    let peel = |mut n: u32| -> u32 {
        while let Node::Passthrough(inner) = nodes[n as usize] {
            n = inner;
        }
        n
    };
    let const_of = |n: u32| match nodes[peel(n) as usize] {
        Node::Const(c) | Node::Opaque(c) => Some(c),
        _ => None,
    };
    let Node::RangeChoice { input: top_in, in_range: mid, out_range: top_out, .. } = nodes[peel(id) as usize] else {
        return None;
    };
    if !matches!(nodes[peel(top_in) as usize], Node::Gradient { axis: Axis::Y, tiling: Tiling::ClampToEdge, .. }) {
        return None;
    }
    let neg_val = const_of(top_out)?;
    if neg_val > 0.0 {
        return None;
    }
    let Node::RangeChoice {
        input: outer,
        min: outer_min,
        max: outer_max,
        in_range: bot,
        out_range: mid_out,
    } = nodes[peel(mid) as usize]
    else {
        return None;
    };
    if const_of(mid_out)? != neg_val {
        return None;
    }
    let Node::RangeChoice {
        input: inner,
        min: inner_min,
        max: inner_max,
        in_range: bot_in,
        out_range: bot_out,
    } = nodes[peel(bot) as usize]
    else {
        return None;
    };
    if const_of(bot_out)? != neg_val {
        return None;
    }
    let pos_val = const_of(bot_in)?;
    if pos_val <= 0.0 {
        return None;
    }
    let toggle_coarse = detect_toggle_coarse(nodes, inner, inner_min, inner_max);
    Some(OreFastCheck {
        outer,
        outer_min,
        outer_max,
        inner,
        inner_min,
        inner_max,
        pos_val,
        neg_val,
        toggle_coarse,
    })
}

fn ore_y_bounds(nodes: &[crate::density::tree::Node], id: u32) -> (i32, i32) {
    use crate::density::tree::{Axis, Node, Tiling};
    let peel = |mut n: u32| -> u32 {
        while let Node::Passthrough(inner) = nodes[n as usize] {
            n = inner;
        }
        n
    };
    let top = peel(id);
    if let Node::RangeChoice { input, min, max, out_range, .. } = nodes[top as usize] {
        let out_node = &nodes[peel(out_range) as usize];
        let out_nonpos = matches!(out_node, Node::Const(c) | Node::Opaque(c) if *c <= 0.0);
        if out_nonpos && min.fract() == 0.0 && max.fract() == 0.0 && min >= -1e7 && max <= 1e7 {
            if let Node::Gradient {
                axis: Axis::Y,
                tiling: Tiling::ClampToEdge,
                from_coord,
                min_coord,
                max_coord,
                from_value,
                factor,
                ..
            } = nodes[peel(input) as usize]
            {
                if factor == 1.0
                    && from_value == from_coord as f32
                    && min >= min_coord as f32
                    && max <= max_coord as f32
                {
                    return (min as i32, max as i32);
                }
            }
        }
    }
    (i32::MIN, i32::MAX)
}

#[derive(Clone, Debug)]
pub enum Rule {
    Block(Blk),
    Bandlands,
    Sequence(Vec<u32>),
    Condition { cond: u32, then: u32 },
    OreVein(OreVein),
}

#[derive(Clone, Copy, Debug)]
pub struct RuleMeta {
    pub y_min: i32,
    pub y_max: i32,
    pub biome_mask: u128,
    pub has_biome_req: bool,
    pub needs_above_prelim: bool,
    pub needs_stone_below: bool,
    pub needs_stone_state: bool,
    pub ore_slot: Option<u8>,
    pub uncond_below: Option<(i32, Blk)>,
}

fn cond_needs_stone(conds: &[Cond], cid: u32) -> (bool, bool) {
    match &conds[cid as usize] {
        Cond::StoneDepth { ceiling, .. } => (*ceiling, true),
        Cond::Water { .. } | Cond::YAbove { add_stone_depth: true, .. } => (false, true),
        Cond::Not(inner) => cond_needs_stone(conds, *inner),
        _ => (false, false),
    }
}

pub fn compute_rule_meta(rules: &[Rule], conds: &[Cond]) -> Vec<RuleMeta> {
    fn compute(
        rules: &[Rule],
        conds: &[Cond],
        id: u32,
        memo: &mut [Option<RuleMeta>],
    ) -> RuleMeta {
        if let Some(m) = memo[id as usize] {
            return m;
        }
        let m = match &rules[id as usize] {
            Rule::Block(_) | Rule::Bandlands => RuleMeta {
                y_min: i32::MIN,
                y_max: i32::MAX,
                biome_mask: 0,
                has_biome_req: false,
                needs_above_prelim: false,
                needs_stone_below: false,
                needs_stone_state: false,
                ore_slot: None,
                uncond_below: None,
            },
            Rule::OreVein(v) => RuleMeta {
                y_min: v.y_min,
                y_max: v.y_max.saturating_sub(1),
                biome_mask: 0,
                has_biome_req: false,
                needs_above_prelim: false,
                needs_stone_below: false,
                needs_stone_state: false,
                ore_slot: Some(v.slot),
                uncond_below: None,
            },
            Rule::Condition { cond, then } => {
                let mut t = compute(rules, conds, *then, memo);
                let mut c_ymin = i32::MIN;
                let mut c_ymax = i32::MAX;
                let mut c_has_biome = false;
                let mut c_mask = 0u128;
                let mut c_prelim = false;
                let mut c_uncond: Option<i32> = None;
                let (c_ceil, c_stone_state) = cond_needs_stone(conds, *cond);
                match &conds[*cond as usize] {
                    Cond::Biome(set) if set.is_empty_extra() => {
                        c_has_biome = true;
                        c_mask = set.mask();
                    }
                    Cond::VerticalGradient { true_at, false_at, .. } if *true_at < *false_at => {
                        c_ymax = false_at.saturating_sub(1);
                        c_uncond = Some(*true_at);
                    }
                    Cond::YAbove { anchor, multiplier: 0, add_stone_depth: false } => {
                        c_ymin = *anchor;
                    }
                    Cond::Not(inner) => {
                        match conds[*inner as usize] {
                            Cond::YAbove { anchor, multiplier: 0, add_stone_depth: false } => {
                                c_ymax = anchor.saturating_sub(1);
                            }
                            Cond::VerticalGradient { true_at, false_at, .. } if true_at < false_at => {
                                c_ymin = true_at.saturating_add(1);
                            }
                            _ => {}
                        }
                    }
                    Cond::AbovePreliminary => c_prelim = true,
                    _ => {}
                }
                t.y_min = t.y_min.max(c_ymin);
                t.y_max = t.y_max.min(c_ymax);
                match (c_has_biome, t.has_biome_req) {
                    (true, true) => {
                        t.biome_mask &= c_mask;
                    }
                    (true, false) => {
                        t.has_biome_req = true;
                        t.biome_mask = c_mask;
                    }
                    (false, _) => {}
                }
                t.needs_above_prelim |= c_prelim;
                t.needs_stone_below |= c_ceil;
                t.needs_stone_state |= c_stone_state;
                t.uncond_below = match (c_uncond, &rules[*then as usize]) {
                    (Some(ty), Rule::Block(b)) => Some((ty, *b)),
                    _ => None,
                };
                t
            }
            Rule::Sequence(kids) => {
                if kids.is_empty() {
                    RuleMeta {
                        y_min: 1,
                        y_max: 0,
                        biome_mask: 0,
                        has_biome_req: true,
                        needs_above_prelim: false,
                        needs_stone_below: false,
                        needs_stone_state: false,
                        ore_slot: None,
                        uncond_below: None,
                    }
                } else {
                    let mut y_min = i32::MAX;
                    let mut y_max = i32::MIN;
                    let mut has_biome_req = true;
                    let mut biome_mask = 0u128;
                    let mut needs_above_prelim = true;
                    let mut needs_stone_below = false;
                    let mut needs_stone_state = false;
                    let mut ore_slot: Option<u8> = None;
                    let mut first_slot_set = false;
                    for &k in kids {
                        let km = compute(rules, conds, k, memo);
                        y_min = y_min.min(km.y_min);
                        y_max = y_max.max(km.y_max);
                        has_biome_req &= km.has_biome_req;
                        biome_mask |= km.biome_mask;
                        needs_above_prelim &= km.needs_above_prelim;
                        needs_stone_below |= km.needs_stone_below;
                        needs_stone_state |= km.needs_stone_state;
                        if !first_slot_set {
                            ore_slot = km.ore_slot;
                            first_slot_set = true;
                        } else if ore_slot != km.ore_slot {
                            ore_slot = None;
                        }
                    }
                    let uncond_below = if kids.len() == 1 {
                        compute(rules, conds, kids[0], memo).uncond_below
                    } else {
                        None
                    };
                    RuleMeta {
                        y_min,
                        y_max,
                        biome_mask,
                        has_biome_req,
                        needs_above_prelim,
                        needs_stone_below,
                        needs_stone_state,
                        ore_slot,
                        uncond_below,
                    }
                }
            }
        };
        memo[id as usize] = Some(m);
        m
    }
    let mut memo = vec![None; rules.len()];
    for i in 0..rules.len() {
        compute(rules, conds, i as u32, &mut memo);
    }
    memo.into_iter().map(|m| m.expect("computed")).collect()
}

pub struct RuleCompiler<'a, 'b> {
    pub builder: &'a mut Builder<'b>,
    pub interner: &'a mut Interner,
    pub biomes: &'a [String],
    pub root_random: Positional,
    pub min_gen_y: i32,
    pub gen_depth: i32,
    pub rules: Vec<Rule>,
    pub conds: Vec<Cond>,
    named_rules: HashMap<String, u32>,
    named_conds: HashMap<String, u32>,
    ore_count: u8,
}

fn strip(name: &str) -> RuleResult<&str> {
    name.strip_prefix("minecraft:")
        .ok_or_else(|| format!("expected a minecraft: id, got {name}"))
}

impl<'a, 'b> RuleCompiler<'a, 'b> {
    pub fn new(
        builder: &'a mut Builder<'b>,
        interner: &'a mut Interner,
        biomes: &'a [String],
        root_random: Positional,
        min_gen_y: i32,
        gen_depth: i32,
    ) -> Self {
        RuleCompiler {
            builder,
            interner,
            biomes,
            root_random,
            min_gen_y,
            gen_depth,
            rules: Vec::new(),
            conds: Vec::new(),
            named_rules: HashMap::new(),
            named_conds: HashMap::new(),
            ore_count: 0,
        }
    }

    /// `randomState.getOrCreateRandomFactory(name)` = `random.fromHashOf(name).forkPositional()`.
    pub fn factory(&self, name: &str) -> Positional {
        let mut rng = self.root_random.from_hash_of(name);
        rng.fork_positional()
    }

    fn biome_index(&self, name: &str) -> Option<u16> {
        let norm = crate::datapack::normalize_id(name);
        self.biomes.iter().position(|b| b == &norm).map(|i| i as u16)
    }

    fn push_rule(&mut self, rule: Rule) -> u32 {
        self.rules.push(rule);
        (self.rules.len() - 1) as u32
    }

    fn push_cond(&mut self, cond: Cond) -> u32 {
        self.conds.push(cond);
        (self.conds.len() - 1) as u32
    }

    /// A `MaterialRule` value: an inline object or a `<ns>:<path>` reference to a rule file.
    pub fn rule(&mut self, v: &Value) -> RuleResult<u32> {
        if let Some(name) = v.as_str() {
            let key = crate::datapack::normalize_id(name);
            if let Some(&id) = self.named_rules.get(&key) {
                return Ok(id);
            }
            let json: Value = if let Some(ov) = self.builder.overlay().and_then(|o| o.material_rule.get(&key)) {
                ov.clone()
            } else {
                let rel = format!("material_rule/{}.json", strip(&key)?);
                serde_json::from_str(bundled(&rel)?).map_err(|e| format!("{rel}: {e}"))?
            };
            let id = self.rule(&json)?;
            self.named_rules.insert(key, id);
            return Ok(id);
        }
        let kind = v["type"].as_str().ok_or_else(|| format!("rule without type: {v}"))?;
        match kind {
            "minecraft:block" => {
                let blk = self.interner.get_json(&v["result_state"])?;
                Ok(self.push_rule(Rule::Block(blk)))
            }
            "minecraft:bandlands" => Ok(self.push_rule(Rule::Bandlands)),
            "minecraft:sequence" => {
                let mut kids = Vec::new();
                for item in v["sequence"].as_array().ok_or("sequence")? {
                    kids.push(self.rule(item)?);
                }
                Ok(self.push_rule(Rule::Sequence(kids)))
            }
            "minecraft:condition" => {
                let cond = self.condition(&v["if_true"])?;
                let then = self.rule(&v["then_run"])?;
                Ok(self.push_rule(Rule::Condition { cond, then }))
            }
            "minecraft:ore_vein" => {
                let ore = self.interner.get_json(&v["ore_block"])?;
                let raw_ore = self.interner.get_json(&v["raw_ore_block"])?;
                let filler = self.interner.get_json(&v["filler_block"])?;
                let raw_ore_chance = v["raw_ore_chance"].as_f64().ok_or("raw_ore_chance")? as f32;
                let density = self.builder.df(&v["density"])?;
                let richness = self.builder.df(&v["richness"])?;
                let filler_gap = self.builder.df(&v["filler_gap"])?;
                let rng = self.factory("minecraft:ore");
                let (y_min, y_max) = ore_y_bounds(self.builder.nodes(), density);
                let fast_check = detect_ore_fast_check(self.builder.nodes(), density);
                let slot = self.ore_count;
                self.ore_count = self.ore_count.saturating_add(1);
                Ok(self.push_rule(Rule::OreVein(OreVein {
                    ore,
                    raw_ore,
                    filler,
                    raw_ore_chance,
                    density,
                    richness,
                    filler_gap,
                    rng,
                    y_min,
                    y_max,
                    slot,
                    fast_check,
                })))
            }
            other => Err(format!("unsupported material rule {other}")),
        }
    }

    /// A `MaterialCondition` value: an inline object or a `<ns>:<path>` reference.
    pub fn condition(&mut self, v: &Value) -> RuleResult<u32> {
        if let Some(name) = v.as_str() {
            let key = crate::datapack::normalize_id(name);
            if let Some(&id) = self.named_conds.get(&key) {
                return Ok(id);
            }
            let json: Value = if let Some(ov) = self.builder.overlay().and_then(|o| o.material_condition.get(&key)) {
                ov.clone()
            } else {
                let rel = format!("material_condition/{}.json", strip(&key)?);
                serde_json::from_str(bundled(&rel)?).map_err(|e| format!("{rel}: {e}"))?
            };
            let id = self.condition(&json)?;
            self.named_conds.insert(key, id);
            return Ok(id);
        }
        let kind = v["type"].as_str().ok_or_else(|| format!("condition without type: {v}"))?;
        let int = |key: &str| -> RuleResult<i64> { v[key].as_i64().ok_or_else(|| format!("{key} in {kind}")) };
        let cond = match kind {
            "minecraft:biome" => {
                let list: Vec<&str> = match &v["biome_is"] {
                    Value::String(s) => vec![s.as_str()],
                    Value::Array(a) => a
                        .iter()
                        .map(|x| x.as_str().ok_or_else(|| "biome id".to_string()))
                        .collect::<RuleResult<_>>()?,
                    other => return Err(format!("biome_is {other}")),
                };
                let mut ids = Vec::new();
                for name in list {
                    if let Some(idx) = self.biome_index(name) {
                        ids.push(idx);
                    }
                }
                Cond::Biome(BiomeSet::from_ids(ids))
            }
            "minecraft:noise_threshold" => {
                let name = v["noise"].as_str().ok_or("noise")?;
                let noise = self.builder.noise(name)?;
                Cond::NoiseThreshold {
                    noise,
                    min: v["min_threshold"].as_f64().ok_or("min_threshold")?,
                    max: v["max_threshold"].as_f64().ok_or("max_threshold")?,
                    is_3d: v["is_3d"].as_bool().unwrap_or(false),
                }
            }
            "minecraft:vertical_gradient" => {
                let name = v["random_name"].as_str().ok_or("random_name")?;
                let true_at = resolve_anchor(&v["true_at_and_below"], self.min_gen_y, self.gen_depth)?;
                let false_at = resolve_anchor(&v["false_at_and_above"], self.min_gen_y, self.gen_depth)?;
                Cond::VerticalGradient {
                    rng: self.factory(name),
                    true_at,
                    false_at,
                }
            }
            "minecraft:y_above" => Cond::YAbove {
                anchor: resolve_anchor(&v["anchor"], self.min_gen_y, self.gen_depth)?,
                multiplier: int("surface_depth_multiplier")? as i32,
                add_stone_depth: v["add_stone_depth"].as_bool().ok_or("add_stone_depth")?,
            },
            "minecraft:water" => Cond::Water {
                offset: int("offset")? as i32,
                multiplier: int("surface_depth_multiplier")? as i32,
                add_stone_depth: v["add_stone_depth"].as_bool().ok_or("add_stone_depth")?,
            },
            "minecraft:temperature" => Cond::Temperature,
            "minecraft:steep" => Cond::Steep,
            "minecraft:hole" => Cond::Hole,
            "minecraft:above_preliminary_surface" => Cond::AbovePreliminary,
            "minecraft:stone_depth" => Cond::StoneDepth {
                offset: int("offset")? as i32,
                add_surface_depth: v["add_surface_depth"].as_bool().ok_or("add_surface_depth")?,
                secondary_range: int("secondary_depth_range")? as i32,
                ceiling: match v["surface_type"].as_str().ok_or("surface_type")? {
                    "ceiling" => true,
                    "floor" => false,
                    other => return Err(format!("surface_type {other}")),
                },
            },
            "minecraft:not" => {
                let inner = self.condition(&v["invert"])?;
                Cond::Not(inner)
            }
            other => return Err(format!("unsupported material condition {other}")),
        };
        Ok(self.push_cond(cond))
    }
}
