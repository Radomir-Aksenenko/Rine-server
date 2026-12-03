//! `BlockPredicate` (`levelgen/blockpredicates`) for the predicates that only read block identity, tags
//! and fluids: `true`, `matching_blocks`, `matching_block_tag`, `matching_fluids`, `all_of`, `any_of`
//! and `not`, plus the solid-state and supported vegetation survival checks.
//!
//! `StateTestingPredicate.test(level, origin)` reads `origin + offset`; the combining predicates
//! short-circuit in the same order as the Java classes.

use serde_json::Value;

use super::region::Region;
use super::state::{Fluid, Palette};
use super::vegetation;

/// `VerticalAnchor`.
#[derive(Clone, Copy, Debug)]
pub enum Anchor {
    Absolute(i32),
    AboveBottom(i32),
    BelowTop(i32),
    RelativeToSeaLevel(i32),
}

impl Anchor {
    /// `VerticalAnchor.resolveY(WorldGenerationContext)`.
    #[inline]
    pub(crate) fn resolve(self, min_gen_y: i32, gen_depth: i32, sea_level: i32) -> i32 {
        match self {
            Anchor::Absolute(y) => y,
            Anchor::AboveBottom(o) => min_gen_y + o,
            Anchor::BelowTop(o) => gen_depth - 1 + min_gen_y - o,
            Anchor::RelativeToSeaLevel(o) => sea_level + o,
        }
    }
}

pub(crate) fn parse_anchor(v: &Value) -> Result<Anchor, String> {
    let obj = v.as_object().ok_or_else(|| format!("anchor not an object: {v}"))?;
    if let Some(y) = obj.get("absolute") {
        return Ok(Anchor::Absolute(y.as_i64().ok_or("absolute")? as i32));
    }
    if let Some(o) = obj.get("above_bottom") {
        return Ok(Anchor::AboveBottom(o.as_i64().ok_or("above_bottom")? as i32));
    }
    if let Some(o) = obj.get("below_top") {
        return Ok(Anchor::BelowTop(o.as_i64().ok_or("below_top")? as i32));
    }
    if let Some(o) = obj.get("relative_to_sea_level") {
        return Ok(Anchor::RelativeToSeaLevel(o.as_i64().ok_or("relative_to_sea_level")? as i32));
    }
    Err(format!("unknown anchor {v}"))
}

#[derive(Clone, Debug)]
pub enum BlockPredicate {
    True,
    Solid([i32; 3]),
    Replaceable([i32; 3]),
    InsideBuildHeight(i32),
    /// `height_range` (`HeightRangePredicate`): `min <= y <= max`.
    HeightRange { min: Anchor, max: Anchor },
    /// `matching_biomes` (`MatchingBiomesPredicate`): biome at origin is in `biomes`.
    MatchingBiomes(Vec<String>),
    /// `unobstructed` (`UnobstructedPredicate`): `level.isUnobstructed(null, Shapes.block().move(pos))`.
    Unobstructed([i32; 3]),
    SturdyFace { offset: [i32; 3], face: usize },
    /// `matching_blocks`: single block fast path or list of block indices.
    MatchingBlock { offset: [i32; 3], block: u16 },
    MatchingBlocks { offset: [i32; 3], blocks: Vec<u16> },
    /// `matching_block_tag`: the state's block is in the tag (tag id).
    MatchingTag { offset: [i32; 3], tag: u16 },
    /// `matching_fluids`: the state's fluid is one of `fluids`.
    MatchingFluids { offset: [i32; 3], fluids: Vec<Fluid> },
    AllOf(Vec<BlockPredicate>),
    AnyOf(Vec<BlockPredicate>),
    Not(Box<BlockPredicate>),
    Volume { min: [i32; 3], max: [i32; 3], predicate: Box<BlockPredicate> },
    /// `would_survive` for a sapling or mangrove propagule: `state.canSurvive(level, origin + offset)`. A standing
    /// state needs the block below in `support` (`VegetationBlock.canSurvive`). A hanging mangrove propagule needs
    /// the block above in `hanging` and nothing else (`MangrovePropaguleBlock.canSurvive`).
    WouldSurvive { offset: [i32; 3], support: u16, hanging: Option<u16> },
    /// `would_survive` for a block of `vegetation.rs`: `state.canSurvive(level, origin + offset)` with the
    /// survival class of that block. `state` is a palette id.
    VegetationSurvives { offset: [i32; 3], state: u16 },
    /// `would_survive` for `minecraft:snow` (`SnowLayerBlock.canSurvive`).
    SnowSurvives {
        offset: [i32; 3],
        cannot_support: Option<u16>,
        support_override: Option<u16>,
        full_snow: u16,
    },
    /// `would_survive` for blocks requiring a non-air block below (e.g. `*_carpet`).
    NotAirBelow([i32; 3]),
}

