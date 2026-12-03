//! Copper weathering: `ChangeOverTimeBlock.changeOverTime` and
//! `getNextState` for the `WeatheringCopper` blocks of `NEXT_BY_BLOCK`
//! (copper block, cut copper, chiseled copper, cut copper slab and stairs,
//! copper door, trapdoor, bars, grate, bulb, lantern, chest, golem statue,
//! lightning rod, copper chain).
//!
//! Random tick only. Waxed copper is not a `ChangeOverTimeBlock`, so it has
//! no `Beh::Copper` and never changes. Oxidized copper has no next block and
//! only rolls.

use super::props::{getv, vid, Pr};
use super::{block_of, Beh, Rng};
use crate::game::redstone::engine::{self, fl, Lvl, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use rine_data::blocks::BlockInfo;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// The 15 `WeatheringCopper` families of vanilla `NEXT_BY_BLOCK`, each as
/// (unaffected, exposed, weathered, oxidized) block names. Names come from
/// `BlockItemIds` (`createSimpleCopper`, and the `copper_block` special case).
const FAMILIES: [[&str; 4]; 15] = [
    ["copper_block", "exposed_copper", "weathered_copper", "oxidized_copper"],
    ["cut_copper", "exposed_cut_copper", "weathered_cut_copper", "oxidized_cut_copper"],
    ["chiseled_copper", "exposed_chiseled_copper", "weathered_chiseled_copper", "oxidized_chiseled_copper"],
    ["cut_copper_slab", "exposed_cut_copper_slab", "weathered_cut_copper_slab", "oxidized_cut_copper_slab"],
    ["cut_copper_stairs", "exposed_cut_copper_stairs", "weathered_cut_copper_stairs", "oxidized_cut_copper_stairs"],
    ["copper_door", "exposed_copper_door", "weathered_copper_door", "oxidized_copper_door"],
    ["copper_trapdoor", "exposed_copper_trapdoor", "weathered_copper_trapdoor", "oxidized_copper_trapdoor"],
    ["copper_bars", "exposed_copper_bars", "weathered_copper_bars", "oxidized_copper_bars"],
    ["copper_grate", "exposed_copper_grate", "weathered_copper_grate", "oxidized_copper_grate"],
    ["copper_bulb", "exposed_copper_bulb", "weathered_copper_bulb", "oxidized_copper_bulb"],
    ["copper_lantern", "exposed_copper_lantern", "weathered_copper_lantern", "oxidized_copper_lantern"],
    ["copper_chest", "exposed_copper_chest", "weathered_copper_chest", "oxidized_copper_chest"],
    ["copper_golem_statue", "exposed_copper_golem_statue", "weathered_copper_golem_statue", "oxidized_copper_golem_statue"],
    ["lightning_rod", "exposed_lightning_rod", "weathered_lightning_rod", "oxidized_lightning_rod"],
    ["copper_chain", "exposed_copper_chain", "weathered_copper_chain", "oxidized_copper_chain"],
];

const NONE16: u16 = u16::MAX;
const NOT_WEATHERING: u8 = u8::MAX;

/// Extra `randomTick` condition of a weathering class.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Gate {
    None,
    /// `WeatheringCopperDoorBlock.randomTick`: only the lower half.
    DoorLower,
    /// `WeatheringCopperChestBlock.randomTick`: not the right half, and no
    /// container open (`getEntitiesWithContainerOpen().isEmpty()`).
    ChestNotRight,
}

