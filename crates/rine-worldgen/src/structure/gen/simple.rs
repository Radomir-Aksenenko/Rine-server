//! Vanilla 26.3 single-piece and small-template Overworld structures:
//! - `BuriedTreasure` (`BuriedTreasurePieces.java`)
//! - `DesertPyramid` (`DesertPyramidPiece.java` + `DesertPyramidStructure.java` cellar archaeology)
//! - `Igloo` (`IglooPieces.java` — top, ladder shaft, basement laboratory)
//! - `JungleTemple` (`JungleTemplePiece.java` — traps, redstone, lever puzzle, 2 chests)
//! - `SwampHut` (`SwampHutPiece.java` — witch, black cat, cauldron, crafting table)

use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;

use crate::feature::heightmap::Kind as HmKind;
use crate::random::{Legacy, Rng};

use super::super::bundle;
use super::super::geom::{
    add_pos, template_bounding_box, transform_pos, BoundingBox, Dir, Mirror, OrientedBox, Pos, Rotation,
};
use super::super::template::{
    place_template, LiquidSettings, StructureAccess, StructurePlaceSettings, StructureProcessor,
};
use super::{average_ground_y, chest_nbt, lowest_ground_y, PieceWriter};

// ---------------------------------------------------------------------------
// 1. Buried Treasure
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct BuriedTreasurePiece {
    pub bb: BoundingBox,
}

