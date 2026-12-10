//! /place (`PlaceCommand`): `feature`, `structure`, `jigsaw`, and `template`.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::game::cmd::{Commands, Ctx};
use crate::game::structures::LiveWorldAccess;
use crate::game::Game;
use rine_command::args::misc::IdOrInline;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use rine_worldgen::feature::block_entity::BlockEntityData;
use rine_worldgen::feature::region::{LiveRegion, Pos, Region};
use rine_worldgen::feature::rng::WorldgenRng;
use rine_worldgen::feature::Decorator;
use rine_worldgen::structure::template::StructureAccess;

pub fn register(c: &mut Commands) {
    c.exec("place feature feature", feature);
    c.exec("place feature feature pos", feature);
    c.exec("place structure structure", structure);
    c.exec("place structure structure pos", structure);
    c.exec("place jigsaw pool target max_depth", jigsaw);
    c.exec("place jigsaw pool target max_depth position", jigsaw);
    c.exec("place template template", template);
    c.exec("place template template pos", template);
    c.exec("place template template pos rotation", template);
    c.exec("place template template pos rotation mirror", template);
    c.exec("place template template pos rotation mirror integrity", template);
    c.exec("place template template pos rotation mirror integrity seed", template);
    c.exec("place template template pos rotation mirror integrity seed strict", template);
}

/// Block position from the optional `pos` argument (`getLoadedBlockPos`),
/// or the source position floored (`BlockPos.containing`).
fn pos_or_source(x: &Ctx, name: &str) -> CmdResult<[i32; 3]> {
    if x.has(name) {
        x.block_pos(name)
    } else {
        let p = x.src.pos;
        Ok([p[0].floor() as i32, p[1].floor() as i32, p[2].floor() as i32])
    }
}

/// `checkLoaded` over the chunk range `[min, max]` (inclusive) in `dim`.
fn check_loaded(x: &Ctx, dim: DimensionId, min: ChunkPos, max: ChunkPos) -> CmdResult<()> {
    let w = x.g.dim_world(dim);
    for cx in min.x..=max.x {
        for cz in min.z..=max.z {
            if !w.is_loaded(cx * 16, cz * 16) {
                return Err(CmdError::key("argument.pos.unloaded"));
            }
        }
    }
    Ok(())
}

fn chunk_of(p: [i32; 3]) -> ChunkPos {
    ChunkPos::new(p[0].div_euclid(16), p[2].div_euclid(16))
}

struct FeatureCache {
    dec: Decorator,
    pal_to_live: Vec<u16>,
    air: u16,
}

fn build_palette_inputs() -> (Vec<String>, HashMap<String, String>) {
    let blocks = &rine_data::get().blocks;
    let names: Vec<String> = (0..blocks.states.len() as u16).map(|id| blocks.format_state(id)).collect();
    let defaults: HashMap<String, String> = blocks
        .blocks
        .iter()
        .map(|b| (b.name.clone(), blocks.format_state(b.default_state as u16)))
        .collect();
    (names, defaults)
}

fn build_pal_to_live(dec: &Decorator) -> Vec<u16> {
    let blocks = &rine_data::get().blocks;
    let live_count = blocks.states.len();
    let mut map = Vec::with_capacity(dec.palette().len());
    for (i, name) in dec.palette().iter().enumerate() {
        if i < live_count {
            map.push(i as u16);
        } else {
            let gst = blocks.parse_state(name).unwrap_or_else(|| {
                let base = name.split('[').next().unwrap_or(name);
                blocks.default_state(base)
            });
            map.push(gst);
        }
    }
    map
}

fn feature_cache() -> Option<&'static FeatureCache> {
    static CACHE: OnceLock<Option<FeatureCache>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            let (names, defaults) = build_palette_inputs();
            let dec = Decorator::new_all_configured(&names, defaults).ok()?;
            let pal_to_live = build_pal_to_live(&dec);
            let air = rine_data::get().blocks.default_state("minecraft:air");
            Some(FeatureCache { dec, pal_to_live, air })
        })
        .as_ref()
}

