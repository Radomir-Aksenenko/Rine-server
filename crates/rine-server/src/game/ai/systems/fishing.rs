//! Vanilla 26.3 `FishingHook` side-effects, open-water/rain biome lookups,
//! `BuiltInLootTables.FISHING` evaluation (`fish` / `junk` / `treasure`), and
//! `EnchantmentHelper.enchantItem` for fishing treasure (`#minecraft:on_random_loot`).

use super::EffectHost;
use crate::game::entity::Kind;
use crate::game::projectile::{FishingBobberState, FishingStepOut};
use crate::out;
use crate::stack::Stack;
use rine_world::DimensionId;
use std::sync::OnceLock;

/// `EntityEvent.FISHING_ROD_REEL_IN` (`EntityEvent.java:37`).
const EVENT_FISHING_REEL_IN: i8 = 31;

/// Biome precipitation & temperature table matching `blocks/fire.rs` + jungle bamboo loot.
const BIOMES: &[(&str, bool, f32, bool)] = &[
    ("badlands", false, 2.0, false),
    ("bamboo_jungle", true, 0.95, true),
    ("basalt_deltas", false, 2.0, false),
    ("beach", true, 0.8, false),
    ("birch_forest", true, 0.6, false),
    ("cherry_grove", true, 0.5, false),
    ("cold_ocean", true, 0.5, false),
    ("crimson_forest", false, 2.0, false),
    ("dappled_forest", true, 0.6, false),
    ("dark_forest", true, 0.7, false),
    ("deep_cold_ocean", true, 0.5, false),
    ("deep_dark", true, 0.8, false),
    ("deep_frozen_ocean", true, 0.5, false),
    ("deep_lukewarm_ocean", true, 0.5, false),
    ("deep_ocean", true, 0.5, false),
    ("desert", false, 2.0, false),
    ("dripstone_caves", true, 0.8, false),
    ("end_barrens", false, 0.5, false),
    ("end_highlands", false, 0.5, false),
    ("end_midlands", false, 0.5, false),
    ("eroded_badlands", false, 2.0, false),
    ("flower_forest", true, 0.7, false),
    ("forest", true, 0.7, false),
    ("frozen_ocean", true, 0.0, false),
    ("frozen_peaks", true, -0.7, false),
    ("frozen_river", true, 0.0, false),
    ("grove", true, -0.2, false),
    ("ice_spikes", true, 0.0, false),
    ("jagged_peaks", true, -0.7, false),
    ("jungle", true, 0.95, true),
    ("lukewarm_ocean", true, 0.5, false),
    ("lush_caves", true, 0.5, false),
    ("mangrove_swamp", true, 0.8, false),
    ("meadow", true, 0.5, false),
    ("mushroom_fields", true, 0.9, false),
    ("nether_wastes", false, 2.0, false),
    ("ocean", true, 0.5, false),
    ("old_growth_birch_forest", true, 0.6, false),
    ("old_growth_pine_taiga", true, 0.3, false),
    ("old_growth_spruce_taiga", true, 0.25, false),
    ("pale_garden", true, 0.7, false),
    ("plains", true, 0.8, false),
    ("river", true, 0.5, false),
    ("savanna", false, 2.0, false),
    ("savanna_plateau", false, 2.0, false),
    ("small_end_islands", false, 0.5, false),
    ("snowy_beach", true, 0.05, false),
    ("snowy_plains", true, 0.0, false),
    ("snowy_slopes", true, -0.3, false),
    ("snowy_taiga", true, -0.5, false),
    ("soul_sand_valley", false, 2.0, false),
    ("sparse_jungle", true, 0.95, true),
    ("stony_peaks", true, 1.0, false),
    ("stony_shore", true, 0.2, false),
    ("sulfur_caves", true, 0.8, false),
    ("sunflower_plains", true, 0.8, false),
    ("swamp", true, 0.8, false),
    ("taiga", true, 0.25, false),
    ("the_end", false, 0.5, false),
    ("the_void", false, 0.5, false),
    ("warm_ocean", true, 0.5, false),
    ("warped_forest", false, 2.0, false),
    ("windswept_forest", true, 0.2, false),
    ("windswept_gravelly_hills", true, 0.2, false),
    ("windswept_hills", true, 0.2, false),
    ("windswept_savanna", false, 2.0, false),
    ("wooded_badlands", false, 2.0, false),
];

#[derive(Clone, Copy)]
struct BiomeInfo {
    precip: bool,
    temp: f32,
}

