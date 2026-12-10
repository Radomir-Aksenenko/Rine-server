//! The redstone engine: a port of vanilla `Level.setBlock` side effects,
//! `CollectingNeighborUpdater`, `LevelTicks` scheduling, `SignalGetter` and the
//! redstone blocks' `neighborChanged` / `tick` / `onPlace` /
//! `affectNeighborsAfterRemoval` / `updateShape` (Paper 26.3 sources, vanilla
//! behaviour only).
//!
//! Everything here works on the `Lvl` trait, so the logic is unit-tested on a
//! plain in-memory world.

pub use super::core::*;
use super::data::*;
use super::piston;
use rine_protocol::BlockPos;

struct Engine;

impl EngineOps for Engine {
    #[inline(always)]
    fn set_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16, flags: u32, limit: i32) -> bool {
        set_block(rs, l, pos, st, flags, limit)
    }
    #[inline(always)]
    fn remove_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, piston: bool) -> bool {
        remove_block(rs, l, pos, piston)
    }
    #[inline(always)]
    fn update_neighbors_at<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16) {
        update_neighbors_at(rs, l, pos, blk)
    }
    #[inline(always)]
    fn update_comparators<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16) {
        update_comparators(rs, l, pos, blk)
    }
    #[inline(always)]
    fn neighbor_changed_at<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16) {
        neighbor_changed_at(rs, l, pos, blk)
    }
    #[inline(always)]
    fn neighbor_changed_full<L: Lvl>(rs: &mut Rs, l: &mut L, state: u16, pos: BlockPos, blk: u16, piston: bool) {
        neighbor_changed_full(rs, l, state, pos, blk, piston)
    }
    #[inline(always)]
    fn update_from_neighbour_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) -> u16 {
        update_from_neighbour_shapes(rs, l, st, pos)
    }
    #[inline(always)]
    fn update_or_destroy<L: Lvl>(rs: &mut Rs, l: &mut L, cur: u16, new: u16, pos: BlockPos, flags: u32, limit: i32) {
        update_or_destroy(rs, l, cur, new, pos, flags, limit)
    }
    #[inline(always)]
    fn neighbour_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, flags: u32, limit: i32) {
        neighbour_shapes(rs, l, st, pos, flags, limit)
    }
    #[inline(always)]
    fn indirect_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, flags: u32, limit: i32) {
        indirect_shapes(rs, l, st, pos, flags, limit)
    }
    #[inline(always)]
    fn after_removal<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, piston: bool) {
        after_removal(rs, l, st, pos, piston)
    }
}

/// `LevelTicks.tick` for blocks.
pub fn run_block_ticks<L: Lvl>(rs: &mut Rs, l: &mut L) {
    let now = l.time();
    drain_due_ticks(rs, l, now, Lvl::block_ticking, Lvl::get, tick_block);
}

// ------------------------------------------------------------------ neighbor updater

fn add_and_run<L: Lvl>(rs: &mut Rs, l: &mut L, u: Upd) {
    enqueue_and_run_upd(rs, l, u, Lvl::get, neighbor_changed, execute_shape);
}

/// `Level.updateNeighborsAt`.
pub fn update_neighbors_at<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16) {
    add_and_run(rs, l, Upd::Multi { src: pos, block: blk, skip: 6, idx: 0 });
}

/// `Level.updateNeighborsAtExceptFromFacing`.
pub fn update_neighbors_except<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16, skip: u8) {
    let idx = if UPDATE_ORDER[0] == skip { 1 } else { 0 };
    add_and_run(rs, l, Upd::Multi { src: pos, block: blk, skip, idx });
}

/// `Level.neighborChanged(pos, block, orientation)`.
pub fn neighbor_changed_at<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16) {
    add_and_run(rs, l, Upd::Simple { pos, block: blk, orient: None });
}

/// `Level.neighborChanged(state, pos, block, orientation, movedByPiston)`.
pub fn neighbor_changed_full<L: Lvl>(rs: &mut Rs, l: &mut L, state: u16, pos: BlockPos, blk: u16, piston: bool) {
    add_and_run(rs, l, Upd::Full { pos, state, block: blk, piston });
}

/// `Level.neighborShapeChanged`: `dir` points from `pos` to `npos`.
pub fn neighbor_shape_changed<L: Lvl>(rs: &mut Rs, l: &mut L, dir: u8, pos: BlockPos, npos: BlockPos, nstate: u16, flags: u32, limit: i32) {
    add_and_run(rs, l, Upd::Shape { dir, nstate, pos, npos, flags, limit });
}

/// `NeighborUpdater.executeShapeUpdate`.
fn execute_shape<L: Lvl>(rs: &mut Rs, l: &mut L, dir: u8, pos: BlockPos, npos: BlockPos, nstate: u16, flags: u32, limit: i32) {
    let cur = l.get(pos);
    if flags & fl::SKIP_WIRE_SHAPE != 0 && block(cur) == t().ids.wire {
        return;
    }
    let new = update_shape(rs, l, cur, pos, dir, npos, nstate);
    update_or_destroy(rs, l, cur, new, pos, flags, limit);
}

/// `Block.updateOrDestroy`.
pub fn update_or_destroy<L: Lvl>(rs: &mut Rs, l: &mut L, cur: u16, new: u16, pos: BlockPos, flags: u32, limit: i32) {
    if new != cur {
        if is_air(new) {
            destroy_block(rs, l, pos, flags & fl::SUPPRESS_DROPS == 0, limit);
        } else {
            set_block(rs, l, pos, new, flags & !fl::SUPPRESS_DROPS, limit);
        }
    }
}

/// `BlockState.updateNeighbourShapes`.
pub fn neighbour_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, flags: u32, limit: i32) {
    for d in SHAPE_ORDER {
        neighbor_shape_changed(rs, l, opposite(d), rel(pos, d), pos, st, flags, limit);
    }
}

/// `BlockState.updateIndirectNeighbourShapes` (only the wire has one).
pub fn indirect_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, flags: u32, limit: i32) {
    if kind(st) != K::Wire {
        return;
    }
    let wire = t().ids.wire;
    for d in HORIZONTAL {
        let side = get(st, side_prop(d));
        if side != SIDE_NONE && block(l.get(rel(pos, d))) != wire {
            let down = rel(rel(pos, d), DOWN);
            if block(l.get(down)) == wire {
                let np = rel(down, opposite(d));
                let ns = l.get(np);
                neighbor_shape_changed(rs, l, opposite(d), down, np, ns, flags, limit);
            }
            let up = rel(rel(pos, d), UP);
            if block(l.get(up)) == wire {
                let np = rel(up, opposite(d));
                let ns = l.get(np);
                neighbor_shape_changed(rs, l, opposite(d), up, np, ns, flags, limit);
            }
        }
    }
}

// ------------------------------------------------------------------ setBlock

/// `Level.setBlock` with its side effects. Returns false when nothing changed.
pub fn set_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16, flags: u32, limit: i32) -> bool {
    if !l.loaded(pos) {
        return false;
    }
    let old = l.get(pos);
    if old == st {
        return false;
    }
    l.raw_set(pos, st);
    let (bo, bn) = (block(old), block(st));
    let changed = bo != bn;
    let piston = flags & fl::MOVE_BY_PISTON != 0;
    if changed {
        remove_block_entity(rs, pos, old);
    }
    if (changed || is_rail(st)) && (flags & fl::NEIGHBORS != 0 || piston) {
        after_removal(rs, l, old, pos, piston);
    }
    if block(l.get(pos)) != bn {
        return false;
    }
    if flags & fl::SKIP_ON_PLACE == 0 {
        on_place(rs, l, st, pos, old, piston);
    }
    post_set(rs, l, pos, old, st, flags, limit);
    true
}

/// `Level.notifyAndUpdatePhysics` minus the client update.
fn post_set<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, old: u16, st: u16, flags: u32, limit: i32) {
    if l.get(pos) != st {
        return;
    }
    if flags & fl::NEIGHBORS != 0 {
        update_neighbors_at(rs, l, pos, block(old));
        if has_analog_output(st) {
            update_comparators(rs, l, pos, block(st));
        }
    }
    if flags & fl::KNOWN_SHAPE == 0 && limit > 0 {
        let nf = flags & !(fl::SUPPRESS_DROPS | fl::NEIGHBORS);
        indirect_shapes(rs, l, old, pos, nf, limit - 1);
        neighbour_shapes(rs, l, st, pos, nf, limit - 1);
        indirect_shapes(rs, l, st, pos, nf, limit - 1);
    }
}

/// A block change made outside the engine (player, explosion, fluid,
/// command): run what vanilla runs after `setBlock(pos, new, UPDATE_ALL)`.
pub fn external_set<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, old: u16, new: u16) {
    let changed = block(old) != block(new);
    if changed {
        remove_block_entity(rs, pos, old);
        after_removal(rs, l, old, pos, false);
    } else if is_rail(new) {
        after_removal(rs, l, old, pos, false);
    }
    if l.get(pos) != new {
        return;
    }
    on_place(rs, l, new, pos, old, false);
    post_set(rs, l, pos, old, new, fl::ALL, UPDATE_LIMIT - 1);
}

/// `Level.removeBlock`.
pub fn remove_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, piston: bool) -> bool {
    let st = l.get(pos);
    set_block(rs, l, pos, fluid_legacy(st), fl::ALL | if piston { fl::MOVE_BY_PISTON } else { 0 }, UPDATE_LIMIT)
}

