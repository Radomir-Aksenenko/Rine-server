//! /locate (`LocateCommand`): structure, biome (unloaded + loaded terrain across all dimensions
//! via `BiomeSource.findClosestBiome3d`), and POI (`PoiManager.findClosestWithType`).

use super::brackets;
use crate::game::cmd::{Commands, Ctx};
use rine_command::args::misc::ResourceOrTag;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::{click_suggest, hover_text, Text};
use rine_world::poi::PoiType;

const STRUCTURE_REGISTRY: &str = "minecraft:worldgen/structure";
const BIOME_REGISTRY: &str = "minecraft:worldgen/biome";
const POI_REGISTRY: &str = "minecraft:point_of_interest_type";
const MAX_BIOME_RADIUS: i32 = 6400;
const BIOME_H_STEP: i32 = 32;
const BIOME_V_STEP: i32 = 64;
const POI_SEARCH_RADIUS: i32 = 256;

pub fn register(c: &mut Commands) {
    c.exec("locate structure structure", structure);
    c.exec("locate biome biome", biome);
    c.exec("locate poi poi", poi);
}

/// `ResourceOrTagArgument.Result.asPrintable`: `#tag` or the element id.
fn printable(r: &ResourceOrTag) -> String {
    if r.tag {
        format!("#{}", r.id)
    } else {
        r.id.clone()
    }
}

fn target(x: &Ctx, name: &str) -> CmdResult<ResourceOrTag> {
    match x.arg(name)? {
        Arg::ResourceOrTag(r) => Ok(r.clone()),
        _ => Err(CmdError::key("command.unknown.argument")),
    }
}

fn structure(x: &mut Ctx) -> CmdResult<i32> {
    let r = target(x, "structure")?;
    let query = printable(&r);
    let wanted = if r.tag {
        if let Some(members) = x.g.cs.datapack.tag_members(STRUCTURE_REGISTRY, &r.id) {
            let mut out = Vec::with_capacity(members.len());
            for m in members {
                let resolved = rine_worldgen::structure::engine::resolve_structure_query(m);
                if resolved.is_empty() {
                    out.push(m.clone());
                } else {
                    out.extend(resolved);
                }
            }
            out
        } else {
            rine_worldgen::structure::engine::resolve_structure_query(&query)
        }
    } else {
        rine_worldgen::structure::engine::resolve_structure_query(&query)
    };
    if wanted.is_empty() {
        return Err(CmdError::tr("commands.locate.structure.invalid", vec![Text::plain(query)]));
    }
    let src = x.src.pos;
    let origin = (src[0].floor() as i32, src[1].floor() as i32, src[2].floor() as i32);
    let dim = x.src.dim_id();
    let Some((found_id, pos)) = x.g.dim_world(dim).generator.locate_structure(&wanted, origin, 100) else {
        return Err(CmdError::tr("commands.locate.structure.not_found", vec![Text::plain(query)]));
    };
    let label = if r.tag { format!("{query} ({found_id})") } else { query };
    let dx = (pos.0 - origin.0) as f32;
    let dz = (pos.2 - origin.2) as f32;
    let dist = (dx * dx + dz * dz).sqrt().floor() as i32;
    let coords = locate_coords([pos.0, pos.1, pos.2], false);
    x.success(
        Text::tr("commands.locate.structure.success", vec![Text::plain(label), coords, Text::plain(dist.to_string())]),
        false,
    );
    Ok(dist)
}

fn poi_matches(r: &ResourceOrTag, dyn_members: Option<&[String]>, pt: PoiType) -> bool {
    if r.tag {
        if let Some(members) = dyn_members {
            return members.iter().any(|m| m == pt.id());
        }
        let bare = pt.id().strip_prefix("minecraft:").unwrap_or(pt.id());
        let tag = r.id.strip_prefix("minecraft:").unwrap_or(&r.id);
        rine_data::get().registries.tag_contains(POI_REGISTRY, tag, bare)
    } else {
        pt.id() == r.id
    }
}

fn poi(x: &mut Ctx) -> CmdResult<i32> {
    let r = target(x, "poi")?;
    let src = x.src.pos;
    let origin = (src[0].floor() as i32, src[1].floor() as i32, src[2].floor() as i32);
    let dim = x.src.dim_id();
    let dyn_members: Option<Vec<String>> = if r.tag {
        x.g.cs.datapack.tag_members(POI_REGISTRY, &r.id).map(|s| s.to_vec())
    } else {
        None
    };
    let found = x
        .g
        .dim_world_mut(dim)
        .locate_poi(|pt| poi_matches(&r, dyn_members.as_deref(), pt), origin, POI_SEARCH_RADIUS);
    let Some(rec) = found else {
        return Err(CmdError::tr("commands.locate.poi.not_found", vec![Text::plain(printable(&r))]));
    };
    let label = if r.tag {
        format!("{} ({})", printable(&r), rec.poi_type.id())
    } else {
        printable(&r)
    };
    let dx = (rec.pos.0 - origin.0) as f32;
    let dz = (rec.pos.2 - origin.2) as f32;
    let dist = (dx * dx + dz * dz).sqrt().floor() as i32;
    let coords = locate_coords([rec.pos.0, rec.pos.1, rec.pos.2], false);
    x.success(
        Text::tr("commands.locate.poi.success", vec![Text::plain(label), coords, Text::plain(dist.to_string())]),
        false,
    );
    Ok(dist)
}

