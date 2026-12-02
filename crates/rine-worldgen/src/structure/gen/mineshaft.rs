//! Vanilla 26.3 Mineshaft generator (`MineshaftStructure` + `MineshaftPieces`).

use std::sync::OnceLock;

use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;

use crate::feature::heightmap::Kind as HmKind;
use crate::random::Rng;

use super::super::geom::{BoundingBox, Dir, OrientedBox};
use super::super::template::StructureAccess;
use super::{PieceWriter, StructurePiece, common_blocks};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MineshaftKind {
    Normal,
    Mesa,
}

struct MineshaftPalette {
    oak_log: u16,
    oak_planks: u16,
    oak_fence: u16,
    oak_fence_w: u16,
    oak_fence_e: u16,
    dark_log: u16,
    dark_planks: u16,
    dark_fence: u16,
    dark_fence_w: u16,
    dark_fence_e: u16,
    cobweb: u16,
    iron_chain: u16,
    rail_ns: u16,
    rail_ew: u16,
    wall_torch_s: u16,
    wall_torch_n: u16,
    oak_log_blk: u16,
    oak_planks_blk: u16,
    oak_fence_blk: u16,
    dark_log_blk: u16,
    dark_planks_blk: u16,
    dark_fence_blk: u16,
    iron_chain_blk: u16,
    lava_blk: u16,
    sand_blk: u16,
    red_sand_blk: u16,
    gravel_blk: u16,
    glow_lichen_blk: u16,
    seagrass_blk: u16,
    tall_seagrass_blk: u16,
}

fn palette() -> &'static MineshaftPalette {
    static PAL: OnceLock<MineshaftPalette> = OnceLock::new();
    PAL.get_or_init(|| {
        let b = &rine_data::init().blocks;
        let def = |n: &str| b.default_state(n);
        let blk = |n: &str| b.block(n).map_or(u16::MAX, |bi| bi.id as u16);
        let prop = |st: u16, k: &str, v: &str| b.with_prop(st, k, v).unwrap_or(st);
        let oak_fence = def("minecraft:oak_fence");
        let dark_fence = def("minecraft:dark_oak_fence");
        let rail = def("minecraft:rail");
        let wt = def("minecraft:wall_torch");
        MineshaftPalette {
            oak_log: def("minecraft:oak_log"),
            oak_planks: def("minecraft:oak_planks"),
            oak_fence,
            oak_fence_w: prop(oak_fence, "west", "true"),
            oak_fence_e: prop(oak_fence, "east", "true"),
            dark_log: def("minecraft:dark_oak_log"),
            dark_planks: def("minecraft:dark_oak_planks"),
            dark_fence,
            dark_fence_w: prop(dark_fence, "west", "true"),
            dark_fence_e: prop(dark_fence, "east", "true"),
            cobweb: def("minecraft:cobweb"),
            iron_chain: def("minecraft:iron_chain"),
            rail_ns: prop(rail, "shape", "north_south"),
            rail_ew: prop(rail, "shape", "east_west"),
            wall_torch_s: prop(wt, "facing", "south"),
            wall_torch_n: prop(wt, "facing", "north"),
            oak_log_blk: blk("minecraft:oak_log"),
            oak_planks_blk: blk("minecraft:oak_planks"),
            oak_fence_blk: blk("minecraft:oak_fence"),
            dark_log_blk: blk("minecraft:dark_oak_log"),
            dark_planks_blk: blk("minecraft:dark_oak_planks"),
            dark_fence_blk: blk("minecraft:dark_oak_fence"),
            iron_chain_blk: blk("minecraft:iron_chain"),
            lava_blk: blk("minecraft:lava"),
            sand_blk: blk("minecraft:sand"),
            red_sand_blk: blk("minecraft:red_sand"),
            gravel_blk: blk("minecraft:gravel"),
            glow_lichen_blk: blk("minecraft:glow_lichen"),
            seagrass_blk: blk("minecraft:seagrass"),
            tall_seagrass_blk: blk("minecraft:tall_seagrass"),
        }
    })
}

impl MineshaftKind {
    fn wood(self) -> u16 {
        let p = palette();
        if self == MineshaftKind::Normal { p.oak_log } else { p.dark_log }
    }
    fn planks(self) -> u16 {
        let p = palette();
        if self == MineshaftKind::Normal { p.oak_planks } else { p.dark_planks }
    }
    fn fence(self) -> u16 {
        let p = palette();
        if self == MineshaftKind::Normal { p.oak_fence } else { p.dark_fence }
    }
    fn fence_w(self) -> u16 {
        let p = palette();
        if self == MineshaftKind::Normal { p.oak_fence_w } else { p.dark_fence_w }
    }
    fn fence_e(self) -> u16 {
        let p = palette();
        if self == MineshaftKind::Normal { p.oak_fence_e } else { p.dark_fence_e }
    }
    fn is_own_block(self, state: u16) -> bool {
        let p = palette();
        let blk = rine_data::get().blocks.state(state).block;
        if blk == p.iron_chain_blk {
            return true;
        }
        if self == MineshaftKind::Normal {
            blk == p.oak_planks_blk || blk == p.oak_log_blk || blk == p.oak_fence_blk
        } else {
            blk == p.dark_planks_blk || blk == p.dark_log_blk || blk == p.dark_fence_blk
        }
    }
}

