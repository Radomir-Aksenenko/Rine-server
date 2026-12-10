//! Live behavior adapters wiring Vanilla 26.3 & Boss state machines (`systems::bosses`)
//! into the per-mob `MobBehavior` tick/hurt/metadata lifecycle without bloating `behaviors/mod.rs`.

use super::{BehaviorTickCtx, BehaviorTickOut, HurtBehaviorCtx, HurtBehaviorOut, MobQuery};
use crate::game::entity::ai::mobs::next_int;
use crate::game::entity::ai::path_type::{table, BlockLookup, PT_SOLID};
use super::bosses::{
    BreezeState, CopperGolemState, CreakingState, DragonPhase, DragonTickOut, EnderDragonState, HappyGhastState,
    NautilusState, ShulkerState, SulfurCubeState, WardenState, WardenTickOut, ZombieVillagerCureState,
};
use crate::out;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// O(1) LUT for `ZombieVillager.getConversionProgress` special blocks (`beds` + `iron_bars`).
fn is_cure_boost_block(state_id: u16) -> bool {
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let blocks = &rine_data::get().blocks;
        blocks
            .states
            .iter()
            .map(|st| {
                let name = blocks.blocks[st.block as usize].name.as_str();
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                u8::from(short == "iron_bars" || short.ends_with("_bed"))
            })
            .collect()
    });
    tbl.get(state_id as usize).copied().unwrap_or(0) != 0
}

fn oxidized_statue_state() -> u16 {
    static ST: OnceLock<u16> = OnceLock::new();
    *ST.get_or_init(|| rine_data::get().blocks.default_state("oxidized_copper_golem_statue"))
}

pub(super) fn tick_copper_golem<L: BlockLookup, M: MobQuery>(
    st: &mut CopperGolemState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    if ctx.no_ai {
        return out;
    }
    let bx = ctx.pos[0].floor() as i32;
    let by = ctx.pos[1].floor() as i32;
    let bz = ctx.pos[2].floor() as i32;
    let in_air = ctx.lookup.get_block(bx, by, bz) == 0;
    if st.tick_weathering(ctx.tick as i64, in_air, ctx.rng) {
        let statue = oxidized_statue_state();
        if statue != 0 {
            out.set_block = Some(([bx, by, bz], statue));
            out.sound = Some(("minecraft:entity.copper_golem_become_statue", 6, 1.0, 1.0));
            out.discard = true;
        }
    } else if ctx.tick % 60 == 0 {
        out.copper_golem_sort = true;
    }
    out
}

pub(super) fn tick_sulfur_cube<L: BlockLookup, M: MobQuery>(
    st: &mut SulfurCubeState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    if st.floats_in_liquids() && (ctx.in_water || ctx.in_lava) {
        ctx.vel[1] = ctx.vel[1].max(0.08);
    }
    if ctx.fire_ticks > 0 {
        st.prime_on_ignition();
    } else if ctx.tick % 4 == 0 {
        // Vanilla 26.3 `SulfurCube`: primes when standing on a redstone-powered block or redstone block.
        let bx = ctx.pos[0].floor() as i32;
        let by = (ctx.pos[1] - 0.1).floor() as i32;
        let bz = ctx.pos[2].floor() as i32;
        let below = ctx.lookup.get_block(bx, by, bz);
        if below != 0 {
            let blocks = &rine_data::get().blocks;
            let bn = blocks.block_of(below).name.as_str();
            let powered = bn == "minecraft:redstone_block"
                || blocks.get_prop(below, "powered") == Some("true")
                || (bn.contains("redstone") && blocks.get_prop(below, "power").is_some_and(|p| p != "0"));
            if powered {
                st.prime_on_ignition();
            }
        }
    }
    if st.tick() {
        out.explode_power = Some(3.0);
        out.discard = true;
    }
    out
}

