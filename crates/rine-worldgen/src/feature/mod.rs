//! Phase 4: vanilla biome decoraion (`ChunkGenerator.addVanillaDecorations` + `FeaturePlacer`).
//!
//! Data comes from `assets/worldgen/features.json` (`tools/noise-golden/bundle_features.js`): biome
//! feature lists, placed features and configured features reached from the overworld biome list.
//! `allow` filters the top-level placed features by id before anything else, so a golden can run vanilla
//! with the same filtered biome lists (a datapack with the same `features` arrays).
//!
//! Compilation is recursive: a placed feature's configured feature may reference more placed features
//! (selectors, sequences), which are compiled into the same table. Every configured type and placement
//! modifier outside the ported set is an error, so an unported feature is never skipped silently.
//!
//! Ported configured features: `ore`, `disk`, `spring_feature`, `block_column`, `blue_ice`, `huge_*_mushroom`,
//! `random_boolean_selector`, `simple_random_selector`, `weighted_random_selector`, `sequence`.
//!
//! Ordering: `sorter` reproduces `FeatureSorter`; within a chunk the features of each step run in the
//! sorted order, skipping features that no biome present in the 3x3 chunks has in that step.

pub mod allow;
pub mod column;
pub mod disk;
mod extra;
mod flat;
pub mod block_entity;
mod monster_room;
mod root_system;
mod speleothem;
mod speleothem_cluster;
mod large_dripstone;
mod fossil;
mod structure_template;
mod sculk_patch;
pub mod heightmap;
pub mod huge_mushroom;
pub mod ice;
pub mod ore;
pub mod placement;
pub mod predicate;
pub mod region;
pub mod rng;
pub mod sorter;
pub mod spring;
pub mod state;
pub mod state_provider;
pub mod tree;
pub mod simple_block;
pub mod vegetation;
mod huge_fungus;
mod bamboo;
mod block_blob;
mod freeze;
mod moss_carpet;
mod shape;
mod vegetation_patch;
mod vines;
mod lake;
mod spike;
mod underwater_magma;
mod coral;
mod geode;
mod iceberg;
mod multiface;
#[cfg(test)]
mod samples;

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::Value;

use crate::overworld::{ChunkBlocks, Overworld};
use column::{BlockColumn, Layer};
use shape::direction_of;
use heightmap::WgHeights;
use disk::Disk;
use ice::BlueIce;
use ore::{OreFeature, RuleTest, Target};
use placement::{parse_int_provider, parse_modifier, Modifier};
use region::{Region, Tags};
use rng::WorldgenRng;
use spring::Spring;
use state::Palette;

const FEATURES_JSON: &str = include_str!("../../assets/worldgen/features.json");

/// `GenerationStep.Decoration` count; vanilla always runs at least this many steps.
const DECORATION_STEPS: usize = 11;

enum Configured {
    MonsterRoom(monster_room::MonsterRoom),
    RootSystem(root_system::RootSystem),
    Speleothem(speleothem::Speleothem),
    SpeleothemCluster(speleothem_cluster::SpeleothemCluster),
    LargeDripstone(large_dripstone::LargeDripstone),
    Fossil(fossil::Fossil),
    Template(structure_template::TemplateFeature),
    SculkPatch(Box<sculk_patch::SculkPatch>),
    Unported,
    Ore(OreFeature),
    ScatteredOre(extra::ScatteredOre),
    ReplaceBlock(extra::ReplaceBlock),
    ReplaceBlobs(extra::ReplaceBlobs),
    Delta(extra::Delta),
    BlockPile(extra::BlockPile),
    FillLayer(extra::FillLayer),
    VoidStartPlatform(extra::VoidStartPlatform),
    EndIsland(extra::EndIsland),
    EndPlatform(extra::EndPlatform),
    EndPodium(extra::EndPodium),
    EndGateway(extra::EndGateway),
    EndSpike(extra::EndSpike),
    ChorusPlant(extra::ChorusPlant),
    BonusChest(extra::BonusChest),
    ProjectedRandomPatchySquare(extra::ProjectedRandomPatchySquare),
    SingleBlockPillar(extra::SingleBlockPillar),
    SteppedColumnCluster(Box<extra::SteppedColumnCluster>),
    Disk(Disk),
    Lake(Box<lake::Lake>),
    Spike(spike::Spike),
    UnderwaterMagma(underwater_magma::UnderwaterMagma),
    Iceberg(iceberg::Iceberg),
    Coral(coral::Coral),
    CoralDecoration(coral::Decoration),
    Geode(Box<geode::Geode>),
    Multiface(Box<multiface::Multiface>),
    Spring(Spring),
    BlockColumn(BlockColumn),
    BlueIce(BlueIce),
    /// `RandomBooleanSelectorFeature`: a placed-feature id per branch.
    RandomBoolean { on_true: usize, on_false: usize },
    RandomSelector { entries: Vec<(usize, f32)>, default: usize },
    /// `SimpleRandomSelectorFeature`: uniform over the list.
    SimpleRandom(Vec<usize>),
    /// `WeightedRandomSelectorFeature`: `(placed id, weight)`; `total` > 0.
    WeightedRandom { entries: Vec<(usize, i32)>, total: i32 },
    /// `SequenceFeature`: all placed features in order, stopping at the first failure.
    Sequence(Vec<usize>),
    /// `SimpleBlockFeature` (`minecraft:simple_block`).
    SimpleBlock(simple_block::SimpleBlock),
    Bamboo(bamboo::Bamboo),
    BlockBlob(block_blob::BlockBlob),
    Freeze(freeze::Freeze),
    Vines(vines::Vines),
    /// `minecraft:tree`.
    Tree(tree::TreeFeature),
    /// `minecraft:fallen_tree`.
    FallenTree(tree::fallen::FallenTree),
    /// `minecraft:huge_red_mushroom` / `minecraft:huge_brown_mushroom`.
    HugeMushroom(huge_mushroom::HugeMushroom),
    HugeFungus(huge_fungus::HugeFungus),
    VegetationPatch(vegetation_patch::VegetationPatch),
    Overlay(Vec<usize>),
    NoOp,
    RandomNeighborSpread {
        provider: state_provider::StateProvider,
        neighbors: predicate::BlockPredicate,
        replaceable: predicate::BlockPredicate,
        attempts: placement::IntProvider,
        xz: placement::IntProvider,
        y: placement::IntProvider,
    },
}

struct PlacedFeature {
    modifiers: Vec<Modifier>,
    feature: Configured,
    single_output: bool,
    count_then_single: bool,
}

/// Compiled decoration for one overworld generator. Immutable after construction: `Sync`.
pub struct Decorator {
    palette: Vec<String>,
    tags: Tags,
    placed: Vec<PlacedFeature>,
    /// Per step: prefiltered `(feature_seed_index, placed_id, step_biome_mask)` skipping `Unported`.
    step_entries: Vec<Vec<(i32, usize, [u128; 2])>>,
    /// `placed_in_biome[biome][placed]`: `Biome.hasFeature` (any step).
    placed_in_biome: Vec<Vec<bool>>,
    placed_biome_mask: Vec<[u128; 2]>,
    all_biomes_in_mask: bool,
    min_y: i32,
    height: i32,
    /// Block states, tags and special ids of the tree port; `Some` when a tree was compiled.
    tree_env: Option<tree::TreeEnv>,
    /// Grower decorators (`Decorator::new_growers`): configured feature name -> placed index.
    grower_ids: HashMap<String, usize>,
    bone_meal_flowers: Vec<Vec<usize>>,
    pale_moss_patch: Option<usize>,
    waterlogged: Vec<Option<u16>>,
    level_random: Option<crate::random::Positional>,
    /// Top-level placed features `Decorator::vanilla` could not compile (`name: error`), kept as no-ops.
    skipped: Vec<String>,
    /// O(1) mapping `global rine_data u16 -> decorator palette u16` (`u16::MAX` if absent).
    global_to_pal: Vec<u16>,
    /// O(1) mapping `decorator palette u16 -> global rine_data u16`.
    pal_to_global: Vec<u16>,
}

fn bundle() -> &'static Value {
    static BUNDLE: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    BUNDLE.get_or_init(|| serde_json::from_str(FEATURES_JSON).expect("bundled features.json"))
}

fn parse_predicate(v: &Value, tag_names: &[String], pal: &mut Palette) -> Result<RuleTest, String> {
    let ty = v["predicate_type"].as_str().ok_or_else(|| format!("predicate without type: {v}"))?;
    match ty {
        "minecraft:always_true" => Ok(RuleTest::AlwaysTrue),
        "minecraft:block_match" => {
            let name = v["block"].as_str().ok_or("block_match without block")?;
            Ok(RuleTest::BlockMatch(pal.block(name)))
        }
        "minecraft:blockstate_match" => {
            let state = state_provider::state_of(&v["block_state"], pal)?;
            Ok(RuleTest::BlockStateMatch(state))
        }
        "minecraft:random_block_match" => {
            let name = v["block"].as_str().ok_or("random_block_match without block")?;
            let probability = v["probability"].as_f64().ok_or("random_block_match probability")? as f32;
            Ok(RuleTest::RandomBlockMatch { block: pal.block(name), probability })
        }
        "minecraft:random_blockstate_match" => {
            let state = state_provider::state_of(&v["block_state"], pal)?;
            let probability = v["probability"].as_f64().ok_or("random_blockstate_match probability")? as f32;
            Ok(RuleTest::RandomBlockStateMatch { state, probability })
        }
        "minecraft:tag_match" => {
            let name = v["tag"].as_str().ok_or("tag_match without tag")?;
            let id = tag_names.binary_search_by(|n| n.as_str().cmp(name)).map_err(|_| format!("tag {name} not bundled"))?;
            Ok(RuleTest::TagMatch(id as u16))
        }
        "minecraft:any_of" | "minecraft:all_of" => {
            let rules = v["rules"]
                .as_array()
                .ok_or("rules")?
                .iter()
                .map(|r| parse_predicate(r, tag_names, pal))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(if ty == "minecraft:any_of" { RuleTest::AnyOf(rules) } else { RuleTest::AllOf(rules) })
        }
        "minecraft:not" => Ok(RuleTest::Not(Box::new(parse_predicate(&v["rule"], tag_names, pal)?))),
        "minecraft:height_match" => Ok(RuleTest::HeightMatch {
            min: v["min_inclusive"].as_i64().ok_or("min_inclusive")? as i32,
            max: v["max_inclusive"].as_i64().ok_or("max_inclusive")? as i32,
        }),
        other => Err(format!("unsupported rule test {other}")),
    }
}

