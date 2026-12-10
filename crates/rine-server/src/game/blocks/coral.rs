//! Coral drying, survival, and placement: `CoralBlock`,
//! `BaseCoralPlantTypeBlock`, `BaseCoralPlantBlock`, `CoralPlantBlock`,
//! `BaseCoralFanBlock`, `CoralFanBlock`, `BaseCoralWallFanBlock`,
//! `CoralWallFanBlock`, and `StandingAndWallBlockItem` for coral fans.

use super::props::{getb, has as has_prop, setb, Pr};
use super::{beh, block_id, block_of, default_state, Beh, PlaceCtx};
use crate::game::redstone::data::{self, step, ALL, DOWN, UP};
use crate::game::redstone::engine::{self, fl, prio, Lvl, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

const AIR: u16 = 0;

const SPECIES: [&str; 5] = ["tube", "brain", "bubble", "fire", "horn"];

const CF_WATER: u8 = 1 << 0;
const CF_FULL_WATER: u8 = 1 << 1;
const CF_WATERLOGGED: u8 = 1 << 2;
const CF_LIVE: u8 = 1 << 3;

struct T {
    /// Target dead state for live coral states (0 if not live coral).
    dead_state: Vec<u16>,
    /// Per-state flags: CF_WATER | CF_FULL_WATER | CF_WATERLOGGED | CF_LIVE.
    flags_state: Vec<u8>,
    /// Per-state horizontal facing (2..=5) for coral wall fans, 0 otherwise.
    wall_facing: Vec<u8>,
    /// Wall fan block id for a floor coral fan block id (0 if not a floor fan).
    wall_of_fan: Vec<u16>,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        let n_blocks = blocks.blocks.len();
        let n_states = blocks.states.len();

        let mut dead_block_for = vec![0u16; n_blocks];
        let mut live_block = vec![false; n_blocks];
        let mut wall_of_fan = vec![0u16; n_blocks];

        for sp in SPECIES {
            let live_blk = block_id(&format!("{sp}_coral_block"));
            let dead_blk = block_id(&format!("dead_{sp}_coral_block"));
            if live_blk != u16::MAX && dead_blk != u16::MAX {
                live_block[live_blk as usize] = true;
                dead_block_for[live_blk as usize] = dead_blk;
            }

            let live_plant = block_id(&format!("{sp}_coral"));
            let dead_plant = block_id(&format!("dead_{sp}_coral"));
            if live_plant != u16::MAX && dead_plant != u16::MAX {
                live_block[live_plant as usize] = true;
                dead_block_for[live_plant as usize] = dead_plant;
            }

            let live_fan = block_id(&format!("{sp}_coral_fan"));
            let dead_fan = block_id(&format!("dead_{sp}_coral_fan"));
            let live_wall = block_id(&format!("{sp}_coral_wall_fan"));
            let dead_wall = block_id(&format!("dead_{sp}_coral_wall_fan"));

            if live_fan != u16::MAX && dead_fan != u16::MAX {
                live_block[live_fan as usize] = true;
                dead_block_for[live_fan as usize] = dead_fan;
            }
            if live_wall != u16::MAX && dead_wall != u16::MAX {
                live_block[live_wall as usize] = true;
                dead_block_for[live_wall as usize] = dead_wall;
            }
            if live_fan != u16::MAX && live_wall != u16::MAX {
                wall_of_fan[live_fan as usize] = live_wall;
            }
            if dead_fan != u16::MAX && dead_wall != u16::MAX {
                wall_of_fan[dead_fan as usize] = dead_wall;
            }
        }

        let mut dead_state = vec![0u16; n_states];
        let mut flags_state = vec![0u8; n_states];
        let mut wall_facing = vec![0u8; n_states];

        for st_idx in 0..n_states {
            let st = st_idx as u16;
            let blk = block_of(st);
            let blki = blk as usize;
            let mut f = 0u8;
            if blocks.has(st, flag::WATER) {
                f |= CF_WATER;
                if blocks.state(st).fluid_level == 8 {
                    f |= CF_FULL_WATER;
                }
            }
            if has_prop(st, Pr::Waterlogged) && getb(st, Pr::Waterlogged) {
                f |= CF_WATERLOGGED;
            }
            if live_block[blki] {
                f |= CF_LIVE;
                let d_blk = dead_block_for[blki];
                if d_blk != 0 {
                    let mut d_st = blocks.blocks[d_blk as usize].default_state as u16;
                    if has_prop(d_st, Pr::Waterlogged) {
                        d_st = setb(d_st, Pr::Waterlogged, false);
                    }
                    if has_prop(st, Pr::Facing) && has_prop(d_st, Pr::Facing) {
                        d_st = data::set(d_st, data::P::Facing, data::get(st, data::P::Facing));
                    }
                    dead_state[st_idx] = d_st;
                }
            }
            let b_name = blocks.blocks[blki].name.strip_prefix("minecraft:").unwrap_or(&blocks.blocks[blki].name);
            if b_name.ends_with("_coral_wall_fan") && has_prop(st, Pr::Facing) {
                wall_facing[st_idx] = data::get(st, data::P::Facing);
            }
            flags_state[st_idx] = f;
        }

        T { dead_state, flags_state, wall_facing, wall_of_fan }
    })
}