pub(super) fn on_hurt_sulfur_cube(st: &mut SulfurCubeState, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
    if matches!(ctx.cause, "in_fire" | "on_fire" | "lava" | "explosion" | "player_explosion" | "fireball") {
        st.prime_on_ignition();
    }
    HurtBehaviorOut::default()
}

pub(super) fn tick_happy_ghast<L: BlockLookup, M: MobQuery>(
    st: &mut HappyGhastState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    st.tick(
        ctx.pos[1],
        ctx.in_rain_or_snow,
        ctx.player_standing_on_top,
        ctx.health,
        ctx.max_health,
    );
    if st.stays_still {
        ctx.nav.stop();
        ctx.vel[0] *= 0.2;
        ctx.vel[1] *= 0.2;
        ctx.vel[2] *= 0.2;
        out.skip_goals = true;
    }
    out
}

pub(super) fn tick_nautilus<L: BlockLookup, M: MobQuery>(
    st: &mut NautilusState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let _ = st.tick(ctx.in_water, ctx.has_rider);
    BehaviorTickOut::default()
}

pub(super) fn tick_creaking<L: BlockLookup, M: MobQuery>(
    st: &mut CreakingState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    let looking = ctx.players.any_looking_at(ctx.dim, *ctx.pos, 32.0);
    st.is_active = ctx.target.is_some();
    if st.tick(looking, ctx.day_time) {
        out.discard = true;
    }
    if !st.can_move {
        out.skip_goals = true;
    }
    out
}

pub(super) fn tick_warden<L: BlockLookup, M: MobQuery>(
    st: &mut WardenState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    if ctx.no_ai {
        return out;
    }
    // Drive blind Warden's target & 34-tick Sonic Boom charge strictly from `WardenState` anger levels.
    let (suspect_uuid, anger) = st.highest_anger();
    if anger >= 80 {
        if let Some(u) = suspect_uuid {
            if let Some(p) = ctx.players.by_uuid(u) {
                if !p.dead && p.gamemode != 1 && p.gamemode != 3 {
                    *ctx.target = Some(crate::game::entity::ai::sense::MobTarget::Player(p.slot));
                    let dx = p.pos[0] - ctx.pos[0];
                    let dy = p.pos[1] - ctx.pos[1];
                    let dz = p.pos[2] - ctx.pos[2];
                    let hd2 = dx * dx + dz * dz;
                    if hd2 > 9.0 && hd2 <= 225.0 && dy.abs() <= 20.0 {
                        if st.start_sonic_boom(u) {
                            out.sound = Some(("minecraft:entity.warden.sonic_charge", 5, 3.0, 1.0));
                        }
                    }
                }
            }
        }
    } else if ctx.target.is_some() && anger < 40 {
        *ctx.target = None;
    }
    let mut wout = WardenTickOut::default();
    st.tick(ctx.eid, &mut wout);
    if wout.despawn_dug_away {
        out.discard = true;
        return out;
    }
    if wout.apply_darkness_radius.is_some() {
        out.warden_darkness = true;
    }
    if let Some(target_uuid) = wout.fire_sonic_boom_target {
        out.warden_sonic_boom = Some(target_uuid);
        out.sound = Some(("minecraft:entity.warden.sonic_boom", 5, 3.0, 1.0));
    }
    if st.is_digging_or_emerging() {
        ctx.nav.stop();
        out.skip_goals = true;
    }
    out
}