fn block_entity_data_to_nbt(data: &BlockEntityData) -> Option<Tag> {
    let listener = || {
        Tag::compound()
            .with("selector", Tag::compound().with("tick", Tag::Long(-1)))
            .with("event_delay", Tag::Int(0))
    };
    Some(match data {
        BlockEntityData::Empty => return None,
        BlockEntityData::Loot { table, seed } => {
            let t = Tag::compound().with("LootTable", Tag::String(table.clone()));
            if *seed != 0 { t.with("LootTableSeed", Tag::Long(*seed)) } else { t }
        }
        BlockEntityData::Spawner { entity } => Tag::compound()
            .with("Delay", Tag::Short(20))
            .with("MinSpawnDelay", Tag::Short(200))
            .with("MaxSpawnDelay", Tag::Short(800))
            .with("SpawnCount", Tag::Short(4))
            .with("MaxNearbyEntities", Tag::Short(6))
            .with("RequiredPlayerRange", Tag::Short(16))
            .with("SpawnRange", Tag::Short(4))
            .with("SpawnData", Tag::compound().with("entity", Tag::compound().with("id", Tag::String(entity.clone()))))
            .with("SpawnPotentials", Tag::List(Vec::new())),
        BlockEntityData::Beehive { ticks_in_hive } => Tag::compound().with(
            "bees",
            Tag::List(
                ticks_in_hive
                    .iter()
                    .map(|&t| {
                        Tag::compound()
                            .with("entity_data", Tag::compound().with("id", Tag::String("minecraft:bee".into())))
                            .with("ticks_in_hive", Tag::Int(t))
                            .with("min_ticks_in_hive", Tag::Int(600))
                    })
                    .collect(),
            ),
        ),
        BlockEntityData::SculkCatalyst => Tag::compound().with("cursors", Tag::List(Vec::new())),
        BlockEntityData::SculkSensor => Tag::compound().with("last_vibration_frequency", Tag::Int(0)).with("listener", listener()),
        BlockEntityData::SculkShrieker => Tag::compound().with("warning_level", Tag::Int(0)).with("listener", listener()),
        BlockEntityData::PotentSulfur => Tag::compound().with("countdown", Tag::Int(-1)),
        BlockEntityData::EndGateway { exit, exact } => {
            let t = Tag::compound().with("exit_portal", Tag::IntArray(exit.to_vec()));
            if *exact { t.with("ExactTeleport", Tag::Byte(1)) } else { t }
        }
        BlockEntityData::RawNbt(bytes) => {
            let mut acc = rine_protocol::nbt::Accounter::unlimited();
            match rine_protocol::nbt::io::read(bytes, &mut acc) {
                Ok(mut t @ Tag::Compound(_)) => {
                    t.remove("id");
                    t.remove("x");
                    t.remove("y");
                    t.remove("z");
                    t
                }
                _ => return None,
            }
        }
    })
}

fn nbt_to_json(tag: &Tag) -> serde_json::Value {
    use serde_json::{Map, Number, Value};
    match tag {
        Tag::Byte(v) => Value::from(*v),
        Tag::Short(v) => Value::from(*v),
        Tag::Int(v) => Value::from(*v),
        Tag::Long(v) => Value::from(*v),
        Tag::Float(v) => Number::from_f64(*v as f64).map_or(Value::Null, Value::Number),
        Tag::Double(v) => Number::from_f64(*v).map_or(Value::Null, Value::Number),
        Tag::String(s) => Value::String(s.clone()),
        Tag::ByteArray(a) => Value::Array(a.iter().map(|&v| Value::from(v)).collect()),
        Tag::IntArray(a) => Value::Array(a.iter().map(|&v| Value::from(v)).collect()),
        Tag::LongArray(a) => Value::Array(a.iter().map(|&v| Value::from(v)).collect()),
        Tag::List(l) => Value::Array(l.iter().map(nbt_to_json).collect()),
        Tag::Compound(entries) => {
            let mut m = Map::with_capacity(entries.len());
            for (k, v) in entries {
                m.insert(k.clone(), nbt_to_json(v));
            }
            Value::Object(m)
        }
    }
}

struct LiveFeatureWorld<'a> {
    game: &'a mut Game,
    dim: DimensionId,
    pal_to_live: &'a [u16],
    air: u16,
}

