//! Server-side structure systems:
//! - `LiveWorldAccess`: bridges `rine_worldgen::structure` directly onto live `Game`
//! - `StructureBlockEntity` (`S_SET_STRUCTURE_BLOCK`: SAVE / LOAD / CORNER / DATA / SCAN_AREA)
//! - `JigsawBlockEntity` (`S_SET_JIGSAW_BLOCK` & `S_JIGSAW_GENERATE`)
//! - Container `LootTable` unpacking (`unpack_container_loot`)
//! - Spawners, Trial Spawners, Vaults, Brushable Blocks, End Portal Frames (`spawner`)

pub mod brush;
pub mod loot_table;
pub mod spawner;

use std::path::PathBuf;

use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use rine_worldgen::feature::heightmap::Kind as HmKind;
use rine_worldgen::random::Legacy;
use rine_worldgen::structure::bundle::{self, StructureTemplate};
use rine_worldgen::structure::geom::{Mirror, Pos, Rotation};
use rine_worldgen::structure::jigsaw::{generate_jigsaw_live, HeightProvider};
use rine_worldgen::structure::template::{
    fill_template_from_world, place_template, StructureAccess, StructurePlaceSettings, StructureProcessor,
};

use crate::game::cmd::commands::summon;
use crate::game::cmd::source::Source;
use crate::game::{blockent, Game};
use crate::out;
use crate::stack::Stack;

/// Adapter exposing live `&mut Game` (in a specific dimension) to `rine_worldgen::structure::template` & `jigsaw`.
pub struct LiveWorldAccess<'a> {
    pub game: &'a mut Game,
    pub dim: DimensionId,
}

impl<'a> LiveWorldAccess<'a> {
    pub fn new(game: &'a mut Game) -> Self {
        Self::new_in(game, DimensionId::Overworld)
    }
    pub fn new_in(game: &'a mut Game, dim: DimensionId) -> Self {
        Self { game, dim }
    }
}

impl StructureAccess for LiveWorldAccess<'_> {
    fn world_seed(&self) -> i64 {
        self.game.shared.config.seed
    }
    fn min_y(&self) -> i32 {
        self.dim.min_y()
    }
    fn max_y(&self) -> i32 {
        self.dim.max_y()
    }
    fn get_block(&self, (x, y, z): Pos) -> u16 {
        self.game.dim_world(self.dim).get_block(x, y, z)
    }
    fn set_block(&mut self, (x, y, z): Pos, state: u16) -> bool {
        if !(self.dim.min_y()..=self.dim.max_y()).contains(&y) {
            return false;
        }
        self.game.dim_world_mut(self.dim).set_block(BlockPos::new(x, y, z), state);
        true
    }
    fn set_block_entity(&mut self, (x, y, z): Pos, nbt: Tag) {
        let pos = BlockPos::new(x, y, z);
        let cp = ChunkPos::new(x >> 4, z >> 4);
        let st = self.game.dim_world(self.dim).get_block(x, y, z);
        let b = &rine_data::get().blocks;
        let Some(ty) = blockent::type_of_block(b.block_of(st).id) else { return };
        if let Some(slot) = self.game.dim_world_mut(self.dim).chunks.get_mut(&cp) {
            if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
                be.type_id = ty;
                be.nbt = Some(nbt.clone());
            } else {
                slot.chunk.block_entities.push(rine_world::chunk::BlockEntity {
                    x: (x & 15) as u8,
                    y: y as i16,
                    z: (z & 15) as u8,
                    type_id: ty,
                    nbt: Some(nbt.clone()),
                });
            }
            slot.chunk.dirty = true;
            let f = out::frame(out::block_entity_data(pos, ty, &nbt));
            self.game.send_chunk_viewers_dim(self.dim, cp, &f);
        }
    }
    fn get_block_entity(&self, (x, y, z): Pos) -> Option<Tag> {
        let cp = ChunkPos::new(x >> 4, z >> 4);
        let slot = self.game.dim_world(self.dim).chunks.get(&cp)?;
        blockent::find(&slot.chunk, BlockPos::new(x, y, z)).and_then(|be| be.nbt.clone())
    }
    fn add_entity(&mut self, (x, y, z): (f64, f64, f64), nbt: Tag) {
        let Some(Tag::String(id)) = nbt.get("id") else { return };
        let mut src = Source::console(self.game);
        src.dim = self.dim.key();
        let _ = summon::create_entity(self.game, &src, id, [x, y, z], &nbt, false);
    }
    fn height_at(&self, kind: HmKind, x: i32, z: i32) -> i32 {
        let b = &rine_data::get().blocks;
        let include_fluid = !matches!(kind, HmKind::OceanFloorWg | HmKind::OceanFloor);
        let min_y = self.dim.min_y();
        let max_y = self.dim.max_y();
        let w = self.game.dim_world(self.dim);
        for y in (min_y..=max_y).rev() {
            let st = w.get_block(x, y, z);
            if b.is_air(st) {
                continue;
            }
            if !include_fluid && b.has(st, rine_data::blocks::flag::WATER | rine_data::blocks::flag::LAVA) {
                continue;
            }
            return y + 1;
        }
        min_y
    }
    fn is_live_level(&self) -> bool {
        true
    }
}