#[derive(Clone, Debug)]
pub enum MineshaftVariant {
    Room {
        entrances: Vec<BoundingBox>,
    },
    Corridor {
        has_rails: bool,
        spider_corridor: bool,
        num_sections: i32,
    },
    Crossing {
        direction: Dir,
        is_two_floored: bool,
    },
    Stairs,
}

#[derive(Clone, Debug)]
pub struct MineshaftPiece {
    pub kind: MineshaftKind,
    pub gen_depth: i32,
    pub ob: OrientedBox,
    pub variant: MineshaftVariant,
}

impl MineshaftPiece {
    fn offset_y(&mut self, dy: i32) {
        self.ob.bb = self.ob.bb.moved(0, dy, 0);
        if let MineshaftVariant::Room { entrances } = &mut self.variant {
            for e in entrances {
                *e = e.moved(0, dy, 0);
            }
        }
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut impl Rng) {
        if is_in_invalid_location(world, self.ob.bb, chunk_bb) {
            return;
        }
        match &self.variant {
            MineshaftVariant::Room { entrances } => self.place_room(world, chunk_bb, entrances),
            MineshaftVariant::Corridor { has_rails, spider_corridor, num_sections } => {
                self.place_corridor(world, chunk_bb, rng, *has_rails, *spider_corridor, *num_sections);
            }
            MineshaftVariant::Crossing { is_two_floored, .. } => {
                self.place_crossing(world, chunk_bb, *is_two_floored);
            }
            MineshaftVariant::Stairs => self.place_stairs(world, chunk_bb),
        }
    }

    fn place_room(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, entrances: &[BoundingBox]) {
        let ca = common_blocks().cave_air;
        let bb = self.ob.bb;
        let mut w = PieceWriter::new(self.ob, chunk_bb, world);
        generate_box_ms(&mut w, self.kind, bb.min_x, bb.min_y + 1, bb.min_z, bb.max_x, (bb.min_y + 3).min(bb.max_y), bb.max_z, ca, ca, false);
        for e in entrances {
            generate_box_ms(&mut w, self.kind, e.min_x, e.max_y - 2, e.min_z, e.max_x, e.max_y, e.max_z, ca, ca, false);
        }
        // `generateUpperHalfSphere`
        let (x0, y0, z0, x1, y1, z1) = (bb.min_x, bb.min_y + 4, bb.min_z, bb.max_x, bb.max_y, bb.max_z);
        let dx = (x1 - x0 + 1) as f32;
        let dy = (y1 - y0 + 1) as f32;
        let dz = (z1 - z0 + 1) as f32;
        let cx = x0 as f32 + dx * 0.5;
        let cz = z0 as f32 + dz * 0.5;
        for y in y0..=y1 {
            let ny = (y - y0) as f32 / dy;
            for x in x0..=x1 {
                let nx = (x as f32 - cx) / (dx * 0.5);
                for z in z0..=z1 {
                    let nz = (z as f32 - cz) / (dz * 0.5);
                    if nx * nx + ny * ny + nz * nz <= 1.05 {
                        place_block_ms(&mut w, self.kind, ca, x, y, z);
                    }
                }
            }
        }
    }