/// Compiles the JSON of the decorations into `placed`, interning block states into `pal`.
struct Compiler<'a> {
    bundle: &'a Value,
    overlay: Option<&'a crate::datapack::WorldgenOverlay>,
    pal: Palette,
    tag_names: Vec<String>,
    sea_level: i32,
    placed: Vec<PlacedFeature>,
    /// Named placed features (`<ns>:<path>`), by name.
    named: HashMap<String, usize>,
    /// Inline placed features (`{feature, placement}` objects), by their JSON text.
    inline: HashMap<String, usize>,
    /// Tree block schemas, built on the first tree configured feature.
    tree_states: Option<tree::state::TreeStates>,
    pale_moss_patch: Option<usize>,
}

impl<'a> Compiler<'a> {
    fn configured_named(&mut self, name: &str) -> Result<usize, String> {
        self.placed_from_parts(&Value::String(name.to_owned()), &Value::Array(Vec::new()), name)
    }

    /// Compiles a named placed feature once; returns its id (overlay overrides bundled).
    fn placed_named(&mut self, name: &str) -> Result<usize, String> {
        let norm = crate::datapack::normalize_id(name);
        if let Some(&i) = self.named.get(&norm) {
            return Ok(i);
        }
        let pj = if let Some(v) = self.overlay.and_then(|o| o.placed_feature.get(&norm)) {
            v
        } else {
            let v = &self.bundle["placed"][&norm];
            if v.is_null() {
                return Err(format!("placed feature {norm} not bundled"));
            }
            v
        };
        let i = self.placed_from_parts(&pj["feature"], &pj["placement"], &norm)?;
        self.named.insert(norm, i);
        Ok(i)
    }

    /// A placed-feature reference inside a configured feature: a name or an inline `{feature, placement}`.
    fn placed_ref(&mut self, v: &Value) -> Result<usize, String> {
        if let Some(name) = v.as_str() {
            return self.placed_named(name);
        }
        let key = v.to_string();
        if let Some(&i) = self.inline.get(&key) {
            return Ok(i);
        }
        let i = self.placed_from_parts(&v["feature"], &v["placement"], "inline")?;
        self.inline.insert(key, i);
        Ok(i)
    }

    fn placed_from_parts(&mut self, feature: &Value, placement: &Value, label: &str) -> Result<usize, String> {
        let feature = self.configured(feature).map_err(|e| format!("{label}: {e}"))?;
        let list = placement.as_array().ok_or_else(|| format!("{label}: placement list missing"))?;
        let mut modifiers = Vec::with_capacity(list.len());
        for m in list {
            let modifier = match m["type"].as_str() {
                Some("minecraft:block_predicate_filter") => {
                    Modifier::BlockPredicate(predicate::parse(&m["predicate"], &self.tag_names, &mut self.pal).map_err(|e| format!("{label}: {e}"))?)
                }
                Some("minecraft:environment_scan") => {
                    let dy = match m["direction_of_search"].as_str() {
                        Some("up") => 1,
                        Some("down") => -1,
                        _ => return Err(format!("{label}: invalid environment scan direction")),
                    };
                    Modifier::EnvironmentScan {
                        dy,
                        target: predicate::parse(&m["target_condition"], &self.tag_names, &mut self.pal)?,
                        allowed: match m.get("allowed_search_condition") {
                            Some(pred) => predicate::parse(pred, &self.tag_names, &mut self.pal)?,
                            None => predicate::BlockPredicate::True,
                        },
                        steps: m["max_steps"].as_i64().ok_or("environment scan steps")? as i32,
                    }
                }
                Some("minecraft:count_on_every_layer") => Modifier::CountOnEveryLayer {
                    count: parse_int_provider(&m["count"])?,
                    empty_blocks: [self.pal.block("minecraft:water"), self.pal.block("minecraft:lava")],
                    bedrock: self.pal.block("minecraft:bedrock"),
                },
                _ => parse_modifier(m).map_err(|e| format!("{label}: {e}"))?,
            };
            modifiers.push(modifier);
        }
        let is_fanout = |m: &Modifier| {
            matches!(
                m,
                Modifier::Count(_)
                    | Modifier::CountOnEveryLayer { .. }
                    | Modifier::Cuboid { .. }
                    | Modifier::NoiseThresholdCount { .. }
                    | Modifier::NoiseBasedCount { .. }
                    | Modifier::RandomlySelected(_)
            )
        };
        let single_output = !modifiers.iter().any(is_fanout);
        let count_then_single = !modifiers.is_empty()
            && matches!(
                modifiers[0],
                Modifier::Count(_)
                    | Modifier::NoiseThresholdCount { .. }
                    | Modifier::NoiseBasedCount { .. }
            )
            && !modifiers[1..].iter().any(is_fanout);
        self.placed.push(PlacedFeature {
            modifiers,
            feature,
            single_output,
            count_then_single,
        });
        Ok(self.placed.len() - 1)
    }

    /// Builds the tree block schemas on first use, so decorations without trees keep their palette.
    fn ensure_tree_states(&mut self) -> Result<(), String> {
        if self.tree_states.is_none() {
            let wanted = tree::state::tree_wanted_blocks(self.bundle);
            self.tree_states = Some(tree::state::TreeStates::build(&self.bundle["blockProps"], &wanted, &mut self.pal)?);
        }
        Ok(())
    }