/// `Level.destroyBlock`: particles, drops, removal.
pub fn destroy_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, drops: bool, limit: i32) -> bool {
    let st = l.get(pos);
    if is_air(st) {
        return false;
    }
    l.level_event(2001, pos, st as i32);
    if drops {
        l.drop_block(pos, st);
    }
    set_block(rs, l, pos, fluid_legacy(st), fl::ALL, limit)
}

/// `Level.updateNeighbourForOutputSignal`.
pub fn update_comparators<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, blk: u16) {
    let cmp = t().ids.comparator;
    for d in HORIZONTAL {
        let rp = rel(pos, d);
        if !l.loaded(rp) {
            continue;
        }
        let s = l.get(rp);
        if block(s) == cmp {
            neighbor_changed_full(rs, l, s, rp, blk, false);
        } else if conductor(s) {
            let rp2 = rel(rp, d);
            let s2 = l.get(rp2);
            if block(s2) == cmp {
                neighbor_changed_full(rs, l, s2, rp2, blk, false);
            }
        }
    }
}

fn remove_block_entity(rs: &mut Rs, pos: BlockPos, old: u16) {
    match kind(old) {
        K::Comparator => {
            rs.comparators.remove(&pos);
        }
        K::MovingPiston => {
            rs.moving.remove(&pos);
        }
        K::Daylight => {
            rs.daylight.remove(&pos);
        }
        _ => {}
    }
}

/// `Block.dropResources`.

// ------------------------------------------------------------------ dispatch

/// `BlockState.handleNeighborChanged`.
pub fn neighbor_changed<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, from: u16, piston: bool) {
    match kind(st) {
        K::None => {
            if l.has_hooks(block(st)) {
                l.hook_neighbor(rs, pos, st);
            } else {
                crate::game::blocks::neighbor_changed(rs, l, st, pos, from);
            }
        }
        K::Wire => {
            if wire_can_survive(l, pos) {
                wire_update_power(rs, l, pos, st, false);
            } else {
                drop_resources(l, st, pos);
                remove_block(rs, l, pos, false);
            }
        }
        K::Repeater | K::Comparator => {
            if block(l.get(pos)) == block(st) {
                if diode_can_survive(l, pos) {
                    diode_check_tick(rs, l, pos, st);
                } else {
                    drop_resources(l, st, pos);
                    remove_block(rs, l, pos, false);
                    for d in ALL {
                        update_neighbors_at(rs, l, rel(pos, d), block(st));
                    }
                }
            }
        }
        K::Torch | K::WallTorch => {
            if on(st, P::Lit) == torch_has_signal(rs, l, pos, st) && !will_tick_this_tick(rs, pos, block(st)) {
                schedule(rs, l, pos, block(st), 2, prio::NORMAL);
            }
        }
        K::Lamp => {
            let lit = on(st, P::Lit);
            if lit != has_neighbor_signal(rs, l, pos) {
                if lit {
                    schedule(rs, l, pos, block(st), 4, prio::NORMAL);
                } else {
                    set_block(rs, l, pos, setb(st, P::Lit, true), fl::CLIENTS, UPDATE_LIMIT);
                }
            }
        }
        K::Door { .. } => {
            let other = if get(st, P::Half) == 0 { UP } else { DOWN };
            let sig = has_neighbor_signal(rs, l, pos) || has_neighbor_signal(rs, l, rel(pos, other));
            if from != block(st) && sig != on(st, P::Powered) {
                if sig != on(st, P::Open) {
                    door_sound(l, st, pos, sig, false);
                }
                let ns = setb(setb(st, P::Powered, sig), P::Open, sig);
                set_block(rs, l, pos, ns, fl::CLIENTS, UPDATE_LIMIT);
            }
        }
        K::Trapdoor { .. } => {
            let sig = has_neighbor_signal(rs, l, pos);
            if sig != on(st, P::Powered) {
                let mut ns = st;
                if on(st, P::Open) != sig {
                    ns = setb(ns, P::Open, sig);
                    door_sound(l, st, pos, sig, false);
                }
                set_block(rs, l, pos, setb(ns, P::Powered, sig), fl::CLIENTS, UPDATE_LIMIT);
            }
        }
        K::FenceGate => {
            let hp = has_neighbor_signal(rs, l, pos);
            if on(st, P::Powered) != hp {
                set_block(rs, l, pos, setb(setb(st, P::Powered, hp), P::Open, hp), fl::CLIENTS, UPDATE_LIMIT);
                if on(st, P::Open) != hp {
                    door_sound(l, st, pos, hp, false);
                }
            }
        }
        K::Tnt => {
            if has_neighbor_signal(rs, l, pos) && prime(l, pos) {
                remove_block(rs, l, pos, false);
            }
        }
        K::Note => {
            let sig = has_neighbor_signal(rs, l, pos);
            if sig != on(st, P::Powered) {
                if sig {
                    play_note(rs, l, st, pos);
                }
                let cur = l.get(pos);
                set_block(rs, l, pos, setb(cur, P::Powered, sig), fl::ALL, UPDATE_LIMIT);
            }
        }
        K::CopperBulb => copper_bulb_flip(rs, l, st, pos),
        K::Bell => {
            let sig = has_neighbor_signal(rs, l, pos);
            if sig != on(st, P::Powered) {
                if sig {
                    ring_bell(rs, l, st, pos);
                }
                set_block(rs, l, pos, setb(st, P::Powered, sig), fl::ALL, UPDATE_LIMIT);
            }
        }
        K::Hopper => hopper_check(rs, l, st, pos),
        K::TestBlock => {
            let sig = has_neighbor_signal(rs, l, pos);
            l.test_block_neighbor_changed(pos, sig);
        }
        K::Dispenser | K::Dropper => {
            let sig = has_neighbor_signal(rs, l, pos) || has_neighbor_signal(rs, l, rel(pos, UP));
            let trig = on(st, P::Triggered);
            if sig && !trig {
                schedule(rs, l, pos, block(st), 4, prio::NORMAL);
                set_block(rs, l, pos, setb(st, P::Triggered, true), fl::CLIENTS | fl::INVISIBLE, UPDATE_LIMIT);
            } else if !sig && trig {
                set_block(rs, l, pos, setb(st, P::Triggered, false), fl::CLIENTS | fl::INVISIBLE, UPDATE_LIMIT);
            }
        }
        K::Crafter => {
            let sig = has_neighbor_signal(rs, l, pos);
            let trig = on(st, P::Triggered);
            if sig && !trig {
                schedule(rs, l, pos, block(st), 4, prio::NORMAL);
                set_block(rs, l, pos, setb(st, P::Triggered, true), fl::CLIENTS, UPDATE_LIMIT);
                l.crafter_set_triggered(pos, true);
            } else if !sig && trig {
                set_block(rs, l, pos, setb(setb(st, P::Triggered, false), P::Crafting, false), fl::CLIENTS, UPDATE_LIMIT);
                l.crafter_set_triggered(pos, false);
            }
        }
        K::Piston { .. } => piston::check_if_extend(rs, l, pos, st),
        K::PistonHead => {
            if piston::head_can_survive(l, st, pos) {
                let base = rel(pos, opposite(get(st, P::Facing)));
                neighbor_changed_at(rs, l, base, from);
            }
        }
        K::PoweredRail | K::ActivatorRail | K::Rail | K::DetectorRail => {
            super::rails::neighbor_changed::<L, Engine>(rs, l, st, pos, from, piston);
        }
        K::Daylight => {
            rs.daylight.insert(pos);
        }
        K::Skull => {
            let sig = has_neighbor_signal(rs, l, pos);
            if sig != on(st, P::Powered) {
                set_block(rs, l, pos, setb(st, P::Powered, sig), fl::CLIENTS, UPDATE_LIMIT);
            }
        }
        K::Shelf => {
            let sig = has_neighbor_signal(rs, l, pos);
            if sig != on(st, P::Powered) {
                let mut ns = setb(st, P::Powered, sig);
                if !sig {
                    ns = set(ns, P::SideChain, 0);
                }
                set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
                let snd = if sig {
                    crate::game::blocks::shelf::SOUND_ACTIVATE
                } else {
                    crate::game::blocks::shelf::SOUND_DEACTIVATE
                };
                l.sound(snd, pos, 1.0, 1.0, CAT_BLOCKS, false);
            }
        }
        _ => {}
    }
}

