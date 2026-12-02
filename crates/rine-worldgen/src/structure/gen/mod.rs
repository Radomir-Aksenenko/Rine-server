//! Shared `StructurePiece` building helpers (`place_block`, `generate_box`, `fill_column_down`,
//! `create_chest`, `create_dispenser`, `create_spawner`) and all 16 vanilla 26.3 structure generators.

pub mod coastal;
pub mod end_city;
pub mod fortress;
pub mod mansion;
pub mod mineshaft;
pub mod monument;
pub mod simple;
pub mod stronghold;

use std::sync::OnceLock;

use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;

use crate::feature::heightmap::Kind as HmKind;
use crate::random::{Legacy, Rng};

use super::beardifier::{Beardifier, JigsawJunction, Rigid, TerrainAdjustment};
use super::geom::{BoundingBox, Dir, OrientedBox, Pos};
use super::jigsaw::{PoolPiece, Projection};
use super::placement::DecorationStep;
use super::template::StructureAccess;

/// Cached global `rine_data` block state IDs commonly used by procedural structures.
pub struct CommonBlocks {
    pub air: u16,
    pub cave_air: u16,
    pub water: u16,
    pub lava: u16,
    pub chest: u16,
    pub dispenser: u16,
    pub spawner: u16,
    pub bedrock_blk: u16,
}

pub fn common_blocks() -> &'static CommonBlocks {
    static CB: OnceLock<CommonBlocks> = OnceLock::new();
    CB.get_or_init(|| {
        let b = &rine_data::init().blocks;
        CommonBlocks {
            air: b.default_state("minecraft:air"),
            cave_air: b.default_state("minecraft:cave_air"),
            water: b.default_state("minecraft:water"),
            lava: b.default_state("minecraft:lava"),
            chest: b.default_state("minecraft:chest"),
            dispenser: b.default_state("minecraft:dispenser"),
            spawner: b.default_state("minecraft:spawner"),
            bedrock_blk: b.block("minecraft:bedrock").map_or(u16::MAX, |bi| bi.id as u16),
        }
    })
}

/// Exact vanilla `StructurePiece` local-coordinate placement helpers.
pub struct PieceWriter<'a> {
    pub ob: OrientedBox,
    pub chunk_bb: BoundingBox,
    pub world: &'a mut dyn StructureAccess,
}

impl<'a> PieceWriter<'a> {
    pub fn new(ob: OrientedBox, chunk_bb: BoundingBox, world: &'a mut dyn StructureAccess) -> Self {
        Self { ob, chunk_bb, world }
    }

    #[inline]
    pub fn world_pos(&self, x: i32, y: i32, z: i32) -> Pos {
        self.ob.world_pos(x, y, z)
    }

    #[inline]
    pub fn get_block(&self, x: i32, y: i32, z: i32) -> u16 {
        let p = self.ob.world_pos(x, y, z);
        if !self.chunk_bb.is_inside(p) {
            return common_blocks().air;
        }
        self.world.get_block(p)
    }

    #[inline]
    pub fn place_block(&mut self, state: u16, x: i32, y: i32, z: i32) {
        let p = self.ob.world_pos(x, y, z);
        if !self.chunk_bb.is_inside(p) {
            return;
        }
        let b = &rine_data::get().blocks;
        let existing = self.world.get_block(p);
        if b.state(existing).block == common_blocks().bedrock_blk {
            return;
        }
        let st = self.ob.transform_state(state);
        self.world.set_block(p, st);
    }