pub fn classify(n: &str) -> Option<Beh> {
    let base = n.strip_prefix("dead_");
    let (is_dead, stem) = match base {
        Some(s) => (true, s),
        None => (false, n),
    };
    if let Some(sp) = stem.strip_suffix("_coral_block") {
        if !is_dead && SPECIES.contains(&sp) {
            return Some(Beh::CoralBlock);
        }
    } else if let Some(sp) = stem.strip_suffix("_coral") {
        if SPECIES.contains(&sp) {
            return Some(Beh::CoralPlant);
        }
    } else if let Some(sp) = stem.strip_suffix("_coral_fan") {
        if SPECIES.contains(&sp) {
            return Some(Beh::CoralFan);
        }
    } else if let Some(sp) = stem.strip_suffix("_coral_wall_fan") {
        if SPECIES.contains(&sp) {
            return Some(Beh::CoralWallFan);
        }
    }
    None
}

#[inline]
fn is_water(st: u16) -> bool {
    (t().flags_state[st as usize] & CF_WATER) != 0
}

#[inline]
fn is_full_water(st: u16) -> bool {
    (t().flags_state[st as usize] & CF_FULL_WATER) != 0
}

#[inline]
fn is_waterlogged(st: u16) -> bool {
    (t().flags_state[st as usize] & CF_WATERLOGGED) != 0
}

#[inline]
fn is_live(st: u16) -> bool {
    (t().flags_state[st as usize] & CF_LIVE) != 0
}

#[inline]
fn wall_facing(st: u16) -> u8 {
    t().wall_facing[st as usize]
}

/// `CoralBlock.scanForWater`: any of the 6 neighbors has `FluidTags.WATER`.
fn scan_for_water_block<L: Lvl>(l: &L, pos: BlockPos) -> bool {
    for d in ALL {
        let (dx, dy, dz) = step(d);
        if is_water(l.get(pos.offset(dx, dy, dz))) {
            return true;
        }
    }
    false
}

/// `BaseCoralPlantTypeBlock.scanForWater`: waterlogged or adjacent water.
fn scan_for_water_plant<L: Lvl>(st: u16, l: &L, pos: BlockPos) -> bool {
    is_waterlogged(st) || scan_for_water_block(l, pos)
}

#[inline]
fn schedule_die<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let delay = 60 + rs.rng.next_int(40) as u32;
    engine::schedule(rs, l, pos, block_of(st), delay, prio::NORMAL);
}

#[inline]
fn can_survive_floor<L: Lvl>(l: &L, pos: BlockPos) -> bool {
    data::sturdy(l.get(pos.offset(0, -1, 0)), UP)
}

#[inline]
fn can_survive_wall<L: Lvl>(l: &L, pos: BlockPos, facing: u8) -> bool {
    let (dx, dy, dz) = step(data::opposite(facing));
    data::sturdy(l.get(pos.offset(dx, dy, dz)), facing)
}

fn looking_dirs(ctx: &PlaceCtx, pos: BlockPos) -> [u8; 6] {
    let mut dirs = super::plants::ordered_by_nearest(ctx.yaw, ctx.pitch);
    if ctx.clicked != pos {
        let want = data::opposite(ctx.face);
        if let Some(i) = dirs.iter().position(|&d| d == want) {
            dirs.copy_within(0..i, 1);
            dirs[0] = want;
        }
    }
    dirs
}

