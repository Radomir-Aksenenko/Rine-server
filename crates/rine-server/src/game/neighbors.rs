//! Neighbor updates after block changes (vanilla `updateShape` / `canSurvive`
//! for the common cases): plants, torches,
//! carpets, rails, snow layers and other blocks that need support.
//!
//! Every changed position of the tick is collected by `World::set_block`;
//! `settle` runs once per tick before the block changes are encoded, so a
//! whole explosion is settled in one batched pass and its fixes ride in the
//! same per-section packets.

use super::{entity, Game};
use crate::out;
use ahash::AHashSet;
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// Upper bound of positions settled per tick; the rest carries over.
const MAX_WORK: usize = 400_000;

const SUP_NONE: u8 = 0;
const SUP_FLOOR: u8 = 1;
const SUP_UPPER_HALF: u8 = 2;
const SUP_CEILING_CENTER: u8 = 3;
const SUP_SIDE_POS_Y: u8 = 4;
const SUP_SIDE_NEG_X: u8 = 5;
const SUP_SIDE_POS_X: u8 = 6;
const SUP_SIDE_NEG_Z: u8 = 7;
const SUP_SIDE_POS_Z: u8 = 8;
const SUP_SNOW: u8 = 9;
const SUP_NETHER_WART: u8 = 10;
const SUP_SUGAR_CANE: u8 = 11;
const SUP_CACTUS: u8 = 12;
const SUP_BAMBOO: u8 = 13;
const SUP_VEGETATION: u8 = 14;
const SUP_DRY_VEGETATION: u8 = 15;
const SUP_CROPS: u8 = 16;
const SUP_STEM_CROPS: u8 = 17;
const SUP_WITHER_ROSE: u8 = 18;
const SUP_NETHER_PLANT: u8 = 19;
const SUP_COCOA_NEG_Z: u8 = 20;
const SUP_COCOA_POS_Z: u8 = 21;
const SUP_COCOA_NEG_X: u8 = 22;
const SUP_COCOA_POS_X: u8 = 23;

const F_AIR: u8 = 1 << 0;
const F_COLLIDES: u8 = 1 << 1;
const F_SNOW_FULL: u8 = 1 << 2;
const F_LOWER_HALF: u8 = 1 << 4;
const F_WATERLOGGED: u8 = 1 << 5;
const F_SOLID_OR_LAVA: u8 = 1 << 6;
const F_WATER_OR_SUGAR_ADJ: u8 = 1 << 7;

const T_CANNOT_SNOW: u32 = 1 << 0;
const T_OVERRIDE_SNOW: u32 = 1 << 1;
const T_NETHER_WART: u32 = 1 << 2;
const T_SUGAR_CANE: u32 = 1 << 3;
const T_CACTUS: u32 = 1 << 4;
const T_COCOA: u32 = 1 << 5;
const T_BAMBOO: u32 = 1 << 6;
const T_VEGETATION: u32 = 1 << 7;
const T_DRY_VEGETATION: u32 = 1 << 8;
const T_CROPS: u32 = 1 << 9;
const T_STEM_CROPS: u32 = 1 << 10;
const T_WITHER_ROSE: u32 = 1 << 11;
const T_NETHER_PLANT: u32 = 1 << 12;
const T_SUGAR_ADJ: u32 = 1 << 13;

struct SupportTable {
    support: Vec<u8>,
    flags: Vec<u8>,
    block_tags: Vec<u32>,
    bamboo_block: u16,
    bamboo_sapling_block: u16,
    water_state: u16,
}

fn fill_tag_bit(tags: &mut [u32], tag_name: &str, bit: u32) {
    let d = rine_data::get();
    if let Some(list) = d.registries.tag("minecraft:block", tag_name) {
        for e in list {
            if let Some(bi) = d.blocks.block(e) {
                if let Some(slot) = tags.get_mut(bi.id as usize) {
                    *slot |= bit;
                }
            }
        }
    }
}

