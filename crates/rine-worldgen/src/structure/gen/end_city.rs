//! Vanilla 26.3 End City generator (`EndCityStructure` + `EndCityPieces`).

use rine_protocol::nbt::Tag;

use crate::random::Rng;

use super::super::bundle::{self, TemplateBank};
use super::super::geom::{BoundingBox, Dir, Mirror, Pos, Rotation, template_bounding_box, transform_pos};
use super::super::template::{StructureAccess, StructurePlaceSettings, StructureProcessor, place_template};
use super::{StructurePiece, chest_nbt};

#[derive(Clone, Debug)]
pub struct EndCityPiece {
    pub template_id: String,
    pub pos: Pos,
    pub rotation: Rotation,
    pub overwrite: bool,
    pub gen_depth: i32,
    pub bb: BoundingBox,
}

impl EndCityPiece {
    fn new(tb: &TemplateBank, name: &str, pos: Pos, rotation: Rotation, overwrite: bool) -> Option<Self> {
        let full = format!("minecraft:end_city/{name}");
        let tpl = tb.get(&full)?;
        let bb = template_bounding_box(pos, rotation, (0, 0, 0), Mirror::None, tpl.size);
        Some(Self { template_id: full, pos, rotation, overwrite, gen_depth: 0, bb })
    }

    fn moved(&mut self, dx: i32, dy: i32, dz: i32) {
        self.pos = (self.pos.0 + dx, self.pos.1 + dy, self.pos.2 + dz);
        self.bb = self.bb.moved(dx, dy, dz);
    }

    pub fn place(&self, world: &mut dyn StructureAccess, chunk_bb: BoundingBox, rng: &mut impl Rng) {
        let Some(tpl) = bundle::templates().get(&self.template_id) else {
            return;
        };
        let proc = if self.overwrite {
            StructureProcessor::ignore_structure_blocks()
        } else {
            StructureProcessor::ignore_structure_and_air()
        };
        let settings = StructurePlaceSettings::default()
            .with_rotation(self.rotation)
            .with_bounding_box(chunk_bb)
            .with_ignore_entities(true)
            .add_processor(proc);
        place_template(tpl, world, self.pos, self.pos, &settings, rng);

        // Handle vanilla data markers (`EndCityPiece.handleDataMarker`).
        let b = &rine_data::get().blocks;
        let air = b.default_state("minecraft:air");
        let Some(pal) = tpl.palettes.first() else { return };
        for &m_idx in &pal.data_markers {
            let blk = &pal.blocks[m_idx];
            let Some(Tag::String(marker)) = blk.nbt.as_ref().and_then(|t| t.get("metadata")) else {
                continue;
            };
            let tp = transform_pos(blk.pos, Mirror::None, self.rotation, (0, 0, 0));
            let wp = (self.pos.0 + tp.0, self.pos.1 + tp.1, self.pos.2 + tp.2);
            if marker.starts_with("Chest") {
                let chest_pos = (wp.0, wp.1 - 1, wp.2);
                if chunk_bb.is_inside(chest_pos) {
                    let seed = rng.next_long();
                    world.set_block_entity(chest_pos, chest_nbt("minecraft:chests/end_city_treasure", seed));
                }
            } else if chunk_bb.is_inside(wp) && wp.1 >= world.min_y() && wp.1 < world.max_y() {
                if marker.starts_with("Sentry") {
                    world.set_block(wp, air);
                    let tag = Tag::compound()
                        .with("id", Tag::String("minecraft:shulker".into()))
                        .with("PersistenceRequired", Tag::Byte(1));
                    world.add_entity((wp.0 as f64 + 0.5, wp.1 as f64, wp.2 as f64 + 0.5), tag);
                } else if marker.starts_with("Elytra") {
                    world.set_block(wp, air);
                    let facing = self.rotation.rotate_dir(Dir::South);
                    let facing_id: i8 = match facing {
                        Dir::Down => 0,
                        Dir::Up => 1,
                        Dir::North => 2,
                        Dir::South => 3,
                        Dir::West => 4,
                        Dir::East => 5,
                    };
                    let item = Tag::compound()
                        .with("id", Tag::String("minecraft:elytra".into()))
                        .with("count", Tag::Int(1));
                    let tag = Tag::compound()
                        .with("id", Tag::String("minecraft:item_frame".into()))
                        .with("Facing", Tag::Byte(facing_id))
                        .with("TileX", Tag::Int(wp.0))
                        .with("TileY", Tag::Int(wp.1))
                        .with("TileZ", Tag::Int(wp.2))
                        .with("Item", item);
                    world.add_entity((wp.0 as f64 + 0.5, wp.1 as f64 + 0.5, wp.2 as f64 + 0.5), tag);
                }
            }
        }
    }
}