/// `BlockState.tick` (scheduled tick).
fn tick_block<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    match kind(st) {
        K::None => {
            if l.has_hooks(block(st)) {
                l.hook_tick(rs, pos, st);
            } else {
                crate::game::blocks::tick(rs, l, st, pos);
            }
        }
        K::Repeater => repeater_tick(rs, l, pos, st),
        K::Comparator => comparator_refresh(rs, l, pos, st),
        K::Torch | K::WallTorch => torch_tick(rs, l, pos, st),
        K::Lamp => {
            if on(st, P::Lit) && !has_neighbor_signal(rs, l, pos) {
                set_block(rs, l, pos, setb(st, P::Lit, false), fl::CLIENTS, UPDATE_LIMIT);
            }
        }
        K::Observer => {
            if on(st, P::Powered) {
                set_block(rs, l, pos, setb(st, P::Powered, false), fl::CLIENTS, UPDATE_LIMIT);
            } else {
                set_block(rs, l, pos, setb(st, P::Powered, true), fl::CLIENTS, UPDATE_LIMIT);
                schedule(rs, l, pos, block(st), 2, prio::NORMAL);
            }
            update_neighbors_in_front(rs, l, pos, st);
        }
        K::Button(_) => {
            if on(st, P::Powered) {
                button_check_pressed(rs, l, pos, st);
            }
        }
        K::Plate { .. } | K::Weighted(_) => {
            let s = plate_signal(st);
            if s > 0 {
                plate_check(rs, l, pos, st, s);
            }
        }
        K::Target => {
            if get(st, P::Power) != 0 {
                set_block(rs, l, pos, set(st, P::Power, 0), fl::ALL, UPDATE_LIMIT);
            }
        }
        K::Tripwire => {
            let mut h = TripwireHost(rs, l);
            super::tripwire::wire_tick(&mut h, pos, st);
        }
        K::TripwireHook => {
            let mut h = TripwireHost(rs, l);
            super::tripwire::hook_tick(&mut h, pos, st);
        }
        K::Dispenser | K::Dropper | K::Crafter => l.dispense(pos, st),
        K::LightningRod => {
            if on(st, P::Powered) {
                set_block(rs, l, pos, setb(st, P::Powered, false), fl::ALL, UPDATE_LIMIT);
                update_neighbors_at(rs, l, rel(pos, opposite(get(st, P::Facing))), block(st));
            }
        }
        K::Lectern => {
            // `LecternBlock.tick` -> `changePowered(level, pos, state, false)`.
            if on(st, P::Powered) {
                set_block(rs, l, pos, setb(st, P::Powered, false), fl::ALL, UPDATE_LIMIT);
                update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
            }
        }
        K::DetectorRail => super::rails::detector_tick::<L, Engine>(rs, l, pos, st),
        K::SculkSensor { .. } => {
            let phase = get(st, P::SculkSensorPhase);
            if phase == SCULK_PHASE_ACTIVE {
                // `SculkSensorBlock.deactivate`
                let ns = set(set(st, P::SculkSensorPhase, SCULK_PHASE_COOLDOWN), P::Power, 0);
                set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
                schedule(rs, l, pos, block(st), 10, prio::NORMAL);
                update_neighbors_at(rs, l, pos, block(st));
                update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
            } else if phase == SCULK_PHASE_COOLDOWN {
                // `SculkSensorBlock.tick` (COOLDOWN -> INACTIVE)
                let ns = set(st, P::SculkSensorPhase, SCULK_PHASE_INACTIVE);
                set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
                if !on(st, P::Waterlogged) {
                    let pitch = l.rand() * 0.2 + 0.8;
                    l.sound("minecraft:block.sculk_sensor.clicking_stop", pos, 1.0, pitch, 4, false);
                }
            }
        }
        K::SculkShrieker => {
            // `SculkShriekerBlock.tick`
            if on(st, P::Shrieking) {
                set_block(rs, l, pos, setb(st, P::Shrieking, false), fl::ALL, UPDATE_LIMIT);
                l.on_shrieker_end(pos);
            }
        }
        K::TestBlock => {
            if l.test_block_tick(pos) {
                update_neighbors_at(rs, l, pos, block(st));
            }
        }
        _ => {}
    }
}

/// `BlockState.onPlace`.
pub fn on_place<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, old: u16, piston: bool) {
    let changed = block(old) != block(st);
    match kind(st) {
        K::Wire => {
            if changed {
                wire_update_power(rs, l, pos, st, true);
                for d in [UP, DOWN] {
                    update_neighbors_at(rs, l, rel(pos, d), block(st));
                }
                wire_update_neighbors_of_wires(rs, l, pos);
            }
        }
        K::Repeater | K::Comparator => {
            if changed && kind(st) == K::Comparator {
                rs.comparators.insert(pos, 0);
            }
            update_neighbors_in_front(rs, l, pos, st);
        }
        K::Torch | K::WallTorch => torch_notify(rs, l, pos, st),
        K::Observer => {
            if changed && on(st, P::Powered) && !has_scheduled(rs, pos, block(st)) {
                let ns = setb(st, P::Powered, false);
                set_block(rs, l, pos, ns, fl::CLIENTS | fl::KNOWN_SHAPE, UPDATE_LIMIT);
                update_neighbors_in_front(rs, l, pos, ns);
            }
        }
        K::Piston { .. } => {
            if changed && !rs.moving.contains_key(&pos) {
                piston::check_if_extend(rs, l, pos, st);
            }
        }
        K::Tnt => {
            if changed && has_neighbor_signal(rs, l, pos) && prime(l, pos) {
                remove_block(rs, l, pos, false);
            }
        }
        K::Target => {
            if changed && get(st, P::Power) > 0 && !has_scheduled(rs, pos, block(st)) {
                set_block(rs, l, pos, set(st, P::Power, 0), fl::CLIENTS | fl::KNOWN_SHAPE, UPDATE_LIMIT);
            }
        }
        K::Hopper => {
            if changed {
                hopper_check(rs, l, st, pos);
            }
        }
        K::CopperBulb => {
            if changed {
                copper_bulb_flip(rs, l, st, pos);
            }
        }
        K::Daylight => {
            rs.daylight.insert(pos);
        }
        K::Rail | K::PoweredRail | K::ActivatorRail | K::DetectorRail => {
            if changed {
                super::rails::on_place::<L, Engine>(rs, l, st, pos, piston);
            }
        }
        K::Tripwire => {
            if changed {
                let mut h = TripwireHost(rs, l);
                super::tripwire::wire_update_source(&mut h, pos, st);
            }
        }
        K::LightningRod => {
            if changed && on(st, P::Powered) && !has_scheduled(rs, pos, block(st)) {
                schedule(rs, l, pos, block(st), 8, prio::NORMAL);
            }
        }
        K::SculkSensor { .. } => {
            // `SculkSensorBlock.onPlace`
            if changed && get(st, P::Power) > 0 && !has_scheduled(rs, pos, block(st)) {
                set_block(rs, l, pos, set(st, P::Power, 0), fl::CLIENTS | fl::KNOWN_SHAPE, UPDATE_LIMIT);
            }
        }
        K::Shelf => {
            let updates = if on(st, P::Powered) {
                crate::game::blocks::shelf::plan_power_up(&|q| l.get(q), pos, st, old)
            } else {
                crate::game::blocks::shelf::plan_power_down(&|q| l.get(q), pos, st)
            };
            for (up, ust) in updates {
                set_block(rs, l, up, ust, fl::ALL, UPDATE_LIMIT);
            }
        }
        _ => crate::game::blocks::on_place(rs, l, st, pos, old),
    }
}

/// `BlockState.affectNeighborsAfterRemoval`.
pub fn after_removal<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, piston: bool) {
    match kind(st) {
        K::Wire => {
            if !piston {
                for d in ALL {
                    update_neighbors_at(rs, l, rel(pos, d), block(st));
                }
                wire_update_power(rs, l, pos, st, false);
                wire_update_neighbors_of_wires(rs, l, pos);
            }
        }
        K::Lever | K::Button(_) => {
            if !piston && on(st, P::Powered) {
                attached_update_neighbours(rs, l, pos, st);
            }
        }
        K::Plate { .. } | K::Weighted(_) => {
            if !piston && plate_signal(st) > 0 {
                plate_update_neighbours(rs, l, pos, st);
            }
        }
        K::Torch | K::WallTorch => {
            if !piston {
                torch_notify(rs, l, pos, st);
            }
        }
        K::Repeater | K::Comparator => {
            if !piston {
                update_neighbors_in_front(rs, l, pos, st);
            }
        }
        K::Observer => {
            if on(st, P::Powered) && has_scheduled(rs, pos, block(st)) {
                update_neighbors_in_front(rs, l, pos, setb(st, P::Powered, false));
            }
        }
        K::PistonHead => {
            let base = rel(pos, opposite(get(st, P::Facing)));
            if piston::fitting_base(st, l.get(base)) {
                destroy_block(rs, l, base, true, UPDATE_LIMIT);
            }
        }
        K::Rail | K::PoweredRail | K::ActivatorRail | K::DetectorRail => super::rails::after_removal::<L, Engine>(rs, l, st, pos, piston),
        K::Tripwire => {
            let mut h = TripwireHost(rs, l);
            super::tripwire::wire_after_removal(&mut h, st, pos, piston);
        }
        K::TripwireHook => {
            let mut h = TripwireHost(rs, l);
            super::tripwire::hook_after_removal(&mut h, st, pos, piston);
        }
        K::LightningRod => {
            if on(st, P::Powered) {
                update_neighbors_at(rs, l, rel(pos, opposite(get(st, P::Facing))), block(st));
            }
        }
        K::Lectern => {
            // `LecternBlock.affectNeighborsAfterRemoval`
            if on(st, P::Powered) {
                update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
            }
            update_comparators(rs, l, pos, block(st));
        }
        K::SculkSensor { .. } => {
            // `SculkSensorBlock.affectNeighborsAfterRemoval`
            if get(st, P::SculkSensorPhase) == SCULK_PHASE_ACTIVE {
                update_neighbors_at(rs, l, pos, block(st));
                update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
            }
            update_comparators(rs, l, pos, block(st));
        }
        K::Shelf => {
            let updates = crate::game::blocks::shelf::plan_power_down(&|q| l.get(q), pos, st);
            for (up, ust) in updates {
                set_block(rs, l, up, ust, fl::ALL, UPDATE_LIMIT);
            }
            update_comparators(rs, l, pos, block(st));
        }
        _ => {
            if has_analog_output(st) {
                update_comparators(rs, l, pos, block(st));
            }
        }
    }
}