    /// Configured feature from a name or an inline object (overlay overrides bundled).
    fn configured(&mut self, v: &Value) -> Result<Configured, String> {
        let bundle = self.bundle;
        let overlay = self.overlay;
        let cfg = match v.as_str() {
            Some(name) => {
                let norm = crate::datapack::normalize_id(name);
                if let Some(c) = overlay.and_then(|o| o.feature.get(&norm)) {
                    c
                } else {
                    let c = &bundle["configured"][&norm];
                    if c.is_null() {
                        return Err(format!("configured feature {norm} not bundled"));
                    }
                    c
                }
            }
            None => v,
        };
        let ty = cfg["type"].as_str().ok_or_else(|| format!("configured feature without type: {cfg}"))?;
        let tn = &self.tag_names;
        match ty {
            "minecraft:ore" => Ok(Configured::Ore(self.ore(cfg)?)),
            "minecraft:scattered_ore" => {
                let ore = self.ore(cfg)?;
                Ok(Configured::ScatteredOre(extra::ScatteredOre {
                    targets: ore.targets,
                    size: ore.size,
                    discard_chance_on_air_exposure: ore.discard_chance_on_air_exposure,
                }))
            }
            "minecraft:replace_single_block" => {
                let mut targets = Vec::new();
                for t in cfg["targets"].as_array().ok_or("replace_single_block targets")? {
                    let test = parse_predicate(&t["target"], &self.tag_names, &mut self.pal)?;
                    let state = state_provider::state_of(&t["state"], &mut self.pal)?;
                    targets.push(Target { test, state });
                }
                Ok(Configured::ReplaceBlock(extra::ReplaceBlock { targets }))
            }
            "minecraft:netherrack_replace_blobs" => Ok(Configured::ReplaceBlobs(extra::ReplaceBlobs::compile(cfg, &mut self.pal)?)),
            "minecraft:delta_feature" => Ok(Configured::Delta(extra::Delta::compile(cfg, &mut self.pal)?)),
            "minecraft:block_pile" => {
                let p = provider_value(bundle, overlay, &cfg["state_provider"]);
                Ok(Configured::BlockPile(extra::BlockPile::compile(p, tn, &mut self.pal)?))
            }
            "minecraft:fill_layer" => Ok(Configured::FillLayer(extra::FillLayer::compile(cfg, &mut self.pal)?)),
            "minecraft:void_start_platform" => Ok(Configured::VoidStartPlatform(extra::VoidStartPlatform::compile(&mut self.pal))),
            "minecraft:end_island" => Ok(Configured::EndIsland(extra::EndIsland::compile(&mut self.pal))),
            "minecraft:end_platform" => Ok(Configured::EndPlatform(extra::EndPlatform::compile(&mut self.pal))),
            "minecraft:end_podium" => Ok(Configured::EndPodium(extra::EndPodium::compile(cfg, &mut self.pal))),
            "minecraft:end_gateway" => Ok(Configured::EndGateway(extra::EndGateway::compile(cfg, &mut self.pal))),
            "minecraft:end_spike" => Ok(Configured::EndSpike(extra::EndSpike::compile(cfg, &mut self.pal)?)),
            "minecraft:chorus_plant" => Ok(Configured::ChorusPlant(extra::ChorusPlant::compile(&mut self.pal))),
            "minecraft:bonus_chest" => Ok(Configured::BonusChest(extra::BonusChest::compile(&mut self.pal))),
            "minecraft:projected_random_patchy_square" => {
                let block_v = provider_value(bundle, overlay, &cfg["block"]);
                Ok(Configured::ProjectedRandomPatchySquare(extra::ProjectedRandomPatchySquare::compile(
                    cfg, block_v, tn, &mut self.pal,
                )?))
            }
            "minecraft:single_block_pillar" => {
                let block_v = provider_value(bundle, overlay, &cfg["block"]);
                let block = state_provider::parse(block_v, tn, &mut self.pal)?;
                let can_replace = match cfg.get("can_replace") {
                    Some(v) => predicate::parse(v, tn, &mut self.pal)?,
                    None => predicate::BlockPredicate::True,
                };
                let dy = match cfg["direction"].as_str() {
                    Some("up") => 1,
                    Some("down") => -1,
                    _ => return Err("single_block_pillar direction must be up or down".into()),
                };
                let chance_to_continue = cfg.get("chance_to_continue").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                let cap_feature = match cfg.get("cap_feature") {
                    Some(v) if !v.is_null() => Some(self.placed_ref(v)?),
                    _ => None,
                };
                Ok(Configured::SingleBlockPillar(extra::SingleBlockPillar {
                    block,
                    can_replace,
                    dy,
                    chance_to_continue,
                    cap_feature,
                }))
            }
            "minecraft:stepped_column_cluster" => {
                let block_v = provider_value(bundle, overlay, &cfg["block"]);
                Ok(Configured::SteppedColumnCluster(Box::new(extra::SteppedColumnCluster {
                    block: state_provider::parse(block_v, tn, &mut self.pal)?,
                    continue_through: predicate::parse(&cfg["continue_through"], tn, &mut self.pal)?,
                    can_replace: predicate::parse(&cfg["can_replace"], tn, &mut self.pal)?,
                    cannot_place_on: block_set(&cfg["cannot_place_on"], tn, &mut self.pal)?,
                    cluster_reach: parse_int_provider(&cfg["cluster_reach"])?,
                    column_count: parse_int_provider(&cfg["column_count"])?,
                    column_reach: parse_int_provider(&cfg["column_reach"])?,
                    height: parse_int_provider(&cfg["height"])?,
                })))
            }
            "minecraft:bamboo" => Ok(Configured::Bamboo(bamboo::Bamboo::compile(
                cfg["probability"].as_f64().filter(|p| (0.0..=1.0).contains(p)).ok_or("bamboo probability")? as f32,
                tn, &mut self.pal,
            )?)),
            "minecraft:block_blob" => Ok(Configured::BlockBlob(block_blob::BlockBlob {
                state: state_provider::state_of(&cfg["state"], &mut self.pal)?,
                can_place_on: predicate::parse(&cfg["can_place_on"], tn, &mut self.pal)?,
            })),
            "minecraft:freeze_top_layer" => Ok(Configured::Freeze(freeze::Freeze::compile(tn, &mut self.pal)?)),
            "minecraft:vines" => Ok(Configured::Vines(vines::Vines::compile(&mut self.pal)?)),
            "minecraft:lake" => Ok(Configured::Lake(Box::new(lake::Lake {
                fluid: state_provider::parse(provider_value(bundle, overlay, &cfg["fluid"]), tn, &mut self.pal)?,
                barrier: state_provider::parse(provider_value(bundle, overlay, &cfg["barrier"]), tn, &mut self.pal)?,
                can_place: predicate::parse(&cfg["can_place_feature"], tn, &mut self.pal)?,
                replace_fluid: predicate::parse(&cfg["can_replace_with_air_or_fluid"], tn, &mut self.pal)?,
                replace_barrier: predicate::parse(&cfg["can_replace_with_barrier"], tn, &mut self.pal)?,
                cave_air: self.pal.default_state("minecraft:cave_air"),
                ice: self.pal.default_state("minecraft:ice"),
                water: self.pal.block("minecraft:water"),
            }))),
            "minecraft:spike" => Ok(Configured::Spike(spike::Spike {
                state: state_provider::state_of(&cfg["state"], &mut self.pal)?,
                on: predicate::parse(&cfg["can_place_on"], tn, &mut self.pal)?,
                replace: predicate::parse(&cfg["can_replace"], tn, &mut self.pal)?,
            })),
            "minecraft:underwater_magma" => Ok(Configured::UnderwaterMagma(underwater_magma::UnderwaterMagma {
                floor_range: cfg["floor_search_range"].as_i64().ok_or("floor_search_range")? as i32,
                radius: cfg["placement_radius_around_floor"].as_i64().ok_or("placement_radius_around_floor")? as i32,
                probability: cfg["placement_probability_per_valid_position"].as_f64().ok_or("placement probability")? as f32,
                water: self.pal.block("minecraft:water"),
                magma: self.pal.default_state("minecraft:magma_block"),
            })),
            "minecraft:iceberg" => Ok(Configured::Iceberg(iceberg::Iceberg {
                state: state_provider::state_of(&cfg["state"], &mut self.pal)?,
                sea_level: self.sea_level,
                air: self.pal.default_state("minecraft:air"),
                water: self.pal.default_state("minecraft:water"),
                snow_block: self.pal.default_state("minecraft:snow_block"),
                water_block: self.pal.block("minecraft:water"),
                snow_block_id: self.pal.block("minecraft:snow_block"),
                ice_block: self.pal.block("minecraft:ice"),
                snow_layer: self.pal.block("minecraft:snow"),
                packed_ice: self.pal.block("minecraft:packed_ice"),
                blue_ice: self.pal.block("minecraft:blue_ice"),
            })),
            "minecraft:coral_tree" => Ok(Configured::Coral(coral::Coral::Tree(self.placed_ref(&cfg["feature"])?))),
            "minecraft:coral_claw" => Ok(Configured::Coral(coral::Coral::Claw(self.placed_ref(&cfg["feature"])?))),
            "minecraft:geode" => Ok(Configured::Geode(Box::new(geode::Geode::compile(cfg, self)?))),
            "minecraft:multiface_growth" => Ok(Configured::Multiface(Box::new(multiface::Multiface::compile(cfg, self)?))),
            "minecraft:monster_room" => Ok(Configured::MonsterRoom(monster_room::MonsterRoom::compile(&mut self.pal, tn)?)),
            "minecraft:root_system" => Ok(Configured::RootSystem(root_system::RootSystem::compile(cfg, self)?)),
            "minecraft:speleothem" => Ok(Configured::Speleothem(speleothem::Speleothem::compile(cfg, self)?)),
            "minecraft:speleothem_cluster" => Ok(Configured::SpeleothemCluster(speleothem_cluster::SpeleothemCluster::compile(cfg, self)?)),
            "minecraft:large_dripstone" => Ok(Configured::LargeDripstone(large_dripstone::LargeDripstone::compile(cfg, self)?)),
            "minecraft:fossil" => Ok(Configured::Fossil(fossil::Fossil::compile(cfg, self)?)),
            "minecraft:template" => Ok(Configured::Template(structure_template::TemplateFeature::compile(cfg, self)?)),
            "minecraft:sculk_patch" => Ok(Configured::SculkPatch(Box::new(sculk_patch::SculkPatch::compile(cfg, self)?))),
            "minecraft:disk" => Ok(Configured::Disk(Disk {
                state: state_provider::parse(&cfg["state_provider"], tn, &mut self.pal)?,
                target: predicate::parse(&cfg["target"], tn, &mut self.pal)?,
                radius: parse_int_provider(&cfg["radius"])?,
                half_height: cfg["half_height"].as_i64().ok_or("half_height")? as i32,
            })),
            "minecraft:spring_feature" => {
                let fluid = cfg["state"]["id"].as_str().ok_or("spring state")?;
                let state = spring::legacy_state(fluid, &mut self.pal);
                let valid = block_set(&cfg["valid_blocks"], tn, &mut self.pal)?;
                Ok(Configured::Spring(Spring {
                    state,
                    requires_block_below: cfg["requires_block_below"].as_bool().unwrap_or(true),
                    rock_count: cfg["rock_count"].as_i64().unwrap_or(4) as i32,
                    hole_count: cfg["hole_count"].as_i64().unwrap_or(1) as i32,
                    valid,
                }))
            }
            "minecraft:block_column" => {
                let mut layers = Vec::new();
                for l in cfg["layers"].as_array().ok_or("layers")? {
                    layers.push(Layer {
                        height: parse_int_provider(&l["height"])?,
                        state: state_provider::parse(provider_value(bundle, overlay, &l["provider"]), tn, &mut self.pal)?,
                    });
                }
                Ok(Configured::BlockColumn(BlockColumn {
                    layers,
                    direction: direction_of(cfg["direction"].as_str().ok_or("direction")?)?,
                    allowed: predicate::parse(&cfg["allowed_placement"], tn, &mut self.pal)?,
                    prioritize_tip: cfg["prioritize_tip"].as_bool().unwrap_or(false),
                }))
            }
            "minecraft:blue_ice" => Ok(Configured::BlueIce(BlueIce {
                sea_level: self.sea_level,
                blue_ice: self.pal.default_state("minecraft:blue_ice"),
                water_block: self.pal.block("minecraft:water"),
                packed_block: self.pal.block("minecraft:packed_ice"),
                ice_block: self.pal.block("minecraft:ice"),
                blue_block: self.pal.block("minecraft:blue_ice"),
            })),
            "minecraft:random_boolean_selector" => Ok(Configured::RandomBoolean {
                on_true: self.placed_ref(&cfg["feature_true"])?,
                on_false: self.placed_ref(&cfg["feature_false"])?,
            }),
            "minecraft:random_selector" => {
                let mut entries = Vec::new();
                for entry in cfg["features"].as_array().ok_or("selector features")? {
                    entries.push((self.placed_ref(&entry["feature"])?, entry["chance"].as_f64().ok_or("selector chance")? as f32));
                }
                Ok(Configured::RandomSelector { entries, default: self.placed_ref(&cfg["default"])? })
            }
            "minecraft:simple_random_selector" => {
                let mut list = Vec::new();
                for f in cfg["features"].as_array().ok_or("features")? {
                    list.push(self.placed_ref(f)?);
                }
                if list.is_empty() {
                    return Err("simple_random_selector without features".into());
                }
                Ok(Configured::SimpleRandom(list))
            }
            "minecraft:weighted_random_selector" => {
                let mut entries = Vec::new();
                for e in cfg["features"].as_array().ok_or("features")? {
                    let weight = e["weight"].as_i64().ok_or("weight")? as i32;
                    entries.push((self.placed_ref(&e["data"])?, weight));
                }
                let total: i32 = entries.iter().map(|e| e.1).sum();
                if total <= 0 {
                    return Err("weighted_random_selector without weight".into());
                }
                Ok(Configured::WeightedRandom { entries, total })
            }
            "minecraft:simple_block" => {
                let provider = provider_value(bundle, overlay, &cfg["to_place"]);
                if let Some(decoration) = coral::Decoration::compile(provider, bundle, &mut self.pal)? {
                    return Ok(Configured::CoralDecoration(decoration));
                }
                let mut names = Vec::new();
                vegetation::provider_names(provider, &mut names)?;
                for n in &names {
                    if vegetation::kind_of_name(n).is_none() {
                        return Err(format!("simple_block places {n}, which is not ported"));
                    }
                }
                Ok(Configured::SimpleBlock(simple_block::SimpleBlock {
                    catalyst: names.iter().any(|name| name == "minecraft:sculk_catalyst").then(|| self.pal.block("minecraft:sculk_catalyst")),
                    to_place: state_provider::parse(provider, tn, &mut self.pal)?,
                    schedule_tick: cfg["schedule_tick"].as_bool().unwrap_or(false),
                }))
            }
            "minecraft:no_op" => Ok(Configured::NoOp),
            "minecraft:overlay" => {
                let mut list = Vec::new();
                if let Some(features) = cfg["features"].as_array() {
                    for feature in features {
                        list.push(self.placed_ref(feature)?);
                    }
                } else {
                    list.push(self.placed_ref(&cfg["features"])?);
                }
                Ok(Configured::Overlay(list))
            }
            "minecraft:vegetation_patch" | "minecraft:waterlogged_vegetation_patch" => {
                let ground = state_provider::parse(provider_value(bundle, overlay, &cfg["ground_state"]), tn, &mut self.pal)?;
                let replaceable = block_set(&cfg["replaceable"], tn, &mut self.pal)?;
                let vegetation = self.placed_ref(&cfg["vegetation_feature"])?;
                let inward = match cfg["surface"].as_str() {
                    Some("floor") => -1,
                    Some("ceiling") => 1,
                    _ => return Err("invalid cave surface".into()),
                };
                let probability = |key: &str| cfg[key].as_f64().map(|p| p as f32).ok_or_else(|| key.to_owned());
                let water = (ty == "minecraft:waterlogged_vegetation_patch").then(|| self.pal.default_state("minecraft:water"));
                Ok(Configured::VegetationPatch(vegetation_patch::VegetationPatch {
                    ground, replaceable, vegetation, inward, water,
                    depth: parse_int_provider(&cfg["depth"])?,
                    extra_bottom: probability("extra_bottom_block_chance")?,
                    vertical_range: cfg["vertical_range"].as_i64().ok_or("vertical_range")? as i32,
                    vegetation_chance: probability("vegetation_chance")?,
                    radius: parse_int_provider(&cfg["xz_radius"])?,
                    extra_edge: probability("extra_edge_column_chance")?,
                }))
            }
            "minecraft:random_neighbor_spread" => Ok(Configured::RandomNeighborSpread {
                provider: state_provider::parse(provider_value(bundle, overlay, &cfg["block"]), tn, &mut self.pal)?,
                neighbors: block_set(&cfg["accepted_neighbors"], tn, &mut self.pal)?,
                replaceable: predicate::parse(&cfg["can_replace"], tn, &mut self.pal)?,
                attempts: parse_int_provider(&cfg["attempts"])?,
                xz: parse_int_provider(&cfg["xz_offset"])?,
                y: parse_int_provider(&cfg["y_offset"])?,
            }),
            "minecraft:huge_fungus" => {
                let base = state_provider::state_of(&cfg["valid_base_block"], &mut self.pal)?;
                let hat = state_provider::state_of(&cfg["hat_state"], &mut self.pal)?;
                let wart = self.pal.block("minecraft:nether_wart_block");
                let vines = (self.pal.block_of()[hat as usize] == wart).then(|| {
                    let body = self.pal.default_state("minecraft:weeping_vines_plant");
                    let heads = ["23", "24", "25"].map(|age| self.pal.state_from_parts("minecraft:weeping_vines", &[("age", age)]));
                    (body, heads)
                });
                Ok(Configured::HugeFungus(huge_fungus::HugeFungus {
                    base: self.pal.block_of()[base as usize],
                    stem: state_provider::state_of(&cfg["stem_state"], &mut self.pal)?,
                    hat, vines,
                    decor: state_provider::state_of(&cfg["decor_state"], &mut self.pal)?,
                    air: self.pal.default_state("minecraft:air"),
                    replaceable: predicate::parse(&cfg["replaceable_blocks"], tn, &mut self.pal)?,
                    planted: cfg["planted"].as_bool().unwrap_or(false),
                }))
            }
            "minecraft:sequence" => {
                let mut list = Vec::new();
                for f in cfg["features"].as_array().ok_or("features")? {
                    list.push(self.placed_ref(f)?);
                }
                Ok(Configured::Sequence(list))
            }
            "minecraft:huge_red_mushroom" => Ok(Configured::HugeMushroom(huge_mushroom::HugeMushroom::compile(
                huge_mushroom::Kind::Red,
                cfg,
                tn,
                &mut self.pal,
            )?)),
            "minecraft:huge_brown_mushroom" => Ok(Configured::HugeMushroom(huge_mushroom::HugeMushroom::compile(
                huge_mushroom::Kind::Brown,
                cfg,
                tn,
                &mut self.pal,
            )?)),
            "minecraft:tree" | "minecraft:fallen_tree" => {
                self.ensure_tree_states()?;
                if self.pale_moss_patch.is_none() && cfg["decorators"].as_array().is_some_and(|decorators| {
                    decorators.iter().any(|d| d["type"] == "minecraft:pale_moss")
                }) {
                    self.pale_moss_patch = Some(self.configured_named("minecraft:pale_moss_patch")?);
                }
                let states = self.tree_states.as_ref().expect("tree states");
                let mut tc = tree::TreeCompile { states, pal: &mut self.pal, tag_names: &self.tag_names, providers: &bundle["blockStateProviders"] };
                if ty == "minecraft:tree" {
                    Ok(Configured::Tree(tree::TreeFeature::compile(cfg, &mut tc).map_err(|e| format!("tree: {e}"))?))
                } else {
                    Ok(Configured::FallenTree(tree::fallen::FallenTree::compile(cfg, &mut tc)?))
                }
            }
            other => Err(format!("configured feature {other} is not ported")),
        }
    }