    #[inline]
    pub fn maybe_place_block(&mut self, rng: &mut impl Rng, prob: f32, state: u16, x: i32, y: i32, z: i32) {
        if rng.next_float() < prob {
            self.place_block(state, x, y, z);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_box(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        edge: u16,
        fill: u16,
        skip_air: bool,
    ) {
        let b = &rine_data::get().blocks;
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if skip_air && b.is_air(self.get_block(x, y, z)) {
                        continue;
                    }
                    let is_edge = y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1;
                    self.place_block(if is_edge { edge } else { fill }, x, y, z);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn generate_box_with<F>(
        &mut self,
        x0: i32,
        y0: i32,
        z0: i32,
        x1: i32,
        y1: i32,
        z1: i32,
        skip_air: bool,
        rng: &mut impl Rng,
        mut pick: F,
    ) where
        F: FnMut(&mut dyn FnMut() -> f32, i32, i32, i32, bool) -> u16,
    {
        let b = &rine_data::get().blocks;
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    if skip_air && b.is_air(self.get_block(x, y, z)) {
                        continue;
                    }
                    let is_edge = y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1;
                    let mut next_f = || rng.next_float();
                    let st = pick(&mut next_f, x, y, z, is_edge);
                    self.place_block(st, x, y, z);
                }
            }
        }
    }

    pub fn generate_air_box(&mut self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) {
        let air = common_blocks().air;
        for y in y0..=y1 {
            for x in x0..=x1 {
                for z in z0..=z1 {
                    self.place_block(air, x, y, z);
                }
            }
        }
    }

    pub fn fill_column_down(&mut self, state: u16, x: i32, y: i32, z: i32) {
        let b = &rine_data::get().blocks;
        let st = self.ob.transform_state(state);
        let (wx, mut wy, wz) = self.ob.world_pos(x, y, z);
        if !self.chunk_bb.is_inside((wx, wy, wz)) {
            return;
        }
        let min_y = self.world.min_y() + 1;
        while wy > min_y {
            let cur = self.world.get_block((wx, wy, wz));
            if !b.is_air(cur) && !b.has(cur, flag::WATER | flag::LAVA | flag::REPLACEABLE) {
                break;
            }
            self.world.set_block((wx, wy, wz), st);
            wy -= 1;
        }
    }

    pub fn create_chest(&mut self, rng: &mut impl Rng, x: i32, y: i32, z: i32, loot_table: &str) -> bool {
        let p = self.ob.world_pos(x, y, z);
        if !self.chunk_bb.is_inside(p) {
            return false;
        }
        let b = &rine_data::get().blocks;
        let existing = self.world.get_block(p);
        if b.block_of(existing).name == "minecraft:chest" {
            return false;
        }
        let mut st = common_blocks().chest;
        // Reorient chest facing away from solid neighbors (`StructurePiece.reorient`)
        for d in [Dir::North, Dir::South, Dir::West, Dir::East] {
            let np = d.offset(p, 1);
            if b.has(self.world.get_block(np), flag::OPAQUE) {
                if let Some(s) = b.with_prop(st, "facing", d.opposite().as_name()) {
                    st = s;
                    break;
                }
            }
        }
        self.world.set_block(p, st);
        let mut nbt = Tag::compound()
            .with("id", Tag::String("minecraft:chest".into()))
            .with("LootTable", Tag::String(loot_table.into()));
        let seed = rng.next_long();
        if seed != 0 {
            nbt.put("LootTableSeed", Tag::Long(seed));
        }
        self.world.set_block_entity(p, nbt);
        true
    }

    pub fn create_dispenser(
        &mut self,
        rng: &mut impl Rng,
        x: i32,
        y: i32,
        z: i32,
        facing: Dir,
        loot_table: &str,
    ) -> bool {
        let p = self.ob.world_pos(x, y, z);
        if !self.chunk_bb.is_inside(p) {
            return false;
        }
        let b = &rine_data::get().blocks;
        let st = b
            .with_prop(common_blocks().dispenser, "facing", facing.as_name())
            .unwrap_or(common_blocks().dispenser);
        let st = self.ob.transform_state(st);
        self.world.set_block(p, st);
        let mut nbt = Tag::compound()
            .with("id", Tag::String("minecraft:dispenser".into()))
            .with("LootTable", Tag::String(loot_table.into()));
        let seed = rng.next_long();
        if seed != 0 {
            nbt.put("LootTableSeed", Tag::Long(seed));
        }
        self.world.set_block_entity(p, nbt);
        true
    }

