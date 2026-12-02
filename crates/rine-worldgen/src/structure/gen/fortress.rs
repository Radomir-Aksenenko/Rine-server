//! Vanilla 26.3 Nether Fortress generator (`NetherFortressStructure` + `NetherFortressPieces`).

use std::sync::OnceLock;

use crate::random::{Legacy, Rng};

use super::super::geom::{BoundingBox, Dir, OrientedBox};
use super::super::template::StructureAccess;
use super::{PieceWriter, StructurePiece, common_blocks};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FortressKind {
    BridgeStraight,
    BridgeCrossing,
    RoomCrossing,
    StairsRoom,
    MonsterThrone,
    CastleEntrance,
    CastleSmallCorridor,
    CastleSmallCorridorCrossing,
    CastleSmallCorridorLeftTurn { chest: bool },
    CastleSmallCorridorRightTurn { chest: bool },
    CastleCorridorStairs,
    CastleCorridorTBalcony,
    CastleStalkRoom,
    BridgeEndFiller { self_seed: i32 },
}

#[derive(Clone, Debug)]
pub struct FortressPiece {
    pub gen_depth: i32,
    pub ob: OrientedBox,
    pub kind: FortressKind,
}

struct FortressPalette {
    bricks: u16,
    fence: u16,
    fence_ns: u16,
    fence_we: u16,
    fence_nse: u16,
    fence_nsw: u16,
    fence_ne: u16,
    fence_se: u16,
    fence_nw: u16,
    fence_sw: u16,
    fence_e: u16,
    fence_w: u16,
    stairs_n: u16,
    stairs_s: u16,
    stairs_e: u16,
    stairs_w: u16,
    soul_sand: u16,
    nether_wart: u16,
}

fn pal() -> &'static FortressPalette {
    static PAL: OnceLock<FortressPalette> = OnceLock::new();
    PAL.get_or_init(|| {
        let b = &rine_data::init().blocks;
        let def = |n: &str| b.default_state(n);
        let prop = |st: u16, k: &str, v: &str| b.with_prop(st, k, v).unwrap_or(st);
        let prop2 = |st: u16, k1: &str, v1: &str, k2: &str, v2: &str| prop(prop(st, k1, v1), k2, v2);
        let fence = def("minecraft:nether_brick_fence");
        let ns = prop2(fence, "north", "true", "south", "true");
        let stairs = def("minecraft:nether_brick_stairs");
        FortressPalette {
            bricks: def("minecraft:nether_bricks"),
            fence,
            fence_ns: ns,
            fence_we: prop2(fence, "west", "true", "east", "true"),
            fence_nse: prop(ns, "east", "true"),
            fence_nsw: prop(ns, "west", "true"),
            fence_ne: prop2(fence, "north", "true", "east", "true"),
            fence_se: prop2(fence, "south", "true", "east", "true"),
            fence_nw: prop2(fence, "north", "true", "west", "true"),
            fence_sw: prop2(fence, "south", "true", "west", "true"),
            fence_e: prop(fence, "east", "true"),
            fence_w: prop(fence, "west", "true"),
            stairs_n: prop(stairs, "facing", "north"),
            stairs_s: prop(stairs, "facing", "south"),
            stairs_e: prop(stairs, "facing", "east"),
            stairs_w: prop(stairs, "facing", "west"),
            soul_sand: def("minecraft:soul_sand"),
            nether_wart: def("minecraft:nether_wart"),
        }
    })
}

fn solid(w: &mut PieceWriter<'_>, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, st: u16) {
    w.generate_box(x0, y0, z0, x1, y1, z1, st, st, false);
}

