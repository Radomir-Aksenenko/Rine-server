//! Vanilla 26.3 Ocean Monument generator (`OceanMonumentStructure` + `OceanMonumentPieces`).

use std::sync::OnceLock;

use crate::random::Rng;

use super::super::geom::{BoundingBox, Dir, OrientedBox};
use super::super::jigsaw::vanilla_shuffle;
use super::super::template::StructureAccess;
use super::{PieceWriter, StructurePiece, common_blocks};

const DOWN: usize = 0;
const UP: usize = 1;
const NORTH: usize = 2;
const SOUTH: usize = 3;
const WEST: usize = 4;
const EAST: usize = 5;

const OPP: [usize; 6] = [UP, DOWN, SOUTH, NORTH, EAST, WEST];

fn dir_3d(idx: usize) -> Dir {
    match idx {
        DOWN => Dir::Down,
        UP => Dir::Up,
        NORTH => Dir::North,
        SOUTH => Dir::South,
        WEST => Dir::West,
        _ => Dir::East,
    }
}

#[inline]
const fn room_index(x: usize, y: usize, z: usize) -> usize {
    y * 25 + z * 5 + x
}

struct MonPalette {
    gray: u16,
    light: u16,
    black: u16,
    lamp: u16,
    gold: u16,
    wet_sponge: u16,
    ice_blk: u16,
    packed_ice_blk: u16,
    blue_ice_blk: u16,
    water_blk: u16,
}

fn pal() -> &'static MonPalette {
    static PAL: OnceLock<MonPalette> = OnceLock::new();
    PAL.get_or_init(|| {
        let b = &rine_data::init().blocks;
        let def = |n: &str| b.default_state(n);
        let blk = |n: &str| b.block(n).map_or(u16::MAX, |bi| bi.id as u16);
        MonPalette {
            gray: def("minecraft:prismarine"),
            light: def("minecraft:prismarine_bricks"),
            black: def("minecraft:dark_prismarine"),
            lamp: def("minecraft:sea_lantern"),
            gold: def("minecraft:gold_block"),
            wet_sponge: def("minecraft:wet_sponge"),
            ice_blk: blk("minecraft:ice"),
            packed_ice_blk: blk("minecraft:packed_ice"),
            blue_ice_blk: blk("minecraft:blue_ice"),
            water_blk: blk("minecraft:water"),
        }
    })
}

fn is_fill_keep(st: u16) -> bool {
    let p = pal();
    let blk = rine_data::get().blocks.state(st).block;
    blk == p.ice_blk || blk == p.packed_ice_blk || blk == p.blue_ice_blk || blk == p.water_blk
}

fn solid(w: &mut PieceWriter<'_>, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, st: u16) {
    w.generate_box(x0, y0, z0, x1, y1, z1, st, st, false);
}