    fn ore(&mut self, cfg: &Value) -> Result<OreFeature, String> {
        let mut targets = Vec::new();
        for t in cfg["targets"].as_array().ok_or("targets")? {
            let test = parse_predicate(&t["target"], &self.tag_names, &mut self.pal)?;
            let state = state_provider::state_of(&t["state"], &mut self.pal)?;
            targets.push(Target { test, state });
        }
        Ok(OreFeature {
            targets,
            size: cfg["size"].as_i64().ok_or("size")? as i32,
            discard_chance_on_air_exposure: cfg["discard_chance_on_air_exposure"].as_f64().unwrap_or(0.0) as f32,
            fast_replace: None,
        })
    }
}

fn provider_value<'a>(bundle: &'a Value, overlay: Option<&'a crate::datapack::WorldgenOverlay>, value: &'a Value) -> &'a Value {
    if let Some(name) = value.as_str() {
        let norm = crate::datapack::normalize_id(name);
        if let Some(v) = overlay.and_then(|o| o.block_state_provider.get(&norm)) {
            return v;
        }
        if let Some(v) = bundle["blockStateProviders"].get(&norm) {
            return v;
        }
    }
    value
}

fn block_set(value: &Value, tags: &[String], pal: &mut Palette) -> Result<predicate::BlockPredicate, String> {
    let v = if let Some(tag) = value.as_str().and_then(|s| s.strip_prefix('#')) {
        serde_json::json!({"type": "minecraft:matching_block_tag", "tag": tag})
    } else {
        serde_json::json!({"type": "minecraft:matching_blocks", "blocks": value})
    };
    predicate::parse(&v, tags, pal)
}

/// Zero-cost hook executed before biome features in each decoration step (used by structures).
pub(crate) trait StepPlacer {
    #[allow(clippy::too_many_arguments)]
    fn place_step(
        &self,
        step: usize,
        cx: i32,
        cz: i32,
        min_y: i32,
        max_y: i32,
        decoration_seed: i64,
        sea_level: i32,
        region: &mut Region<'_>,
        global_to_pal: &[u16],
        pal_to_global: &[u16],
    );
}

pub(crate) struct NoStepPlacer;

impl StepPlacer for NoStepPlacer {
    #[inline]
    fn place_step(
        &self,
        _step: usize,
        _cx: i32,
        _cz: i32,
        _min_y: i32,
        _max_y: i32,
        _decoration_seed: i64,
        _sea_level: i32,
        _region: &mut Region<'_>,
        _global_to_pal: &[u16],
        _pal_to_global: &[u16],
    ) {
    }
}

impl Decorator {
    /// Compiles the decoration of `o` for the top-level placed features `allow` accepts.
    pub fn new(o: &Overworld, allow: &dyn Fn(&str) -> bool) -> Result<Self, String> {
        Self::new_from(bundle(), o, allow)
    }

    /// Like [`Decorator::new`] with an explicit feature bundle (`features.json` layout). The tree golden bundles
    /// synthetic placed features with matching biome lists (`tools/noise-golden/make_tree_golden.js`).
    pub fn new_from(bundle: &Value, o: &Overworld, allow: &dyn Fn(&str) -> bool) -> Result<Self, String> {
        Self::compile_decoration(bundle, o, None, allow, false, false)
    }

    pub(crate) fn production(o: &Overworld, allow: &dyn Fn(&str) -> bool) -> Result<Self, String> {
        Self::compile_decoration(bundle(), o, None, allow, true, false)
    }

    /// Placed features [`Decorator::vanilla_with_extra_states`] left out, as `name: error`.
    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    fn compile_decoration(
        bundle: &Value,
        o: &Overworld,
        overlay: Option<&crate::datapack::WorldgenOverlay>,
        allow: &dyn Fn(&str) -> bool,
        full_order: bool,
        lenient: bool,
    ) -> Result<Self, String> {
        let biome_names: Vec<String> = o.biome_names().to_vec();
        let block_tags = flat::merged_block_tags(bundle, overlay)?;

        let mut c = Compiler {
            bundle,
            overlay,
            pal: Palette::new(o.interner().names(), o.interner().defaults().clone()),
            tag_names: region::tag_names(&block_tags),
            sea_level: o.sea_level(),
            placed: Vec::new(),
            named: HashMap::new(),
            inline: HashMap::new(),
            tree_states: None,
            pale_moss_patch: None,
        };

        // Production preserves FeatureSorter indices even when a feature cannot yet execute.
        let mut excluded = HashMap::new();
        let mut failed: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        let mut biome_lists: Vec<Vec<Vec<usize>>> = Vec::with_capacity(biome_names.len());
        for name in &biome_names {
            let steps = overlay
                .and_then(|ov| ov.biome.get(name))
                .and_then(|v| v["features"].as_array())
                .or_else(|| bundle["biomes"][name].as_array())
                .ok_or_else(|| format!("biome {name} not bundled"))?;
            let mut lists = Vec::with_capacity(steps.len());
            for step in steps {
                let mut ids = Vec::new();
                for f in step.as_array().unwrap() {
                    let f_raw = f.as_str().unwrap();
                    let f = crate::datapack::normalize_id(f_raw);
                    let compiled = if !allow(&f) {
                        None
                    } else if lenient {
                        if failed.contains_key(&f) {
                            None
                        } else {
                            match c.placed_named(&f) {
                                Ok(id) => Some(id),
                                Err(e) => {
                                    failed.insert(f.clone(), e);
                                    None
                                }
                            }
                        }
                    } else {
                        Some(c.placed_named(&f)?)
                    };
                    if let Some(id) = compiled {
                        ids.push(id);
                    } else if full_order {
                        let index = *excluded.entry(f).or_insert_with(|| {
                            let index = c.placed.len();
                            c.placed.push(PlacedFeature {
                                modifiers: Vec::new(),
                                feature: Configured::Unported,
                                single_output: true,
                                count_then_single: false,
                            });
                            index
                        });
                        ids.push(index);
                    }
                }
                lists.push(ids);
            }
            biome_lists.push(lists);
        }

        // Feature order per step (FeatureSorter over the filtered biome lists).
        let steps = sorter::build_features_per_step(&biome_lists)?;

        // Biome membership tables.
        let placed_count = c.placed.len();
        let num_steps = DECORATION_STEPS.max(steps.len());
        assert!(biome_names.len() <= 256, "biome count {} exceeds 256-bit step mask", biome_names.len());
        let mut placed_in_biome = vec![vec![false; placed_count]; biome_names.len()];
        let mut step_biome_mask = vec![vec![[0u128; 2]; placed_count]; num_steps];
        for (b, lists) in biome_lists.iter().enumerate() {
            let word = b >> 7;
            let bit = 1u128 << (b & 127);
            for (s, ids) in lists.iter().enumerate() {
                for &p in ids {
                    placed_in_biome[b][p] = true;
                    step_biome_mask[s][p][word] |= bit;
                }
            }
        }

        let mut dec = finish(c, &block_tags, o.min_y(), o.height(), steps, placed_in_biome, step_biome_mask, HashMap::new())?;
        dec.level_random = Some(o.root_random().from_hash_of("minecraft:worldgen_region_random").fork_positional());
        dec.skipped = failed.into_iter().map(|(name, e)| format!("{name}: {e}")).collect();
        Ok(dec)
    }