/// `BlockState.updateShape`: the state `st` at `pos` after its neighbor at
/// `npos` (side `dir`) became `nst`. Air means the block breaks.
pub fn update_shape<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, dir: u8, npos: BlockPos, nst: u16) -> u16 {
    let air = t().ids.air_state;
    let s = update_shape_redstone(rs, l, st, pos, dir, nst, air);
    if s != st || is_air(s) {
        return s;
    }
    crate::game::blocks::update_shape(rs, l, st, pos, dir, npos, nst)
}

fn update_shape_redstone<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, dir: u8, nst: u16, air: u16) -> u16 {
    match kind(st) {
        K::Wire => wire_update_shape(rs, l, st, pos, dir, nst),
        K::Repeater => {
            if dir == DOWN && !sturdy_rigid(nst, UP) {
                air
            } else if axis(dir) != axis(get(st, P::Facing)) {
                setb(st, P::Locked, repeater_locked(rs, l, pos, st))
            } else {
                st
            }
        }
        K::Comparator => {
            if dir == DOWN && !sturdy_rigid(nst, UP) {
                air
            } else {
                st
            }
        }
        K::Torch => {
            if dir == DOWN && !torch_can_survive(l, st, pos) {
                air
            } else {
                st
            }
        }
        K::WallTorch => {
            if opposite(dir) == get(st, P::Facing) && !torch_can_survive(l, st, pos) {
                air
            } else {
                st
            }
        }
        K::Lever | K::Button(_) => {
            if opposite(connected_dir(st)) == dir && !attached_can_survive(l, st, pos) {
                air
            } else {
                st
            }
        }
        K::Plate { .. } | K::Weighted(_) => {
            if dir == DOWN && !plate_can_survive(l, pos) {
                air
            } else {
                st
            }
        }
        K::Observer => {
            if get(st, P::Facing) == dir && !on(st, P::Powered) && !has_scheduled(rs, pos, block(st)) {
                schedule(rs, l, pos, block(st), 2, prio::NORMAL);
            }
            st
        }
        K::Door { .. } => {
            let lower = get(st, P::Half) == 0;
            if axis(dir) != 0 || lower != (dir == UP) {
                if lower && dir == DOWN && !sturdy(l.get(rel(pos, DOWN)), UP) {
                    air
                } else {
                    st
                }
            } else if matches!(kind(nst), K::Door { .. }) && get(nst, P::Half) != get(st, P::Half) {
                set(nst, P::Half, get(st, P::Half))
            } else {
                air
            }
        }
        K::PistonHead => {
            if opposite(dir) == get(st, P::Facing) && !piston::head_can_survive(l, st, pos) {
                air
            } else {
                st
            }
        }
        K::Note => {
            if axis(dir) == 0 {
                note_with_instrument(l, st, pos)
            } else {
                st
            }
        }
        K::Tripwire => super::tripwire::wire_update_shape(st, dir, nst),
        K::TripwireHook => super::tripwire::hook_update_shape(&LvlView(l), st, pos, dir),
        _ => st,
    }
}

/// `Block.updateFromNeighbourShapes`.
pub fn update_from_neighbour_shapes<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) -> u16 {
    let mut s = st;
    for d in SHAPE_ORDER {
        let np = rel(pos, d);
        let ns = l.get(np);
        s = update_shape(rs, l, s, pos, d, np, ns);
    }
    s
}

/// `LightningRodBlock.onLightningStrike`: powers the rod, notifies neighbors on
/// the attached face, schedules the 8-tick unpower tick, and emits electric sparks.
pub fn lightning_rod_strike<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    let st = l.get(pos);
    if kind(st) != K::LightningRod {
        return;
    }
    set_block(rs, l, pos, setb(st, P::Powered, true), fl::ALL, UPDATE_LIMIT);
    update_neighbors_at(rs, l, rel(pos, opposite(get(st, P::Facing))), block(st));
    schedule(rs, l, pos, block(st), 8, prio::NORMAL);
    // `Direction.Axis.ordinal()`: X=0, Y=1, Z=2 (`data::axis` is 0=Y, 1=Z, 2=X).
    let axis_ord = match get(st, P::Facing) {
        WEST | EAST => 0,
        DOWN | UP => 1,
        _ => 2,
    };
    l.level_event(3002, pos, axis_ord);
}

/// `SculkSensorBlock.activate`: sets `PHASE=ACTIVE`, `POWER=power`, schedules
/// `30` ticks (`10` for calibrated), updates neighbors at `pos` and `pos.below()`,
/// and plays `SCULK_CLICKING` if not waterlogged.
pub fn sculk_sensor_activate<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, power: u8) -> bool {
    let st = l.get(pos);
    let K::SculkSensor { calibrated } = kind(st) else { return false };
    if get(st, P::SculkSensorPhase) != SCULK_PHASE_INACTIVE {
        return false;
    }
    let ns = set(set(st, P::SculkSensorPhase, SCULK_PHASE_ACTIVE), P::Power, power.clamp(1, 15));
    set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
    let active_ticks = if calibrated { 10 } else { 30 };
    schedule(rs, l, pos, block(st), active_ticks, prio::NORMAL);
    update_neighbors_at(rs, l, pos, block(st));
    update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
    if !on(st, P::Waterlogged) {
        let pitch = l.rand() * 0.2 + 0.8;
        l.sound("minecraft:block.sculk_sensor.clicking", pos, 1.0, pitch, 4, false);
    }
    true
}

/// `SculkShriekerBlockEntity.shriek` block-state and 90-tick schedule step.
pub fn sculk_shrieker_start<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    let st = l.get(pos);
    if kind(st) != K::SculkShrieker {
        return;
    }
    set_block(rs, l, pos, setb(st, P::Shrieking, true), fl::CLIENTS, UPDATE_LIMIT);
    schedule(rs, l, pos, block(st), 90, prio::NORMAL);
}

/// `LecternBlock.resetBookState`: sets `powered=false, has_book`, updates neighbors below and comparators.
pub fn lectern_reset_book_state<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, has_book: bool) {
    let st = l.get(pos);
    if kind(st) != K::Lectern {
        return;
    }
    let next = crate::game::blocks::lectern::with_book_and_powered(st, has_book, false);
    set_block(rs, l, pos, next, fl::ALL, UPDATE_LIMIT);
    update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
    update_comparators(rs, l, pos, block(st));
}

/// `LecternBlock.signalPageChange`: sets `powered=true`, updates neighbors below,
/// schedules the 2-tick unpower impulse, emits `SOUND_PAGE_TURN` (1043), and updates comparators.
pub fn lectern_signal_page_change<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    let st = l.get(pos);
    if kind(st) != K::Lectern {
        return;
    }
    set_block(rs, l, pos, setb(st, P::Powered, true), fl::ALL, UPDATE_LIMIT);
    update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
    schedule(
        rs,
        l,
        pos,
        block(st),
        crate::game::blocks::lectern::PAGE_CHANGE_IMPULSE_TICKS,
        prio::NORMAL,
    );
    l.level_event(crate::game::blocks::lectern::LEVEL_EVENT_PAGE_TURN, pos, 0);
    update_comparators(rs, l, pos, block(st));
}


fn wire_update_shape<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, dir: u8, nst: u16) -> u16 {
    if dir == DOWN {
        return if wire_can_survive_on(nst) { st } else { t().ids.air_state };
    }
    if dir == UP {
        return wire_connection_state(rs, l, st, pos);
    }
    let can_up = !conductor(l.get(rel(pos, UP)));
    let side = wire_connecting_side(rs, l, pos, dir, can_up);
    let cur = get(st, side_prop(dir));
    if (side != SIDE_NONE) == (cur != SIDE_NONE) && !is_cross(st) {
        set(st, side_prop(dir), side)
    } else {
        let s = set(cross_state(get(st, P::Power)), side_prop(dir), side);
        wire_connection_state(rs, l, s, pos)
    }
}

/// `DefaultRedstoneWireEvaluator.calculateTargetStrength`.
fn wire_target<L: Lvl>(rs: &mut Rs, l: &L, pos: BlockPos) -> u8 {
    rs.wire_signals = false;
    let bs = best_neighbor_signal(rs, l, pos);
    rs.wire_signals = true;
    if bs == 15 {
        return 15;
    }
    let wire = t().ids.wire;
    let wp = |s: u16| if block(s) == wire { get(s, P::Power) } else { 0 };
    let mut w = 0;
    let above_conducts = conductor(l.get(rel(pos, UP)));
    for d in HORIZONTAL {
        let np = rel(pos, d);
        let ns = l.get(np);
        w = w.max(wp(ns));
        if conductor(ns) && !above_conducts {
            w = w.max(wp(l.get(rel(np, UP))));
        } else if !conductor(ns) {
            w = w.max(wp(l.get(rel(np, DOWN))));
        }
    }
    bs.max(w.saturating_sub(1))
}

struct EngineWireHost<'a, L: Lvl> {
    rs: &'a mut Rs,
    l: &'a mut L,
}