#[allow(clippy::too_many_arguments)]
fn water_box(w: &mut PieceWriter<'_>, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32) {
    let cb = common_blocks();
    let sea = w.world.sea_level();
    for y in y0..=y1 {
        let wy = w.ob.world_y(y);
        for x in x0..=x1 {
            for z in z0..=z1 {
                let cur = w.get_block(x, y, z);
                if !is_fill_keep(cur) {
                    if wy >= sea && cur != cb.water {
                        w.place_block(cb.air, x, y, z);
                    } else {
                        w.place_block(cb.water, x, y, z);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn box_on_fill_only(w: &mut PieceWriter<'_>, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, st: u16) {
    let water = common_blocks().water;
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                if w.get_block(x, y, z) == water {
                    w.place_block(st, x, y, z);
                }
            }
        }
    }
}

fn default_floor(w: &mut PieceWriter<'_>, x_off: i32, z_off: i32, down_opening: bool) {
    let p = pal();
    if down_opening {
        solid(w, x_off, 0, z_off, x_off + 2, 0, z_off + 7, p.gray);
        solid(w, x_off + 5, 0, z_off, x_off + 7, 0, z_off + 7, p.gray);
        solid(w, x_off + 3, 0, z_off, x_off + 4, 0, z_off + 2, p.gray);
        solid(w, x_off + 3, 0, z_off + 5, x_off + 4, 0, z_off + 7, p.gray);
        solid(w, x_off + 3, 0, z_off + 2, x_off + 4, 0, z_off + 2, p.light);
        solid(w, x_off + 3, 0, z_off + 5, x_off + 4, 0, z_off + 5, p.light);
        solid(w, x_off + 2, 0, z_off + 3, x_off + 2, 0, z_off + 4, p.light);
        solid(w, x_off + 5, 0, z_off + 3, x_off + 5, 0, z_off + 4, p.light);
    } else {
        solid(w, x_off, 0, z_off, x_off + 7, 0, z_off + 7, p.gray);
    }
}

fn chunk_intersects_local(ob: OrientedBox, chunk_bb: BoundingBox, x0: i32, z0: i32, x1: i32, z1: i32) -> bool {
    let wx0 = ob.world_x(x0, z0);
    let wz0 = ob.world_z(x0, z0);
    let wx1 = ob.world_x(x1, z1);
    let wz1 = ob.world_z(x1, z1);
    chunk_bb.intersects_xz(wx0.min(wx1), wz0.min(wz1), wx0.max(wx1), wz0.max(wz1))
}

fn spawn_elder(w: &mut PieceWriter<'_>, x: i32, y: i32, z: i32) {
    w.spawn_mob(x, y, z, "minecraft:elder_guardian", &[]);
}

// ---------------------------------------------------------------------------
// Room graph & room snapshot (frozen per child piece for lock-free placement)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct RoomDef {
    index: usize,
    conn: [Option<usize>; 6],
    open: [bool; 6],
    claimed: bool,
    is_source: bool,
    scan_index: i32,
}

impl RoomDef {
    fn new(index: usize) -> Self {
        Self { index, conn: [None; 6], open: [false; 6], claimed: false, is_source: false, scan_index: 0 }
    }
    fn is_special(&self) -> bool {
        self.index >= 75
    }
}

fn find_source(nodes: &mut [RoomDef], id: usize, scan: i32) -> bool {
    if nodes[id].is_source {
        return true;
    }
    nodes[id].scan_index = scan;
    for f in 0..6 {
        if nodes[id].open[f] {
            if let Some(nb) = nodes[id].conn[f] {
                if nodes[nb].scan_index != scan && find_source(nodes, nb, scan) {
                    return true;
                }
            }
        }
    }
    false
}

#[derive(Clone, Copy, Debug)]
pub struct CellInfo {
    pub floor: u8,
    pub open: [bool; 6],
    pub has_up_conn: bool,
}

impl CellInfo {
    fn from_def(d: &RoomDef) -> Self {
        Self { floor: (d.index / 25) as u8, open: d.open, has_up_conn: d.conn[UP].is_some() }
    }
    fn count_openings(&self) -> usize {
        self.open.iter().filter(|&&b| b).count()
    }
}

#[derive(Clone, Debug)]
pub enum MonumentChildKind {
    Entry { cell: CellInfo },
    Core,
    DoubleX { west: CellInfo, east: CellInfo },
    DoubleXY { west: CellInfo, east: CellInfo, west_up: CellInfo, east_up: CellInfo },
    DoubleY { low: CellInfo, high: CellInfo },
    DoubleYZ { south: CellInfo, north: CellInfo, south_up: CellInfo, north_up: CellInfo },
    DoubleZ { south: CellInfo, north: CellInfo },
    Simple { cell: CellInfo, design: u8 },
    SimpleTop { cell: CellInfo },
    Wing { design: u8 },
    Penthouse,
}

#[derive(Clone, Debug)]
pub struct MonumentChild {
    pub ob: OrientedBox,
    pub kind: MonumentChildKind,
}

#[derive(Clone, Debug)]
pub struct OceanMonumentPiece {
    pub ob: OrientedBox,
    pub children: Vec<MonumentChild>,
}

fn room_bb(orient: Dir, ridx: usize, rw: i32, rh: i32, rd: i32) -> BoundingBox {
    let rx = (ridx % 5) as i32;
    let rz = ((ridx / 5) % 5) as i32;
    let ry = (ridx / 25) as i32;
    let bb = BoundingBox::make_oriented(0, 0, 0, orient, rw * 8, rh * 4, rd * 8);
    match orient {
        Dir::North => bb.moved(rx * 8, ry * 4, -(rz + rd) * 8 + 1),
        Dir::South => bb.moved(rx * 8, ry * 4, rz * 8),
        Dir::West => bb.moved(-(rz + rd) * 8 + 1, ry * 4, rx * 8),
        _ => bb.moved(rz * 8, ry * 4, rx * 8),
    }
}

/// Generate the `MonumentBuilding` piece and its entire interior room graph.
pub fn generate_ocean_monument(cx: i32, cz: i32, rng: &mut impl Rng) -> Vec<StructurePiece> {
    let west = cx * 16 - 29;
    let north = cz * 16 - 29;
    let orient = Dir::random_horizontal(rng);
    let main_bb = BoundingBox::make_oriented(west, 39, north, orient, 58, 23, 58);
    let main_ob = OrientedBox::new(main_bb, Some(orient));

    // Build 75-cell grid + 3 special nodes.
    let mut grid_slot: [Option<usize>; 75] = [None; 75];
    let mut nodes: Vec<RoomDef> = Vec::with_capacity(56);
    {
        let mut alloc = |ridx: usize| -> usize {
            let id = nodes.len();
            nodes.push(RoomDef::new(ridx));
            if ridx < 75 {
                grid_slot[ridx] = Some(id);
            }
            id
        };

        for x in 0..5 {
            for z in 0..4 {
                alloc(room_index(x, 0, z));
            }
        }
        for x in 0..5 {
            for z in 0..4 {
                alloc(room_index(x, 1, z));
            }
        }
        for x in 1..4 {
            for z in 0..2 {
                alloc(room_index(x, 2, z));
            }
        }
    }

    let source_id = grid_slot[room_index(2, 0, 0)].unwrap();

    for x in 0..5i32 {
        for z in 0..5i32 {
            for y in 0..3i32 {
                let pos = room_index(x as usize, y as usize, z as usize);
                let Some(a) = grid_slot[pos] else { continue };
                for f in 0..6 {
                    let d = dir_3d(f);
                    let nx = x + d.dx();
                    let ny = y + d.dy();
                    let nz = z + d.dz();
                    if (0..5).contains(&nx) && (0..5).contains(&nz) && (0..3).contains(&ny) {
                        if let Some(b) = grid_slot[room_index(nx as usize, ny as usize, nz as usize)] {
                            let edge = if nz == z { f } else { OPP[f] };
                            nodes[a].conn[edge] = Some(b);
                            nodes[b].conn[OPP[edge]] = Some(a);
                        }
                    }
                }
            }
        }
    }

    let roof_id = nodes.len();
    nodes.push(RoomDef::new(1003));
    let lwing_id = nodes.len();
    nodes.push(RoomDef::new(1001));
    let rwing_id = nodes.len();
    nodes.push(RoomDef::new(1002));
    let connect = |nodes: &mut [RoomDef], a: usize, f: usize, b: usize| {
        nodes[a].conn[f] = Some(b);
        nodes[b].conn[OPP[f]] = Some(a);
    };
    connect(&mut nodes, grid_slot[room_index(2, 2, 0)].unwrap(), UP, roof_id);
    connect(&mut nodes, grid_slot[room_index(0, 1, 0)].unwrap(), SOUTH, lwing_id);
    connect(&mut nodes, grid_slot[room_index(4, 1, 0)].unwrap(), SOUTH, rwing_id);
    nodes[roof_id].claimed = true;
    nodes[lwing_id].claimed = true;
    nodes[rwing_id].claimed = true;
    nodes[source_id].is_source = true;

    let core_id = grid_slot[room_index(rng.next_int_bound(4) as usize, 0, 2)].unwrap();
    let ce = nodes[core_id].conn[EAST].unwrap();
    let cn = nodes[core_id].conn[NORTH].unwrap();
    let cen = nodes[ce].conn[NORTH].unwrap();
    let cu = nodes[core_id].conn[UP].unwrap();
    let ceu = nodes[ce].conn[UP].unwrap();
    let cnu = nodes[cn].conn[UP].unwrap();
    let cenu = nodes[cen].conn[UP].unwrap();
    for id in [core_id, ce, cn, cen, cu, ceu, cnu, cenu] {
        nodes[id].claimed = true;
    }

    let mut order: Vec<usize> = Vec::with_capacity(50);
    for slot in grid_slot {
        if let Some(id) = slot {
            for f in 0..6 {
                nodes[id].open[f] = nodes[id].conn[f].is_some();
            }
            order.push(id);
        }
    }
    for f in 0..6 {
        nodes[roof_id].open[f] = nodes[roof_id].conn[f].is_some();
    }
    vanilla_shuffle(&mut order, rng);

    let mut scan = 1i32;
    for &id in &order {
        let mut close_count = 0;
        let mut attempt = 0;
        while close_count < 2 && attempt < 5 {
            attempt += 1;
            let f = rng.next_int_bound(6) as usize;
            if nodes[id].open[f] {
                let nb = nodes[id].conn[f].unwrap();
                let of = OPP[f];
                nodes[id].open[f] = false;
                nodes[nb].open[of] = false;
                let s1 = scan; scan += 1;
                let ok1 = find_source(&mut nodes, id, s1);
                let ok2 = if ok1 {
                    let s2 = scan; scan += 1;
                    find_source(&mut nodes, nb, s2)
                } else {
                    false
                };
                if ok1 && ok2 {
                    close_count += 1;
                } else {
                    nodes[id].open[f] = true;
                    nodes[nb].open[of] = true;
                }
            }
        }
    }
    order.push(roof_id);
    order.push(lwing_id);
    order.push(rwing_id);

    nodes[source_id].claimed = true;
    let mut children = Vec::with_capacity(32);
    children.push(MonumentChild {
        ob: OrientedBox::new(room_bb(orient, nodes[source_id].index, 1, 1, 1), Some(orient)),
        kind: MonumentChildKind::Entry { cell: CellInfo::from_def(&nodes[source_id]) },
    });
    children.push(MonumentChild {
        ob: OrientedBox::new(room_bb(orient, nodes[core_id].index, 2, 2, 2), Some(orient)),
        kind: MonumentChildKind::Core,
    });

    for &id in &order {
        if nodes[id].claimed || nodes[id].is_special() {
            continue;
        }
        // Fitters in exact vanilla order: DoubleXY, DoubleYZ, DoubleZ, DoubleX, DoubleY, SimpleTop, Simple
        let fit_dxy = nodes[id].open[EAST]
            && nodes[id].open[UP]
            && nodes[id].conn[EAST].is_some_and(|e| {
                !nodes[e].claimed
                    && nodes[id].conn[UP].is_some_and(|u| !nodes[u].claimed)
                    && nodes[e].open[UP]
                    && nodes[e].conn[UP].is_some_and(|eu| !nodes[eu].claimed)
            });
        if fit_dxy {
            let e = nodes[id].conn[EAST].unwrap();
            let u = nodes[id].conn[UP].unwrap();
            let eu = nodes[e].conn[UP].unwrap();
            nodes[id].claimed = true;
            nodes[e].claimed = true;
            nodes[u].claimed = true;
            nodes[eu].claimed = true;
            children.push(MonumentChild {
                ob: OrientedBox::new(room_bb(orient, nodes[id].index, 2, 2, 1), Some(orient)),
                kind: MonumentChildKind::DoubleXY {
                    west: CellInfo::from_def(&nodes[id]),
                    east: CellInfo::from_def(&nodes[e]),
                    west_up: CellInfo::from_def(&nodes[u]),
                    east_up: CellInfo::from_def(&nodes[eu]),
                },
            });
            continue;
        }

        let fit_dyz = nodes[id].open[NORTH]
            && nodes[id].open[UP]
            && nodes[id].conn[NORTH].is_some_and(|n| {
                !nodes[n].claimed
                    && nodes[id].conn[UP].is_some_and(|u| !nodes[u].claimed)
                    && nodes[n].open[UP]
                    && nodes[n].conn[UP].is_some_and(|nu| !nodes[nu].claimed)
            });
        if fit_dyz {
            let n = nodes[id].conn[NORTH].unwrap();
            let u = nodes[id].conn[UP].unwrap();
            let nu = nodes[n].conn[UP].unwrap();
            nodes[id].claimed = true;
            nodes[n].claimed = true;
            nodes[u].claimed = true;
            nodes[nu].claimed = true;
            children.push(MonumentChild {
                ob: OrientedBox::new(room_bb(orient, nodes[id].index, 1, 2, 2), Some(orient)),
                kind: MonumentChildKind::DoubleYZ {
                    south: CellInfo::from_def(&nodes[id]),
                    north: CellInfo::from_def(&nodes[n]),
                    south_up: CellInfo::from_def(&nodes[u]),
                    north_up: CellInfo::from_def(&nodes[nu]),
                },
            });
            continue;
        }

        let fit_dz = nodes[id].open[NORTH] && nodes[id].conn[NORTH].is_some_and(|n| !nodes[n].claimed);
        if fit_dz {
            let n = nodes[id].conn[NORTH].unwrap();
            nodes[id].claimed = true;
            nodes[n].claimed = true;
            children.push(MonumentChild {
                ob: OrientedBox::new(room_bb(orient, nodes[id].index, 1, 1, 2), Some(orient)),
                kind: MonumentChildKind::DoubleZ {
                    south: CellInfo::from_def(&nodes[id]),
                    north: CellInfo::from_def(&nodes[n]),
                },
            });
            continue;
        }

        let fit_dx = nodes[id].open[EAST] && nodes[id].conn[EAST].is_some_and(|e| !nodes[e].claimed);
        if fit_dx {
            let e = nodes[id].conn[EAST].unwrap();
            nodes[id].claimed = true;
            nodes[e].claimed = true;
            children.push(MonumentChild {
                ob: OrientedBox::new(room_bb(orient, nodes[id].index, 2, 1, 1), Some(orient)),
                kind: MonumentChildKind::DoubleX {
                    west: CellInfo::from_def(&nodes[id]),
                    east: CellInfo::from_def(&nodes[e]),
                },
            });
            continue;
        }

        let fit_dy = nodes[id].open[UP] && nodes[id].conn[UP].is_some_and(|u| !nodes[u].claimed);
        if fit_dy {
            let u = nodes[id].conn[UP].unwrap();
            nodes[id].claimed = true;
            nodes[u].claimed = true;
            children.push(MonumentChild {
                ob: OrientedBox::new(room_bb(orient, nodes[id].index, 1, 2, 1), Some(orient)),
                kind: MonumentChildKind::DoubleY {
                    low: CellInfo::from_def(&nodes[id]),
                    high: CellInfo::from_def(&nodes[u]),
                },
            });
            continue;
        }

        let fit_top = !nodes[id].open[WEST]
            && !nodes[id].open[EAST]
            && !nodes[id].open[NORTH]
            && !nodes[id].open[SOUTH]
            && !nodes[id].open[UP];
        if fit_top {
            nodes[id].claimed = true;
            children.push(MonumentChild {
                ob: OrientedBox::new(room_bb(orient, nodes[id].index, 1, 1, 1), Some(orient)),
                kind: MonumentChildKind::SimpleTop { cell: CellInfo::from_def(&nodes[id]) },
            });
            continue;
        }

        nodes[id].claimed = true;
        let design = rng.next_int_bound(3) as u8;
        children.push(MonumentChild {
            ob: OrientedBox::new(room_bb(orient, nodes[id].index, 1, 1, 1), Some(orient)),
            kind: MonumentChildKind::Simple { cell: CellInfo::from_def(&nodes[id]), design },
        });
    }

    let off = main_ob.world_pos(9, 0, 22);
    for c in &mut children {
        c.ob.bb = c.ob.bb.moved(off.0, off.1, off.2);
    }

    let lwing_bb = BoundingBox::from_corners(main_ob.world_pos(1, 1, 1), main_ob.world_pos(23, 8, 21));
    let rwing_bb = BoundingBox::from_corners(main_ob.world_pos(34, 1, 1), main_ob.world_pos(56, 8, 21));
    let pent_bb = BoundingBox::from_corners(main_ob.world_pos(22, 13, 22), main_ob.world_pos(35, 17, 35));
    let wr = rng.next_int();
    children.push(MonumentChild { ob: OrientedBox::new(lwing_bb, Some(orient)), kind: MonumentChildKind::Wing { design: (wr & 1) as u8 } });
    children.push(MonumentChild { ob: OrientedBox::new(rwing_bb, Some(orient)), kind: MonumentChildKind::Wing { design: (wr.wrapping_add(1) & 1) as u8 } });
    children.push(MonumentChild { ob: OrientedBox::new(pent_bb, Some(orient)), kind: MonumentChildKind::Penthouse });

    vec![StructurePiece::OceanMonument(OceanMonumentPiece { ob: main_ob, children })]
}

// ---------------------------------------------------------------------------
// Monument placement (`MonumentBuilding.postProcess` + all 10 child room types)
// ---------------------------------------------------------------------------

impl OceanMonumentPiece {
    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut impl Rng) {
        let p = pal();
        let sea_h = world.sea_level().max(64) - self.ob.bb.min_y;
        {
            let mut w = PieceWriter::new(self.ob, chunk_bb, world);
            water_box(&mut w, 0, 0, 0, 58, sea_h, 58);
            place_wing_shell(&mut w, false, 0, p);
            place_wing_shell(&mut w, true, 33, p);
            place_entrance_archs(&mut w, p);
            place_entrance_wall(&mut w, p);
            place_roof_shell(&mut w, p);
            place_lower_wall(&mut w, p);
            place_middle_wall(&mut w, p);
            place_upper_wall(&mut w, p);

            for px in 0..7 {
                let mut pz = 0;
                while pz < 7 {
                    if pz == 0 && px == 3 { pz = 6; }
                    let bx = px * 9;
                    let bz = pz * 9;
                    for dx in 0..4 {
                        for dz in 0..4 {
                            w.place_block(p.light, bx + dx, 0, bz + dz);
                            w.fill_column_down(p.light, bx + dx, -1, bz + dz);
                        }
                    }
                    if px != 0 && px != 6 { pz += 6; } else { pz += 1; }
                }
            }

            for i in 0..5 {
                water_box(&mut w, -1 - i, i * 2, -1 - i, -1 - i, 23, 58 + i);
                water_box(&mut w, 58 + i, i * 2, -1 - i, 58 + i, 23, 58 + i);
                water_box(&mut w, -i, i * 2, -1 - i, 57 + i, 23, -1 - i);
                water_box(&mut w, -i, i * 2, 58 + i, 57 + i, 23, 58 + i);
            }
        }

        for child in &self.children {
            if child.ob.bb.intersects(chunk_bb) {
                child.place(world, chunk_bb, rng);
            }
        }
    }
}

fn place_wing_shell(w: &mut PieceWriter<'_>, flipped: bool, xoff: i32, p: &MonPalette) {
    if !chunk_intersects_local(w.ob, w.chunk_bb, xoff, 0, xoff + 23, 20) {
        return;
    }
    solid(w, xoff, 0, 0, xoff + 24, 0, 20, p.gray);
    water_box(w, xoff, 1, 0, xoff + 24, 10, 20);
    for i in 0..4 {
        solid(w, xoff + i, i + 1, i, xoff + i, i + 1, 20, p.light);
        solid(w, xoff + i + 7, i + 5, i + 7, xoff + i + 7, i + 5, 20, p.light);
        solid(w, xoff + 17 - i, i + 5, i + 7, xoff + 17 - i, i + 5, 20, p.light);
        solid(w, xoff + 24 - i, i + 1, i, xoff + 24 - i, i + 1, 20, p.light);
        solid(w, xoff + i + 1, i + 1, i, xoff + 23 - i, i + 1, i, p.light);
        solid(w, xoff + i + 8, i + 5, i + 7, xoff + 16 - i, i + 5, i + 7, p.light);
    }
    solid(w, xoff + 4, 4, 4, xoff + 6, 4, 20, p.gray);
    solid(w, xoff + 7, 4, 4, xoff + 17, 4, 6, p.gray);
    solid(w, xoff + 18, 4, 4, xoff + 20, 4, 20, p.gray);
    solid(w, xoff + 11, 8, 11, xoff + 13, 8, 20, p.gray);
    w.place_block(p.light, xoff + 12, 9, 12);
    w.place_block(p.light, xoff + 12, 9, 15);
    w.place_block(p.light, xoff + 12, 9, 18);
    let lp = xoff + if flipped { 19 } else { 5 };
    let rp = xoff + if flipped { 5 } else { 19 };
    let mut z = 20;
    while z >= 5 { w.place_block(p.light, lp, 5, z); z -= 3; }
    z = 19;
    while z >= 7 { w.place_block(p.light, rp, 5, z); z -= 3; }
    for i in 0..4 {
        let pos = if flipped { xoff + 24 - (17 - i * 3) } else { xoff + 17 - i * 3 };
        w.place_block(p.light, pos, 5, 5);
    }
    w.place_block(p.light, rp, 5, 5);
    solid(w, xoff + 11, 1, 12, xoff + 13, 7, 12, p.gray);
    solid(w, xoff + 12, 1, 11, xoff + 12, 7, 13, p.gray);
}

fn place_entrance_archs(w: &mut PieceWriter<'_>, p: &MonPalette) {
    if !chunk_intersects_local(w.ob, w.chunk_bb, 22, 5, 35, 17) {
        return;
    }
    water_box(w, 25, 0, 0, 32, 8, 20);
    for i in 0..4 {
        let z = 5 + i * 4;
        solid(w, 24, 2, z, 24, 4, z, p.light);
        solid(w, 22, 4, z, 23, 4, z, p.light);
        w.place_block(p.light, 25, 5, z);
        w.place_block(p.light, 26, 6, z);
        w.place_block(p.lamp, 26, 5, z);
        solid(w, 33, 2, z, 33, 4, z, p.light);
        solid(w, 34, 4, z, 35, 4, z, p.light);
        w.place_block(p.light, 32, 5, z);
        w.place_block(p.light, 31, 6, z);
        w.place_block(p.lamp, 31, 5, z);
        solid(w, 27, 6, z, 30, 6, z, p.gray);
    }
}

fn place_entrance_wall(w: &mut PieceWriter<'_>, p: &MonPalette) {
    if !chunk_intersects_local(w.ob, w.chunk_bb, 15, 20, 42, 21) {
        return;
    }
    solid(w, 15, 0, 21, 42, 0, 21, p.gray);
    water_box(w, 26, 1, 21, 31, 3, 21);
    solid(w, 21, 12, 21, 36, 12, 21, p.gray);
    solid(w, 17, 11, 21, 40, 11, 21, p.gray);
    solid(w, 16, 10, 21, 41, 10, 21, p.gray);
    solid(w, 15, 7, 21, 42, 9, 21, p.gray);
    solid(w, 16, 6, 21, 41, 6, 21, p.gray);
    solid(w, 17, 5, 21, 40, 5, 21, p.gray);
    solid(w, 21, 4, 21, 36, 4, 21, p.gray);
    solid(w, 22, 3, 21, 26, 3, 21, p.gray);
    solid(w, 31, 3, 21, 35, 3, 21, p.gray);
    solid(w, 23, 2, 21, 25, 2, 21, p.gray);
    solid(w, 32, 2, 21, 34, 2, 21, p.gray);
    solid(w, 28, 4, 20, 29, 4, 21, p.light);
    for &(x, y) in &[(27, 3), (30, 3), (26, 2), (31, 2), (25, 1), (32, 1)] {
        w.place_block(p.light, x, y, 21);
    }
    for i in 0..7 {
        w.place_block(p.black, 28 - i, 6 + i, 21);
        w.place_block(p.black, 29 + i, 6 + i, 21);
    }
    for i in 0..4 {
        w.place_block(p.black, 28 - i, 9 + i, 21);
        w.place_block(p.black, 29 + i, 9 + i, 21);
    }
    w.place_block(p.black, 28, 12, 21);
    w.place_block(p.black, 29, 12, 21);
    for i in 0..3 {
        w.place_block(p.black, 22 - i * 2, 8, 21);
        w.place_block(p.black, 22 - i * 2, 9, 21);
        w.place_block(p.black, 35 + i * 2, 8, 21);
        w.place_block(p.black, 35 + i * 2, 9, 21);
    }
    water_box(w, 15, 13, 21, 42, 15, 21);
    water_box(w, 15, 1, 21, 15, 6, 21);
    water_box(w, 16, 1, 21, 16, 5, 21);
    water_box(w, 17, 1, 21, 20, 4, 21);
    water_box(w, 21, 1, 21, 21, 3, 21);
    water_box(w, 22, 1, 21, 22, 2, 21);
    water_box(w, 23, 1, 21, 24, 1, 21);
    water_box(w, 42, 1, 21, 42, 6, 21);
    water_box(w, 41, 1, 21, 41, 5, 21);
    water_box(w, 37, 1, 21, 40, 4, 21);
    water_box(w, 36, 1, 21, 36, 3, 21);
    water_box(w, 33, 1, 21, 34, 1, 21);
    water_box(w, 35, 1, 21, 35, 2, 21);
}

fn place_roof_shell(w: &mut PieceWriter<'_>, p: &MonPalette) {
    if !chunk_intersects_local(w.ob, w.chunk_bb, 21, 21, 36, 36) {
        return;
    }
    solid(w, 21, 0, 22, 36, 0, 36, p.gray);
    water_box(w, 21, 1, 22, 36, 23, 36);
    for i in 0..4 {
        solid(w, 21 + i, 13 + i, 21 + i, 36 - i, 13 + i, 21 + i, p.light);
        solid(w, 21 + i, 13 + i, 36 - i, 36 - i, 13 + i, 36 - i, p.light);
        solid(w, 21 + i, 13 + i, 22 + i, 21 + i, 13 + i, 35 - i, p.light);
        solid(w, 36 - i, 13 + i, 22 + i, 36 - i, 13 + i, 35 - i, p.light);
    }
    solid(w, 25, 16, 25, 32, 16, 32, p.gray);
    solid(w, 25, 17, 25, 25, 19, 25, p.light);
    solid(w, 32, 17, 25, 32, 19, 25, p.light);
    solid(w, 25, 17, 32, 25, 19, 32, p.light);
    solid(w, 32, 17, 32, 32, 19, 32, p.light);
    for &(x1, z1, x2, z2) in &[(26, 26, 27, 27), (26, 31, 27, 30), (31, 31, 30, 30), (31, 26, 30, 27)] {
        w.place_block(p.light, x1, 20, z1);
        w.place_block(p.light, x2, 21, z2);
        w.place_block(p.lamp, x2, 20, z2);
    }
    solid(w, 28, 21, 27, 29, 21, 27, p.gray);
    solid(w, 27, 21, 28, 27, 21, 29, p.gray);
    solid(w, 28, 21, 30, 29, 21, 30, p.gray);
    solid(w, 30, 21, 28, 30, 21, 29, p.gray);
}

fn place_lower_wall(w: &mut PieceWriter<'_>, p: &MonPalette) {
    if chunk_intersects_local(w.ob, w.chunk_bb, 0, 21, 6, 58) {
        solid(w, 0, 0, 21, 6, 0, 57, p.gray);
        water_box(w, 0, 1, 21, 6, 7, 57);
        solid(w, 4, 4, 21, 6, 4, 53, p.gray);
        for i in 0..4 { solid(w, i, i + 1, 21, i, i + 1, 57 - i, p.light); }
        for z in (23..53).step_by(3) { w.place_block(p.light, 5, 5, z); }
        w.place_block(p.light, 5, 5, 52);
        solid(w, 4, 1, 52, 6, 3, 52, p.gray);
        solid(w, 5, 1, 51, 5, 3, 53, p.gray);
    }
    if chunk_intersects_local(w.ob, w.chunk_bb, 51, 21, 58, 58) {
        solid(w, 51, 0, 21, 57, 0, 57, p.gray);
        water_box(w, 51, 1, 21, 57, 7, 57);
        solid(w, 51, 4, 21, 53, 4, 53, p.gray);
        for i in 0..4 { solid(w, 57 - i, i + 1, 21, 57 - i, i + 1, 57 - i, p.light); }
        for z in (23..53).step_by(3) { w.place_block(p.light, 52, 5, z); }
        w.place_block(p.light, 52, 5, 52);
        solid(w, 51, 1, 52, 53, 3, 52, p.gray);
        solid(w, 52, 1, 51, 52, 3, 53, p.gray);
    }
    if chunk_intersects_local(w.ob, w.chunk_bb, 0, 51, 57, 57) {
        solid(w, 7, 0, 51, 50, 0, 57, p.gray);
        water_box(w, 7, 1, 51, 50, 10, 57);
        for i in 0..4 { solid(w, i + 1, i + 1, 57 - i, 56 - i, i + 1, 57 - i, p.light); }
    }
}

fn place_middle_wall(w: &mut PieceWriter<'_>, p: &MonPalette) {
    if chunk_intersects_local(w.ob, w.chunk_bb, 7, 21, 13, 50) {
        solid(w, 7, 0, 21, 13, 0, 50, p.gray);
        water_box(w, 7, 1, 21, 13, 10, 50);
        solid(w, 11, 8, 21, 13, 8, 53, p.gray);
        for i in 0..4 { solid(w, i + 7, i + 5, 21, i + 7, i + 5, 54, p.light); }
        for z in (21..=45).step_by(3) { w.place_block(p.light, 12, 9, z); }
    }
    if chunk_intersects_local(w.ob, w.chunk_bb, 44, 21, 50, 54) {
        solid(w, 44, 0, 21, 50, 0, 50, p.gray);
        water_box(w, 44, 1, 21, 50, 10, 50);
        solid(w, 44, 8, 21, 46, 8, 53, p.gray);
        for i in 0..4 { solid(w, 50 - i, i + 5, 21, 50 - i, i + 5, 54, p.light); }
        for z in (21..=45).step_by(3) { w.place_block(p.light, 45, 9, z); }
    }
    if chunk_intersects_local(w.ob, w.chunk_bb, 8, 44, 49, 54) {
        solid(w, 14, 0, 44, 43, 0, 50, p.gray);
        water_box(w, 14, 1, 44, 43, 10, 50);
        for x in (12..=45).step_by(3) {
            w.place_block(p.light, x, 9, 45);
            w.place_block(p.light, x, 9, 52);
            if matches!(x, 12 | 18 | 24 | 33 | 39 | 45) {
                for &(y, z) in &[(9, 47), (9, 50), (10, 45), (10, 46), (10, 51), (10, 52), (11, 47), (11, 50), (12, 48), (12, 49)] {
                    w.place_block(p.light, x, y, z);
                }
            }
        }
        for i in 0..3 { solid(w, 8 + i, 5 + i, 54, 49 - i, 5 + i, 54, p.gray); }
        solid(w, 11, 8, 54, 46, 8, 54, p.light);
        solid(w, 14, 8, 44, 43, 8, 53, p.gray);
    }
}

fn place_upper_wall(w: &mut PieceWriter<'_>, p: &MonPalette) {
    if chunk_intersects_local(w.ob, w.chunk_bb, 14, 21, 20, 43) {
        solid(w, 14, 0, 21, 20, 0, 43, p.gray);
        water_box(w, 14, 1, 22, 20, 14, 43);
        solid(w, 18, 12, 22, 20, 12, 39, p.gray);
        solid(w, 18, 12, 21, 20, 12, 21, p.light);
        for i in 0..4 { solid(w, i + 14, i + 9, 21, i + 14, i + 9, 43 - i, p.light); }
        for z in (23..=39).step_by(3) { w.place_block(p.light, 19, 13, z); }
    }
    if chunk_intersects_local(w.ob, w.chunk_bb, 37, 21, 43, 43) {
        solid(w, 37, 0, 21, 43, 0, 43, p.gray);
        water_box(w, 37, 1, 22, 43, 14, 43);
        solid(w, 37, 12, 22, 39, 12, 39, p.gray);
        solid(w, 37, 12, 21, 39, 12, 21, p.light);
        for i in 0..4 { solid(w, 43 - i, i + 9, 21, 43 - i, i + 9, 43 - i, p.light); }
        for z in (23..=39).step_by(3) { w.place_block(p.light, 38, 13, z); }
    }
    if chunk_intersects_local(w.ob, w.chunk_bb, 15, 37, 42, 43) {
        solid(w, 21, 0, 37, 36, 0, 43, p.gray);
        water_box(w, 21, 1, 37, 36, 14, 43);
        solid(w, 21, 12, 37, 36, 12, 39, p.gray);
        for i in 0..4 { solid(w, 15 + i, i + 9, 43 - i, 42 - i, i + 9, 43 - i, p.light); }
        for x in (21..=36).step_by(3) { w.place_block(p.light, x, 13, 38); }
    }
}

impl MonumentChild {
    fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut impl Rng) {
        let p = pal();
        let mut w = PieceWriter::new(self.ob, chunk_bb, world);
        match self.kind {
            MonumentChildKind::Entry { cell } => {
                solid(&mut w, 0, 3, 0, 2, 3, 7, p.light);
                solid(&mut w, 5, 3, 0, 7, 3, 7, p.light);
                solid(&mut w, 0, 2, 0, 1, 2, 7, p.light);
                solid(&mut w, 6, 2, 0, 7, 2, 7, p.light);
                solid(&mut w, 0, 1, 0, 0, 1, 7, p.light);
                solid(&mut w, 7, 1, 0, 7, 1, 7, p.light);
                solid(&mut w, 0, 1, 7, 7, 3, 7, p.light);
                solid(&mut w, 1, 1, 0, 2, 3, 0, p.light);
                solid(&mut w, 5, 1, 0, 6, 3, 0, p.light);
                if cell.open[NORTH] { water_box(&mut w, 3, 1, 7, 4, 2, 7); }
                if cell.open[WEST] { water_box(&mut w, 0, 1, 3, 1, 2, 4); }
                if cell.open[EAST] { water_box(&mut w, 6, 1, 3, 7, 2, 4); }
            }
            MonumentChildKind::Core => {
                box_on_fill_only(&mut w, 1, 8, 0, 14, 8, 14, p.gray);
                solid(&mut w, 0, 7, 0, 0, 7, 15, p.light);
                solid(&mut w, 15, 7, 0, 15, 7, 15, p.light);
                solid(&mut w, 1, 7, 0, 15, 7, 0, p.light);
                solid(&mut w, 1, 7, 15, 14, 7, 15, p.light);
                for y in 1..=6 {
                    let st = if y == 2 || y == 6 { p.gray } else { p.light };
                    for x in [0, 15] {
                        solid(&mut w, x, y, 0, x, y, 1, st);
                        solid(&mut w, x, y, 6, x, y, 9, st);
                        solid(&mut w, x, y, 14, x, y, 15, st);
                    }
                    solid(&mut w, 1, y, 0, 1, y, 0, st);
                    solid(&mut w, 6, y, 0, 9, y, 0, st);
                    solid(&mut w, 14, y, 0, 14, y, 0, st);
                    solid(&mut w, 1, y, 15, 14, y, 15, st);
                }
                solid(&mut w, 6, 3, 6, 9, 6, 9, p.black);
                solid(&mut w, 7, 4, 7, 8, 5, 8, p.gold);
                for y in [3, 6] {
                    for x in [6, 9] {
                        w.place_block(p.lamp, x, y, 6);
                        w.place_block(p.lamp, x, y, 9);
                    }
                }
                for &(x, z) in &[(5, 6), (5, 9), (10, 6), (10, 9), (6, 5), (9, 5), (6, 10), (9, 10)] {
                    solid(&mut w, x, 1, z, x, 2, z, p.light);
                }
                for &(x, z) in &[(5, 5), (5, 10), (10, 5), (10, 10)] {
                    solid(&mut w, x, 2, z, x, 6, z, p.light);
                }
                solid(&mut w, 5, 7, 1, 5, 7, 6, p.light);
                solid(&mut w, 10, 7, 1, 10, 7, 6, p.light);
                solid(&mut w, 5, 7, 9, 5, 7, 14, p.light);
                solid(&mut w, 10, 7, 9, 10, 7, 14, p.light);
                solid(&mut w, 1, 7, 5, 6, 7, 5, p.light);
                solid(&mut w, 1, 7, 10, 6, 7, 10, p.light);
                solid(&mut w, 9, 7, 5, 14, 7, 5, p.light);
                solid(&mut w, 9, 7, 10, 14, 7, 10, p.light);
                solid(&mut w, 2, 1, 2, 2, 1, 3, p.light);
                solid(&mut w, 3, 1, 2, 3, 1, 2, p.light);
                solid(&mut w, 13, 1, 2, 13, 1, 3, p.light);
                solid(&mut w, 12, 1, 2, 12, 1, 2, p.light);
                solid(&mut w, 2, 1, 12, 2, 1, 13, p.light);
                solid(&mut w, 3, 1, 13, 3, 1, 13, p.light);
                solid(&mut w, 13, 1, 12, 13, 1, 13, p.light);
                solid(&mut w, 12, 1, 13, 12, 1, 13, p.light);
            }
            MonumentChildKind::DoubleX { west, east } => {
                if west.floor > 0 {
                    default_floor(&mut w, 8, 0, east.open[DOWN]);
                    default_floor(&mut w, 0, 0, west.open[DOWN]);
                }
                if !west.has_up_conn { box_on_fill_only(&mut w, 1, 4, 1, 7, 4, 6, p.gray); }
                if !east.has_up_conn { box_on_fill_only(&mut w, 8, 4, 1, 14, 4, 6, p.gray); }
                for (y, st) in [(3, p.light), (2, p.gray), (1, p.light)] {
                    solid(&mut w, 0, y, 0, 0, y, 7, st);
                    solid(&mut w, 15, y, 0, 15, y, 7, st);
                    solid(&mut w, 1, y, 0, 15, y, 0, st);
                    solid(&mut w, 1, y, 7, 14, y, 7, st);
                }
                solid(&mut w, 5, 1, 0, 10, 1, 4, p.light);
                solid(&mut w, 6, 2, 0, 9, 2, 3, p.gray);
                solid(&mut w, 5, 3, 0, 10, 3, 4, p.light);
                w.place_block(p.lamp, 6, 2, 3);
                w.place_block(p.lamp, 9, 2, 3);
                if west.open[SOUTH] { water_box(&mut w, 3, 1, 0, 4, 2, 0); }
                if west.open[NORTH] { water_box(&mut w, 3, 1, 7, 4, 2, 7); }
                if west.open[WEST] { water_box(&mut w, 0, 1, 3, 0, 2, 4); }
                if east.open[SOUTH] { water_box(&mut w, 11, 1, 0, 12, 2, 0); }
                if east.open[NORTH] { water_box(&mut w, 11, 1, 7, 12, 2, 7); }
                if east.open[EAST] { water_box(&mut w, 15, 1, 3, 15, 2, 4); }
            }
            MonumentChildKind::DoubleXY { west, east, west_up, east_up } => {
                if west.floor > 0 {
                    default_floor(&mut w, 8, 0, east.open[DOWN]);
                    default_floor(&mut w, 0, 0, west.open[DOWN]);
                }
                if !west_up.has_up_conn { box_on_fill_only(&mut w, 1, 8, 1, 7, 8, 6, p.gray); }
                if !east_up.has_up_conn { box_on_fill_only(&mut w, 8, 8, 1, 14, 8, 6, p.gray); }
                for y in 1..=7 {
                    let st = if y == 2 || y == 6 { p.gray } else { p.light };
                    solid(&mut w, 0, y, 0, 0, y, 7, st);
                    solid(&mut w, 15, y, 0, 15, y, 7, st);
                    solid(&mut w, 1, y, 0, 15, y, 0, st);
                    solid(&mut w, 1, y, 7, 14, y, 7, st);
                }
                solid(&mut w, 2, 1, 3, 2, 7, 4, p.light);
                solid(&mut w, 3, 1, 2, 4, 7, 2, p.light);
                solid(&mut w, 3, 1, 5, 4, 7, 5, p.light);
                solid(&mut w, 13, 1, 3, 13, 7, 4, p.light);
                solid(&mut w, 11, 1, 2, 12, 7, 2, p.light);
                solid(&mut w, 11, 1, 5, 12, 7, 5, p.light);
                solid(&mut w, 5, 1, 3, 5, 3, 4, p.light);
                solid(&mut w, 10, 1, 3, 10, 3, 4, p.light);
                solid(&mut w, 5, 7, 2, 10, 7, 5, p.light);
                solid(&mut w, 5, 5, 2, 5, 7, 2, p.light);
                solid(&mut w, 10, 5, 2, 10, 7, 2, p.light);
                solid(&mut w, 5, 5, 5, 5, 7, 5, p.light);
                solid(&mut w, 10, 5, 5, 10, 7, 5, p.light);
                for &(x, z) in &[(6, 2), (9, 2), (6, 5), (9, 5)] { w.place_block(p.light, x, 6, z); }
                solid(&mut w, 5, 4, 3, 6, 4, 4, p.light);
                solid(&mut w, 9, 4, 3, 10, 4, 4, p.light);
                for &(x, z) in &[(5, 2), (5, 5), (10, 2), (10, 5)] { w.place_block(p.lamp, x, 4, z); }
                if west.open[SOUTH] { water_box(&mut w, 3, 1, 0, 4, 2, 0); }
                if west.open[NORTH] { water_box(&mut w, 3, 1, 7, 4, 2, 7); }
                if west.open[WEST] { water_box(&mut w, 0, 1, 3, 0, 2, 4); }
                if east.open[SOUTH] { water_box(&mut w, 11, 1, 0, 12, 2, 0); }
                if east.open[NORTH] { water_box(&mut w, 11, 1, 7, 12, 2, 7); }
                if east.open[EAST] { water_box(&mut w, 15, 1, 3, 15, 2, 4); }
                if west_up.open[SOUTH] { water_box(&mut w, 3, 5, 0, 4, 6, 0); }
                if west_up.open[NORTH] { water_box(&mut w, 3, 5, 7, 4, 6, 7); }
                if west_up.open[WEST] { water_box(&mut w, 0, 5, 3, 0, 6, 4); }
                if east_up.open[SOUTH] { water_box(&mut w, 11, 5, 0, 12, 6, 0); }
                if east_up.open[NORTH] { water_box(&mut w, 11, 5, 7, 12, 6, 7); }
                if east_up.open[EAST] { water_box(&mut w, 15, 5, 3, 15, 6, 4); }
            }
            MonumentChildKind::DoubleY { low, high } => {
                if low.floor > 0 { default_floor(&mut w, 0, 0, low.open[DOWN]); }
                if !high.has_up_conn { box_on_fill_only(&mut w, 1, 8, 1, 6, 8, 6, p.gray); }
                solid(&mut w, 0, 4, 0, 0, 4, 7, p.light);
                solid(&mut w, 7, 4, 0, 7, 4, 7, p.light);
                solid(&mut w, 1, 4, 0, 6, 4, 0, p.light);
                solid(&mut w, 1, 4, 7, 6, 4, 7, p.light);
                solid(&mut w, 2, 4, 1, 2, 4, 2, p.light);
                solid(&mut w, 1, 4, 2, 1, 4, 2, p.light);
                solid(&mut w, 5, 4, 1, 5, 4, 2, p.light);
                solid(&mut w, 6, 4, 2, 6, 4, 2, p.light);
                solid(&mut w, 2, 4, 5, 2, 4, 6, p.light);
                solid(&mut w, 1, 4, 5, 1, 4, 5, p.light);
                solid(&mut w, 5, 4, 5, 5, 4, 6, p.light);
                solid(&mut w, 6, 4, 5, 6, 4, 5, p.light);
                for (y, c) in [(1, low), (5, high)] {
                    for (z, dir) in [(0, SOUTH), (7, NORTH)] {
                        if c.open[dir] {
                            solid(&mut w, 2, y, z, 2, y + 2, z, p.light);
                            solid(&mut w, 5, y, z, 5, y + 2, z, p.light);
                            solid(&mut w, 3, y + 2, z, 4, y + 2, z, p.light);
                        } else {
                            solid(&mut w, 0, y, z, 7, y + 2, z, p.light);
                            solid(&mut w, 0, y + 1, z, 7, y + 1, z, p.gray);
                        }
                    }
                    for (x, dir) in [(0, WEST), (7, EAST)] {
                        if c.open[dir] {
                            solid(&mut w, x, y, 2, x, y + 2, 2, p.light);
                            solid(&mut w, x, y, 5, x, y + 2, 5, p.light);
                            solid(&mut w, x, y + 2, 3, x, y + 2, 4, p.light);
                        } else {
                            solid(&mut w, x, y, 0, x, y + 2, 7, p.light);
                            solid(&mut w, x, y + 1, 0, x, y + 1, 7, p.gray);
                        }
                    }
                }
            }
            MonumentChildKind::DoubleYZ { south, north, south_up, north_up } => {
                if south.floor > 0 {
                    default_floor(&mut w, 0, 8, north.open[DOWN]);
                    default_floor(&mut w, 0, 0, south.open[DOWN]);
                }
                if !south_up.has_up_conn { box_on_fill_only(&mut w, 1, 8, 1, 6, 8, 7, p.gray); }
                if !north_up.has_up_conn { box_on_fill_only(&mut w, 1, 8, 8, 6, 8, 14, p.gray); }
                for y in 1..=7 {
                    let st = if y == 2 || y == 6 { p.gray } else { p.light };
                    solid(&mut w, 0, y, 0, 0, y, 15, st);
                    solid(&mut w, 7, y, 0, 7, y, 15, st);
                    solid(&mut w, 1, y, 0, 6, y, 0, st);
                    solid(&mut w, 1, y, 15, 6, y, 15, st);
                }
                for y in 1..=7 {
                    let st = if y == 2 || y == 6 { p.lamp } else { p.black };
                    solid(&mut w, 3, y, 7, 4, y, 8, st);
                }
                if south.open[SOUTH] { water_box(&mut w, 3, 1, 0, 4, 2, 0); }
                if south.open[EAST] { water_box(&mut w, 7, 1, 3, 7, 2, 4); }
                if south.open[WEST] { water_box(&mut w, 0, 1, 3, 0, 2, 4); }
                if north.open[NORTH] { water_box(&mut w, 3, 1, 15, 4, 2, 15); }
                if north.open[WEST] { water_box(&mut w, 0, 1, 11, 0, 2, 12); }
                if north.open[EAST] { water_box(&mut w, 7, 1, 11, 7, 2, 12); }
                if south_up.open[SOUTH] { water_box(&mut w, 3, 5, 0, 4, 6, 0); }
                if south_up.open[EAST] {
                    water_box(&mut w, 7, 5, 3, 7, 6, 4);
                    solid(&mut w, 5, 4, 2, 6, 4, 5, p.light);
                    solid(&mut w, 6, 1, 2, 6, 3, 2, p.light);
                    solid(&mut w, 6, 1, 5, 6, 3, 5, p.light);
                }
                if south_up.open[WEST] {
                    water_box(&mut w, 0, 5, 3, 0, 6, 4);
                    solid(&mut w, 1, 4, 2, 2, 4, 5, p.light);
                    solid(&mut w, 1, 1, 2, 1, 3, 2, p.light);
                    solid(&mut w, 1, 1, 5, 1, 3, 5, p.light);
                }
                if north_up.open[NORTH] { water_box(&mut w, 3, 5, 15, 4, 6, 15); }
                if north_up.open[WEST] {
                    water_box(&mut w, 0, 5, 11, 0, 6, 12);
                    solid(&mut w, 1, 4, 10, 2, 4, 13, p.light);
                    solid(&mut w, 1, 1, 10, 1, 3, 10, p.light);
                    solid(&mut w, 1, 1, 13, 1, 3, 13, p.light);
                }
                if north_up.open[EAST] {
                    water_box(&mut w, 7, 5, 11, 7, 6, 12);
                    solid(&mut w, 5, 4, 10, 6, 4, 13, p.light);
                    solid(&mut w, 6, 1, 10, 6, 3, 10, p.light);
                    solid(&mut w, 6, 1, 13, 6, 3, 13, p.light);
                }
            }
            MonumentChildKind::DoubleZ { south, north } => {
                if south.floor > 0 {
                    default_floor(&mut w, 0, 8, north.open[DOWN]);
                    default_floor(&mut w, 0, 0, south.open[DOWN]);
                }
                if !south.has_up_conn { box_on_fill_only(&mut w, 1, 4, 1, 6, 4, 7, p.gray); }
                if !north.has_up_conn { box_on_fill_only(&mut w, 1, 4, 8, 6, 4, 14, p.gray); }
                for (y, st) in [(3, p.light), (2, p.gray), (1, p.light)] {
                    solid(&mut w, 0, y, 0, 0, y, 15, st);
                    solid(&mut w, 7, y, 0, 7, y, 15, st);
                    solid(&mut w, 1, y, 0, 7, y, 0, st);
                    solid(&mut w, 1, y, 15, 6, y, 15, st);
                }
                for &(x, y, z0, z1) in &[
                    (1, 1, 1, 2), (6, 1, 1, 2), (1, 3, 1, 2), (6, 3, 1, 2),
                    (1, 1, 13, 14), (6, 1, 13, 14), (1, 3, 13, 14), (6, 3, 13, 14),
                ] {
                    solid(&mut w, x, y, z0, x, y, z1, p.light);
                }
                for &(x, z) in &[(2, 6), (5, 6), (2, 9), (5, 9)] {
                    solid(&mut w, x, 1, z, x, 3, z, p.light);
                }
                solid(&mut w, 3, 2, 6, 4, 2, 6, p.light);
                solid(&mut w, 3, 2, 9, 4, 2, 9, p.light);
                solid(&mut w, 2, 2, 7, 2, 2, 8, p.light);
                solid(&mut w, 5, 2, 7, 5, 2, 8, p.light);
                for &(x, z) in &[(2, 5), (5, 5), (2, 10), (5, 10)] {
                    w.place_block(p.lamp, x, 2, z);
                    w.place_block(p.light, x, 3, z);
                }
                if south.open[SOUTH] { water_box(&mut w, 3, 1, 0, 4, 2, 0); }
                if south.open[EAST] { water_box(&mut w, 7, 1, 3, 7, 2, 4); }
                if south.open[WEST] { water_box(&mut w, 0, 1, 3, 0, 2, 4); }
                if north.open[NORTH] { water_box(&mut w, 3, 1, 15, 4, 2, 15); }
                if north.open[WEST] { water_box(&mut w, 0, 1, 11, 0, 2, 12); }
                if north.open[EAST] { water_box(&mut w, 7, 1, 11, 7, 2, 12); }
            }
            MonumentChildKind::Simple { cell, design } => {
                if cell.floor > 0 { default_floor(&mut w, 0, 0, cell.open[DOWN]); }
                if !cell.has_up_conn { box_on_fill_only(&mut w, 1, 4, 1, 6, 4, 6, p.gray); }
                let center_pillar = design != 0 && rng.next_bool() && !cell.open[DOWN] && !cell.open[UP] && cell.count_openings() > 1;
                if design == 0 {
                    for &(x0, z0, x1, z1, lx, lz) in &[(0, 0, 2, 2, 1, 1), (5, 0, 7, 2, 6, 1), (0, 5, 2, 7, 1, 6), (5, 5, 7, 7, 6, 6)] {
                        solid(&mut w, x0, 1, z0, x1, 1, z1, p.light);
                        solid(&mut w, x0, 3, z0, x1, 3, z1, p.light);
                        let gx = if x0 == 0 { 0 } else { 7 };
                        let gz = if z0 == 0 { 0 } else { 7 };
                        solid(&mut w, gx, 2, z0, gx, 2, z1, p.gray);
                        solid(&mut w, if x0 == 0 { 1 } else { 5 }, 2, gz, if x0 == 0 { 2 } else { 6 }, 2, gz, p.gray);
                        w.place_block(p.lamp, lx, 2, lz);
                    }
                    if cell.open[SOUTH] { solid(&mut w, 3, 3, 0, 4, 3, 0, p.light); }
                    else { solid(&mut w, 3, 3, 0, 4, 3, 1, p.light); solid(&mut w, 3, 2, 0, 4, 2, 0, p.gray); solid(&mut w, 3, 1, 0, 4, 1, 1, p.light); }
                    if cell.open[NORTH] { solid(&mut w, 3, 3, 7, 4, 3, 7, p.light); }
                    else { solid(&mut w, 3, 3, 6, 4, 3, 7, p.light); solid(&mut w, 3, 2, 7, 4, 2, 7, p.gray); solid(&mut w, 3, 1, 6, 4, 1, 7, p.light); }
                    if cell.open[WEST] { solid(&mut w, 0, 3, 3, 0, 3, 4, p.light); }
                    else { solid(&mut w, 0, 3, 3, 1, 3, 4, p.light); solid(&mut w, 0, 2, 3, 0, 2, 4, p.gray); solid(&mut w, 0, 1, 3, 1, 1, 4, p.light); }
                    if cell.open[EAST] { solid(&mut w, 7, 3, 3, 7, 3, 4, p.light); }
                    else { solid(&mut w, 6, 3, 3, 7, 3, 4, p.light); solid(&mut w, 7, 2, 3, 7, 2, 4, p.gray); solid(&mut w, 6, 1, 3, 7, 1, 4, p.light); }
                } else if design == 1 {
                    for &(x, z) in &[(2, 2), (2, 5), (5, 5), (5, 2)] {
                        solid(&mut w, x, 1, z, x, 3, z, p.light);
                        w.place_block(p.lamp, x, 2, z);
                    }
                    for &(x0, z0, x1, z1) in &[(0, 0, 1, 0), (0, 1, 0, 1), (0, 7, 1, 7), (0, 6, 0, 6), (6, 7, 7, 7), (7, 6, 7, 6), (6, 0, 7, 0), (7, 1, 7, 1)] {
                        solid(&mut w, x0, 1, z0, x1, 3, z1, p.light);
                    }
                    for &(x, z) in &[(1, 0), (0, 1), (1, 7), (0, 6), (6, 7), (7, 6), (6, 0), (7, 1)] {
                        w.place_block(p.gray, x, 2, z);
                    }
                    if !cell.open[SOUTH] { solid(&mut w, 1, 3, 0, 6, 3, 0, p.light); solid(&mut w, 1, 2, 0, 6, 2, 0, p.gray); solid(&mut w, 1, 1, 0, 6, 1, 0, p.light); }
                    if !cell.open[NORTH] { solid(&mut w, 1, 3, 7, 6, 3, 7, p.light); solid(&mut w, 1, 2, 7, 6, 2, 7, p.gray); solid(&mut w, 1, 1, 7, 6, 1, 7, p.light); }
                    if !cell.open[WEST] { solid(&mut w, 0, 3, 1, 0, 3, 6, p.light); solid(&mut w, 0, 2, 1, 0, 2, 6, p.gray); solid(&mut w, 0, 1, 1, 0, 1, 6, p.light); }
                    if !cell.open[EAST] { solid(&mut w, 7, 3, 1, 7, 3, 6, p.light); solid(&mut w, 7, 2, 1, 7, 2, 6, p.gray); solid(&mut w, 7, 1, 1, 7, 1, 6, p.light); }
                } else {
                    for (y, st) in [(1, p.light), (2, p.black), (3, p.light)] {
                        solid(&mut w, 0, y, 0, 0, y, 7, st);
                        solid(&mut w, 7, y, 0, 7, y, 7, st);
                        solid(&mut w, 1, y, 0, 6, y, 0, st);
                        solid(&mut w, 1, y, 7, 6, y, 7, st);
                    }
                    solid(&mut w, 0, 1, 3, 0, 2, 4, p.black);
                    solid(&mut w, 7, 1, 3, 7, 2, 4, p.black);
                    solid(&mut w, 3, 1, 0, 4, 2, 0, p.black);
                    solid(&mut w, 3, 1, 7, 4, 2, 7, p.black);
                    if cell.open[SOUTH] { water_box(&mut w, 3, 1, 0, 4, 2, 0); }
                    if cell.open[NORTH] { water_box(&mut w, 3, 1, 7, 4, 2, 7); }
                    if cell.open[WEST] { water_box(&mut w, 0, 1, 3, 0, 2, 4); }
                    if cell.open[EAST] { water_box(&mut w, 7, 1, 3, 7, 2, 4); }
                }
                if center_pillar {
                    solid(&mut w, 3, 1, 3, 4, 1, 4, p.light);
                    solid(&mut w, 3, 2, 3, 4, 2, 4, p.gray);
                    solid(&mut w, 3, 3, 3, 4, 3, 4, p.light);
                }
            }
            MonumentChildKind::SimpleTop { cell } => {
                if cell.floor > 0 { default_floor(&mut w, 0, 0, cell.open[DOWN]); }
                if !cell.has_up_conn { box_on_fill_only(&mut w, 1, 4, 1, 6, 4, 6, p.gray); }
                for x in 1..=6 {
                    for z in 1..=6 {
                        if rng.next_int_bound(3) != 0 {
                            let y0 = 2 + if rng.next_int_bound(4) == 0 { 0 } else { 1 };
                            solid(&mut w, x, y0, z, x, 3, z, p.wet_sponge);
                        }
                    }
                }
                for (y, st) in [(1, p.light), (2, p.black), (3, p.light)] {
                    solid(&mut w, 0, y, 0, 0, y, 7, st);
                    solid(&mut w, 7, y, 0, 7, y, 7, st);
                    solid(&mut w, 1, y, 0, 6, y, 0, st);
                    solid(&mut w, 1, y, 7, 6, y, 7, st);
                }
                solid(&mut w, 0, 1, 3, 0, 2, 4, p.black);
                solid(&mut w, 7, 1, 3, 7, 2, 4, p.black);
                solid(&mut w, 3, 1, 0, 4, 2, 0, p.black);
                solid(&mut w, 3, 1, 7, 4, 2, 7, p.black);
                if cell.open[SOUTH] { water_box(&mut w, 3, 1, 0, 4, 2, 0); }
            }
            MonumentChildKind::Wing { design } => {
                if design == 0 {
                    for i in 0..4 { solid(&mut w, 10 - i, 3 - i, 20 - i, 12 + i, 3 - i, 20, p.light); }
                    solid(&mut w, 7, 0, 6, 15, 0, 16, p.light);
                    solid(&mut w, 6, 0, 6, 6, 3, 20, p.light);
                    solid(&mut w, 16, 0, 6, 16, 3, 20, p.light);
                    solid(&mut w, 7, 1, 7, 7, 1, 20, p.light);
                    solid(&mut w, 15, 1, 7, 15, 1, 20, p.light);
                    solid(&mut w, 7, 1, 6, 9, 3, 6, p.light);
                    solid(&mut w, 13, 1, 6, 15, 3, 6, p.light);
                    solid(&mut w, 8, 1, 7, 9, 1, 7, p.light);
                    solid(&mut w, 13, 1, 7, 14, 1, 7, p.light);
                    solid(&mut w, 9, 0, 5, 13, 0, 5, p.light);
                    solid(&mut w, 10, 0, 7, 12, 0, 7, p.black);
                    solid(&mut w, 8, 0, 10, 8, 0, 12, p.black);
                    solid(&mut w, 14, 0, 10, 14, 0, 12, p.black);
                    let mut z = 18;
                    while z >= 7 {
                        w.place_block(p.lamp, 6, 3, z);
                        w.place_block(p.lamp, 16, 3, z);
                        z -= 3;
                    }
                    for &(x, y, z) in &[(10, 0, 10), (12, 0, 10), (10, 0, 12), (12, 0, 12), (8, 3, 6), (14, 3, 6)] {
                        w.place_block(p.lamp, x, y, z);
                    }
                    for &(x, z) in &[(4, 4), (18, 4), (4, 18), (18, 18)] {
                        w.place_block(p.light, x, 2, z);
                        w.place_block(p.lamp, x, 1, z);
                        w.place_block(p.light, x, 0, z);
                    }
                    w.place_block(p.light, 9, 7, 20);
                    w.place_block(p.light, 13, 7, 20);
                    solid(&mut w, 6, 0, 21, 7, 4, 21, p.light);
                    solid(&mut w, 15, 0, 21, 16, 4, 21, p.light);
                    spawn_elder(&mut w, 11, 2, 16);
                } else {
                    solid(&mut w, 9, 3, 18, 13, 3, 20, p.light);
                    solid(&mut w, 9, 0, 18, 9, 2, 18, p.light);
                    solid(&mut w, 13, 0, 18, 13, 2, 18, p.light);
                    for x in [9, 13] {
                        w.place_block(p.light, x, 6, 20);
                        w.place_block(p.lamp, x, 5, 20);
                        w.place_block(p.light, x, 4, 20);
                    }
                    solid(&mut w, 7, 3, 7, 15, 3, 14, p.light);
                    for x in [10, 12] {
                        solid(&mut w, x, 0, 10, x, 6, 10, p.light);
                        solid(&mut w, x, 0, 12, x, 6, 12, p.light);
                        w.place_block(p.lamp, x, 0, 10);
                        w.place_block(p.lamp, x, 0, 12);
                        w.place_block(p.lamp, x, 4, 10);
                        w.place_block(p.lamp, x, 4, 12);
                    }
                    for x in [8, 14] {
                        solid(&mut w, x, 0, 7, x, 2, 7, p.light);
                        solid(&mut w, x, 0, 14, x, 2, 14, p.light);
                    }
                    solid(&mut w, 8, 3, 8, 8, 3, 13, p.black);
                    solid(&mut w, 14, 3, 8, 14, 3, 13, p.black);
                    spawn_elder(&mut w, 11, 5, 13);
                }
            }
            MonumentChildKind::Penthouse => {
                solid(&mut w, 2, -1, 2, 11, -1, 11, p.light);
                solid(&mut w, 0, -1, 0, 1, -1, 11, p.gray);
                solid(&mut w, 12, -1, 0, 13, -1, 11, p.gray);
                solid(&mut w, 2, -1, 0, 11, -1, 1, p.gray);
                solid(&mut w, 2, -1, 12, 11, -1, 13, p.gray);
                solid(&mut w, 0, 0, 0, 0, 0, 13, p.light);
                solid(&mut w, 13, 0, 0, 13, 0, 13, p.light);
                solid(&mut w, 1, 0, 0, 12, 0, 0, p.light);
                solid(&mut w, 1, 0, 13, 12, 0, 13, p.light);
                for i in (2..=11).step_by(3) {
                    w.place_block(p.lamp, 0, 0, i);
                    w.place_block(p.lamp, 13, 0, i);
                    w.place_block(p.lamp, i, 0, 0);
                }
                solid(&mut w, 2, 0, 3, 4, 0, 9, p.light);
                solid(&mut w, 9, 0, 3, 11, 0, 9, p.light);
                solid(&mut w, 4, 0, 9, 9, 0, 11, p.light);
                for &(x, z) in &[(5, 8), (8, 8), (10, 10), (3, 10)] { w.place_block(p.light, x, 0, z); }
                solid(&mut w, 3, 0, 3, 3, 0, 7, p.black);
                solid(&mut w, 10, 0, 3, 10, 0, 7, p.black);
                solid(&mut w, 6, 0, 10, 7, 0, 10, p.black);
                for x in [3, 10] {
                    for z in (2..=8).step_by(3) { solid(&mut w, x, 0, z, x, 2, z, p.light); }
                }
                solid(&mut w, 5, 0, 10, 5, 2, 10, p.light);
                solid(&mut w, 8, 0, 10, 8, 2, 10, p.light);
                solid(&mut w, 6, -1, 7, 7, -1, 8, p.black);
                water_box(&mut w, 6, -1, 3, 7, -1, 4);
                spawn_elder(&mut w, 6, 1, 6);
            }
        }
    }
}