    /// Full vanilla decoration plus pre-interned extra global block states (e.g. structure states).
    pub(crate) fn vanilla_with_extra_states(
        o: &Overworld,
        overlay: Option<&crate::datapack::WorldgenOverlay>,
        extra_global_states: &[u16],
    ) -> Result<Self, String> {
        let bundle = bundle();
        let biome_names: Vec<String> = o.biome_names().to_vec();
        let block_tags = flat::merged_block_tags(bundle, overlay)?;

        let mut c = Compiler {
            bundle,
            overlay,
            pal: Palette::new(o.interner().names(), o.interner().defaults().clone()),
            tag_names: region::tag_names(&block_tags),
            sea_level: o.sea_level(),
            placed: Vec::new(),
            named: HashMap::new(),
            inline: HashMap::new(),
            tree_states: None,
            pale_moss_patch: None,
        };

        let mut excluded = HashMap::new();
        let mut failed: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        let mut biome_lists: Vec<Vec<Vec<usize>>> = Vec::with_capacity(biome_names.len());
        for name in &biome_names {
            let steps = overlay
                .and_then(|ov| ov.biome.get(name))
                .and_then(|v| v["features"].as_array())
                .or_else(|| bundle["biomes"][name].as_array())
                .ok_or_else(|| format!("biome {name} not bundled"))?;
            let mut lists = Vec::with_capacity(steps.len());
            for step in steps {
                let mut ids = Vec::new();
                for f in step.as_array().unwrap() {
                    let f = crate::datapack::normalize_id(f.as_str().unwrap());
                    let compiled = if failed.contains_key(&f) {
                        None
                    } else {
                        match c.placed_named(&f) {
                            Ok(id) => Some(id),
                            Err(e) => {
                                failed.insert(f.clone(), e);
                                None
                            }
                        }
                    };
                    if let Some(id) = compiled {
                        ids.push(id);
                    } else {
                        let index = *excluded.entry(f).or_insert_with(|| {
                            let index = c.placed.len();
                            c.placed.push(PlacedFeature {
                                modifiers: Vec::new(),
                                feature: Configured::Unported,
                                single_output: true,
                                count_then_single: false,
                            });
                            index
                        });
                        ids.push(index);
                    }
                }
                lists.push(ids);
            }
            biome_lists.push(lists);
        }

        // Pre-intern all extra global states at the tail of `c.pal` (existing feature palette IDs stay unchanged).
        let b = &rine_data::init().blocks;
        for &gst in extra_global_states {
            let formatted = b.format_state(gst);
            c.pal.intern(&formatted);
        }

        let steps = sorter::build_features_per_step(&biome_lists)?;
        let placed_count = c.placed.len();
        let num_steps = DECORATION_STEPS.max(steps.len());
        assert!(biome_names.len() <= 256, "biome count {} exceeds 256-bit step mask", biome_names.len());
        let mut placed_in_biome = vec![vec![false; placed_count]; biome_names.len()];
        let mut step_biome_mask = vec![vec![[0u128; 2]; placed_count]; num_steps];
        for (b_idx, lists) in biome_lists.iter().enumerate() {
            let word = b_idx >> 7;
            let bit = 1u128 << (b_idx & 127);
            for (s, ids) in lists.iter().enumerate() {
                for &p in ids {
                    placed_in_biome[b_idx][p] = true;
                    step_biome_mask[s][p][word] |= bit;
                }
            }
        }

        let mut dec = finish(c, &block_tags, o.min_y(), o.height(), steps, placed_in_biome, step_biome_mask, HashMap::new())?;
        let mut global_to_pal = vec![u16::MAX; b.states.len()];
        let mut pal_to_global = vec![0u16; dec.palette.len()];
        for (pi, name) in dec.palette.iter().enumerate() {
            let gst = b.parse_state(name).unwrap_or_else(|| {
                let base = name.split('[').next().unwrap_or(name);
                b.default_state(base)
            });
            pal_to_global[pi] = gst;
            if (gst as usize) < global_to_pal.len() && global_to_pal[gst as usize] == u16::MAX {
                global_to_pal[gst as usize] = pi as u16;
            }
        }
        dec.global_to_pal = global_to_pal;
        dec.pal_to_global = pal_to_global;
        dec.level_random = Some(o.root_random().from_hash_of("minecraft:worldgen_region_random").fork_positional());
        dec.skipped = failed.into_iter().map(|(name, e)| format!("{name}: {e}")).collect();
        Ok(dec)
    }