fn support_table() -> &'static SupportTable {
    static TABLE: OnceLock<SupportTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let nb = b.blocks.len();
        let mut block_tags = vec![0u32; nb];
        fill_tag_bit(&mut block_tags, "cannot_support_snow_layer", T_CANNOT_SNOW);
        fill_tag_bit(&mut block_tags, "support_override_snow_layer", T_OVERRIDE_SNOW);
        fill_tag_bit(&mut block_tags, "supports_nether_wart", T_NETHER_WART);
        fill_tag_bit(&mut block_tags, "supports_sugar_cane", T_SUGAR_CANE);
        fill_tag_bit(&mut block_tags, "supports_sugar_cane_adjacently", T_SUGAR_ADJ);
        fill_tag_bit(&mut block_tags, "supports_cactus", T_CACTUS);
        fill_tag_bit(&mut block_tags, "supports_cocoa", T_COCOA);
        fill_tag_bit(&mut block_tags, "supports_bamboo", T_BAMBOO);
        fill_tag_bit(&mut block_tags, "supports_vegetation", T_VEGETATION);
        fill_tag_bit(&mut block_tags, "supports_dry_vegetation", T_DRY_VEGETATION);
        fill_tag_bit(&mut block_tags, "supports_crops", T_CROPS);
        fill_tag_bit(&mut block_tags, "supports_stem_crops", T_STEM_CROPS);
        fill_tag_bit(&mut block_tags, "supports_wither_rose", T_WITHER_ROSE);
        for nt in ["supports_crimson_roots", "supports_warped_roots", "supports_nether_sprouts", "supports_crimson_fungus", "supports_warped_fungus"] {
            fill_tag_bit(&mut block_tags, nt, T_NETHER_PLANT);
        }

        let n = b.states.len();
        let mut support_col = vec![SUP_NONE; n];
        let mut flags = vec![0u8; n];
        for st_idx in 0..n {
            let st = st_idx as u16;
            let bid = b.state(st).block as usize;
            let mut fl = 0u8;
            if b.is_air(st) {
                fl |= F_AIR;
            } else if !b.has(st, flag::NO_COLLISION) && !b.has(st, flag::WATER) && !b.has(st, flag::LAVA) {
                fl |= F_COLLIDES;
            }
            if b.has(st, flag::SOLID) || b.has(st, flag::LAVA) {
                fl |= F_SOLID_OR_LAVA;
            }
            if b.has(st, flag::WATER) || (block_tags[bid] & T_SUGAR_ADJ != 0) {
                fl |= F_WATER_OR_SUGAR_ADJ;
            }
            let name = b.block_of(st).name.as_str();
            let short = name.strip_prefix("minecraft:").unwrap_or(name);
            if short == "snow" && b.get_prop(st, "layers") == Some("8") {
                fl |= F_SNOW_FULL;
            }
            if b.get_prop(st, "half") == Some("lower") {
                fl |= F_LOWER_HALF;
            }
            if b.get_prop(st, "waterlogged") == Some("true") {
                fl |= F_WATERLOGGED;
            }
            flags[st_idx] = fl;
            if (fl & F_AIR) == 0 {
                support_col[st_idx] = classify_support(b, short, st);
            }
        }
        SupportTable {
            support: support_col,
            flags,
            block_tags,
            bamboo_block: b.block("minecraft:bamboo").map_or(u16::MAX, |bi| bi.id as u16),
            bamboo_sapling_block: b.block("minecraft:bamboo_sapling").map_or(u16::MAX, |bi| bi.id as u16),
            water_state: b.default_state("minecraft:water"),
        }
    })
}

pub fn settle(g: &mut Game) {
    settle_dim(g, rine_world::DimensionId::Overworld);
}

pub fn settle_dim(g: &mut Game, dim: rine_world::DimensionId) {
    let mut work = std::mem::take(&mut g.dim_world_mut(dim).touched);
    if work.is_empty() {
        return;
    }
    let mut queued: AHashSet<BlockPos> = work.iter().copied().collect();
    let mut i = 0;
    while i < work.len() && i < MAX_WORK {
        let p = work[i];
        i += 1;
        for n in [
            p,
            p.offset(0, 1, 0),
            p.offset(0, -1, 0),
            p.offset(1, 0, 0),
            p.offset(-1, 0, 0),
            p.offset(0, 0, 1),
            p.offset(0, 0, -1),
            // Diagonal-above horizontal positions: sugar_cane depends on water at (x±1, y-1, z±1).
            p.offset(1, 1, 0),
            p.offset(-1, 1, 0),
            p.offset(0, 1, 1),
            p.offset(0, 1, -1),
        ] {
            if check_dim(g, dim, n) && queued.insert(n) {
                work.push(n);
            }
        }
        // positions changed by `check` were recorded in `touched` again;
        // they are already in `work`, so drop the duplicates
        g.dim_world_mut(dim).touched.clear();
    }
    if i < work.len() {
        g.dim_world_mut(dim).touched.extend_from_slice(&work[i..]);
    }
}