impl FortressPiece {
    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut impl Rng) {
        let p = pal();
        let air = common_blocks().air;
        let lava = common_blocks().lava;
        let nb = p.bricks;
        let mut w = PieceWriter::new(self.ob, chunk_bb, world);

        match self.kind {
            FortressKind::BridgeCrossing => {
                solid(&mut w, 7, 3, 0, 11, 4, 18, nb);
                solid(&mut w, 0, 3, 7, 18, 4, 11, nb);
                solid(&mut w, 8, 5, 0, 10, 7, 18, air);
                solid(&mut w, 0, 5, 8, 18, 7, 10, air);
                solid(&mut w, 7, 5, 0, 7, 5, 7, nb);
                solid(&mut w, 7, 5, 11, 7, 5, 18, nb);
                solid(&mut w, 11, 5, 0, 11, 5, 7, nb);
                solid(&mut w, 11, 5, 11, 11, 5, 18, nb);
                solid(&mut w, 0, 5, 7, 7, 5, 7, nb);
                solid(&mut w, 11, 5, 7, 18, 5, 7, nb);
                solid(&mut w, 0, 5, 11, 7, 5, 11, nb);
                solid(&mut w, 11, 5, 11, 18, 5, 11, nb);
                solid(&mut w, 7, 2, 0, 11, 2, 5, nb);
                solid(&mut w, 7, 2, 13, 11, 2, 18, nb);
                solid(&mut w, 7, 0, 0, 11, 1, 3, nb);
                solid(&mut w, 7, 0, 15, 11, 1, 18, nb);
                for x in 7..=11 {
                    for z in 0..=2 {
                        w.fill_column_down(nb, x, -1, z);
                        w.fill_column_down(nb, x, -1, 18 - z);
                    }
                }
                solid(&mut w, 0, 2, 7, 5, 2, 11, nb);
                solid(&mut w, 13, 2, 7, 18, 2, 11, nb);
                solid(&mut w, 0, 0, 7, 3, 1, 11, nb);
                solid(&mut w, 15, 0, 7, 18, 1, 11, nb);
                for x in 0..=2 {
                    for z in 7..=11 {
                        w.fill_column_down(nb, x, -1, z);
                        w.fill_column_down(nb, 18 - x, -1, z);
                    }
                }
            }
            FortressKind::BridgeEndFiller { self_seed } => {
                let mut sr = Legacy::new(self_seed as i64);
                for x in 0..=4 {
                    for y in 3..=4 {
                        let z = sr.next_int_bound(8);
                        solid(&mut w, x, y, 0, x, y, z, nb);
                    }
                }
                let z = sr.next_int_bound(8);
                solid(&mut w, 0, 5, 0, 0, 5, z, nb);
                let z = sr.next_int_bound(8);
                solid(&mut w, 4, 5, 0, 4, 5, z, nb);
                for x in 0..=4 {
                    let zx = sr.next_int_bound(5);
                    solid(&mut w, x, 2, 0, x, 2, zx, nb);
                }
                for x in 0..=4 {
                    for y in 0..=1 {
                        let zx = sr.next_int_bound(3);
                        solid(&mut w, x, y, 0, x, y, zx, nb);
                    }
                }
            }
            FortressKind::BridgeStraight => {
                solid(&mut w, 0, 3, 0, 4, 4, 18, nb);
                solid(&mut w, 1, 5, 0, 3, 7, 18, air);
                solid(&mut w, 0, 5, 0, 0, 5, 18, nb);
                solid(&mut w, 4, 5, 0, 4, 5, 18, nb);
                solid(&mut w, 0, 2, 0, 4, 2, 5, nb);
                solid(&mut w, 0, 2, 13, 4, 2, 18, nb);
                solid(&mut w, 0, 0, 0, 4, 1, 3, nb);
                solid(&mut w, 0, 0, 15, 4, 1, 18, nb);
                for x in 0..=4 {
                    for z in 0..=2 {
                        w.fill_column_down(nb, x, -1, z);
                        w.fill_column_down(nb, x, -1, 18 - z);
                    }
                }
                solid(&mut w, 0, 1, 1, 0, 4, 1, p.fence_nse);
                solid(&mut w, 0, 3, 4, 0, 4, 4, p.fence_nse);
                solid(&mut w, 0, 3, 14, 0, 4, 14, p.fence_nse);
                solid(&mut w, 0, 1, 17, 0, 4, 17, p.fence_nse);
                solid(&mut w, 4, 1, 1, 4, 4, 1, p.fence_nsw);
                solid(&mut w, 4, 3, 4, 4, 4, 4, p.fence_nsw);
                solid(&mut w, 4, 3, 14, 4, 4, 14, p.fence_nsw);
                solid(&mut w, 4, 1, 17, 4, 4, 17, p.fence_nsw);
            }
            FortressKind::CastleCorridorStairs => {
                for step in 0..=9 {
                    let floor = (7 - step).max(1);
                    let roof = (floor + 5).max(14 - step).min(13);
                    let z = step;
                    solid(&mut w, 0, 0, z, 4, floor, z, nb);
                    solid(&mut w, 1, floor + 1, z, 3, roof - 1, z, air);
                    if step <= 6 {
                        for x in 1..=3 { w.place_block(p.stairs_s, x, floor + 1, z); }
                    }
                    solid(&mut w, 0, roof, z, 4, roof, z, nb);
                    solid(&mut w, 0, floor + 1, z, 0, roof - 1, z, nb);
                    solid(&mut w, 4, floor + 1, z, 4, roof - 1, z, nb);
                    if (step & 1) == 0 {
                        solid(&mut w, 0, floor + 2, z, 0, floor + 3, z, p.fence_ns);
                        solid(&mut w, 4, floor + 2, z, 4, floor + 3, z, p.fence_ns);
                    }
                    for x in 0..=4 { w.fill_column_down(nb, x, -1, z); }
                }
            }
            FortressKind::CastleCorridorTBalcony => {
                solid(&mut w, 0, 0, 0, 8, 1, 8, nb);
                solid(&mut w, 0, 2, 0, 8, 5, 8, air);
                solid(&mut w, 0, 6, 0, 8, 6, 5, nb);
                solid(&mut w, 0, 2, 0, 2, 5, 0, nb);
                solid(&mut w, 6, 2, 0, 8, 5, 0, nb);
                solid(&mut w, 1, 3, 0, 1, 4, 0, p.fence_we);
                solid(&mut w, 7, 3, 0, 7, 4, 0, p.fence_we);
                solid(&mut w, 0, 2, 4, 8, 2, 8, nb);
                solid(&mut w, 1, 1, 4, 2, 2, 4, air);
                solid(&mut w, 6, 1, 4, 7, 2, 4, air);
                solid(&mut w, 1, 3, 8, 7, 3, 8, p.fence_we);
                w.place_block(p.fence_se, 0, 3, 8);
                w.place_block(p.fence_sw, 8, 3, 8);
                solid(&mut w, 0, 3, 6, 0, 3, 7, p.fence_ns);
                solid(&mut w, 8, 3, 6, 8, 3, 7, p.fence_ns);
                solid(&mut w, 0, 3, 4, 0, 5, 5, nb);
                solid(&mut w, 8, 3, 4, 8, 5, 5, nb);
                solid(&mut w, 1, 3, 5, 2, 5, 5, nb);
                solid(&mut w, 6, 3, 5, 7, 5, 5, nb);
                solid(&mut w, 1, 4, 5, 1, 5, 5, p.fence_we);
                solid(&mut w, 7, 4, 5, 7, 5, 5, p.fence_we);
                for z in 0..=5 {
                    for x in 0..=8 { w.fill_column_down(nb, x, -1, z); }
                }
            }
            FortressKind::CastleEntrance => {
                place_castle_shell(&mut w, p, air, nb);
                solid(&mut w, 5, 8, 0, 7, 8, 0, p.fence);
                place_castle_pillars(&mut w, nb);
                solid(&mut w, 5, 5, 5, 7, 5, 7, nb);
                solid(&mut w, 6, 1, 6, 6, 4, 6, air);
                w.place_block(nb, 6, 0, 6);
                w.place_block(lava, 6, 5, 6);
                let lpos = w.world_pos(6, 5, 6);
                if chunk_bb.is_inside(lpos) {
                    w.world.schedule_tick(lpos, lava);
                }
            }
            FortressKind::CastleSmallCorridorCrossing => {
                solid(&mut w, 0, 0, 0, 4, 1, 4, nb);
                solid(&mut w, 0, 2, 0, 4, 5, 4, air);
                solid(&mut w, 0, 2, 0, 0, 5, 0, nb);
                solid(&mut w, 4, 2, 0, 4, 5, 0, nb);
                solid(&mut w, 0, 2, 4, 0, 5, 4, nb);
                solid(&mut w, 4, 2, 4, 4, 5, 4, nb);
                solid(&mut w, 0, 6, 0, 4, 6, 4, nb);
                for x in 0..=4 { for z in 0..=4 { w.fill_column_down(nb, x, -1, z); } }
            }
            FortressKind::CastleSmallCorridorLeftTurn { chest } => {
                solid(&mut w, 0, 0, 0, 4, 1, 4, nb);
                solid(&mut w, 0, 2, 0, 4, 5, 4, air);
                solid(&mut w, 4, 2, 0, 4, 5, 4, nb);
                solid(&mut w, 4, 3, 1, 4, 4, 1, p.fence_ns);
                solid(&mut w, 4, 3, 3, 4, 4, 3, p.fence_ns);
                solid(&mut w, 0, 2, 0, 0, 5, 0, nb);
                solid(&mut w, 0, 2, 4, 3, 5, 4, nb);
                solid(&mut w, 1, 3, 4, 1, 4, 4, p.fence_we);
                solid(&mut w, 3, 3, 4, 3, 4, 4, p.fence_we);
                if chest {
                    w.create_chest(rng, 3, 2, 3, "minecraft:chests/nether_bridge");
                }
                solid(&mut w, 0, 6, 0, 4, 6, 4, nb);
                for x in 0..=4 { for z in 0..=4 { w.fill_column_down(nb, x, -1, z); } }
            }
            FortressKind::CastleSmallCorridor => {
                solid(&mut w, 0, 0, 0, 4, 1, 4, nb);
                solid(&mut w, 0, 2, 0, 4, 5, 4, air);
                solid(&mut w, 0, 2, 0, 0, 5, 4, nb);
                solid(&mut w, 4, 2, 0, 4, 5, 4, nb);
                solid(&mut w, 0, 3, 1, 0, 4, 1, p.fence_ns);
                solid(&mut w, 0, 3, 3, 0, 4, 3, p.fence_ns);
                solid(&mut w, 4, 3, 1, 4, 4, 1, p.fence_ns);
                solid(&mut w, 4, 3, 3, 4, 4, 3, p.fence_ns);
                solid(&mut w, 0, 6, 0, 4, 6, 4, nb);
                for x in 0..=4 { for z in 0..=4 { w.fill_column_down(nb, x, -1, z); } }
            }
            FortressKind::CastleSmallCorridorRightTurn { chest } => {
                solid(&mut w, 0, 0, 0, 4, 1, 4, nb);
                solid(&mut w, 0, 2, 0, 4, 5, 4, air);
                solid(&mut w, 0, 2, 0, 0, 5, 4, nb);
                solid(&mut w, 0, 3, 1, 0, 4, 1, p.fence_ns);
                solid(&mut w, 0, 3, 3, 0, 4, 3, p.fence_ns);
                solid(&mut w, 4, 2, 0, 4, 5, 0, nb);
                solid(&mut w, 1, 2, 4, 4, 5, 4, nb);
                solid(&mut w, 1, 3, 4, 1, 4, 4, p.fence_we);
                solid(&mut w, 3, 3, 4, 3, 4, 4, p.fence_we);
                if chest {
                    w.create_chest(rng, 1, 2, 3, "minecraft:chests/nether_bridge");
                }
                solid(&mut w, 0, 6, 0, 4, 6, 4, nb);
                for x in 0..=4 { for z in 0..=4 { w.fill_column_down(nb, x, -1, z); } }
            }
            FortressKind::CastleStalkRoom => {
                place_castle_shell(&mut w, p, air, nb);
                for i in 0..=6 {
                    let z = i + 4;
                    for x in 5..=7 { w.place_block(p.stairs_n, x, 5 + i, z); }
                    if (5..=8).contains(&z) {
                        solid(&mut w, 5, 5, z, 7, i + 4, z, nb);
                    } else if (9..=10).contains(&z) {
                        solid(&mut w, 5, 8, z, 7, i + 4, z, nb);
                    }
                    if i >= 1 {
                        solid(&mut w, 5, 6 + i, z, 7, 9 + i, z, air);
                    }
                }
                for x in 5..=7 { w.place_block(p.stairs_n, x, 12, 11); }
                solid(&mut w, 5, 6, 7, 5, 7, 7, p.fence_nse);
                solid(&mut w, 7, 6, 7, 7, 7, 7, p.fence_nsw);
                solid(&mut w, 5, 13, 12, 7, 13, 12, air);
                solid(&mut w, 2, 5, 2, 3, 5, 3, nb);
                solid(&mut w, 2, 5, 9, 3, 5, 10, nb);
                solid(&mut w, 2, 5, 4, 2, 5, 8, nb);
                solid(&mut w, 9, 5, 2, 10, 5, 3, nb);
                solid(&mut w, 9, 5, 9, 10, 5, 10, nb);
                solid(&mut w, 10, 5, 4, 10, 5, 8, nb);
                for &z in &[2, 3, 9, 10] {
                    w.place_block(p.stairs_w, 4, 5, z);
                    w.place_block(p.stairs_e, 8, 5, z);
                }
                solid(&mut w, 3, 4, 4, 4, 4, 8, p.soul_sand);
                solid(&mut w, 8, 4, 4, 9, 4, 8, p.soul_sand);
                solid(&mut w, 3, 5, 4, 4, 5, 8, p.nether_wart);
                solid(&mut w, 8, 5, 4, 9, 5, 8, p.nether_wart);
                place_castle_pillars(&mut w, nb);
            }
            FortressKind::MonsterThrone => {
                solid(&mut w, 0, 2, 0, 6, 7, 7, air);
                solid(&mut w, 1, 0, 0, 5, 1, 7, nb);
                solid(&mut w, 1, 2, 1, 5, 2, 7, nb);
                solid(&mut w, 1, 3, 2, 5, 3, 7, nb);
                solid(&mut w, 1, 4, 3, 5, 4, 7, nb);
                solid(&mut w, 1, 2, 0, 1, 4, 2, nb);
                solid(&mut w, 5, 2, 0, 5, 4, 2, nb);
                solid(&mut w, 1, 5, 2, 1, 5, 3, nb);
                solid(&mut w, 5, 5, 2, 5, 5, 3, nb);
                solid(&mut w, 0, 5, 3, 0, 5, 8, nb);
                solid(&mut w, 6, 5, 3, 6, 5, 8, nb);
                solid(&mut w, 1, 5, 8, 5, 5, 8, nb);
                w.place_block(p.fence_w, 1, 6, 3);
                w.place_block(p.fence_e, 5, 6, 3);
                w.place_block(p.fence_ne, 0, 6, 3);
                w.place_block(p.fence_nw, 6, 6, 3);
                solid(&mut w, 0, 6, 4, 0, 6, 7, p.fence_ns);
                solid(&mut w, 6, 6, 4, 6, 6, 7, p.fence_ns);
                w.place_block(p.fence_se, 0, 6, 8);
                w.place_block(p.fence_sw, 6, 6, 8);
                solid(&mut w, 1, 6, 8, 5, 6, 8, p.fence_we);
                w.place_block(p.fence_e, 1, 7, 8);
                solid(&mut w, 2, 7, 8, 4, 7, 8, p.fence_we);
                w.place_block(p.fence_w, 5, 7, 8);
                w.place_block(p.fence_e, 2, 8, 8);
                w.place_block(p.fence_we, 3, 8, 8);
                w.place_block(p.fence_w, 4, 8, 8);
                w.create_spawner(3, 5, 5, "minecraft:blaze");
                for x in 0..=6 { for z in 0..=6 { w.fill_column_down(nb, x, -1, z); } }
            }
            FortressKind::RoomCrossing => {
                solid(&mut w, 0, 0, 0, 6, 1, 6, nb);
                solid(&mut w, 0, 2, 0, 6, 7, 6, air);
                solid(&mut w, 0, 2, 0, 1, 6, 0, nb);
                solid(&mut w, 0, 2, 6, 1, 6, 6, nb);
                solid(&mut w, 5, 2, 0, 6, 6, 0, nb);
                solid(&mut w, 5, 2, 6, 6, 6, 6, nb);
                solid(&mut w, 0, 2, 0, 0, 6, 1, nb);
                solid(&mut w, 0, 2, 5, 0, 6, 6, nb);
                solid(&mut w, 6, 2, 0, 6, 6, 1, nb);
                solid(&mut w, 6, 2, 5, 6, 6, 6, nb);
                solid(&mut w, 2, 6, 0, 4, 6, 0, nb);
                solid(&mut w, 2, 5, 0, 4, 5, 0, p.fence_we);
                solid(&mut w, 2, 6, 6, 4, 6, 6, nb);
                solid(&mut w, 2, 5, 6, 4, 5, 6, p.fence_we);
                solid(&mut w, 0, 6, 2, 0, 6, 4, nb);
                solid(&mut w, 0, 5, 2, 0, 5, 4, p.fence_ns);
                solid(&mut w, 6, 6, 2, 6, 6, 4, nb);
                solid(&mut w, 6, 5, 2, 6, 5, 4, p.fence_ns);
                for x in 0..=6 { for z in 0..=6 { w.fill_column_down(nb, x, -1, z); } }
            }
            FortressKind::StairsRoom => {
                solid(&mut w, 0, 0, 0, 6, 1, 6, nb);
                solid(&mut w, 0, 2, 0, 6, 10, 6, air);
                solid(&mut w, 0, 2, 0, 1, 8, 0, nb);
                solid(&mut w, 5, 2, 0, 6, 8, 0, nb);
                solid(&mut w, 0, 2, 1, 0, 8, 6, nb);
                solid(&mut w, 6, 2, 1, 6, 8, 6, nb);
                solid(&mut w, 1, 2, 6, 5, 8, 6, nb);
                solid(&mut w, 0, 3, 2, 0, 5, 4, p.fence_ns);
                solid(&mut w, 6, 3, 2, 6, 5, 2, p.fence_ns);
                solid(&mut w, 6, 3, 4, 6, 5, 4, p.fence_ns);
                w.place_block(nb, 5, 2, 5);
                solid(&mut w, 4, 2, 5, 4, 3, 5, nb);
                solid(&mut w, 3, 2, 5, 3, 4, 5, nb);
                solid(&mut w, 2, 2, 5, 2, 5, 5, nb);
                solid(&mut w, 1, 2, 5, 1, 6, 5, nb);
                solid(&mut w, 1, 7, 1, 5, 7, 4, nb);
                solid(&mut w, 6, 8, 2, 6, 8, 4, air);
                solid(&mut w, 2, 6, 0, 4, 8, 0, nb);
                solid(&mut w, 2, 5, 0, 4, 5, 0, p.fence_we);
                for x in 0..=6 { for z in 0..=6 { w.fill_column_down(nb, x, -1, z); } }
            }
        }
    }
}

