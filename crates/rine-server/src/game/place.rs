//! Block placement rules and block interaction.
//!
//! Placement follows vanilla `getStateForPlacement` closely enough for the
//! common blocks. Face ids are the protocol directions: 0 down, 1 up,
//! 2 north(-z), 3 south(+z), 4 west(-x), 5 east(+x).
//! Player yaw: 0 = south, 90 = west, 180 = north, 270 = east.

use super::entity;
use super::items;
use crate::stack::Stack;
use super::Game;
use rine_data::blocks::{flag, Blocks};
use rine_protocol::BlockPos;

/// Horizontal facing names indexed by `horizontal_dir`.
const H_NAMES: [&str; 4] = ["south", "west", "north", "east"];
/// Horizontal face ids (north, south, west, east).
const HORIZONTAL: [u8; 4] = [2, 3, 4, 5];
/// Two-block plants: `half=lower` at the placed block, `upper` above.
const TALL_PLANTS: [&str; 7] = ["tall_grass", "large_fern", "sunflower", "lilac", "rose_bush", "peony", "pitcher_plant"];
/// Single-block plants that need soil below.
const SMALL_PLANTS: [&str; 26] = [
    "short_grass",
    "fern",
    "dead_bush",
    "dandelion",
    "golden_dandelion",
    "poppy",
    "blue_orchid",
    "allium",
    "azure_bluet",
    "red_tulip",
    "orange_tulip",
    "white_tulip",
    "pink_tulip",
    "oxeye_daisy",
    "cornflower",
    "lily_of_the_valley",
    "wither_rose",
    "torchflower",
    "open_eyeblossom",
    "closed_eyeblossom",
    "bush",
    "firefly_bush",
    "short_dry_grass",
    "tall_dry_grass",
    "cactus_flower",
    "red_shrub",
];

fn blocks() -> &'static Blocks {
    &rine_data::get().blocks
}

fn short(name: &str) -> &str {
    name.strip_prefix("minecraft:").unwrap_or(name)
}

/// Player's horizontal facing index: 0 south, 1 west, 2 north, 3 east.
pub fn horizontal_dir(yaw: f32) -> u8 {
    ((yaw / 90.0).round() as i32 & 3) as u8
}

/// Vanilla `Mth.floor((180 + yaw) * 16 / 360 + 0.5) & 15` for standing signs, banners and heads.
pub fn rotation16(yaw: f32) -> i32 {
    (((yaw + 180.0) * 16.0 / 360.0 + 0.5).floor() as i32).rem_euclid(16)
}

/// Axis of a block placed against `face`.
pub fn axis_for_face(face: u8) -> &'static str {
    match face {
        0 | 1 => "y",
        2 | 3 => "z",
        _ => "x",
    }
}

/// Opposite protocol direction.
pub fn opposite(dir: u8) -> u8 {
    dir ^ 1
}

fn face_name(dir: u8) -> &'static str {
    ["down", "up", "north", "south", "west", "east"][(dir % 6) as usize]
}

fn h_name(h: u8) -> &'static str {
    H_NAMES[(h & 3) as usize]
}

/// Protocol direction (2..5) of a horizontal facing index.
fn h_to_dir(h: u8) -> u8 {
    [3, 4, 2, 5][(h & 3) as usize]
}

fn dir_of_name(name: &str) -> Option<u8> {
    match name {
        "north" => Some(2),
        "south" => Some(3),
        "west" => Some(4),
        "east" => Some(5),
        _ => None,
    }
}

/// Six-way facing for blocks that face the player (pistons, dispensers, observers, barrels).
/// Looking more than 45 degrees up or down picks up or down, otherwise the horizontal
/// direction the player looks at, flipped so the block faces the player.
pub fn look_facing(yaw: f32, pitch: f32) -> u8 {
    if pitch > 45.0 {
        1
    } else if pitch < -45.0 {
        0
    } else {
        opposite(h_to_dir(horizontal_dir(yaw)))
    }
}

/// True when the clicked side puts the new block in the upper half (or the underside was clicked).
pub fn top_half(face: u8, cursor_y: f32) -> bool {
    face == 0 || (face >= 2 && cursor_y > 0.5)
}

fn is_soil(name: &str) -> bool {
    matches!(
        name,
        "grass_block"
            | "dirt"
            | "coarse_dirt"
            | "podzol"
            | "mycelium"
            | "rooted_dirt"
            | "moss_block"
            | "pale_moss_block"
            | "farmland"
            | "mud"
            | "muddy_mangrove_roots"
    )
}