struct T {
    /// Per block id: `WeatherState` ordinal (0 unaffected .. 3 oxidized).
    age: Vec<u8>,
    /// Per state id: `WeatherState` ordinal (`NOT_WEATHERING` if none).
    age_state: Vec<u8>,
    /// Per block id: `getNext(Block)`, NONE16 if none.
    next: Vec<u16>,
    /// Per block id: the `randomTick` condition of the class.
    gate: Vec<Gate>,
    /// Per state id: `getNext(BlockState)` = next block's default state with
    /// `withPropertiesOf(state)`, NONE16 if none.
    next_state: Vec<u16>,
    /// Per state id: `WeatheringCopper.getPrevious(state)`, NONE16 if none.
    prev_state: Vec<u16>,
    /// Per state id: `WeatheringCopper.getFirst(state)`, NONE16 if none.
    first_state: Vec<u16>,
    /// Per block id: true for waxed copper blocks (`HoneycombItem.WAX_OFF_BY_BLOCK`).
    is_waxed: Vec<bool>,
    v_lower: u8,
    v_left: u8,
    v_right: u8,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(build)
}

fn build() -> T {
    let d = rine_data::get();
    let b = &d.blocks;
    let nb = b.blocks.len();
    let mut t = T {
        age: vec![NOT_WEATHERING; nb],
        age_state: Vec::new(),
        next: vec![NONE16; nb],
        gate: vec![Gate::None; nb],
        next_state: vec![NONE16; b.states.len()],
        prev_state: vec![NONE16; b.states.len()],
        first_state: vec![NONE16; b.states.len()],
        is_waxed: vec![false; nb],
        v_lower: vid("lower"),
        v_left: vid("left"),
        v_right: vid("right"),
    };
    let copy_props = |src: &BlockInfo, dst: &BlockInfo, s: u16| -> u16 {
        let mut n = dst.default_state as u16;
        for p in &src.props {
            let Some(v) = b.get_prop(s, &p.name) else { continue };
            if let Some(m) = b.with_prop(n, &p.name, v) {
                n = m;
            }
        }
        n
    };
    for names in FAMILIES.iter() {
        for n in names.iter() {
            if let Some(waxed) = b.block(&format!("waxed_{n}")) {
                t.is_waxed[waxed.id as usize] = true;
            }
        }
        let infos: Vec<&BlockInfo> = names.iter().filter_map(|n| b.block(n)).collect();
        // A missing name is reported by `families_exist_in_data`.
        if infos.len() != 4 {
            continue;
        }
        let gate = match names[0] {
            "copper_door" => Gate::DoorLower,
            "copper_chest" => Gate::ChestNotRight,
            _ => Gate::None,
        };
        for a in 0..4 {
            let id = infos[a].id as usize;
            t.age[id] = a as u8;
            t.next[id] = if a < 3 { infos[a + 1].id as u16 } else { NONE16 };
            t.gate[id] = gate;
        }
        // `withPropertiesOf`: start from the target default, copy each property
        // of the source that the target also has (`trySetValue`).
        for a in 0..3 {
            let (src, dst) = (infos[a], infos[a + 1]);
            for s in src.min_state..src.min_state + src.state_count {
                t.next_state[s as usize] = copy_props(src, dst, s as u16);
            }
        }
        for a in 0..4 {
            let (src, first) = (infos[a], infos[0]);
            for s in src.min_state..src.min_state + src.state_count {
                t.first_state[s as usize] = copy_props(src, first, s as u16);
                if a > 0 {
                    t.prev_state[s as usize] = copy_props(src, infos[a - 1], s as u16);
                }
            }
        }
    }
    t.age_state = b.states.iter().map(|s| t.age[s.block as usize]).collect();
    t
}

/// Family name check: the 60 weathering blocks, nothing else.
pub fn classify(n: &str) -> Option<Beh> {
    FAMILIES.iter().any(|f| f.contains(&n)).then_some(Beh::Copper)
}

/// `ChestBlock.getConnectedBlockPos`: partner half of a double copper chest.
fn chest_partner_pos(t: &T, pos: BlockPos, st: u16) -> Option<BlockPos> {
    let typ = getv(st, Pr::Type);
    let facing = crate::game::redstone::data::get(st, crate::game::redstone::data::P::Facing);
    let d = if typ == t.v_left {
        crate::game::redstone::data::clockwise(facing)
    } else if typ == t.v_right {
        crate::game::redstone::data::counter_clockwise(facing)
    } else {
        return None;
    };
    let (dx, dy, dz) = crate::game::redstone::data::step(d);
    Some(pos.offset(dx, dy, dz))
}