    pub fn create_spawner(&mut self, x: i32, y: i32, z: i32, entity_id: &str) -> bool {
        let p = self.ob.world_pos(x, y, z);
        if !self.chunk_bb.is_inside(p) {
            return false;
        }
        self.world.set_block(p, common_blocks().spawner);
        let nbt = spawner_nbt(entity_id);
        self.world.set_block_entity(p, nbt);
        true
    }

    pub fn spawn_mob(&mut self, x: i32, y: i32, z: i32, entity_id: &str, extra: &[(&str, Tag)]) {
        let p = self.ob.world_pos(x, y, z);
        if !self.chunk_bb.is_inside(p) {
            return;
        }
        let mut tag = Tag::compound()
            .with("id", Tag::String(entity_id.into()))
            .with("PersistenceRequired", Tag::Byte(1));
        for (k, v) in extra {
            tag.put(k, v.clone());
        }
        self.world.add_entity((p.0 as f64 + 0.5, p.1 as f64, p.2 as f64 + 0.5), tag);
    }

    pub fn is_edges_liquid(&self, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) -> bool {
        let b = &rine_data::get().blocks;
        let is_liq = |st: u16| b.has(st, flag::WATER | flag::LAVA);
        for x in x0..=x1 {
            for z in z0..=z1 {
                if is_liq(self.get_block(x, y0, z)) || is_liq(self.get_block(x, y1, z)) {
                    return true;
                }
            }
        }
        for y in y0..=y1 {
            for x in x0..=x1 {
                if is_liq(self.get_block(x, y, z0)) || is_liq(self.get_block(x, y, z1)) {
                    return true;
                }
            }
            for z in z0..=z1 {
                if is_liq(self.get_block(x0, y, z)) || is_liq(self.get_block(x1, y, z)) {
                    return true;
                }
            }
        }
        false
    }
}

pub fn spawner_nbt(entity_id: &str) -> Tag {
    Tag::compound()
        .with("id", Tag::String("minecraft:mob_spawner".into()))
        .with("Delay", Tag::Short(20))
        .with("MinSpawnDelay", Tag::Short(200))
        .with("MaxSpawnDelay", Tag::Short(800))
        .with("SpawnCount", Tag::Short(4))
        .with("MaxNearbyEntities", Tag::Short(6))
        .with("RequiredPlayerRange", Tag::Short(16))
        .with("SpawnRange", Tag::Short(4))
        .with("SpawnData", Tag::compound().with("entity", Tag::compound().with("id", Tag::String(entity_id.into()))))
        .with("SpawnPotentials", Tag::List(Vec::new()))
}

pub fn chest_nbt(loot_table: &str, seed: i64) -> Tag {
    let mut nbt = Tag::compound()
        .with("id", Tag::String("minecraft:chest".into()))
        .with("LootTable", Tag::String(loot_table.into()));
    if seed != 0 {
        nbt.put("LootTableSeed", Tag::Long(seed));
    }
    nbt
}

/// Vanilla `ScatteredFeaturePiece.updateAverageGroundHeight`.
pub fn average_ground_y(world: &dyn StructureAccess, bb: BoundingBox, offset: i32) -> i32 {
    let mut total = 0i64;
    let mut count = 0i64;
    for z in bb.min_z..=bb.max_z {
        for x in bb.min_x..=bb.max_x {
            total += world.height_at(HmKind::MotionBlockingNoLeaves, x, z) as i64;
            count += 1;
        }
    }
    if count == 0 { bb.min_y } else { (total / count) as i32 + offset }
}