    fn place_corridor(
        &self,
        world: &mut dyn StructureAccess,
        chunk_bb: BoundingBox,
        rng: &mut impl Rng,
        has_rails: bool,
        spider_corridor: bool,
        num_sections: i32,
    ) {
        let ca = common_blocks().cave_air;
        let p = palette();
        let planks = self.kind.planks();
        let length = num_sections * 5 - 1;
        let mut has_placed_spider = false;
        let mut w = PieceWriter::new(self.ob, chunk_bb, world);

        generate_box_ms(&mut w, self.kind, 0, 0, 0, 2, 1, length, ca, ca, false);
        generate_maybe_box_ms(&mut w, self.kind, rng, 0.8, 0, 2, 0, 2, 2, length, ca, ca, false, false);
        if spider_corridor {
            generate_maybe_box_ms(&mut w, self.kind, rng, 0.6, 0, 0, 0, 2, 1, length, p.cobweb, ca, false, true);
        }

        for section in 0..num_sections {
            let z = 2 + section * 5;
            place_support(&mut w, self.kind, 0, 0, z, 2, 2, rng);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.1, 0, 2, z - 1);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.1, 2, 2, z - 1);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.1, 0, 2, z + 1);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.1, 2, 2, z + 1);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.05, 0, 2, z - 2);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.05, 2, 2, z - 2);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.05, 0, 2, z + 2);
            maybe_place_cobweb(&mut w, self.kind, rng, 0.05, 2, 2, z + 2);

            if rng.next_int_bound(100) == 0 {
                create_chest_minecart(&mut w, self.kind, rng, 2, 0, z - 1);
            }
            if rng.next_int_bound(100) == 0 {
                create_chest_minecart(&mut w, self.kind, rng, 0, 0, z + 1);
            }

            if spider_corridor && !has_placed_spider {
                let new_z = z - 1 + rng.next_int_bound(3);
                let pos = w.world_pos(1, 0, new_z);
                if chunk_bb.is_inside(pos) && is_interior(&w, 1, 0, new_z) {
                    has_placed_spider = true;
                    w.create_spawner(1, 0, new_z, "minecraft:cave_spider");
                }
            }
        }

        for x in 0..=2 {
            for z in 0..=length {
                set_planks_block(&mut w, planks, x, -1, z);
            }
        }

        place_double_support(&mut w, self.kind, 0, -1, 2);
        if num_sections > 1 {
            place_double_support(&mut w, self.kind, 0, -1, length - 2);
        }

        if has_rails {
            let b = &rine_data::get().blocks;
            for z in 0..=length {
                let floor = w.get_block(1, -1, z);
                if !b.is_air(floor) && b.has(floor, flag::OPAQUE) {
                    let prob = if is_interior(&w, 1, 0, z) { 0.7 } else { 0.9 };
                    if rng.next_float() < prob {
                        place_block_ms(&mut w, self.kind, p.rail_ns, 1, 0, z);
                    }
                }
            }
        }
    }

    fn place_crossing(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, is_two_floored: bool) {
        let ca = common_blocks().cave_air;
        let planks = self.kind.planks();
        let bb = self.ob.bb;
        let mut w = PieceWriter::new(self.ob, chunk_bb, world);
        if is_two_floored {
            generate_box_ms(&mut w, self.kind, bb.min_x + 1, bb.min_y, bb.min_z, bb.max_x - 1, bb.min_y + 2, bb.max_z, ca, ca, false);
            generate_box_ms(&mut w, self.kind, bb.min_x, bb.min_y, bb.min_z + 1, bb.max_x, bb.min_y + 2, bb.max_z - 1, ca, ca, false);
            generate_box_ms(&mut w, self.kind, bb.min_x + 1, bb.max_y - 2, bb.min_z, bb.max_x - 1, bb.max_y, bb.max_z, ca, ca, false);
            generate_box_ms(&mut w, self.kind, bb.min_x, bb.max_y - 2, bb.min_z + 1, bb.max_x, bb.max_y, bb.max_z - 1, ca, ca, false);
            generate_box_ms(&mut w, self.kind, bb.min_x + 1, bb.min_y + 3, bb.min_z + 1, bb.max_x - 1, bb.min_y + 3, bb.max_z - 1, ca, ca, false);
        } else {
            generate_box_ms(&mut w, self.kind, bb.min_x + 1, bb.min_y, bb.min_z, bb.max_x - 1, bb.max_y, bb.max_z, ca, ca, false);
            generate_box_ms(&mut w, self.kind, bb.min_x, bb.min_y, bb.min_z + 1, bb.max_x, bb.max_y, bb.max_z - 1, ca, ca, false);
        }
        place_crossing_pillar(&mut w, self.kind, bb.min_x + 1, bb.min_y, bb.min_z + 1, bb.max_y);
        place_crossing_pillar(&mut w, self.kind, bb.min_x + 1, bb.min_y, bb.max_z - 1, bb.max_y);
        place_crossing_pillar(&mut w, self.kind, bb.max_x - 1, bb.min_y, bb.min_z + 1, bb.max_y);
        place_crossing_pillar(&mut w, self.kind, bb.max_x - 1, bb.min_y, bb.max_z - 1, bb.max_y);
        let y = bb.min_y - 1;
        for x in bb.min_x..=bb.max_x {
            for z in bb.min_z..=bb.max_z {
                set_planks_block(&mut w, planks, x, y, z);
            }
        }
    }

    fn place_stairs(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox) {
        let ca = common_blocks().cave_air;
        let mut w = PieceWriter::new(self.ob, chunk_bb, world);
        generate_box_ms(&mut w, self.kind, 0, 5, 0, 2, 7, 1, ca, ca, false);
        generate_box_ms(&mut w, self.kind, 0, 0, 7, 2, 2, 8, ca, ca, false);
        for i in 0..5 {
            let y0 = 5 - i - if i < 4 { 1 } else { 0 };
            generate_box_ms(&mut w, self.kind, 0, y0, 2 + i, 2, 7 - i, 2 + i, ca, ca, false);
        }
    }
}

