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

const F_AIR: u8 = 1 << 0;
const F_COLLIDES: u8 = 1 << 1;
const F_SNOW: u8 = 1 << 2;
const F_BLOCKS_SNOW: u8 = 1 << 3;
const F_LOWER_HALF: u8 = 1 << 4;
const F_WATERLOGGED: u8 = 1 << 5;

struct SupportTable {
    support: Vec<u8>,
    flags: Vec<u8>,
    water_state: u16,
}

fn support_table() -> &'static SupportTable {
    static TABLE: OnceLock<SupportTable> = OnceLock::new();
    TABLE.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let n = b.states.len();
        let mut support_col = vec![SUP_NONE; n];
        let mut flags = vec![0u8; n];
        for st_idx in 0..n {
            let st = st_idx as u16;
            let mut fl = 0u8;
            if b.is_air(st) {
                fl |= F_AIR;
            } else if !b.has(st, flag::NO_COLLISION) && !b.has(st, flag::WATER) && !b.has(st, flag::LAVA) {
                fl |= F_COLLIDES;
            }
            let name = b.block_of(st).name.as_str();
            let short = name.strip_prefix("minecraft:").unwrap_or(name);
            if short == "snow" {
                fl |= F_SNOW;
            }
            if matches!(name, "minecraft:ice" | "minecraft:packed_ice" | "minecraft:barrier") {
                fl |= F_BLOCKS_SNOW;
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
            water_state: b.default_state("minecraft:water"),
        }
    })
}

pub fn settle(g: &mut Game) {
    let mut work = std::mem::take(&mut g.world.touched);
    if work.is_empty() {
        return;
    }
    let mut queued: AHashSet<BlockPos> = work.iter().copied().collect();
    let mut i = 0;
    while i < work.len() && i < MAX_WORK {
        let p = work[i];
        i += 1;
        for n in [p, p.offset(0, 1, 0), p.offset(0, -1, 0), p.offset(1, 0, 0), p.offset(-1, 0, 0), p.offset(0, 0, 1), p.offset(0, 0, -1)] {
            if check(g, n) && queued.insert(n) {
                work.push(n);
            }
        }
        // positions changed by `check` were recorded in `touched` again;
        // they are already in `work`, so drop the duplicates
        g.world.touched.clear();
    }
    if i < work.len() {
        g.world.touched.extend_from_slice(&work[i..]);
    }
}

/// Re-evaluate one position. Returns true if the block there changed.
fn check(g: &mut Game, pos: BlockPos) -> bool {
    let st = g.world.get_block(pos.x, pos.y, pos.z);
    if st == 0 {
        return false;
    }
    let tbl = support_table();
    let st_flags = tbl.flags.get(st as usize).copied().unwrap_or(F_AIR);
    if st_flags & F_AIR != 0 {
        return false;
    }
    // chests join and split with their neighbours (`ChestBlock.updateShape`)
    if let Some(ns) = super::blockinv::chest_update(g, pos, st) {
        g.world.set_block(pos, ns);
        return true;
    }
    // grass/podzol/mycelium `snowy` is vanilla `updateShape` in `blocks::grass`
    let sup = tbl.support.get(st as usize).copied().unwrap_or(SUP_NONE);
    if sup == SUP_NONE {
        return false;
    }
    let b = &rine_data::get().blocks;
    let collides = |s: u16| (tbl.flags.get(s as usize).copied().unwrap_or(0) & F_COLLIDES) != 0;
    let ok = match sup {
        SUP_FLOOR => {
            let below = g.world.get_block(pos.x, pos.y - 1, pos.z);
            let below_flags = tbl.flags.get(below as usize).copied().unwrap_or(0);
            b.state(below).block == b.state(st).block
                || (below_flags & F_COLLIDES != 0) && !((st_flags & F_SNOW != 0) && (below_flags & F_BLOCKS_SNOW != 0))
        }
        SUP_UPPER_HALF => {
            let below = g.world.get_block(pos.x, pos.y - 1, pos.z);
            let below_flags = tbl.flags.get(below as usize).copied().unwrap_or(0);
            b.state(below).block == b.state(st).block && (below_flags & F_LOWER_HALF != 0)
        }
        SUP_SIDE_POS_Y => collides(g.world.get_block(pos.x, pos.y + 1, pos.z)),
        SUP_SIDE_NEG_X => collides(g.world.get_block(pos.x - 1, pos.y, pos.z)),
        SUP_SIDE_POS_X => collides(g.world.get_block(pos.x + 1, pos.y, pos.z)),
        SUP_SIDE_NEG_Z => collides(g.world.get_block(pos.x, pos.y, pos.z - 1)),
        SUP_SIDE_POS_Z => collides(g.world.get_block(pos.x, pos.y, pos.z + 1)),
        SUP_CEILING_CENTER => super::redstone::data::sturdy_center(g.world.get_block(pos.x, pos.y + 1, pos.z), super::redstone::data::DOWN),
        _ => true,
    };
    if ok {
        return false;
    }
    pop(g, pos, st, sup != SUP_UPPER_HALF, st_flags, tbl.water_state);
    true
}