/// Vanilla `ScatteredFeaturePiece.updateHeightPositionToLowestGroundHeight`.
pub fn lowest_ground_y(world: &dyn StructureAccess, bb: BoundingBox, offset: i32) -> i32 {
    let mut lowest = world.max_y() + 1;
    for z in bb.min_z..=bb.max_z {
        for x in bb.min_x..=bb.max_x {
            lowest = lowest.min(world.height_at(HmKind::MotionBlockingNoLeaves, x, z));
        }
    }
    lowest + offset
}

/// Unified static-dispatch structure piece enum across all 16 vanilla structure types.
#[derive(Clone, Debug)]
pub enum StructurePiece {
    Pool(PoolPiece),
    BuriedTreasure(simple::BuriedTreasurePiece),
    DesertPyramid(simple::DesertPyramidPiece),
    Igloo(simple::IglooPiece),
    JungleTemple(simple::JungleTemplePiece),
    SwampHut(simple::SwampHutPiece),
    Shipwreck(coastal::ShipwreckPiece),
    OceanRuin(coastal::OceanRuinPiece),
    RuinedPortal(coastal::RuinedPortalPiece),
    NetherFossil(coastal::NetherFossilPiece),
    EndCity(end_city::EndCityPiece),
    Mineshaft(mineshaft::MineshaftPiece),
    Stronghold(stronghold::StrongholdPiece),
    WoodlandMansion(mansion::WoodlandMansionPiece),
    OceanMonument(monument::OceanMonumentPiece),
    NetherFortress(fortress::FortressPiece),
}

impl StructurePiece {
    #[inline]
    pub fn bounding_box(&self) -> BoundingBox {
        match self {
            StructurePiece::Pool(p) => p.bb,
            StructurePiece::BuriedTreasure(p) => p.bb,
            StructurePiece::DesertPyramid(p) => p.ob.bb,
            StructurePiece::Igloo(p) => p.bb,
            StructurePiece::JungleTemple(p) => p.ob.bb,
            StructurePiece::SwampHut(p) => p.ob.bb,
            StructurePiece::Shipwreck(p) => p.bb,
            StructurePiece::OceanRuin(p) => p.bb,
            StructurePiece::RuinedPortal(p) => p.bb,
            StructurePiece::NetherFossil(p) => p.bb,
            StructurePiece::EndCity(p) => p.bb,
            StructurePiece::Mineshaft(p) => p.ob.bb,
            StructurePiece::Stronghold(p) => p.ob.bb,
            StructurePiece::WoodlandMansion(p) => p.bb,
            StructurePiece::OceanMonument(p) => p.ob.bb,
            StructurePiece::NetherFortress(p) => p.ob.bb,
        }
    }

    pub fn place(
        &self,
        world: &mut dyn StructureAccess,
        chunk_bb: BoundingBox,
        rng: &mut Legacy,
        ref_pos: Pos,
    ) {
        match self {
            StructurePiece::Pool(p) => {
                p.element.place(world, p.pos, ref_pos, p.rotation, chunk_bb, rng, p.liquid_settings, false);
            }
            StructurePiece::BuriedTreasure(p) => p.place(world, chunk_bb, rng),
            StructurePiece::DesertPyramid(p) => p.place(world, chunk_bb, rng),
            StructurePiece::Igloo(p) => p.place(world, chunk_bb, rng),
            StructurePiece::JungleTemple(p) => p.place(world, chunk_bb, rng),
            StructurePiece::SwampHut(p) => p.place(world, chunk_bb, rng),
            StructurePiece::Shipwreck(p) => p.place(world, chunk_bb, rng),
            StructurePiece::OceanRuin(p) => p.place(world, chunk_bb, rng),
            StructurePiece::RuinedPortal(p) => p.place(world, chunk_bb, rng),
            StructurePiece::NetherFossil(p) => p.place(world, chunk_bb, rng),
            StructurePiece::EndCity(p) => p.place(world, chunk_bb, rng),
            StructurePiece::Mineshaft(p) => p.place(world, chunk_bb, rng),
            StructurePiece::Stronghold(p) => p.place(world, chunk_bb, rng),
            StructurePiece::WoodlandMansion(p) => p.place(world, chunk_bb, rng),
            StructurePiece::OceanMonument(p) => p.place(world, chunk_bb, rng),
            StructurePiece::NetherFortress(p) => p.place(world, chunk_bb, rng),
        }
    }
}

