//! Vanilla 26.3 Woodland Mansion generator (`WoodlandMansionStructure` + `WoodlandMansionPieces`).

use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;

use crate::random::Rng;

use super::super::bundle::{self, TemplateBank};
use super::super::geom::{BoundingBox, Dir, Mirror, Pos, Rotation, template_bounding_box, transform_pos, zero_pos_with_transform};
use super::super::jigsaw::vanilla_shuffle;
use super::super::template::{StructureAccess, StructurePlaceSettings, StructureProcessor, place_template};
use super::{StructurePiece, chest_nbt};

#[derive(Clone, Debug)]
pub struct WoodlandMansionPiece {
    pub template_id: String,
    pub pos: Pos,
    pub rotation: Rotation,
    pub mirror: Mirror,
    pub bb: BoundingBox,
}

impl WoodlandMansionPiece {
    fn new(tb: &TemplateBank, name: &str, pos: Pos, rotation: Rotation, mirror: Mirror) -> Option<Self> {
        let full = format!("minecraft:woodland_mansion/{name}");
        let tpl = tb.get(&full)?;
        let bb = template_bounding_box(pos, rotation, (0, 0, 0), mirror, tpl.size);
        Some(Self { template_id: full, pos, rotation, mirror, bb })
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut impl Rng) {
        let Some(tpl) = bundle::templates().get(&self.template_id) else {
            return;
        };
        let settings = StructurePlaceSettings::default()
            .with_rotation(self.rotation)
            .with_mirror(self.mirror)
            .with_bounding_box(chunk_bb)
            .with_ignore_entities(true)
            .add_processor(StructureProcessor::ignore_structure_blocks());
        place_template(tpl, world, self.pos, self.pos, &settings, rng);

        let b = &rine_data::get().blocks;
        let air = b.default_state("minecraft:air");
        let chest_def = b.default_state("minecraft:chest");
        let Some(pal) = tpl.palettes.first() else { return };
        for &m_idx in &pal.data_markers {
            let blk = &pal.blocks[m_idx];
            let Some(Tag::String(marker)) = blk.nbt.as_ref().and_then(|t| t.get("metadata")) else {
                continue;
            };
            let tp = transform_pos(blk.pos, self.mirror, self.rotation, (0, 0, 0));
            let wp = (self.pos.0 + tp.0, self.pos.1 + tp.1, self.pos.2 + tp.2);
            if !chunk_bb.is_inside(wp) {
                continue;
            }
            if marker.starts_with("Chest") {
                let mut st = chest_def;
                let dir = match marker.as_str() {
                    "ChestWest" => Some(self.rotation.rotate_dir(Dir::West)),
                    "ChestEast" => Some(self.rotation.rotate_dir(Dir::East)),
                    "ChestSouth" => Some(self.rotation.rotate_dir(Dir::South)),
                    "ChestNorth" => Some(self.rotation.rotate_dir(Dir::North)),
                    _ => None,
                };
                if let Some(d) = dir {
                    st = b.with_prop(st, "facing", d.as_name()).unwrap_or(st);
                }
                world.set_block(wp, st);
                let seed = rng.next_long();
                world.set_block_entity(wp, chest_nbt("minecraft:chests/woodland_mansion", seed));
            } else {
                let (entity_id, count) = match marker.as_str() {
                    "Mage" => ("minecraft:evoker", 1),
                    "Warrior" => ("minecraft:vindicator", 1),
                    "Group of Allays" => ("minecraft:allay", rng.next_int_bound(3) + 1),
                    _ => continue,
                };
                for _ in 0..count {
                    let tag = Tag::compound()
                        .with("id", Tag::String(entity_id.into()))
                        .with("PersistenceRequired", Tag::Byte(1));
                    world.add_entity((wp.0 as f64 + 0.5, wp.1 as f64, wp.2 as f64 + 0.5), tag);
                }
                world.set_block(wp, air);
            }
        }
    }
}