/// Re-evaluate one position in `dim`. Returns true if the block there changed.
fn check_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos) -> bool {
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if st == 0 {
        return false;
    }
    // Nether portal blocks break if any frame or interior block was broken.
    if super::dimension::portal::is_nether_portal(st) {
        return super::dimension::portal::check_portal_block_survives(g.dim_world_mut(dim), pos, st);
    }
    let tbl = support_table();
    let st_flags = tbl.flags.get(st as usize).copied().unwrap_or(F_AIR);
    if st_flags & F_AIR != 0 {
        return false;
    }
    // `CampfireBlock.updateShape` (Direction.DOWN): sync `signal_fire` with hay block below.
    if super::blocks::campfire::is_campfire_state(st) {
        let below = g.dim_world(dim).get_block(pos.x, pos.y - 1, pos.z);
        if let Some(ns) = super::blocks::campfire::update_signal_fire(st, below) {
            g.dim_world_mut(dim).set_block(pos, ns);
            return true;
        }
    }
    // chests join and split with their neighbours (`ChestBlock.updateShape`)
    if let Some(ns) = super::blockinv::chest_update_in(g, dim, pos, st) {
        g.dim_world_mut(dim).set_block(pos, ns);
        return true;
    }
    // grass/podzol/mycelium `snowy` is vanilla `updateShape` in `blocks::grass`
    let sup = tbl.support.get(st as usize).copied().unwrap_or(SUP_NONE);
    if sup == SUP_NONE {
        return false;
    }
    let b = &rine_data::get().blocks;
    let w = g.dim_world(dim);
    let collides = |s: u16| (tbl.flags.get(s as usize).copied().unwrap_or(0) & F_COLLIDES) != 0;
    let btags = |s: u16| tbl.block_tags.get(b.state(s).block as usize).copied().unwrap_or(0);
    let ok = match sup {
        SUP_FLOOR => {
            let below = w.get_block(pos.x, pos.y - 1, pos.z);
            let below_flags = tbl.flags.get(below as usize).copied().unwrap_or(0);
            b.state(below).block == b.state(st).block || (below_flags & F_COLLIDES != 0)
        }
        SUP_SNOW => {
            let below = w.get_block(pos.x, pos.y - 1, pos.z);
            let bt = btags(below);
            let below_flags = tbl.flags.get(below as usize).copied().unwrap_or(0);
            (bt & T_CANNOT_SNOW == 0)
                && ((bt & T_OVERRIDE_SNOW != 0)
                    || super::blocks::collision_top_full(below)
                    || (below_flags & F_SNOW_FULL != 0))
        }
        SUP_NETHER_WART => (btags(w.get_block(pos.x, pos.y - 1, pos.z)) & T_NETHER_WART) != 0,
        SUP_SUGAR_CANE => {
            let below = w.get_block(pos.x, pos.y - 1, pos.z);
            if b.state(below).block == b.state(st).block {
                true
            } else if (btags(below) & T_SUGAR_CANE) != 0 {
                let adj = [(1, 0), (-1, 0), (0, 1), (0, -1)];
                adj.iter().any(|&(dx, dz)| {
                    let s = w.get_block(pos.x + dx, pos.y - 1, pos.z + dz);
                    (tbl.flags.get(s as usize).copied().unwrap_or(0) & F_WATER_OR_SUGAR_ADJ) != 0
                })
            } else {
                false
            }
        }
        SUP_CACTUS => {
            let below = w.get_block(pos.x, pos.y - 1, pos.z);
            let base_ok = b.state(below).block == b.state(st).block || (btags(below) & T_CACTUS) != 0;
            base_ok
                && [(1, 0), (-1, 0), (0, 1), (0, -1)].iter().all(|&(dx, dz)| {
                    let s = w.get_block(pos.x + dx, pos.y, pos.z + dz);
                    (tbl.flags.get(s as usize).copied().unwrap_or(0) & F_SOLID_OR_LAVA) == 0
                })
        }
        SUP_BAMBOO => {
            let below = w.get_block(pos.x, pos.y - 1, pos.z);
            let bblk = b.state(below).block;
            bblk == tbl.bamboo_block || bblk == tbl.bamboo_sapling_block || (btags(below) & T_BAMBOO) != 0
        }
        SUP_VEGETATION => (btags(w.get_block(pos.x, pos.y - 1, pos.z)) & T_VEGETATION) != 0,
        SUP_DRY_VEGETATION => (btags(w.get_block(pos.x, pos.y - 1, pos.z)) & T_DRY_VEGETATION) != 0,
        SUP_CROPS => (btags(w.get_block(pos.x, pos.y - 1, pos.z)) & T_CROPS) != 0,
        SUP_STEM_CROPS => (btags(w.get_block(pos.x, pos.y - 1, pos.z)) & T_STEM_CROPS) != 0,
        SUP_WITHER_ROSE => (btags(w.get_block(pos.x, pos.y - 1, pos.z)) & T_WITHER_ROSE) != 0,
        SUP_NETHER_PLANT => (btags(w.get_block(pos.x, pos.y - 1, pos.z)) & T_NETHER_PLANT) != 0,
        SUP_COCOA_NEG_Z => (btags(w.get_block(pos.x, pos.y, pos.z - 1)) & T_COCOA) != 0,
        SUP_COCOA_POS_Z => (btags(w.get_block(pos.x, pos.y, pos.z + 1)) & T_COCOA) != 0,
        SUP_COCOA_NEG_X => (btags(w.get_block(pos.x - 1, pos.y, pos.z)) & T_COCOA) != 0,
        SUP_COCOA_POS_X => (btags(w.get_block(pos.x + 1, pos.y, pos.z)) & T_COCOA) != 0,
        SUP_UPPER_HALF => {
            let below = w.get_block(pos.x, pos.y - 1, pos.z);
            let below_flags = tbl.flags.get(below as usize).copied().unwrap_or(0);
            b.state(below).block == b.state(st).block && (below_flags & F_LOWER_HALF != 0)
        }
        SUP_SIDE_POS_Y => collides(w.get_block(pos.x, pos.y + 1, pos.z)),
        SUP_SIDE_NEG_X => collides(w.get_block(pos.x - 1, pos.y, pos.z)),
        SUP_SIDE_POS_X => collides(w.get_block(pos.x + 1, pos.y, pos.z)),
        SUP_SIDE_NEG_Z => collides(w.get_block(pos.x, pos.y, pos.z - 1)),
        SUP_SIDE_POS_Z => collides(w.get_block(pos.x, pos.y, pos.z + 1)),
        SUP_CEILING_CENTER => super::redstone::data::sturdy_center(w.get_block(pos.x, pos.y + 1, pos.z), super::redstone::data::DOWN),
        _ => true,
    };
    if ok {
        return false;
    }
    pop_dim(g, dim, pos, st, sup != SUP_UPPER_HALF, st_flags, tbl.water_state);
    true
}