impl<L: Lvl> super::experimental::WireEvalHost for EngineWireHost<'_, L> {
    fn get_block(&self, pos: BlockPos) -> u16 {
        self.l.get(pos)
    }
    fn is_wire(&self, state: u16) -> bool {
        block(state) == t().ids.wire
    }
    fn wire_power(&self, state: u16) -> u8 {
        get(state, P::Power)
    }
    fn is_wire_connected(&self, state: u16, dir: u8) -> bool {
        if dir == DOWN {
            true
        } else if dir == UP {
            false
        } else {
            get(state, side_prop(dir)) != SIDE_NONE
        }
    }
    fn is_conductor(&self, state: u16, _pos: BlockPos) -> bool {
        conductor(state)
    }
    fn block_signal(&mut self, pos: BlockPos) -> u8 {
        self.rs.wire_signals = false;
        let s = best_neighbor_signal(self.rs, self.l, pos);
        self.rs.wire_signals = true;
        s
    }
    fn set_wire_power(&mut self, pos: BlockPos, state: u16, power: u8, skip_wire_shape: bool) {
        let flags = fl::CLIENTS | if skip_wire_shape { fl::SKIP_WIRE_SHAPE } else { 0 };
        set_block(self.rs, self.l, pos, set(state, P::Power, power), flags, UPDATE_LIMIT);
    }
    fn notify_neighbor(&mut self, pos: BlockPos, orientation: super::experimental::Orientation) {
        let wire = t().ids.wire;
        add_and_run(self.rs, self.l, Upd::Simple { pos, block: wire, orient: Some(orientation) });
    }
    fn rand_orientation_index(&mut self) -> u8 {
        (self.l.rand() * 48.0) as u8 % 48
    }
}

/// `DefaultRedstoneWireEvaluator.updatePowerStrength` or `ExperimentalRedstoneWireEvaluator`
/// when `rs.experimental_redstone` is enabled (`FeatureFlags.REDSTONE_EXPERIMENTS`).
fn wire_update_power<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16, shape_update_initial: bool) {
    if rs.experimental_redstone {
        let orient = wire_orient(rs);
        let mut eval = take_experimental_eval(rs);
        let mut host = EngineWireHost { rs, l };
        eval.update_power_strength(&mut host, pos, orient, shape_update_initial);
        put_experimental_eval(host.rs, eval);
        return;
    }
    let target = wire_target(rs, l, pos);
    if get(st, P::Power) == target {
        return;
    }
    if l.get(pos) == st {
        set_block(rs, l, pos, set(st, P::Power, target), fl::CLIENTS, UPDATE_LIMIT);
    }
    // `Sets.newHashSet()` of pos and its six neighbors, iterated in hash order
    let mut set7 = [pos, rel(pos, DOWN), rel(pos, UP), rel(pos, NORTH), rel(pos, SOUTH), rel(pos, WEST), rel(pos, EAST)];
    java_hash_order(&mut set7, 16);
    let wire = t().ids.wire;
    for p in set7 {
        update_neighbors_at(rs, l, p, wire);
    }
}

fn wire_check_corner<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    let wire = t().ids.wire;
    if block(l.get(pos)) == wire {
        update_neighbors_at(rs, l, pos, wire);
        for d in ALL {
            update_neighbors_at(rs, l, rel(pos, d), wire);
        }
    }
}

fn wire_update_neighbors_of_wires<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    for d in HORIZONTAL {
        wire_check_corner(rs, l, rel(pos, d));
    }
    for d in HORIZONTAL {
        let tp = rel(pos, d);
        if conductor(l.get(tp)) {
            wire_check_corner(rs, l, rel(tp, UP));
        } else {
            wire_check_corner(rs, l, rel(tp, DOWN));
        }
    }
}

/// `RedstoneWireBlock.useWithoutItem`: toggle a dot and a cross.
fn wire_use<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) -> bool {
    if !(is_cross(st) || is_dot(st)) {
        return false;
    }
    let base = if is_cross(st) { t().ids.wire_default } else { cross_state(0) };
    let ns = wire_connection_state(rs, l, set(base, P::Power, get(st, P::Power)), pos);
    if ns == st {
        return false;
    }
    set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
    for d in HORIZONTAL {
        let rp = rel(pos, d);
        if (get(st, side_prop(d)) != SIDE_NONE) != (get(ns, side_prop(d)) != SIDE_NONE) && conductor(l.get(rp)) {
            update_neighbors_except(rs, l, rp, block(ns), opposite(d));
        }
    }
    true
}

// ------------------------------------------------------------------ diodes

fn diode_can_survive<L: Lvl>(l: &L, pos: BlockPos) -> bool {
    sturdy_rigid(l.get(rel(pos, DOWN)), UP)
}

fn diode_input<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16) -> u8 {
    let f = get(st, P::Facing);
    let tp = rel(pos, f);
    let input = signal(rs, l, tp, f);
    if input >= 15 {
        return input;
    }
    let ts = l.get(tp);
    input.max(if block(ts) == t().ids.wire { get(ts, P::Power) } else { 0 })
}

fn comparator_input<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16) -> u8 {
    let mut r = diode_input(rs, l, pos, st);
    let f = get(st, P::Facing);
    let tp = rel(pos, f);
    let ts = l.get(tp);
    if has_analog_output(ts) {
        r = analog_output_dir(l, ts, tp, opposite(f));
    } else if r < 15 && conductor(ts) {
        let tp2 = rel(tp, f);
        let ts2 = l.get(tp2);
        let frame = l.item_frame_signal(tp2, f);
        let blk = if has_analog_output(ts2) { Some(analog_output_dir(l, ts2, tp2, opposite(f))) } else { None };
        if let Some(best) = match (frame, blk) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        } {
            r = best;
        }
    }
    r
}

fn alternate_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16, only_diodes: bool) -> u8 {
    let f = get(st, P::Facing);
    let cw = clockwise(f);
    let ccw = counter_clockwise(f);
    control_input(rs, l, rel(pos, cw), cw, only_diodes).max(control_input(rs, l, rel(pos, ccw), ccw, only_diodes))
}

pub fn repeater_locked<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16) -> bool {
    alternate_signal(rs, l, pos, st, true) > 0
}

fn diode_should_turn_on<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16) -> bool {
    match kind(st) {
        K::Comparator => {
            let input = comparator_input(rs, l, pos, st);
            if input == 0 {
                return false;
            }
            let side = alternate_signal(rs, l, pos, st, false);
            input > side || (input == side && get(st, P::Mode) == 0)
        }
        _ => diode_input(rs, l, pos, st) > 0,
    }
}

fn comparator_calc<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16) -> u8 {
    let input = comparator_input(rs, l, pos, st);
    if input == 0 {
        return 0;
    }
    let alt = alternate_signal(rs, l, pos, st, false);
    if alt > input {
        0
    } else if get(st, P::Mode) == 1 {
        input - alt
    } else {
        input
    }
}

fn diode_delay(st: u16) -> u32 {
    match kind(st) {
        K::Repeater => get(st, P::Delay) as u32 * 2,
        _ => 2,
    }
}

fn diode_prioritize<L: Lvl>(l: &L, pos: BlockPos, st: u16) -> bool {
    let d = opposite(get(st, P::Facing));
    let os = l.get(rel(pos, d));
    is_diode(os) && get(os, P::Facing) != d
}

fn diode_check_tick<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let b = block(st);
    match kind(st) {
        K::Comparator => {
            if !will_tick_this_tick(rs, pos, b) {
                let out = comparator_calc(rs, l, pos, st);
                let old = comparator_out(rs, pos);
                if out != old || on(st, P::Powered) != diode_should_turn_on(rs, l, pos, st) {
                    let pr = if diode_prioritize(l, pos, st) { prio::HIGH } else { prio::NORMAL };
                    schedule(rs, l, pos, b, 2, pr);
                }
            }
        }
        _ => {
            if !repeater_locked(rs, l, pos, st) {
                let on_ = on(st, P::Powered);
                let sto = diode_should_turn_on(rs, l, pos, st);
                if on_ != sto && !will_tick_this_tick(rs, pos, b) {
                    let pr = if diode_prioritize(l, pos, st) {
                        prio::EXTREMELY_HIGH
                    } else if on_ {
                        prio::VERY_HIGH
                    } else {
                        prio::HIGH
                    };
                    schedule(rs, l, pos, b, diode_delay(st), pr);
                }
            }
        }
    }
}

fn repeater_tick<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    if repeater_locked(rs, l, pos, st) {
        return;
    }
    let on_ = on(st, P::Powered);
    let sto = diode_should_turn_on(rs, l, pos, st);
    if on_ && !sto {
        set_block(rs, l, pos, setb(st, P::Powered, false), fl::CLIENTS, UPDATE_LIMIT);
    } else if !on_ {
        set_block(rs, l, pos, setb(st, P::Powered, true), fl::CLIENTS, UPDATE_LIMIT);
        if !sto {
            schedule(rs, l, pos, block(st), diode_delay(st), prio::VERY_HIGH);
        }
    }
}

fn comparator_refresh<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let out = comparator_calc(rs, l, pos, st);
    let old = rs.comparators.insert(pos, out).unwrap_or(0);
    if old != out {
        l.save_comparator_output(pos, out);
    }
    if old != out || get(st, P::Mode) == 0 {
        let sto = diode_should_turn_on(rs, l, pos, st);
        let on_ = on(st, P::Powered);
        if on_ && !sto {
            set_block(rs, l, pos, setb(st, P::Powered, false), fl::CLIENTS, UPDATE_LIMIT);
        } else if !on_ && sto {
            set_block(rs, l, pos, setb(st, P::Powered, true), fl::CLIENTS, UPDATE_LIMIT);
        }
        update_neighbors_in_front(rs, l, pos, st);
    }
}

/// `DiodeBlock.updateNeighborsInFront` (also the observer's).
fn update_neighbors_in_front<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let f = get(st, P::Facing);
    let op = rel(pos, opposite(f));
    neighbor_changed_at(rs, l, op, block(st));
    update_neighbors_except(rs, l, op, block(st), f);
}

// ------------------------------------------------------------------ torches