fn is_plant(name: &str) -> bool {
    TALL_PLANTS.contains(&name) || SMALL_PLANTS.contains(&name) || name.ends_with("_sapling")
}

/// Wall variant of a standing banner, head or skull (`oak_banner` -> `oak_wall_banner`).
fn wall_variant(name: &str) -> Option<String> {
    for (suffix, wall) in [("_banner", "_wall_banner"), ("_head", "_wall_head"), ("_skull", "_wall_skull")] {
        if let Some(stem) = name.strip_suffix(suffix) {
            return Some(format!("{stem}{wall}"));
        }
    }
    None
}

/// Blocks that face the player (the front points back toward the placer).
fn faces_player(name: &str) -> bool {
    matches!(
        name,
        "chest"
            | "trapped_chest"
            | "ender_chest"
            | "furnace"
            | "blast_furnace"
            | "smoker"
            | "lectern"
            | "carved_pumpkin"
            | "jack_o_lantern"
            | "beehive"
            | "bee_nest"
            | "loom"
            | "stonecutter"
            | "chiseled_bookshelf"
    ) || name.ends_with("copper_chest")
        || name.ends_with("glazed_terracotta")
        || name.ends_with("_shelf")
        || name.ends_with("copper_golem_statue")
}

/// Short name of the block at `p` (without the `minecraft:` prefix).
fn name_at(w: &super::world::World, p: BlockPos) -> &'static str {
    short(&blocks().block_of(w.get_block(p.x, p.y, p.z)).name)
}

fn state_at(w: &super::world::World, p: BlockPos) -> u16 {
    w.get_block(p.x, p.y, p.z)
}

/// Solid block that can carry a placed block (motion-blocking or full cube).
fn solid(w: &super::world::World, p: BlockPos) -> bool {
    let st = state_at(w, p);
    let b = blocks();
    b.has(st, flag::SOLID) || b.has(st, flag::FULL_CUBE)
}

/// Air or a replaceable block (grass, snow layer, flowers, water-like fluids).
fn free(w: &super::world::World, p: BlockPos) -> bool {
    let st = state_at(w, p);
    let b = blocks();
    b.is_air(st) || b.has(st, flag::REPLACEABLE)
}

fn water(w: &super::world::World, p: BlockPos) -> bool {
    blocks().has(state_at(w, p), flag::WATER)
}

/// Set a property if the block has it (and the value is valid), otherwise return the state unchanged.
fn set(b: &Blocks, st: u16, prop: &str, val: &str) -> u16 {
    b.with_prop(st, prop, val).unwrap_or(st)
}

fn has_prop(b: &Blocks, st: u16, prop: &str) -> bool {
    b.block_of(st).props.iter().any(|p| p.name == prop)
}

/// Plants and crops need suitable ground; cactus and sugar cane have extra rules.
fn ground_ok(w: &super::world::World, pos: BlockPos, name: &str) -> bool {
    let below_pos = pos.offset(0, -1, 0);
    let below = name_at(w, below_pos);
    match name {
        "cactus" => matches!(below, "cactus" | "sand" | "red_sand") && !HORIZONTAL.iter().any(|&d| solid(w, pos.relative(d))),
        "sugar_cane" => {
            below == "sugar_cane"
                || (matches!(below, "sand" | "red_sand" | "dirt" | "grass_block" | "podzol" | "coarse_dirt" | "mud")
                    && HORIZONTAL.iter().any(|&d| water(w, below_pos.relative(d))))
        }
        "dead_bush" | "short_dry_grass" | "tall_dry_grass" => {
            is_soil(below) || matches!(below, "sand" | "red_sand" | "suspicious_sand") || below.ends_with("terracotta")
        }
        "cactus_flower" => {
            matches!(below, "cactus" | "farmland")
                || super::redstone::data::sturdy_center(state_at(w, below_pos), super::redstone::data::UP)
        }
        _ => is_soil(below),
    }
}

const MULTIFACE_BLOCKS: [&str; 3] = ["glow_lichen", "sculk_vein", "resin_clump"];

#[inline]
fn is_multiface(name: &str) -> bool {
    MULTIFACE_BLOCKS.contains(&name)
}

#[inline]
fn is_candle(name: &str) -> bool {
    name == "candle" || name.ends_with("_candle")
}

#[inline]
fn segment_prop(name: &str) -> Option<&'static str> {
    match name {
        "pink_petals" | "wildflowers" => Some("flower_amount"),
        "leaf_litter" => Some("segment_amount"),
        _ => None,
    }
}

#[inline]
fn prop_u8(b: &Blocks, st: u16, prop: &str) -> Option<u8> {
    b.get_prop(st, prop).and_then(|v| v.parse().ok())
}