impl HeightProvider for LiveWorldAccess<'_> {
    fn first_free_height(&self, x: i32, z: i32, hm: HmKind) -> i32 {
        self.height_at(hm, x, z)
    }
    fn gen_min_y(&self) -> i32 {
        self.dim.min_y()
    }
    fn gen_max_y(&self) -> i32 {
        self.dim.max_y()
    }
}

/// Resolve a template by id: checks `<world_dir>/generated/<ns>/structures/<path>.nbt` first,
/// then falls back to the bundled vanilla 26.3 templates.
pub fn resolve_template(world_dir: &str, id: &str) -> Option<StructureTemplate> {
    let path = template_disk_path(world_dir, id);
    if path.exists() {
        if let Ok(t) = StructureTemplate::load_file(&path) {
            return Some(t);
        }
    }
    bundle::templates().get(id).map(|arc| (**arc).clone())
}

pub fn template_disk_path(world_dir: &str, id: &str) -> PathBuf {
    let (ns, rel) = id.split_once(':').unwrap_or(("minecraft", id));
    let safe_ns: String = ns.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
    let safe_rel: String = rel
        .split('/')
        .filter(|seg| !seg.is_empty() && *seg != "." && *seg != "..")
        .collect::<Vec<_>>()
        .join("/");
    PathBuf::from(world_dir).join("generated").join(safe_ns).join("structures").join(format!("{safe_rel}.nbt"))
}

/// Unpack a container's `LootTable` + `LootTableSeed` NBT on first open or break (`RandomizableContainer`).
/// Returns `Some(items)` if a loot table was present and unpacked (removing `LootTable`/`LootTableSeed` from NBT).
pub fn unpack_container_loot(g: &mut Game, pos: BlockPos, size: usize) -> Option<Vec<Stack>> {
    unpack_container_loot_in(g, DimensionId::Overworld, pos, size, None)
}

/// Vanilla `RandomizableContainer.unpackLootTable(player)`: evaluates loot with player's `luck`,
/// container `origin` (for `exploration_map`), and fires `minecraft:player_generates_container_loot`.
pub fn unpack_container_loot_in(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    size: usize,
    player_slot: Option<usize>,
) -> Option<Vec<Stack>> {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let (table, seed) = {
        let slot = g.dim_world(dim).chunks.get(&cp)?;
        let be = blockent::find(&slot.chunk, pos)?;
        let nbt = be.nbt.as_ref()?;
        let Some(Tag::String(table)) = nbt.get("LootTable") else { return None };
        let seed = match nbt.get("LootTableSeed") {
            Some(Tag::Long(s)) if *s != 0 => *s,
            _ => (g.tick as i64).wrapping_mul(31) ^ (pos.x as i64 * 341873128712i64) ^ (pos.z as i64 * 132897987541i64),
        };
        (table.clone(), seed)
    };
    let luck = player_slot
        .and_then(|s| g.players.get(s).and_then(|o| o.as_ref()).map(|p| p.eid))
        .map_or(0.0, |eid| g.cs.effect.attr_value(eid, super::cmd::commands::core::effect::ATTR_LUCK) as f32);
    let origin = Some([pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5]);
    let items = loot_table::fill_container_with_luck_origin(&table, luck, origin, seed, size);
    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
            if let Some(Tag::Compound(fields)) = &mut be.nbt {
                fields.retain(|(k, _)| k != "LootTable" && k != "LootTableSeed");
            }
            slot.chunk.dirty = true;
        }
    }
    if let Some(ps) = player_slot {
        g.check_player_generates_container_loot_advancements(ps, &table);
    }
    Some(items)
}