pub(super) fn tick_breeze<L: BlockLookup, M: MobQuery>(
    st: &mut BreezeState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    use super::bosses::BreezePose;
    let mut out = BehaviorTickOut::default();
    if ctx.no_ai {
        return out;
    }
    if st.jump_cooldown > 0 {
        st.jump_cooldown -= 1;
    }
    if st.shoot_cooldown > 0 {
        st.shoot_cooldown -= 1;
    }
    if *ctx.on_ground && st.pose == BreezePose::LongJumping {
        st.pose = BreezePose::Sliding;
        out.sound = Some(("minecraft:entity.breeze.land", 5, 1.0, 1.0));
    }
    if let Some(tgt) = *ctx.target {
        let tpos = match tgt {
            crate::game::entity::ai::sense::MobTarget::Player(s) => ctx.players.by_slot(s).map(|p| p.pos),
            crate::game::entity::ai::sense::MobTarget::Mob(id) => ctx.mobs.by_eid(id).map(|m| m.pos),
        };
        if let Some(tp) = tpos {
            let dx = tp[0] - ctx.pos[0];
            let dz = tp[2] - ctx.pos[2];
            let hdist = (dx * dx + dz * dz).sqrt().max(0.1);
            if st.jump_cooldown == 0 && *ctx.on_ground {
                // Vanilla `BreezeAi` `LongJump`: leap toward/around target (4..24 blocks) every 20..40t.
                let side = if next_int(ctx.rng, 2) == 0 { 1.0 } else { -1.0 };
                let nx = dx / hdist;
                let nz = dz / hdist;
                let dir_x = if hdist < 5.0 { -nx * 0.5 + (-nz * side) * 0.5 } else { nx * 0.65 + (-nz * side) * 0.35 };
                let dir_z = if hdist < 5.0 { -nz * 0.5 + (nx * side) * 0.5 } else { nz * 0.65 + (nx * side) * 0.35 };
                ctx.vel[0] = dir_x * 0.65;
                ctx.vel[1] = 0.65;
                ctx.vel[2] = dir_z * 0.65;
                *ctx.on_ground = false;
                st.pose = BreezePose::LongJumping;
                st.jump_cooldown = 25 + next_int(ctx.rng, 20);
                out.sound = Some(("minecraft:entity.breeze.jump", 5, 1.0, 1.0));
            } else if *ctx.on_ground && st.shoot_cooldown <= 10 {
                st.pose = if st.shoot_cooldown <= 3 { BreezePose::Shooting } else { BreezePose::Inhaling };
                if st.shoot_cooldown == 0 {
                    st.shoot_cooldown = 40;
                }
            }
        }
    } else if *ctx.on_ground && st.pose != BreezePose::Standing {
        st.pose = BreezePose::Standing;
    }
    out
}

pub(super) fn on_hurt_warden(st: &mut WardenState, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
    if let Some(u) = ctx.attacker_uuid {
        st.increase_anger(u, 100);
    }
    HurtBehaviorOut::default()
}

pub(super) fn on_hurt_breeze(_st: &mut BreezeState, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
    if BreezeState::is_immune_to_damage_cause(ctx.cause) {
        HurtBehaviorOut { cancel: true, ..Default::default() }
    } else {
        HurtBehaviorOut::default()
    }
}

pub(super) fn tick_shulker<L: BlockLookup, M: MobQuery>(
    st: &mut ShulkerState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    if ctx.no_ai {
        return out;
    }
    // Teleport when hurt below 50% HP (`Shulker.hurtServer` / `teleportSomewhere`).
    if ctx.hurt_time == 9 && *ctx.health < ctx.max_health * 0.5 && next_int(ctx.rng, 4) == 0 {
        let origin = BlockPos::new(
            ctx.pos[0].floor() as i32,
            ctx.pos[1].floor() as i32,
            ctx.pos[2].floor() as i32,
        );
        let tb = table();
        let lookup = &mut ctx.lookup;
        // Split lookups into two non-overlapping steps using a small stack copy.
        let mut chosen: Option<(BlockPos, u8)> = None;
        const DIRS: [(i32, i32, i32, u8); 6] = [
            (0, -1, 0, 0),
            (0, 1, 0, 1),
            (0, 0, -1, 2),
            (0, 0, 1, 3),
            (-1, 0, 0, 4),
            (1, 0, 0, 5),
        ];
        for _ in 0..17 {
            let cand = BlockPos::new(
                origin.x + 8 - next_int(ctx.rng, 17),
                origin.y + 8 - next_int(ctx.rng, 17),
                origin.z + 8 - next_int(ctx.rng, 17),
            );
            if lookup.get_block(cand.x, cand.y, cand.z) != 0 {
                continue;
            }
            for (dx, dy, dz, face) in DIRS {
                if (tb.flags(lookup.get_block(cand.x + dx, cand.y + dy, cand.z + dz)) & PT_SOLID) != 0 {
                    chosen = Some((cand, face));
                    break;
                }
            }
            if chosen.is_some() {
                break;
            }
        }
        if let Some((np, face)) = chosen {
            *ctx.pos = [np.x as f64 + 0.5, np.y as f64, np.z as f64 + 0.5];
            st.attach_face = face;
            out.sound = Some(("minecraft:entity.shulker.teleport", 5, 1.0, 1.0));
        }
    }
    out
}