fn is_in_invalid_location(world: &dyn StructureAccess, bb: BoundingBox, chunk_bb: BoundingBox) -> bool {
    let x0 = (bb.min_x - 1).max(chunk_bb.min_x);
    let y0 = (bb.min_y - 1).max(chunk_bb.min_y);
    let z0 = (bb.min_z - 1).max(chunk_bb.min_z);
    let x1 = (bb.max_x + 1).min(chunk_bb.max_x);
    let y1 = (bb.max_y + 1).min(chunk_bb.max_y);
    let z1 = (bb.max_z + 1).min(chunk_bb.max_z);
    let b = &rine_data::get().blocks;
    let is_liq = |st: u16| b.has(st, flag::WATER | flag::LAVA);
    for x in x0..=x1 {
        for z in z0..=z1 {
            if is_liq(world.get_block((x, y0, z))) || is_liq(world.get_block((x, y1, z))) {
                return true;
            }
        }
    }
    for x in x0..=x1 {
        for y in y0..=y1 {
            if is_liq(world.get_block((x, y, z0))) || is_liq(world.get_block((x, y, z1))) {
                return true;
            }
        }
    }
    for z in z0..=z1 {
        for y in y0..=y1 {
            if is_liq(world.get_block((x0, y, z))) || is_liq(world.get_block((x1, y, z))) {
                return true;
            }
        }
    }
    false
}

fn is_interior(w: &PieceWriter<'_>, x: i32, y: i32, z: i32) -> bool {
    let p = w.world_pos(x, y, z);
    if !w.chunk_bb.is_inside(p) {
        return false;
    }
    let sky = w.world.height_at(HmKind::OceanFloorWg, p.0, p.2);
    p.1 < sky
}

fn is_replaceable_by_structures(st: u16) -> bool {
    let b = &rine_data::get().blocks;
    if b.is_air(st) || b.has(st, flag::WATER | flag::LAVA) {
        return true;
    }
    let p = palette();
    let blk = b.state(st).block;
    blk == p.glow_lichen_blk || blk == p.seagrass_blk || blk == p.tall_seagrass_blk
}

fn is_falling_block(st: u16) -> bool {
    let p = palette();
    let blk = rine_data::get().blocks.state(st).block;
    blk == p.sand_blk || blk == p.red_sand_blk || blk == p.gravel_blk
}

fn place_block_ms(w: &mut PieceWriter<'_>, kind: MineshaftKind, st: u16, x: i32, y: i32, z: i32) {
    let cur = w.get_block(x, y, z);
    if kind.is_own_block(cur) {
        return;
    }
    w.place_block(st, x, y, z);
}

#[allow(clippy::too_many_arguments)]
fn generate_box_ms(
    w: &mut PieceWriter<'_>,
    kind: MineshaftKind,
    x0: i32, y0: i32, z0: i32,
    x1: i32, y1: i32, z1: i32,
    edge: u16, fill: u16, skip_air: bool,
) {
    let b = &rine_data::get().blocks;
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                if skip_air && b.is_air(w.get_block(x, y, z)) {
                    continue;
                }
                let is_edge = y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1;
                place_block_ms(w, kind, if is_edge { edge } else { fill }, x, y, z);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn generate_maybe_box_ms(
    w: &mut PieceWriter<'_>,
    kind: MineshaftKind,
    rng: &mut impl Rng,
    prob: f32,
    x0: i32, y0: i32, z0: i32,
    x1: i32, y1: i32, z1: i32,
    edge: u16, fill: u16, skip_air: bool, has_to_be_inside: bool,
) {
    let b = &rine_data::get().blocks;
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                if rng.next_float() <= prob
                    && (!skip_air || !b.is_air(w.get_block(x, y, z)))
                    && (!has_to_be_inside || is_interior(w, x, y, z))
                {
                    let is_edge = y == y0 || y == y1 || x == x0 || x == x1 || z == z0 || z == z1;
                    place_block_ms(w, kind, if is_edge { edge } else { fill }, x, y, z);
                }
            }
        }
    }
}

fn set_planks_block(w: &mut PieceWriter<'_>, planks: u16, x: i32, y: i32, z: i32) {
    if is_interior(w, x, y, z) {
        let pos = w.world_pos(x, y, z);
        let existing = w.world.get_block(pos);
        if !rine_data::get().blocks.has(existing, flag::OPAQUE) {
            w.world.set_block(pos, planks);
        }
    }
}

fn place_crossing_pillar(w: &mut PieceWriter<'_>, kind: MineshaftKind, x: i32, y0: i32, z: i32, y1: i32) {
    if !rine_data::get().blocks.is_air(w.get_block(x, y1 + 1, z)) {
        let ca = common_blocks().cave_air;
        generate_box_ms(w, kind, x, y0, z, x, y1, z, kind.planks(), ca, false);
    }
}