/// Decoded `ServerboundSetStructureBlockPacket` payload.
pub struct SetStructureBlock {
    pub pos: BlockPos,
    pub update_type: i32,
    pub mode: i32,
    pub name: String,
    pub offset: Pos,
    pub size: Pos,
    pub mirror: Mirror,
    pub rotation: Rotation,
    pub data: String,
    pub integrity: f32,
    pub seed: i64,
    pub ignore_entities: bool,
    pub strict: bool,
    pub show_air: bool,
    pub show_bounding_box: bool,
}

/// Vanilla `ServerGamePacketListenerImpl.handleSetStructureBlock`.
pub fn handle_set_structure_block(g: &mut Game, slot: usize, p: SetStructureBlock) {
    let Some(pl) = g.player(slot) else { return };
    if !pl.op || pl.gamemode != 1 {
        return;
    }
    let dim = pl.dim;
    let st = g.dim_world(dim).get_block(p.pos.x, p.pos.y, p.pos.z);
    let b = &rine_data::get().blocks;
    if b.block_of(st).name != "minecraft:structure_block" {
        return;
    }
    let mode_name = match p.mode {
        0 => "save",
        1 => "load",
        2 => "corner",
        _ => "data",
    };
    if let Some(next_st) = b.with_prop(st, "mode", mode_name) {
        g.dim_world_mut(dim).set_block(p.pos, next_st);
    }
    let mut nbt = Tag::compound()
        .with("id", Tag::String("minecraft:structure_block".into()))
        .with("name", Tag::String(p.name.clone()))
        .with("author", Tag::String(g.player(slot).map(|x| x.name.clone()).unwrap_or_default()))
        .with("metadata", Tag::String(p.data.clone()))
        .with("posX", Tag::Int(p.offset.0))
        .with("posY", Tag::Int(p.offset.1))
        .with("posZ", Tag::Int(p.offset.2))
        .with("sizeX", Tag::Int(p.size.0))
        .with("sizeY", Tag::Int(p.size.1))
        .with("sizeZ", Tag::Int(p.size.2))
        .with("rotation", Tag::String(p.rotation.as_name().into()))
        .with("mirror", Tag::String(p.mirror.as_name().into()))
        .with("mode", Tag::String(mode_name.to_ascii_uppercase()))
        .with("ignoreEntities", Tag::Byte(if p.ignore_entities { 1 } else { 0 }))
        .with("strict", Tag::Byte(if p.strict { 1 } else { 0 }))
        .with("showair", Tag::Byte(if p.show_air { 1 } else { 0 }))
        .with("showboundingbox", Tag::Byte(if p.show_bounding_box { 1 } else { 0 }))
        .with("integrity", Tag::Float(p.integrity))
        .with("seed", Tag::Long(p.seed));

    let cp = ChunkPos::new(p.pos.x >> 4, p.pos.z >> 4);
    if let Some(cslot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        let tid = blockent::type_of_block(b.block_of(st).id).unwrap_or(0);
        if let Some(be) = blockent::find_mut(&mut cslot.chunk, p.pos) {
            be.nbt = Some(nbt.clone());
        } else {
            cslot.chunk.block_entities.push(rine_world::chunk::BlockEntity {
                x: (p.pos.x & 15) as u8,
                y: p.pos.y as i16,
                z: (p.pos.z & 15) as u8,
                type_id: tid,
                nbt: Some(nbt.clone()),
            });
        }
        cslot.chunk.dirty = true;
    }

    let world_dir = g.shared.config.world_dir.clone();
    // UpdateType: 0=UPDATE_DATA, 1=SAVE_AREA, 2=LOAD_AREA, 3=SCAN_AREA
    let msg = match p.update_type {
        1 => {
            // SAVE_AREA
            let origin = (p.pos.x + p.offset.0, p.pos.y + p.offset.1, p.pos.z + p.offset.2);
            let sv_blk = b.block("minecraft:structure_void").map_or(u16::MAX, |bi| bi.id as u16);
            let tpl = {
                let acc = LiveWorldAccess::new_in(g, dim);
                fill_template_from_world(&acc, origin, p.size, &[sv_blk], Vec::new())
            };
            let path = template_disk_path(&world_dir, &p.name);
            match tpl.save_file(&path) {
                Ok(()) => Some(Text::tr("structure_block.save_success", vec![Text::plain(&p.name)])),
                Err(_) => Some(Text::tr("structure_block.save_failure", vec![Text::plain(&p.name)])),
            }
        }
        2 => {
            // LOAD_AREA
            if let Some(tpl) = resolve_template(&world_dir, &p.name) {
                let origin = (p.pos.x + p.offset.0, p.pos.y + p.offset.1, p.pos.z + p.offset.2);
                let mut settings = StructurePlaceSettings::default()
                    .with_mirror(p.mirror)
                    .with_rotation(p.rotation)
                    .with_ignore_entities(p.ignore_entities)
                    .with_known_shape(p.strict);
                if p.integrity < 1.0 {
                    settings.processors.push(StructureProcessor::BlockRot { rottable: None, integrity: p.integrity });
                }
                if p.seed != 0 {
                    settings.explicit_seed = Some(p.seed);
                }
                let mut rng = Legacy::new(if p.seed != 0 { p.seed } else { g.tick as i64 });
                let mut acc = LiveWorldAccess::new_in(g, dim);
                place_template(&tpl, &mut acc, origin, origin, &settings, &mut rng);
                blockent::put(&mut nbt, "sizeX", Tag::Int(tpl.size.0));
                blockent::put(&mut nbt, "sizeY", Tag::Int(tpl.size.1));
                blockent::put(&mut nbt, "sizeZ", Tag::Int(tpl.size.2));
                Some(Text::tr("structure_block.load_success", vec![Text::plain(&p.name)]))
            } else {
                Some(Text::tr("structure_block.load_not_found", vec![Text::plain(&p.name)]))
            }
        }
        3 => {
            // SCAN_AREA: find >= 2 CORNER structure blocks with matching name within 80 blocks
            let mut corners = Vec::new();
            for (ccp, cslot) in &g.dim_world(dim).chunks {
                if (ccp.x - cp.x).abs() > 6 || (ccp.z - cp.z).abs() > 6 {
                    continue;
                }
                for be in &cslot.chunk.block_entities {
                    let bpos = blockent::pos_of(&cslot.chunk, be);
                    if (bpos.x - p.pos.x).abs() > 80 || (bpos.y - p.pos.y).abs() > 80 || (bpos.z - p.pos.z).abs() > 80 {
                        continue;
                    }
                    if let Some(t) = &be.nbt {
                        if matches!(t.get("mode"), Some(Tag::String(m)) if m.eq_ignore_ascii_case("CORNER"))
                            && matches!(t.get("name"), Some(Tag::String(n)) if *n == p.name)
                        {
                            corners.push(bpos);
                        }
                    }
                }
            }
            if corners.len() >= 2 {
                let min_x = corners.iter().map(|c| c.x).min().unwrap_or(0) + 1;
                let min_y = corners.iter().map(|c| c.y).min().unwrap_or(0) + 1;
                let min_z = corners.iter().map(|c| c.z).min().unwrap_or(0) + 1;
                let max_x = corners.iter().map(|c| c.x).max().unwrap_or(0) - 1;
                let max_y = corners.iter().map(|c| c.y).max().unwrap_or(0) - 1;
                let max_z = corners.iter().map(|c| c.z).max().unwrap_or(0) - 1;
                let sx = (max_x - min_x + 1).clamp(0, 48);
                let sy = (max_y - min_y + 1).clamp(0, 48);
                let sz = (max_z - min_z + 1).clamp(0, 48);
                blockent::put(&mut nbt, "posX", Tag::Int(min_x - p.pos.x));
                blockent::put(&mut nbt, "posY", Tag::Int(min_y - p.pos.y));
                blockent::put(&mut nbt, "posZ", Tag::Int(min_z - p.pos.z));
                blockent::put(&mut nbt, "sizeX", Tag::Int(sx));
                blockent::put(&mut nbt, "sizeY", Tag::Int(sy));
                blockent::put(&mut nbt, "sizeZ", Tag::Int(sz));
                Some(Text::tr("structure_block.size_success", vec![Text::plain(&p.name)]))
            } else {
                Some(Text::tr("structure_block.size_failure", vec![Text::plain(&p.name)]))
            }
        }
        _ => None,
    };

    // Sync updated block entity NBT to viewers
    let tid = blockent::type_of_block(b.block_of(st).id).unwrap_or(0);
    if let Some(cslot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut cslot.chunk, p.pos) {
            be.nbt = Some(nbt.clone());
        }
    }
    let f = out::frame(out::block_entity_data(p.pos, tid, &nbt));
    g.send_chunk_viewers_dim(dim, cp, &f);
    if let Some(m) = msg {
        if let Some(pl) = g.player(slot) {
            pl.send(out::system_chat(&m, true));
        }
    }
}