pub(super) fn tick_zombie_villager<L: BlockLookup, M: MobQuery>(
    st: &mut ZombieVillagerCureState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    if !st.converting {
        return out;
    }
    let bx = ctx.pos[0].floor() as i32;
    let by = ctx.pos[1].floor() as i32;
    let bz = ctx.pos[2].floor() as i32;
    let mut special = 0i32;
    // Sample +-4 cube only on ticks where `next_f32` could matter or every 20t; cheap early exit at 14.
    if ctx.tick % 20 == 0 {
        'scan: for dx in -4..=4 {
            for dy in -4..=4 {
                for dz in -4..=4 {
                    if is_cure_boost_block(ctx.lookup.get_block(bx + dx, by + dy, bz + dz)) {
                        special += 1;
                        if special >= ZombieVillagerCureState::MAX_SPECIAL_BLOCKS {
                            break 'scan;
                        }
                    }
                }
            }
        }
    }
    if st.tick(special, ctx.rng) {
        out.convert_to = Some(("villager", "minecraft:entity.zombie_villager.converted"));
    }
    out
}

pub(super) fn tick_ender_dragon<L: BlockLookup, M: MobQuery>(
    st: &mut EnderDragonState,
    ctx: &mut BehaviorTickCtx<'_, L, M>,
) -> BehaviorTickOut {
    let mut out = BehaviorTickOut::default();
    if ctx.no_ai {
        return out;
    }
    let near_p = ctx.players.nearest(ctx.dim, *ctx.pos, 150.0).map(|(p, _)| p.pos);
    let alive_crystals = ctx.mobs.end_crystal_count(ctx.dim) as i32;
    let mut dout = DragonTickOut::default();
    st.tick(
        ctx.eid,
        *ctx.pos,
        ctx.rot[0],
        alive_crystals,
        near_p,
        ctx.mob_griefing,
        |x, y, z| ctx.lookup.get_block(x, y, z),
        ctx.rng,
        &mut dout,
    );
    if dout.death_complete {
        out.discard = true;
        return out;
    }
    if let Some(tp) = dout.target_pos {
        let dx = tp[0] - ctx.pos[0];
        let dy = tp[1] - ctx.pos[1];
        let dz = tp[2] - ctx.pos[2];
        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
        ctx.vel[0] += (dx / len * 0.6 - ctx.vel[0]) * 0.15;
        ctx.vel[1] += (dy / len * 0.4 - ctx.vel[1]) * 0.15;
        ctx.vel[2] += (dz / len * 0.6 - ctx.vel[2]) * 0.15;
        ctx.rot[0] = (dz.atan2(dx).to_degrees() as f32) - 90.0;
    }
    if !dout.break_blocks.is_empty() {
        out.break_blocks = dout.break_blocks.into_iter().map(|bp| [bp.x, bp.y, bp.z]).collect();
    }
    if let Some(fb) = dout.spawn_fireball_at_player {
        out.dragon_fireball_target = Some(fb);
    }
    if let Some(bc) = dout.spawn_breath_cloud {
        out.dragon_breath_cloud = Some(bc);
    }
    if st.phase().is_sitting() || st.phase() == DragonPhase::Dying {
        ctx.vel[0] = 0.0;
        ctx.vel[1] = 0.0;
        ctx.vel[2] = 0.0;
        out.skip_goals = true;
    }
    out
}

