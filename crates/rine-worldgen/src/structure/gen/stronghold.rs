//! Vanilla 26.3 Stronghold generator (`StrongholdStructure` + `StrongholdPieces`).

use std::sync::OnceLock;

use crate::random::{Legacy, Rng};

use super::super::geom::{BoundingBox, Dir, OrientedBox};
use super::super::placement::large_feature_rng;
use super::super::template::StructureAccess;
use super::{PieceWriter, StructurePiece, common_blocks};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SmallDoor {
    Opening,
    WoodDoor,
    Grates,
    IronDoor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrongholdKind {
    Straight { left_child: bool, right_child: bool },
    PrisonHall,
    LeftTurn,
    RightTurn,
    RoomCrossing { room_type: i32 },
    StraightStairsDown,
    StairsDown { is_source: bool },
    FiveCrossing { left_low: bool, left_high: bool, right_low: bool, right_high: bool },
    ChestCorridor,
    Library { is_tall: bool },
    PortalRoom,
    FillerCorridor { steps: i32 },
}

#[derive(Clone, Debug)]
pub struct StrongholdPiece {
    pub gen_depth: i32,
    pub ob: OrientedBox,
    pub entry_door: SmallDoor,
    pub kind: StrongholdKind,
}

struct StrongholdPalette {
    stone_bricks: u16,
    cracked_stone_bricks: u16,
    mossy_stone_bricks: u16,
    infested_stone_bricks: u16,
    stone_brick_slab: u16,
    smooth_stone_slab: u16,
    smooth_stone_double_slab: u16,
    stone_brick_stairs_n: u16,
    cobble_stairs_s: u16,
    cobblestone: u16,
    oak_planks: u16,
    bookshelf: u16,
    cobweb: u16,
    oak_door_lower: u16,
    oak_door_upper: u16,
    iron_door_lower: u16,
    iron_door_upper: u16,
    iron_door_w_lower: u16,
    iron_door_w_upper: u16,
    stone_button_n: u16,
    stone_button_s: u16,
    bars_w: u16,
    bars_e: u16,
    bars_ew: u16,
    bars_ns: u16,
    bars_nse: u16,
    fence_we: u16,
    fence_ns: u16,
    fence_ne: u16,
    fence_se: u16,
    fence_nw: u16,
    fence_sw: u16,
    fence_e: u16,
    fence_w: u16,
    fence_nswe: u16,
    ladder_s: u16,
    ladder_w: u16,
    torch: u16,
    wall_torch_def: u16,
    wall_torch_n: u16,
    wall_torch_s: u16,
    wall_torch_e: u16,
    wall_torch_w: u16,
    frame_n: [u16; 2],
    frame_s: [u16; 2],
    frame_e: [u16; 2],
    frame_w: [u16; 2],
    end_portal: u16,
}

fn pal() -> &'static StrongholdPalette {
    static PAL: OnceLock<StrongholdPalette> = OnceLock::new();
    PAL.get_or_init(|| {
        let b = &rine_data::init().blocks;
        let def = |n: &str| b.default_state(n);
        let prop = |st: u16, k: &str, v: &str| b.with_prop(st, k, v).unwrap_or(st);
        let prop2 = |st: u16, k1: &str, v1: &str, k2: &str, v2: &str| prop(prop(st, k1, v1), k2, v2);
        let prop3 = |st: u16, k1: &str, v1: &str, k2: &str, v2: &str, k3: &str, v3: &str| prop(prop2(st, k1, v1, k2, v2), k3, v3);

        let sslab = def("minecraft:smooth_stone_slab");
        let oak_door = def("minecraft:oak_door");
        let iron_door = def("minecraft:iron_door");
        let btn = def("minecraft:stone_button");
        let bars = def("minecraft:iron_bars");
        let fence = def("minecraft:oak_fence");
        let ladder = def("minecraft:ladder");
        let wt = def("minecraft:wall_torch");
        let frame = def("minecraft:end_portal_frame");

        let mk_frame = |dir: &str| {
            let f0 = prop2(frame, "facing", dir, "eye", "false");
            let f1 = prop2(frame, "facing", dir, "eye", "true");
            [f0, f1]
        };

        StrongholdPalette {
            stone_bricks: def("minecraft:stone_bricks"),
            cracked_stone_bricks: def("minecraft:cracked_stone_bricks"),
            mossy_stone_bricks: def("minecraft:mossy_stone_bricks"),
            infested_stone_bricks: def("minecraft:infested_stone_bricks"),
            stone_brick_slab: def("minecraft:stone_brick_slab"),
            smooth_stone_slab: sslab,
            smooth_stone_double_slab: prop(sslab, "type", "double"),
            stone_brick_stairs_n: prop(def("minecraft:stone_brick_stairs"), "facing", "north"),
            cobble_stairs_s: prop(def("minecraft:cobblestone_stairs"), "facing", "south"),
            cobblestone: def("minecraft:cobblestone"),
            oak_planks: def("minecraft:oak_planks"),
            bookshelf: def("minecraft:bookshelf"),
            cobweb: def("minecraft:cobweb"),
            oak_door_lower: oak_door,
            oak_door_upper: prop(oak_door, "half", "upper"),
            iron_door_lower: iron_door,
            iron_door_upper: prop(iron_door, "half", "upper"),
            iron_door_w_lower: prop(iron_door, "facing", "west"),
            iron_door_w_upper: prop2(iron_door, "facing", "west", "half", "upper"),
            stone_button_n: prop(btn, "facing", "north"),
            stone_button_s: prop(btn, "facing", "south"),
            bars_w: prop(bars, "west", "true"),
            bars_e: prop(bars, "east", "true"),
            bars_ew: prop2(bars, "east", "true", "west", "true"),
            bars_ns: prop2(bars, "north", "true", "south", "true"),
            bars_nse: prop3(bars, "north", "true", "south", "true", "east", "true"),
            fence_we: prop2(fence, "west", "true", "east", "true"),
            fence_ns: prop2(fence, "north", "true", "south", "true"),
            fence_ne: prop2(fence, "north", "true", "east", "true"),
            fence_se: prop2(fence, "south", "true", "east", "true"),
            fence_nw: prop2(fence, "north", "true", "west", "true"),
            fence_sw: prop2(fence, "south", "true", "west", "true"),
            fence_e: prop(fence, "east", "true"),
            fence_w: prop(fence, "west", "true"),
            fence_nswe: prop(prop3(fence, "north", "true", "south", "true", "west", "true"), "east", "true"),
            ladder_s: prop(ladder, "facing", "south"),
            ladder_w: prop(ladder, "facing", "west"),
            torch: def("minecraft:torch"),
            wall_torch_def: wt,
            wall_torch_n: prop(wt, "facing", "north"),
            wall_torch_s: prop(wt, "facing", "south"),
            wall_torch_e: prop(wt, "facing", "east"),
            wall_torch_w: prop(wt, "facing", "west"),
            frame_n: mk_frame("north"),
            frame_s: mk_frame("south"),
            frame_e: mk_frame("east"),
            frame_w: mk_frame("west"),
            end_portal: def("minecraft:end_portal"),
        }
    })
}