    /// Vanilla `FlatLevelGeneratorSettings.adjustGenerationSettings` decorator.
    /// Returns `(Decorator, terrain_layers)` where non-motion-blocking layers are `None` in
    /// `terrain_layers` and scheduled as `FillLayerFeature` at `TOP_LAYER_MODIFICATION` (step 10).
    pub(crate) fn for_flat(
        seed: i64,
        flat_spec: &crate::datapack::FlatWorldSpec,
        overlay: Option<&crate::datapack::WorldgenOverlay>,
        extra_global_states: &[u16],
    ) -> Result<(Self, Vec<Option<u16>>), String> {
        let bundle = bundle();
        let block_tags = flat::merged_block_tags(bundle, overlay)?;
        let motion_set: std::collections::HashSet<&str> = block_tags
            .get("minecraft:blocks_motion_in_heightmap")
            .map(|v| v.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let defaults: HashMap<String, String> = bundle["defaults"]
            .as_object()
            .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default();
        let mut c = Compiler {
            bundle,
            overlay,
            pal: Palette::new(&["minecraft:air".to_string()], defaults),
            tag_names: region::tag_names(&block_tags),
            sea_level: -63,
            placed: Vec::new(),
            named: HashMap::new(),
            inline: HashMap::new(),
            tree_states: None,
            pale_moss_patch: None,
        };
        let mut lists: Vec<Vec<usize>> = vec![Vec::new(); DECORATION_STEPS];
        let mut excluded: HashMap<String, usize> = HashMap::new();
        let mut failed: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
        let mut push_feature = |step: usize, f_raw: &str| {
            let f = crate::datapack::normalize_id(f_raw);
            let compiled = if failed.contains_key(&f) {
                None
            } else {
                c.placed_named(&f).map(Some).unwrap_or_else(|e| {
                    failed.insert(f.clone(), e);
                    None
                })
            };
            let idx = compiled.unwrap_or_else(|| {
                *excluded.entry(f).or_insert_with(|| {
                    let index = c.placed.len();
                    c.placed.push(PlacedFeature { modifiers: Vec::new(), feature: Configured::Unported, single_output: true, count_then_single: false });
                    index
                })
            });
            if step >= lists.len() { lists.resize_with(step + 1, Vec::new); }
            lists[step].push(idx);
        };
        if flat_spec.lakes {
            push_feature(2, "minecraft:lake_lava_underground");
            push_feature(2, "minecraft:lake_lava_surface");
        }
        let void_gen = flat_spec.layers.iter().all(|s| crate::datapack::normalize_id(s.split('[').next().unwrap_or(s)) == "minecraft:air");
        let biome_norm = crate::datapack::normalize_id(&flat_spec.biome);
        if (!void_gen || biome_norm == "minecraft:the_void") && flat_spec.features {
            if let Some(steps_arr) = overlay
                .and_then(|ov| ov.biome.get(&biome_norm))
                .and_then(|v| v["features"].as_array())
                .or_else(|| bundle["biomes"][&biome_norm].as_array())
            {
                for (step_idx, step_val) in steps_arr.iter().enumerate() {
                    if step_idx == 3 || step_idx == 4 || (flat_spec.lakes && step_idx == 2) { continue; }
                    if let Some(arr) = step_val.as_array() {
                        for f in arr {
                            if let Some(fname) = f.as_str() { push_feature(step_idx, fname); }
                        }
                    }
                }
            }
        }
        let max_layers = flat_spec.layers.len().min(flat_spec.chunk_height.max(0) as usize);
        let mut terrain_layers: Vec<Option<u16>> = Vec::with_capacity(max_layers);
        for (i, layer_str) in flat_spec.layers.iter().take(max_layers).enumerate() {
            let norm = if layer_str.contains(':') { layer_str.clone() } else { format!("minecraft:{layer_str}") };
            let st = if norm.contains('[') { c.pal.intern(&norm) } else { c.pal.default_state(&norm) };
            let blk_name = c.pal.block_name(c.pal.block_of()[st as usize]);
            if c.pal.fluid_of()[st as usize] != state::Fluid::Empty || motion_set.contains(blk_name) {
                terrain_layers.push(Some(st));
            } else {
                terrain_layers.push(None);
                let fill_idx = c.placed.len();
                c.placed.push(PlacedFeature { modifiers: Vec::new(), feature: Configured::FillLayer(extra::FillLayer::from_parts(i as i32, st)), single_output: true, count_then_single: false });
                lists[10].push(fill_idx);
            }
        }
        let b = &rine_data::init().blocks;
        for &gst in extra_global_states { c.pal.intern(&b.format_state(gst)); }
        let biome_lists = vec![lists];
        let steps = sorter::build_features_per_step(&biome_lists)?;
        let placed_count = c.placed.len();
        let num_steps = DECORATION_STEPS.max(steps.len());
        let mut placed_in_biome = vec![vec![false; placed_count]; 1];
        let mut step_biome_mask = vec![vec![[0u128; 2]; placed_count]; num_steps];
        for (s, ids) in biome_lists[0].iter().enumerate() {
            for &p in ids { placed_in_biome[0][p] = true; step_biome_mask[s][p][0] |= 1u128; }
        }
        let mut dec = finish(c, &block_tags, flat_spec.chunk_min_y, flat_spec.chunk_height, steps, placed_in_biome, step_biome_mask, HashMap::new())?;
        let mut global_to_pal = vec![u16::MAX; b.states.len()];
        let mut pal_to_global = vec![0u16; dec.palette.len()];
        for (pi, name) in dec.palette.iter().enumerate() {
            let gst = b.parse_state(name).unwrap_or_else(|| b.default_state(name.split('[').next().unwrap_or(name)));
            pal_to_global[pi] = gst;
            if (gst as usize) < global_to_pal.len() && global_to_pal[gst as usize] == u16::MAX { global_to_pal[gst as usize] = pi as u16; }
        }
        dec.global_to_pal = global_to_pal;
        dec.pal_to_global = pal_to_global;
        dec.level_random = Some(
            crate::random::AnyRng::new_xoroshiro(seed)
                .fork_positional()
                .from_hash_of("minecraft:worldgen_region_random")
                .fork_positional(),
        );
        dec.skipped = failed.into_iter().map(|(name, e)| format!("{name}: {e}")).collect();
        Ok((dec, terrain_layers))
    }

    /// Compiles only the named configured features (`minecraft:oak`, ...) for single-feature placement on
    /// the live world. The palette is `palette_names` in the given order (the live state ids, so a live
    /// state id is a palette index), `defaults` maps block names to their default state strings.
    /// Features are placed with `place_grower`; they run in the overworld height range.
    pub fn new_growers(palette_names: &[String], defaults: HashMap<String, String>, growers: &[&str]) -> Result<Self, String> {
        Self::new_live_features(palette_names, defaults, growers, None)
    }

    pub fn new_bone_meal(palette_names: &[String], defaults: HashMap<String, String>, growers: &[&str], biome_names: &[String]) -> Result<Self, String> {
        Self::new_live_features(palette_names, defaults, growers, Some(biome_names))
    }

    /// Compiles every bundled configured feature plus standard non-overworld/utility features
    /// for live `/place feature <id> [pos]` execution.
    pub fn new_all_configured(palette_names: &[String], defaults: HashMap<String, String>) -> Result<Self, String> {
        let bundle = bundle();
        let block_tags: HashMap<String, Vec<String>> = bundle["blockTags"]
            .as_object()
            .ok_or("blockTags")?
            .iter()
            .map(|(k, v)| (k.clone(), v.as_array().unwrap().iter().map(|b| b.as_str().unwrap().to_string()).collect()))
            .collect();
        let mut c = Compiler {
            bundle,
            overlay: None,
            pal: Palette::new(palette_names, defaults),
            tag_names: region::tag_names(&block_tags),
            sea_level: 63,
            placed: Vec::new(),
            named: HashMap::new(),
            inline: HashMap::new(),
            tree_states: None,
            pale_moss_patch: None,
        };
        let mut grower_ids = HashMap::new();
        if let Some(map) = bundle["configured"].as_object() {
            for name in map.keys() {
                if let Ok(idx) = c.configured_named(name) {
                    grower_ids.insert(name.clone(), idx);
                }
            }
        }
        // Standard vanilla configured features not present in overworld biome lists.
        for (name, spec) in flat::BUILTIN_EXTRA_CONFIGURED {
            if !grower_ids.contains_key(*name) {
                if let Ok(val) = serde_json::from_str::<Value>(spec) {
                    if let Ok(idx) = c.placed_from_parts(&val, &Value::Array(Vec::new()), name) {
                        grower_ids.insert((*name).to_string(), idx);
                    }
                }
            }
        }
        finish(c, &block_tags, OVERWORLD_MIN_Y, OVERWORLD_HEIGHT, Vec::new(), Vec::new(), Vec::new(), grower_ids)
    }

    /// Compiles a single inline configured feature JSON object for `/place feature {type:...} [pos]`.
    pub fn new_inline(palette_names: &[String], defaults: HashMap<String, String>, cfg: &Value) -> Result<Self, String> {
        let bundle = bundle();
        let block_tags: HashMap<String, Vec<String>> = bundle["blockTags"]
            .as_object()
            .ok_or("blockTags")?
            .iter()
            .map(|(k, v)| (k.clone(), v.as_array().unwrap().iter().map(|b| b.as_str().unwrap().to_string()).collect()))
            .collect();
        let mut c = Compiler {
            bundle,
            overlay: None,
            pal: Palette::new(palette_names, defaults),
            tag_names: region::tag_names(&block_tags),
            sea_level: 63,
            placed: Vec::new(),
            named: HashMap::new(),
            inline: HashMap::new(),
            tree_states: None,
            pale_moss_patch: None,
        };
        let idx = c.placed_from_parts(cfg, &Value::Array(Vec::new()), "inline")?;
        let mut grower_ids = HashMap::new();
        grower_ids.insert("inline".to_string(), idx);
        finish(c, &block_tags, OVERWORLD_MIN_Y, OVERWORLD_HEIGHT, Vec::new(), Vec::new(), Vec::new(), grower_ids)
    }

    /// Compiles every bundled placed feature (`bundle["placed"]`) for direct live placement
    /// (used by Jigsaw `FeaturePoolElement`, `BonusChestFeature`, and `/place feature`).
    pub fn for_all_placed_features() -> Result<Self, String> {
        let bundle = bundle();
        let block_tags: HashMap<String, Vec<String>> = bundle["blockTags"]
            .as_object()
            .ok_or("blockTags")?
            .iter()
            .map(|(k, v)| (k.clone(), v.as_array().unwrap().iter().map(|b| b.as_str().unwrap().to_string()).collect()))
            .collect();
        let defaults: HashMap<String, String> = bundle["defaults"]
            .as_object()
            .map(|o| o.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default();
        let mut c = Compiler {
            bundle,
            overlay: None,
            pal: Palette::new(&["minecraft:air".to_string()], defaults),
            tag_names: region::tag_names(&block_tags),
            sea_level: 63,
            placed: Vec::new(),
            named: HashMap::new(),
            inline: HashMap::new(),
            tree_states: None,
            pale_moss_patch: None,
        };
        let mut grower_ids = HashMap::new();
        if let Some(placed_obj) = bundle["placed"].as_object() {
            for name in placed_obj.keys() {
                if let Ok(idx) = c.placed_named(name) {
                    grower_ids.insert(name.clone(), idx);
                }
            }
        }
        // Also register configured-only features (such as `minecraft:bonus_chest`) not already in `placed`.
        if let Some(cfg_obj) = bundle["configured"].as_object() {
            for name in cfg_obj.keys() {
                if !grower_ids.contains_key(name) {
                    if let Ok(idx) = c.configured_named(name) {
                        grower_ids.insert(name.clone(), idx);
                    }
                }
            }
        }
        finish(c, &block_tags, OVERWORLD_MIN_Y, OVERWORLD_HEIGHT, Vec::new(), Vec::new(), Vec::new(), grower_ids)
    }

    fn new_live_features(
        palette_names: &[String], defaults: HashMap<String, String>, growers: &[&str],
        biome_names: Option<&[String]>,
    ) -> Result<Self, String> {
        let bundle = bundle();
        let block_tags: HashMap<String, Vec<String>> = bundle["blockTags"]
            .as_object()
            .ok_or("blockTags")?
            .iter()
            .map(|(k, v)| (k.clone(), v.as_array().unwrap().iter().map(|b| b.as_str().unwrap().to_string()).collect()))
            .collect();
        let mut c = Compiler {
            bundle,
            overlay: None,
            pal: Palette::new(palette_names, defaults),
            tag_names: region::tag_names(&block_tags),
            sea_level: 63,
            placed: Vec::new(),
            named: HashMap::new(),
            inline: HashMap::new(),
            tree_states: None,
            pale_moss_patch: None,
        };
        let mut grower_ids = HashMap::new();
        for &g in growers {
            grower_ids.insert(g.to_string(), c.configured_named(g)?);
        }
        let mut bone_meal_flowers = Vec::new();
        if let Some(biomes) = biome_names {
            let name = "minecraft:grass_bonemeal";
            grower_ids.insert(name.to_owned(), c.placed_named(name)?);
            for biome in biomes {
                let mut choices = Vec::new();
                if let Some(features) = bundle["boneMealFeatures"][biome].as_array() {
                    for feature in features {
                        let name = feature.as_str().ok_or("bone meal feature name")?;
                        let index = match grower_ids.get(name) {
                            Some(&index) => index,
                            None => {
                                let index = c.configured_named(name)?;
                                grower_ids.insert(name.to_owned(), index);
                                index
                            }
                        };
                        choices.push(index);
                    }
                }
                bone_meal_flowers.push(choices);
            }
        }
        let mut out = finish(c, &block_tags, OVERWORLD_MIN_Y, OVERWORLD_HEIGHT, Vec::new(), Vec::new(), Vec::new(), grower_ids)?;
        out.bone_meal_flowers = bone_meal_flowers;
        Ok(out)
    }

    pub fn bone_meal_flowers(&self, biome: u8) -> &[usize] {
        self.bone_meal_flowers.get(biome as usize).map_or(&[], Vec::as_slice)
    }

    pub fn moss_carpet_topper(&self, region: &mut Region, pos: region::Pos, state: u16) -> Option<u16> {
        let carpet = self.tags.veg.moss_carpet.as_ref()?;
        if !carpet.is_base(state) { return None; }
        carpet.topper(region, pos, None)
    }

    pub fn moss_carpet_update(&self, region: &Region, pos: region::Pos, state: u16, air: u16) -> u16 {
        self.tags.veg.moss_carpet.as_ref().map_or(state, |carpet| carpet.update_shape(region, pos, state, air))
    }

    /// Whether a grower of that name was compiled.
    pub fn has_grower(&self, name: &str) -> bool {
        self.grower_ids.contains_key(name)
    }

    /// Index of a compiled grower, for `place_grower_at` (resolve once, place many times).
    pub fn grower_index(&self, name: &str) -> Option<usize> {
        self.grower_ids.get(name).copied()
    }

    /// `foliageRadius()` of a compiled huge mushroom grower.
    pub fn grower_mushroom_radius(&self, name: &str) -> Option<i32> {
        match &self.placed[*self.grower_ids.get(name)?].feature {
            Configured::HugeMushroom(m) => Some(m.foliage_radius()),
            _ => None,
        }
    }

    /// `TreeGrower.getMinimumHeight` input: the trunk base height of a compiled tree grower.
    pub fn grower_base_height(&self, name: &str) -> Option<i32> {
        match &self.placed[*self.grower_ids.get(name)?].feature {
            Configured::Tree(t) => Some(t.trunk.base_height),
            _ => None,
        }
    }

    /// Block tags and block-state predicates of this palette.
    pub fn tags(&self) -> &Tags {
        &self.tags
    }

    /// A region for `place_grower` over the nine chunks around `(cx, cz)` in raster order (see
    /// `Region::for_growers`). Blocks are palette ids of this decorator's palette.
    pub fn grower_region(&self, cx: i32, cz: i32, blocks: Vec<Vec<u16>>) -> Region<'_> {
        Region::for_growers(&self.tags, self.min_y, self.height, cx, cz, blocks)
    }

    /// Places a compiled grower (`ConfiguredFeature.place`) at `pos`, returns the result of `TreeFeature.place`
    /// (or the feature's result). Writes go to the region; start a log first to read them back.
    /// `None` when the grower is not compiled.
    pub fn place_grower(&self, name: &str, region: &mut Region, rng: &mut WorldgenRng, pos: (i32, i32, i32)) -> Option<bool> {
        let p = *self.grower_ids.get(name)?;
        Some(self.place_grower_at(p, region, rng, pos))
    }

    /// `place_grower` by the index from `grower_index`: no name lookup per call.
    pub fn place_grower_at(&self, index: usize, region: &mut Region, rng: &mut WorldgenRng, pos: (i32, i32, i32)) -> bool {
        self.run_placed(index, region, rng, pos, None)
    }


    /// Output palette (overworld palette followed by the feature states).
    pub fn palette(&self) -> &[String] {
        &self.palette
    }

    /// Worldgen heightmaps (`WORLD_SURFACE_WG`, `OCEAN_FLOOR_WG`) of a chunk, from its terrain-end blocks.
    /// Compute them once per proto chunk, before any decoration writes into it.
    pub fn wg_heights(&self, chunk: &ChunkBlocks) -> WgHeights {
        heightmap::wg_heights(&chunk.blocks, &self.tags, self.min_y, self.height)
    }

    /// Decorates the centre chunk of the 3x3 `chunks` (raster order, centre at index 4). Writes
    /// from the centre may land in all nine chunks; the nine are updated in place. `wg` holds the
    /// terrain-end worldgen heights of the nine chunks (`wg_heights` of their protos).
    pub fn decorate(&self, o: &Overworld, seed: i64, cx: i32, cz: i32, chunks: &mut [ChunkBlocks], wg: &[WgHeights]) -> Result<Vec<(region::Pos, u16)>, String> {
        Ok(self.decorate_window(o, seed, cx, cz, chunks, wg, &mut Vec::new(), &mut Default::default()))
    }

    /// Decorates a chunk window and returns its block ticks, fluid ticks and post-processing positions.
    pub fn decorate_with_effects(&self, o: &Overworld, seed: i64, cx: i32, cz: i32, chunks: &mut [ChunkBlocks], wg: &[WgHeights]) -> region::DecorationEffects {
        self.decorate_window_with_effects(o, seed, cx, cz, chunks, wg, &mut Vec::new(), &mut Default::default())
    }

    pub(crate) fn decorate_window(
        &self, o: &Overworld, seed: i64, cx: i32, cz: i32, chunks: &mut [ChunkBlocks], wg: &[WgHeights],
        final_heights: &mut Vec<i32>,
        block_entities: &mut region::WindowBlockEntities,
    ) -> Vec<(region::Pos, u16)> {
        self.decorate_window_with_effects(o, seed, cx, cz, chunks, wg, final_heights, block_entities).block_ticks
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn decorate_window_packed<P: StepPlacer>(
        &self,
        o: &Overworld,
        seed: i64,
        cx: i32,
        cz: i32,
        chunks: &mut [ChunkBlocks],
        wg: [Arc<[i32; 512]>; 9],
        final_heights: &mut Option<[Box<[i32; 1024]>; 9]>,
        block_entities: &mut region::WindowBlockEntities,
        entities: Option<&mut region::WindowEntities>,
        placer: Option<&P>,
        presence: Option<[u128; 2]>,
        max_ocean_floor_wg: i32,
    ) -> Vec<(region::Pos, u16)> {
        self.decorate_window_with_effects_packed(
            o, seed, cx, cz, chunks, wg, final_heights, block_entities, entities, placer, presence, max_ocean_floor_wg,
        )
        .block_ticks
    }

    fn decorate_window_with_effects(
        &self,
        o: &Overworld,
        seed: i64,
        cx: i32,
        cz: i32,
        chunks: &mut [ChunkBlocks],
        wg: &[WgHeights],
        final_heights: &mut Vec<i32>,
        block_entities: &mut region::WindowBlockEntities,
    ) -> region::DecorationEffects {
        assert_eq!(wg.len(), 9, "region needs the 3x3 worldgen heights");
        let wg_packed: [Arc<[i32; 512]>; 9] = std::array::from_fn(|i| {
            let mut arr = [0i32; 512];
            arr[..256].copy_from_slice(&wg[i][0]);
            arr[256..512].copy_from_slice(&wg[i][1]);
            Arc::new(arr)
        });
        let mut fin_packed = if final_heights.is_empty() {
            None
        } else {
            Some(std::array::from_fn(|i| {
                let mut arr = Box::new([0i32; 1024]);
                arr.copy_from_slice(&final_heights[i * 1024..(i + 1) * 1024]);
                arr
            }))
        };
        let effects = self.decorate_window_with_effects_packed::<NoStepPlacer>(
            o,
            seed,
            cx,
            cz,
            chunks,
            wg_packed,
            &mut fin_packed,
            block_entities,
            None,
            None,
            None,
            i32::MAX,
        );
        if let Some(fin) = fin_packed {
            if final_heights.len() == 9 * 1024 {
                for (j, f) in fin.iter().enumerate() {
                    final_heights[j * 1024..(j + 1) * 1024].copy_from_slice(&f[..]);
                }
            } else {
                final_heights.clear();
                final_heights.reserve(9 * 1024);
                for f in fin {
                    final_heights.extend_from_slice(&f[..]);
                }
            }
        }
        effects
    }

    #[allow(clippy::too_many_arguments)]
    fn decorate_window_with_effects_packed<P: StepPlacer>(
        &self,
        o: &Overworld,
        seed: i64,
        cx: i32,
        cz: i32,
        chunks: &mut [ChunkBlocks],
        wg: [Arc<[i32; 512]>; 9],
        final_heights: &mut Option<[Box<[i32; 1024]>; 9]>,
        block_entities: &mut region::WindowBlockEntities,
        mut entities: Option<&mut region::WindowEntities>,
        placer: Option<&P>,
        presence: Option<[u128; 2]>,
        max_ocean_floor_wg: i32,
    ) -> region::DecorationEffects {
        let presence = presence.unwrap_or_else(|| present_biomes_mask(chunks));
        let mut region = Region::new_packed(
            &self.tags,
            &self.placed_in_biome,
            &self.placed_biome_mask,
            presence,
            self.all_biomes_in_mask,
            max_ocean_floor_wg,
            o,
            self.min_y,
            self.height,
            cx,
            cz,
            chunks,
            wg,
            final_heights.take(),
            entities.as_deref_mut(),
        );
        region.block_entities = std::mem::take(block_entities);
        if let Some(rng) = self.level_random.as_ref().map(|factory| factory.at(cx * 16, 0, cz * 16)) {
            region.set_level_random(WorldgenRng::direct_any(rng));
        }

        let mut rng = WorldgenRng::new(0);
        let origin_x = cx * 16;
        let origin_z = cz * 16;
        let decoration_seed = rng.set_decoration_seed(seed, origin_x, origin_z);
        let origin_y = self.min_y;
        let max_y = self.min_y + self.height - 1;

        for (step, list) in self.step_entries.iter().enumerate() {
            if let Some(p) = placer {
                if !self.global_to_pal.is_empty() {
                    p.place_step(
                        step,
                        cx,
                        cz,
                        self.min_y,
                        max_y,
                        decoration_seed,
                        o.sea_level(),
                        &mut region,
                        &self.global_to_pal,
                        &self.pal_to_global,
                    );
                }
            }
            for &(index, p, mask) in list {
                if ((presence[0] & mask[0]) | (presence[1] & mask[1])) == 0 {
                    continue;
                }
                rng.set_feature_seed(decoration_seed, index, step as i32);
                self.run_placed(p, &mut region, &mut rng, (origin_x, origin_y, origin_z), Some(p));
            }
        }

        // Only the block ids change here. The palette of the output is `palette()` (the overworld palette
        // plus the feature states); callers read the chunks with that palette, so it is not cloned per call.
        let (effects, out) = region.finish_window(block_entities, entities, final_heights);
        for (dst, src) in chunks.iter_mut().zip(out) {
            dst.blocks = src;
        }
        effects
    }

    /// `FeaturePlacer.place` for placed feature `p`: the modifier stack, then the configured feature at
    /// every position that survives it. `top` is the feature the `biome` filter checks (`biomeCheck`).
    fn run_placed(&self, p: usize, region: &mut Region, rng: &mut WorldgenRng, origin: (i32, i32, i32), top: Option<usize>) -> bool {
        let pf = &self.placed[p];
        if pf.modifiers.is_empty() {
            return self.place_configured(p, region, rng, origin);
        }
        if pf.single_output {
            let mut pos = origin;
            for modifier in &pf.modifiers {
                let mut output = None;
                placement::modify_with(modifier, region, rng, pos, top, |q| output = Some(q));
                let Some(q) = output else { return false };
                pos = q;
            }
            return self.place_configured(p, region, rng, pos);
        }
        if pf.count_then_single {
            let count = match &pf.modifiers[0] {
                Modifier::Count(provider) => placement::sample_int(provider, rng),
                Modifier::NoiseThresholdCount { level, below, above } => {
                    let noise = crate::overworld::biome::biome_info_noise(origin.0 as f64 / 200.0, origin.2 as f64 / 200.0) as f64;
                    if noise < *level { *below } else { *above }
                }
                Modifier::NoiseBasedCount { ratio, factor, offset } => {
                    let noise = crate::overworld::biome::biome_info_noise(origin.0 as f64 / *factor, origin.2 as f64 / *factor) as f64;
                    ((noise + *offset) * *ratio as f64).ceil() as i32
                }
                _ => unreachable!("guarded by count_then_single"),
            };
            let rest = &pf.modifiers[1..];
            let mut placed_any = false;
            if rest.is_empty() {
                for _ in 0..count {
                    placed_any |= self.place_configured(p, region, rng, origin);
                }
            } else {
                for _ in 0..count {
                    let mut pos = origin;
                    let mut ok = true;
                    for modifier in rest {
                        let mut output = None;
                        placement::modify_with(modifier, region, rng, pos, top, |q| output = Some(q));
                        let Some(q) = output else {
                            ok = false;
                            break;
                        };
                        pos = q;
                    }
                    if ok {
                        placed_any |= self.place_configured(p, region, rng, pos);
                    }
                }
            }
            return placed_any;
        }
        let mut placed_any = false;
        let stack_base = region.run_stack.len();
        region.run_stack.push((origin, 0));
        while region.run_stack.len() > stack_base {
            let Some((pos, mi)) = region.run_stack.pop() else { break };
            if mi == pf.modifiers.len() {
                placed_any |= self.place_configured(p, region, rng, pos);
                continue;
            }
            let mut out = std::mem::take(&mut region.run_out);
            out.clear();
            placement::modify(&pf.modifiers[mi], region, rng, pos, top, &mut out);
            let next = mi + 1;
            for &q in out.iter().rev() {
                region.run_stack.push((q, next));
            }
            region.run_out = out;
        }
        placed_any
    }

    /// `ConfiguredFeature.place` for the configured feature of placed feature `p`.
    fn place_configured(&self, p: usize, region: &mut Region, rng: &mut WorldgenRng, pos: (i32, i32, i32)) -> bool {
        match &self.placed[p].feature {
            Configured::Unported => false,
            Configured::Ore(f) => f.place(region, rng, pos),
            Configured::ScatteredOre(f) => f.place(region, rng, pos),
            Configured::ReplaceBlock(f) => f.place(region, rng, pos),
            Configured::ReplaceBlobs(f) => f.place(region, rng, pos),
            Configured::Delta(f) => f.place(region, rng, pos),
            Configured::BlockPile(f) => f.place(region, rng, pos),
            Configured::FillLayer(f) => f.place(region, pos),
            Configured::VoidStartPlatform(f) => f.place(region, pos),
            Configured::EndIsland(f) => f.place(region, rng, pos),
            Configured::EndPlatform(f) => f.place(region, pos),
            Configured::EndPodium(f) => f.place(region, pos),
            Configured::EndGateway(f) => f.place(region, pos),
            Configured::EndSpike(f) => f.place(region, rng, pos),
            Configured::ChorusPlant(f) => f.place(region, rng, pos),
            Configured::BonusChest(f) => f.place(region, rng, pos),
            Configured::ProjectedRandomPatchySquare(f) => f.place(region, rng, pos),
            Configured::SingleBlockPillar(f) => {
                f.place(region, rng, pos, |cap, r, rng, q| self.run_placed(cap, r, rng, q, None))
            }
            Configured::SteppedColumnCluster(f) => f.place(region, rng, pos),
            Configured::Disk(f) => f.place(region, rng, pos),
            Configured::Lake(f) => f.place(region, rng, pos),
            Configured::Spike(f) => f.place(region, rng, pos),
            Configured::UnderwaterMagma(f) => f.place(region, rng, pos),
            Configured::Iceberg(f) => f.place(region, rng, pos),
            Configured::Coral(f) => f.place(region, rng, pos, |p, level, rng, pos| self.run_placed(p, level, rng, pos, None)),
            Configured::CoralDecoration(f) => f.place(region, rng, pos),
            Configured::Geode(f) => f.place(region, rng, pos),
            Configured::Multiface(f) => f.place(region, rng, pos),
            Configured::MonsterRoom(f) => f.place(region, rng, pos),
            Configured::RootSystem(f) => f.place(self, region, rng, pos),
            Configured::Speleothem(f) => f.place(region, rng, pos),
            Configured::SpeleothemCluster(f) => f.place(region, rng, pos),
            Configured::LargeDripstone(f) => f.place(region, rng, pos),
            Configured::Fossil(f) => f.place(region, rng, pos),
            Configured::Template(f) => f.place(region, rng, pos),
            Configured::SculkPatch(f) => f.place(region, rng, pos),
            Configured::Spring(f) => f.place(region, pos),
            Configured::BlockColumn(f) => f.place(region, rng, pos),
            Configured::BlueIce(f) => f.place(region, rng, pos),
            Configured::RandomBoolean { on_true, on_false } => {
                let result = rng.next_bool();
                self.run_placed(if result { *on_true } else { *on_false }, region, rng, pos, None)
            }
            Configured::RandomSelector { entries, default } => {
                let next = entries.iter().find(|(_, chance)| rng.next_float() < *chance).map_or(*default, |&(next, _)| next);
                self.run_placed(next, region, rng, pos, None)
            }
            Configured::SimpleRandom(list) => {
                let index = rng.next_int_bound(list.len() as i32) as usize;
                self.run_placed(list[index], region, rng, pos, None)
            }
            Configured::WeightedRandom { entries, total } => {
                // WeightedList.getRandom: nextInt(totalWeight), then the first entry whose running sum exceeds it.
                let mut selection = rng.next_int_bound(*total);
                let mut chosen = entries[entries.len() - 1].0;
                for &(q, w) in entries {
                    selection -= w;
                    if selection < 0 {
                        chosen = q;
                        break;
                    }
                }
                self.run_placed(chosen, region, rng, pos, None)
            }
            Configured::Tree(t) => {
                let env = self.tree_env.as_ref().expect("tree env");
                let mut ctx = tree::Ctx::new(region, env, rng);
                ctx.decorator = Some(self);
                t.place(&mut ctx, pos)
            }
            Configured::FallenTree(t) => {
                let env = self.tree_env.as_ref().expect("tree env");
                let mut ctx = tree::Ctx::new(region, env, rng);
                t.place(&mut ctx, pos)
            }
            Configured::HugeMushroom(f) => f.place(region, rng, pos),
            Configured::HugeFungus(f) => f.place(region, rng, pos),
            Configured::VegetationPatch(f) => f.place(self, region, rng, pos),
            Configured::Overlay(list) => {
                let mut placed = false;
                for &child in list {
                    placed |= self.run_placed(child, region, rng, pos, None);
                }
                placed
            }
            Configured::NoOp => true,
            Configured::RandomNeighborSpread { provider, neighbors, replaceable, attempts, xz, y } => {
                use placement::sample_int;
                let state = provider.get(region, rng, pos.0, pos.1, pos.2);
                region.write(pos, state, 2);
                for _ in 0..sample_int(attempts, rng) {
                    let (x, y, z) = (pos.0 + sample_int(xz, rng), pos.1 + sample_int(y, rng), pos.2 + sample_int(xz, rng));
                    if replaceable.test(region, x, y, z)
                        && shape::DIRECTIONS.into_iter().filter(|&(dx, dy, dz)| neighbors.test(region, x + dx, y + dy, z + dz)).take(2).count() == 1
                    {
                        let state = provider.get(region, rng, x, y, z);
                        region.write((x, y, z), state, 2);
                    }
                }
                true
            }
            Configured::SimpleBlock(f) => f.place(region, rng, pos),
            Configured::Bamboo(f) => f.place(region, rng, pos),
            Configured::BlockBlob(f) => f.place(region, rng, pos),
            Configured::Freeze(f) => f.place(region, pos),
            Configured::Vines(f) => f.place(region, pos),
            Configured::Sequence(list) => {
                for &q in list {
                    if !self.run_placed(q, region, rng, pos, None) {
                        return false;
                    }
                }
                true
            }
        }
    }
}

const OVERWORLD_MIN_Y: i32 = -64;
const OVERWORLD_HEIGHT: i32 = 384;

/// Second half of the compile: tree tables, tags and fluid tables over the final palette.
#[allow(clippy::too_many_arguments)]
fn finish(
    mut c: Compiler<'_>,
    block_tags: &HashMap<String, Vec<String>>,
    min_y: i32,
    height: i32,
    steps: Vec<Vec<usize>>,
    placed_in_biome: Vec<Vec<bool>>,
    step_biome_mask: Vec<Vec<[u128; 2]>>,
    grower_ids: HashMap<String, usize>,
) -> Result<Decorator, String> {
    // Vegetation survival tables read the final palette (both half variants of the double plants included).
    let veg = vegetation::VegTable::build(&mut c.pal, &c.tag_names)?;
    let mut waterlogged = Vec::new();
    if c.placed.iter().any(|placed| matches!(&placed.feature, Configured::VegetationPatch(patch) if patch.water.is_some())) {
        for state in 0..c.pal.states().len() {
            let wet = c.pal.with_property(state as u16, "waterlogged", "true");
            waterlogged.push(wet.filter(|&wet| wet != state as u16));
        }
    }
    let mut tags = Tags::new(&c.pal, block_tags);
    tags.set_vegetation(veg);
    let pal_len = c.pal.states().len();
    for pf in &mut c.placed {
        if let Configured::Ore(ore) = &mut pf.feature {
            ore.compile_fast_table(&tags, pal_len);
        }
    }
    let step_entries: Vec<Vec<(i32, usize, [u128; 2])>> = steps
        .iter()
        .enumerate()
        .map(|(step, list)| {
            list.iter()
                .enumerate()
                .filter_map(|(index, &p)| {
                    if matches!(c.placed[p].feature, Configured::Unported) {
                        None
                    } else {
                        Some((index as i32, p, step_biome_mask[step][p]))
                    }
                })
                .collect()
        })
        .collect();
    // The tree tables cover the final palette: built after everything above that interns states.
    let tree_env = match c.tree_states.take() {
        Some(mut states) => {
            let air = c.pal.intern("minecraft:air");
            states.finish(&c.pal);
            Some(tree::TreeEnv { states, tags: tree::TreeTags::new(&tags)?, air })
        }
        None => None,
    };
    let all_biomes_in_mask = placed_in_biome.len() <= 256;
    let placed_count = c.placed.len();
    let mut placed_biome_mask = vec![[0u128; 2]; placed_count];
    for (b, row) in placed_in_biome.iter().enumerate() {
        if b < 256 {
            let w = b >> 7;
            let bit = 1u128 << (b & 127);
            for (p, &has) in row.iter().enumerate() {
                if has {
                    placed_biome_mask[p][w] |= bit;
                }
            }
        }
    }
    Ok(Decorator {
        palette: c.pal.states().to_vec(),
        tags,
        placed: c.placed,
        step_entries,
        placed_in_biome,
        placed_biome_mask,
        all_biomes_in_mask,
        min_y,
        height,
        tree_env,
        grower_ids,
        bone_meal_flowers: Vec::new(),
        pale_moss_patch: c.pale_moss_patch,
        waterlogged,
        level_random: None,
        skipped: Vec::new(),
        global_to_pal: Vec::new(),
        pal_to_global: Vec::new(),
    })
}

/// 256-bit mask of biomes present in a single chunk's quart grid.
#[inline]
pub(crate) fn chunk_biome_mask(biomes: &[u16]) -> [u128; 2] {
    let mut mask = [0u128; 2];
    for &b in biomes {
        let idx = b as usize;
        if idx < 256 {
            mask[idx >> 7] |= 1u128 << (idx & 127);
        }
    }
    mask
}

/// 256-bit mask of biomes present in the 3x3 chunks (`addVanillaDecorations`).
fn present_biomes_mask(chunks: &[ChunkBlocks]) -> [u128; 2] {
    let mut mask = [0u128; 2];
    for c in chunks {
        let m = chunk_biome_mask(&c.biomes);
        mask[0] |= m[0];
        mask[1] |= m[1];
    }
    mask
}