/// Biome ids (synced registry ids) that match the target (consulting dynamic datapack tags first).
fn matching_biomes(dp: &crate::game::cmd::datapack_store::DatapackStore, r: &ResourceOrTag) -> Vec<bool> {
    let data = rine_data::get();
    let reg = data.registries.synced(BIOME_REGISTRY);
    let mut ok = vec![false; 256];
    for (id, slot) in ok.iter_mut().enumerate() {
        let Some(name) = reg.name(id as u32) else { continue };
        *slot = if r.tag {
            dp.tag_contains(BIOME_REGISTRY, &r.id, name)
        } else {
            name == r.id
        };
    }
    ok
}

fn biome(x: &mut Ctx) -> CmdResult<i32> {
    let r = target(x, "biome")?;
    let ok = matching_biomes(&x.g.cs.datapack, &r);
    let src = x.src.pos;
    let origin = [src[0].floor() as i32, src[1].floor() as i32, src[2].floor() as i32];
    let dim = x.src.dim_id();
    let found = x
        .g
        .dim_world(dim)
        .generator
        .find_closest_biome(origin, MAX_BIOME_RADIUS, BIOME_H_STEP, BIOME_V_STEP, &ok);
    let Some((pos, found_id)) = found else {
        return Err(CmdError::tr("commands.locate.biome.not_found", vec![Text::plain(printable(&r))]));
    };
    let found_name = rine_data::get()
        .registries
        .synced(BIOME_REGISTRY)
        .name(found_id as u32)
        .unwrap_or("")
        .to_string();
    let label = if r.tag {
        format!("{} ({found_name})", printable(&r))
    } else {
        printable(&r)
    };
    let dx = (pos[0] - origin[0]) as f32;
    let dy = (pos[1] - origin[1]) as f32;
    let dz = (pos[2] - origin[2]) as f32;
    let dist = (dx * dx + dy * dy + dz * dz).sqrt().floor() as i32;
    let coords = locate_coords(pos, true);
    x.success(Text::tr("commands.locate.biome.success", vec![Text::plain(label), coords, Text::plain(dist.to_string())]), false);
    Ok(dist)
}

/// `coordinates` in `showLocateResult`: green `[x, y, z]` with a tp suggestion.
fn locate_coords(pos: [i32; 3], include_y: bool) -> Text {
    let y = if include_y { pos[1].to_string() } else { "~".to_string() };
    let inner = Text::tr(
        "chat.coordinates",
        vec![Text::plain(pos[0].to_string()), Text::plain(y.clone()), Text::plain(pos[2].to_string())],
    );
    brackets(inner)
        .color("green")
        .on_click(click_suggest(format!("/tp @s {} {} {}", pos[0], y, pos[2])))
        .on_hover(hover_text(&Text::key("chat.coordinates.tooltip")))
}

#[cfg(test)]
mod tests {
    use crate::game::cmd::exec;
    use crate::game::cmd::source::Source;
    use rine_protocol::BlockPos;
    use rine_world::ChunkPos;
    use std::sync::Arc;

    fn run_val(g: &mut crate::game::Game, src: Source, cmd: &str) -> (bool, i32) {
        let res = Arc::new(std::sync::Mutex::new((false, 0i32)));
        let res2 = res.clone();
        let mut s = src;
        s.callback = Some(Arc::new(move |_g, ok, v| {
            *res2.lock().unwrap() = (ok, v);
        }));
        let ch = g.cmds.parse(cmd, s.level).expect("parse cmd");
        exec::in_context(g, |g| exec::queue_command(g, Arc::from(cmd), ch, s, None));
        let out = *res.lock().unwrap();
        out
    }

    fn run_console(g: &mut crate::game::Game, cmd: &str) -> (bool, i32) {
        let s = Source::console(g);
        run_val(g, s, cmd)
    }

    #[test]
    fn locate_biome_in_unloaded_world_and_locate_poi() {
        let mut g = crate::game::redstone::game_tests::setup("locate-biome-poi");
        // Clear preloaded spawn chunks: `/locate biome` must still find a biome via BiomeSource.
        g.world.chunks.clear();
        assert!(g.world.chunks.is_empty());
        let (ok, _) = run_console(&mut g, "locate biome minecraft:plains");
        assert!(ok, "/locate biome minecraft:plains must succeed with zero loaded chunks");

        // Place a head bed block -> PoiManager records `minecraft:home`, `/locate poi minecraft:home` finds it.
        g.world.ensure_chunk(ChunkPos::new(0, 0), 0);
        let bed_head = rine_data::get().blocks.parse_state("minecraft:red_bed[facing=north,occupied=false,part=head]").unwrap();
        g.world.set_block(BlockPos::new(5, 64, 5), bed_head);
        let (ok_poi, dist) = run_console(&mut g, "locate poi minecraft:home");
        assert!(ok_poi, "/locate poi minecraft:home must find placed bed");
        assert!(dist <= 256);

        // Dynamic datapack #biome and #poi tags are consulted by `/locate`.
        g.cs.datapack
            .dynamic_tags
            .entry(super::BIOME_REGISTRY.into())
            .or_default()
            .insert("demo:custom_plains".into(), vec!["minecraft:plains".into()]);
        g.cs.datapack
            .dynamic_tags
            .entry(super::POI_REGISTRY.into())
            .or_default()
            .insert("demo:custom_beds".into(), vec!["minecraft:home".into()]);
        g.cmds.set_dynamic_registries(g.cs.datapack.build_parse_overlay());
        assert!(run_console(&mut g, "locate biome #demo:custom_plains").0);
        assert!(run_console(&mut g, "locate poi #demo:custom_beds").0);
    }
}