fn place_castle_shell(w: &mut PieceWriter<'_>, p: &FortressPalette, air: u16, nb: u16) {
    solid(w, 0, 3, 0, 12, 4, 12, nb);
    solid(w, 0, 5, 0, 12, 13, 12, air);
    solid(w, 0, 5, 0, 1, 12, 12, nb);
    solid(w, 11, 5, 0, 12, 12, 12, nb);
    solid(w, 2, 5, 11, 4, 12, 12, nb);
    solid(w, 8, 5, 11, 10, 12, 12, nb);
    solid(w, 5, 9, 11, 7, 12, 12, nb);
    solid(w, 2, 5, 0, 4, 12, 1, nb);
    solid(w, 8, 5, 0, 10, 12, 1, nb);
    solid(w, 5, 9, 0, 7, 12, 1, nb);
    solid(w, 2, 11, 2, 10, 12, 10, nb);
    for i in (1..=11).step_by(2) {
        solid(w, i, 10, 0, i, 11, 0, p.fence_we);
        solid(w, i, 10, 12, i, 11, 12, p.fence_we);
        solid(w, 0, 10, i, 0, 11, i, p.fence_ns);
        solid(w, 12, 10, i, 12, 11, i, p.fence_ns);
        w.place_block(nb, i, 13, 0);
        w.place_block(nb, i, 13, 12);
        w.place_block(nb, 0, 13, i);
        w.place_block(nb, 12, 13, i);
        if i != 11 {
            w.place_block(p.fence_we, i + 1, 13, 0);
            w.place_block(p.fence_we, i + 1, 13, 12);
            w.place_block(p.fence_ns, 0, 13, i + 1);
            w.place_block(p.fence_ns, 12, 13, i + 1);
        }
    }
    w.place_block(p.fence_ne, 0, 13, 0);
    w.place_block(p.fence_se, 0, 13, 12);
    w.place_block(p.fence_sw, 12, 13, 12);
    w.place_block(p.fence_nw, 12, 13, 0);
    for z in (3..=9).step_by(2) {
        solid(w, 1, 7, z, 1, 8, z, p.fence_nsw);
        solid(w, 11, 7, z, 11, 8, z, p.fence_nse);
    }
}