impl LiveRegion for LiveFeatureWorld<'_> {
    fn block(&self, (x, y, z): Pos) -> u16 {
        self.game.dim_world(self.dim).get_block(x, y, z)
    }

    fn set(&mut self, (x, y, z): Pos, state: u16, _flags: u32) -> bool {
        if !(self.dim.min_y()..=self.dim.max_y()).contains(&y) {
            return false;
        }
        let live = self.pal_to_live.get(state as usize).copied().unwrap_or(self.air);
        self.game.dim_world_mut(self.dim).set_block(BlockPos::new(x, y, z), live);
        true
    }

    fn destroy(&mut self, (x, y, z): Pos) {
        if (self.dim.min_y()..=self.dim.max_y()).contains(&y) {
            self.game.dim_world_mut(self.dim).set_block(BlockPos::new(x, y, z), self.air);
        }
    }

    fn schedule(&mut self, _pos: Pos, _state: u16) {}

    fn set_block_entity(&mut self, pos: Pos, _type_id: &str, data: &BlockEntityData) {
        if let Some(nbt) = block_entity_data_to_nbt(data) {
            LiveWorldAccess::new_in(self.game, self.dim).set_block_entity(pos, nbt);
        }
    }
}

fn feature(x: &mut Ctx) -> CmdResult<i32> {
    let dim = x.src.dim_id();
    let pos = pos_or_source(x, "pos")?;
    let c = chunk_of(pos);
    check_loaded(x, dim, ChunkPos::new(c.x - 1, c.z - 1), ChunkPos::new(c.x + 1, c.z + 1))?;
    let holder = match x.arg("feature")? {
        Arg::IdOrInline(v) => v.clone(),
        _ => return Err(CmdError::key("commands.place.feature.failed")),
    };
    let seed = x.g.shared.config.seed ^ ((x.g.tick as i64).wrapping_mul(0x5DEECE66D));
    let mut rng = WorldgenRng::new(seed);
    let min_y = dim.min_y();
    let height = dim.max_y() - min_y + 1;

    match holder {
        IdOrInline::Id(raw_id) => {
            let id = if raw_id.contains(':') { raw_id } else { format!("minecraft:{raw_id}") };
            let Some(cache) = feature_cache() else {
                return Err(CmdError::key("commands.place.feature.failed"));
            };
            let Some(idx) = cache.dec.grower_index(&id) else {
                return Err(CmdError::key("commands.place.feature.failed"));
            };
            let placed = {
                let mut live = LiveFeatureWorld { game: x.g, dim, pal_to_live: &cache.pal_to_live, air: cache.air };
                let mut region = Region::live(cache.dec.tags(), min_y, height, &mut live);
                cache.dec.place_grower_at(idx, &mut region, &mut rng, (pos[0], pos[1], pos[2]))
            };
            if !placed {
                return Err(CmdError::key("commands.place.feature.failed"));
            }
            x.success(
                Text::tr(
                    "commands.place.feature.success",
                    vec![
                        Text::plain(id),
                        Text::plain(pos[0].to_string()),
                        Text::plain(pos[1].to_string()),
                        Text::plain(pos[2].to_string()),
                    ],
                ),
                true,
            );
            Ok(1)
        }
        IdOrInline::Inline(tag) => {
            let json = nbt_to_json(&tag);
            let (names, defaults) = build_palette_inputs();
            let Ok(dec) = Decorator::new_inline(&names, defaults, &json) else {
                return Err(CmdError::key("commands.place.feature.failed"));
            };
            let pal_to_live = build_pal_to_live(&dec);
            let air = rine_data::get().blocks.default_state("minecraft:air");
            let placed = {
                let mut live = LiveFeatureWorld { game: x.g, dim, pal_to_live: &pal_to_live, air };
                let mut region = Region::live(dec.tags(), min_y, height, &mut live);
                dec.place_grower_at(0, &mut region, &mut rng, (pos[0], pos[1], pos[2]))
            };
            if !placed {
                return Err(CmdError::key("commands.place.feature.failed"));
            }
            x.success(
                Text::tr(
                    "commands.place.feature.success.inline",
                    vec![
                        Text::plain(pos[0].to_string()),
                        Text::plain(pos[1].to_string()),
                        Text::plain(pos[2].to_string()),
                    ],
                ),
                true,
            );
            Ok(1)
        }
    }
}