#[allow(clippy::too_many_arguments)]
fn place_support(w: &mut PieceWriter<'_>, kind: MineshaftKind, x0: i32, y0: i32, z: i32, y1: i32, x1: i32, rng: &mut impl Rng) {
    let b = &rine_data::get().blocks;
    for x in x0..=x1 {
        if b.is_air(w.get_block(x, y1 + 1, z)) {
            return;
        }
    }
    let ca = common_blocks().cave_air;
    let p = palette();
    generate_box_ms(w, kind, x0, y0, z, x0, y1 - 1, z, kind.fence_w(), ca, false);
    generate_box_ms(w, kind, x1, y0, z, x1, y1 - 1, z, kind.fence_e(), ca, false);
    if rng.next_int_bound(4) == 0 {
        generate_box_ms(w, kind, x0, y1, z, x0, y1, z, kind.planks(), ca, false);
        generate_box_ms(w, kind, x1, y1, z, x1, y1, z, kind.planks(), ca, false);
    } else {
        generate_box_ms(w, kind, x0, y1, z, x1, y1, z, kind.planks(), ca, false);
        if rng.next_float() < 0.05 {
            place_block_ms(w, kind, p.wall_torch_s, x0 + 1, y1, z - 1);
        }
        if rng.next_float() < 0.05 {
            place_block_ms(w, kind, p.wall_torch_n, x0 + 1, y1, z + 1);
        }
    }
}

fn maybe_place_cobweb(w: &mut PieceWriter<'_>, kind: MineshaftKind, rng: &mut impl Rng, prob: f32, x: i32, y: i32, z: i32) {
    if is_interior(w, x, y, z) && rng.next_float() < prob {
        let wp = w.world_pos(x, y, z);
        let b = &rine_data::get().blocks;
        let mut sturdy = 0;
        for d in [Dir::Down, Dir::Up, Dir::North, Dir::South, Dir::West, Dir::East] {
            let np = d.offset(wp, 1);
            if w.chunk_bb.is_inside(np) && b.has(w.world.get_block(np), flag::OPAQUE) {
                sturdy += 1;
                if sturdy >= 2 {
                    place_block_ms(w, kind, palette().cobweb, x, y, z);
                    return;
                }
            }
        }
    }
}

fn create_chest_minecart(w: &mut PieceWriter<'_>, kind: MineshaftKind, rng: &mut impl Rng, x: i32, y: i32, z: i32) {
    let pos = w.world_pos(x, y, z);
    let b = &rine_data::get().blocks;
    if w.chunk_bb.is_inside(pos) && b.is_air(w.world.get_block(pos)) && !b.is_air(w.world.get_block((pos.0, pos.1 - 1, pos.2))) {
        let p = palette();
        let rail = if rng.next_bool() { p.rail_ns } else { p.rail_ew };
        place_block_ms(w, kind, rail, x, y, z);
        let seed = rng.next_long();
        let mut tag = Tag::compound()
            .with("id", Tag::String("minecraft:chest_minecart".into()))
            .with("LootTable", Tag::String("minecraft:chests/abandoned_mineshaft".into()));
        if seed != 0 {
            tag.put("LootTableSeed", Tag::Long(seed));
        }
        w.world.add_entity((pos.0 as f64 + 0.5, pos.1 as f64 + 0.5, pos.2 as f64 + 0.5), tag);
    }
}

fn place_double_support(w: &mut PieceWriter<'_>, kind: MineshaftKind, x: i32, y: i32, z: i32) {
    let b = &rine_data::get().blocks;
    let planks_blk = b.state(kind.planks()).block;
    if b.state(w.get_block(x, y, z)).block == planks_blk {
        fill_pillar_down_or_chain_up(w, kind, x, y, z);
    }
    if b.state(w.get_block(x + 2, y, z)).block == planks_blk {
        fill_pillar_down_or_chain_up(w, kind, x + 2, y, z);
    }
}

fn fill_pillar_down_or_chain_up(w: &mut PieceWriter<'_>, kind: MineshaftKind, x: i32, y: i32, z: i32) {
    let wp = w.world_pos(x, y, z);
    if !w.chunk_bb.is_inside(wp) {
        return;
    }
    let b = &rine_data::get().blocks;
    let p = palette();
    let world_y = wp.1;
    let min_y = w.world.min_y() + 1;
    let max_y = w.world.max_y();
    let mut check_below = true;
    let mut check_above = true;
    let mut dist = 1;
    while check_below || check_above {
        if check_below {
            let by = world_y - dist;
            let below = w.world.get_block((wp.0, by, wp.2));
            let empty = is_replaceable_by_structures(below) && b.state(below).block != p.lava_blk;
            if !empty && b.has(below, flag::OPAQUE) {
                let wood = kind.wood();
                for py in (by + 1)..world_y {
                    w.world.set_block((wp.0, py, wp.2), wood);
                }
                return;
            }
            check_below = dist <= 20 && empty && by > min_y;
        }
        if check_above {
            let ay = world_y + dist;
            let above = w.world.get_block((wp.0, ay, wp.2));
            let empty = is_replaceable_by_structures(above);
            if !empty && b.has(above, flag::OPAQUE) && !is_falling_block(above) {
                w.world.set_block((wp.0, world_y + 1, wp.2), kind.fence());
                for py in (world_y + 2)..ay {
                    w.world.set_block((wp.0, py, wp.2), p.iron_chain);
                }
                return;
            }
            check_above = dist <= 50 && empty && ay < max_y;
        }
        dist += 1;
    }
}