fn place_castle_pillars(w: &mut PieceWriter<'_>, nb: u16) {
    solid(w, 4, 2, 0, 8, 2, 12, nb);
    solid(w, 0, 2, 4, 12, 2, 8, nb);
    solid(w, 4, 0, 0, 8, 1, 3, nb);
    solid(w, 4, 0, 9, 8, 1, 12, nb);
    solid(w, 0, 0, 4, 3, 1, 8, nb);
    solid(w, 9, 0, 4, 12, 1, 8, nb);
    for x in 4..=8 {
        for z in 0..=2 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, x, -1, 12 - z);
        }
    }
    for x in 0..=2 {
        for z in 4..=8 {
            w.fill_column_down(nb, x, -1, z);
            w.fill_column_down(nb, 12 - x, -1, z);
        }
    }
}

// ---------------------------------------------------------------------------
// Thread-safe Fortress piece tree builder
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum FId {
    BridgeStraight,
    BridgeCrossing,
    RoomCrossing,
    StairsRoom,
    MonsterThrone,
    CastleEntrance,
    CastleSmallCorridor,
    CastleSmallCorridorCrossing,
    CastleSmallCorridorRightTurn,
    CastleSmallCorridorLeftTurn,
    CastleCorridorStairs,
    CastleCorridorTBalcony,
    CastleStalkRoom,
}