fn structure(x: &mut Ctx) -> CmdResult<i32> {
    let dim = x.src.dim_id();
    let pos = pos_or_source(x, "pos")?;
    let raw_id = x.id("structure")?.to_string();
    let sid = if raw_id.contains(':') { raw_id } else { format!("minecraft:{raw_id}") };
    let cx = pos[0].div_euclid(16);
    let cz = pos[2].div_euclid(16);
    let seed = x.g.shared.config.seed;
    let ow = if dim == DimensionId::Overworld {
        x.g.world.generator.overworld().cloned()
    } else {
        None
    };
    let mut rng = rine_worldgen::structure::placement::large_feature_rng(seed, cx, cz);
    let start = {
        let access = crate::game::structures::LiveWorldAccess::new_in(x.g, dim);
        rine_worldgen::structure::engine::generate_structure_with_heights(
            &access,
            ow.as_deref(),
            &sid,
            seed,
            cx,
            cz,
            false,
            &mut rng,
        )
    };
    let Some(start) = start else {
        return Err(CmdError::key("commands.place.structure.failed"));
    };
    let min_c = ChunkPos::new(start.bb.min_x.div_euclid(16), start.bb.min_z.div_euclid(16));
    let max_c = ChunkPos::new(start.bb.max_x.div_euclid(16), start.bb.max_z.div_euclid(16));
    check_loaded(x, dim, min_c, max_c)?;
    let mut access = crate::game::structures::LiveWorldAccess::new_in(x.g, dim);
    let mut prng = rine_worldgen::random::Legacy::new(seed ^ ((cx as i64) << 32) ^ (cz as i64));
    for c_x in min_c.x..=max_c.x {
        for c_z in min_c.z..=max_c.z {
            let cbb = rine_worldgen::structure::geom::BoundingBox::chunk_box(
                c_x,
                c_z,
                dim.min_y(),
                dim.max_y(),
            );
            start.place_in_chunk(&mut access, cbb, &mut prng);
        }
    }
    x.success(
        Text::tr(
            "commands.place.structure.success",
            vec![
                Text::plain(sid),
                Text::plain(pos[0].to_string()),
                Text::plain(pos[1].to_string()),
                Text::plain(pos[2].to_string()),
            ],
        ),
        true,
    );
    Ok(1)
}

fn jigsaw(x: &mut Ctx) -> CmdResult<i32> {
    let dim = x.src.dim_id();
    let pos = pos_or_source(x, "position")?;
    let c = chunk_of(pos);
    check_loaded(x, dim, c, c)?;
    let pool = x.id("pool")?.to_string();
    let target = x.id("target")?.to_string();
    let max_depth = x.int("max_depth")?.clamp(1, 20);
    let mut rng = rine_worldgen::random::Legacy::new(x.g.shared.config.seed ^ (x.g.tick as i64));
    let mut access = crate::game::structures::LiveWorldAccess::new_in(x.g, dim);
    let Some((_, pieces)) = rine_worldgen::structure::jigsaw::add_pieces(
        &access,
        &pool,
        Some(&target),
        max_depth,
        (pos[0], pos[1], pos[2]),
        false,
        None,
        rine_worldgen::structure::jigsaw::MaxDistance { horizontal: 128, vertical: 128 },
        &rine_worldgen::structure::jigsaw::PoolAliasLookup::default(),
        rine_worldgen::structure::jigsaw::DimensionPadding::default(),
        rine_worldgen::structure::template::LiquidSettings::ApplyWaterlogging,
        &mut rng,
    ) else {
        return Err(CmdError::key("commands.place.jigsaw.failed"));
    };
    let inf = rine_worldgen::structure::geom::BoundingBox::infinite();
    for piece in &pieces {
        piece.element.place(
            &mut access,
            piece.pos,
            (pos[0], pos[1], pos[2]),
            piece.rotation,
            inf,
            &mut rng,
            piece.liquid_settings,
            false,
        );
    }
    x.success(
        Text::tr(
            "commands.place.jigsaw.success",
            vec![
                Text::plain(pos[0].to_string()),
                Text::plain(pos[1].to_string()),
                Text::plain(pos[2].to_string()),
            ],
        ),
        true,
    );
    Ok(1)
}