#[inline]
fn has_any_vacant_face(b: &Blocks, st: u16) -> bool {
    (0..6u8).any(|d| b.get_prop(st, face_name(d)) == Some("false"))
}

/// Vanilla `Direction.orderedByNearest` (returns protocol dir ids: 0=D,1=U,2=N,3=S,4=W,5=E).
fn ordered_by_nearest(yaw: f32, pitch: f32) -> [u8; 6] {
    let p_rad = pitch.to_radians();
    let y_rad = -yaw.to_radians();
    let sin_p = p_rad.sin();
    let cos_p = p_rad.cos();
    let sin_y = y_rad.sin();
    let cos_y = y_rad.cos();
    let east = sin_y > 0.0;
    let up = sin_p < 0.0;
    let south = cos_y > 0.0;
    let x_mag = if east { sin_y } else { -sin_y };
    let y_mag = if up { -sin_p } else { sin_p };
    let z_mag = if south { cos_y } else { -cos_y };
    let x_horiz = x_mag * cos_p;
    let z_horiz = z_mag * cos_p;
    let dx: u8 = if east { 5 } else { 4 };
    let dy: u8 = if up { 1 } else { 0 };
    let dz: u8 = if south { 3 } else { 2 };
    let (a, b, c) = if x_mag > z_mag {
        if y_mag > x_horiz {
            (dy, dx, dz)
        } else if z_horiz > y_mag {
            (dx, dz, dy)
        } else {
            (dx, dy, dz)
        }
    } else if y_mag > z_horiz {
        (dy, dz, dx)
    } else if x_horiz > y_mag {
        (dz, dx, dy)
    } else {
        (dz, dy, dx)
    };
    [a, b, c, opposite(c), opposite(b), opposite(a)]
}

/// Vanilla `BlockState.canBeReplaced(BlockPlaceContext)` for stackable, slab, snow, and multiface blocks.
/// `is_clicked` is true when testing the clicked block itself, false when testing the adjacent target block.
pub fn can_replace_block(
    existing: u16,
    place_state: u16,
    face: u8,
    cursor: (f32, f32, f32),
    sneaking: bool,
    is_clicked: bool,
) -> bool {
    let b = blocks();
    if b.is_air(existing) {
        return !is_clicked;
    }
    let ex_blk = b.block_of(existing);
    let pl_blk = b.block_of(place_state);
    let same = ex_blk.id == pl_blk.id;
    let ex_name = short(&ex_blk.name);

    if ex_name.ends_with("_slab") {
        if !same {
            return false;
        }
        return match b.get_prop(existing, "type") {
            Some("bottom") => !is_clicked || face == 1 || (face >= 2 && cursor.1 > 0.5),
            Some("top") => !is_clicked || face == 0 || (face >= 2 && cursor.1 <= 0.5),
            _ => false,
        };
    }
    if ex_name == "snow" {
        let layers = prop_u8(b, existing, "layers").unwrap_or(1);
        return if !same || layers >= 8 {
            layers == 1
        } else {
            !is_clicked || face == 1
        };
    }
    if is_candle(ex_name) {
        let count = prop_u8(b, existing, "candles").unwrap_or(1);
        return !sneaking && same && count < 4;
    }
    if ex_name == "sea_pickle" {
        let count = prop_u8(b, existing, "pickles").unwrap_or(1);
        return !sneaking && same && count < 4;
    }
    if let Some(prop) = segment_prop(ex_name) {
        let count = prop_u8(b, existing, prop).unwrap_or(1);
        return !sneaking && same && count < 4;
    }
    if ex_name == "turtle_egg" {
        let count = prop_u8(b, existing, "eggs").unwrap_or(1);
        return !sneaking && same && count < 4;
    }
    if is_multiface(ex_name) {
        return !same || has_any_vacant_face(b, existing);
    }
    b.has(existing, flag::REPLACEABLE)
}

/// Final state for a block placed at `pos` (the target, already checked for air/replaceable).
/// `face` is the clicked face of the neighbouring block, so the support is `pos.relative(opposite(face))`.
/// Returns None when placement is invalid.
pub fn placement_state(g: &Game, default: u16, pos: BlockPos, face: u8, cursor: (f32, f32, f32), yaw: f32, pitch: f32) -> Option<u16> {
    placement_state_dim(g, rine_world::DimensionId::Overworld, default, pos, face, cursor, yaw, pitch)
}