/// Vanilla `ServerGamePacketListenerImpl.handleSetJigsawBlock`.
#[allow(clippy::too_many_arguments)]
pub fn handle_set_jigsaw_block(
    g: &mut Game,
    slot: usize,
    pos: BlockPos,
    name: String,
    target: String,
    pool: String,
    final_state: String,
    joint: String,
    selection_priority: i32,
    placement_priority: i32,
) {
    let Some(pl) = g.player(slot) else { return };
    if !pl.op || pl.gamemode != 1 {
        return;
    }
    let dim = pl.dim;
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;
    if b.block_of(st).name != "minecraft:jigsaw" {
        return;
    }
    let nbt = Tag::compound()
        .with("id", Tag::String("minecraft:jigsaw".into()))
        .with("name", Tag::String(name))
        .with("target", Tag::String(target))
        .with("pool", Tag::String(pool))
        .with("final_state", Tag::String(final_state))
        .with("joint", Tag::String(joint))
        .with("selection_priority", Tag::Int(selection_priority))
        .with("placement_priority", Tag::Int(placement_priority));
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let tid = blockent::type_of_block(b.block_of(st).id).unwrap_or(0);
    if let Some(cslot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut cslot.chunk, pos) {
            be.nbt = Some(nbt.clone());
        } else {
            cslot.chunk.block_entities.push(rine_world::chunk::BlockEntity {
                x: (pos.x & 15) as u8,
                y: pos.y as i16,
                z: (pos.z & 15) as u8,
                type_id: tid,
                nbt: Some(nbt.clone()),
            });
        }
        cslot.chunk.dirty = true;
    }
    let f = out::frame(out::block_entity_data(pos, tid, &nbt));
    g.send_chunk_viewers_dim(dim, cp, &f);
}