fn offset_of(v: &Value) -> Result<[i32; 3], String> {
    match v.get("offset") {
        None => Ok([0, 0, 0]),
        Some(o) => {
            let a = o.as_array().ok_or("offset must be an array")?;
            if a.len() != 3 {
                return Err(format!("offset {o}"));
            }
            let mut out = [0; 3];
            for (i, c) in a.iter().enumerate() {
                out[i] = c.as_i64().ok_or("offset component")? as i32;
            }
            Ok(out)
        }
    }
}

/// `Identifier` with its property list: `name[k=v,...]` -> (`name`, `k=v,...`).
fn split_state(state: &str) -> (&str, Option<&str>) {
    match state.find('[') {
        Some(i) => (&state[..i], Some(state[i + 1..].trim_end_matches(']'))),
        None => (state, None),
    }
}

/// A single name or a list of names.
fn names_of(v: &Value) -> Result<Vec<&str>, String> {
    match v {
        Value::String(s) => Ok(vec![s.as_str()]),
        Value::Array(a) => a.iter().map(|x| x.as_str().ok_or_else(|| format!("name expected: {x}"))).collect(),
        other => Err(format!("name list expected: {other}")),
    }
}

fn fluid_by_name(name: &str) -> Result<Fluid, String> {
    match name {
        "minecraft:empty" => Ok(Fluid::Empty),
        "minecraft:water" => Ok(Fluid::Water),
        "minecraft:flowing_water" => Ok(Fluid::FlowingWater),
        "minecraft:lava" => Ok(Fluid::Lava),
        "minecraft:flowing_lava" => Ok(Fluid::FlowingLava),
        other => Err(format!("unsupported fluid {other}")),
    }
}