fn smooth_stone_box(w: &mut PieceWriter<'_>, x0: i32, y0: i32, z0: i32, x1: i32, y1: i32, z1: i32, skip_air: bool, rng: &mut impl Rng) {
    let p = pal();
    let ca = common_blocks().cave_air;
    w.generate_box_with(x0, y0, z0, x1, y1, z1, skip_air, rng, |nf, _, _, _, is_edge| {
        if is_edge {
            let s = nf();
            if s < 0.2 {
                p.cracked_stone_bricks
            } else if s < 0.5 {
                p.mossy_stone_bricks
            } else if s < 0.55 {
                p.infested_stone_bricks
            } else {
                p.stone_bricks
            }
        } else {
            ca
        }
    });
}

fn place_small_door(w: &mut PieceWriter<'_>, door: SmallDoor, fx: i32, fy: i32, fz: i32) {
    let p = pal();
    let ca = common_blocks().cave_air;
    match door {
        SmallDoor::Opening => w.generate_box(fx, fy, fz, fx + 2, fy + 2, fz, ca, ca, false),
        SmallDoor::WoodDoor => {
            w.place_block(p.stone_bricks, fx, fy, fz);
            w.place_block(p.stone_bricks, fx, fy + 1, fz);
            w.place_block(p.stone_bricks, fx, fy + 2, fz);
            w.place_block(p.stone_bricks, fx + 1, fy + 2, fz);
            w.place_block(p.stone_bricks, fx + 2, fy + 2, fz);
            w.place_block(p.stone_bricks, fx + 2, fy + 1, fz);
            w.place_block(p.stone_bricks, fx + 2, fy, fz);
            w.place_block(p.oak_door_lower, fx + 1, fy, fz);
            w.place_block(p.oak_door_upper, fx + 1, fy + 1, fz);
        }
        SmallDoor::Grates => {
            w.place_block(ca, fx + 1, fy, fz);
            w.place_block(ca, fx + 1, fy + 1, fz);
            w.place_block(p.bars_w, fx, fy, fz);
            w.place_block(p.bars_w, fx, fy + 1, fz);
            w.place_block(p.bars_ew, fx, fy + 2, fz);
            w.place_block(p.bars_ew, fx + 1, fy + 2, fz);
            w.place_block(p.bars_ew, fx + 2, fy + 2, fz);
            w.place_block(p.bars_e, fx + 2, fy + 1, fz);
            w.place_block(p.bars_e, fx + 2, fy, fz);
        }
        SmallDoor::IronDoor => {
            w.place_block(p.stone_bricks, fx, fy, fz);
            w.place_block(p.stone_bricks, fx, fy + 1, fz);
            w.place_block(p.stone_bricks, fx, fy + 2, fz);
            w.place_block(p.stone_bricks, fx + 1, fy + 2, fz);
            w.place_block(p.stone_bricks, fx + 2, fy + 2, fz);
            w.place_block(p.stone_bricks, fx + 2, fy + 1, fz);
            w.place_block(p.stone_bricks, fx + 2, fy, fz);
            w.place_block(p.iron_door_lower, fx + 1, fy, fz);
            w.place_block(p.iron_door_upper, fx + 1, fy + 1, fz);
            w.place_block(p.stone_button_n, fx + 2, fy + 1, fz + 1);
            w.place_block(p.stone_button_s, fx + 2, fy + 1, fz - 1);
        }
    }
}