fn wall_placement<L: Lvl>(l: &L, wall_blk: u16, pos: BlockPos, wl: bool, dirs: &[u8; 6]) -> Option<u16> {
    if wall_blk == 0 || wall_blk == u16::MAX {
        return None;
    }
    let def = rine_data::get().blocks.blocks[wall_blk as usize].default_state as u16;
    let base = setb(def, Pr::Waterlogged, wl);
    for &d in dirs {
        if d >= 2 {
            let facing = data::opposite(d);
            if can_survive_wall(l, pos, facing) {
                return Some(data::set(base, data::P::Facing, facing));
            }
        }
    }
    None
}

/// `BaseCoralPlantTypeBlock.getStateForPlacement` and `StandingAndWallBlockItem.getPlacementState`.
pub fn placement<L: Lvl>(l: &L, st: u16, pos: BlockPos, ctx: &PlaceCtx) -> Option<u16> {
    match beh(st) {
        Beh::CoralBlock => Some(st),
        Beh::CoralPlant => {
            let wl = is_full_water(l.get(pos));
            can_survive_floor(l, pos).then(|| setb(st, Pr::Waterlogged, wl))
        }
        Beh::CoralWallFan => {
            let wl = is_full_water(l.get(pos));
            let dirs = looking_dirs(ctx, pos);
            wall_placement(l, block_of(st), pos, wl, &dirs)
        }
        Beh::CoralFan => {
            let wl = is_full_water(l.get(pos));
            let dirs = looking_dirs(ctx, pos);
            let floor_cand = setb(st, Pr::Waterlogged, wl);
            let wall_blk = t().wall_of_fan[block_of(st) as usize];
            let wall_cand = wall_placement(l, wall_blk, pos, wl, &dirs);
            for d in dirs {
                if d == UP {
                    continue;
                }
                if d == DOWN {
                    if can_survive_floor(l, pos) {
                        return Some(floor_cand);
                    }
                } else if let Some(wc) = wall_cand {
                    return Some(wc);
                }
            }
            None
        }
        _ => Some(st),
    }
}

/// `CoralBlock.getStateForPlacement` schedules the die tick when placed by a player.
pub fn placed_by<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    if beh(st) == Beh::CoralBlock && !scan_for_water_block(l, pos) {
        schedule_die(rs, l, st, pos);
    }
}

/// `CoralPlantBlock.onPlace`, `CoralFanBlock.onPlace`, `CoralWallFanBlock.onPlace`.
pub fn on_place<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    if is_live(st) && !scan_for_water_plant(st, l, pos) {
        schedule_die(rs, l, st, pos);
    }
}

/// `CoralBlock.updateShape` and `BaseCoralPlantTypeBlock` / `Coral*` `updateShape`.
pub fn update_shape<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, dir: u8) -> u16 {
    match beh(st) {
        Beh::CoralBlock => {
            if !scan_for_water_block(l, pos) {
                schedule_die(rs, l, st, pos);
            }
            st
        }
        Beh::CoralPlant | Beh::CoralFan => {
            if dir == DOWN && !can_survive_floor(l, pos) {
                return AIR;
            }
            if is_live(st) && !scan_for_water_plant(st, l, pos) {
                schedule_die(rs, l, st, pos);
            }
            st
        }
        Beh::CoralWallFan => {
            let facing = wall_facing(st);
            if data::opposite(dir) == facing && !can_survive_wall(l, pos, facing) {
                return AIR;
            }
            if is_live(st) && !scan_for_water_plant(st, l, pos) {
                schedule_die(rs, l, st, pos);
            }
            st
        }
        _ => st,
    }
}