/// Parses a block predicate. `tag_names` is the sorted tag list of the bundle; blocks are interned in `pal`.
pub fn parse(v: &Value, tag_names: &[String], pal: &mut Palette) -> Result<BlockPredicate, String> {
    let ty = v["type"].as_str().ok_or_else(|| format!("block predicate without type: {v}"))?;
    match ty {
        "minecraft:true" => Ok(BlockPredicate::True),
        "minecraft:solid" => Ok(BlockPredicate::Solid(offset_of(v)?)),
        "minecraft:replaceable" => Ok(BlockPredicate::Replaceable(offset_of(v)?)),
        "minecraft:inside_world_bounds" => Ok(BlockPredicate::InsideBuildHeight(offset_of(v)?[1])),
        "minecraft:height_range" => Ok(BlockPredicate::HeightRange {
            min: parse_anchor(&v["min_inclusive"])?,
            max: parse_anchor(&v["max_inclusive"])?,
        }),
        "minecraft:matching_biomes" => {
            let biomes = parse_biome_holder_set(&v["biomes"])?;
            Ok(BlockPredicate::MatchingBiomes(biomes))
        }
        "minecraft:unobstructed" => Ok(BlockPredicate::Unobstructed(offset_of(v)?)),
        "minecraft:has_sturdy_face" => {
            let direction = super::shape::direction_of(v["direction"].as_str().ok_or("direction")?)?;
            let face = super::shape::DIRECTIONS.iter().position(|&d| d == direction).ok_or("invalid face")?;
            Ok(BlockPredicate::SturdyFace { offset: offset_of(v)?, face })
        }
        "minecraft:matching_blocks" => {
            let mut blocks = Vec::new();
            for name in names_of(&v["blocks"])? {
                blocks.push(pal.block(name));
            }
            let offset = offset_of(v)?;
            if blocks.len() == 1 {
                Ok(BlockPredicate::MatchingBlock { offset, block: blocks[0] })
            } else {
                Ok(BlockPredicate::MatchingBlocks { offset, blocks })
            }
        }
        "minecraft:matching_block_tag" => {
            let name = v["tag"].as_str().ok_or("tag")?;
            let tag = tag_names.binary_search_by(|n| n.as_str().cmp(name)).map_err(|_| format!("tag {name} not bundled"))?;
            Ok(BlockPredicate::MatchingTag { offset: offset_of(v)?, tag: tag as u16 })
        }
        "minecraft:matching_fluids" => {
            let mut fluids = Vec::new();
            for name in names_of(&v["fluids"])? {
                fluids.push(fluid_by_name(name)?);
            }
            Ok(BlockPredicate::MatchingFluids { offset: offset_of(v)?, fluids })
        }
        "minecraft:all_of" | "minecraft:any_of" => {
            let list = v["predicates"]
                .as_array()
                .ok_or("predicates")?
                .iter()
                .map(|p| parse(p, tag_names, pal))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(if ty == "minecraft:all_of" { BlockPredicate::AllOf(list) } else { BlockPredicate::AnyOf(list) })
        }
        "minecraft:not" => Ok(BlockPredicate::Not(Box::new(parse(&v["predicate"], tag_names, pal)?))),
        "minecraft:volume_match" => {
            let bound = |key: &str| {
                let a = v[key].as_array().filter(|a| a.len() == 3).ok_or("volume_match bounds")?;
                let coord = |i: usize| a[i].as_i64().filter(|n| (-16..=16).contains(n)).map(|n| n as i32).ok_or("volume_match coordinate");
                Ok::<_, &str>([coord(0)?, coord(1)?, coord(2)?])
            };
            let min = bound("min")?;
            let max = bound("max")?;
            if min.iter().zip(max).any(|(&a, b)| a > b) {
                return Err("volume_match min exceeds max".into());
            }
            Ok(BlockPredicate::Volume { min, max, predicate: Box::new(parse(&v["match"], tag_names, pal)?) })
        }
        "minecraft:would_survive" => {
            let (name_owned, props_owned) = parse_state_name_and_props(&v["state"])?;
            let name = name_owned.as_str();
            let props = props_owned.as_deref();
            let tag = |n: &str| -> Result<u16, String> {
                tag_names
                    .binary_search_by(|t| t.as_str().cmp(n))
                    .map(|i| i as u16)
                    .map_err(|_| format!("tag {n} not bundled"))
            };
            let opt_tag = |n: &str| -> Option<u16> {
                tag_names.binary_search_by(|t| t.as_str().cmp(n)).ok().map(|i| i as u16)
            };
            let offset = offset_of(v)?;
            if name == "minecraft:mangrove_propagule" {
                if props.is_some_and(|p| p.split(',').any(|kv| kv == "hanging=true")) {
                    Ok(BlockPredicate::WouldSurvive {
                        offset,
                        support: 0,
                        hanging: Some(tag("minecraft:supports_hanging_mangrove_propagule")?),
                    })
                } else {
                    Ok(BlockPredicate::WouldSurvive { offset, support: tag("minecraft:supports_mangrove_propagule")?, hanging: None })
                }
            } else if name.ends_with("_sapling") {
                Ok(BlockPredicate::WouldSurvive { offset, support: tag("minecraft:supports_vegetation")?, hanging: None })
            } else if vegetation::kind_of_name(name).is_some() {
                let state = match props {
                    None => pal.default_state(name),
                    Some(p) => {
                        let kv: Vec<(&str, &str)> = p.split(',').filter_map(|kv| kv.split_once('=')).collect();
                        pal.state_from_parts(name, &kv)
                    }
                };
                Ok(BlockPredicate::VegetationSurvives { offset, state })
            } else if name == "minecraft:snow" {
                Ok(BlockPredicate::SnowSurvives {
                    offset,
                    cannot_support: opt_tag("minecraft:cannot_support_snow_layer"),
                    support_override: opt_tag("minecraft:support_override_snow_layer"),
                    full_snow: pal.state_from_parts("minecraft:snow", &[("layers", "8")]),
                })
            } else if name == "minecraft:hanging_roots" {
                // HangingRootsBlock.canSurvive: sturdy face DOWN on block above.
                Ok(BlockPredicate::SturdyFace {
                    offset: [offset[0], offset[1] + 1, offset[2]],
                    face: 0, // Direction::DOWN
                })
            } else if name.ends_with("_carpet") && name != "minecraft:moss_carpet" && name != "minecraft:pale_moss_carpet" {
                Ok(BlockPredicate::NotAirBelow(offset))
            } else if name == "minecraft:amethyst_cluster" || name.ends_with("_amethyst_bud") {
                // AmethystClusterBlock.canSurvive: sturdy face on opposite side of `facing`.
                let facing = props
                    .and_then(|p| p.split(',').find_map(|kv| kv.strip_prefix("facing=")))
                    .unwrap_or("up");
                let (dir_offset, face) = match facing {
                    "down" => ([0, 1, 0], 0),   // block above has sturdy DOWN
                    "north" => ([0, 0, 1], 2),  // block south has sturdy NORTH
                    "south" => ([0, 0, -1], 3), // block north has sturdy SOUTH
                    "west" => ([1, 0, 0], 4),   // block east has sturdy WEST
                    "east" => ([-1, 0, 0], 5),  // block west has sturdy EAST
                    _ => ([0, -1, 0], 1),       // up: block below has sturdy UP
                };
                Ok(BlockPredicate::SturdyFace {
                    offset: [offset[0] + dir_offset[0], offset[1] + dir_offset[1], offset[2] + dir_offset[2]],
                    face,
                })
            } else {
                // BlockBehaviour.canSurvive default returns true for general blocks (stone, logs, ores, etc.).
                Ok(BlockPredicate::True)
            }
        }
        other => Err(format!("unsupported block predicate {other}")),
    }
}