const NO_BIOME: BiomeInfo = BiomeInfo { precip: true, temp: 0.8 };

struct FishingLut {
    biomes: Vec<BiomeInfo>,
    particle_bubble: u32,
    particle_fishing: u32,
    particle_splash: u32,
    fishing_rod: u32,
}

fn lut() -> &'static FishingLut {
    static LUT: OnceLock<FishingLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let biome_reg = d.registries.synced("minecraft:worldgen/biome");
        let mut biomes = vec![NO_BIOME; biome_reg.entries.len().max(1)];
        for &(name, precip, temp, _is_jungle) in BIOMES {
            let full = format!("minecraft:{name}");
            if let Some(id) = biome_reg.id(&full) {
                if let Some(slot) = biomes.get_mut(id as usize) {
                    *slot = BiomeInfo { precip, temp };
                }
            }
        }
        let item = |name: &str| d.items.by_name(name).map_or(0, |i| i.id);
        let pid = |name: &str| d.registries.id("minecraft:particle_type", name).unwrap_or(0);
        FishingLut {
            biomes,
            particle_bubble: pid("minecraft:bubble"),
            particle_fishing: pid("minecraft:fishing"),
            particle_splash: pid("minecraft:splash"),
            fishing_rod: item("minecraft:fishing_rod"),
        }
    })
}

/// Vanilla `Level.isRainingAt`: rain falls as rain (not snow) at `(biome_id, y)` when sky is visible.
#[inline]
pub fn is_raining_at(global_rain: bool, biome_id: u8, y: i32, can_see_sky: bool) -> bool {
    if !global_rain || !can_see_sky {
        return false;
    }
    let b = lut().biomes.get(biome_id as usize).copied().unwrap_or(NO_BIOME);
    if !b.precip {
        return false;
    }
    let mut temp = b.temp;
    if y > 80 {
        temp -= (y - 80) as f32 * 0.05 / 40.0;
    }
    temp >= 0.15
}

/// Evaluates vanilla `minecraft:gameplay/fishing` loot table (`fish`, `junk`, `treasure`)
/// via the unified Vanilla 26.3 `components::loot_catalog` engine.
pub fn roll_fishing_loot(luck: i32, open_water: bool, biome_id: u8, seed: u64) -> Stack {
    let mut rng = seed ^ 0x5DEECE66D;
    if rng == 0 {
        rng = 1;
    }
    let biome_name = rine_data::get().registries.reg("minecraft:worldgen/biome").name(u32::from(biome_id));
    let rolled = crate::components::loot_catalog::roll_fishing(luck as f32, open_water, biome_name, None, &mut rng);
    rolled
        .into_iter()
        .next()
        .map(crate::game::loot::template_to_stack)
        .unwrap_or(Stack::EMPTY)
}

/// Collects live `ItemEntity` snapshots only when a non-bobbing `FishingBobber` needs them.
pub fn collect_bobber_item_snaps(list: &[crate::game::entity::Ent]) -> Vec<(i32, DimensionId, [f64; 3])> {
    let need = list.iter().any(|e| {
        !e.removed
            && matches!(
                e.kind,
                Kind::SpecialProj {
                    kind: crate::game::projectile::SpecialProjKind::FishingBobber(b),
                    ..
                } if b.state != crate::game::projectile::FishHookState::Bobbing
            )
    });
    if !need {
        return Vec::new();
    }
    list.iter()
        .filter_map(|e| (!e.removed && matches!(e.kind, Kind::Item { .. })).then_some((e.eid, e.dim, e.pos)))
        .collect()
}