/// Break a block that lost its support: drops (preserving BE NBT), particles for viewers.
fn pop_dim(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16, drops: bool, st_flags: u8, water_state: u16) {
    let mut drop_list = if drops && g.rules.bool("block_drops") {
        let mut list = super::loot::block_drops(st, 0);
        let cp = rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let ch = g.dim_world(dim).chunks.get(&cp).map(|s| s.chunk.as_ref());
        super::blockent::apply_be_break_drops(ch, pos, st, &crate::stack::Stack::EMPTY, false, &mut list);
        list
    } else {
        Vec::new()
    };
    let new = if st_flags & F_WATERLOGGED != 0 { water_state } else { 0 };
    g.dim_world_mut(dim).set_block(pos, new);
    let f = out::frame(out::level_event(2001, pos, st as i32));
    g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
    for d in drop_list.drain(..) {
        if !d.is_empty() {
            let (at, vel) = crate::item_drops::pop_resource_pos_vel(pos);
            entity::spawn_item_in(g, dim, at, vel, d, 10);
        }
    }
}

fn facing_back_code(b: &rine_data::blocks::Blocks, st: u16) -> u8 {
    // `facing` points away from the wall the block hangs on
    match b.get_prop(st, "facing") {
        Some("north") => SUP_SIDE_POS_Z,
        Some("south") => SUP_SIDE_NEG_Z,
        Some("west") => SUP_SIDE_POS_X,
        Some("east") => SUP_SIDE_NEG_X,
        _ => SUP_NONE,
    }
}