// ---------------------------------------------------------------------------
// Recursive Mineshaft tree builder
// ---------------------------------------------------------------------------

fn find_collision(pieces: &[MineshaftPiece], bb: BoundingBox) -> bool {
    pieces.iter().any(|p| p.ob.bb.intersects(bb))
}

fn find_corridor_size(pieces: &[MineshaftPiece], rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir) -> Option<BoundingBox> {
    let mut len = rng.next_int_bound(3) + 2;
    while len > 0 {
        let bl = len * 5;
        let bb = match dir {
            Dir::South => BoundingBox::new(0, 0, 0, 2, 2, bl - 1),
            Dir::West => BoundingBox::new(-(bl - 1), 0, 0, 0, 2, 2),
            Dir::East => BoundingBox::new(0, 0, 0, bl - 1, 2, 2),
            _ => BoundingBox::new(0, 0, -(bl - 1), 2, 2, 0),
        }
        .moved(fx, fy, fz);
        if !find_collision(pieces, bb) {
            return Some(bb);
        }
        len -= 1;
    }
    None
}

fn find_crossing(pieces: &[MineshaftPiece], rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir) -> Option<BoundingBox> {
    let y1 = if rng.next_int_bound(4) == 0 { 6 } else { 2 };
    let bb = match dir {
        Dir::South => BoundingBox::new(-1, 0, 0, 3, y1, 4),
        Dir::West => BoundingBox::new(-4, 0, -1, 0, y1, 3),
        Dir::East => BoundingBox::new(0, 0, -1, 4, y1, 3),
        _ => BoundingBox::new(-1, 0, -4, 3, y1, 0),
    }
    .moved(fx, fy, fz);
    if find_collision(pieces, bb) { None } else { Some(bb) }
}

fn find_stairs(pieces: &[MineshaftPiece], fx: i32, fy: i32, fz: i32, dir: Dir) -> Option<BoundingBox> {
    let bb = match dir {
        Dir::South => BoundingBox::new(0, -5, 0, 2, 2, 8),
        Dir::West => BoundingBox::new(-8, -5, 0, 0, 2, 2),
        Dir::East => BoundingBox::new(0, -5, 0, 8, 2, 2),
        _ => BoundingBox::new(0, -5, -8, 2, 2, 0),
    }
    .moved(fx, fy, fz);
    if find_collision(pieces, bb) { None } else { Some(bb) }
}

#[allow(clippy::too_many_arguments)]
fn generate_and_add(
    start_bb: BoundingBox,
    kind: MineshaftKind,
    pieces: &mut Vec<MineshaftPiece>,
    rng: &mut impl Rng,
    fx: i32, fy: i32, fz: i32,
    dir: Dir,
    depth: i32,
) -> Option<BoundingBox> {
    if depth > 8 {
        return None;
    }
    if (fx - start_bb.min_x).abs() > 80 || (fz - start_bb.min_z).abs() > 80 {
        return None;
    }
    let sel = rng.next_int_bound(100);
    let new_piece = if sel >= 80 {
        let bb = find_crossing(pieces, rng, fx, fy, fz, dir)?;
        MineshaftPiece {
            kind,
            gen_depth: depth + 1,
            ob: OrientedBox::new(bb, None),
            variant: MineshaftVariant::Crossing { direction: dir, is_two_floored: bb.y_span() > 3 },
        }
    } else if sel >= 70 {
        let bb = find_stairs(pieces, fx, fy, fz, dir)?;
        MineshaftPiece {
            kind,
            gen_depth: depth + 1,
            ob: OrientedBox::new(bb, Some(dir)),
            variant: MineshaftVariant::Stairs,
        }
    } else {
        let bb = find_corridor_size(pieces, rng, fx, fy, fz, dir)?;
        let has_rails = rng.next_int_bound(3) == 0;
        let spider_corridor = !has_rails && rng.next_int_bound(23) == 0;
        let num_sections = if matches!(dir, Dir::North | Dir::South) { bb.z_span() / 5 } else { bb.x_span() / 5 };
        MineshaftPiece {
            kind,
            gen_depth: depth + 1,
            ob: OrientedBox::new(bb, Some(dir)),
            variant: MineshaftVariant::Corridor { has_rails, spider_corridor, num_sections },
        }
    };
    let child_bb = new_piece.ob.bb;
    let idx = pieces.len();
    pieces.push(new_piece);
    add_children(idx, start_bb, kind, pieces, rng);
    Some(child_bb)
}