/// Parallel-physics wrapper for `FishingHook` inside `entity::tick` (`super::super` only, no `Game`).
#[allow(clippy::too_many_arguments)]
pub fn step_bobber_ent(
    e: &mut crate::game::entity::Ent,
    owner_eid: i32,
    bob: &mut FishingBobberState,
    cache: &mut super::super::path_type::ChunkBlockCache<'_>,
    player_idx: &super::super::sense::PlayerIndex,
    spatial_grid: &super::super::spatial::MobSpatialGrid,
    item_snaps: &[(i32, DimensionId, [f64; 3])],
    global_raining: bool,
    tick_num: u64,
    move_fn: impl FnMut(&mut super::super::path_type::ChunkBlockCache<'_>, &mut [f64; 3], &mut [f64; 3], &mut bool) -> bool,
) -> FishingStepOut {
    let fishing_rod_item = lut().fishing_rod;
    struct CacheWorld<'a, 'w, F> {
        cache: &'a mut super::super::path_type::ChunkBlockCache<'w>,
        global_raining: bool,
        move_fn: F,
    }
    impl<'a, 'w, F> crate::game::projectile::FishingWorld for CacheWorld<'a, 'w, F>
    where
        F: FnMut(&mut super::super::path_type::ChunkBlockCache<'w>, &mut [f64; 3], &mut [f64; 3], &mut bool) -> bool,
    {
        #[inline]
        fn get_block(&mut self, x: i32, y: i32, z: i32) -> u16 {
            use super::super::path_type::BlockLookup as _;
            self.cache.get_block(x, y, z)
        }
        #[inline]
        fn water_height_at(&mut self, x: i32, y: i32, z: i32) -> f32 {
            super::super::fluid::water_height_at(self.cache, x, y, z)
        }
        #[inline]
        fn rain_and_sky_above(&mut self, x: i32, y: i32, z: i32) -> (bool, bool) {
            use super::super::path_type::BlockLookup as _;
            let sky = self.cache.can_see_sky(x, y, z);
            let rain = if self.global_raining && sky {
                is_raining_at(true, self.cache.biome_at(x, y, z), y, true)
            } else {
                false
            };
            (rain, sky)
        }
        #[inline]
        fn move_bobber(&mut self, pos: &mut [f64; 3], vel: &mut [f64; 3], on_ground: &mut bool) -> bool {
            (self.move_fn)(self.cache, pos, vel, on_ground)
        }
    }

    let owner = player_idx.by_eid(owner_eid).map(|ps| crate::game::projectile::FishingOwner {
        can_interact: !ps.dead && ps.gamemode != 3 && ps.dim == e.dim,
        holding_rod: fishing_rod_item != 0 && (ps.held_main == fishing_rod_item || ps.held_off == fishing_rod_item),
        pos: ps.pos,
    });
    let edim = e.dim;
    let mut fw = CacheWorld { cache, global_raining, move_fn };
    crate::game::projectile::step_fishing_bobber(
        e.age,
        e.uuid.as_u64_pair().1 ^ tick_num,
        &mut e.pos,
        &mut e.vel,
        &mut e.rot,
        &mut e.on_ground,
        &mut e.removed,
        owner_eid,
        bob,
        owner,
        &mut fw,
        |s, v, mt, skip| {
            let mut best: Option<(i32, f64)> = player_idx
                .raycast_player(edim, s, v, mt, skip, crate::game::projectile::ray_aabb_t)
                .and_then(|(ps, t)| player_idx.by_slot(ps).map(|p| (p.eid, t)));
            let cur_mt = best.map_or(mt, |(_, t)| t);
            if let Some((_, meid, t)) = spatial_grid.raycast_mob(edim, s, v, cur_mt, skip, crate::game::projectile::ray_aabb_t) {
                if best.is_none_or(|(_, bt)| t < bt) {
                    best = Some((meid, t));
                }
            }
            let cur_mt = best.map_or(mt, |(_, t)| t);
            for &(ieid, idim, ip) in item_snaps {
                if idim != edim || (skip != 0 && ieid == skip) {
                    continue;
                }
                let bb = [ip[0] - 0.425, ip[1] - 0.3, ip[2] - 0.425, ip[0] + 0.425, ip[1] + 0.55, ip[2] + 0.425];
                if let Some(t) = crate::game::projectile::ray_aabb_t(s, v, bb) {
                    if t <= cur_mt && best.is_none_or(|(_, bt)| t < bt) {
                        best = Some((ieid, t));
                    }
                }
            }
            best
        },
        |heid| {
            if let Some(ps) = player_idx.by_eid(heid) {
                if !ps.dead && ps.gamemode != 3 && ps.dim == edim {
                    return Some((ps.pos, 1.8));
                }
                return None;
            }
            if let Some(ms) = spatial_grid.by_eid(heid) {
                return Some((ms.pos, ms.h as f64));
            }
            item_snaps.iter().find(|&&(ieid, idim, _)| ieid == heid && idim == edim).map(|&(_, _, ip)| (ip, 0.25))
        },
    )
}

/// Applies one tick of `FishingHook` side-effects collected in parallel physics.
pub fn apply_fishing_tick<H: EffectHost>(h: &mut H, eid: i32, owner_eid: i32, step: FishingStepOut) {
    if step.clear_owner_bobber {
        if let Some(slot) = h.player_slot_of(owner_eid) {
            h.clear_player_fishing_bobber(slot, eid);
        }
    }
    if step.hooked_eid_changed.is_some() || step.biting_changed.is_some() {
        let mut m = out::Meta::new(eid);
        if let Some(he) = step.hooked_eid_changed {
            m = m.varint(8, if he == 0 { 0 } else { he + 1 });
        }
        if let Some(b) = step.biting_changed {
            m = m.boolean(9, b);
        }
        h.entities_mut().extra.push((eid, out::frame(m.finish())));

        if let Some(si) = h.entities().slot_of(eid) {
            if let Some(ent) = h.entities_mut().list.get_mut(si) {
                if let Kind::SpecialProj {
                    kind: crate::game::projectile::SpecialProjKind::FishingBobber(bob),
                    ..
                } = ent.kind
                {
                    ent.spawn_meta = if bob.hooked_eid == 0 && !bob.biting {
                        None
                    } else {
                        let mut sm = out::Meta::new(eid);
                        if bob.hooked_eid != 0 {
                            sm = sm.varint(8, bob.hooked_eid + 1);
                        }
                        if bob.biting {
                            sm = sm.boolean(9, true);
                        }
                        Some(out::frame(sm.finish()))
                    };
                }
            }
        }
    }
    if let Some(pitch) = step.splash_sound_pitch {
        if let Some((bdim, bpos)) = h.entities().get(eid).map(|e| (e.dim, e.pos)) {
            h.sound_near_dim(bdim, "minecraft:entity.fishing_bobber.splash", 6, bpos, 0.25, pitch);
        }
    }
    if step.particle_count > 0 {
        let l = lut();
        for p in &step.particles[..step.particle_count as usize] {
            let pid = match p.kind {
                0 => l.particle_bubble,
                1 => l.particle_fishing,
                _ => l.particle_splash,
            };
            if pid != 0 {
                h.entities_mut().extra.push((
                    eid,
                    out::frame(out::level_particles(pid, false, p.pos, p.delta, p.speed, p.count)),
                ));
            }
        }
    }
}

/// Vanilla `FishingHook.retrieve`: pulls hooked entity or awards caught fish/loot/XP, returns rod durability wear.
#[allow(clippy::too_many_arguments)]
pub fn retrieve_bobber<H: EffectHost>(
    h: &mut H,
    owner_slot: usize,
    owner_pos: [f64; 3],
    owner_dim: DimensionId,
    owner_luck: f64,
    bobber_eid: i32,
    biome_id: u8,
    seed: u64,
) -> (i32, Option<Stack>, Option<u16>) {
    let Some((bpos, bdim, on_ground, bob)) = h.entities().get(bobber_eid).and_then(|e| {
        if e.removed {
            return None;
        }
        if let Kind::SpecialProj {
            kind: crate::game::projectile::SpecialProjKind::FishingBobber(b),
            ..
        } = e.kind
        {
            Some((e.pos, e.dim, e.on_ground, b))
        } else {
            None
        }
    }) else {
        return (0, None, None);
    };

    if owner_dim != bdim {
        if let Some(si) = h.entities().slot_of(bobber_eid) {
            h.entities_mut().list[si].removed = true;
        }
        h.clear_player_fishing_bobber(owner_slot, bobber_eid);
        return (0, None, None);
    }

    let mut dmg = 0i32;
    let mut caught_item: Option<Stack> = None;
    let mut hooked_entity_ty: Option<u16> = None;
    if bob.hooked_eid != 0 {
        let delta = [
            (owner_pos[0] - bpos[0]) * 0.1,
            (owner_pos[1] - bpos[1]) * 0.1,
            (owner_pos[2] - bpos[2]) * 0.1,
        ];
        if let Some(pslot) = h.player_slot_of(bob.hooked_eid) {
            h.knock_player(pslot, delta);
            hooked_entity_ty = rine_data::get().entities.id("player").map(|v| v as u16);
            dmg = 5;
        } else if let Some(si) = h.entities().slot_of(bob.hooked_eid) {
            let mut is_item = false;
            let mut new_vel = [0.0; 3];
            if let Some(target) = h.entities_mut().list.get_mut(si) {
                if !target.removed {
                    is_item = matches!(target.kind, Kind::Item { .. });
                    hooked_entity_ty = Some(target.ty);
                    target.vel[0] += delta[0];
                    target.vel[1] += delta[1];
                    target.vel[2] += delta[2];
                    new_vel = target.vel;
                }
            }
            h.entities_mut().extra.push((
                bob.hooked_eid,
                out::frame(out::entity_motion(bob.hooked_eid, new_vel[0], new_vel[1], new_vel[2])),
            ));
            dmg = if is_item { 3 } else { 5 };
        }
        h.broadcast_entity_event_trackers(bobber_eid, EVENT_FISHING_REEL_IN);
    } else if bob.nibble > 0 {
        let total_luck = bob.luck as i32 + owner_luck.floor() as i32;
        let stack = roll_fishing_loot(total_luck, bob.open_water, biome_id, seed);
        if !stack.is_empty() {
            caught_item = Some(stack.clone());
            let xa = owner_pos[0] - bpos[0];
            let ya = owner_pos[1] - bpos[1];
            let za = owner_pos[2] - bpos[2];
            let vel = [
                xa * 0.1,
                ya * 0.1 + (xa * xa + ya * ya + za * za).sqrt().sqrt() * 0.08,
                za * 0.1,
            ];
            h.spawn_item_in(bdim, bpos, vel, stack, 10);
            let xp = 1 + ((seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) % 6) as i32;
            h.spawn_xp_in(bdim, [owner_pos[0], owner_pos[1] + 0.5, owner_pos[2] + 0.5], xp, seed ^ 0xA5A5_5A5A);
        }
        dmg = 1;
    }

    if on_ground {
        dmg = 2;
    }

    if let Some(si) = h.entities().slot_of(bobber_eid) {
        h.entities_mut().list[si].removed = true;
    }
    h.clear_player_fishing_bobber(owner_slot, bobber_eid);
    (dmg, caught_item, hooked_entity_ty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::projectile::{
        calculate_open_water, reset_time_until_lured, step_fishing_bobber, FishHookState, FishingOwner,
    };

    #[test]
    fn open_water_requires_5x5_source_water_and_air_or_lily_pad_above() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let water = b.default_state("water");
        let stone = b.default_state("stone");
        let lily = b.default_state("lily_pad");

        // 5x5 water at y=63 and y=64, air at y=65 and y=66 -> open water at y=64
        let open = calculate_open_water(0, 64, 0, |_, y, _| match y {
            63 | 64 => water,
            _ => 0,
        });
        assert!(open);

        // Lily pad on surface layer (y=65) still counts as ABOVE_WATER
        let with_lily = calculate_open_water(0, 64, 0, |x, y, z| match y {
            63 | 64 => water,
            65 if x == 0 && z == 0 => lily,
            _ => 0,
        });
        assert!(with_lily);

        // Any solid block within 5x5 on y=63 or y=65 invalidates open water
        let blocked = calculate_open_water(0, 64, 0, |x, y, z| {
            if x == 2 && y == 63 && z == 2 {
                stone
            } else if y == 63 || y == 64 {
                water
            } else {
                0
            }
        });
        assert!(!blocked);
    }

    #[test]
    fn lure_enchant_reduces_wait_time_and_bite_emits_metadata_and_particles() {
        rine_data::init();
        let water = rine_data::get().blocks.default_state("water");

        let mut no_lure = FishingBobberState::new(0, 0, 42);
        reset_time_until_lured(&mut no_lure);
        let mut lure_3 = FishingBobberState::new(0, 300, 42);
        reset_time_until_lured(&mut lure_3);
        assert!(no_lure.time_until_lured >= 100);
        assert!(lure_3.time_until_lured < no_lure.time_until_lured);

        // Bobber floating in water progresses from Flying -> Bobbing -> Lured -> Hooked -> Biting
        let mut pos = [0.5, 64.8, 0.5];
        let mut vel = [0.0, -0.05, 0.0];
        let mut rot = [0.0; 2];
        let mut on_ground = false;
        let mut removed = false;
        let mut bob = FishingBobberState::new(0, 300, 12345);
        let owner = Some(FishingOwner { can_interact: true, holding_rod: true, pos: [2.0, 65.0, 0.5] });

        struct PoolWorld(u16);
        impl crate::game::projectile::FishingWorld for PoolWorld {
            fn get_block(&mut self, _: i32, y: i32, _: i32) -> u16 { if y <= 64 { self.0 } else { 0 } }
            fn water_height_at(&mut self, _: i32, y: i32, _: i32) -> f32 { if y <= 64 { 8.0 / 9.0 } else { 0.0 } }
            fn rain_and_sky_above(&mut self, _: i32, _: i32, _: i32) -> (bool, bool) { (false, true) }
            fn move_bobber(&mut self, p: &mut [f64; 3], v: &mut [f64; 3], og: &mut bool) -> bool {
                p[0] += v[0];
                p[1] += v[1];
                p[2] += v[2];
                *og = false;
                false
            }
        }
        let mut pw = PoolWorld(water);

        let mut saw_bite_start = false;
        let mut saw_bite_end = false;
        for tick in 0..800u64 {
            let out = step_fishing_bobber(
                tick as i32,
                tick,
                &mut pos,
                &mut vel,
                &mut rot,
                &mut on_ground,
                &mut removed,
                1,
                &mut bob,
                owner,
                &mut pw,
                |_, _, _, _| None,
                |_| None,
            );
            assert!(!removed);
            if out.biting_changed == Some(true) {
                saw_bite_start = true;
                assert!(bob.nibble >= 20 && bob.nibble <= 40);
                assert!(out.splash_sound_pitch.is_some());
                assert_eq!(out.particle_count, 2);
            }
            if out.biting_changed == Some(false) {
                saw_bite_end = true;
                break;
            }
        }
        assert_eq!(bob.state, FishHookState::Bobbing);
        assert!(saw_bite_start, "bobber in water must eventually bite");
        assert!(saw_bite_end, "bobber must clear DATA_BITING after nibble expires");
    }

    #[test]
    fn fishing_loot_tables_and_luck_treasure_gating() {
        rine_data::init();
        let d = rine_data::get();
        let item = |name: &str| d.items.by_name(name).map_or(0, |i| i.id);
        let name_tag = item("minecraft:name_tag");
        let saddle = item("minecraft:saddle");
        let nautilus_shell = item("minecraft:nautilus_shell");
        let enchanted_book = item("minecraft:enchanted_book");
        let bow = item("minecraft:bow");
        let fishing_rod = item("minecraft:fishing_rod");
        let bamboo_id = item("minecraft:bamboo");
        let mut open_treasures = 0usize;
        let mut closed_treasures = 0usize;
        let mut saw_enchanted_treasure = false;
        let mut saw_bamboo_jungle = false;
        let mut saw_bamboo_plains = false;

        let plains_id = d.registries.synced("minecraft:worldgen/biome").id("minecraft:plains").unwrap_or(0) as u8;
        let jungle_id = d.registries.synced("minecraft:worldgen/biome").id("minecraft:jungle").unwrap_or(0) as u8;

        for seed in 1..=600u64 {
            let st_open = roll_fishing_loot(3, true, plains_id, seed);
            assert!(!st_open.is_empty());
            if st_open.item == name_tag
                || st_open.item == saddle
                || st_open.item == nautilus_shell
                || st_open.item == enchanted_book
                || st_open.item == bow
                || st_open.item == fishing_rod
            {
                if st_open.item == enchanted_book {
                    assert!(st_open.component_nbt(crate::components::ids().stored_enchantments).is_some());
                    saw_enchanted_treasure = true;
                }
                if st_open.item == bow {
                    assert!(st_open.component_nbt(crate::components::ids().enchantments).is_some());
                    saw_enchanted_treasure = true;
                }
                if st_open.item != fishing_rod || st_open.component_nbt(crate::components::ids().enchantments).is_some() {
                    open_treasures += 1;
                }
            }
            if st_open.item == bamboo_id {
                saw_bamboo_plains = true;
            }

            let st_closed = roll_fishing_loot(3, false, jungle_id, seed);
            if st_closed.item == name_tag
                || st_closed.item == saddle
                || st_closed.item == nautilus_shell
                || st_closed.item == enchanted_book
                || st_closed.item == bow
            {
                closed_treasures += 1;
            }
            if st_closed.item == bamboo_id {
                saw_bamboo_jungle = true;
            }
        }
        assert!(open_treasures > 15, "luck 3 + open_water must roll treasures");
        assert_eq!(closed_treasures, 0, "closed water must never roll treasures");
        assert!(saw_enchanted_treasure, "treasure bows/books must carry enchantments");
        assert!(!saw_bamboo_plains, "bamboo junk must not drop in plains");
        assert!(saw_bamboo_jungle, "bamboo junk must drop in jungle");
    }
}