/// `BlockState.randomTick` of the weathering classes: the class gate, then
/// `ChangeOverTimeBlock.changeOverTime`.
pub fn random_tick<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, rng: &mut Rng) {
    let t = t();
    match t.gate[block_of(st) as usize] {
        Gate::None => {}
        Gate::DoorLower => {
            if getv(st, Pr::Half) != t.v_lower {
                return;
            }
        }
        Gate::ChestNotRight => {
            if getv(st, Pr::Type) == t.v_right || l.chest_viewers(pos) > 0 {
                return;
            }
            if let Some(ppos) = chest_partner_pos(t, pos, st) {
                if l.chest_viewers(ppos) > 0 {
                    return;
                }
            }
        }
    }
    change_over_time(rs, l, st, pos, rng);
}

/// `ChangeOverTimeBlock.changeOverTime`: a 0.05688889 roll per tick, then
/// `level.setBlockAndUpdate` (`handleBlockFormEvent` with `UPDATE_ALL`).
fn change_over_time<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, rng: &mut Rng) {
    if rng.next_float() >= 0.05688889f32 {
        return;
    }
    let t = t();
    if let Some(next) = get_next_state(t, l, st, pos, rng) {
        let partner = if t.gate[block_of(st) as usize] == Gate::ChestNotRight {
            chest_partner_pos(t, pos, st).and_then(|ppos| {
                let pst = l.get(ppos);
                let expected_typ = if getv(st, Pr::Type) == t.v_left { t.v_right } else { t.v_left };
                if block_of(pst) == block_of(st)
                    && getv(pst, Pr::Type) == expected_typ
                    && crate::game::redstone::data::get(pst, crate::game::redstone::data::P::Facing)
                        == crate::game::redstone::data::get(st, crate::game::redstone::data::P::Facing)
                {
                    let pnext = t.next_state[pst as usize];
                    (pnext != NONE16).then_some((ppos, pnext))
                } else {
                    None
                }
            })
        } else {
            None
        };
        engine::set_block(rs, l, pos, next, fl::ALL, UPDATE_LIMIT);
        if let Some((ppos, pnext)) = partner {
            engine::set_block(rs, l, ppos, pnext, fl::ALL, UPDATE_LIMIT);
        }
    }
}

/// `ChangeOverTimeBlock.getNextState`. A younger neighbour within Manhattan
/// distance 4 aborts (no roll). Otherwise the chance is
/// `(older+1)/(older+same+1)`, squared, times the modifier, and then the
/// neighbour counts are the only input.
fn get_next_state<L: Lvl>(t: &T, l: &L, st: u16, pos: BlockPos, rng: &mut Rng) -> Option<u16> {
    let blk = block_of(st) as usize;
    let own = t.age[blk];
    let (mut same, mut older) = (0i32, 0i32);
    // `level.findBlocksInManhattan(pos, 4)` without pos: |dx|+|dy|+|dz| <= 4.
    for dx in -4..=4i32 {
        for dy in -4..=4i32 {
            let rem = 4 - dx.abs() - dy.abs();
            if rem < 0 {
                continue;
            }
            for dz in -rem..=rem {
                if dx == 0 && dy == 0 && dz == 0 {
                    continue;
                }
                let a = t.age_state[l.get(pos.offset(dx, dy, dz)) as usize];
                if a == NOT_WEATHERING {
                    continue;
                }
                if a < own {
                    return None;
                }
                if a > own {
                    older += 1;
                } else {
                    same += 1;
                }
            }
        }
    }
    let actual = roll_chance(own, older, same);
    if rng.next_float() < actual && t.next[blk] != NONE16 {
        Some(t.next_state[st as usize]).filter(|&s| s != NONE16)
    } else {
        None
    }
}