#[derive(Clone, Copy)]
struct FWeight {
    id: FId,
    weight: i32,
    place_count: i32,
    max_place: i32,
    allow_in_row: bool,
}

const BRIDGE_WEIGHTS: [FWeight; 6] = [
    FWeight { id: FId::BridgeStraight, weight: 30, place_count: 0, max_place: 0, allow_in_row: true },
    FWeight { id: FId::BridgeCrossing, weight: 10, place_count: 0, max_place: 4, allow_in_row: false },
    FWeight { id: FId::RoomCrossing, weight: 10, place_count: 0, max_place: 4, allow_in_row: false },
    FWeight { id: FId::StairsRoom, weight: 10, place_count: 0, max_place: 3, allow_in_row: false },
    FWeight { id: FId::MonsterThrone, weight: 5, place_count: 0, max_place: 2, allow_in_row: false },
    FWeight { id: FId::CastleEntrance, weight: 5, place_count: 0, max_place: 1, allow_in_row: false },
];

const CASTLE_WEIGHTS: [FWeight; 7] = [
    FWeight { id: FId::CastleSmallCorridor, weight: 25, place_count: 0, max_place: 0, allow_in_row: true },
    FWeight { id: FId::CastleSmallCorridorCrossing, weight: 15, place_count: 0, max_place: 5, allow_in_row: false },
    FWeight { id: FId::CastleSmallCorridorRightTurn, weight: 5, place_count: 0, max_place: 10, allow_in_row: false },
    FWeight { id: FId::CastleSmallCorridorLeftTurn, weight: 5, place_count: 0, max_place: 10, allow_in_row: false },
    FWeight { id: FId::CastleCorridorStairs, weight: 10, place_count: 0, max_place: 3, allow_in_row: true },
    FWeight { id: FId::CastleCorridorTBalcony, weight: 7, place_count: 0, max_place: 2, allow_in_row: false },
    FWeight { id: FId::CastleStalkRoom, weight: 5, place_count: 0, max_place: 2, allow_in_row: false },
];