/// A generated structure start (cached once per `(structure_id, start_cx, start_cz)`).
#[derive(Clone, Debug)]
pub struct StructureStart {
    pub structure_id: String,
    pub step: DecorationStep,
    pub terrain_adaptation: TerrainAdjustment,
    pub start_chunk: (i32, i32),
    pub bb: BoundingBox,
    pub pieces: Vec<StructurePiece>,
}

impl StructureStart {
    pub fn from_pieces(
        structure_id: String,
        step: DecorationStep,
        terrain_adaptation: TerrainAdjustment,
        start_chunk: (i32, i32),
        pieces: Vec<StructurePiece>,
    ) -> Option<Self> {
        let bb = BoundingBox::encompassing(pieces.iter().map(StructurePiece::bounding_box))?;
        Some(Self { structure_id, step, terrain_adaptation, start_chunk, bb, pieces })
    }

    pub fn place_in_chunk(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        if !self.bb.intersects_xz(chunk_bb.min_x, chunk_bb.min_z, chunk_bb.max_x, chunk_bb.max_z) {
            return;
        }
        let ref_pos = self.bb.center();
        for piece in &self.pieces {
            if piece.bounding_box().intersects_xz(chunk_bb.min_x, chunk_bb.min_z, chunk_bb.max_x, chunk_bb.max_z) {
                piece.place(world, chunk_bb, rng, ref_pos);
            }
        }
        if self.structure_id == "minecraft:mansion" {
            mansion::after_place_mansion(world, chunk_bb, &self.pieces, self.bb);
        }
    }

    pub fn contribute_beardifier(&self, cx: i32, cz: i32, rigids: &mut Vec<Rigid>, junctions: &mut Vec<JigsawJunction>) {
        if self.terrain_adaptation == TerrainAdjustment::None {
            return;
        }
        let min_x = cx * 16 - 12;
        let max_x = cx * 16 + 15 + 12;
        let min_z = cz * 16 - 12;
        let max_z = cz * 16 + 15 + 12;
        if !self.bb.intersects_xz(min_x, min_z, max_x, max_z) {
            return;
        }
        for piece in &self.pieces {
            let pbb = piece.bounding_box();
            if !pbb.intersects_xz(min_x, min_z, max_x, max_z) {
                continue;
            }
            match piece {
                StructurePiece::Pool(pp) => {
                    if pp.element.projection() == Projection::Rigid {
                        rigids.push(Rigid {
                            bb: pbb,
                            adjustment: self.terrain_adaptation,
                            ground_level_delta: pp.ground_level_delta,
                        });
                    }
                    for j in &pp.junctions {
                        if j.source_x > min_x && j.source_x < max_x && j.source_z > min_z && j.source_z < max_z {
                            junctions.push(*j);
                        }
                    }
                }
                _ => {
                    rigids.push(Rigid {
                        bb: pbb,
                        adjustment: self.terrain_adaptation,
                        ground_level_delta: 0,
                    });
                }
            }
        }
    }

    pub fn build_beardifier(starts: &[&StructureStart], cx: i32, cz: i32) -> Beardifier {
        let mut rigids = Vec::new();
        let mut junctions = Vec::new();
        for s in starts {
            s.contribute_beardifier(cx, cz, &mut rigids, &mut junctions);
        }
        if rigids.is_empty() && junctions.is_empty() {
            Beardifier::empty()
        } else {
            Beardifier::from_parts(rigids, junctions)
        }
    }
}