/// `chance * chance * getChanceModifier()` with the vanilla float math.
/// Copper has 0.75 when unaffected and 1.0 otherwise.
#[inline]
fn roll_chance(own: u8, older: i32, same: i32) -> f32 {
    let chance = (older + 1) as f32 / (older + same + 1) as f32;
    let modifier = if own == 0 { 0.75f32 } else { 1.0f32 };
    chance * chance * modifier
}

/// `LightningBolt.clearCopperOnLightningStrike`: resets struck copper to unaffected
/// and runs 3..=5 random walks of 1..=8 steps cleaning adjacent copper blocks.
pub fn clear_on_lightning_strike<L: Lvl>(rs: &mut Rs, l: &mut L, struck_pos: BlockPos, rng: &mut Rng) {
    let t = t();
    let struck_state = l.get(struck_pos);
    let is_weathering = t.age_state.get(struck_state as usize).copied().unwrap_or(NOT_WEATHERING) != NOT_WEATHERING;
    let is_waxed = t.is_waxed.get(block_of(struck_state) as usize).copied().unwrap_or(false);
    if !is_weathering && !is_waxed {
        return;
    }
    if is_weathering {
        let first = t.first_state.get(struck_state as usize).copied().unwrap_or(NONE16);
        if first != NONE16 && first != struck_state {
            engine::set_block(rs, l, struck_pos, first, fl::ALL, UPDATE_LIMIT);
        }
    }
    let strikes = rng.next_int(3) + 3;
    for _ in 0..strikes {
        let steps = rng.next_int(8) + 1;
        let mut work = struck_pos;
        for _ in 0..steps {
            let mut next_work = None;
            for _ in 0..10 {
                let cand = work.offset(rng.next_int(3) - 1, rng.next_int(3) - 1, rng.next_int(3) - 1);
                let cst = l.get(cand);
                if t.age_state.get(cst as usize).copied().unwrap_or(NOT_WEATHERING) != NOT_WEATHERING {
                    let prev = t.prev_state.get(cst as usize).copied().unwrap_or(NONE16);
                    if prev != NONE16 {
                        engine::set_block(rs, l, cand, prev, fl::ALL, UPDATE_LIMIT);
                    }
                    l.level_event(3002, cand, -1); // LevelEvent.PARTICLES_ELECTRIC_SPARK
                    next_work = Some(cand);
                    break;
                }
            }
            match next_work {
                Some(p) => work = p,
                None => break,
            }
        }
    }
}

/// Vanilla 26.3 `CopperGolemStatueBlock` & `WeatheringCopperGolemStatueBlock` helpers.
pub const SOUND_BECOME_STATUE: &str = "minecraft:entity.copper_golem_become_statue";
pub const SOUND_GOLEM_SPAWN: &str = "minecraft:entity.copper_golem.spawn";

struct StatueLut {
    is_statue: Vec<bool>,
    is_unwaxed_unaffected: Vec<bool>,
    is_waxed_statue: Vec<bool>,
    next_pose: Vec<u16>,
    pose_signal: Vec<u8>,
    facing_yaw: Vec<f32>,
    waterlogged: Vec<bool>,
    is_axe: Vec<bool>,
    honeycomb_item: u32,
}