struct FortressGen {
    bridge_weights: Vec<FWeight>,
    castle_weights: Vec<FWeight>,
    previous: Option<FId>,
    pieces: Vec<FortressPiece>,
    pending: Vec<usize>,
    start_bb: BoundingBox,
}

impl FortressGen {
    fn collision(&self, bb: BoundingBox) -> bool {
        self.pieces.iter().any(|p| p.ob.bb.intersects(bb))
    }

    fn try_box(&self, fx: i32, fy: i32, fz: i32, ox: i32, oy: i32, oz: i32, sx: i32, sy: i32, sz: i32, dir: Dir) -> Option<BoundingBox> {
        let bb = BoundingBox::orient_box(fx, fy, fz, ox, oy, oz, sx, sy, sz, dir);
        if bb.min_y > 10 && !self.collision(bb) { Some(bb) } else { None }
    }

    #[allow(clippy::too_many_arguments)]
    fn create_piece(&self, id: FId, rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir, depth: i32) -> Option<FortressPiece> {
        let (bb, kind) = match id {
            FId::BridgeStraight => (self.try_box(fx, fy, fz, -1, -3, 0, 5, 10, 19, dir)?, FortressKind::BridgeStraight),
            FId::BridgeCrossing => (self.try_box(fx, fy, fz, -8, -3, 0, 19, 10, 19, dir)?, FortressKind::BridgeCrossing),
            FId::RoomCrossing => (self.try_box(fx, fy, fz, -2, 0, 0, 7, 9, 7, dir)?, FortressKind::RoomCrossing),
            FId::StairsRoom => (self.try_box(fx, fy, fz, -2, 0, 0, 7, 11, 7, dir)?, FortressKind::StairsRoom),
            FId::MonsterThrone => (self.try_box(fx, fy, fz, -2, 0, 0, 7, 8, 9, dir)?, FortressKind::MonsterThrone),
            FId::CastleEntrance => (self.try_box(fx, fy, fz, -5, -3, 0, 13, 14, 13, dir)?, FortressKind::CastleEntrance),
            FId::CastleSmallCorridor => (self.try_box(fx, fy, fz, -1, 0, 0, 5, 7, 5, dir)?, FortressKind::CastleSmallCorridor),
            FId::CastleSmallCorridorCrossing => (self.try_box(fx, fy, fz, -1, 0, 0, 5, 7, 5, dir)?, FortressKind::CastleSmallCorridorCrossing),
            FId::CastleSmallCorridorRightTurn => {
                let bb = self.try_box(fx, fy, fz, -1, 0, 0, 5, 7, 5, dir)?;
                (bb, FortressKind::CastleSmallCorridorRightTurn { chest: rng.next_int_bound(3) == 0 })
            }
            FId::CastleSmallCorridorLeftTurn => {
                let bb = self.try_box(fx, fy, fz, -1, 0, 0, 5, 7, 5, dir)?;
                (bb, FortressKind::CastleSmallCorridorLeftTurn { chest: rng.next_int_bound(3) == 0 })
            }
            FId::CastleCorridorStairs => (self.try_box(fx, fy, fz, -1, -7, 0, 5, 14, 10, dir)?, FortressKind::CastleCorridorStairs),
            FId::CastleCorridorTBalcony => (self.try_box(fx, fy, fz, -3, 0, 0, 9, 7, 9, dir)?, FortressKind::CastleCorridorTBalcony),
            FId::CastleStalkRoom => (self.try_box(fx, fy, fz, -5, -3, 0, 13, 14, 13, dir)?, FortressKind::CastleStalkRoom),
        };
        Some(FortressPiece { gen_depth: depth, ob: OrientedBox::new(bb, Some(dir)), kind })
    }