#[allow(clippy::too_many_arguments)]
pub fn placement_state_dim(g: &Game, dim: rine_world::DimensionId, default: u16, pos: BlockPos, face: u8, cursor: (f32, f32, f32), yaw: f32, pitch: f32) -> Option<u16> {
    let b = blocks();
    let w = g.dim_world(dim);
    let existing = state_at(w, pos);
    let st = placed(w, default, pos, face, cursor, yaw, pitch)?;
    // Preserve waterlogged state when stacking/merging onto an existing same-block state (except double slabs).
    let stacked_same = b.block_of(existing).id == b.block_of(st).id && b.get_prop(st, "type") != Some("double");
    let in_water = if stacked_same {
        b.get_prop(existing, "waterlogged") == Some("true")
    } else {
        super::fluids::fluid_of(existing).is_some_and(|f| f.kind == super::fluids::Kind::Water && f.source)
            && b.get_prop(st, "type") != Some("double")
    };
    let st = set(b, st, "waterlogged", if in_water { "true" } else { "false" });
    // `CampfireBlock.getStateForPlacement`: `LIT = !replacedWater`.
    let st = if super::blocks::campfire::is_campfire_state(st) && in_water {
        super::blocks::campfire::state_with_lit(st, false)
    } else {
        st
    };
    Some(st)
}