fn add_children(idx: usize, start_bb: BoundingBox, kind: MineshaftKind, pieces: &mut Vec<MineshaftPiece>, rng: &mut impl Rng) {
    let depth = pieces[idx].gen_depth;
    let bb = pieces[idx].ob.bb;
    let orient = pieces[idx].ob.orientation;
    let variant = pieces[idx].variant.clone();

    match variant {
        MineshaftVariant::Room { .. } => {
            let hs = (bb.y_span() - 4).max(1);
            let mut entrances = Vec::new();

            let mut pos = 0;
            while pos < bb.x_span() {
                pos += rng.next_int_bound(bb.x_span());
                if pos + 3 > bb.x_span() { break; }
                let fy = bb.min_y + rng.next_int_bound(hs) + 1;
                if let Some(cb) = generate_and_add(start_bb, kind, pieces, rng, bb.min_x + pos, fy, bb.min_z - 1, Dir::North, depth) {
                    entrances.push(BoundingBox::new(cb.min_x, cb.min_y, bb.min_z, cb.max_x, cb.max_y, bb.min_z + 1));
                }
                pos += 4;
            }
            pos = 0;
            while pos < bb.x_span() {
                pos += rng.next_int_bound(bb.x_span());
                if pos + 3 > bb.x_span() { break; }
                let fy = bb.min_y + rng.next_int_bound(hs) + 1;
                if let Some(cb) = generate_and_add(start_bb, kind, pieces, rng, bb.min_x + pos, fy, bb.max_z + 1, Dir::South, depth) {
                    entrances.push(BoundingBox::new(cb.min_x, cb.min_y, bb.max_z - 1, cb.max_x, cb.max_y, bb.max_z));
                }
                pos += 4;
            }
            pos = 0;
            while pos < bb.z_span() {
                pos += rng.next_int_bound(bb.z_span());
                if pos + 3 > bb.z_span() { break; }
                let fy = bb.min_y + rng.next_int_bound(hs) + 1;
                if let Some(cb) = generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, fy, bb.min_z + pos, Dir::West, depth) {
                    entrances.push(BoundingBox::new(bb.min_x, cb.min_y, cb.min_z, bb.min_x + 1, cb.max_y, cb.max_z));
                }
                pos += 4;
            }
            pos = 0;
            while pos < bb.z_span() {
                pos += rng.next_int_bound(bb.z_span());
                if pos + 3 > bb.z_span() { break; }
                let fy = bb.min_y + rng.next_int_bound(hs) + 1;
                if let Some(cb) = generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, fy, bb.min_z + pos, Dir::East, depth) {
                    entrances.push(BoundingBox::new(bb.max_x - 1, cb.min_y, cb.min_z, bb.max_x, cb.max_y, cb.max_z));
                }
                pos += 4;
            }
            if let MineshaftVariant::Room { entrances: ref mut e } = pieces[idx].variant {
                *e = entrances;
            }
        }
        MineshaftVariant::Corridor { .. } => {
            let end_sel = rng.next_int_bound(4);
            if let Some(o) = orient {
                let ry = bb.min_y - 1 + rng.next_int_bound(3);
                match o {
                    Dir::South => {
                        if end_sel <= 1 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x, ry, bb.max_z + 1, o, depth);
                        } else if end_sel == 2 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, ry, bb.max_z - 3, Dir::West, depth);
                        } else {
                            generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, ry, bb.max_z - 3, Dir::East, depth);
                        }
                    }
                    Dir::West => {
                        if end_sel <= 1 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, ry, bb.min_z, o, depth);
                        } else if end_sel == 2 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x, ry, bb.min_z - 1, Dir::North, depth);
                        } else {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x, ry, bb.max_z + 1, Dir::South, depth);
                        }
                    }
                    Dir::East => {
                        if end_sel <= 1 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, ry, bb.min_z, o, depth);
                        } else if end_sel == 2 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.max_x - 3, ry, bb.min_z - 1, Dir::North, depth);
                        } else {
                            generate_and_add(start_bb, kind, pieces, rng, bb.max_x - 3, ry, bb.max_z + 1, Dir::South, depth);
                        }
                    }
                    _ => {
                        if end_sel <= 1 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x, ry, bb.min_z - 1, o, depth);
                        } else if end_sel == 2 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, ry, bb.min_z, Dir::West, depth);
                        } else {
                            generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, ry, bb.min_z, Dir::East, depth);
                        }
                    }
                }
            }
            if depth < 8 {
                if !matches!(orient, Some(Dir::North | Dir::South)) {
                    let mut x = bb.min_x + 3;
                    while x + 3 <= bb.max_x {
                        let sel = rng.next_int_bound(5);
                        if sel == 0 {
                            generate_and_add(start_bb, kind, pieces, rng, x, bb.min_y, bb.min_z - 1, Dir::North, depth + 1);
                        } else if sel == 1 {
                            generate_and_add(start_bb, kind, pieces, rng, x, bb.min_y, bb.max_z + 1, Dir::South, depth + 1);
                        }
                        x += 5;
                    }
                } else {
                    let mut z = bb.min_z + 3;
                    while z + 3 <= bb.max_z {
                        let sel = rng.next_int_bound(5);
                        if sel == 0 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, bb.min_y, z, Dir::West, depth + 1);
                        } else if sel == 1 {
                            generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, bb.min_y, z, Dir::East, depth + 1);
                        }
                        z += 5;
                    }
                }
            }
        }
        MineshaftVariant::Crossing { direction, is_two_floored } => {
            match direction {
                Dir::South => {
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y, bb.max_z + 1, Dir::South, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, bb.min_y, bb.min_z + 1, Dir::West, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, bb.min_y, bb.min_z + 1, Dir::East, depth);
                }
                Dir::West => {
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y, bb.min_z - 1, Dir::North, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y, bb.max_z + 1, Dir::South, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, bb.min_y, bb.min_z + 1, Dir::West, depth);
                }
                Dir::East => {
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y, bb.min_z - 1, Dir::North, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y, bb.max_z + 1, Dir::South, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, bb.min_y, bb.min_z + 1, Dir::East, depth);
                }
                _ => {
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y, bb.min_z - 1, Dir::North, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, bb.min_y, bb.min_z + 1, Dir::West, depth);
                    generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, bb.min_y, bb.min_z + 1, Dir::East, depth);
                }
            }
            if is_two_floored {
                if rng.next_bool() {
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y + 4, bb.min_z - 1, Dir::North, depth);
                }
                if rng.next_bool() {
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, bb.min_y + 4, bb.min_z + 1, Dir::West, depth);
                }
                if rng.next_bool() {
                    generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, bb.min_y + 4, bb.min_z + 1, Dir::East, depth);
                }
                if rng.next_bool() {
                    generate_and_add(start_bb, kind, pieces, rng, bb.min_x + 1, bb.min_y + 4, bb.max_z + 1, Dir::South, depth);
                }
            }
        }
        MineshaftVariant::Stairs => {
            if let Some(o) = orient {
                match o {
                    Dir::South => { generate_and_add(start_bb, kind, pieces, rng, bb.min_x, bb.min_y, bb.max_z + 1, Dir::South, depth); }
                    Dir::West => { generate_and_add(start_bb, kind, pieces, rng, bb.min_x - 1, bb.min_y, bb.min_z, Dir::West, depth); }
                    Dir::East => { generate_and_add(start_bb, kind, pieces, rng, bb.max_x + 1, bb.min_y, bb.min_z, Dir::East, depth); }
                    _ => { generate_and_add(start_bb, kind, pieces, rng, bb.min_x, bb.min_y, bb.min_z - 1, Dir::North, depth); }
                }
            }
        }
    }
}