const TOWER_BRIDGES: [(Rotation, Pos); 4] = [
    (Rotation::None, (1, -1, 0)),
    (Rotation::Cw90, (6, -1, 1)),
    (Rotation::Ccw90, (0, -1, 5)),
    (Rotation::Cw180, (5, -1, 6)),
];

const FAT_TOWER_BRIDGES: [(Rotation, Pos); 4] = [
    (Rotation::None, (4, -1, 0)),
    (Rotation::Cw90, (12, -1, 4)),
    (Rotation::Ccw90, (0, -1, 8)),
    (Rotation::Cw180, (8, -1, 12)),
];

#[derive(Clone, Copy)]
enum SectionGen {
    HouseTower,
    Tower,
    TowerBridge,
    FatTower,
}

struct GenState {
    ship_created: bool,
}

fn add_connected(
    tb: &TemplateBank,
    parent: &EndCityPiece,
    offset: Pos,
    name: &str,
    rot: Rotation,
    overwrite: bool,
) -> Option<EndCityPiece> {
    let mut child = EndCityPiece::new(tb, name, parent.pos, rot, overwrite)?;
    let delta = transform_pos(offset, Mirror::None, parent.rotation, (0, 0, 0));
    child.moved(delta.0, delta.1, delta.2);
    Some(child)
}

fn push_piece(pieces: &mut Vec<EndCityPiece>, p: EndCityPiece) -> usize {
    pieces.push(p);
    pieces.len() - 1
}

fn find_collision(pieces: &[EndCityPiece], bb: BoundingBox) -> Option<&EndCityPiece> {
    pieces.iter().find(|p| p.bb.intersects(bb))
}

fn recursive_children(
    tb: &TemplateBank,
    state: &mut GenState,
    gen: SectionGen,
    gen_depth: i32,
    parent: &EndCityPiece,
    offset: Option<Pos>,
    pieces: &mut Vec<EndCityPiece>,
    rng: &mut impl Rng,
) -> bool {
    if gen_depth > 8 {
        return false;
    }
    let mut child_pieces = Vec::new();
    let ok = match gen {
        SectionGen::HouseTower => gen_house_tower(tb, state, gen_depth, parent, offset.unwrap_or((0, 0, 0)), &mut child_pieces, rng),
        SectionGen::Tower => gen_tower(tb, state, gen_depth, parent, &mut child_pieces, rng),
        SectionGen::TowerBridge => gen_tower_bridge(tb, state, gen_depth, parent, &mut child_pieces, rng),
        SectionGen::FatTower => gen_fat_tower(tb, state, gen_depth, parent, &mut child_pieces, rng),
    };
    if ok {
        let mut collision = false;
        let child_tag = rng.next_int();
        for child in &mut child_pieces {
            child.gen_depth = child_tag;
            if let Some(hit) = find_collision(pieces, child.bb) {
                if hit.gen_depth != parent.gen_depth {
                    collision = true;
                    break;
                }
            }
        }
        if !collision {
            pieces.extend(child_pieces);
            return true;
        }
    }
    false
}