fn placed(w: &super::world::World, default: u16, pos: BlockPos, face: u8, cursor: (f32, f32, f32), yaw: f32, pitch: f32) -> Option<u16> {
    let b = blocks();
    let default = set(b, default, "axis", axis_for_face(face));
    let name = short(&b.block_of(default).name);
    let h = horizontal_dir(yaw);
    let away = h_name(h); // block faces away from the player (player's look direction)
    let toward = h_name((h + 2) & 3); // block faces the player
    let support = pos.relative(opposite(face));
    let side = face >= 2;
    let top = top_half(face, cursor.1);

    // `SnowLayerBlock.getStateForPlacement`: stack layers 1..=8.
    if name == "snow" {
        let cur = state_at(w, pos);
        if b.block_of(cur).id == b.block_of(default).id {
            let layers = prop_u8(b, cur, "layers").unwrap_or(1);
            if layers >= 8 {
                return None;
            }
            let next = (layers + 1).min(8);
            const NUMS: [&str; 9] = ["0", "1", "2", "3", "4", "5", "6", "7", "8"];
            return Some(set(b, cur, "layers", NUMS[next as usize]));
        }
        return Some(default);
    }

    // `CandleBlock.getStateForPlacement`: stack candles 1..=4, preserving `lit`.
    if is_candle(name) {
        let cur = state_at(w, pos);
        if b.block_of(cur).id == b.block_of(default).id {
            let n = prop_u8(b, cur, "candles").unwrap_or(1);
            if n >= 4 {
                return None;
            }
            const NUMS: [&str; 5] = ["0", "1", "2", "3", "4"];
            return Some(set(b, cur, "candles", NUMS[(n + 1) as usize]));
        }
        return Some(default);
    }

    // `SeaPickleBlock.getStateForPlacement`: stack pickles 1..=4.
    if name == "sea_pickle" {
        let cur = state_at(w, pos);
        if b.block_of(cur).id == b.block_of(default).id {
            let n = prop_u8(b, cur, "pickles").unwrap_or(1);
            if n >= 4 {
                return None;
            }
            const NUMS: [&str; 5] = ["0", "1", "2", "3", "4"];
            return Some(set(b, cur, "pickles", NUMS[(n + 1) as usize]));
        }
        return Some(default);
    }

    // `SegmentableBlock.getStateForPlacement`: `pink_petals`, `wildflowers`, `leaf_litter` (1..=4 + facing).
    if let Some(prop) = segment_prop(name) {
        let cur = state_at(w, pos);
        if b.block_of(cur).id == b.block_of(default).id {
            let n = prop_u8(b, cur, prop).unwrap_or(1);
            if n >= 4 {
                return None;
            }
            const NUMS: [&str; 5] = ["0", "1", "2", "3", "4"];
            return Some(set(b, cur, prop, NUMS[(n + 1) as usize]));
        }
        let below_ok = if name == "leaf_litter" {
            super::redstone::data::sturdy(state_at(w, pos.offset(0, -1, 0)), super::redstone::data::UP)
        } else {
            is_soil(name_at(w, pos.offset(0, -1, 0)))
        };
        if !below_ok {
            return None;
        }
        return Some(set(b, default, "facing", toward));
    }

    // `TurtleEggBlock.getStateForPlacement`: stack eggs 1..=4, preserving `hatch`.
    if name == "turtle_egg" {
        let cur = state_at(w, pos);
        if b.block_of(cur).id == b.block_of(default).id {
            let n = prop_u8(b, cur, "eggs").unwrap_or(1);
            if n >= 4 {
                return None;
            }
            const NUMS: [&str; 5] = ["0", "1", "2", "3", "4"];
            return Some(set(b, cur, "eggs", NUMS[(n + 1) as usize]));
        }
        return Some(default);
    }

    // `MultifaceBlock.getStateForPlacement`: `glow_lichen`, `sculk_vein`, `resin_clump`.
    if is_multiface(name) {
        let cur = state_at(w, pos);
        let same = b.block_of(cur).id == b.block_of(default).id;
        let mut dirs = ordered_by_nearest(yaw, pitch);
        if !same {
            // `BlockPlaceContext.getNearestLookingDirections`: promote `opposite(face)` when not replacing clicked block.
            let pref = opposite(face);
            if let Some(idx) = dirs.iter().position(|&d| d == pref) {
                if idx > 0 {
                    dirs.copy_within(0..idx, 1);
                    dirs[0] = pref;
                }
            }
        }
        for d in dirs {
            let pname = face_name(d);
            if same && b.get_prop(cur, pname) == Some("true") {
                continue;
            }
            let nst = state_at(w, pos.relative(d));
            if super::redstone::data::sturdy(nst, opposite(d)) {
                let base = if same { cur } else { default };
                return Some(set(b, base, pname, "true"));
            }
        }
        return None;
    }

    // plants, cactus, sugar cane
    if is_plant(name) {
        if !ground_ok(w, pos, name) {
            return None;
        }
        if TALL_PLANTS.contains(&name) {
            if !free(w, pos.offset(0, 1, 0)) {
                return None;
            }
            return Some(set(b, default, "half", "lower"));
        }
        return Some(default);
    }
    if name == "cactus" || name == "sugar_cane" {
        return ground_ok(w, pos, name).then_some(default);
    }

    // torches: floor on top, wall torch on the side, never on the underside
    if name.ends_with("torch") {
        let prefix = name.strip_suffix("torch")?;
        return match face {
            0 => None,
            1 => solid(w, support).then_some(default),
            _ => {
                let wall = b.block(&format!("{prefix}wall_torch"))?;
                solid(w, support).then(|| set(b, wall.default_state as u16, "facing", face_name(face)))
            }
        };
    }

    if name == "ladder" {
        if !side {
            return None;
        }
        return solid(w, support).then(|| set(b, default, "facing", face_name(face)));
    }

    // `CampfireBlock.getStateForPlacement`: `SIGNAL_FIRE = isSmokeSource(below)`, `FACING = horizontalDirection`.
    if name == "campfire" || name == "soul_campfire" {
        let below = state_at(w, pos.offset(0, -1, 0));
        let signal = super::blocks::campfire::is_smoke_source(below);
        let st = set(b, default, "facing", away);
        return Some(super::blocks::campfire::state_with_signal_fire(st, signal));
    }
    if name == "lantern" || name == "soul_lantern" || name == "copper_lantern" || name.ends_with("_copper_lantern") {
        let hanging = face == 0;
        let attach = if hanging { pos.offset(0, 1, 0) } else { pos.offset(0, -1, 0) };
        return solid(w, attach).then(|| set(b, default, "hanging", if hanging { "true" } else { "false" }));
    }

    // `BellBlock.getStateForPlacement`: `attachment` (floor/ceiling/single_wall/double_wall) + `facing`.
    if name == "bell" {
        let can_attach = |conn_dir: u8| -> bool {
            let nst = state_at(w, pos.relative(conn_dir));
            if conn_dir == 1 {
                super::redstone::data::sturdy_center(nst, super::redstone::data::DOWN)
            } else {
                super::redstone::data::sturdy(nst, opposite(conn_dir))
            }
        };
        if face == 0 || face == 1 {
            let att = if face == 0 { "ceiling" } else { "floor" };
            let conn = opposite(face);
            if can_attach(conn) {
                return Some(set(b, set(b, default, "attachment", att), "facing", away));
            }
            return None;
        }
        let double_wall = if face == 4 || face == 5 {
            super::redstone::data::sturdy(state_at(w, pos.offset(-1, 0, 0)), super::redstone::data::EAST)
                && super::redstone::data::sturdy(state_at(w, pos.offset(1, 0, 0)), super::redstone::data::WEST)
        } else {
            super::redstone::data::sturdy(state_at(w, pos.offset(0, 0, -1)), super::redstone::data::SOUTH)
                && super::redstone::data::sturdy(state_at(w, pos.offset(0, 0, 1)), super::redstone::data::NORTH)
        };
        let facing_val = face_name(opposite(face));
        let att = if double_wall { "double_wall" } else { "single_wall" };
        if double_wall || can_attach(opposite(face)) {
            return Some(set(b, set(b, default, "facing", facing_val), "attachment", att));
        }
        if can_attach(0) {
            return Some(set(b, set(b, default, "facing", facing_val), "attachment", "floor"));
        }
        if can_attach(1) {
            return Some(set(b, set(b, default, "facing", facing_val), "attachment", "ceiling"));
        }
        return None;
    }

    // `BaseRailBlock.getStateForPlacement` + `canSurvive`: rigid floor below, initial shape by player facing.
    if name.ends_with("rail") {
        let below = state_at(w, pos.offset(0, -1, 0));
        if !super::redstone::data::sturdy_rigid(below, super::redstone::data::UP) {
            return None;
        }
        let shape = if matches!(away, "east" | "west") { "east_west" } else { "north_south" };
        return Some(set(b, default, "shape", shape));
    }
    if name == "redstone_wire" {
        return solid(w, pos.offset(0, -1, 0)).then_some(default);
    }

    // signs (standing, wall, hanging, wall hanging): the item's placement
    // rules (`StandingAndWallBlockItem`) run in `blocks::signs::placement`
    if name.ends_with("_sign") || name.ends_with("_hanging_sign") {
        return Some(default);
    }

    // banners, heads and skulls: standing (rotation) or wall variant
    if let Some(wall) = wall_variant(name) {
        let grounded = name.ends_with("_banner");
        return match face {
            0 => (!grounded).then(|| set(b, default, "rotation", &rotation16(yaw).to_string())),
            1 => (!grounded || solid(w, support)).then(|| set(b, default, "rotation", &rotation16(yaw).to_string())),
            _ => {
                let wb = b.block(&wall)?;
                solid(w, support).then(|| set(b, wb.default_state as u16, "facing", face_name(face)))
            }
        };
    }

    // buttons, levers, grindstones: attached by "face" (floor / ceiling / wall)
    if has_prop(b, default, "face") {
        let st = match face {
            1 => set(b, set(b, default, "face", "floor"), "facing", away),
            0 => set(b, set(b, default, "face", "ceiling"), "facing", away),
            _ => set(b, set(b, default, "face", "wall"), "facing", face_name(face)),
        };
        return solid(w, support).then_some(st);
    }

    if name.ends_with("_stairs") {
        let st = set(b, default, "facing", away);
        return Some(set(b, st, "half", if top { "top" } else { "bottom" }));
    }

    if name.ends_with("_slab") {
        // `SlabBlock.getStateForPlacement`: replacing a single slab of the same kind makes a dry double slab.
        let cur = state_at(w, pos);
        if b.block_of(cur).id == b.block_of(default).id {
            if b.get_prop(cur, "type") == Some("double") {
                return None;
            }
            let dbl = set(b, cur, "type", "double");
            return Some(set(b, dbl, "waterlogged", "false"));
        }
        return Some(set(b, default, "type", if top { "top" } else { "bottom" }));
    }

    // trapdoors: side clicks attach to that face, top/bottom clicks face the player
    if name.ends_with("trapdoor") {
        let facing = if side { face_name(face) } else { toward };
        let st = set(b, default, "facing", facing);
        return Some(set(b, st, "half", if top { "top" } else { "bottom" }));
    }

    if name.ends_with("_door") {
        if !free(w, pos.offset(0, 1, 0))
            || !super::redstone::data::sturdy(state_at(w, pos.offset(0, -1, 0)), super::redstone::data::UP)
        {
            return None;
        }
        let st = set(b, default, "facing", away);
        return Some(set(b, st, "half", "lower"));
    }

    if name.ends_with("_bed") {
        // head goes one block in the facing direction
        if !free(w, pos.relative(h_to_dir(h))) {
            return None;
        }
        let st = set(b, default, "facing", away);
        return Some(set(b, st, "part", "foot"));
    }

    if name.ends_with("_fence_gate") {
        return Some(set(b, default, "facing", away));
    }

    // repeaters and comparators: input side toward the placer, output away (vanilla DiodeBlock)
    if name == "repeater" || name == "comparator" {
        return Some(set(b, default, "facing", toward));
    }

    // six-way facing
    if matches!(name, "piston" | "sticky_piston" | "dispenser" | "dropper" | "observer" | "barrel") {
        return Some(set(b, default, "facing", face_name(look_facing(yaw, pitch))));
    }
    if name == "crafter" {
        // `CrafterBlock.getStateForPlacement`: FrontAndTop orientation from nearest look direction.
        let orient = match look_facing(yaw, pitch) {
            0 => ["down_north", "down_east", "down_south", "down_west"][(h & 3) as usize],
            1 => ["up_south", "up_west", "up_north", "up_east"][(h & 3) as usize],
            2 => "north_up",
            3 => "south_up",
            4 => "west_up",
            _ => "east_up",
        };
        return Some(set(b, default, "orientation", orient));
    }
    if name == "end_rod"
        || name == "lightning_rod"
        || name.ends_with("_lightning_rod")
        || name.ends_with("amethyst_cluster")
        || name.ends_with("amethyst_bud")
    {
        return Some(set(b, default, "facing", face_name(face)));
    }
    if name == "hopper" {
        // hoppers point away from the clicked face, never up
        let dir = if side { opposite(face) } else { 0 };
        return Some(set(b, default, "facing", face_name(dir)));
    }

    if name.ends_with("anvil") {
        // `AnvilBlock.getStateForPlacement`: `context.getHorizontalDirection().getClockWise()`.
        return Some(set(b, default, "facing", ["south", "west", "north", "east"][((h + 1) & 3) as usize]));
    }
    if name == "decorated_pot" {
        return Some(set(b, set(b, default, "facing", away), "cracked", "false"));
    }
    if faces_player(name) {
        return Some(set(b, default, "facing", toward));
    }

    Some(default)
}