fn classify_support(b: &rine_data::blocks::Blocks, short: &str, st: u16) -> u8 {
    // attached to a wall
    if short.ends_with("wall_torch") || short.ends_with("_wall_sign") || short.ends_with("_wall_banner") || short == "ladder" {
        return facing_back_code(b, st);
    }
    // buttons, levers, grindstones: `face` = floor / wall / ceiling
    if short.ends_with("_button") || short == "lever" {
        return match b.get_prop(st, "face") {
            Some("floor") => SUP_FLOOR,
            Some("ceiling") => SUP_SIDE_POS_Y,
            Some("wall") => facing_back_code(b, st),
            _ => SUP_NONE,
        };
    }
    if short == "lantern" || short == "soul_lantern" || short == "copper_lantern" || short.ends_with("_copper_lantern") {
        return if b.get_prop(st, "hanging") == Some("true") { SUP_SIDE_POS_Y } else { SUP_FLOOR };
    }
    // wall hanging signs keep the default canSurvive (always true)
    if short.ends_with("_wall_hanging_sign") {
        return SUP_NONE;
    }
    if short.ends_with("_hanging_sign") {
        return SUP_CEILING_CENTER;
    }
    // cocoa hangs on `#supports_cocoa` in the direction of `facing`
    if short == "cocoa" {
        return match b.get_prop(st, "facing") {
            Some("north") => SUP_COCOA_NEG_Z,
            Some("south") => SUP_COCOA_POS_Z,
            Some("west") => SUP_COCOA_NEG_X,
            Some("east") => SUP_COCOA_POS_X,
            _ => SUP_NONE,
        };
    }
    if short == "snow" {
        return SUP_SNOW;
    }
    if short == "nether_wart" {
        return SUP_NETHER_WART;
    }
    if short == "sugar_cane" {
        return SUP_SUGAR_CANE;
    }
    if short == "cactus" {
        return SUP_CACTUS;
    }
    if short == "bamboo" || short == "bamboo_sapling" {
        return SUP_BAMBOO;
    }
    if matches!(short, "wheat" | "carrots" | "potatoes" | "beetroots" | "torchflower_crop") {
        return SUP_CROPS;
    }
    if matches!(short, "melon_stem" | "pumpkin_stem" | "attached_melon_stem" | "attached_pumpkin_stem") {
        return SUP_STEM_CROPS;
    }
    if short == "wither_rose" {
        return SUP_WITHER_ROSE;
    }
    if matches!(short, "dead_bush" | "short_dry_grass" | "tall_dry_grass") {
        return SUP_DRY_VEGETATION;
    }
    if matches!(short, "crimson_fungus" | "warped_fungus" | "crimson_roots" | "warped_roots" | "nether_sprouts") {
        return SUP_NETHER_PLANT;
    }
    // two-block plants and doors
    if matches!(short, "tall_grass" | "large_fern" | "sunflower" | "lilac" | "rose_bush" | "peony" | "pitcher_plant" | "tall_seagrass")
        || short.ends_with("_door")
    {
        return match b.get_prop(st, "half") {
            Some("upper") => SUP_UPPER_HALF,
            Some("lower") => {
                if short.ends_with("_door") || short == "tall_seagrass" {
                    SUP_FLOOR
                } else {
                    SUP_VEGETATION
                }
            }
            _ => SUP_NONE,
        };
    }
    if matches!(
        short,
        "short_grass" | "fern" | "dandelion" | "golden_dandelion" | "poppy" | "blue_orchid" | "allium" | "azure_bluet" | "oxeye_daisy" | "cornflower"
            | "lily_of_the_valley" | "torchflower" | "pink_petals" | "wildflowers" | "sweet_berry_bush" | "bush" | "firefly_bush" | "red_shrub"
            | "open_eyeblossom" | "closed_eyeblossom" | "azalea" | "flowering_azalea"
    ) || short.ends_with("_sapling")
        || short.ends_with("_tulip")
    {
        return SUP_VEGETATION;
    }
    let floor = matches!(
        short,
        "leaf_litter" | "brown_mushroom" | "red_mushroom" | "cactus_flower" | "torch" | "soul_torch" | "redstone_torch" | "copper_torch"
            | "moss_carpet" | "pale_moss_carpet" | "rail" | "powered_rail" | "detector_rail" | "activator_rail" | "redstone_wire"
            | "repeater" | "comparator" | "frogspawn"
    ) || short.ends_with("_carpet")
        || short.ends_with("_pressure_plate")
        || short.ends_with("_sign")
        || short.ends_with("_banner");
    if floor {
        SUP_FLOOR
    } else {
        SUP_NONE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn support_table_matches_vanilla_rules() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let tbl = support_table();
        let sup = |s: &str| tbl.support[b.parse_state(s).expect(s) as usize];
        let flg = |s: &str| tbl.flags[b.parse_state(s).expect(s) as usize];

        assert_eq!(sup("minecraft:stone"), SUP_NONE);
        assert!(flg("minecraft:stone") & F_COLLIDES != 0);
        assert_eq!(sup("minecraft:short_grass"), SUP_VEGETATION);
        assert_eq!(sup("minecraft:snow[layers=1]"), SUP_SNOW);
        assert_eq!(sup("minecraft:nether_wart"), SUP_NETHER_WART);
        assert_eq!(sup("minecraft:sugar_cane"), SUP_SUGAR_CANE);
        assert_eq!(sup("minecraft:cactus"), SUP_CACTUS);
        assert_eq!(sup("minecraft:cocoa[facing=north]"), SUP_COCOA_NEG_Z);
        assert_eq!(sup("minecraft:bamboo"), SUP_BAMBOO);
        assert_eq!(sup("minecraft:dead_bush"), SUP_DRY_VEGETATION);
        assert!(tbl.block_tags[b.block("minecraft:ice").unwrap().id as usize] & T_CANNOT_SNOW != 0);
        assert!(tbl.block_tags[b.block("minecraft:packed_ice").unwrap().id as usize] & T_CANNOT_SNOW != 0);
        assert!(tbl.block_tags[b.block("minecraft:barrier").unwrap().id as usize] & T_CANNOT_SNOW != 0);
        assert!(tbl.block_tags[b.block("minecraft:soul_sand").unwrap().id as usize] & T_NETHER_WART != 0);
        assert!(tbl.block_tags[b.block("minecraft:jungle_log").unwrap().id as usize] & T_COCOA != 0);
        assert_eq!(sup("minecraft:wall_torch[facing=east]"), SUP_SIDE_NEG_X);
        assert_eq!(sup("minecraft:oak_button[face=floor]"), SUP_FLOOR);
        assert_eq!(sup("minecraft:oak_button[face=wall,facing=north]"), SUP_SIDE_POS_Z);
        assert_eq!(sup("minecraft:oak_button[face=ceiling]"), SUP_SIDE_POS_Y);
        assert_eq!(sup("minecraft:lantern[hanging=true]"), SUP_SIDE_POS_Y);
        assert_eq!(sup("minecraft:lantern[hanging=false]"), SUP_FLOOR);
        assert!(flg("minecraft:lantern[waterlogged=true]") & F_WATERLOGGED != 0);
        assert_eq!(sup("minecraft:oak_hanging_sign"), SUP_CEILING_CENTER);
        assert_eq!(sup("minecraft:oak_wall_hanging_sign"), SUP_NONE);
        assert_eq!(sup("minecraft:tall_grass[half=lower]"), SUP_VEGETATION);
        assert_eq!(sup("minecraft:tall_grass[half=upper]"), SUP_UPPER_HALF);
        assert!(flg("minecraft:tall_grass[half=lower]") & F_LOWER_HALF != 0);
        assert_eq!(sup("minecraft:oak_door[half=lower]"), SUP_FLOOR);
        assert_eq!(sup("minecraft:oak_door[half=upper]"), SUP_UPPER_HALF);
        assert_eq!(sup("minecraft:rail[waterlogged=true]"), SUP_FLOOR);
        assert!(flg("minecraft:rail[waterlogged=true]") & F_WATERLOGGED != 0);
    }
}