pub(super) fn meta_hash_copper_golem(st: &CopperGolemState) -> u64 {
    (st.weather_state as u64) | ((st.anim_state as u64) << 4)
}

pub(super) fn write_meta_copper_golem(st: &CopperGolemState, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
    // Index 16 (weather_state) is written by `MobState::write_variant_metadata` from `mob.variant`.
    let mut wrote = false;
    if !only_non_default || st.anim_state as i32 != 0 {
        b = b.typed_varint(17, 37, st.anim_state as i32);
        wrote = true;
    }
    (b, wrote)
}

pub(super) fn meta_hash_creaking(st: &CreakingState) -> u64 {
    let hp = st.home_pos.map_or(0u64, |p| (p.x as u64).wrapping_mul(31) ^ (p.y as u64).wrapping_mul(17) ^ (p.z as u64));
    (st.can_move as u64) | ((st.is_active as u64) << 1) | ((st.is_tearing_down as u64) << 2) | (hp << 4)
}

pub(super) fn meta_hash_shulker(st: &ShulkerState) -> u64 {
    u64::from(st.attach_face) | (u64::from(st.peek) << 8)
}

pub(super) fn write_meta_shulker(st: &ShulkerState, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
    // Index 17 (`peek_byte`) is synced by `MobState` (`peek_dirty`), so only write attach face (index 16).
    if !only_non_default || st.attach_face != 0 {
        b = b.typed_varint(16, 12, i32::from(st.attach_face));
        return (b, true);
    }
    (b, false)
}

pub(super) fn write_meta_zombie_villager(st: &ZombieVillagerCureState, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
    if !only_non_default || st.converting {
        b = b.boolean(19, st.converting);
        return (b, true);
    }
    (b, false)
}

pub(super) fn write_meta_ender_dragon(st: &EnderDragonState, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
    let pid = st.phase() as i32;
    if !only_non_default || pid != 10 {
        b = b.varint(16, pid);
        return (b, true);
    }
    (b, false)
}

#[cfg(test)]
mod tests {
    use super::super::super::mobs::profile;
    use super::super::super::path_type::tests::TestGrid;
    use super::super::super::sense::PlayerIndex;
    use super::super::bosses::{DragonPhase, DragonTickOut, EnderDragonState};
    use super::super::*;

    struct EmptyMobs;
    impl MobQuery for EmptyMobs {
        fn nearest_matching(&self, _: rine_world::DimensionId, _: [f64; 3], _: f64, _: u64, _: u64, _: i32, _: Option<u16>) -> Option<(MobProbe, f64)> { None }
        fn nearest_matching_all(&self, _: rine_world::DimensionId, _: [f64; 3], _: f64, _: u64, _: u64, _: i32, _: Option<u16>) -> Option<(MobProbe, f64)> { None }
        fn by_eid(&self, _: i32) -> Option<MobProbe> { None }
    }