    fn create_end_filler(&self, rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir, depth: i32) -> Option<FortressPiece> {
        let bb = self.try_box(fx, fy, fz, -1, -3, 0, 5, 10, 8, dir)?;
        Some(FortressPiece {
            gen_depth: depth,
            ob: OrientedBox::new(bb, Some(dir)),
            kind: FortressKind::BridgeEndFiller { self_seed: rng.next_int() },
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn gen_piece(&mut self, is_castle: bool, rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir, depth: i32) -> Option<FortressPiece> {
        let weights = if is_castle { &mut self.castle_weights } else { &mut self.bridge_weights };
        let mut any = false;
        let mut total = 0;
        for w in weights.iter() {
            if w.max_place > 0 && w.place_count < w.max_place { any = true; }
            total += w.weight;
        }
        let total = if any { total } else { -1 };
        if total > 0 && depth <= 30 {
            for _ in 0..5 {
                let mut sel = rng.next_int_bound(total);
                let len = if is_castle { self.castle_weights.len() } else { self.bridge_weights.len() };
                for i in 0..len {
                    let w = if is_castle { self.castle_weights[i] } else { self.bridge_weights[i] };
                    sel -= w.weight;
                    if sel < 0 {
                        let ok = w.max_place == 0 || w.place_count < w.max_place;
                        if !ok || (Some(w.id) == self.previous && !w.allow_in_row) {
                            break;
                        }
                        if let Some(pc) = self.create_piece(w.id, rng, fx, fy, fz, dir, depth) {
                            let ws = if is_castle { &mut self.castle_weights } else { &mut self.bridge_weights };
                            ws[i].place_count += 1;
                            self.previous = Some(w.id);
                            if ws[i].max_place > 0 && ws[i].place_count >= ws[i].max_place {
                                ws.remove(i);
                            }
                            return Some(pc);
                        }
                    }
                }
            }
        }
        self.create_end_filler(rng, fx, fy, fz, dir, depth)
    }

    #[allow(clippy::too_many_arguments)]
    fn gen_and_add(&mut self, rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir, depth: i32, is_castle: bool) {
        if (fx - self.start_bb.min_x).abs() <= 112 && (fz - self.start_bb.min_z).abs() <= 112 {
            if let Some(pc) = self.gen_piece(is_castle, rng, fx, fy, fz, dir, depth + 1) {
                let idx = self.pieces.len();
                self.pieces.push(pc);
                self.pending.push(idx);
            }
        } else {
            let _ = self.create_end_filler(rng, fx, fy, fz, dir, depth);
        }
    }

    fn child_forward(&mut self, idx: usize, rng: &mut impl Rng, x_off: i32, y_off: i32, is_castle: bool) {
        let bb = self.pieces[idx].ob.bb;
        let depth = self.pieces[idx].gen_depth;
        if let Some(o) = self.pieces[idx].ob.orientation {
            match o {
                Dir::North => self.gen_and_add(rng, bb.min_x + x_off, bb.min_y + y_off, bb.min_z - 1, o, depth, is_castle),
                Dir::South => self.gen_and_add(rng, bb.min_x + x_off, bb.min_y + y_off, bb.max_z + 1, o, depth, is_castle),
                Dir::West => self.gen_and_add(rng, bb.min_x - 1, bb.min_y + y_off, bb.min_z + x_off, o, depth, is_castle),
                Dir::East => self.gen_and_add(rng, bb.max_x + 1, bb.min_y + y_off, bb.min_z + x_off, o, depth, is_castle),
                _ => {}
            }
        }
    }

    fn child_left(&mut self, idx: usize, rng: &mut impl Rng, y_off: i32, z_off: i32, is_castle: bool) {
        let bb = self.pieces[idx].ob.bb;
        let depth = self.pieces[idx].gen_depth;
        if let Some(o) = self.pieces[idx].ob.orientation {
            match o {
                Dir::North | Dir::South => self.gen_and_add(rng, bb.min_x - 1, bb.min_y + y_off, bb.min_z + z_off, Dir::West, depth, is_castle),
                Dir::West | Dir::East => self.gen_and_add(rng, bb.min_x + z_off, bb.min_y + y_off, bb.min_z - 1, Dir::North, depth, is_castle),
                _ => {}
            }
        }
    }

    fn child_right(&mut self, idx: usize, rng: &mut impl Rng, y_off: i32, z_off: i32, is_castle: bool) {
        let bb = self.pieces[idx].ob.bb;
        let depth = self.pieces[idx].gen_depth;
        if let Some(o) = self.pieces[idx].ob.orientation {
            match o {
                Dir::North | Dir::South => self.gen_and_add(rng, bb.max_x + 1, bb.min_y + y_off, bb.min_z + z_off, Dir::East, depth, is_castle),
                Dir::West | Dir::East => self.gen_and_add(rng, bb.min_x + z_off, bb.min_y + y_off, bb.max_z + 1, Dir::South, depth, is_castle),
                _ => {}
            }
        }
    }

    fn add_children(&mut self, idx: usize, rng: &mut impl Rng) {
        let kind = self.pieces[idx].kind;
        let orient = self.pieces[idx].ob.orientation;
        match kind {
            FortressKind::BridgeCrossing => {
                self.child_forward(idx, rng, 8, 3, false);
                self.child_left(idx, rng, 3, 8, false);
                self.child_right(idx, rng, 3, 8, false);
            }
            FortressKind::BridgeStraight => self.child_forward(idx, rng, 1, 3, false),
            FortressKind::RoomCrossing => {
                self.child_forward(idx, rng, 2, 0, false);
                self.child_left(idx, rng, 0, 2, false);
                self.child_right(idx, rng, 0, 2, false);
            }
            FortressKind::StairsRoom => self.child_right(idx, rng, 6, 2, false),
            FortressKind::CastleEntrance => self.child_forward(idx, rng, 5, 3, true),
            FortressKind::CastleSmallCorridor => self.child_forward(idx, rng, 1, 0, true),
            FortressKind::CastleSmallCorridorCrossing => {
                self.child_forward(idx, rng, 1, 0, true);
                self.child_left(idx, rng, 0, 1, true);
                self.child_right(idx, rng, 0, 1, true);
            }
            FortressKind::CastleSmallCorridorLeftTurn { .. } => self.child_left(idx, rng, 0, 1, true),
            FortressKind::CastleSmallCorridorRightTurn { .. } => self.child_right(idx, rng, 0, 1, true),
            FortressKind::CastleCorridorStairs => self.child_forward(idx, rng, 1, 0, true),
            FortressKind::CastleCorridorTBalcony => {
                let z_off = if matches!(orient, Some(Dir::West | Dir::North)) { 5 } else { 1 };
                let cl = rng.next_int_bound(8) > 0;
                self.child_left(idx, rng, 0, z_off, cl);
                let cr = rng.next_int_bound(8) > 0;
                self.child_right(idx, rng, 0, z_off, cr);
            }
            FortressKind::CastleStalkRoom => {
                self.child_forward(idx, rng, 5, 3, true);
                self.child_forward(idx, rng, 5, 11, true);
            }
            FortressKind::MonsterThrone | FortressKind::BridgeEndFiller { .. } => {}
        }
    }
}

/// Generate a complete Nether Fortress (`NetherFortressStructure.generatePieces`).
pub fn generate_nether_fortress(cx: i32, cz: i32, rng: &mut impl Rng) -> Vec<StructurePiece> {
    let dir = Dir::random_horizontal(rng);
    let start_bb = BoundingBox::make_oriented(cx * 16 + 2, 64, cz * 16 + 2, dir, 19, 10, 19);
    let start = FortressPiece {
        gen_depth: 0,
        ob: OrientedBox::new(start_bb, Some(dir)),
        kind: FortressKind::BridgeCrossing,
    };
    let mut g = FortressGen {
        bridge_weights: BRIDGE_WEIGHTS.to_vec(),
        castle_weights: CASTLE_WEIGHTS.to_vec(),
        previous: None,
        pieces: vec![start],
        pending: Vec::with_capacity(64),
        start_bb,
    };
    g.add_children(0, rng);
    while !g.pending.is_empty() {
        let pick = rng.next_int_bound(g.pending.len() as i32) as usize;
        let pidx = g.pending.remove(pick);
        g.add_children(pidx, rng);
    }

    // `StructurePiecesBuilder.moveInsideHeights(random, 48, 70)`
    if let Some(full_bb) = BoundingBox::encompassing(g.pieces.iter().map(|p| p.ob.bb)) {
        let span = 70 - 48 + 1 - full_bb.y_span();
        let y0_pos = if span > 1 { 48 + rng.next_int_bound(span) } else { 48 };
        let dy = y0_pos - full_bb.min_y;
        for p in &mut g.pieces {
            p.ob.bb = p.ob.bb.moved(0, dy, 0);
        }
    }
    g.pieces.into_iter().map(StructurePiece::NetherFortress).collect()
}