fn torch_has_signal<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16) -> bool {
    match kind(st) {
        K::WallTorch => {
            let o = opposite(get(st, P::Facing));
            has_signal(rs, l, rel(pos, o), o)
        }
        _ => has_signal(rs, l, rel(pos, DOWN), DOWN),
    }
}

fn torch_can_survive<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> bool {
    match kind(st) {
        K::WallTorch => {
            let f = get(st, P::Facing);
            sturdy(l.get(rel(pos, opposite(f))), f)
        }
        _ => sturdy_center(l.get(rel(pos, DOWN)), UP),
    }
}

fn torch_notify<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    for d in ALL {
        update_neighbors_at(rs, l, rel(pos, d), block(st));
    }
}

fn torch_tick<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let sig = torch_has_signal(rs, l, pos, st);
    let now = l.time();
    prune_torch_toggles(rs, now);
    if on(st, P::Lit) {
        if sig {
            set_block(rs, l, pos, setb(st, P::Lit, false), fl::ALL, UPDATE_LIMIT);
            if torch_toggled_too_often(rs, pos, now, true) {
                l.level_event(1502, pos, 0);
                let b = block(l.get(pos));
                schedule(rs, l, pos, b, 160, prio::NORMAL);
            }
        }
    } else if !sig && !torch_toggled_too_often(rs, pos, now, false) {
        set_block(rs, l, pos, setb(st, P::Lit, true), fl::ALL, UPDATE_LIMIT);
    }
}

// ------------------------------------------------------------------ levers, buttons, plates

fn attached_can_survive<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> bool {
    let cd = connected_dir(st);
    sturdy(l.get(rel(pos, opposite(cd))), cd)
}

fn attached_update_neighbours<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let front = opposite(connected_dir(st));
    update_neighbors_at(rs, l, pos, block(st));
    update_neighbors_at(rs, l, rel(pos, front), block(st));
}

/// `LeverBlock.pull`.
pub fn lever_pull<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let ns = setb(st, P::Powered, !on(st, P::Powered));
    set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
    attached_update_neighbours(rs, l, pos, ns);
    let powered = on(ns, P::Powered);
    l.sound("block.lever.click", pos, 0.3, if powered { 0.6 } else { 0.5 }, CAT_BLOCKS, false);
    l.game_event(
        if powered {
            crate::game::blocks::sculk::GameEvent::BlockActivate
        } else {
            crate::game::blocks::sculk::GameEvent::BlockDeactivate
        },
        pos,
        ns,
    );
}

/// Whether a button block is wooden (`BlockSetType.canButtonBeActivatedByArrows`).
#[inline]
pub fn button_can_arrow(st: u16) -> bool {
    matches!(t().set[block(st) as usize], Set::Wooden | Set::Cherry | Set::Bamboo | Set::Nether)
}

/// `ButtonBlock.checkPressed`: wooden buttons stay pressed while an arrow intersects them.
pub fn button_check_pressed<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let K::Button(ticks) = kind(st) else { return };
    let should_press = button_can_arrow(st) && l.has_arrow_in(pos);
    let was_pressed = on(st, P::Powered);
    if should_press != was_pressed {
        let ns = setb(st, P::Powered, should_press);
        set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
        attached_update_neighbours(rs, l, pos, st);
        button_sound(l, st, pos, should_press);
        l.game_event(
            if should_press {
                crate::game::blocks::sculk::GameEvent::BlockActivate
            } else {
                crate::game::blocks::sculk::GameEvent::BlockDeactivate
            },
            pos,
            ns,
        );
    }
    if should_press {
        schedule(rs, l, pos, block(st), ticks as u32, prio::NORMAL);
    }
}

/// `TargetBlock.onProjectileHit` -> `updateRedstoneOutput`: power 1..=15 by hit distance from face center,
/// 20 ticks for arrows/tridents, 8 ticks for other projectiles.
pub fn target_projectile_hit<L: Lvl>(
    rs: &mut Rs,
    l: &mut L,
    pos: BlockPos,
    st: u16,
    face: u8,
    hit_pos: [f64; 3],
    is_arrow: bool,
) -> u8 {
    if kind(st) != K::Target {
        return 0;
    }
    let fx = (hit_pos[0] - hit_pos[0].floor() - 0.5).abs();
    let fy = (hit_pos[1] - hit_pos[1].floor() - 0.5).abs();
    let fz = (hit_pos[2] - hit_pos[2].floor() - 0.5).abs();
    let dist = match face {
        DOWN | UP => fx.max(fz),
        NORTH | SOUTH => fx.max(fy),
        _ => fy.max(fz),
    };
    let power = ((15.0 * ((0.5 - dist) / 0.5).clamp(0.0, 1.0)).ceil() as u8).max(1);
    let duration = if is_arrow { 20 } else { 8 };
    if !has_scheduled(rs, pos, block(st)) {
        set_block(rs, l, pos, set(st, P::Power, power), fl::ALL, UPDATE_LIMIT);
        schedule(rs, l, pos, block(st), duration, prio::NORMAL);
    }
    power
}

/// `ButtonBlock.press`.
pub fn button_press<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    let K::Button(ticks) = kind(st) else { return };
    let ns = setb(st, P::Powered, true);
    set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
    attached_update_neighbours(rs, l, pos, st);
    schedule(rs, l, pos, block(st), ticks as u32, prio::NORMAL);
    button_sound(l, st, pos, true);
    l.game_event(crate::game::blocks::sculk::GameEvent::BlockActivate, pos, ns);
}

fn set_prefix(st: u16) -> &'static str {
    match t().set[block(st) as usize] {
        Set::Wooden => "wooden",
        Set::Cherry => "cherry_wood",
        Set::Bamboo => "bamboo_wood",
        Set::Nether => "nether_wood",
        Set::Iron => "iron",
        Set::Copper => "copper",
        Set::Stone => "stone",
        Set::Gold => "metal",
    }
}

fn button_sound<L: Lvl>(l: &mut L, st: u16, pos: BlockPos, pressed: bool) {
    let name = format!("block.{}_button.click_{}", set_prefix(st), if pressed { "on" } else { "off" });
    l.sound(&name, pos, 1.0, 1.0, CAT_BLOCKS, pressed);
}

fn door_sound<L: Lvl>(l: &mut L, st: u16, pos: BlockPos, open: bool, skip_actor: bool) {
    let what = match kind(st) {
        K::Door { .. } => "door",
        K::Trapdoor { .. } => "trapdoor",
        _ => "fence_gate",
    };
    let name = if what == "fence_gate" && t().set[block(st) as usize] == Set::Wooden {
        format!("block.fence_gate.{}", if open { "open" } else { "close" })
    } else {
        format!("block.{}_{}.{}", set_prefix(st), what, if open { "open" } else { "close" })
    };
    let pitch = l.rand() * 0.1 + 0.9;
    l.sound(&name, pos, 1.0, pitch, CAT_BLOCKS, skip_actor);
    l.game_event(
        if open {
            crate::game::blocks::sculk::GameEvent::BlockOpen
        } else {
            crate::game::blocks::sculk::GameEvent::BlockClose
        },
        pos,
        st,
    );
}

fn plate_can_survive<L: Lvl>(l: &L, pos: BlockPos) -> bool {
    let below = l.get(rel(pos, DOWN));
    sturdy_rigid(below, UP) || sturdy_center(below, UP)
}

fn plate_update_neighbours<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    update_neighbors_at(rs, l, pos, block(st));
    update_neighbors_at(rs, l, rel(pos, DOWN), block(st));
}

fn plate_strength<L: Lvl>(l: &L, pos: BlockPos, st: u16) -> u8 {
    let min = [pos.x as f64 + 1.0 / 16.0, pos.y as f64, pos.z as f64 + 1.0 / 16.0];
    let max = [pos.x as f64 + 15.0 / 16.0, pos.y as f64 + 0.25, pos.z as f64 + 15.0 / 16.0];
    match kind(st) {
        K::Weighted(maxw) => {
            let n = l.count_entities(min, max, false);
            if n > 0 {
                let pct = n.min(maxw as usize) as f32 / maxw as f32;
                (pct * 15.0).ceil() as u8
            } else {
                0
            }
        }
        K::Plate { mobs } => {
            if l.count_entities(min, max, mobs) > 0 {
                15
            } else {
                0
            }
        }
        _ => 0,
    }
}

fn plate_check<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16, old: u8) {
    let sig = plate_strength(l, pos, st);
    if old != sig {
        let ns = match kind(st) {
            K::Weighted(_) => set(st, P::Power, sig),
            _ => setb(st, P::Powered, sig > 0),
        };
        set_block(rs, l, pos, ns, fl::CLIENTS, UPDATE_LIMIT);
        plate_update_neighbours(rs, l, pos, st);
    }
    let (was, is) = (old > 0, sig > 0);
    if was != is {
        let name = format!("block.{}_pressure_plate.click_{}", set_prefix(st), if is { "on" } else { "off" });
        l.sound(&name, pos, 1.0, 1.0, CAT_BLOCKS, false);
        l.game_event(
            if is {
                crate::game::blocks::sculk::GameEvent::BlockActivate
            } else {
                crate::game::blocks::sculk::GameEvent::BlockDeactivate
            },
            pos,
            st,
        );
    }
    if is {
        let delay = if matches!(kind(st), K::Weighted(_)) { 10 } else { 20 };
        schedule(rs, l, pos, block(st), delay, prio::NORMAL);
    }
}

/// `BasePressurePlateBlock.entityInside`.
pub fn plate_entity_inside<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    if plate_signal(st) == 0 {
        plate_check(rs, l, pos, st, 0);
    }
}