fn parse_biome_holder_set(v: &Value) -> Result<Vec<String>, String> {
    match v {
        Value::String(s) => {
            if let Some(tag) = s.strip_prefix('#') {
                if let Some(arr) = super::bundle().get("biomeTags").and_then(|bt| bt.get(tag)).and_then(Value::as_array) {
                    arr.iter()
                        .map(|x| x.as_str().map(str::to_string).ok_or_else(|| format!("biome name expected: {x}")))
                        .collect()
                } else {
                    Ok(vec![s.clone()])
                }
            } else {
                Ok(vec![s.clone()])
            }
        }
        Value::Array(arr) => arr
            .iter()
            .map(|x| x.as_str().map(str::to_string).ok_or_else(|| format!("biome name expected: {x}")))
            .collect(),
        other => Err(format!("invalid biome holder set: {other}")),
    }
}

fn parse_state_name_and_props(v: &Value) -> Result<(String, Option<String>), String> {
    if let Some(s) = v.as_str() {
        let (name, props) = split_state(s);
        return Ok((name.to_string(), props.map(str::to_string)));
    }
    if let Some(obj) = v.as_object() {
        let name = obj
            .get("Name")
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str)
            .ok_or("would_survive state missing Name/id")?;
        let props_obj = obj.get("Properties").or_else(|| obj.get("properties")).and_then(Value::as_object);
        let props = props_obj.map(|m| {
            let mut pairs: Vec<String> = m
                .iter()
                .map(|(k, val)| format!("{k}={}", val.as_str().map(str::to_string).unwrap_or_else(|| val.to_string())))
                .collect();
            pairs.sort();
            pairs.join(",")
        });
        return Ok((name.to_string(), props));
    }
    Err(format!("would_survive state invalid: {v}"))
}