fn statue_lut() -> &'static StatueLut {
    static SL: OnceLock<StatueLut> = OnceLock::new();
    SL.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let n = b.states.len();
        let mut is_statue = vec![false; n];
        let mut is_unwaxed_unaffected = vec![false; n];
        let mut is_waxed_statue = vec![false; n];
        let mut next_pose = vec![NONE16; n];
        let mut pose_signal = vec![0u8; n];
        let mut facing_yaw = vec![0.0f32; n];
        let mut waterlogged = vec![false; n];

        for bi in &b.blocks {
            let short = bi.name.strip_prefix("minecraft:").unwrap_or(&bi.name);
            if !short.ends_with("copper_golem_statue") {
                continue;
            }
            let waxed = short.starts_with("waxed_");
            let unaffected = short == "copper_golem_statue";
            for s in bi.min_state..bi.min_state + bi.state_count {
                let st = s as u16;
                let si = s as usize;
                is_statue[si] = true;
                is_waxed_statue[si] = waxed;
                is_unwaxed_unaffected[si] = unaffected;
                waterlogged[si] = b.get_prop(st, "waterlogged") == Some("true");
                facing_yaw[si] = match b.get_prop(st, "facing") {
                    Some("south") => 0.0,
                    Some("west") => 90.0,
                    Some("north") => 180.0,
                    Some("east") => -90.0,
                    _ => 0.0,
                };
                let (sig, nxt) = match b.get_prop(st, "copper_golem_pose") {
                    Some("standing") => (1u8, "sitting"),
                    Some("sitting") => (2, "running"),
                    Some("running") => (3, "star"),
                    Some("star") => (4, "standing"),
                    _ => (1, "sitting"),
                };
                pose_signal[si] = sig;
                next_pose[si] = b.with_prop(st, "copper_golem_pose", nxt).unwrap_or(st);
            }
        }
        let mut is_axe = vec![false; d.items.items.len()];
        if let Some(names) = d.registries.tag("minecraft:item", "minecraft:axes") {
            for name in names {
                if let Some(it) = d.items.by_name(name) {
                    if let Some(slot) = is_axe.get_mut(it.id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        let honeycomb_item = d.items.by_name("minecraft:honeycomb").map_or(u32::MAX, |i| i.id);
        StatueLut {
            is_statue,
            is_unwaxed_unaffected,
            is_waxed_statue,
            next_pose,
            pose_signal,
            facing_yaw,
            waterlogged,
            is_axe,
            honeycomb_item,
        }
    })
}

#[inline]
pub fn is_statue(st: u16) -> bool {
    statue_lut().is_statue.get(st as usize).copied().unwrap_or(false)
}

#[inline]
pub fn is_unaffected_unwaxed_statue(st: u16) -> bool {
    statue_lut().is_unwaxed_unaffected.get(st as usize).copied().unwrap_or(false)
}

#[inline]
pub fn is_waxed_statue(st: u16) -> bool {
    statue_lut().is_waxed_statue.get(st as usize).copied().unwrap_or(false)
}

#[inline]
pub fn statue_next_pose(st: u16) -> Option<u16> {
    let nxt = statue_lut().next_pose.get(st as usize).copied().unwrap_or(NONE16);
    (nxt != NONE16).then_some(nxt)
}

#[inline]
pub fn statue_pose_signal(st: u16) -> u8 {
    statue_lut().pose_signal.get(st as usize).copied().unwrap_or(0)
}

#[inline]
pub fn statue_facing_yaw(st: u16) -> f32 {
    statue_lut().facing_yaw.get(st as usize).copied().unwrap_or(0.0)
}

#[inline]
pub fn statue_waterlogged(st: u16) -> bool {
    statue_lut().waterlogged.get(st as usize).copied().unwrap_or(false)
}

#[inline]
pub fn is_axe_item(item_id: u32) -> bool {
    statue_lut().is_axe.get(item_id as usize).copied().unwrap_or(false)
}

#[inline]
pub fn is_honeycomb_item(item_id: u32) -> bool {
    item_id == statue_lut().honeycomb_item
}

#[cfg(test)]
mod tests {
    use super::super::props::{getb, setb, setv};
    use super::super::testw::World as TW;
    use super::super::{block_id, default_state};
    use super::*;

    fn s(n: &str) -> u16 {
        default_state(n)
    }

    fn name_of(st: u16) -> String {
        rine_data::get().blocks.block_of(st).name.trim_start_matches("minecraft:").to_string()
    }

    #[test]
    fn families_exist_in_data() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        assert_eq!(FAMILIES.len(), 15);
        for names in FAMILIES.iter() {
            for n in names.iter() {
                assert!(b.block(n).is_some(), "missing {n}");
                assert_eq!(classify(n), Some(Beh::Copper));
            }
        }
    }

    #[test]
    fn classify_claims_only_weathering_copper() {
        assert_eq!(classify("waxed_copper_block"), None);
        assert_eq!(classify("waxed_exposed_copper_door"), None);
        assert_eq!(classify("exposed_copper_block"), None);
        assert_eq!(classify("copper"), None);
        assert_eq!(classify("copper_ore"), None);
        assert_eq!(classify("copper_block"), Some(Beh::Copper));
        assert_eq!(classify("oxidized_lightning_rod"), Some(Beh::Copper));
    }

    #[test]
    fn next_block_and_age_follow_vanilla_progression() {
        rine_data::init();
        let t = t();
        let b = &rine_data::get().blocks;
        for names in FAMILIES.iter() {
            for a in 0..4 {
                let id = b.block(names[a]).unwrap().id as usize;
                assert_eq!(t.age[id], a as u8);
                let want = if a < 3 { block_id(names[a + 1]) } else { NONE16 };
                assert_eq!(t.next[id], want, "{}", names[a]);
            }
        }
    }

    #[test]
    fn state_copy_is_exact_for_every_pair() {
        rine_data::init();
        let t = t();
        let b = &rine_data::get().blocks;
        let mut checked = 0;
        for names in FAMILIES.iter() {
            for a in 0..4 {
                let src = b.block(names[a]).unwrap();
                for st in src.min_state..src.min_state + src.state_count {
                    let st = st as u16;
                    let n = t.next_state[st as usize];
                    if a == 3 {
                        assert_eq!(n, NONE16, "{}", names[a]);
                        continue;
                    }
                    let dst = b.block(names[a + 1]).unwrap();
                    assert_eq!(block_of(n) as u32, dst.id, "{} -> {}", names[a], names[a + 1]);
                    // every property the two blocks share keeps its value
                    for p in &src.props {
                        assert_eq!(b.get_prop(n, &p.name), b.get_prop(st, &p.name), "{} {}", names[a], p.name);
                    }
                    checked += 1;
                }
            }
        }
        assert!(checked > 500, "{checked}");
    }

    #[test]
    fn roll_chance_matches_vanilla_formula() {
        // unaffected alone: 1 * 0.75
        assert_eq!(roll_chance(0, 0, 0), 0.75);
        // exposed alone: 1 * 1
        assert_eq!(roll_chance(1, 0, 0), 1.0);
        // three same-age neighbours: (1/4)^2
        assert_eq!(roll_chance(1, 0, 3), 1.0 / 16.0);
        // older neighbours only: (3+1)/(3+1) = 1
        assert_eq!(roll_chance(1, 3, 0), 1.0);
        // unaffected with one same: (1/2)^2 * 0.75
        assert_eq!(roll_chance(0, 0, 1), 0.1875);
    }

    #[test]
    fn copper_block_weathers_one_stage_at_a_time_to_oxidized() {
        let mut w = TW::new();
        let p = BlockPos::new(0, 64, 0);
        w.put(p, s("copper_block"));
        let mut rs = Rs::default();
        let mut rng = Rng::new(1);
        let mut seq = vec![block_of(w.get(p))];
        for _ in 0..200_000 {
            let before = w.get(p);
            super::super::random_tick(&mut rs, &mut w, before, p, &mut rng);
            let after = w.get(p);
            if after != before {
                seq.push(block_of(after));
            }
        }
        let want: Vec<u16> = ["copper_block", "exposed_copper", "weathered_copper", "oxidized_copper"].iter().map(|n| block_id(n)).collect();
        assert_eq!(seq, want);
        assert_eq!(name_of(w.get(p)), "oxidized_copper");
    }

    #[test]
    fn neighbour_rolls_use_the_scan_rules() {
        rine_data::init();
        let t = t();
        let mut rng = Rng::new(7);
        let p = BlockPos::new(0, 64, 0);
        let n = 10_000;

        // a younger neighbour at Manhattan distance 4 aborts every time
        let mut w = TW::new();
        w.put(p, s("exposed_copper"));
        w.put(p.offset(3, 1, 0), s("copper_block"));
        let st = w.get(p);
        assert!((0..n).all(|_| get_next_state(t, &w, st, p, &mut rng).is_none()));

        // at distance 5 it does not count: the roll is 1.0 and always succeeds
        let mut w = TW::new();
        w.put(p, s("exposed_copper"));
        w.put(p.offset(3, 1, 1), s("copper_block"));
        let st = w.get(p);
        assert!((0..n).all(|_| get_next_state(t, &w, st, p, &mut rng).is_some()));

        // more oxidized neighbours count as older: chance 1, always succeeds
        let mut w = TW::new();
        w.put(p, s("exposed_copper"));
        w.put(p.offset(1, 0, 0), s("oxidized_copper"));
        let st = w.get(p);
        assert!((0..n).all(|_| get_next_state(t, &w, st, p, &mut rng).is_some()));

        // three same-age neighbours: rate (1/4)^2 = 1/16
        let mut w = TW::new();
        w.put(p, s("exposed_copper"));
        for d in [(1, 0, 0), (0, 0, 1), (-1, 0, 0)] {
            w.put(p.offset(d.0, d.1, d.2), s("exposed_copper"));
        }
        let st = w.get(p);
        let hits = (0..200_000).filter(|_| get_next_state(t, &w, st, p, &mut rng).is_some()).count();
        assert!((11_700..13_300).contains(&hits), "{hits}");

        // no neighbours, unaffected: rate 0.75
        let mut w = TW::new();
        w.put(p, s("copper_block"));
        let st = w.get(p);
        let hits = (0..200_000).filter(|_| get_next_state(t, &w, st, p, &mut rng).is_some()).count();
        assert!((148_000..152_000).contains(&hits), "{hits}");
    }

    #[test]
    fn waxed_and_oxidized_copper_never_change() {
        let mut rs = Rs::default();
        let mut rng = Rng::new(3);
        let p = BlockPos::new(0, 64, 0);
        for name in ["waxed_copper_block", "waxed_exposed_copper_door", "oxidized_copper", "oxidized_copper_door"] {
            let mut w = TW::new();
            let st = if name.contains("door") { setv(s(name), Pr::Half, vid("lower")) } else { s(name) };
            w.put(p, st);
            for _ in 0..20_000 {
                let cur = w.get(p);
                super::super::random_tick(&mut rs, &mut w, cur, p, &mut rng);
            }
            assert_eq!(w.get(p), st, "{name}");
        }
    }

    #[test]
    fn door_keeps_facing_half_hinge_and_open_after_weathering() {
        let mut w = TW::new();
        let p = BlockPos::new(0, 64, 0);
        let up = p.offset(0, 1, 0);
        let mut lower = s("copper_door");
        lower = setv(lower, Pr::Half, vid("lower"));
        lower = setv(lower, Pr::Facing, vid("east"));
        lower = setv(lower, Pr::Hinge, vid("right"));
        lower = setb(lower, Pr::Open, true);
        lower = setb(lower, Pr::Powered, false);
        let mut upper = setv(lower, Pr::Half, vid("upper"));
        upper = setb(upper, Pr::Open, true);
        w.put(p, lower);
        w.put(up, upper);
        let mut rs = Rs::default();
        let mut rng = Rng::new(21);
        let mut changed = false;
        for _ in 0..50_000 {
            let cur = w.get(p);
            super::super::random_tick(&mut rs, &mut w, cur, p, &mut rng);
            if block_of(w.get(p)) != block_of(lower) {
                changed = true;
                break;
            }
        }
        assert!(changed, "lower half never weathered");
        let st = w.get(p);
        assert_eq!(name_of(st), "exposed_copper_door");
        assert_eq!(getv(st, Pr::Facing), vid("east"));
        assert_eq!(getv(st, Pr::Half), vid("lower"));
        assert_eq!(getv(st, Pr::Hinge), vid("right"));
        assert!(getb(st, Pr::Open));
        assert!(!getb(st, Pr::Powered));
        // the upper half follows the lower one (`DoorBlock.updateShape`:
        // the neighbour's state with HALF set to this half)
        let synced = setv(st, Pr::Half, vid("upper"));
        assert_eq!(w.get(up), synced);
        // and the upper half never weathers on its own (`randomTick` only
        // for the lower half), so it stays exposed after 20k ticks
        for _ in 0..20_000 {
            let cur = w.get(up);
            super::super::random_tick(&mut rs, &mut w, cur, up, &mut rng);
        }
        assert_eq!(w.get(up), synced);
    }

    #[test]
    fn chest_on_right_half_never_weathers_and_left_does() {
        rine_data::init();
        let mut rs = Rs::default();
        let mut rng = Rng::new(4);
        let p = BlockPos::new(0, 64, 0);
        let right = setv(s("copper_chest"), Pr::Type, vid("right"));
        let mut w = TW::new();
        w.put(p, right);
        for _ in 0..20_000 {
            let cur = w.get(p);
            super::super::random_tick(&mut rs, &mut w, cur, p, &mut rng);
        }
        assert_eq!(w.get(p), right);

        let left = setv(s("copper_chest"), Pr::Type, vid("single"));
        let mut w = TW::new();
        w.put(p, left);
        let mut changed = false;
        for _ in 0..20_000 {
            let cur = w.get(p);
            super::super::random_tick(&mut rs, &mut w, cur, p, &mut rng);
            if block_of(w.get(p)) != block_of(left) {
                changed = true;
                break;
            }
        }
        assert!(changed);
        assert_eq!(name_of(w.get(p)), "exposed_copper_chest");
    }

    #[test]
    fn lightning_cleans_copper_and_waxed_triggers_walk_without_unwaxing() {
        rine_data::init();
        let mut rs = Rs::default();
        let mut rng = Rng::new(77);
        let center = BlockPos::new(0, 64, 0);
        let fill_shell = |w: &mut TW| {
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if dx != 0 || dy != 0 || dz != 0 {
                            w.put(center.offset(dx, dy, dz), s("oxidized_copper"));
                        }
                    }
                }
            }
        };
        let count_cleaned = |w: &TW| -> usize {
            let mut n = 0;
            for dx in -2..=2 {
                for dy in -2..=2 {
                    for dz in -2..=2 {
                        if dx == 0 && dy == 0 && dz == 0 {
                            continue;
                        }
                        let st = w.get(center.offset(dx, dy, dz));
                        if st != 0 && name_of(st) != "oxidized_copper" {
                            n += 1;
                        }
                    }
                }
            }
            n
        };

        let mut w = TW::new();
        let rod = setb(setv(s("oxidized_lightning_rod"), Pr::Facing, vid("east")), Pr::Powered, true);
        w.put(center, rod);
        fill_shell(&mut w);
        clear_on_lightning_strike(&mut rs, &mut w, center, &mut rng);
        let struck_after = w.get(center);
        assert_eq!(name_of(struck_after), "lightning_rod");
        assert_eq!(getv(struck_after, Pr::Facing), vid("east"));
        assert!(getb(struck_after, Pr::Powered));
        assert!(count_cleaned(&w) >= 1, "random walk must deoxidize nearby copper");

        // Waxed rod stays waxed, still cleans adjacent unwaxed copper.
        let mut w2 = TW::new();
        let waxed = s("waxed_oxidized_lightning_rod");
        w2.put(center, waxed);
        fill_shell(&mut w2);
        clear_on_lightning_strike(&mut rs, &mut w2, center, &mut rng);
        assert_eq!(w2.get(center), waxed);
        assert!(count_cleaned(&w2) >= 1, "waxed copper strike must still run cleaning walk");
    }
}