/// `CoralBlock.tick`, `CoralPlantBlock.tick`, `CoralFanBlock.tick`, `CoralWallFanBlock.tick`.
pub fn tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let dry = match beh(st) {
        Beh::CoralBlock => !scan_for_water_block(l, pos),
        Beh::CoralPlant | Beh::CoralFan | Beh::CoralWallFan => is_live(st) && !scan_for_water_plant(st, l, pos),
        _ => false,
    };
    if dry {
        let dead = t().dead_state[st as usize];
        if dead != 0 {
            engine::set_block(rs, l, pos, dead, fl::CLIENTS, UPDATE_LIMIT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testw::World as TW;
    use super::*;
    use crate::game::redstone::data::{EAST, NORTH, SOUTH, WEST};

    fn s(n: &str) -> u16 {
        default_state(n)
    }

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    fn pctx(face: u8, yaw: f32, pitch: f32, clicked: BlockPos) -> PlaceCtx {
        PlaceCtx { face, cursor: (0.5, 0.5, 0.5), yaw, pitch, sneaking: false, clicked }
    }

    #[test]
    fn coral_tables_cover_all_five_species() {
        rine_data::init();
        let tbl = t();
        for sp in SPECIES {
            assert_eq!(classify(&format!("{sp}_coral_block")), Some(Beh::CoralBlock));
            assert_eq!(classify(&format!("dead_{sp}_coral_block")), None);
            assert_eq!(classify(&format!("{sp}_coral")), Some(Beh::CoralPlant));
            assert_eq!(classify(&format!("dead_{sp}_coral")), Some(Beh::CoralPlant));
            assert_eq!(classify(&format!("{sp}_coral_fan")), Some(Beh::CoralFan));
            assert_eq!(classify(&format!("dead_{sp}_coral_fan")), Some(Beh::CoralFan));
            assert_eq!(classify(&format!("{sp}_coral_wall_fan")), Some(Beh::CoralWallFan));
            assert_eq!(classify(&format!("dead_{sp}_coral_wall_fan")), Some(Beh::CoralWallFan));

            let cb = s(&format!("{sp}_coral_block"));
            assert_eq!(tbl.dead_state[cb as usize], s(&format!("dead_{sp}_coral_block")));

            let cp = s(&format!("{sp}_coral"));
            assert_eq!(tbl.dead_state[cp as usize], setb(s(&format!("dead_{sp}_coral")), Pr::Waterlogged, false));

            let cf = s(&format!("{sp}_coral_fan"));
            assert_eq!(tbl.dead_state[cf as usize], setb(s(&format!("dead_{sp}_coral_fan")), Pr::Waterlogged, false));

            for dir in [NORTH, EAST, SOUTH, WEST] {
                let lw = data::set(setb(s(&format!("{sp}_coral_wall_fan")), Pr::Waterlogged, true), data::P::Facing, dir);
                let dw = data::set(setb(s(&format!("dead_{sp}_coral_wall_fan")), Pr::Waterlogged, false), data::P::Facing, dir);
                assert_eq!(tbl.dead_state[lw as usize], dw);
            }
        }
    }

    #[test]
    fn coral_block_dries_after_60_to_99_ticks_when_placed_without_water() {
        let mut rs = Rs::default();
        let mut w = TW::new();
        let pos = p(0, 64, 0);
        let live = s("tube_coral_block");
        let dead = s("dead_tube_coral_block");
        engine::set_block(&mut rs, &mut w, pos, live, fl::ALL, UPDATE_LIMIT);
        engine::placed_by(&mut rs, &mut w, pos);

        for _ in 0..59 {
            w.tick(&mut rs);
            assert_eq!(w.get(pos), live, "must stay live before tick 60");
        }
        for _ in 59..100 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(pos), dead);
    }

    #[test]
    fn coral_block_water_neighbor_prevents_drying_until_removed() {
        let mut rs = Rs::default();
        let mut w = TW::new();
        let pos = p(0, 64, 0);
        let wp = p(1, 64, 0);
        let live = s("brain_coral_block");
        let dead = s("dead_brain_coral_block");

        w.put(wp, s("water"));
        engine::set_block(&mut rs, &mut w, pos, live, fl::ALL, UPDATE_LIMIT);
        engine::placed_by(&mut rs, &mut w, pos);
        for _ in 0..120 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(pos), live, "adjacent water keeps coral block alive");

        // Removing water schedules drying via updateShape; restoring water before due cancels drying.
        engine::set_block(&mut rs, &mut w, wp, 0, fl::ALL, UPDATE_LIMIT);
        for _ in 0..50 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(pos), live);
        engine::set_block(&mut rs, &mut w, wp, setb(s("oak_stairs"), Pr::Waterlogged, true), fl::ALL, UPDATE_LIMIT);
        for _ in 0..60 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(pos), live, "waterlogged neighbor counts as water");

        // Remove water again and let it finish drying.
        engine::set_block(&mut rs, &mut w, wp, 0, fl::ALL, UPDATE_LIMIT);
        for _ in 0..105 {
            w.tick(&mut rs);
        }
        assert_eq!(w.get(pos), dead);
    }

    #[test]
    fn coral_plant_and_wall_fan_dry_with_waterlogged_false_and_keep_facing() {
        let mut rs = Rs::default();
        let mut w = TW::new();
        w.put(p(0, 63, 0), s("stone"));
        w.put(p(4, 64, 0), s("stone"));

        let dry_plant = setb(s("fire_coral"), Pr::Waterlogged, false);
        engine::set_block(&mut rs, &mut w, p(0, 64, 0), dry_plant, fl::ALL, UPDATE_LIMIT);

        let wall_pos = p(5, 64, 0);
        let dry_wall = data::set(setb(s("horn_coral_wall_fan"), Pr::Waterlogged, false), data::P::Facing, EAST);
        engine::set_block(&mut rs, &mut w, wall_pos, dry_wall, fl::ALL, UPDATE_LIMIT);

        // Waterlogged coral fan stays alive indefinitely.
        w.put(p(2, 63, 0), s("stone"));
        let wet_fan = setb(s("bubble_coral_fan"), Pr::Waterlogged, true);
        engine::set_block(&mut rs, &mut w, p(2, 64, 0), wet_fan, fl::ALL, UPDATE_LIMIT);

        for _ in 0..110 {
            w.tick(&mut rs);
        }

        assert_eq!(w.get(p(0, 64, 0)), setb(s("dead_fire_coral"), Pr::Waterlogged, false));
        assert_eq!(w.get(wall_pos), data::set(setb(s("dead_horn_coral_wall_fan"), Pr::Waterlogged, false), data::P::Facing, EAST));
        assert_eq!(w.get(p(2, 64, 0)), wet_fan);
    }

    #[test]
    fn coral_survival_pops_when_support_removed() {
        let mut rs = Rs::default();
        let mut w = TW::new();

        // Waterlogged floor coral plant leaves water when stone below breaks.
        w.put(p(0, 63, 0), s("stone"));
        let wet_plant = setb(s("tube_coral"), Pr::Waterlogged, true);
        w.put(p(0, 64, 0), wet_plant);
        engine::set_block(&mut rs, &mut w, p(0, 63, 0), 0, fl::ALL, UPDATE_LIMIT);
        assert_eq!(w.get(p(0, 64, 0)), s("water"));
        assert_eq!(w.dropped, vec![(p(0, 64, 0), wet_plant)]);

        // Dead coral wall fan breaks only when the wall behind its facing breaks.
        w.dropped.clear();
        w.put(p(5, 64, 0), s("stone"));
        w.put(p(6, 65, 0), s("stone"));
        let dead_wall = data::set(setb(s("dead_brain_coral_wall_fan"), Pr::Waterlogged, false), data::P::Facing, EAST);
        w.put(p(6, 64, 0), dead_wall);
        engine::set_block(&mut rs, &mut w, p(6, 65, 0), 0, fl::ALL, UPDATE_LIMIT);
        assert_eq!(w.get(p(6, 64, 0)), dead_wall, "unrelated neighbor must not break wall fan");
        engine::set_block(&mut rs, &mut w, p(5, 64, 0), 0, fl::ALL, UPDATE_LIMIT);
        assert_eq!(w.get(p(6, 64, 0)), 0);
        assert_eq!(w.dropped, vec![(p(6, 64, 0), dead_wall)]);
    }

    #[test]
    fn coral_fan_standing_and_wall_placement_and_waterlogging() {
        let mut w = TW::new();
        let fan = s("tube_coral_fan");
        let dead_fan = s("dead_tube_coral_fan");

        // No sturdy support -> None.
        assert_eq!(placement(&w, fan, p(0, 64, 0), &pctx(UP, 0.0, 0.0, p(0, 63, 0))), None);

        // Sturdy floor -> floor fan, dry in air, waterlogged in full water, dry in flowing water.
        w.put(p(0, 63, 0), s("stone"));
        assert_eq!(
            placement(&w, fan, p(0, 64, 0), &pctx(UP, 0.0, 0.0, p(0, 63, 0))),
            Some(setb(fan, Pr::Waterlogged, false))
        );
        w.put(p(0, 64, 0), s("water"));
        assert_eq!(
            placement(&w, fan, p(0, 64, 0), &pctx(UP, 0.0, 0.0, p(0, 63, 0))),
            Some(setb(fan, Pr::Waterlogged, true))
        );
        // Flowing water level=1 (fluid_level=7) is not full -> waterlogged=false.
        w.put(p(0, 64, 0), super::super::props::seti(s("water"), Pr::Level, 1));
        assert_eq!(
            placement(&w, fan, p(0, 64, 0), &pctx(UP, 0.0, 0.0, p(0, 63, 0))),
            Some(setb(fan, Pr::Waterlogged, false))
        );

        // Side click on sturdy wall -> wall fan facing away from the wall (both live and dead).
        w.put(p(10, 64, 0), s("stone"));
        let placed_live = placement(&w, fan, p(11, 64, 0), &pctx(EAST, 90.0, 0.0, p(10, 64, 0)));
        assert_eq!(placed_live, Some(data::set(setb(s("tube_coral_wall_fan"), Pr::Waterlogged, false), data::P::Facing, EAST)));
        w.put(p(11, 64, 0), s("water"));
        let placed_dead = placement(&w, dead_fan, p(11, 64, 0), &pctx(EAST, 90.0, 0.0, p(10, 64, 0)));
        assert_eq!(placed_dead, Some(data::set(setb(s("dead_tube_coral_wall_fan"), Pr::Waterlogged, true), data::P::Facing, EAST)));
    }

    #[test]
    fn game_coral_placement_and_drying() {
        use crate::config::Config;
        use crate::game::{interact, Game};
        use crate::net::{ClientInfo, NewPlayer, Out, Shared};
        use crate::stack::Stack;
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use std::sync::Arc;

        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-coral-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            vanilla_vegetation: false,
            generate_structures: false,
            view_distance: 2,
            ..Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
        let sc = rine_world::ChunkPos::of_block(g.spawn[0] as i32, g.spawn[2] as i32);
        g.world.request(sc);
        while !g.world.chunks.contains_key(&sc) {
            let tick = g.tick;
            g.world.collect_loaded(tick);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        let _ = shared.new_players.send(NewPlayer {
            uuid: uuid::Uuid::from_u128(1),
            name: "coraltester".to_string(),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().next().unwrap().slot;
        let base = BlockPos::new(g.spawn[0] as i32, 200, g.spawn[2] as i32);

        g.world.set_block(base, s("stone"));
        g.world.set_block(base.offset(0, 1, 0), 0);
        g.world.set_block(base.offset(1, 1, 0), 0);
        g.do_tick();

        let p_mut = g.player(slot).unwrap();
        p_mut.gamemode = 1;
        p_mut.pos = [base.x as f64 + 3.5, base.y as f64, base.z as f64 + 0.5];
        p_mut.yaw = 90.0;
        p_mut.pitch = 0.0;
        let blk_item = super::super::item_id("tube_coral_block");
        let fan_item = super::super::item_id("tube_coral_fan");
        p_mut.inv.slots[36] = Stack::new(blk_item, 1);
        p_mut.inv.slots[37] = Stack::new(fan_item, 1);

        // Place live coral block on top of stone, then live coral fan on its east side.
        p_mut.held = 0;
        interact::use_item_on(&mut g, slot, 0, base, UP, (0.5, 1.0, 0.5), 1);
        let blk_pos = base.offset(0, 1, 0);
        assert_eq!(g.world.get_block(blk_pos.x, blk_pos.y, blk_pos.z), s("tube_coral_block"));

        g.player(slot).unwrap().held = 1;
        interact::use_item_on(&mut g, slot, 0, blk_pos, EAST, (1.0, 0.5, 0.5), 2);
        let fan_pos = blk_pos.offset(1, 0, 0);
        assert_eq!(
            g.world.get_block(fan_pos.x, fan_pos.y, fan_pos.z),
            data::set(setb(s("tube_coral_wall_fan"), Pr::Waterlogged, false), data::P::Facing, EAST)
        );

        for _ in 0..110 {
            g.do_tick();
        }
        assert_eq!(g.world.get_block(blk_pos.x, blk_pos.y, blk_pos.z), s("dead_tube_coral_block"));
        assert_eq!(
            g.world.get_block(fan_pos.x, fan_pos.y, fan_pos.z),
            data::set(setb(s("dead_tube_coral_wall_fan"), Pr::Waterlogged, false), data::P::Facing, EAST)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