fn gen_house_tower(
    tb: &TemplateBank,
    state: &mut GenState,
    gen_depth: i32,
    parent: &EndCityPiece,
    offset: Pos,
    pieces: &mut Vec<EndCityPiece>,
    rng: &mut impl Rng,
) -> bool {
    if gen_depth > 8 {
        return false;
    }
    let rot = parent.rotation;
    let Some(p0) = add_connected(tb, parent, offset, "base_floor", rot, true) else { return false };
    let mut last = push_piece(pieces, p0);
    let num_floors = rng.next_int_bound(3);
    if num_floors == 0 {
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 4, -1), "base_roof", rot, true) {
            push_piece(pieces, p);
        }
    } else if num_floors == 1 {
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 0, -1), "second_floor_2", rot, false) {
            last = push_piece(pieces, p);
        }
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 8, -1), "second_roof", rot, false) {
            last = push_piece(pieces, p);
        }
        let anchor = pieces[last].clone();
        recursive_children(tb, state, SectionGen::Tower, gen_depth + 1, &anchor, None, pieces, rng);
    } else if num_floors == 2 {
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 0, -1), "second_floor_2", rot, false) {
            last = push_piece(pieces, p);
        }
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 4, -1), "third_floor_2", rot, false) {
            last = push_piece(pieces, p);
        }
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 8, -1), "third_roof", rot, true) {
            last = push_piece(pieces, p);
        }
        let anchor = pieces[last].clone();
        recursive_children(tb, state, SectionGen::Tower, gen_depth + 1, &anchor, None, pieces, rng);
    }
    true
}

fn gen_tower(
    tb: &TemplateBank,
    state: &mut GenState,
    gen_depth: i32,
    parent: &EndCityPiece,
    pieces: &mut Vec<EndCityPiece>,
    rng: &mut impl Rng,
) -> bool {
    let rot = parent.rotation;
    let ox = 3 + rng.next_int_bound(2);
    let oz = 3 + rng.next_int_bound(2);
    let Some(p0) = add_connected(tb, parent, (ox, -3, oz), "tower_base", rot, true) else { return false };
    let mut last = push_piece(pieces, p0);
    if let Some(p) = add_connected(tb, &pieces[last], (0, 7, 0), "tower_piece", rot, true) {
        last = push_piece(pieces, p);
    }
    let mut bridge_idx = if rng.next_int_bound(3) == 0 { Some(last) } else { None };
    let tower_height = 1 + rng.next_int_bound(3);
    for i in 0..tower_height {
        if let Some(p) = add_connected(tb, &pieces[last], (0, 4, 0), "tower_piece", rot, true) {
            last = push_piece(pieces, p);
        }
        if i < tower_height - 1 && rng.next_bool() {
            bridge_idx = Some(last);
        }
    }
    if let Some(b_idx) = bridge_idx {
        let bp = pieces[b_idx].clone();
        for &(brot, boff) in &TOWER_BRIDGES {
            if rng.next_bool() {
                if let Some(bstart) = add_connected(tb, &bp, boff, "bridge_end", rot.rotated(brot), true) {
                    let bsi = push_piece(pieces, bstart);
                    let anchor = pieces[bsi].clone();
                    recursive_children(tb, state, SectionGen::TowerBridge, gen_depth + 1, &anchor, None, pieces, rng);
                }
            }
        }
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 4, -1), "tower_top", rot, true) {
            push_piece(pieces, p);
        }
    } else {
        if gen_depth != 7 {
            let anchor = pieces[last].clone();
            return recursive_children(tb, state, SectionGen::FatTower, gen_depth + 1, &anchor, None, pieces, rng);
        }
        if let Some(p) = add_connected(tb, &pieces[last], (-1, 4, -1), "tower_top", rot, true) {
            push_piece(pieces, p);
        }
    }
    true
}