/// Second halves and other parts placed after the main block.
pub fn after_place(g: &mut Game, pos: BlockPos, state: u16) {
    after_place_dim(g, rine_world::DimensionId::Overworld, pos, state);
}

pub fn after_place_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, state: u16) {
    let b = blocks();
    // doors and tall plants: upper half above
    if b.get_prop(state, "half") == Some("lower") {
        if let Some(upper) = b.with_prop(state, "half", "upper") {
            g.dim_world_mut(dim).set_block(pos.offset(0, 1, 0), upper);
        }
    }
    // beds: head one block in the facing direction
    if b.get_prop(state, "part") == Some("foot") {
        if let Some(dir) = b.get_prop(state, "facing").and_then(dir_of_name) {
            if let Some(head) = b.with_prop(state, "part", "head") {
                g.dim_world_mut(dim).set_block(pos.relative(dir), head);
            }
        }
    }
}

/// Right click on a block. Returns true when the click was handled (no placement follows).
pub fn interact_block(g: &mut Game, slot: usize, pos: BlockPos, state: u16, held: Stack, inv_slot: usize) -> bool {
    let b = blocks();
    let name = short(&b.block_of(state).name);

    // levers, buttons, diodes, wire, doors, trapdoors, fence gates, note blocks
    if super::redstone::use_block(g, slot, pos, state) {
        return true;
    }

    if name == "tnt" {
        let igniters = [items::id("flint_and_steel"), items::id("fire_charge")];
        if !igniters.contains(&Some(held.item)) {
            return false;
        }
        // `TntBlock.useItemOn`: when `tnt_explodes` is false, notify overlay and return PASS.
        if !g.rules.bool_at(super::cmd::rules::IDX_TNT_EXPLODES) {
            if let Some(p) = g.player(slot) {
                p.send(crate::out::action_bar(&rine_protocol::text::Text::key("block.minecraft.tnt.disabled")));
            }
            return false;
        }
        let dim = g.player(slot).map_or(rine_world::DimensionId::Overworld, |p| p.dim);
        // `TntBlock.useItemOn`: prime (entity + sound), remove the block,
        // then wear the flint and steel or use up the fire charge
        g.dim_world_mut(dim).set_block(pos, 0);
        prime_tnt_in(g, dim, pos);
        if Some(held.item) == items::id("flint_and_steel") {
            super::durability::wear(g, slot, inv_slot, 1);
        } else if let Some(p) = g.player(slot) {
            if p.gamemode != 1 {
                let s = &mut p.inv.slots[inv_slot];
                s.count -= 1;
                if s.count <= 0 {
                    *s = Stack::EMPTY;
                }
                let (sid, it) = (p.inv.state_id, p.inv.slots[inv_slot].clone());
                p.send(crate::out::container_slot(0, sid, inv_slot as i16, &it));
                super::track::equipment_changed(g, slot);
            }
        }
        return true;
    }

    false
}