/// Vanilla `ServerGamePacketListenerImpl.handleJigsawGenerate`.
pub fn handle_jigsaw_generate(g: &mut Game, slot: usize, pos: BlockPos, levels: i32, keep_jigsaws: bool) {
    let Some(pl) = g.player(slot) else { return };
    if !pl.op || pl.gamemode != 1 {
        return;
    }
    let dim = pl.dim;
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let (pool, target) = {
        let Some(cslot) = g.dim_world(dim).chunks.get(&cp) else { return };
        let Some(be) = blockent::find(&cslot.chunk, pos) else { return };
        let Some(nbt) = &be.nbt else { return };
        let pool = match nbt.get("pool") {
            Some(Tag::String(s)) => s.clone(),
            _ => return,
        };
        let target = match nbt.get("target") {
            Some(Tag::String(s)) => s.clone(),
            _ => "minecraft:empty".to_string(),
        };
        (pool, target)
    };
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let front = rine_worldgen::structure::geom::FrontAndTop::of_jigsaw_state(st)
        .map_or(rine_worldgen::structure::geom::Dir::North, |ft| ft.front);
    let start_pos = front.offset((pos.x, pos.y, pos.z), 1);
    let mut rng = Legacy::new(g.tick as i64 ^ (pos.x as i64 * 341873128712i64) ^ (pos.z as i64 * 132897987541i64));
    let min_y = dim.min_y();
    let max_y = dim.max_y();
    // Snapshot height queries via a thin wrapper (avoids overlapping &mut Game borrow)
    struct FixedHeights(i32, i32, i32);
    impl HeightProvider for FixedHeights {
        fn first_free_height(&self, _x: i32, _z: i32, _hm: HmKind) -> i32 {
            self.0
        }
        fn gen_min_y(&self) -> i32 {
            self.1
        }
        fn gen_max_y(&self) -> i32 {
            self.2
        }
    }
    let heights = FixedHeights(start_pos.1, min_y, max_y);
    let mut acc = LiveWorldAccess::new_in(g, dim);
    let _ = generate_jigsaw_live(&mut acc, &heights, &pool, &target, levels.clamp(0, 20), start_pos, keep_jigsaws, &mut rng);
}

/// Right-click interaction on structure gameplay blocks (Vault, End Portal Frame).
pub fn use_block(g: &mut Game, slot: usize, inv_slot: usize, pos: BlockPos, state: u16, stack: &Stack) -> bool {
    if spawner::try_place_ender_eye(g, slot, inv_slot, pos, state, stack) {
        return true;
    }
    if spawner::try_unlock_vault(g, slot, inv_slot, pos, state, stack) {
        return true;
    }
    false
}

/// Per-tick structure runtime update (Mob Spawners & Trial Spawners).
pub fn tick(g: &mut Game) {
    spawner::tick_spawners(g);
}