// ------------------------------------------------------------------ misc blocks

/// `TntBlock.prime`: returns false when `tnt_explodes` is disabled so the TNT block stays intact.
fn prime<L: Lvl>(l: &mut L, pos: BlockPos) -> bool {
    if l.rules().is_some_and(|r| !r.bool_at(crate::game::cmd::rules::IDX_TNT_EXPLODES)) {
        return false;
    }
    l.prime_tnt(pos);
    l.game_event(crate::game::blocks::sculk::GameEvent::PrimeFuse, pos, 0);
    true
}

fn copper_bulb_flip<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let sig = has_neighbor_signal(rs, l, pos);
    if sig != on(st, P::Powered) {
        let mut ns = st;
        if !on(st, P::Powered) {
            ns = setb(ns, P::Lit, !on(ns, P::Lit));
            let name = if on(ns, P::Lit) { "block.copper_bulb.turn_on" } else { "block.copper_bulb.turn_off" };
            l.sound(name, pos, 1.0, 1.0, CAT_BLOCKS, false);
            l.game_event(crate::game::blocks::sculk::GameEvent::BlockChange, pos, ns);
        }
        set_block(rs, l, pos, setb(ns, P::Powered, sig), fl::ALL, UPDATE_LIMIT);
    }
}

fn hopper_check<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let should = !has_neighbor_signal(rs, l, pos);
    if should != on(st, P::Enabled) {
        set_block(rs, l, pos, setb(st, P::Enabled, should), fl::CLIENTS, UPDATE_LIMIT);
    }
}

fn ring_bell<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let dir = get(st, P::Facing);
    queue_block_event(rs, pos, block(st), 1, dir);
    l.sound("block.bell.use", pos, 2.0, 1.0, CAT_BLOCKS, false);
    let dim = l.dim();
    if let Some(g) = l.game() {
        g.blocks.bells.on_ring(dim, pos);
    }
}

/// Instrument names by `NoteBlockInstrument` (block below / mob head above).
fn instrument_below(st: u16) -> &'static str {
    let n = block_name(st);
    if n.ends_with("_log")
        || n.ends_with("_planks")
        || n.ends_with("_wood")
        || n.ends_with("_stem")
        || n.ends_with("_hyphae")
        || n.ends_with("_fence")
        || n.ends_with("_fence_gate")
        || n.ends_with("_door")
        || n.ends_with("_trapdoor")
        || n.ends_with("_slab") && n.contains("oak")
        || matches!(
            n,
            "note_block"
                | "jukebox"
                | "bookshelf"
                | "chest"
                | "trapped_chest"
                | "crafting_table"
                | "barrel"
                | "lectern"
                | "composter"
                | "beehive"
                | "bee_nest"
                | "loom"
                | "cartography_table"
                | "fletching_table"
                | "smithing_table"
                | "chiseled_bookshelf"
                | "daylight_detector"
        )
    {
        return "bass";
    }
    if n == "sand" || n == "red_sand" || n == "gravel" || n.ends_with("concrete_powder") || n.starts_with("suspicious_") {
        return "snare";
    }
    if n == "glass" || n.ends_with("stained_glass") || n.ends_with("glass_pane") || n == "tinted_glass" || matches!(n, "sea_lantern" | "beacon") {
        return "hat";
    }
    match n {
        "gold_block" => return "bell",
        "clay" | "infested_stone" => return "flute",
        "packed_ice" => return "chime",
        "bone_block" => return "xylophone",
        "iron_block" => return "iron_xylophone",
        "soul_sand" => return "cow_bell",
        "pumpkin" | "carved_pumpkin" | "jack_o_lantern" => return "didgeridoo",
        "emerald_block" => return "bit",
        "hay_block" => return "banjo",
        "glowstone" => return "pling",
        _ => {}
    }
    if n.ends_with("_wool") {
        return "guitar";
    }
    let full = rine_data::get().blocks.has(st, rine_data::blocks::flag::TOOL_REQUIRED);
    if full
        || n.contains("stone")
        || n.contains("brick")
        || n.ends_with("_ore")
        || n.contains("deepslate")
        || n.contains("terracotta")
        || n.contains("quartz")
        || matches!(n, "netherrack" | "obsidian" | "crying_obsidian" | "bedrock" | "basalt" | "end_stone" | "prismarine" | "magma_block" | "respawn_anchor")
    {
        return "basedrum";
    }
    "harp"
}

/// Mob heads set a non-tunable instrument from above.
fn instrument_above(st: u16) -> Option<&'static str> {
    Some(match block_name(st) {
        "zombie_head" => "zombie",
        "skeleton_skull" => "skeleton",
        "creeper_head" => "creeper",
        "dragon_head" => "dragon",
        "wither_skeleton_skull" => "wither_skeleton",
        "piglin_head" => "piglin",
        "player_head" => "custom_head",
        _ => return None,
    })
}

fn note_with_instrument<L: Lvl>(l: &L, st: u16, pos: BlockPos) -> u16 {
    let ins = instrument_above(l.get(rel(pos, UP))).unwrap_or_else(|| instrument_below(l.get(rel(pos, DOWN))));
    rine_data::get().blocks.with_prop(st, "instrument", ins).unwrap_or(st)
}

fn instrument_name(st: u16) -> &'static str {
    instrument_table().get(st as usize).copied().unwrap_or("harp")
}

fn play_note<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    let ins = instrument_name(st);
    let above_head = matches!(ins, "zombie" | "skeleton" | "creeper" | "dragon" | "wither_skeleton" | "piglin" | "custom_head");
    if above_head || is_air(l.get(rel(pos, UP))) {
        queue_block_event(rs, pos, block(st), 0, 0);
        l.game_event(crate::game::blocks::sculk::GameEvent::NoteBlockPlay, pos, st);
    }
}

/// Sound event id for a non-custom `NoteBlockInstrument` (`NoteBlockInstrument.java:9-34`).
pub(crate) fn note_sound_for_instrument(ins: &str) -> (&'static str, bool) {
    match ins {
        "zombie" => ("block.note_block.imitate.zombie", false),
        "skeleton" => ("block.note_block.imitate.skeleton", false),
        "creeper" => ("block.note_block.imitate.creeper", false),
        "dragon" => ("block.note_block.imitate.ender_dragon", false),
        "wither_skeleton" => ("block.note_block.imitate.wither_skeleton", false),
        "piglin" => ("block.note_block.imitate.piglin", false),
        "basedrum" => ("block.note_block.basedrum", true),
        "snare" => ("block.note_block.snare", true),
        "hat" => ("block.note_block.hat", true),
        "bass" => ("block.note_block.bass", true),
        "flute" => ("block.note_block.flute", true),
        "bell" => ("block.note_block.bell", true),
        "guitar" => ("block.note_block.guitar", true),
        "chime" => ("block.note_block.chime", true),
        "xylophone" => ("block.note_block.xylophone", true),
        "iron_xylophone" => ("block.note_block.iron_xylophone", true),
        "cow_bell" => ("block.note_block.cow_bell", true),
        "didgeridoo" => ("block.note_block.didgeridoo", true),
        "bit" => ("block.note_block.bit", true),
        "banjo" => ("block.note_block.banjo", true),
        "pling" => ("block.note_block.pling", true),
        "trumpet" => ("block.note_block.trumpet", true),
        "trumpet_exposed" => ("block.note_block.trumpet_exposed", true),
        "trumpet_oxidized" => ("block.note_block.trumpet_oxidized", true),
        "trumpet_weathered" => ("block.note_block.trumpet_weathered", true),
        _ => ("block.note_block.harp", true),
    }
}

/// `NoteBlock.triggerEvent`.
fn note_event<L: Lvl>(l: &mut L, st: u16, pos: BlockPos) -> bool {
    let ins = instrument_name(st);
    if ins == "custom_head" {
        let Some(sound_id) = l.note_block_sound(pos) else {
            return false;
        };
        l.sound(&sound_id, pos, 3.0, 1.0, CAT_RECORDS, false);
        return true;
    }
    let (name, tunable) = note_sound_for_instrument(ins);
    let pitch = if tunable { 2f32.powf((get(st, P::Note) as f32 - 12.0) / 12.0) } else { 1.0 };
    l.sound(name, pos, 3.0, pitch, CAT_RECORDS, false);
    true
}

/// Daylight detector update (`DaylightDetectorBlock.updateSignalStrength`).
pub fn daylight_update<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos) {
    // Vanilla 26.3 `DaylightDetectorBlock`: uses `EnvironmentAttributes.SUN_ANGLE` in skylight dims.
    if !l.dim().has_skylight() {
        return;
    }
    let sun = rine_world::systems::timeline::EnvironmentAttributeSystem::sun_angle_rad(l.dim(), l.day_time());
    let darken = l.sky_darken() as i32;
    let mut target = l.sky_light(pos) as i32 - darken;
    if on(st, P::Inverted) {
        target = 15 - target;
    } else if target > 0 {
        let offset = if sun < std::f32::consts::PI { 0.0 } else { std::f32::consts::TAU };
        let a = sun + (offset - sun) * 0.2;
        target = (target as f32 * a.cos()).round() as i32;
    }
    let target = target.clamp(0, 15) as u8;
    if get(st, P::Power) != target {
        set_block(rs, l, pos, set(st, P::Power, target), fl::ALL, UPDATE_LIMIT);
    }
}

/// `DimensionType.timeOfDay` for the overworld.
fn time_of_day(day: i64) -> f32 {
    let d = (day.rem_euclid(24000)) as f64 / 24000.0 - 0.25;
    let f = d - d.floor();
    let g = 0.5 - (f * std::f64::consts::PI).cos() / 2.0;
    ((f * 2.0 + g) / 3.0) as f32
}