impl BlockPredicate {
    /// Evaluates a zero-offset state predicate directly on a known block state without another region lookup.
    #[inline]
    pub(crate) fn test_state_at_origin(&self, tags: &super::region::Tags, state: u16) -> Option<bool> {
        match self {
            BlockPredicate::True => Some(true),
            BlockPredicate::Solid([0, 0, 0]) => Some(tags.solid(state)),
            BlockPredicate::Replaceable([0, 0, 0]) => Some(tags.replaceable(state)),
            BlockPredicate::SturdyFace { offset: [0, 0, 0], face } => Some(tags.sturdy(state, *face)),
            BlockPredicate::MatchingBlock { offset: [0, 0, 0], block } => Some(tags.block_of(state) == *block),
            BlockPredicate::MatchingBlocks { offset: [0, 0, 0], blocks } => Some(blocks.contains(&tags.block_of(state))),
            BlockPredicate::MatchingTag { offset: [0, 0, 0], tag } => Some(tags.has(state, *tag)),
            BlockPredicate::MatchingFluids { offset: [0, 0, 0], fluids } => Some(fluids.contains(&tags.fluid(state))),
            BlockPredicate::Not(p) => p.test_state_at_origin(tags, state).map(|v| !v),
            _ => None,
        }
    }

    /// `BlockPredicate.test(level, origin)`. Reads only; draws no random numbers.
    #[inline]
    pub fn test(&self, region: &Region, x: i32, y: i32, z: i32) -> bool {
        match self {
            BlockPredicate::True => true,
            BlockPredicate::InsideBuildHeight(dy) => !region.outside_build_height(y + dy),
            BlockPredicate::HeightRange { min, max } => {
                let lo = min.resolve(region.min_gen_y(), region.gen_depth(), region.sea_level());
                let hi = max.resolve(region.min_gen_y(), region.gen_depth(), region.sea_level());
                y >= lo && y <= hi
            }
            BlockPredicate::MatchingBiomes(biomes) => {
                region.biome_name_at(x, y, z).is_some_and(|b| biomes.iter().any(|allowed| allowed == b))
            }
            BlockPredicate::Unobstructed(_) => region.is_unobstructed(x, y, z),
            BlockPredicate::Solid([dx, dy, dz]) => region.tags.solid(region.get_block(x + dx, y + dy, z + dz)),
            BlockPredicate::Replaceable([dx, dy, dz]) => region.tags.replaceable(region.get_block(x + dx, y + dy, z + dz)),
            BlockPredicate::SturdyFace { offset: [dx, dy, dz], face } => {
                region.tags.sturdy(region.get_block(x + dx, y + dy, z + dz), *face)
            }
            BlockPredicate::MatchingBlock { offset, block } => {
                let s = region.get_block(x + offset[0], y + offset[1], z + offset[2]);
                region.tags.block_of(s) == *block
            }
            BlockPredicate::MatchingBlocks { offset, blocks } => {
                let s = region.get_block(x + offset[0], y + offset[1], z + offset[2]);
                let b = region.tags.block_of(s);
                blocks.contains(&b)
            }
            BlockPredicate::MatchingTag { offset, tag } => {
                let s = region.get_block(x + offset[0], y + offset[1], z + offset[2]);
                region.tags.has(s, *tag)
            }
            BlockPredicate::MatchingFluids { offset, fluids } => {
                let s = region.get_block(x + offset[0], y + offset[1], z + offset[2]);
                fluids.contains(&region.tags.fluid(s))
            }
            BlockPredicate::AllOf(list) => list.iter().all(|p| p.test(region, x, y, z)),
            BlockPredicate::AnyOf(list) => list.iter().any(|p| p.test(region, x, y, z)),
            BlockPredicate::Not(p) => !p.test(region, x, y, z),
            BlockPredicate::Volume { min, max, predicate } => {
                for dx in min[0]..=max[0] {
                    for dz in min[2]..=max[2] {
                        for dy in min[1]..=max[1] {
                            if !predicate.test(region, x + dx, y + dy, z + dz) {
                                return false;
                            }
                        }
                    }
                }
                true
            }
            BlockPredicate::WouldSurvive { offset, support, hanging } => {
                let (px, py, pz) = (x + offset[0], y + offset[1], z + offset[2]);
                match hanging {
                    Some(tag) => region.tags.has(region.get_block(px, py + 1, pz), *tag),
                    None => region.tags.has(region.get_block(px, py - 1, pz), *support),
                }
            }
            BlockPredicate::VegetationSurvives { offset, state } => {
                vegetation::can_survive(region, *state, x + offset[0], y + offset[1], z + offset[2])
            }
            BlockPredicate::SnowSurvives { offset, cannot_support, support_override, full_snow } => {
                let below = region.get_block(x + offset[0], y + offset[1] - 1, z + offset[2]);
                if cannot_support.is_some_and(|t| region.tags.has(below, t)) {
                    return false;
                }
                support_override.is_some_and(|t| region.tags.has(below, t))
                    || region.tags.collision_full_up(below)
                    || below == *full_snow
            }
            BlockPredicate::NotAirBelow(offset) => {
                !region.is_air(x + offset[0], y + offset[1] - 1, z + offset[2])
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use serde_json::json;

    use super::*;
    use crate::feature::region::{LiveRegion, Pos, Tags};

    struct TestLive {
        blocks: HashMap<Pos, u16>,
        air: u16,
        biome: &'static str,
        unobstructed: bool,
    }
    impl LiveRegion for TestLive {
        fn block(&self, pos: Pos) -> u16 { self.blocks.get(&pos).copied().unwrap_or(self.air) }
        fn set(&mut self, pos: Pos, state: u16, _flags: u32) -> bool { self.blocks.insert(pos, state); true }
        fn destroy(&mut self, pos: Pos) { self.blocks.insert(pos, self.air); }
        fn schedule(&mut self, _pos: Pos, _state: u16) {}
        fn biome_name(&self, _pos: Pos) -> Option<&str> { Some(self.biome) }
        fn is_unobstructed(&self, _pos: Pos) -> bool { self.unobstructed }
    }

    #[test]
    fn missing_predicates_and_general_would_survive() {
        let mut pal = Palette::new(&["minecraft:air".to_string()], HashMap::new());
        let stone = pal.default_state("minecraft:stone");

        let hr = parse(&json!({
            "type": "minecraft:height_range",
            "min_inclusive": {"absolute": 10},
            "max_inclusive": {"below_top": 0}
        }), &[], &mut pal).unwrap();
        let mb = parse(&json!({
            "type": "minecraft:matching_biomes",
            "biomes": ["minecraft:plains", "minecraft:desert"]
        }), &[], &mut pal).unwrap();
        let unobs = parse(&json!({"type": "minecraft:unobstructed"}), &[], &mut pal).unwrap();
        let ws_stone = parse(&json!({"type": "minecraft:would_survive", "state": "minecraft:stone"}), &[], &mut pal).unwrap();
        let ws_snow = parse(&json!({"type": "minecraft:would_survive", "state": {"Name": "minecraft:snow", "Properties": {"layers": "1"}}}), &[], &mut pal).unwrap();

        let tags = Tags::new(&pal, &HashMap::new());
        let mut live = TestLive { blocks: HashMap::from([((0, 63, 0), stone)]), air: 0, biome: "minecraft:desert", unobstructed: true };
        let region = Region::live(&tags, -64, 384, &mut live);

        assert!(hr.test(&region, 0, 10, 0));
        assert!(hr.test(&region, 0, 319, 0));
        assert!(!hr.test(&region, 0, 9, 0));
        assert!(mb.test(&region, 0, 64, 0));
        assert!(unobs.test(&region, 0, 64, 0));
        assert!(ws_stone.test(&region, 0, 64, 0));
        assert!(ws_snow.test(&region, 0, 64, 0));
        assert!(!ws_snow.test(&region, 0, 65, 0));

        let mut blocked = TestLive { blocks: HashMap::new(), air: 0, biome: "minecraft:taiga", unobstructed: false };
        let region2 = Region::live(&tags, -64, 384, &mut blocked);
        assert!(!mb.test(&region2, 0, 64, 0));
        assert!(!unobs.test(&region2, 0, 64, 0));
    }
}