    #[test]
    fn domain4_timers_piglin_barter_nautilus_and_boss_live_parity() {
        rine_data::init();
        let mut rng = 42u64;

        // 1. ZombieNautilus burns in sun unless armored or ridden; regular Nautilus never burns.
        let zn_ty = rine_data::get().entities.id("zombie_nautilus").unwrap() as u16;
        let n_ty = rine_data::get().entities.id("nautilus").unwrap() as u16;
        assert!(profile(zn_ty).burns_in_sun);
        assert!(!profile(n_ty).burns_in_sun);
        let zn_beh = MobBehavior::for_name("zombie_nautilus", &mut rng);
        assert!(zn_beh.nautilus_burns_in_sun(false, false));
        assert!(!zn_beh.nautilus_burns_in_sun(true, false));
        assert!(!zn_beh.nautilus_burns_in_sun(false, true));

        // 2. Endermite with persistence_required must NOT despawn at 2400t.
        let mut mite = MobBehavior::for_name("endermite", &mut rng);
        mite.endermite_set_lifetime(2399);
        let mut grid = TestGrid::new();
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = EmptyMobs;
        let (mut pos, mut vel, mut rot, mut yh, mut yb, mut og, mut hp, mut air, mut love, mut tgt) =
            ([0.5, 64.0, 0.5], [0.0; 3], [0.0; 2], 0.0, 0.0, true, 8.0, 300i16, 0, None);
        let (mut nav, mut mc, mut lc) = (Default::default(), Default::default(), Default::default());
        let out = mite.tick(&mut BehaviorTickCtx {
            lookup: &mut grid, eid: 1, dim: rine_world::DimensionId::Overworld, ty: 0, mob_name: "endermite",
            pos: &mut pos, vel: &mut vel, rot: &mut rot, y_head_rot: &mut yh, y_body_rot: &mut yb,
            on_ground: &mut og, in_water: false, in_lava: false, is_baby: false, no_ai: false,
            health: &mut hp, max_health: 8.0, air_supply: &mut air, variant: 0, sheared: false,
            tamed: false, sitting: false, in_love: &mut love, age_locked: false, fire_ticks: 0,
            hurt_time: 0, last_hurt_by: None, target: &mut tgt, rng: &mut rng, nav: &mut nav,
            move_ctrl: &mut mc, look_ctrl: &mut lc, players: &players, mobs: &mobs,
            tick: 1, day_time: 6000, difficulty: 2, mob_griefing: true, in_nether: false, is_thundering: false,
            height: 0.3, width: 0.4, persistence_required: true, in_rain_or_snow: false,
            has_rider: false, player_standing_on_top: false,
        });
        assert!(!out.discard, "persistent endermite must not despawn");

        // 3. Piglin barter loot table rolls valid Vanilla 26.3 stacks from loot_catalog.
        for _ in 0..50 {
            let stacks = super::super::super::systems::riding::taming::roll_piglin_barter_stacks(&mut rng);
            assert!(!stacks.is_empty() && !stacks[0].is_empty());
        }

        // 4. Ghast explosion_power accessor + Breeze fall immunity + EnderDragon part damage & 200t death.
        let mut gh = MobBehavior::for_name("ghast", &mut rng);
        gh.ghast_set_explosion_power(3);
        assert_eq!(gh.ghast_explosion_power(), 3);

        let mut br = MobBehavior::for_name("breeze", &mut rng);
        let h_fall = br.on_hurt(HurtBehaviorCtx {
            damage: 6.0, health: 30.0, max_health: 30.0, in_water: false, in_liquid: false,
            has_living_attacker: false, is_environmental_panic: false, attacker_uuid: None,
            cause: "fall", rng: &mut rng,
        });
        assert!(h_fall.cancel);

        let mut dr = MobBehavior::for_name("ender_dragon", &mut rng);
        assert_eq!(dr.ender_dragon_part_damage(true, 10.0, false, 200.0), Some(10.0));
        assert_eq!(dr.ender_dragon_part_damage(false, 10.0, false, 200.0), Some(3.5));
        assert!(dr.ender_dragon_start_dying());
        assert!(dr.ender_dragon_is_dying());
    }