// ------------------------------------------------------------------ block events

/// `ServerLevel.runBlockEvents`.
pub fn run_block_events<L: Lvl>(rs: &mut Rs, l: &mut L) {
    let mut later = Vec::new();
    while let Some(e) = pop_block_event(rs) {
        let (pos, blk, a, b) = e;
        if !l.block_ticking(pos) {
            later.push(e);
            continue;
        }
        let st = l.get(pos);
        if block(st) == blk && trigger_event(rs, l, st, pos, a, b) {
            l.block_event_packet(pos, blk, a, b);
        }
    }
    for e in later {
        push_block_event(rs, e);
    }
}

fn trigger_event<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, a: u8, b: u8) -> bool {
    match kind(st) {
        K::Piston { .. } => piston::trigger_event::<L, Engine>(rs, l, st, pos, a, b),
        K::Note => note_event(l, st, pos),
        K::Bell => true,
        _ => false,
    }
}

// ------------------------------------------------------------------ player use

/// `useWithoutItem` of the redstone blocks. `look` is the player's horizontal
/// direction (fence gates). Returns true when handled.
pub fn use_block<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16, look: u8) -> bool {
    match kind(st) {
        K::Lever => {
            lever_pull(rs, l, pos, st);
            true
        }
        K::Button(_) => {
            if !on(st, P::Powered) {
                button_press(rs, l, pos, st);
            }
            true
        }
        K::Repeater => {
            let d = get(st, P::Delay) % 4 + 1;
            set_block(rs, l, pos, set(st, P::Delay, d), fl::ALL, UPDATE_LIMIT);
            true
        }
        K::Comparator => {
            let ns = set(st, P::Mode, 1 - get(st, P::Mode));
            let pitch = if get(ns, P::Mode) == 1 { 0.55 } else { 0.5 };
            l.sound("block.comparator.click", pos, 0.3, pitch, CAT_BLOCKS, true);
            set_block(rs, l, pos, ns, fl::CLIENTS, UPDATE_LIMIT);
            if block(l.get(pos)) == block(ns) {
                let cur = l.get(pos);
                comparator_refresh(rs, l, pos, cur);
            }
            true
        }
        K::Wire => wire_use(rs, l, st, pos),
        K::Daylight => {
            let ns = setb(st, P::Inverted, !on(st, P::Inverted));
            set_block(rs, l, pos, ns, fl::CLIENTS, UPDATE_LIMIT);
            daylight_update(rs, l, ns, pos);
            rs.daylight.insert(pos);
            true
        }
        K::Note => {
            let ns = set(st, P::Note, (get(st, P::Note) + 1) % 25);
            set_block(rs, l, pos, ns, fl::ALL, UPDATE_LIMIT);
            play_note(rs, l, ns, pos);
            l.award_custom_stat(crate::stats::custom::TUNE_NOTEBLOCK);
            true
        }
        K::Door { iron: false } => {
            let ns = setb(st, P::Open, !on(st, P::Open));
            set_block(rs, l, pos, ns, fl::CLIENTS | fl::IMMEDIATE, UPDATE_LIMIT);
            door_sound(l, st, pos, on(ns, P::Open), true);
            true
        }
        K::Trapdoor { iron: false } => {
            let ns = setb(st, P::Open, !on(st, P::Open));
            set_block(rs, l, pos, ns, fl::CLIENTS, UPDATE_LIMIT);
            door_sound(l, st, pos, on(ns, P::Open), true);
            true
        }
        K::FenceGate => {
            let ns = if on(st, P::Open) {
                setb(st, P::Open, false)
            } else {
                let mut s = st;
                if get(s, P::Facing) == opposite(look) {
                    s = set(s, P::Facing, look);
                }
                setb(s, P::Open, true)
            };
            set_block(rs, l, pos, ns, fl::CLIENTS | fl::IMMEDIATE, UPDATE_LIMIT);
            door_sound(l, st, pos, on(ns, P::Open), true);
            true
        }
        K::Door { iron: true } | K::Trapdoor { iron: true } => false,
        _ => false,
    }
}

/// `setPlacedBy` effects of a block a player just placed.
pub fn placed_by<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    let st = l.get(pos);
    match kind(st) {
        K::Repeater | K::Comparator => {
            if diode_should_turn_on(rs, l, pos, st) {
                schedule(rs, l, pos, block(st), 1, prio::NORMAL);
            }
        }
        K::Piston { .. } => piston::check_if_extend(rs, l, pos, st),
        K::Crafter => {
            if on(st, P::Triggered) {
                schedule(rs, l, pos, block(st), 4, prio::NORMAL);
            }
        }
        K::TripwireHook => {
            let mut h = TripwireHost(rs, l);
            super::tripwire::hook_placed_by(&mut h, pos, st);
        }
        _ => crate::game::blocks::placed_by(rs, l, st, pos),
    }
}

/// `getStateForPlacement` corrections of redstone blocks: wire connections,
/// repeater lock, lamp/door/trapdoor/gate power, note block instrument.
pub fn placement_state<L: Lvl>(rs: &Rs, l: &L, pos: BlockPos, st: u16) -> u16 {
    match kind(st) {
        K::Wire => wire_placement(rs, l, pos),
        K::Repeater => setb(st, P::Locked, repeater_locked(rs, l, pos, st)),
        K::Lamp => setb(st, P::Lit, has_neighbor_signal(rs, l, pos)),
        K::Door { .. } => {
            let p = has_neighbor_signal(rs, l, pos) || has_neighbor_signal(rs, l, rel(pos, UP));
            setb(setb(st, P::Powered, p), P::Open, p)
        }
        K::Trapdoor { .. } | K::FenceGate => {
            if has_neighbor_signal(rs, l, pos) {
                setb(setb(st, P::Open, true), P::Powered, true)
            } else {
                st
            }
        }
        K::Note => note_with_instrument(l, st, pos),
        K::Crafter => setb(st, P::Triggered, has_neighbor_signal(rs, l, pos)),
        K::Skull | K::Shelf => setb(st, P::Powered, has_neighbor_signal(rs, l, pos)),
        K::Tripwire => super::tripwire::wire_placement(&LvlView(l), pos),
        _ => st,
    }
}

/// Players and other entities standing in pressure plates or tripwires (vanilla
/// `entityInside` from the entity movement pass).
pub fn entity_inside<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos) {
    let st = l.get(pos);
    match kind(st) {
        K::Plate { .. } | K::Weighted(_) => plate_entity_inside(rs, l, pos, st),
        K::Tripwire => {
            let mut h = TripwireHost(rs, l);
            super::tripwire::wire_entity_inside(&mut h, pos, st);
        }
        K::DetectorRail => super::rails::detector_entity_inside::<L, Engine>(rs, l, pos, st),
        K::Button(_) => {
            if !on(st, P::Powered) && button_can_arrow(st) {
                button_check_pressed(rs, l, pos, st);
            }
        }
        _ => {}
    }
}

struct LvlView<'a, L>(&'a L);

impl<L: Lvl> super::tripwire::BlockView for LvlView<'_, L> {
    #[inline]
    fn get(&self, pos: BlockPos) -> u16 {
        self.0.get(pos)
    }
}

struct TripwireHost<'a, L>(&'a mut Rs, &'a mut L);

impl<L: Lvl> super::tripwire::Host for TripwireHost<'_, L> {
    #[inline]
    fn get(&self, pos: BlockPos) -> u16 {
        self.1.get(pos)
    }
    #[inline]
    fn set_block(&mut self, pos: BlockPos, st: u16) {
        set_block(self.0, self.1, pos, st, fl::ALL, UPDATE_LIMIT);
    }
    #[inline]
    fn schedule_tick(&mut self, pos: BlockPos, blk: u16, delay: u32) {
        schedule(self.0, self.1, pos, blk, delay, prio::NORMAL);
    }
    #[inline]
    fn has_scheduled_tick(&self, pos: BlockPos, blk: u16) -> bool {
        has_scheduled(self.0, pos, blk)
    }
    #[inline]
    fn update_neighbors(&mut self, pos: BlockPos, blk: u16) {
        update_neighbors_at(self.0, self.1, pos, blk);
    }
    #[inline]
    fn has_trigger_entity(&self, min: [f64; 3], max: [f64; 3]) -> bool {
        self.1.has_trigger_entity(min, max)
    }
    #[inline]
    fn sound(&mut self, name: &str, pos: BlockPos, vol: f32, pitch: f32) {
        self.1.sound(name, pos, vol, pitch, CAT_BLOCKS, false);
    }
    #[inline]
    fn rand(&mut self) -> f32 {
        self.1.rand()
    }
}

/// Moving piston and daylight detector block entities (`tickBlockEntities`).
pub fn tick_block_entities<L: Lvl>(rs: &mut Rs, l: &mut L) {
    piston::tick_movers::<L, Engine>(rs, l);
    if l.dim().has_skylight() && l.time() % 20 == 0 && !rs.daylight.is_empty() {
        let mut list: Vec<BlockPos> = rs.daylight.iter().copied().collect();
        list.sort_by_key(|p| (p.x, p.z, p.y));
        for p in list {
            if !l.be_ticking(p) {
                continue;
            }
            let st = l.get(p);
            if kind(st) == K::Daylight {
                daylight_update(rs, l, st, p);
            } else {
                rs.daylight.remove(&p);
            }
        }
    }
}