impl BuriedTreasurePiece {
    pub fn new(cx: i32, cz: i32) -> Self {
        let pos = (cx * 16 + 9, 90, cz * 16 + 9);
        Self { bb: BoundingBox::from_pos(pos) }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        let (x, z) = (self.bb.min_x, self.bb.min_z);
        if !chunk_bb.intersects_xz(x, z, x, z) {
            return;
        }
        let b = &rine_data::get().blocks;
        let sand = b.default_state("minecraft:sand");
        let sandstone_blk = b.block("minecraft:sandstone").map_or(u16::MAX, |bi| bi.id as u16);
        let stone_blk = b.block("minecraft:stone").map_or(u16::MAX, |bi| bi.id as u16);
        let andesite_blk = b.block("minecraft:andesite").map_or(u16::MAX, |bi| bi.id as u16);
        let granite_blk = b.block("minecraft:granite").map_or(u16::MAX, |bi| bi.id as u16);
        let diorite_blk = b.block("minecraft:diorite").map_or(u16::MAX, |bi| bi.id as u16);
        let chest = b.default_state("minecraft:chest");
        let is_liq = |st: u16| b.has(st, flag::WATER | flag::LAVA);

        let mut y = world.height_at(HmKind::OceanFloorWg, x, z);
        let min_y = world.min_y();
        while y > min_y {
            let cur = world.get_block((x, y, z));
            let below = world.get_block((x, y - 1, z));
            let bblk = b.state(below).block;
            if bblk == sandstone_blk
                || bblk == stone_blk
                || bblk == andesite_blk
                || bblk == granite_blk
                || bblk == diorite_blk
            {
                let soft = if !b.is_air(cur) && !is_liq(cur) { cur } else { sand };
                for d in Dir::ALL {
                    let rp = d.offset((x, y, z), 1);
                    let rs = world.get_block(rp);
                    if b.is_air(rs) || is_liq(rs) {
                        let brs = world.get_block((rp.0, rp.1 - 1, rp.2));
                        if (b.is_air(brs) || is_liq(brs)) && d != Dir::Up {
                            world.set_block(rp, below);
                        } else {
                            world.set_block(rp, soft);
                        }
                    }
                }
                if chunk_bb.is_inside((x, y, z)) {
                    world.set_block((x, y, z), chest);
                    world.set_block_entity((x, y, z), chest_nbt("minecraft:chests/buried_treasure", rng.next_long()));
                }
                return;
            }
            y -= 1;
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Desert Pyramid (with 1.20+ archaeology cellar & suspicious_sand)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct DesertPyramidPiece {
    pub ob: OrientedBox,
    pub y_offset: i32,
}

impl DesertPyramidPiece {
    pub fn generate(cx: i32, cz: i32, rng: &mut Legacy) -> Self {
        let dir = Dir::random_horizontal(rng);
        let bb = make_scattered_bb(cx * 16, 64, cz * 16, dir, 21, 15, 21);
        let y_offset = -rng.next_int_bound(3);
        Self { ob: OrientedBox::new(bb, Some(dir)), y_offset }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        let base_y = lowest_ground_y(world, self.ob.bb, self.y_offset);
        let dy = base_y - self.ob.bb.min_y;
        let ob = OrientedBox::new(self.ob.bb.moved(0, dy, 0), self.ob.orientation);
        let b = &rine_data::get().blocks;
        let air = b.default_state("minecraft:air");
        let sand = b.default_state("minecraft:sand");
        let ss = b.default_state("minecraft:sandstone");
        let cut_ss = b.default_state("minecraft:cut_sandstone");
        let chis_ss = b.default_state("minecraft:chiseled_sandstone");
        let ss_slab = b.default_state("minecraft:sandstone_slab");
        let orange = b.default_state("minecraft:orange_terracotta");
        let blue = b.default_state("minecraft:blue_terracotta");
        let plate = b.default_state("minecraft:stone_pressure_plate");
        let tnt = b.default_state("minecraft:tnt");
        let susp_sand = b.default_state("minecraft:suspicious_sand");
        let st_n = b.parse_state("minecraft:sandstone_stairs[facing=north]").unwrap_or(ss);
        let st_s = b.parse_state("minecraft:sandstone_stairs[facing=south]").unwrap_or(ss);
        let st_e = b.parse_state("minecraft:sandstone_stairs[facing=east]").unwrap_or(ss);
        let st_w = b.parse_state("minecraft:sandstone_stairs[facing=west]").unwrap_or(ss);
        let (w, d) = (21, 21);

        let mut pw = PieceWriter::new(ob, chunk_bb, world);
        pw.generate_box(0, -4, 0, w - 1, 0, d - 1, ss, ss, false);
        for p in 1..=9 {
            pw.generate_box(p, p, p, w - 1 - p, p, d - 1 - p, ss, ss, false);
            pw.generate_box(p + 1, p, p + 1, w - 2 - p, p, d - 2 - p, air, air, false);
        }
        for x in 0..w {
            for z in 0..d {
                pw.fill_column_down(ss, x, -5, z);
            }
        }
        // Left & right towers
        pw.generate_box(0, 0, 0, 4, 9, 4, ss, air, false);
        pw.generate_box(1, 10, 1, 3, 10, 3, ss, ss, false);
        pw.place_block(st_n, 2, 10, 0);
        pw.place_block(st_s, 2, 10, 4);
        pw.place_block(st_e, 0, 10, 2);
        pw.place_block(st_w, 4, 10, 2);
        pw.generate_box(w - 5, 0, 0, w - 1, 9, 4, ss, air, false);
        pw.generate_box(w - 4, 10, 1, w - 2, 10, 3, ss, ss, false);
        pw.place_block(st_n, w - 3, 10, 0);
        pw.place_block(st_s, w - 3, 10, 4);
        pw.place_block(st_e, w - 5, 10, 2);
        pw.place_block(st_w, w - 1, 10, 2);
        // Entrance & corridors
        pw.generate_box(8, 0, 0, 12, 4, 4, ss, air, false);
        pw.generate_box(9, 1, 0, 11, 3, 4, air, air, false);
        for &(x, y) in &[(9, 1), (9, 2), (9, 3), (10, 3), (11, 3), (11, 2), (11, 1)] {
            pw.place_block(cut_ss, x, y, 1);
        }
        pw.generate_box(4, 1, 1, 8, 3, 3, ss, air, false);
        pw.generate_box(4, 1, 2, 8, 2, 2, air, air, false);
        pw.generate_box(12, 1, 1, 16, 3, 3, ss, air, false);
        pw.generate_box(12, 1, 2, 16, 2, 2, air, air, false);
        pw.generate_box(5, 4, 5, w - 6, 4, d - 6, ss, ss, false);
        pw.generate_box(9, 4, 9, 11, 4, 11, air, air, false);
        for &(x, z) in &[(8, 8), (12, 8), (8, 12), (12, 12)] {
            pw.generate_box(x, 1, z, x, 3, z, cut_ss, cut_ss, false);
        }
        pw.generate_box(1, 1, 5, 4, 4, 11, ss, ss, false);
        pw.generate_box(w - 5, 1, 5, w - 2, 4, 11, ss, ss, false);
        pw.generate_box(6, 7, 9, 6, 7, 11, ss, ss, false);
        pw.generate_box(w - 7, 7, 9, w - 7, 7, 11, ss, ss, false);
        pw.generate_box(5, 5, 9, 5, 7, 11, cut_ss, cut_ss, false);
        pw.generate_box(w - 6, 5, 9, w - 6, 7, 11, cut_ss, cut_ss, false);
        for &(x, y) in &[(5, 5), (5, 6), (6, 6), (w - 6, 5), (w - 6, 6), (w - 7, 6)] {
            pw.place_block(air, x, y, 10);
        }
        pw.generate_box(2, 4, 4, 2, 6, 4, air, air, false);
        pw.generate_box(w - 3, 4, 4, w - 3, 6, 4, air, air, false);
        pw.place_block(st_n, 2, 4, 5);
        pw.place_block(st_n, 2, 3, 4);
        pw.place_block(st_n, w - 3, 4, 5);
        pw.place_block(st_n, w - 3, 3, 4);
        pw.generate_box(1, 1, 3, 2, 2, 3, ss, ss, false);
        pw.generate_box(w - 3, 1, 3, w - 2, 2, 3, ss, ss, false);
        pw.place_block(ss, 1, 1, 2);
        pw.place_block(ss, w - 2, 1, 2);
        pw.place_block(ss_slab, 1, 2, 2);
        pw.place_block(ss_slab, w - 2, 2, 2);
        pw.place_block(st_w, 2, 1, 2);
        pw.place_block(st_e, w - 3, 1, 2);
        pw.generate_box(4, 3, 5, 4, 3, 17, ss, ss, false);
        pw.generate_box(w - 5, 3, 5, w - 5, 3, 17, ss, ss, false);
        pw.generate_box(3, 1, 5, 4, 2, 16, air, air, false);
        pw.generate_box(w - 6, 1, 5, w - 5, 2, 16, air, air, false);
        for z in (5..=17).step_by(2) {
            pw.place_block(cut_ss, 4, 1, z);
            pw.place_block(chis_ss, 4, 2, z);
            pw.place_block(cut_ss, w - 5, 1, z);
            pw.place_block(chis_ss, w - 5, 2, z);
        }
        // Floor terracotta pattern
        for &(x, z) in &[
            (10, 7), (10, 8), (9, 9), (11, 9), (8, 10), (12, 10),
            (7, 10), (13, 10), (9, 11), (11, 11), (10, 12), (10, 13),
        ] {
            pw.place_block(orange, x, 0, z);
        }
        pw.place_block(blue, 10, 0, 10);
        // Tower glyph facades
        for x in [0, w - 1] {
            for (y, row) in [
                (2, [cut_ss, orange, cut_ss]),
                (3, [cut_ss, orange, cut_ss]),
                (4, [orange, chis_ss, orange]),
                (5, [cut_ss, orange, cut_ss]),
                (6, [cut_ss, chis_ss, cut_ss]),
                (7, [orange, orange, orange]),
                (8, [cut_ss, cut_ss, cut_ss]),
            ] {
                pw.place_block(row[0], x, y, 1);
                pw.place_block(row[1], x, y, 2);
                pw.place_block(row[2], x, y, 3);
            }
        }
        for x in [2, w - 3] {
            for (y, row) in [
                (2, [cut_ss, orange, cut_ss]),
                (3, [cut_ss, orange, cut_ss]),
                (4, [orange, chis_ss, orange]),
                (5, [cut_ss, orange, cut_ss]),
                (6, [cut_ss, chis_ss, cut_ss]),
                (7, [orange, orange, orange]),
                (8, [cut_ss, cut_ss, cut_ss]),
            ] {
                pw.place_block(row[0], x - 1, y, 0);
                pw.place_block(row[1], x, y, 0);
                pw.place_block(row[2], x + 1, y, 0);
            }
        }
        pw.generate_box(8, 4, 0, 12, 6, 0, cut_ss, cut_ss, false);
        pw.place_block(air, 8, 6, 0);
        pw.place_block(air, 12, 6, 0);
        pw.place_block(orange, 9, 5, 0);
        pw.place_block(chis_ss, 10, 5, 0);
        pw.place_block(orange, 11, 5, 0);
        // Secret TNT trap chamber
        pw.generate_box(8, -14, 8, 12, -11, 12, cut_ss, cut_ss, false);
        pw.generate_box(8, -10, 8, 12, -10, 12, chis_ss, chis_ss, false);
        pw.generate_box(8, -9, 8, 12, -9, 12, cut_ss, cut_ss, false);
        pw.generate_box(8, -8, 8, 12, -1, 12, ss, ss, false);
        pw.generate_box(9, -11, 9, 11, -1, 11, air, air, false);
        pw.place_block(plate, 10, -11, 10);
        pw.generate_box(9, -13, 9, 11, -13, 11, tnt, air, false);
        for &(ax, az, wx, wz) in &[(8, 10, 7, 10), (12, 10, 13, 10), (10, 8, 10, 7), (10, 12, 10, 13)] {
            pw.place_block(air, ax, -11, az);
            pw.place_block(air, ax, -10, az);
            pw.place_block(chis_ss, wx, -10, wz);
            pw.place_block(cut_ss, wx, -11, wz);
        }
        for dir in Dir::HORIZONTAL {
            let (dx, _, dz) = dir.step();
            pw.create_chest(rng, 10 + dx * 2, -11, 10 + dz * 2, "minecraft:chests/desert_pyramid");
        }
        // Cellar stairs & archaeology room (1.20+)
        let (rx, ry, rz) = (16, -4, 13);
        let stair_ccw = b.rotate_state(b.default_state("minecraft:sandstone_stairs"), Rotation::Ccw90.as_u8());
        pw.place_block(stair_ccw, 13, -1, 17);
        pw.place_block(stair_ccw, 14, -2, 17);
        pw.place_block(stair_ccw, 15, -3, 17);
        let variant = rng.next_bool();
        for dx in -4..=0 {
            pw.place_block(sand, rx + dx, ry + 4, rz + 4);
        }
        pw.place_block(sand, rx - 2, ry + 3, rz + 4);
        pw.place_block(if variant { sand } else { ss }, rx - 1, ry + 3, rz + 4);
        pw.place_block(if !variant { sand } else { ss }, rx, ry + 3, rz + 4);
        pw.place_block(sand, rx - 1, ry + 2, rz + 4);
        pw.place_block(ss, rx, ry + 2, rz + 4);
        pw.place_block(sand, rx, ry + 1, rz + 4);

        // Cellar walls
        for &(y_off, st) in &[(ry + 1, cut_ss), (ry + 2, chis_ss), (-1, cut_ss)] {
            pw.generate_box(rx - 3, y_off, rz - 3, rx - 3, y_off, rz + 2, st, st, true);
            pw.generate_box(rx + 3, y_off, rz - 3, rx + 3, y_off, rz + 2, st, st, true);
            pw.generate_box(rx - 3, y_off, rz - 3, rx + 3, y_off, rz - 2, st, st, true);
            pw.generate_box(rx - 3, y_off, rz + 3, rx + 3, y_off, rz + 3, st, st, true);
        }
        // Collapsed roof
        for x in (rx - 2)..=(rx + 2) {
            for z in (rz - 2)..=(rz + 2) {
                pw.place_block(if rng.next_float() < 0.33 { ss } else { sand }, x, ry + 4, z);
            }
        }
        // Cellar floor terracotta
        pw.place_block(blue, rx, ry, rz);
        for &(dx, dz) in &[
            (1, -1), (1, 1), (-1, -1), (-1, 1), (2, 0), (-2, 0), (0, 2), (0, -2),
            (3, 0), (-3, 0), (0, 3), (0, -3),
        ] {
            pw.place_block(orange, rx + dx, ry, rz + dz);
        }
        for &(dx, dz) in &[(4, 0), (-4, 0), (0, -4)] {
            pw.place_block(cut_ss, rx + dx, ry + 1, rz + dz);
            pw.place_block(chis_ss, rx + dx, if dz == -4 { -2 } else { ry + 2 }, rz + dz);
        }

        // Collect potential suspicious_sand positions (matching `DesertPyramidStructure.afterPlace`)
        let mut sand_positions: Vec<Pos> = Vec::with_capacity(85);
        for sy in (ry + 1)..=(ry + 3) {
            for sx in (rx - 2)..=(rx + 2) {
                for sz in (rz - 2)..=(rz + 2) {
                    sand_positions.push(ob.world_pos(sx, sy, sz));
                }
            }
        }
        for &(dx, dz) in &[(3, 0), (-3, 0), (0, 3), (0, -3)] {
            sand_positions.push(ob.world_pos(rx + dx, ry + 1, rz + dz));
            sand_positions.push(ob.world_pos(rx + dx, ry + 2, rz + dz));
        }
        sand_positions.sort();
        sand_positions.dedup();
        let seed = pw.world.world_seed();
        let roof_origin = ob.world_pos(rx - 2, ry + 4, rz - 2);
        let mut roof_rng = Legacy::new(seed).fork_positional().at(roof_origin.0, roof_origin.1, roof_origin.2);
        let roof_x = rx - 2 + roof_rng.next_int_bound(5);
        let roof_z = rz - 2 + roof_rng.next_int_bound(5);
        let collapsed_pos = ob.world_pos(roof_x, ry + 4, roof_z);
        place_susp_sand(pw.world, chunk_bb, collapsed_pos, susp_sand);

        let center = ob.bb.center();
        let mut pos_rng = Legacy::new(seed).fork_positional().at(center.0, center.1, center.2);
        super::super::jigsaw::vanilla_shuffle(&mut sand_positions, &mut pos_rng);
        let mut to_place = (5 + pos_rng.next_int_bound(3)).min(sand_positions.len() as i32);
        for p in sand_positions {
            if to_place > 0 {
                to_place -= 1;
                place_susp_sand(pw.world, chunk_bb, p, susp_sand);
            } else if chunk_bb.is_inside(p) {
                pw.world.set_block(p, sand);
            }
        }
    }
}

fn place_susp_sand(world: &mut dyn StructureAccess, chunk_bb: BoundingBox, pos: Pos, susp_sand: u16) {
    if !chunk_bb.is_inside(pos) {
        return;
    }
    world.set_block(pos, susp_sand);
    let pos_long = (((pos.0 as i64) & 0x3FF_FFFF) << 38)
        | (((pos.2 as i64) & 0x3FF_FFFF) << 12)
        | ((pos.1 as i64) & 0xFFF);
    let nbt = Tag::compound()
        .with("id", Tag::String("minecraft:brushable_block".into()))
        .with("LootTable", Tag::String("minecraft:archaeology/desert_pyramid".into()))
        .with("LootTableSeed", Tag::Long(pos_long));
    world.set_block_entity(pos, nbt);
}

// ---------------------------------------------------------------------------
// 3. Igloo (top + 50% ladder + laboratory basement)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct IglooPiece {
    pub template_id: &'static str,
    pub pos: Pos,
    pub rot: Rotation,
    pub pivot: Pos,
    pub offset: Pos,
    pub bb: BoundingBox,
}

impl IglooPiece {
    const TOP: &'static str = "minecraft:igloo/top";
    const MIDDLE: &'static str = "minecraft:igloo/middle";
    const BOTTOM: &'static str = "minecraft:igloo/bottom";

    pub fn generate(cx: i32, cz: i32, rng: &mut Legacy) -> Vec<Self> {
        let base = (cx * 16, 90, cz * 16);
        let rot = Rotation::random(rng);
        let mut out = Vec::new();
        if rng.next_double() < 0.5 {
            let depth = rng.next_int_bound(8) + 4;
            out.push(Self::make(Self::BOTTOM, base, rot, depth * 3));
            for i in 0..(depth - 1) {
                out.push(Self::make(Self::MIDDLE, base, rot, i * 3));
            }
        }
        out.push(Self::make(Self::TOP, base, rot, 0));
        out
    }

    fn make(id: &'static str, base: Pos, rot: Rotation, depth: i32) -> Self {
        let (pivot, offset) = match id {
            Self::TOP => ((3, 5, 5), (0, 0, 0)),
            Self::MIDDLE => ((1, 3, 1), (2, -3, 4)),
            _ => ((3, 6, 7), (0, -3, -2)),
        };
        let pos = (base.0 + offset.0, base.1 + offset.1 - depth, base.2 + offset.2);
        let size = bundle::templates().get(id).map_or((7, 5, 8), |t| t.size);
        let bb = template_bounding_box(pos, rot, pivot, Mirror::None, size);
        Self { template_id: id, pos, rot, pivot, offset, bb }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        let Some(tpl) = bundle::templates().get(self.template_id) else { return };
        let entrance = add_pos(
            self.pos,
            transform_pos((3 - self.offset.0, 0, -self.offset.2), Mirror::None, self.rot, self.pivot),
        );
        let h = world.height_at(HmKind::WorldSurfaceWg, entrance.0, entrance.2);
        let adj_pos = (self.pos.0, self.pos.1 + h - 90 - 1, self.pos.2);
        let settings = StructurePlaceSettings::default()
            .with_rotation(self.rot)
            .with_pivot(self.pivot)
            .with_bounding_box(chunk_bb)
            .with_liquid_settings(LiquidSettings::IgnoreWaterlogging)
            .add_processor(StructureProcessor::ignore_structure_blocks());
        place_template(tpl, world, adj_pos, adj_pos, &settings, rng);

        // Handle "chest" data marker in igloo/bottom
        if let Some(pal) = tpl.palettes.first() {
            let b = &rine_data::get().blocks;
            let air = b.default_state("minecraft:air");
            for &idx in &pal.data_markers {
                let blk = &pal.blocks[idx];
                if let Some(nbt) = &blk.nbt {
                    if matches!(nbt.get("metadata"), Some(Tag::String(m)) if m == "chest") {
                        let mp = add_pos(adj_pos, transform_pos(blk.pos, Mirror::None, self.rot, self.pivot));
                        if chunk_bb.is_inside(mp) {
                            world.set_block(mp, air);
                            let below = (mp.0, mp.1 - 1, mp.2);
                            world.set_block_entity(below, chest_nbt("minecraft:chests/igloo_chest", rng.next_long()));
                        }
                    }
                }
            }
        }

        if self.template_id == Self::TOP {
            let trap = add_pos(adj_pos, transform_pos((3, 0, 5), Mirror::None, self.rot, self.pivot));
            if chunk_bb.is_inside(trap) {
                let b = &rine_data::get().blocks;
                let below = world.get_block((trap.0, trap.1 - 1, trap.2));
                if !b.is_air(below) && b.block_of(below).name != "minecraft:ladder" {
                    world.set_block(trap, b.default_state("minecraft:snow_block"));
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Jungle Temple (moss cobblestone, tripwire dispensers, lever piston door)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct JungleTemplePiece {
    pub ob: OrientedBox,
}

impl JungleTemplePiece {
    pub fn generate(cx: i32, cz: i32, rng: &mut Legacy) -> Self {
        let dir = Dir::random_horizontal(rng);
        let bb = make_scattered_bb(cx * 16, 64, cz * 16, dir, 12, 10, 15);
        Self { ob: OrientedBox::new(bb, Some(dir)) }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut Legacy) {
        let avg_y = average_ground_y(world, self.ob.bb, 0);
        let dy = avg_y - self.ob.bb.min_y;
        let ob = OrientedBox::new(self.ob.bb.moved(0, dy, 0), self.ob.orientation);
        let b = &rine_data::get().blocks;
        let air = b.default_state("minecraft:air");
        let cobble = b.default_state("minecraft:cobblestone");
        let mossy = b.default_state("minecraft:mossy_cobblestone");
        let chis = b.default_state("minecraft:chiseled_stone_bricks");
        let st_n = b.parse_state("minecraft:cobblestone_stairs[facing=north]").unwrap_or(cobble);
        let st_s = b.parse_state("minecraft:cobblestone_stairs[facing=south]").unwrap_or(cobble);
        let st_e = b.parse_state("minecraft:cobblestone_stairs[facing=east]").unwrap_or(cobble);
        let st_w = b.parse_state("minecraft:cobblestone_stairs[facing=west]").unwrap_or(cobble);
        let pick_stone = |nf: &mut dyn FnMut() -> f32, _x: i32, _y: i32, _z: i32, _e: bool| {
            if nf() < 0.4 { cobble } else { mossy }
        };

        let mut pw = PieceWriter::new(ob, chunk_bb, world);
        pw.generate_box_with(0, -4, 0, 11, 0, 14, false, rng, pick_stone);
        pw.generate_box_with(2, 1, 2, 9, 2, 2, false, rng, pick_stone);
        pw.generate_box_with(2, 1, 12, 9, 2, 12, false, rng, pick_stone);
        pw.generate_box_with(2, 1, 3, 2, 2, 11, false, rng, pick_stone);
        pw.generate_box_with(9, 1, 3, 9, 2, 11, false, rng, pick_stone);
        pw.generate_box_with(1, 3, 1, 10, 6, 1, false, rng, pick_stone);
        pw.generate_box_with(1, 3, 13, 10, 6, 13, false, rng, pick_stone);
        pw.generate_box_with(1, 3, 2, 1, 6, 12, false, rng, pick_stone);
        pw.generate_box_with(10, 3, 2, 10, 6, 12, false, rng, pick_stone);
        pw.generate_box_with(2, 3, 2, 9, 3, 12, false, rng, pick_stone);
        pw.generate_box_with(2, 6, 2, 9, 6, 12, false, rng, pick_stone);
        pw.generate_box_with(3, 7, 3, 8, 7, 11, false, rng, pick_stone);
        pw.generate_box_with(4, 8, 4, 7, 8, 10, false, rng, pick_stone);
        pw.generate_air_box(3, 1, 3, 8, 2, 11);
        pw.generate_air_box(4, 3, 6, 7, 3, 9);
        pw.generate_air_box(2, 4, 2, 9, 5, 12);
        pw.generate_air_box(4, 6, 5, 7, 6, 9);
        pw.generate_air_box(5, 7, 6, 6, 7, 8);
        pw.generate_air_box(5, 1, 2, 6, 2, 2);
        pw.generate_air_box(5, 2, 12, 6, 2, 12);
        pw.generate_air_box(5, 5, 1, 6, 5, 1);
        pw.generate_air_box(5, 5, 13, 6, 5, 13);
        for &(x, z) in &[(1, 5), (10, 5), (1, 9), (10, 9)] {
            pw.place_block(air, x, 5, z);
        }
        for z in [0, 14] {
            for x in [2, 4, 7, 9] {
                pw.generate_box_with(x, 4, z, x, 5, z, false, rng, pick_stone);
            }
        }
        pw.generate_box_with(5, 6, 0, 6, 6, 0, false, rng, pick_stone);
        for x in [0, 11] {
            for z in (2..=12).step_by(2) {
                pw.generate_box_with(x, 4, z, x, 5, z, false, rng, pick_stone);
            }
            pw.generate_box_with(x, 6, 5, x, 6, 5, false, rng, pick_stone);
            pw.generate_box_with(x, 6, 9, x, 6, 9, false, rng, pick_stone);
        }
        for &(x, z) in &[(2, 2), (9, 2), (2, 12), (9, 12)] {
            pw.generate_box_with(x, 7, z, x, 9, z, false, rng, pick_stone);
        }
        for &(x, z) in &[(4, 4), (7, 4), (4, 10), (7, 10)] {
            pw.generate_box_with(x, 9, z, x, 9, z, false, rng, pick_stone);
        }
        pw.generate_box_with(5, 9, 7, 6, 9, 7, false, rng, pick_stone);
        for &(st, x, y, z) in &[
            (st_n, 5, 9, 6), (st_n, 6, 9, 6), (st_s, 5, 9, 8), (st_s, 6, 9, 8),
            (st_n, 4, 0, 0), (st_n, 5, 0, 0), (st_n, 6, 0, 0), (st_n, 7, 0, 0),
            (st_n, 4, 1, 8), (st_n, 4, 2, 9), (st_n, 4, 3, 10),
            (st_n, 7, 1, 8), (st_n, 7, 2, 9), (st_n, 7, 3, 10),
        ] {
            pw.place_block(st, x, y, z);
        }
        pw.generate_box_with(4, 1, 9, 4, 1, 9, false, rng, pick_stone);
        pw.generate_box_with(7, 1, 9, 7, 1, 9, false, rng, pick_stone);
        pw.generate_box_with(4, 1, 10, 7, 2, 10, false, rng, pick_stone);
        pw.generate_box_with(5, 4, 5, 6, 4, 5, false, rng, pick_stone);
        pw.place_block(st_e, 4, 4, 5);
        pw.place_block(st_w, 7, 4, 5);
        for i in 0..4 {
            pw.place_block(st_s, 5, -i, 6 + i);
            pw.place_block(st_s, 6, -i, 6 + i);
            pw.generate_air_box(5, -i, 7 + i, 6, -i, 9 + i);
        }
        pw.generate_air_box(1, -3, 12, 10, -1, 13);
        pw.generate_air_box(1, -3, 1, 3, -1, 13);
        pw.generate_air_box(1, -3, 1, 9, -1, 5);
        for z in (1..=13).step_by(2) {
            pw.generate_box_with(1, -3, z, 1, -2, z, false, rng, pick_stone);
        }
        for z in (2..=12).step_by(2) {
            pw.generate_box_with(1, -1, z, 3, -1, z, false, rng, pick_stone);
        }
        pw.generate_box_with(2, -2, 1, 5, -2, 1, false, rng, pick_stone);
        pw.generate_box_with(7, -2, 1, 9, -2, 1, false, rng, pick_stone);
        pw.generate_box_with(6, -3, 1, 6, -3, 1, false, rng, pick_stone);
        pw.generate_box_with(6, -1, 1, 6, -1, 1, false, rng, pick_stone);

        // Tripwire trap 1 + dispenser
        let hook_e = b.parse_state("minecraft:tripwire_hook[facing=east,attached=true]").unwrap_or(air);
        let hook_w = b.parse_state("minecraft:tripwire_hook[facing=west,attached=true]").unwrap_or(air);
        let hook_n = b.parse_state("minecraft:tripwire_hook[facing=north,attached=true]").unwrap_or(air);
        let hook_s = b.parse_state("minecraft:tripwire_hook[facing=south,attached=true]").unwrap_or(air);
        let tw_ew = b.parse_state("minecraft:tripwire[east=true,west=true,attached=true]").unwrap_or(air);
        let tw_ns = b.parse_state("minecraft:tripwire[north=true,south=true,attached=true]").unwrap_or(air);
        let wire_ns = b.parse_state("minecraft:redstone_wire[north=side,south=side]").unwrap_or(air);
        let wire_nw = b.parse_state("minecraft:redstone_wire[north=side,west=side]").unwrap_or(air);
        let wire_ew = b.parse_state("minecraft:redstone_wire[east=side,west=side]").unwrap_or(air);
        let wire_ws = b.parse_state("minecraft:redstone_wire[west=side,south=side]").unwrap_or(air);
        let wire_nsu = b.parse_state("minecraft:redstone_wire[north=side,south=up]").unwrap_or(air);
        let wire_all = b.parse_state("minecraft:redstone_wire[north=side,south=side,east=side,west=side]").unwrap_or(air);
        let vine_s = b.parse_state("minecraft:vine[south=true]").unwrap_or(air);
        let vine_e = b.parse_state("minecraft:vine[east=true]").unwrap_or(air);

        pw.place_block(hook_e, 1, -3, 8);
        pw.place_block(hook_w, 4, -3, 8);
        pw.place_block(tw_ew, 2, -3, 8);
        pw.place_block(tw_ew, 3, -3, 8);
        for z in 2..=7 {
            pw.place_block(wire_ns, 5, -3, z);
        }
        pw.place_block(wire_nw, 5, -3, 1);
        pw.place_block(wire_ew, 4, -3, 1);
        pw.place_block(mossy, 3, -3, 1);
        pw.create_dispenser(rng, 3, -2, 1, Dir::North, "minecraft:dispensers/jungle_temple");
        pw.place_block(vine_s, 3, -2, 2);

        // Tripwire trap 2 + main chest
        pw.place_block(hook_n, 7, -3, 1);
        pw.place_block(hook_s, 7, -3, 5);
        for z in 2..=4 {
            pw.place_block(tw_ns, 7, -3, z);
        }
        pw.place_block(wire_ew, 8, -3, 6);
        pw.place_block(wire_ws, 9, -3, 6);
        pw.place_block(wire_nsu, 9, -3, 5);
        pw.place_block(mossy, 9, -3, 4);
        pw.place_block(wire_ns, 9, -2, 4);
        pw.create_dispenser(rng, 9, -2, 3, Dir::West, "minecraft:dispensers/jungle_temple");
        pw.place_block(vine_e, 8, -1, 3);
        pw.place_block(vine_e, 8, -2, 3);
        pw.create_chest(rng, 8, -3, 3, "minecraft:chests/jungle_temple");

        for &(x, y, z) in &[
            (9, -3, 2), (8, -3, 1), (4, -3, 5), (5, -2, 5), (5, -1, 5),
            (6, -3, 5), (7, -2, 5), (7, -1, 5), (8, -3, 5),
        ] {
            pw.place_block(mossy, x, y, z);
        }
        pw.generate_box_with(9, -1, 1, 9, -1, 5, false, rng, pick_stone);
        // Secret lever puzzle room + hidden chest
        pw.generate_air_box(8, -3, 8, 10, -1, 10);
        let lever = b.parse_state("minecraft:lever[facing=north,face=wall]").unwrap_or(air);
        for x in 8..=10 {
            pw.place_block(chis, x, -2, 11);
            pw.place_block(lever, x, -2, 12);
        }
        pw.generate_box_with(8, -3, 8, 8, -3, 10, false, rng, pick_stone);
        pw.generate_box_with(10, -3, 8, 10, -3, 10, false, rng, pick_stone);
        pw.place_block(mossy, 10, -2, 9);
        pw.place_block(wire_ns, 8, -2, 9);
        pw.place_block(wire_ns, 8, -2, 10);
        pw.place_block(wire_all, 10, -1, 9);
        let sp_up = b.parse_state("minecraft:sticky_piston[facing=up]").unwrap_or(air);
        let sp_w = b.parse_state("minecraft:sticky_piston[facing=west]").unwrap_or(air);
        let rep = b.parse_state("minecraft:repeater[facing=north]").unwrap_or(air);
        pw.place_block(sp_up, 9, -2, 8);
        pw.place_block(sp_w, 10, -2, 8);
        pw.place_block(sp_w, 10, -1, 8);
        pw.place_block(rep, 10, -2, 10);
        pw.create_chest(rng, 9, -3, 10, "minecraft:chests/jungle_temple");
    }
}

// ---------------------------------------------------------------------------
// 5. Swamp Hut (Witch + Black Cat)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct SwampHutPiece {
    pub ob: OrientedBox,
}

impl SwampHutPiece {
    pub fn generate(cx: i32, cz: i32, rng: &mut Legacy) -> Self {
        let dir = Dir::random_horizontal(rng);
        let bb = make_scattered_bb(cx * 16, 64, cz * 16, dir, 7, 7, 9);
        Self { ob: OrientedBox::new(bb, Some(dir)) }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, _rng: &mut Legacy) {
        let avg_y = average_ground_y(world, self.ob.bb, 0);
        let dy = avg_y - self.ob.bb.min_y;
        let ob = OrientedBox::new(self.ob.bb.moved(0, dy, 0), self.ob.orientation);
        let b = &rine_data::get().blocks;
        let air = b.default_state("minecraft:air");
        let planks = b.default_state("minecraft:spruce_planks");
        let log = b.default_state("minecraft:oak_log");
        let fence = b.default_state("minecraft:oak_fence");
        let pot = b.default_state("minecraft:potted_red_mushroom");
        let craft = b.default_state("minecraft:crafting_table");
        let caul = b.default_state("minecraft:cauldron");
        let st_n = b.parse_state("minecraft:spruce_stairs[facing=north]").unwrap_or(planks);
        let st_s = b.parse_state("minecraft:spruce_stairs[facing=south]").unwrap_or(planks);
        let st_e = b.parse_state("minecraft:spruce_stairs[facing=east]").unwrap_or(planks);
        let st_w = b.parse_state("minecraft:spruce_stairs[facing=west]").unwrap_or(planks);
        let st_nor = b.parse_state("minecraft:spruce_stairs[facing=north,shape=outer_right]").unwrap_or(st_n);
        let st_nol = b.parse_state("minecraft:spruce_stairs[facing=north,shape=outer_left]").unwrap_or(st_n);
        let st_sol = b.parse_state("minecraft:spruce_stairs[facing=south,shape=outer_left]").unwrap_or(st_s);
        let st_sor = b.parse_state("minecraft:spruce_stairs[facing=south,shape=outer_right]").unwrap_or(st_s);

        let mut pw = PieceWriter::new(ob, chunk_bb, world);
        pw.generate_box(1, 1, 1, 5, 1, 7, planks, planks, false);
        pw.generate_box(1, 4, 2, 5, 4, 7, planks, planks, false);
        pw.generate_box(2, 1, 0, 4, 1, 0, planks, planks, false);
        pw.generate_box(2, 2, 2, 3, 3, 2, planks, planks, false);
        pw.generate_box(1, 2, 3, 1, 3, 6, planks, planks, false);
        pw.generate_box(5, 2, 3, 5, 3, 6, planks, planks, false);
        pw.generate_box(2, 2, 7, 4, 3, 7, planks, planks, false);
        for &(x, z) in &[(1, 2), (5, 2), (1, 7), (5, 7)] {
            pw.generate_box(x, 0, z, x, 3, z, log, log, false);
        }
        pw.place_block(fence, 2, 3, 2);
        pw.place_block(fence, 3, 3, 7);
        pw.place_block(air, 1, 3, 4);
        pw.place_block(air, 5, 3, 4);
        pw.place_block(air, 5, 3, 5);
        pw.place_block(pot, 1, 3, 5);
        pw.place_block(craft, 3, 2, 6);
        pw.place_block(caul, 4, 2, 6);
        pw.place_block(fence, 1, 2, 1);
        pw.place_block(fence, 5, 2, 1);
        pw.generate_box(0, 4, 1, 6, 4, 1, st_n, st_n, false);
        pw.generate_box(0, 4, 2, 0, 4, 7, st_e, st_e, false);
        pw.generate_box(6, 4, 2, 6, 4, 7, st_w, st_w, false);
        pw.generate_box(0, 4, 8, 6, 4, 8, st_s, st_s, false);
        pw.place_block(st_nor, 0, 4, 1);
        pw.place_block(st_nol, 6, 4, 1);
        pw.place_block(st_sol, 0, 4, 8);
        pw.place_block(st_sor, 6, 4, 8);
        for &(x, z) in &[(1, 2), (5, 2), (1, 7), (5, 7)] {
            pw.fill_column_down(log, x, -1, z);
        }
        pw.spawn_mob(2, 2, 5, "minecraft:witch", &[]);
        pw.spawn_mob(2, 2, 5, "minecraft:cat", &[("variant", Tag::String("minecraft:all_black".into()))]);
    }
}

/// Vanilla `StructurePiece.makeBoundingBox` for `ScatteredFeaturePiece`.
pub fn make_scattered_bb(x: i32, y: i32, z: i32, dir: Dir, w: i32, h: i32, d: i32) -> BoundingBox {
    if dir.axis() == super::super::geom::Axis::Z {
        BoundingBox::new(x, y, z, x + w - 1, y + h - 1, z + d - 1)
    } else {
        BoundingBox::new(x, y, z, x + d - 1, y + h - 1, z + w - 1)
    }
}