    #[test]
    fn phase1_dragon_sitting_arrow_immunity_takeoff_and_multiblock() {
        rine_data::init();
        let dragon_ty = rine_data::get().entities.id("ender_dragon").unwrap() as u16;
        let mut mob = super::super::super::MobState::new(dragon_ty);
        mob.behavior.ender_dragon_set_phase(DragonPhase::SittingFlaming);
        assert!(mob.behavior.ender_dragon_is_sitting());

        // Sitting Ender Dragon is immune to arrows (`EnderDragon.java:546` -> applied == false).
        let mut vel = [0.0; 3];
        let arrow_res = super::super::super::hurt_mob_with_breach(
            &mut mob, [0.0, 64.0, 0.0], &mut vel, false, false, 10.0, "arrow", None, Some([0.0, 66.0, 0.0]), 10, 0,
        );
        assert!(!arrow_res.applied, "sitting dragon must be immune to arrows");
        assert_eq!(mob.health, 200.0);

        // Non-head (tail) hit deals reduced 1/4x + min(dmg, 1) damage (10 -> 3.5).
        let tail_res = super::super::super::hurt_mob_with_breach(
            &mut mob, [0.0, 64.0, 0.0], &mut vel, false, false, 10.0, "player_attack", Some(0), Some([0.0, 65.0, 5.5]), 15, 0,
        );
        assert!(tail_res.applied);
        assert!((mob.health - 196.5).abs() < 0.01, "tail hit must take 3.5 dmg, health={}", mob.health);

        // Melee head hits (yaw=0 -> head at [0, 64.5..65.5, -6.5]) > 25% max HP (> 50.0) force Takeoff!
        mob.hurt_cooldown = 0;
        let melee_res = super::super::super::hurt_mob_with_breach(
            &mut mob, [0.0, 64.0, 0.0], &mut vel, false, false, 55.0, "player_attack", Some(0), Some([0.0, 65.0, -6.5]), 35, 0,
        );
        assert!(melee_res.applied);
        assert_eq!(mob.behavior.ender_dragon_phase(), Some(DragonPhase::Takeoff));

        // Multi-block breaking in `tick_ender_dragon` is not capped to 1 block/tick, and fireball target forwards.
        let stone = rine_data::get().blocks.default_state("stone");
        let mut st = EnderDragonState::new([0.0, 64.0, 0.0]);
        st.set_phase(DragonPhase::StrafePlayer);
        let mut rng = 42u64;
        let mut dout = DragonTickOut::default();
        for _ in 0..40 {
            dout = DragonTickOut::default();
            st.tick(1, [0.0, 70.0, 0.0], 0.0, 3, Some([10.0, 64.0, 0.0]), true, |_, _, _| stone, &mut rng, &mut dout);
        }
        assert!(dout.break_blocks.len() > 1, "dragon must break more than 1 block/tick, got {}", dout.break_blocks.len());
        assert!(dout.spawn_fireball_at_player.is_some(), "StrafePlayer tick 40 must emit fireball target");
    }
}

pub(super) fn meta_hash_sulfur_cube(st: &SulfurCubeState) -> u64 {
    (st.max_fuse as u32 as u64) | ((st.from_bucket as u64) << 32)
}

pub(super) fn write_meta_sulfur_cube(st: &SulfurCubeState, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
    let mut wrote = false;
    if !only_non_default || st.max_fuse != -1 {
        b = b.varint(19, st.max_fuse);
        wrote = true;
    }
    if !only_non_default || st.from_bucket {
        b = b.boolean(20, st.from_bucket);
        wrote = true;
    }
    (b, wrote)
}

pub(super) fn write_meta_creaking(st: &CreakingState, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
    let mut wrote = false;
    if !only_non_default || !st.can_move {
        b = b.boolean(16, st.can_move);
        wrote = true;
    }
    if !only_non_default || st.is_active {
        b = b.boolean(17, st.is_active);
        wrote = true;
    }
    if !only_non_default || st.is_tearing_down {
        b = b.boolean(18, st.is_tearing_down);
        wrote = true;
    }
    if !only_non_default || st.home_pos.is_some() {
        b = b.optional_block_pos(19, st.home_pos);
        wrote = true;
    }
    (b, wrote)
}