fn template(x: &mut Ctx) -> CmdResult<i32> {
    let dim = x.src.dim_id();
    let pos = pos_or_source(x, "pos")?;
    let id = x.id("template")?.to_string();
    let rot = if x.has("rotation") {
        rine_worldgen::structure::geom::Rotation::from_u8(x.enum_("rotation")?)
    } else {
        rine_worldgen::structure::geom::Rotation::None
    };
    let mirror = if x.has("mirror") {
        rine_worldgen::structure::geom::Mirror::from_u8(x.enum_("mirror")?)
    } else {
        rine_worldgen::structure::geom::Mirror::None
    };
    let integrity = if x.has("integrity") { x.float("integrity")?.clamp(0.0, 1.0) } else { 1.0 };
    let seed = if x.has("seed") { x.int("seed")? as i64 } else { x.g.tick as i64 };
    let strict = x.path().ends_with(" strict");
    let Some(tpl) = crate::game::structures::resolve_template(&x.g.shared.config.world_dir, &id) else {
        return Err(CmdError::tr("commands.place.template.invalid", vec![Text::plain(id)]));
    };
    let bb = rine_worldgen::structure::geom::template_bounding_box(
        (pos[0], pos[1], pos[2]),
        rot,
        (0, 0, 0),
        mirror,
        tpl.size,
    );
    check_loaded(
        x,
        dim,
        ChunkPos::new(bb.min_x.div_euclid(16), bb.min_z.div_euclid(16)),
        ChunkPos::new(bb.max_x.div_euclid(16), bb.max_z.div_euclid(16)),
    )?;
    let mut settings = rine_worldgen::structure::template::StructurePlaceSettings::default()
        .with_rotation(rot)
        .with_mirror(mirror);
    settings.known_shape = strict;
    if integrity < 1.0 {
        settings = settings.add_processor(rine_worldgen::structure::template::StructureProcessor::BlockRot {
            integrity,
            rottable: None,
        });
    }
    let mut rng = rine_worldgen::random::Legacy::new(seed);
    let strict_restore = if strict {
        let w = x.g.dim_world_mut(dim);
        let saved = (w.rs_mute, w.touched.len(), w.fluid_touched.len());
        w.rs_mute = true;
        Some(saved)
    } else {
        None
    };
    {
        let mut access = crate::game::structures::LiveWorldAccess::new_in(x.g, dim);
        rine_worldgen::structure::template::place_template(
            &tpl,
            &mut access,
            (pos[0], pos[1], pos[2]),
            (pos[0], pos[1], pos[2]),
            &settings,
            &mut rng,
        );
    }
    if let Some((prev_rs_mute, touched_len, fluid_touched_len)) = strict_restore {
        let w = x.g.dim_world_mut(dim);
        w.rs_mute = prev_rs_mute;
        w.touched.truncate(touched_len);
        w.fluid_touched.truncate(fluid_touched_len);
    }
    x.success(
        Text::tr(
            "commands.place.template.success",
            vec![
                Text::plain(id),
                Text::plain(pos[0].to_string()),
                Text::plain(pos[1].to_string()),
                Text::plain(pos[2].to_string()),
            ],
        ),
        true,
    );
    Ok(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_feature_cache_and_inline_nbt_conversion_work() {
        let _ = rine_data::init();
        let cache = feature_cache().expect("feature cache builds");
        assert!(cache.dec.has_grower("minecraft:ore_ancient_debris_large"));
        assert!(cache.dec.has_grower("minecraft:end_platform"));
        assert!(cache.dec.has_grower("minecraft:bonus_chest"));

        let snbt = Tag::compound()
            .with("type", Tag::String("minecraft:end_podium".into()))
            .with("active", Tag::Byte(1));
        let json = nbt_to_json(&snbt);
        let (names, defaults) = build_palette_inputs();
        let dec = Decorator::new_inline(&names, defaults, &json).expect("inline end_podium compiles");
        assert!(dec.has_grower("inline"));
    }
}