/// Vanilla `WoodlandMansionStructure.afterPlace`: cobblestone foundation columns under the base floor.
pub fn after_place_mansion(world: &mut dyn StructureAccess, chunk_bb: BoundingBox, pieces: &[StructurePiece], full_bb: BoundingBox) {
    let b = &rine_data::get().blocks;
    let cobble = b.default_state("minecraft:cobblestone");
    let min_y = world.min_y();
    let y_start = full_bb.min_y;
    for x in chunk_bb.min_x..=chunk_bb.max_x {
        for z in chunk_bb.min_z..=chunk_bb.max_z {
            let p = (x, y_start, z);
            if !b.is_air(world.get_block(p))
                && full_bb.is_inside(p)
                && pieces.iter().any(|pc| pc.bounding_box().is_inside(p))
            {
                let mut y = y_start - 1;
                while y > min_y {
                    let st = world.get_block((x, y, z));
                    if !b.is_air(st) && !b.has(st, flag::WATER | flag::LAVA) {
                        break;
                    }
                    world.set_block((x, y, z), cobble);
                    y -= 1;
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Cellular automaton layout (`MansionGrid` + `SimpleGrid`)
// ---------------------------------------------------------------------------

const DEFAULT_SIZE: usize = 11;
const ROOM_1X1: i32 = 65536;
const ROOM_1X2: i32 = 131072;
const ROOM_2X2: i32 = 262144;
const ROOM_ORIGIN_FLAG: i32 = 1048576;
const ROOM_DOOR_FLAG: i32 = 2097152;
const ROOM_STAIRS_FLAG: i32 = 4194304;
const ROOM_CORRIDOR_FLAG: i32 = 8388608;
const ROOM_TYPE_MASK: i32 = 983040;
const ROOM_ID_MASK: i32 = 65535;

#[derive(Clone)]
struct SimpleGrid {
    grid: [i32; DEFAULT_SIZE * DEFAULT_SIZE],
    outside: i32,
}

impl SimpleGrid {
    fn new(outside: i32) -> Self {
        Self { grid: [0; DEFAULT_SIZE * DEFAULT_SIZE], outside }
    }
    fn get(&self, x: i32, y: i32) -> i32 {
        if x >= 0 && (x as usize) < DEFAULT_SIZE && y >= 0 && (y as usize) < DEFAULT_SIZE {
            self.grid[x as usize * DEFAULT_SIZE + y as usize]
        } else {
            self.outside
        }
    }
    fn set(&mut self, x: i32, y: i32, v: i32) {
        if x >= 0 && (x as usize) < DEFAULT_SIZE && y >= 0 && (y as usize) < DEFAULT_SIZE {
            self.grid[x as usize * DEFAULT_SIZE + y as usize] = v;
        }
    }
    fn set_rect(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, v: i32) {
        for y in y0..=y1 {
            for x in x0..=x1 {
                self.set(x, y, v);
            }
        }
    }
    fn set_if(&mut self, x: i32, y: i32, expected: i32, v: i32) {
        if self.get(x, y) == expected {
            self.set(x, y, v);
        }
    }
    fn edges_to(&self, x: i32, y: i32, v: i32) -> bool {
        self.get(x - 1, y) == v || self.get(x + 1, y) == v || self.get(x, y + 1) == v || self.get(x, y - 1) == v
    }
}

fn is_house(g: &SimpleGrid, x: i32, y: i32) -> bool {
    matches!(g.get(x, y), 1..=4)
}

fn dir_from_2d(v: i32) -> Dir {
    match v & 3 {
        0 => Dir::South,
        1 => Dir::West,
        2 => Dir::North,
        _ => Dir::East,
    }
}

struct MansionGrid {
    base_grid: SimpleGrid,
    third_floor_grid: SimpleGrid,
    floor_rooms: [SimpleGrid; 3],
    entrance_x: i32,
    entrance_y: i32,
}

impl MansionGrid {
    fn build(rng: &mut impl Rng) -> Self {
        let ex = 7;
        let ey = 4;
        let mut base = SimpleGrid::new(5);
        base.set_rect(ex, ey, ex + 1, ey + 1, 3);
        base.set_rect(ex - 1, ey, ex - 1, ey + 1, 2);
        base.set_rect(ex + 2, ey - 2, ex + 3, ey + 3, 5);
        base.set_rect(ex + 1, ey - 2, ex + 1, ey - 1, 1);
        base.set_rect(ex + 1, ey + 2, ex + 1, ey + 3, 1);
        base.set(ex - 1, ey - 1, 1);
        base.set(ex - 1, ey + 2, 1);
        base.set_rect(0, 0, 11, 1, 5);
        base.set_rect(0, 9, 11, 11, 5);
        Self::recursive_corridor(&mut base, ex, ey - 2, Dir::West, 6, rng);
        Self::recursive_corridor(&mut base, ex, ey + 3, Dir::West, 6, rng);
        Self::recursive_corridor(&mut base, ex - 2, ey - 1, Dir::West, 3, rng);
        Self::recursive_corridor(&mut base, ex - 2, ey + 2, Dir::West, 3, rng);
        while Self::clean_edges(&mut base) {}

        let mut floor_rooms = [SimpleGrid::new(5), SimpleGrid::new(5), SimpleGrid::new(5)];
        Self::identify_rooms(&base, &mut floor_rooms[0], rng);
        Self::identify_rooms(&base, &mut floor_rooms[1], rng);
        floor_rooms[0].set_rect(ex + 1, ey, ex + 1, ey + 1, ROOM_CORRIDOR_FLAG);
        floor_rooms[1].set_rect(ex + 1, ey, ex + 1, ey + 1, ROOM_CORRIDOR_FLAG);

        let mut third = SimpleGrid::new(5);
        Self::setup_third_floor(&base, &mut third, &mut floor_rooms, rng);
        Self::identify_rooms(&third, &mut floor_rooms[2], rng);

        Self { base_grid: base, third_floor_grid: third, floor_rooms, entrance_x: ex, entrance_y: ey }
    }

    fn is_room_id(&self, x: i32, y: i32, floor: usize, id: i32) -> bool {
        (self.floor_rooms[floor].get(x, y) & ROOM_ID_MASK) == id
    }

    fn get_1x2_dir(&self, x: i32, y: i32, floor: usize, id: i32) -> Option<Dir> {
        for d in [Dir::North, Dir::East, Dir::South, Dir::West] {
            if self.is_room_id(x + d.dx(), y + d.dz(), floor, id) {
                return Some(d);
            }
        }
        None
    }

    fn recursive_corridor(g: &mut SimpleGrid, x: i32, y: i32, heading: Dir, depth: i32, rng: &mut impl Rng) {
        if depth <= 0 {
            return;
        }
        g.set(x, y, 1);
        g.set_if(x + heading.dx(), y + heading.dz(), 0, 1);
        for _ in 0..8 {
            let next_dir = dir_from_2d(rng.next_int_bound(4));
            if next_dir != heading.opposite() && (next_dir != Dir::East || !rng.next_bool()) {
                let nx = x + heading.dx();
                let ny = y + heading.dz();
                if g.get(nx + next_dir.dx(), ny + next_dir.dz()) == 0
                    && g.get(nx + next_dir.dx() * 2, ny + next_dir.dz() * 2) == 0
                {
                    Self::recursive_corridor(g, nx + next_dir.dx(), ny + next_dir.dz(), next_dir, depth - 1, rng);
                    break;
                }
            }
        }
        let cw = heading.clock_wise();
        let ccw = heading.counter_clock_wise();
        g.set_if(x + cw.dx(), y + cw.dz(), 0, 2);
        g.set_if(x + ccw.dx(), y + ccw.dz(), 0, 2);
        g.set_if(x + heading.dx() + cw.dx(), y + heading.dz() + cw.dz(), 0, 2);
        g.set_if(x + heading.dx() + ccw.dx(), y + heading.dz() + ccw.dz(), 0, 2);
        g.set_if(x + heading.dx() * 2, y + heading.dz() * 2, 0, 2);
        g.set_if(x + cw.dx() * 2, y + cw.dz() * 2, 0, 2);
        g.set_if(x + ccw.dx() * 2, y + ccw.dz() * 2, 0, 2);
    }

    fn clean_edges(g: &mut SimpleGrid) -> bool {
        let mut touched = false;
        for y in 0..DEFAULT_SIZE as i32 {
            for x in 0..DEFAULT_SIZE as i32 {
                if g.get(x, y) == 0 {
                    let direct = is_house(g, x + 1, y) as i32
                        + is_house(g, x - 1, y) as i32
                        + is_house(g, x, y + 1) as i32
                        + is_house(g, x, y - 1) as i32;
                    if direct >= 3 {
                        g.set(x, y, 2);
                        touched = true;
                    } else if direct == 2 {
                        let diag = is_house(g, x + 1, y + 1) as i32
                            + is_house(g, x - 1, y + 1) as i32
                            + is_house(g, x + 1, y - 1) as i32
                            + is_house(g, x - 1, y - 1) as i32;
                        if diag <= 1 {
                            g.set(x, y, 2);
                            touched = true;
                        }
                    }
                }
            }
        }
        touched
    }

    fn setup_third_floor(base: &SimpleGrid, third: &mut SimpleGrid, floor_rooms: &mut [SimpleGrid; 3], rng: &mut impl Rng) {
        let mut potential = Vec::new();
        for y in 0..DEFAULT_SIZE as i32 {
            for x in 0..DEFAULT_SIZE as i32 {
                let rd = floor_rooms[1].get(x, y);
                if (rd & ROOM_TYPE_MASK) == ROOM_1X2 && (rd & ROOM_DOOR_FLAG) == ROOM_DOOR_FLAG {
                    potential.push((x, y));
                }
            }
        }
        if potential.is_empty() {
            third.set_rect(0, 0, DEFAULT_SIZE as i32, DEFAULT_SIZE as i32, 5);
            return;
        }
        let (rx, ry) = potential[rng.next_int_bound(potential.len() as i32) as usize];
        let rd = floor_rooms[1].get(rx, ry);
        floor_rooms[1].set(rx, ry, rd | ROOM_STAIRS_FLAG);
        let id = rd & ROOM_ID_MASK;
        let room_dir = [Dir::North, Dir::East, Dir::South, Dir::West]
            .into_iter()
            .find(|&d| (floor_rooms[1].get(rx + d.dx(), ry + d.dz()) & ROOM_ID_MASK) == id)
            .unwrap_or(Dir::North);
        let end_x = rx + room_dir.dx();
        let end_y = ry + room_dir.dz();

        for y in 0..DEFAULT_SIZE as i32 {
            for x in 0..DEFAULT_SIZE as i32 {
                if !is_house(base, x, y) {
                    third.set(x, y, 5);
                } else if x == rx && y == ry {
                    third.set(x, y, 3);
                } else if x == end_x && y == end_y {
                    third.set(x, y, 3);
                    floor_rooms[2].set(x, y, ROOM_CORRIDOR_FLAG);
                }
            }
        }
        let mut corridors = Vec::new();
        for d in [Dir::North, Dir::East, Dir::South, Dir::West] {
            if third.get(end_x + d.dx(), end_y + d.dz()) == 0 {
                corridors.push(d);
            }
        }
        if corridors.is_empty() {
            third.set_rect(0, 0, DEFAULT_SIZE as i32, DEFAULT_SIZE as i32, 5);
            floor_rooms[1].set(rx, ry, rd);
        } else {
            let cd = corridors[rng.next_int_bound(corridors.len() as i32) as usize];
            Self::recursive_corridor(third, end_x + cd.dx(), end_y + cd.dz(), cd, 4, rng);
            while Self::clean_edges(third) {}
        }
    }

    fn identify_rooms(from: &SimpleGrid, room_grid: &mut SimpleGrid, rng: &mut impl Rng) {
        let mut cells = Vec::new();
        for y in 0..DEFAULT_SIZE as i32 {
            for x in 0..DEFAULT_SIZE as i32 {
                if from.get(x, y) == 2 {
                    cells.push((x, y));
                }
            }
        }
        vanilla_shuffle(&mut cells, rng);
        let mut room_id = 10;
        for (x, y) in cells {
            if room_grid.get(x, y) != 0 {
                continue;
            }
            let (mut x0, mut x1, mut y0, mut y1) = (x, x, y, y);
            let mut rtype = ROOM_1X1;
            if room_grid.get(x + 1, y) == 0 && room_grid.get(x, y + 1) == 0 && room_grid.get(x + 1, y + 1) == 0
                && from.get(x + 1, y) == 2 && from.get(x, y + 1) == 2 && from.get(x + 1, y + 1) == 2
            {
                x1 += 1; y1 += 1; rtype = ROOM_2X2;
            } else if room_grid.get(x - 1, y) == 0 && room_grid.get(x, y + 1) == 0 && room_grid.get(x - 1, y + 1) == 0
                && from.get(x - 1, y) == 2 && from.get(x, y + 1) == 2 && from.get(x - 1, y + 1) == 2
            {
                x0 -= 1; y1 += 1; rtype = ROOM_2X2;
            } else if room_grid.get(x - 1, y) == 0 && room_grid.get(x, y - 1) == 0 && room_grid.get(x - 1, y - 1) == 0
                && from.get(x - 1, y) == 2 && from.get(x, y - 1) == 2 && from.get(x - 1, y - 1) == 2
            {
                x0 -= 1; y0 -= 1; rtype = ROOM_2X2;
            } else if room_grid.get(x + 1, y) == 0 && from.get(x + 1, y) == 2 {
                x1 += 1; rtype = ROOM_1X2;
            } else if room_grid.get(x, y + 1) == 0 && from.get(x, y + 1) == 2 {
                y1 += 1; rtype = ROOM_1X2;
            } else if room_grid.get(x - 1, y) == 0 && from.get(x - 1, y) == 2 {
                x0 -= 1; rtype = ROOM_1X2;
            } else if room_grid.get(x, y - 1) == 0 && from.get(x, y - 1) == 2 {
                y0 -= 1; rtype = ROOM_1X2;
            }

            let mut door_x = if rng.next_bool() { x0 } else { x1 };
            let mut door_y = if rng.next_bool() { y0 } else { y1 };
            let mut door_flag = ROOM_DOOR_FLAG;
            if !from.edges_to(door_x, door_y, 1) {
                door_x = if door_x == x0 { x1 } else { x0 };
                door_y = if door_y == y0 { y1 } else { y0 };
                if !from.edges_to(door_x, door_y, 1) {
                    door_y = if door_y == y0 { y1 } else { y0 };
                    if !from.edges_to(door_x, door_y, 1) {
                        door_x = if door_x == x0 { x1 } else { x0 };
                        door_y = if door_y == y0 { y1 } else { y0 };
                        if !from.edges_to(door_x, door_y, 1) {
                            door_flag = 0;
                            door_x = x0;
                            door_y = y0;
                        }
                    }
                }
            }
            for ry in y0..=y1 {
                for rx in x0..=x1 {
                    if rx == door_x && ry == door_y {
                        room_grid.set(rx, ry, ROOM_ORIGIN_FLAG | door_flag | rtype | room_id);
                    } else {
                        room_grid.set(rx, ry, rtype | room_id);
                    }
                }
            }
            room_id += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// Room template selectors & piece placer (`MansionPiecePlacer`)
// ---------------------------------------------------------------------------

fn room_1x1(floor: usize, rng: &mut impl Rng) -> String {
    if floor == 0 { format!("1x1_a{}", rng.next_int_bound(5) + 1) } else { format!("1x1_b{}", rng.next_int_bound(5) + 1) }
}
fn room_1x1_secret(rng: &mut impl Rng) -> String {
    format!("1x1_as{}", rng.next_int_bound(4) + 1)
}
fn room_1x2_side(floor: usize, is_stairs: bool, rng: &mut impl Rng) -> String {
    if floor == 0 {
        format!("1x2_a{}", rng.next_int_bound(9) + 1)
    } else if is_stairs {
        "1x2_c_stairs".to_string()
    } else {
        format!("1x2_c{}", rng.next_int_bound(4) + 1)
    }
}
fn room_1x2_front(floor: usize, is_stairs: bool, rng: &mut impl Rng) -> String {
    if floor == 0 {
        format!("1x2_b{}", rng.next_int_bound(5) + 1)
    } else if is_stairs {
        "1x2_d_stairs".to_string()
    } else {
        format!("1x2_d{}", rng.next_int_bound(5) + 1)
    }
}
fn room_1x2_secret(floor: usize, rng: &mut impl Rng) -> String {
    if floor == 0 { format!("1x2_s{}", rng.next_int_bound(2) + 1) } else { format!("1x2_se{}", rng.next_int_bound(1) + 1) }
}
fn room_2x2(floor: usize, rng: &mut impl Rng) -> String {
    if floor == 0 { format!("2x2_a{}", rng.next_int_bound(4) + 1) } else { format!("2x2_b{}", rng.next_int_bound(5) + 1) }
}

#[inline]
fn rel(pos: Pos, dir: Dir, n: i32) -> Pos {
    (pos.0 + dir.dx() * n, pos.1 + dir.dy() * n, pos.2 + dir.dz() * n)
}

#[inline]
fn above(pos: Pos, n: i32) -> Pos {
    (pos.0, pos.1 + n, pos.2)
}

struct PlacementData {
    rotation: Rotation,
    position: Pos,
    wall_type: &'static str,
}

fn push(tb: &TemplateBank, pieces: &mut Vec<WoodlandMansionPiece>, name: &str, pos: Pos, rot: Rotation, mirror: Mirror) {
    if let Some(p) = WoodlandMansionPiece::new(tb, name, pos, rot, mirror) {
        pieces.push(p);
    }
}

fn traverse_wall(tb: &TemplateBank, pieces: &mut Vec<WoodlandMansionPiece>, data: &mut PlacementData) {
    let p = rel(data.position, data.rotation.rotate_dir(Dir::East), 7);
    push(tb, pieces, data.wall_type, p, data.rotation, Mirror::None);
    data.position = rel(data.position, data.rotation.rotate_dir(Dir::South), 8);
}

fn traverse_turn(tb: &TemplateBank, pieces: &mut Vec<WoodlandMansionPiece>, data: &mut PlacementData) {
    data.position = rel(data.position, data.rotation.rotate_dir(Dir::South), -1);
    push(tb, pieces, "wall_corner", data.position, data.rotation, Mirror::None);
    data.position = rel(data.position, data.rotation.rotate_dir(Dir::South), -7);
    data.position = rel(data.position, data.rotation.rotate_dir(Dir::West), -6);
    data.rotation = data.rotation.rotated(Rotation::Cw90);
}

fn traverse_inner_turn(data: &mut PlacementData) {
    data.position = rel(data.position, data.rotation.rotate_dir(Dir::South), 6);
    data.position = rel(data.position, data.rotation.rotate_dir(Dir::East), 8);
    data.rotation = data.rotation.rotated(Rotation::Ccw90);
}

#[allow(clippy::too_many_arguments)]
fn traverse_outer_walls(
    tb: &TemplateBank,
    pieces: &mut Vec<WoodlandMansionPiece>,
    data: &mut PlacementData,
    grid: &SimpleGrid,
    mut dir: Dir,
    start_x: i32,
    start_y: i32,
    end_x: i32,
    end_y: i32,
) {
    let (mut gx, mut gy) = (start_x, start_y);
    let start_dir = dir;
    loop {
        if !is_house(grid, gx + dir.dx(), gy + dir.dz()) {
            traverse_turn(tb, pieces, data);
            dir = dir.clock_wise();
            if gx != end_x || gy != end_y || start_dir != dir {
                traverse_wall(tb, pieces, data);
            }
        } else if is_house(grid, gx + dir.dx(), gy + dir.dz())
            && is_house(grid, gx + dir.dx() + dir.counter_clock_wise().dx(), gy + dir.dz() + dir.counter_clock_wise().dz())
        {
            traverse_inner_turn(data);
            gx += dir.dx();
            gy += dir.dz();
            dir = dir.counter_clock_wise();
        } else {
            gx += dir.dx();
            gy += dir.dz();
            if gx != end_x || gy != end_y || start_dir != dir {
                traverse_wall(tb, pieces, data);
            }
        }
        if gx == end_x && gy == end_y && start_dir == dir {
            break;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn create_roof(
    tb: &TemplateBank,
    pieces: &mut Vec<WoodlandMansionPiece>,
    roof_origin: Pos,
    rot: Rotation,
    start_x: i32,
    start_y: i32,
    grid: &SimpleGrid,
    above_grid: Option<&SimpleGrid>,
) {
    let rs = rot.rotate_dir(Dir::South);
    let re = rot.rotate_dir(Dir::East);
    let rw = rot.rotate_dir(Dir::West);
    let rn = rot.rotate_dir(Dir::North);

    for y in 0..DEFAULT_SIZE as i32 {
        for x in 0..DEFAULT_SIZE as i32 {
            let pos = rel(rel(roof_origin, rs, 8 + (y - start_y) * 8), re, (x - start_x) * 8);
            let is_above = above_grid.is_some_and(|ag| is_house(ag, x, y));
            if is_house(grid, x, y) && !is_above {
                push(tb, pieces, "roof", above(pos, 3), rot, Mirror::None);
                if !is_house(grid, x + 1, y) {
                    push(tb, pieces, "roof_front", rel(pos, re, 6), rot, Mirror::None);
                }
                if !is_house(grid, x - 1, y) {
                    push(tb, pieces, "roof_front", rel(pos, rs, 7), rot.rotated(Rotation::Cw180), Mirror::None);
                }
                if !is_house(grid, x, y - 1) {
                    push(tb, pieces, "roof_front", rel(pos, rw, 1), rot.rotated(Rotation::Ccw90), Mirror::None);
                }
                if !is_house(grid, x, y + 1) {
                    push(tb, pieces, "roof_front", rel(rel(pos, re, 6), rs, 6), rot.rotated(Rotation::Cw90), Mirror::None);
                }
            }
        }
    }

    if let Some(ag) = above_grid {
        for y in 0..DEFAULT_SIZE as i32 {
            for x in 0..DEFAULT_SIZE as i32 {
                let pos = rel(rel(roof_origin, rs, 8 + (y - start_y) * 8), re, (x - start_x) * 8);
                if is_house(grid, x, y) && is_house(ag, x, y) {
                    if !is_house(grid, x + 1, y) {
                        push(tb, pieces, "small_wall", rel(pos, re, 7), rot, Mirror::None);
                    }
                    if !is_house(grid, x - 1, y) {
                        push(tb, pieces, "small_wall", rel(rel(pos, rw, 1), rs, 6), rot.rotated(Rotation::Cw180), Mirror::None);
                    }
                    if !is_house(grid, x, y - 1) {
                        push(tb, pieces, "small_wall", rel(pos, rn, 1), rot.rotated(Rotation::Ccw90), Mirror::None);
                    }
                    if !is_house(grid, x, y + 1) {
                        push(tb, pieces, "small_wall", rel(rel(pos, re, 6), rs, 7), rot.rotated(Rotation::Cw90), Mirror::None);
                    }
                    if !is_house(grid, x + 1, y) {
                        if !is_house(grid, x, y - 1) {
                            push(tb, pieces, "small_wall_corner", rel(rel(pos, re, 7), rn, 2), rot, Mirror::None);
                        }
                        if !is_house(grid, x, y + 1) {
                            push(tb, pieces, "small_wall_corner", rel(rel(pos, re, 8), rs, 7), rot.rotated(Rotation::Cw90), Mirror::None);
                        }
                    }
                    if !is_house(grid, x - 1, y) {
                        if !is_house(grid, x, y - 1) {
                            push(tb, pieces, "small_wall_corner", rel(rel(pos, rw, 2), rn, 1), rot.rotated(Rotation::Ccw90), Mirror::None);
                        }
                        if !is_house(grid, x, y + 1) {
                            push(tb, pieces, "small_wall_corner", rel(rel(pos, rw, 1), rs, 8), rot.rotated(Rotation::Cw180), Mirror::None);
                        }
                    }
                }
            }
        }
    }

    for y in 0..DEFAULT_SIZE as i32 {
        for x in 0..DEFAULT_SIZE as i32 {
            let pos = rel(rel(roof_origin, rs, 8 + (y - start_y) * 8), re, (x - start_x) * 8);
            let is_above = above_grid.is_some_and(|ag| is_house(ag, x, y));
            if is_house(grid, x, y) && !is_above {
                if !is_house(grid, x + 1, y) {
                    let p2 = rel(pos, re, 6);
                    if !is_house(grid, x, y + 1) {
                        push(tb, pieces, "roof_corner", rel(p2, rs, 6), rot, Mirror::None);
                    } else if is_house(grid, x + 1, y + 1) {
                        push(tb, pieces, "roof_inner_corner", rel(p2, rs, 5), rot, Mirror::None);
                    }
                    if !is_house(grid, x, y - 1) {
                        push(tb, pieces, "roof_corner", p2, rot.rotated(Rotation::Ccw90), Mirror::None);
                    } else if is_house(grid, x + 1, y - 1) {
                        push(tb, pieces, "roof_inner_corner", rel(rel(pos, re, 9), rn, 2), rot.rotated(Rotation::Cw90), Mirror::None);
                    }
                }
                if !is_house(grid, x - 1, y) {
                    if !is_house(grid, x, y + 1) {
                        push(tb, pieces, "roof_corner", rel(pos, rs, 6), rot.rotated(Rotation::Cw90), Mirror::None);
                    } else if is_house(grid, x - 1, y + 1) {
                        push(tb, pieces, "roof_inner_corner", rel(rel(pos, rs, 8), rw, 3), rot.rotated(Rotation::Ccw90), Mirror::None);
                    }
                    if !is_house(grid, x, y - 1) {
                        push(tb, pieces, "roof_corner", pos, rot.rotated(Rotation::Cw180), Mirror::None);
                    } else if is_house(grid, x - 1, y - 1) {
                        push(tb, pieces, "roof_inner_corner", rel(pos, rs, 1), rot.rotated(Rotation::Cw180), Mirror::None);
                    }
                }
            }
        }
    }
}

/// Generate all pieces for a Woodland Mansion (`WoodlandMansionPieces.generateMansion`).
pub fn generate_woodland_mansion(origin: Pos, rotation: Rotation, rng: &mut impl Rng) -> Vec<StructurePiece> {
    let tb = bundle::templates();
    let mansion = MansionGrid::build(rng);
    let mut pieces = Vec::with_capacity(256);

    let mut data = PlacementData { rotation, position: origin, wall_type: "wall_flat" };
    // Entrance
    push(tb, &mut pieces, "entrance", rel(data.position, data.rotation.rotate_dir(Dir::West), 9), data.rotation, Mirror::None);
    data.position = rel(data.position, data.rotation.rotate_dir(Dir::South), 16);

    let mut second_data = PlacementData { position: above(data.position, 8), rotation: data.rotation, wall_type: "wall_window" };
    let start_x = mansion.entrance_x + 1;
    let start_y = mansion.entrance_y + 1;
    let end_x = mansion.entrance_x + 1;
    let end_y = mansion.entrance_y;
    traverse_outer_walls(tb, &mut pieces, &mut data, &mansion.base_grid, Dir::South, start_x, start_y, end_x, end_y);
    traverse_outer_walls(tb, &mut pieces, &mut second_data, &mansion.base_grid, Dir::South, start_x, start_y, end_x, end_y);

    let mut third_data = PlacementData { position: above(data.position, 19), rotation: data.rotation, wall_type: "wall_window" };
    let rs = rotation.rotate_dir(Dir::South);
    let re = rotation.rotate_dir(Dir::East);
    let rw = rotation.rotate_dir(Dir::West);
    let rn = rotation.rotate_dir(Dir::North);

    'outer: for y in 0..DEFAULT_SIZE as i32 {
        for x in (0..DEFAULT_SIZE as i32).rev() {
            if is_house(&mansion.third_floor_grid, x, y) {
                third_data.position = rel(third_data.position, rs, 8 + (y - start_y) * 8);
                third_data.position = rel(third_data.position, re, (x - start_x) * 8);
                traverse_wall(tb, &mut pieces, &mut third_data);
                traverse_outer_walls(tb, &mut pieces, &mut third_data, &mansion.third_floor_grid, Dir::South, x, y, x, y);
                break 'outer;
            }
        }
    }

    create_roof(tb, &mut pieces, above(origin, 16), rotation, start_x, start_y, &mansion.base_grid, Some(&mansion.third_floor_grid));
    create_roof(tb, &mut pieces, above(origin, 27), rotation, start_x, start_y, &mansion.third_floor_grid, None);

    let mut door_dirs = Vec::with_capacity(4);
    for floor in 0..3usize {
        let floor_origin = above(origin, 8 * floor as i32 + if floor == 2 { 3 } else { 0 });
        let rooms = &mansion.floor_rooms[floor];
        let grid = if floor == 2 { &mansion.third_floor_grid } else { &mansion.base_grid };
        let south_carpet = if floor == 0 { "carpet_south_1" } else { "carpet_south_2" };
        let west_carpet = if floor == 0 { "carpet_west_1" } else { "carpet_west_2" };

        for y in 0..DEFAULT_SIZE as i32 {
            for x in 0..DEFAULT_SIZE as i32 {
                if grid.get(x, y) == 1 {
                    let pos = rel(rel(floor_origin, rs, 8 + (y - start_y) * 8), re, (x - start_x) * 8);
                    push(tb, &mut pieces, "corridor_floor", pos, rotation, Mirror::None);
                    if grid.get(x, y - 1) == 1 || (rooms.get(x, y - 1) & ROOM_CORRIDOR_FLAG) == ROOM_CORRIDOR_FLAG {
                        push(tb, &mut pieces, "carpet_north", above(rel(pos, re, 1), 1), rotation, Mirror::None);
                    }
                    if grid.get(x + 1, y) == 1 || (rooms.get(x + 1, y) & ROOM_CORRIDOR_FLAG) == ROOM_CORRIDOR_FLAG {
                        push(tb, &mut pieces, "carpet_east", above(rel(rel(pos, rs, 1), re, 5), 1), rotation, Mirror::None);
                    }
                    if grid.get(x, y + 1) == 1 || (rooms.get(x, y + 1) & ROOM_CORRIDOR_FLAG) == ROOM_CORRIDOR_FLAG {
                        push(tb, &mut pieces, south_carpet, rel(rel(pos, rs, 5), rw, 1), rotation, Mirror::None);
                    }
                    if grid.get(x - 1, y) == 1 || (rooms.get(x - 1, y) & ROOM_CORRIDOR_FLAG) == ROOM_CORRIDOR_FLAG {
                        push(tb, &mut pieces, west_carpet, rel(rel(pos, rw, 1), rn, 1), rotation, Mirror::None);
                    }
                }
            }
        }

        let wall_piece = if floor == 0 { "indoors_wall_1" } else { "indoors_wall_2" };
        let door_piece = if floor == 0 { "indoors_door_1" } else { "indoors_door_2" };
        for y in 0..DEFAULT_SIZE as i32 {
            for x in 0..DEFAULT_SIZE as i32 {
                let mut third_start = floor == 2 && grid.get(x, y) == 3;
                if grid.get(x, y) != 2 && !third_start {
                    continue;
                }
                let rd = rooms.get(x, y);
                let rtype = rd & ROOM_TYPE_MASK;
                let rid = rd & ROOM_ID_MASK;
                third_start = third_start && (rd & ROOM_CORRIDOR_FLAG) == ROOM_CORRIDOR_FLAG;
                door_dirs.clear();
                if (rd & ROOM_DOOR_FLAG) == ROOM_DOOR_FLAG {
                    for d in [Dir::North, Dir::East, Dir::South, Dir::West] {
                        if grid.get(x + d.dx(), y + d.dz()) == 1 {
                            door_dirs.push(d);
                        }
                    }
                }
                let door_dir = if !door_dirs.is_empty() {
                    Some(door_dirs[rng.next_int_bound(door_dirs.len() as i32) as usize])
                } else if (rd & ROOM_ORIGIN_FLAG) == ROOM_ORIGIN_FLAG {
                    Some(Dir::Up)
                } else {
                    None
                };

                let room_pos = rel(rel(floor_origin, rs, 8 + (y - start_y) * 8), re, -1 + (x - start_x) * 8);
                if is_house(grid, x - 1, y) && !mansion.is_room_id(x - 1, y, floor, rid) {
                    push(tb, &mut pieces, if door_dir == Some(Dir::West) { door_piece } else { wall_piece }, room_pos, rotation, Mirror::None);
                }
                if grid.get(x + 1, y) == 1 && !third_start {
                    push(tb, &mut pieces, if door_dir == Some(Dir::East) { door_piece } else { wall_piece }, rel(room_pos, re, 8), rotation, Mirror::None);
                }
                if is_house(grid, x, y + 1) && !mansion.is_room_id(x, y + 1, floor, rid) {
                    let p = rel(rel(room_pos, rs, 7), re, 7);
                    push(tb, &mut pieces, if door_dir == Some(Dir::South) { door_piece } else { wall_piece }, p, rotation.rotated(Rotation::Cw90), Mirror::None);
                }
                if grid.get(x, y - 1) == 1 && !third_start {
                    let p = rel(rel(room_pos, rn, 1), re, 7);
                    push(tb, &mut pieces, if door_dir == Some(Dir::North) { door_piece } else { wall_piece }, p, rotation.rotated(Rotation::Cw90), Mirror::None);
                }

                if rtype == ROOM_1X1 {
                    let mut prot = Rotation::None;
                    let mut rname = room_1x1(floor, rng);
                    match door_dir {
                        Some(Dir::East) => {}
                        Some(Dir::North) => prot = prot.rotated(Rotation::Ccw90),
                        Some(Dir::West) => prot = prot.rotated(Rotation::Cw180),
                        Some(Dir::South) => prot = prot.rotated(Rotation::Cw90),
                        _ => rname = room_1x1_secret(rng),
                    }
                    let orient = zero_pos_with_transform((1, 0, 0), Mirror::None, prot, 7, 7);
                    prot = prot.rotated(rotation);
                    let ro = transform_pos(orient, Mirror::None, rotation, (0, 0, 0));
                    let p = (room_pos.0 + ro.0, room_pos.1, room_pos.2 + ro.2);
                    push(tb, &mut pieces, &rname, p, prot, Mirror::None);
                } else if rtype == ROOM_1X2 {
                    if let (Some(dd), Some(rdir)) = (door_dir, mansion.get_1x2_dir(x, y, floor, rid)) {
                        let is_stairs = (rd & ROOM_STAIRS_FLAG) == ROOM_STAIRS_FLAG;
                        add_room_1x2(tb, &mut pieces, room_pos, rotation, rdir, dd, floor, is_stairs, rng);
                    }
                } else if rtype == ROOM_2X2 {
                    if let Some(dd) = door_dir {
                        if dd == Dir::Up {
                            push(tb, &mut pieces, "2x2_s1", rel(room_pos, re, 1), rotation, Mirror::None);
                        } else {
                            let mut rdir = dd.clock_wise();
                            if !mansion.is_room_id(x + rdir.dx(), y + rdir.dz(), floor, rid) {
                                rdir = rdir.opposite();
                            }
                            add_room_2x2(tb, &mut pieces, room_pos, rotation, rdir, dd, floor, rng);
                        }
                    }
                }
            }
        }
    }

    pieces.into_iter().map(StructurePiece::WoodlandMansion).collect()
}

#[allow(clippy::too_many_arguments)]
fn add_room_1x2(
    tb: &TemplateBank,
    pieces: &mut Vec<WoodlandMansionPiece>,
    room_pos: Pos,
    rot: Rotation,
    rdir: Dir,
    dd: Dir,
    floor: usize,
    is_stairs: bool,
    rng: &mut impl Rng,
) {
    let re = rot.rotate_dir(Dir::East);
    let rs = rot.rotate_dir(Dir::South);
    let rw = rot.rotate_dir(Dir::West);
    let rn = rot.rotate_dir(Dir::North);
    match (dd, rdir) {
        (Dir::East, Dir::South) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(room_pos, re, 1), rot, Mirror::None),
        (Dir::East, Dir::North) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(rel(room_pos, re, 1), rs, 6), rot, Mirror::LeftRight),
        (Dir::West, Dir::North) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(rel(room_pos, re, 7), rs, 6), rot.rotated(Rotation::Cw180), Mirror::None),
        (Dir::West, Dir::South) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(room_pos, re, 7), rot, Mirror::FrontBack),
        (Dir::South, Dir::East) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(room_pos, re, 1), rot.rotated(Rotation::Cw90), Mirror::LeftRight),
        (Dir::South, Dir::West) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(room_pos, re, 7), rot.rotated(Rotation::Cw90), Mirror::None),
        (Dir::North, Dir::West) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(rel(room_pos, re, 7), rs, 6), rot.rotated(Rotation::Cw90), Mirror::FrontBack),
        (Dir::North, Dir::East) => push(tb, pieces, &room_1x2_side(floor, is_stairs, rng), rel(rel(room_pos, re, 1), rs, 6), rot.rotated(Rotation::Ccw90), Mirror::None),
        (Dir::South, Dir::North) => push(tb, pieces, &room_1x2_front(floor, is_stairs, rng), rel(rel(room_pos, re, 1), rn, 8), rot, Mirror::None),
        (Dir::North, Dir::South) => push(tb, pieces, &room_1x2_front(floor, is_stairs, rng), rel(rel(room_pos, re, 7), rs, 14), rot.rotated(Rotation::Cw180), Mirror::None),
        (Dir::West, Dir::East) => push(tb, pieces, &room_1x2_front(floor, is_stairs, rng), rel(room_pos, re, 15), rot.rotated(Rotation::Cw90), Mirror::None),
        (Dir::East, Dir::West) => push(tb, pieces, &room_1x2_front(floor, is_stairs, rng), rel(rel(room_pos, rw, 7), rs, 6), rot.rotated(Rotation::Ccw90), Mirror::None),
        (Dir::Up, Dir::East) => push(tb, pieces, &room_1x2_secret(floor, rng), rel(room_pos, re, 15), rot.rotated(Rotation::Cw90), Mirror::None),
        (Dir::Up, Dir::South) => push(tb, pieces, &room_1x2_secret(floor, rng), rel(room_pos, re, 1), rot, Mirror::None),
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn add_room_2x2(
    tb: &TemplateBank,
    pieces: &mut Vec<WoodlandMansionPiece>,
    room_pos: Pos,
    rot: Rotation,
    rdir: Dir,
    dd: Dir,
    floor: usize,
    rng: &mut impl Rng,
) {
    let (east, south, prot, mirror) = match (dd, rdir) {
        (Dir::East, Dir::South) => (-7, 0, rot, Mirror::None),
        (Dir::East, Dir::North) => (-7, 6, rot, Mirror::LeftRight),
        (Dir::North, Dir::East) => (1, 14, rot.rotated(Rotation::Ccw90), Mirror::None),
        (Dir::North, Dir::West) => (7, 14, rot.rotated(Rotation::Ccw90), Mirror::LeftRight),
        (Dir::South, Dir::West) => (7, -8, rot.rotated(Rotation::Cw90), Mirror::None),
        (Dir::South, Dir::East) => (1, -8, rot.rotated(Rotation::Cw90), Mirror::LeftRight),
        (Dir::West, Dir::North) => (15, 6, rot.rotated(Rotation::Cw180), Mirror::None),
        (Dir::West, Dir::South) => (15, 0, rot, Mirror::FrontBack),
        _ => (0, 0, rot, Mirror::None),
    };
    let pos = rel(rel(room_pos, rot.rotate_dir(Dir::East), east), rot.rotate_dir(Dir::South), south);
    push(tb, pieces, &room_2x2(floor, rng), pos, prot, mirror);
}