/// `TntBlock.prime`: the primed entity and `entity.tnt.primed` (blocks,
/// volume 1, pitch 1) at the block centre.
pub fn prime_tnt(g: &mut Game, pos: BlockPos) {
    prime_tnt_in(g, rine_world::DimensionId::Overworld, pos);
}

pub fn prime_tnt_in(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos) {
    if !g.rules.bool_at(super::cmd::rules::IDX_TNT_EXPLODES) {
        return;
    }
    let at = [pos.x as f64 + 0.5, pos.y as f64, pos.z as f64 + 0.5];
    entity::spawn_tnt_in(g, dim, at, 80);
    super::track::sound_near_dim(g, dim, "minecraft:entity.tnt.primed", 4, at, 1.0, 1.0, None);
    super::blocks::sculk::emit_block_event(
        g,
        dim,
        super::blocks::sculk::GameEvent::PrimeFuse,
        pos,
        super::blocks::sculk::EventContext::default(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn horizontal_dir_cardinals() {
        assert_eq!(horizontal_dir(0.0), 0); // south
        assert_eq!(horizontal_dir(90.0), 1); // west
        assert_eq!(horizontal_dir(180.0), 2); // north
        assert_eq!(horizontal_dir(-90.0), 3); // east
        assert_eq!(horizontal_dir(270.0), 3); // east
        assert_eq!(horizontal_dir(-180.0), 2); // north
        assert_eq!(horizontal_dir(359.0), 0); // south
    }

    #[test]
    fn rotation16_values() {
        assert_eq!(rotation16(0.0), 8);
        assert_eq!(rotation16(180.0), 0);
        assert_eq!(rotation16(-180.0), 0);
        assert_eq!(rotation16(90.0), 12);
        assert_eq!(rotation16(-90.0), 4);
    }

    #[test]
    fn axis_follows_face() {
        assert_eq!(axis_for_face(0), "y");
        assert_eq!(axis_for_face(1), "y");
        assert_eq!(axis_for_face(2), "z");
        assert_eq!(axis_for_face(3), "z");
        assert_eq!(axis_for_face(4), "x");
        assert_eq!(axis_for_face(5), "x");
    }

    #[test]
    fn opposite_pairs() {
        assert_eq!(opposite(0), 1);
        assert_eq!(opposite(2), 3);
        assert_eq!(opposite(5), 4);
    }

    #[test]
    fn look_facing_faces_player() {
        assert_eq!(look_facing(0.0, 0.0), 2); // looking south, block faces north
        assert_eq!(look_facing(90.0, 0.0), 5); // looking west, block faces east
        assert_eq!(look_facing(0.0, 60.0), 1); // looking down, block faces up
        assert_eq!(look_facing(0.0, -60.0), 0); // looking up, block faces down
    }

    #[test]
    fn top_half_rules() {
        assert!(top_half(0, 0.1));
        assert!(!top_half(1, 0.9));
        assert!(top_half(2, 0.6));
        assert!(!top_half(2, 0.4));
    }

    #[test]
    fn wall_variant_names() {
        assert_eq!(wall_variant("skeleton_skull").as_deref(), Some("skeleton_wall_skull"));
        assert_eq!(wall_variant("oak_banner").as_deref(), Some("oak_wall_banner"));
        assert_eq!(wall_variant("player_head").as_deref(), Some("player_wall_head"));
        assert_eq!(wall_variant("oak_sign"), None);
    }

    #[test]
    fn soil_and_plant_names() {
        assert!(is_soil("dirt"));
        assert!(!is_soil("stone"));
        assert!(is_plant("tall_grass"));
        assert!(is_plant("oak_sapling"));
        assert!(!is_plant("stone"));
    }

    #[test]
    fn set_ignores_missing_property() {
        let d = rine_data::init();
        let b = &d.blocks;
        let log = b.default_state("oak_log");
        let z = set(b, log, "axis", axis_for_face(2));
        assert_eq!(b.get_prop(z, "axis"), Some("z"));
        let stone = b.default_state("stone");
        assert_eq!(set(b, stone, "axis", "y"), stone);
    }

    #[test]
    fn placement_block_names_exist() {
        let d = rine_data::init();
        let b = &d.blocks;
        for n in ["torch", "wall_torch", "soul_wall_torch", "redstone_wall_torch", "oak_wall_sign", "oak_hanging_sign", "oak_wall_hanging_sign", "skeleton_wall_skull", "white_wall_banner", "oak_door", "white_bed", "oak_trapdoor", "oak_fence_gate"] {
            assert!(b.block(n).is_some(), "missing block {n}");
        }
        let door = set(b, b.default_state("oak_door"), "half", "upper");
        assert_eq!(b.get_prop(door, "half"), Some("upper"));
    }
}