fn gen_tower_bridge(
    tb: &TemplateBank,
    state: &mut GenState,
    gen_depth: i32,
    parent: &EndCityPiece,
    pieces: &mut Vec<EndCityPiece>,
    rng: &mut impl Rng,
) -> bool {
    let rot = parent.rotation;
    let bridge_len = rng.next_int_bound(4) + 1;
    let Some(mut p0) = add_connected(tb, parent, (0, 0, -4), "bridge_piece", rot, true) else { return false };
    p0.gen_depth = -1;
    let mut last = push_piece(pieces, p0);
    let mut next_y = 0;

    for _ in 0..bridge_len {
        if rng.next_bool() {
            if let Some(p) = add_connected(tb, &pieces[last], (0, next_y, -4), "bridge_piece", rot, true) {
                last = push_piece(pieces, p);
            }
            next_y = 0;
        } else {
            if rng.next_bool() {
                if let Some(p) = add_connected(tb, &pieces[last], (0, next_y, -4), "bridge_steep_stairs", rot, true) {
                    last = push_piece(pieces, p);
                }
            } else if let Some(p) = add_connected(tb, &pieces[last], (0, next_y, -8), "bridge_gentle_stairs", rot, true) {
                last = push_piece(pieces, p);
            }
            next_y = 4;
        }
    }

    if !state.ship_created && rng.next_int_bound((10 - gen_depth).max(1)) == 0 {
        let sx = -8 + rng.next_int_bound(8);
        let sz = -70 + rng.next_int_bound(10);
        if let Some(p) = add_connected(tb, &pieces[last], (sx, next_y, sz), "ship", rot, true) {
            push_piece(pieces, p);
        }
        state.ship_created = true;
    } else {
        let anchor = pieces[last].clone();
        if !recursive_children(tb, state, SectionGen::HouseTower, gen_depth + 1, &anchor, Some((-3, next_y + 1, -11)), pieces, rng) {
            return false;
        }
    }

    if let Some(mut pend) = add_connected(tb, &pieces[last], (4, next_y, 0), "bridge_end", rot.rotated(Rotation::Cw180), true) {
        pend.gen_depth = -1;
        push_piece(pieces, pend);
    }
    true
}

fn gen_fat_tower(
    tb: &TemplateBank,
    state: &mut GenState,
    gen_depth: i32,
    parent: &EndCityPiece,
    pieces: &mut Vec<EndCityPiece>,
    rng: &mut impl Rng,
) -> bool {
    let rot = parent.rotation;
    let Some(p0) = add_connected(tb, parent, (-3, 4, -3), "fat_tower_base", rot, true) else { return false };
    let mut last = push_piece(pieces, p0);
    if let Some(p) = add_connected(tb, &pieces[last], (0, 4, 0), "fat_tower_middle", rot, true) {
        last = push_piece(pieces, p);
    }
    for _ in 0..2 {
        if rng.next_int_bound(3) == 0 {
            break;
        }
        if let Some(p) = add_connected(tb, &pieces[last], (0, 8, 0), "fat_tower_middle", rot, true) {
            last = push_piece(pieces, p);
        }
        let mid = pieces[last].clone();
        for &(brot, boff) in &FAT_TOWER_BRIDGES {
            if rng.next_bool() {
                if let Some(bstart) = add_connected(tb, &mid, boff, "bridge_end", rot.rotated(brot), true) {
                    let bsi = push_piece(pieces, bstart);
                    let anchor = pieces[bsi].clone();
                    recursive_children(tb, state, SectionGen::TowerBridge, gen_depth + 1, &anchor, None, pieces, rng);
                }
            }
        }
    }
    if let Some(p) = add_connected(tb, &pieces[last], (-2, 8, -2), "fat_tower_top", rot, true) {
        push_piece(pieces, p);
    }
    true
}

/// Generate all pieces for an End City (`EndCityPieces.startHouseTower`).
pub fn generate_end_city(origin: Pos, rotation: Rotation, rng: &mut impl Rng) -> Vec<StructurePiece> {
    let tb = bundle::templates();
    let mut state = GenState { ship_created: false };
    let mut pieces = Vec::with_capacity(32);
    let Some(p0) = EndCityPiece::new(tb, "base_floor", origin, rotation, true) else {
        return Vec::new();
    };
    let mut last = push_piece(&mut pieces, p0);
    if let Some(p) = add_connected(tb, &pieces[last], (-1, 0, -1), "second_floor_1", rotation, false) {
        last = push_piece(&mut pieces, p);
    }
    if let Some(p) = add_connected(tb, &pieces[last], (-1, 4, -1), "third_floor_1", rotation, false) {
        last = push_piece(&mut pieces, p);
    }
    if let Some(p) = add_connected(tb, &pieces[last], (-1, 8, -1), "third_roof", rotation, true) {
        last = push_piece(&mut pieces, p);
    }
    let anchor = pieces[last].clone();
    recursive_children(tb, &mut state, SectionGen::Tower, 1, &anchor, None, &mut pieces, rng);
    pieces.into_iter().map(StructurePiece::EndCity).collect()
}