/// Generate a Mineshaft (`MineshaftStructure.generatePiecesAndAdjust`).
///
/// Returns `(pieces, y_offset)` so the caller can compute the exact generation-point Pos for biome check.
pub fn generate_mineshaft(
    cx: i32,
    cz: i32,
    kind: MineshaftKind,
    sea_level: i32,
    min_y: i32,
    surface_height: impl FnOnce(i32, i32) -> i32,
    rng: &mut impl Rng,
) -> (Vec<StructurePiece>, i32) {
    let _ = rng.next_double(); // vanilla `context.random().nextDouble()`
    let west = cx * 16 + 2;
    let north = cz * 16 + 2;
    let dx = 7 + rng.next_int_bound(6);
    let max_y = 54 + rng.next_int_bound(6);
    let dz = 7 + rng.next_int_bound(6);
    let room_bb = BoundingBox::new(west, 50, north, west + dx, max_y, north + dz);

    let mut pieces = Vec::with_capacity(48);
    pieces.push(MineshaftPiece {
        kind,
        gen_depth: 0,
        ob: OrientedBox::new(room_bb, None),
        variant: MineshaftVariant::Room { entrances: Vec::new() },
    });
    add_children(0, room_bb, kind, &mut pieces, rng);

    let full_bb = BoundingBox::encompassing(pieces.iter().map(|p| p.ob.bb)).unwrap_or(room_bb);
    let dy = if kind == MineshaftKind::Mesa {
        let center = full_bb.center();
        let surf = surface_height(center.0, center.2);
        let target_y = if surf <= sea_level {
            sea_level
        } else {
            sea_level + rng.next_int_bound(surf - sea_level + 1)
        };
        target_y - center.1
    } else {
        // `StructurePiecesBuilder.moveBelowSeaLevel(seaLevel, minY, random, 10)`
        let max_y_lim = sea_level - 10;
        let mut y1_pos = full_bb.y_span() + min_y + 1;
        if y1_pos < max_y_lim {
            y1_pos += rng.next_int_bound(max_y_lim - y1_pos);
        }
        y1_pos - full_bb.max_y
    };

    for p in &mut pieces {
        p.offset_y(dy);
    }
    (pieces.into_iter().map(StructurePiece::Mineshaft).collect(), dy)
}