/// Break a block that lost its support: drops, particles for viewers.
fn pop(g: &mut Game, pos: BlockPos, st: u16, drops: bool, st_flags: u8, water_state: u16) {
    let new = if st_flags & F_WATERLOGGED != 0 { water_state } else { 0 };
    g.world.set_block(pos, new);
    let f = out::frame(out::level_event(2001, pos, st as i32));
    g.send_chunk_viewers(rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
    if drops {
        for d in super::loot::block_drops(st, 0) {
            let off = entity::rand_f64((pos.x as u64) ^ ((pos.z as u64) << 20) ^ ((pos.y as u64) << 40) ^ g.tick);
            entity::spawn_item(
                g,
                [pos.x as f64 + 0.25 + off * 0.5, pos.y as f64 + 0.25, pos.z as f64 + 0.25 + (1.0 - off) * 0.5],
                [(off - 0.5) * 0.2, 0.2, (0.5 - off) * 0.2],
                d,
                10,
            );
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
    // two-block plants and doors
    if matches!(short, "tall_grass" | "large_fern" | "sunflower" | "lilac" | "rose_bush" | "peony" | "pitcher_plant" | "tall_dry_grass" | "tall_seagrass")
        || short.ends_with("_door")
    {
        return match b.get_prop(st, "half") {
            Some("upper") => SUP_UPPER_HALF,
            Some("lower") => SUP_FLOOR,
            _ => SUP_NONE,
        };
    }
    let floor = matches!(
        short,
        "short_grass" | "fern" | "dead_bush" | "dandelion" | "poppy" | "blue_orchid" | "allium" | "azure_bluet" | "oxeye_daisy" | "cornflower"
            | "lily_of_the_valley" | "wither_rose" | "torchflower" | "pink_petals" | "wildflowers" | "leaf_litter" | "brown_mushroom"
            | "red_mushroom" | "sugar_cane" | "cactus" | "cactus_flower" | "torch" | "soul_torch" | "redstone_torch" | "copper_torch"
            | "moss_carpet" | "pale_moss_carpet" | "snow" | "rail" | "powered_rail" | "detector_rail" | "activator_rail" | "redstone_wire"
            | "repeater" | "comparator" | "wheat" | "carrots" | "potatoes" | "beetroots" | "sweet_berry_bush" | "bush" | "firefly_bush"
            | "short_dry_grass" | "open_eyeblossom" | "closed_eyeblossom" | "crimson_fungus" | "warped_fungus" | "crimson_roots"
            | "warped_roots" | "nether_sprouts" | "melon_stem" | "pumpkin_stem" | "attached_melon_stem" | "attached_pumpkin_stem"
            | "flower_pot" | "bamboo_sapling" | "azalea" | "flowering_azalea" | "frogspawn"
    ) || short.ends_with("_sapling")
        || short.ends_with("_tulip")
        || short.ends_with("_carpet")
        || short.ends_with("_pressure_plate")
        || short.ends_with("_sign")
        || short.ends_with("_banner")
        || short.starts_with("potted_");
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
        assert_eq!(sup("minecraft:short_grass"), SUP_FLOOR);
        assert_eq!(sup("minecraft:snow[layers=1]"), SUP_FLOOR);
        assert!(flg("minecraft:snow[layers=1]") & F_SNOW != 0);
        assert!(flg("minecraft:ice") & F_BLOCKS_SNOW != 0);
        assert!(flg("minecraft:packed_ice") & F_BLOCKS_SNOW != 0);
        assert!(flg("minecraft:barrier") & F_BLOCKS_SNOW != 0);
        assert_eq!(sup("minecraft:wall_torch[facing=east]"), SUP_SIDE_NEG_X);
        assert_eq!(sup("minecraft:oak_button[face=floor]"), SUP_FLOOR);
        assert_eq!(sup("minecraft:oak_button[face=wall,facing=north]"), SUP_SIDE_POS_Z);
        assert_eq!(sup("minecraft:oak_button[face=ceiling]"), SUP_SIDE_POS_Y);
        assert_eq!(sup("minecraft:lantern[hanging=true]"), SUP_SIDE_POS_Y);
        assert_eq!(sup("minecraft:lantern[hanging=false]"), SUP_FLOOR);
        assert!(flg("minecraft:lantern[waterlogged=true]") & F_WATERLOGGED != 0);
        assert_eq!(sup("minecraft:oak_hanging_sign"), SUP_CEILING_CENTER);
        assert_eq!(sup("minecraft:oak_wall_hanging_sign"), SUP_NONE);
        assert_eq!(sup("minecraft:tall_grass[half=lower]"), SUP_FLOOR);
        assert_eq!(sup("minecraft:tall_grass[half=upper]"), SUP_UPPER_HALF);
        assert!(flg("minecraft:tall_grass[half=lower]") & F_LOWER_HALF != 0);
        assert_eq!(sup("minecraft:oak_door[half=lower]"), SUP_FLOOR);
        assert_eq!(sup("minecraft:oak_door[half=upper]"), SUP_UPPER_HALF);
        assert_eq!(sup("minecraft:rail[waterlogged=true]"), SUP_FLOOR);
        assert!(flg("minecraft:rail[waterlogged=true]") & F_WATERLOGGED != 0);
    }
}