impl StrongholdPiece {
    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut impl Rng) {
        let p = pal();
        let ca = common_blocks().cave_air;
        let lava = common_blocks().lava;
        let water = common_blocks().water;
        let mut w = PieceWriter::new(self.ob, chunk_bb, world);

        match self.kind {
            StrongholdKind::Straight { left_child, right_child } => {
                smooth_stone_box(&mut w, 0, 0, 0, 4, 4, 6, true, rng);
                place_small_door(&mut w, self.entry_door, 1, 1, 0);
                place_small_door(&mut w, SmallDoor::Opening, 1, 1, 6);
                w.maybe_place_block(rng, 0.1, p.wall_torch_e, 1, 2, 1);
                w.maybe_place_block(rng, 0.1, p.wall_torch_w, 3, 2, 1);
                w.maybe_place_block(rng, 0.1, p.wall_torch_e, 1, 2, 5);
                w.maybe_place_block(rng, 0.1, p.wall_torch_w, 3, 2, 5);
                if left_child {
                    w.generate_box(0, 1, 2, 0, 3, 4, ca, ca, false);
                }
                if right_child {
                    w.generate_box(4, 1, 2, 4, 3, 4, ca, ca, false);
                }
            }
            StrongholdKind::PrisonHall => {
                smooth_stone_box(&mut w, 0, 0, 0, 8, 4, 10, true, rng);
                place_small_door(&mut w, self.entry_door, 1, 1, 0);
                w.generate_box(1, 1, 10, 3, 3, 10, ca, ca, false);
                smooth_stone_box(&mut w, 4, 1, 1, 4, 3, 1, false, rng);
                smooth_stone_box(&mut w, 4, 1, 3, 4, 3, 3, false, rng);
                smooth_stone_box(&mut w, 4, 1, 7, 4, 3, 7, false, rng);
                smooth_stone_box(&mut w, 4, 1, 9, 4, 3, 9, false, rng);
                for y in 1..=3 {
                    w.place_block(p.bars_ns, 4, y, 4);
                    w.place_block(p.bars_nse, 4, y, 5);
                    w.place_block(p.bars_ns, 4, y, 6);
                    w.place_block(p.bars_ew, 5, y, 5);
                    w.place_block(p.bars_ew, 6, y, 5);
                    w.place_block(p.bars_ew, 7, y, 5);
                }
                w.place_block(p.bars_ns, 4, 3, 2);
                w.place_block(p.bars_ns, 4, 3, 8);
                w.place_block(p.iron_door_w_lower, 4, 1, 2);
                w.place_block(p.iron_door_w_upper, 4, 2, 2);
                w.place_block(p.iron_door_w_lower, 4, 1, 8);
                w.place_block(p.iron_door_w_upper, 4, 2, 8);
            }
            StrongholdKind::LeftTurn => {
                smooth_stone_box(&mut w, 0, 0, 0, 4, 4, 4, true, rng);
                place_small_door(&mut w, self.entry_door, 1, 1, 0);
                if matches!(self.ob.orientation, Some(Dir::North | Dir::East)) {
                    w.generate_box(0, 1, 1, 0, 3, 3, ca, ca, false);
                } else {
                    w.generate_box(4, 1, 1, 4, 3, 3, ca, ca, false);
                }
            }
            StrongholdKind::RightTurn => {
                smooth_stone_box(&mut w, 0, 0, 0, 4, 4, 4, true, rng);
                place_small_door(&mut w, self.entry_door, 1, 1, 0);
                if matches!(self.ob.orientation, Some(Dir::North | Dir::East)) {
                    w.generate_box(4, 1, 1, 4, 3, 3, ca, ca, false);
                } else {
                    w.generate_box(0, 1, 1, 0, 3, 3, ca, ca, false);
                }
            }
            StrongholdKind::RoomCrossing { room_type } => {
                smooth_stone_box(&mut w, 0, 0, 0, 10, 6, 10, true, rng);
                place_small_door(&mut w, self.entry_door, 4, 1, 0);
                w.generate_box(4, 1, 10, 6, 3, 10, ca, ca, false);
                w.generate_box(0, 1, 4, 0, 3, 6, ca, ca, false);
                w.generate_box(10, 1, 4, 10, 3, 6, ca, ca, false);
                match room_type {
                    0 => {
                        for y in 1..=3 { w.place_block(p.stone_bricks, 5, y, 5); }
                        w.place_block(p.wall_torch_w, 4, 3, 5);
                        w.place_block(p.wall_torch_e, 6, 3, 5);
                        w.place_block(p.wall_torch_s, 5, 3, 4);
                        w.place_block(p.wall_torch_n, 5, 3, 6);
                        for &(x, z) in &[(4, 4), (4, 5), (4, 6), (6, 4), (6, 5), (6, 6), (5, 4), (5, 6)] {
                            w.place_block(p.smooth_stone_slab, x, 1, z);
                        }
                    }
                    1 => {
                        for i in 0..5 {
                            w.place_block(p.stone_bricks, 3, 1, 3 + i);
                            w.place_block(p.stone_bricks, 7, 1, 3 + i);
                            w.place_block(p.stone_bricks, 3 + i, 1, 3);
                            w.place_block(p.stone_bricks, 3 + i, 1, 7);
                        }
                        for y in 1..=3 { w.place_block(p.stone_bricks, 5, y, 5); }
                        w.place_block(water, 5, 4, 5);
                    }
                    2 => {
                        for z in 1..=9 {
                            w.place_block(p.cobblestone, 1, 3, z);
                            w.place_block(p.cobblestone, 9, 3, z);
                        }
                        for x in 1..=9 {
                            w.place_block(p.cobblestone, x, 3, 1);
                            w.place_block(p.cobblestone, x, 3, 9);
                        }
                        for &(x, y, z) in &[
                            (5, 1, 4), (5, 1, 6), (5, 3, 4), (5, 3, 6),
                            (4, 1, 5), (6, 1, 5), (4, 3, 5), (6, 3, 5),
                        ] {
                            w.place_block(p.cobblestone, x, y, z);
                        }
                        for y in 1..=3 {
                            w.place_block(p.cobblestone, 4, y, 4);
                            w.place_block(p.cobblestone, 6, y, 4);
                            w.place_block(p.cobblestone, 4, y, 6);
                            w.place_block(p.cobblestone, 6, y, 6);
                        }
                        w.place_block(p.wall_torch_def, 5, 3, 5);
                        for z in 2..=8 {
                            w.place_block(p.oak_planks, 2, 3, z);
                            w.place_block(p.oak_planks, 3, 3, z);
                            if z <= 3 || z >= 7 {
                                w.place_block(p.oak_planks, 4, 3, z);
                                w.place_block(p.oak_planks, 5, 3, z);
                                w.place_block(p.oak_planks, 6, 3, z);
                            }
                            w.place_block(p.oak_planks, 7, 3, z);
                            w.place_block(p.oak_planks, 8, 3, z);
                        }
                        for y in 1..=3 { w.place_block(p.ladder_w, 9, y, 3); }
                        w.create_chest(rng, 3, 4, 8, "minecraft:chests/stronghold_crossing");
                    }
                    _ => {}
                }
            }
            StrongholdKind::StraightStairsDown => {
                smooth_stone_box(&mut w, 0, 0, 0, 4, 10, 7, true, rng);
                place_small_door(&mut w, self.entry_door, 1, 7, 0);
                place_small_door(&mut w, SmallDoor::Opening, 1, 1, 7);
                for i in 0..6 {
                    for x in 1..=3 {
                        w.place_block(p.cobble_stairs_s, x, 6 - i, 1 + i);
                    }
                    if i < 5 {
                        for x in 1..=3 {
                            w.place_block(p.stone_bricks, x, 5 - i, 1 + i);
                        }
                    }
                }
            }
            StrongholdKind::StairsDown { .. } => {
                smooth_stone_box(&mut w, 0, 0, 0, 4, 10, 4, true, rng);
                place_small_door(&mut w, self.entry_door, 1, 7, 0);
                place_small_door(&mut w, SmallDoor::Opening, 1, 1, 4);
                let steps = [
                    (p.stone_bricks, 2, 6, 1), (p.stone_bricks, 1, 5, 1), (p.smooth_stone_slab, 1, 6, 1),
                    (p.stone_bricks, 1, 5, 2), (p.stone_bricks, 1, 4, 3), (p.smooth_stone_slab, 1, 5, 3),
                    (p.stone_bricks, 2, 4, 3), (p.stone_bricks, 3, 3, 3), (p.smooth_stone_slab, 3, 4, 3),
                    (p.stone_bricks, 3, 3, 2), (p.stone_bricks, 3, 2, 1), (p.smooth_stone_slab, 3, 3, 1),
                    (p.stone_bricks, 2, 2, 1), (p.stone_bricks, 1, 1, 1), (p.smooth_stone_slab, 1, 2, 1),
                    (p.stone_bricks, 1, 1, 2), (p.smooth_stone_slab, 1, 1, 3),
                ];
                for (st, x, y, z) in steps {
                    w.place_block(st, x, y, z);
                }
            }
            StrongholdKind::FiveCrossing { left_low, left_high, right_low, right_high } => {
                smooth_stone_box(&mut w, 0, 0, 0, 9, 8, 10, true, rng);
                place_small_door(&mut w, self.entry_door, 4, 3, 0);
                if left_low { w.generate_box(0, 3, 1, 0, 5, 3, ca, ca, false); }
                if right_low { w.generate_box(9, 3, 1, 9, 5, 3, ca, ca, false); }
                if left_high { w.generate_box(0, 5, 7, 0, 7, 9, ca, ca, false); }
                if right_high { w.generate_box(9, 5, 7, 9, 7, 9, ca, ca, false); }
                w.generate_box(5, 1, 10, 7, 3, 10, ca, ca, false);
                smooth_stone_box(&mut w, 1, 2, 1, 8, 2, 6, false, rng);
                smooth_stone_box(&mut w, 4, 1, 5, 4, 4, 9, false, rng);
                smooth_stone_box(&mut w, 8, 1, 5, 8, 4, 9, false, rng);
                smooth_stone_box(&mut w, 1, 4, 7, 3, 4, 9, false, rng);
                smooth_stone_box(&mut w, 1, 3, 5, 3, 3, 6, false, rng);
                w.generate_box(1, 3, 4, 3, 3, 4, p.smooth_stone_slab, p.smooth_stone_slab, false);
                w.generate_box(1, 4, 6, 3, 4, 6, p.smooth_stone_slab, p.smooth_stone_slab, false);
                smooth_stone_box(&mut w, 5, 1, 7, 7, 1, 8, false, rng);
                w.generate_box(5, 1, 9, 7, 1, 9, p.smooth_stone_slab, p.smooth_stone_slab, false);
                w.generate_box(5, 2, 7, 7, 2, 7, p.smooth_stone_slab, p.smooth_stone_slab, false);
                w.generate_box(4, 5, 7, 4, 5, 9, p.smooth_stone_slab, p.smooth_stone_slab, false);
                w.generate_box(8, 5, 7, 8, 5, 9, p.smooth_stone_slab, p.smooth_stone_slab, false);
                w.generate_box(5, 5, 7, 7, 5, 9, p.smooth_stone_double_slab, p.smooth_stone_double_slab, false);
                w.place_block(p.wall_torch_s, 6, 5, 6);
            }
            StrongholdKind::ChestCorridor => {
                smooth_stone_box(&mut w, 0, 0, 0, 4, 4, 6, true, rng);
                place_small_door(&mut w, self.entry_door, 1, 1, 0);
                place_small_door(&mut w, SmallDoor::Opening, 1, 1, 6);
                w.generate_box(3, 1, 2, 3, 1, 4, p.stone_bricks, p.stone_bricks, false);
                w.place_block(p.stone_brick_slab, 3, 1, 1);
                w.place_block(p.stone_brick_slab, 3, 1, 5);
                w.place_block(p.stone_brick_slab, 3, 2, 2);
                w.place_block(p.stone_brick_slab, 3, 2, 4);
                for z in 2..=4 { w.place_block(p.stone_brick_slab, 2, 1, z); }
                w.create_chest(rng, 3, 2, 3, "minecraft:chests/stronghold_corridor");
            }
            StrongholdKind::Library { is_tall } => {
                let h = if is_tall { 11 } else { 6 };
                smooth_stone_box(&mut w, 0, 0, 0, 13, h - 1, 14, true, rng);
                place_small_door(&mut w, self.entry_door, 4, 1, 0);
                for y in 1..=4 {
                    for x in 2..=11 {
                        for z in 1..=13 {
                            if rng.next_float() <= 0.07 {
                                w.place_block(p.cobweb, x, y, z);
                            }
                        }
                    }
                }
                for d in 1..=13 {
                    if (d - 1) % 4 == 0 {
                        w.generate_box(1, 1, d, 1, 4, d, p.oak_planks, p.oak_planks, false);
                        w.generate_box(12, 1, d, 12, 4, d, p.oak_planks, p.oak_planks, false);
                        w.place_block(p.wall_torch_e, 2, 3, d);
                        w.place_block(p.wall_torch_w, 11, 3, d);
                        if is_tall {
                            w.generate_box(1, 6, d, 1, 9, d, p.oak_planks, p.oak_planks, false);
                            w.generate_box(12, 6, d, 12, 9, d, p.oak_planks, p.oak_planks, false);
                        }
                    } else {
                        w.generate_box(1, 1, d, 1, 4, d, p.bookshelf, p.bookshelf, false);
                        w.generate_box(12, 1, d, 12, 4, d, p.bookshelf, p.bookshelf, false);
                        if is_tall {
                            w.generate_box(1, 6, d, 1, 9, d, p.bookshelf, p.bookshelf, false);
                            w.generate_box(12, 6, d, 12, 9, d, p.bookshelf, p.bookshelf, false);
                        }
                    }
                }
                for d in (3..12).step_by(2) {
                    w.generate_box(3, 1, d, 4, 3, d, p.bookshelf, p.bookshelf, false);
                    w.generate_box(6, 1, d, 7, 3, d, p.bookshelf, p.bookshelf, false);
                    w.generate_box(9, 1, d, 10, 3, d, p.bookshelf, p.bookshelf, false);
                }
                if is_tall {
                    w.generate_box(1, 5, 1, 3, 5, 13, p.oak_planks, p.oak_planks, false);
                    w.generate_box(10, 5, 1, 12, 5, 13, p.oak_planks, p.oak_planks, false);
                    w.generate_box(4, 5, 1, 9, 5, 2, p.oak_planks, p.oak_planks, false);
                    w.generate_box(4, 5, 12, 9, 5, 13, p.oak_planks, p.oak_planks, false);
                    w.place_block(p.oak_planks, 9, 5, 11);
                    w.place_block(p.oak_planks, 8, 5, 11);
                    w.place_block(p.oak_planks, 9, 5, 10);
                    w.generate_box(3, 6, 3, 3, 6, 11, p.fence_ns, p.fence_ns, false);
                    w.generate_box(10, 6, 3, 10, 6, 9, p.fence_ns, p.fence_ns, false);
                    w.generate_box(4, 6, 2, 9, 6, 2, p.fence_we, p.fence_we, false);
                    w.generate_box(4, 6, 12, 7, 6, 12, p.fence_we, p.fence_we, false);
                    w.place_block(p.fence_ne, 3, 6, 2);
                    w.place_block(p.fence_se, 3, 6, 12);
                    w.place_block(p.fence_nw, 10, 6, 2);
                    for i in 0..=2 {
                        w.place_block(p.fence_sw, 8 + i, 6, 12 - i);
                        if i != 2 {
                            w.place_block(p.fence_ne, 8 + i, 6, 11 - i);
                        }
                    }
                    for y in 1..=7 { w.place_block(p.ladder_s, 10, y, 13); }
                    w.place_block(p.fence_e, 6, 9, 7);
                    w.place_block(p.fence_w, 7, 9, 7);
                    w.place_block(p.fence_e, 6, 8, 7);
                    w.place_block(p.fence_w, 7, 8, 7);
                    w.place_block(p.fence_nswe, 6, 7, 7);
                    w.place_block(p.fence_nswe, 7, 7, 7);
                    w.place_block(p.fence_e, 5, 7, 7);
                    w.place_block(p.fence_w, 8, 7, 7);
                    w.place_block(p.fence_ne, 6, 7, 6);
                    w.place_block(p.fence_se, 6, 7, 8);
                    w.place_block(p.fence_nw, 7, 7, 6);
                    w.place_block(p.fence_sw, 7, 7, 8);
                    for &(x, z) in &[(5, 7), (8, 7), (6, 6), (6, 8), (7, 6), (7, 8)] {
                        w.place_block(p.torch, x, 8, z);
                    }
                }
                w.create_chest(rng, 3, 3, 5, "minecraft:chests/stronghold_library");
                if is_tall {
                    w.place_block(ca, 12, 9, 1);
                    w.create_chest(rng, 12, 8, 1, "minecraft:chests/stronghold_library");
                }
            }
            StrongholdKind::PortalRoom => {
                smooth_stone_box(&mut w, 0, 0, 0, 10, 7, 15, false, rng);
                place_small_door(&mut w, SmallDoor::Grates, 4, 1, 0);
                smooth_stone_box(&mut w, 1, 6, 1, 1, 6, 14, false, rng);
                smooth_stone_box(&mut w, 9, 6, 1, 9, 6, 14, false, rng);
                smooth_stone_box(&mut w, 2, 6, 1, 8, 6, 2, false, rng);
                smooth_stone_box(&mut w, 2, 6, 14, 8, 6, 14, false, rng);
                smooth_stone_box(&mut w, 1, 1, 1, 2, 1, 4, false, rng);
                smooth_stone_box(&mut w, 8, 1, 1, 9, 1, 4, false, rng);
                w.generate_box(1, 1, 1, 1, 1, 3, lava, lava, false);
                w.generate_box(9, 1, 1, 9, 1, 3, lava, lava, false);
                smooth_stone_box(&mut w, 3, 1, 8, 7, 1, 12, false, rng);
                w.generate_box(4, 1, 9, 6, 1, 11, lava, lava, false);
                for z in (3..14).step_by(2) {
                    w.generate_box(0, 3, z, 0, 4, z, p.bars_ns, p.bars_ns, false);
                    w.generate_box(10, 3, z, 10, 4, z, p.bars_ns, p.bars_ns, false);
                }
                for x in (2..9).step_by(2) {
                    w.generate_box(x, 3, 15, x, 4, 15, p.bars_ew, p.bars_ew, false);
                }
                smooth_stone_box(&mut w, 4, 1, 5, 6, 1, 7, false, rng);
                smooth_stone_box(&mut w, 4, 2, 6, 6, 2, 7, false, rng);
                smooth_stone_box(&mut w, 4, 3, 7, 6, 3, 7, false, rng);
                for x in 4..=6 {
                    w.place_block(p.stone_brick_stairs_n, x, 1, 4);
                    w.place_block(p.stone_brick_stairs_n, x, 2, 5);
                    w.place_block(p.stone_brick_stairs_n, x, 3, 6);
                }
                let mut eyes = [false; 12];
                let mut all_eyes = true;
                for e in &mut eyes {
                    *e = rng.next_float() > 0.9;
                    all_eyes &= *e;
                }
                w.place_block(p.frame_n[eyes[0] as usize], 4, 3, 8);
                w.place_block(p.frame_n[eyes[1] as usize], 5, 3, 8);
                w.place_block(p.frame_n[eyes[2] as usize], 6, 3, 8);
                w.place_block(p.frame_s[eyes[3] as usize], 4, 3, 12);
                w.place_block(p.frame_s[eyes[4] as usize], 5, 3, 12);
                w.place_block(p.frame_s[eyes[5] as usize], 6, 3, 12);
                w.place_block(p.frame_e[eyes[6] as usize], 3, 3, 9);
                w.place_block(p.frame_e[eyes[7] as usize], 3, 3, 10);
                w.place_block(p.frame_e[eyes[8] as usize], 3, 3, 11);
                w.place_block(p.frame_w[eyes[9] as usize], 7, 3, 9);
                w.place_block(p.frame_w[eyes[10] as usize], 7, 3, 10);
                w.place_block(p.frame_w[eyes[11] as usize], 7, 3, 11);
                if all_eyes {
                    for z in 9..=11 {
                        for x in 4..=6 {
                            w.place_block(p.end_portal, x, 3, z);
                        }
                    }
                }
                w.create_spawner(5, 3, 6, "minecraft:silverfish");
            }
            StrongholdKind::FillerCorridor { steps } => {
                for i in 0..steps {
                    for x in 0..=4 {
                        w.place_block(p.stone_bricks, x, 0, i);
                        w.place_block(p.stone_bricks, x, 4, i);
                    }
                    for y in 1..=3 {
                        w.place_block(p.stone_bricks, 0, y, i);
                        w.place_block(ca, 1, y, i);
                        w.place_block(ca, 2, y, i);
                        w.place_block(ca, 3, y, i);
                        w.place_block(p.stone_bricks, 4, y, i);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Thread-safe Stronghold piece tree builder (zero global mutable state)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum PieceTypeId {
    Straight,
    PrisonHall,
    LeftTurn,
    RightTurn,
    RoomCrossing,
    StraightStairsDown,
    StairsDown,
    FiveCrossing,
    ChestCorridor,
    Library,
    PortalRoom,
}

#[derive(Clone, Copy)]
struct WeightEntry {
    id: PieceTypeId,
    weight: i32,
    place_count: i32,
    max_place_count: i32,
}

impl WeightEntry {
    fn do_place(&self, depth: i32) -> bool {
        let base = self.max_place_count == 0 || self.place_count < self.max_place_count;
        match self.id {
            PieceTypeId::Library => base && depth > 4,
            PieceTypeId::PortalRoom => base && depth > 5,
            _ => base,
        }
    }
    fn is_valid(&self) -> bool {
        self.max_place_count == 0 || self.place_count < self.max_place_count
    }
}

const DEFAULT_WEIGHTS: [WeightEntry; 11] = [
    WeightEntry { id: PieceTypeId::Straight, weight: 40, place_count: 0, max_place_count: 0 },
    WeightEntry { id: PieceTypeId::PrisonHall, weight: 5, place_count: 0, max_place_count: 5 },
    WeightEntry { id: PieceTypeId::LeftTurn, weight: 20, place_count: 0, max_place_count: 0 },
    WeightEntry { id: PieceTypeId::RightTurn, weight: 20, place_count: 0, max_place_count: 0 },
    WeightEntry { id: PieceTypeId::RoomCrossing, weight: 10, place_count: 0, max_place_count: 6 },
    WeightEntry { id: PieceTypeId::StraightStairsDown, weight: 5, place_count: 0, max_place_count: 5 },
    WeightEntry { id: PieceTypeId::StairsDown, weight: 5, place_count: 0, max_place_count: 5 },
    WeightEntry { id: PieceTypeId::FiveCrossing, weight: 5, place_count: 0, max_place_count: 4 },
    WeightEntry { id: PieceTypeId::ChestCorridor, weight: 5, place_count: 0, max_place_count: 4 },
    WeightEntry { id: PieceTypeId::Library, weight: 10, place_count: 0, max_place_count: 2 },
    WeightEntry { id: PieceTypeId::PortalRoom, weight: 20, place_count: 0, max_place_count: 1 },
];

struct StrongholdGen {
    weights: Vec<WeightEntry>,
    imposed: Option<PieceTypeId>,
    total_weight: i32,
    previous_piece: Option<PieceTypeId>,
    portal_room_idx: Option<usize>,
    pieces: Vec<StrongholdPiece>,
    pending: Vec<usize>,
    start_bb: BoundingBox,
}

fn random_small_door(rng: &mut impl Rng) -> SmallDoor {
    match rng.next_int_bound(5) {
        2 => SmallDoor::WoodDoor,
        3 => SmallDoor::Grates,
        4 => SmallDoor::IronDoor,
        _ => SmallDoor::Opening,
    }
}

fn is_ok_box(bb: BoundingBox) -> bool {
    bb.min_y > 10
}

impl StrongholdGen {
    fn find_collision(&self, bb: BoundingBox) -> Option<usize> {
        self.pieces.iter().position(|p| p.ob.bb.intersects(bb))
    }

    fn update_weight(&mut self) -> bool {
        let mut any = false;
        self.total_weight = 0;
        for w in &self.weights {
            if w.max_place_count > 0 && w.place_count < w.max_place_count {
                any = true;
            }
            self.total_weight += w.weight;
        }
        any
    }

    #[allow(clippy::too_many_arguments)]
    fn create_piece(&self, id: PieceTypeId, rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir, depth: i32) -> Option<StrongholdPiece> {
        let try_box = |ox, oy, oz, sx, sy, sz| {
            let bb = BoundingBox::orient_box(fx, fy, fz, ox, oy, oz, sx, sy, sz, dir);
            if is_ok_box(bb) && self.find_collision(bb).is_none() { Some(bb) } else { None }
        };
        let (bb, entry_door, kind) = match id {
            PieceTypeId::Straight => {
                let bb = try_box(-1, -1, 0, 5, 5, 7)?;
                let ed = random_small_door(rng);
                let lc = rng.next_int_bound(2) == 0;
                let rc = rng.next_int_bound(2) == 0;
                (bb, ed, StrongholdKind::Straight { left_child: lc, right_child: rc })
            }
            PieceTypeId::PrisonHall => {
                let bb = try_box(-1, -1, 0, 9, 5, 11)?;
                (bb, random_small_door(rng), StrongholdKind::PrisonHall)
            }
            PieceTypeId::LeftTurn => {
                let bb = try_box(-1, -1, 0, 5, 5, 5)?;
                (bb, random_small_door(rng), StrongholdKind::LeftTurn)
            }
            PieceTypeId::RightTurn => {
                let bb = try_box(-1, -1, 0, 5, 5, 5)?;
                (bb, random_small_door(rng), StrongholdKind::RightTurn)
            }
            PieceTypeId::RoomCrossing => {
                let bb = try_box(-4, -1, 0, 11, 7, 11)?;
                let ed = random_small_door(rng);
                let rt = rng.next_int_bound(5);
                (bb, ed, StrongholdKind::RoomCrossing { room_type: rt })
            }
            PieceTypeId::StraightStairsDown => {
                let bb = try_box(-1, -7, 0, 5, 11, 8)?;
                (bb, random_small_door(rng), StrongholdKind::StraightStairsDown)
            }
            PieceTypeId::StairsDown => {
                let bb = try_box(-1, -7, 0, 5, 11, 5)?;
                (bb, random_small_door(rng), StrongholdKind::StairsDown { is_source: false })
            }
            PieceTypeId::FiveCrossing => {
                let bb = try_box(-4, -3, 0, 10, 9, 11)?;
                let ed = random_small_door(rng);
                let ll = rng.next_bool();
                let lh = rng.next_bool();
                let rl = rng.next_bool();
                let rh = rng.next_int_bound(3) > 0;
                (bb, ed, StrongholdKind::FiveCrossing { left_low: ll, left_high: lh, right_low: rl, right_high: rh })
            }
            PieceTypeId::ChestCorridor => {
                let bb = try_box(-1, -1, 0, 5, 5, 7)?;
                (bb, random_small_door(rng), StrongholdKind::ChestCorridor)
            }
            PieceTypeId::Library => {
                let bb = try_box(-4, -1, 0, 14, 11, 15).or_else(|| try_box(-4, -1, 0, 14, 6, 15))?;
                let is_tall = bb.y_span() > 6;
                (bb, random_small_door(rng), StrongholdKind::Library { is_tall })
            }
            PieceTypeId::PortalRoom => {
                let bb = try_box(-4, -1, 0, 11, 8, 16)?;
                (bb, SmallDoor::Opening, StrongholdKind::PortalRoom)
            }
        };
        Some(StrongholdPiece { gen_depth: depth, ob: OrientedBox::new(bb, Some(dir)), entry_door, kind })
    }

    fn find_filler_box(&self, fx: i32, fy: i32, fz: i32, dir: Dir) -> Option<BoundingBox> {
        let bb = BoundingBox::orient_box(fx, fy, fz, -1, -1, 0, 5, 5, 4, dir);
        let hit_idx = self.find_collision(bb)?;
        let hit_bb = self.pieces[hit_idx].ob.bb;
        if hit_bb.min_y == bb.min_y {
            for depth in (1..=2).rev() {
                let b2 = BoundingBox::orient_box(fx, fy, fz, -1, -1, 0, 5, 5, depth, dir);
                if !hit_bb.intersects(b2) {
                    return Some(BoundingBox::orient_box(fx, fy, fz, -1, -1, 0, 5, 5, depth + 1, dir));
                }
            }
        }
        None
    }

    fn gen_from_door(&mut self, rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir, depth: i32) -> Option<StrongholdPiece> {
        if !self.update_weight() {
            return None;
        }
        if let Some(imp) = self.imposed.take() {
            if let Some(pc) = self.create_piece(imp, rng, fx, fy, fz, dir, depth) {
                return Some(pc);
            }
        }
        for _ in 0..5 {
            let mut sel = rng.next_int_bound(self.total_weight);
            for i in 0..self.weights.len() {
                sel -= self.weights[i].weight;
                if sel < 0 {
                    let entry = self.weights[i];
                    if !entry.do_place(depth) || Some(entry.id) == self.previous_piece {
                        break;
                    }
                    if let Some(pc) = self.create_piece(entry.id, rng, fx, fy, fz, dir, depth) {
                        self.weights[i].place_count += 1;
                        self.previous_piece = Some(entry.id);
                        if !self.weights[i].is_valid() {
                            self.weights.remove(i);
                        }
                        return Some(pc);
                    }
                }
            }
        }
        let fbb = self.find_filler_box(fx, fy, fz, dir)?;
        if fbb.min_y > 1 {
            let steps = if matches!(dir, Dir::North | Dir::South) { fbb.z_span() } else { fbb.x_span() };
            Some(StrongholdPiece {
                gen_depth: depth,
                ob: OrientedBox::new(fbb, Some(dir)),
                entry_door: SmallDoor::Opening,
                kind: StrongholdKind::FillerCorridor { steps },
            })
        } else {
            None
        }
    }

    fn gen_and_add(&mut self, rng: &mut impl Rng, fx: i32, fy: i32, fz: i32, dir: Dir, depth: i32) {
        if depth > 50 {
            return;
        }
        if (fx - self.start_bb.min_x).abs() <= 112 && (fz - self.start_bb.min_z).abs() <= 112 {
            if let Some(pc) = self.gen_from_door(rng, fx, fy, fz, dir, depth + 1) {
                let idx = self.pieces.len();
                self.pieces.push(pc);
                self.pending.push(idx);
            }
        }
    }

    fn child_forward(&mut self, idx: usize, rng: &mut impl Rng, x_off: i32, y_off: i32) {
        let pc = &self.pieces[idx];
        let bb = pc.ob.bb;
        let depth = pc.gen_depth;
        if let Some(o) = pc.ob.orientation {
            match o {
                Dir::North => self.gen_and_add(rng, bb.min_x + x_off, bb.min_y + y_off, bb.min_z - 1, o, depth),
                Dir::South => self.gen_and_add(rng, bb.min_x + x_off, bb.min_y + y_off, bb.max_z + 1, o, depth),
                Dir::West => self.gen_and_add(rng, bb.min_x - 1, bb.min_y + y_off, bb.min_z + x_off, o, depth),
                Dir::East => self.gen_and_add(rng, bb.max_x + 1, bb.min_y + y_off, bb.min_z + x_off, o, depth),
                _ => {}
            }
        }
    }

    fn child_left(&mut self, idx: usize, rng: &mut impl Rng, y_off: i32, z_off: i32) {
        let pc = &self.pieces[idx];
        let bb = pc.ob.bb;
        let depth = pc.gen_depth;
        if let Some(o) = pc.ob.orientation {
            match o {
                Dir::North | Dir::South => self.gen_and_add(rng, bb.min_x - 1, bb.min_y + y_off, bb.min_z + z_off, Dir::West, depth),
                Dir::West | Dir::East => self.gen_and_add(rng, bb.min_x + z_off, bb.min_y + y_off, bb.min_z - 1, Dir::North, depth),
                _ => {}
            }
        }
    }

    fn child_right(&mut self, idx: usize, rng: &mut impl Rng, y_off: i32, z_off: i32) {
        let pc = &self.pieces[idx];
        let bb = pc.ob.bb;
        let depth = pc.gen_depth;
        if let Some(o) = pc.ob.orientation {
            match o {
                Dir::North | Dir::South => self.gen_and_add(rng, bb.max_x + 1, bb.min_y + y_off, bb.min_z + z_off, Dir::East, depth),
                Dir::West | Dir::East => self.gen_and_add(rng, bb.min_x + z_off, bb.min_y + y_off, bb.max_z + 1, Dir::South, depth),
                _ => {}
            }
        }
    }

    fn add_children(&mut self, idx: usize, rng: &mut impl Rng) {
        let kind = self.pieces[idx].kind;
        let orient = self.pieces[idx].ob.orientation;
        match kind {
            StrongholdKind::StairsDown { is_source } => {
                if is_source {
                    self.imposed = Some(PieceTypeId::FiveCrossing);
                }
                self.child_forward(idx, rng, 1, 1);
            }
            StrongholdKind::Straight { left_child, right_child } => {
                self.child_forward(idx, rng, 1, 1);
                if left_child { self.child_left(idx, rng, 1, 2); }
                if right_child { self.child_right(idx, rng, 1, 2); }
            }
            StrongholdKind::PrisonHall | StrongholdKind::StraightStairsDown | StrongholdKind::ChestCorridor => {
                self.child_forward(idx, rng, 1, 1);
            }
            StrongholdKind::LeftTurn => {
                if matches!(orient, Some(Dir::North | Dir::East)) {
                    self.child_left(idx, rng, 1, 1);
                } else {
                    self.child_right(idx, rng, 1, 1);
                }
            }
            StrongholdKind::RightTurn => {
                if matches!(orient, Some(Dir::North | Dir::East)) {
                    self.child_right(idx, rng, 1, 1);
                } else {
                    self.child_left(idx, rng, 1, 1);
                }
            }
            StrongholdKind::RoomCrossing { .. } => {
                self.child_forward(idx, rng, 4, 1);
                self.child_left(idx, rng, 1, 4);
                self.child_right(idx, rng, 1, 4);
            }
            StrongholdKind::FiveCrossing { left_low, left_high, right_low, right_high } => {
                let (mut za, mut zb) = (3, 5);
                if matches!(orient, Some(Dir::West | Dir::North)) {
                    za = 8 - za;
                    zb = 8 - zb;
                }
                self.child_forward(idx, rng, 5, 1);
                if left_low { self.child_left(idx, rng, za, 1); }
                if left_high { self.child_left(idx, rng, zb, 7); }
                if right_low { self.child_right(idx, rng, za, 1); }
                if right_high { self.child_right(idx, rng, zb, 7); }
            }
            StrongholdKind::PortalRoom => {
                self.portal_room_idx = Some(idx);
            }
            StrongholdKind::Library { .. } | StrongholdKind::FillerCorridor { .. } => {}
        }
    }
}

/// Generate a complete vanilla Stronghold (`StrongholdStructure.generatePieces`).
pub fn generate_stronghold(seed: i64, cx: i32, cz: i32, sea_level: i32, min_y: i32) -> Vec<StructurePiece> {
    let mut tries = 0i64;
    loop {
        let mut rng: Legacy = large_feature_rng(seed.wrapping_add(tries), cx, cz);
        tries += 1;

        let dir = Dir::random_horizontal(&mut rng);
        let start_bb = BoundingBox::make_oriented(cx * 16 + 2, 64, cz * 16 + 2, dir, 5, 11, 5);
        let start = StrongholdPiece {
            gen_depth: 0,
            ob: OrientedBox::new(start_bb, Some(dir)),
            entry_door: SmallDoor::Opening,
            kind: StrongholdKind::StairsDown { is_source: true },
        };
        let mut g = StrongholdGen {
            weights: DEFAULT_WEIGHTS.to_vec(),
            imposed: None,
            total_weight: 0,
            previous_piece: None,
            portal_room_idx: None,
            pieces: vec![start],
            pending: Vec::with_capacity(64),
            start_bb,
        };
        g.add_children(0, &mut rng);
        while !g.pending.is_empty() {
            let pick = rng.next_int_bound(g.pending.len() as i32) as usize;
            let pidx = g.pending.remove(pick);
            g.add_children(pidx, &mut rng);
        }

        if let Some(full_bb) = BoundingBox::encompassing(g.pieces.iter().map(|p| p.ob.bb)) {
            let max_y_lim = sea_level - 10;
            let mut y1_pos = full_bb.y_span() + min_y + 1;
            if y1_pos < max_y_lim {
                y1_pos += rng.next_int_bound(max_y_lim - y1_pos);
            }
            let dy = y1_pos - full_bb.max_y;
            for p in &mut g.pieces {
                p.ob.bb = p.ob.bb.moved(0, dy, 0);
            }
            if g.portal_room_idx.is_some() {
                return g.pieces.into_iter().map(StructurePiece::Stronghold).collect();
            }
        }
        if tries > 1000 {
            return g.pieces.into_iter().map(StructurePiece::Stronghold).collect();
        }
    }
}
