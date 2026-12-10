//! Unified world-level entity event manager bundling:
//! - `PoiManager` (village beds, job sites, bells, beehives, portals)
//! - `VibrationDispatcher` (Warden & Allay `VibrationSystem`)
//! - Custom spawners (`PhantomSpawner`, `PatrolSpawner`, `WanderingTraderSpawner`, `CatSpawner`)
//! - `RaidsManager` (village raids, waves, bossbars, `Hero of the Village`)
//!
//! Exposed as a single encapsulated `WorldEventsState` field on `Game` to keep hub
//! wiring narrow and `deslop-please`-clean.

pub mod raids;
pub mod runtime;
pub mod spawners;

#[allow(unused_imports)]
pub use raids::{
    num_groups_for_difficulty, LiveRaiderInfo, Raid, RaidPlayerInfo, RaidSpawnEntry, RaidStatus, RaidTickEffects,
    RaiderType, RaidsManager, BELL_GLOWING_TICKS, HERO_OF_THE_VILLAGE_DURATION, RAID_OMEN_DURATION,
};
pub use spawners::{
    can_despawn_far_away, ominous_banner_stack, ominous_bottle_stack, CatSpawner, CustomSpawnCmd, CustomSpawnerView,
    PatrolSpawner, PhantomSpawner, SpawnerPlayer, WanderingTraderSpawner,
};

use super::super::behaviors::brain::{DeliveredVibration, GameEvent, GameEventContext, PoiManager, VibrationDispatcher, VibrationListenerKind};
use rine_protocol::BlockPos;
use rine_world::{Chunk, DimensionId};

/// Encapsulated per-server container for world-level entity systems.
pub struct WorldEventsState {
    poi: PoiManager,
    vibrations: VibrationDispatcher,
    phantom_spawner: PhantomSpawner,
    patrol_spawner: PatrolSpawner,
    trader_spawner: WanderingTraderSpawner,
    cat_spawner: CatSpawner,
    raids: RaidsManager,
    delivered_scratch: Vec<DeliveredVibration>,
    spawn_scratch: Vec<CustomSpawnCmd>,
    rng: u64,
}

impl Default for WorldEventsState {
    fn default() -> Self {
        Self::new(0x517C_C1B7_2722_0A95)
    }
}

impl WorldEventsState {
    pub fn new(seed: u64) -> Self {
        Self {
            poi: PoiManager::new(),
            vibrations: VibrationDispatcher::new(),
            phantom_spawner: PhantomSpawner::new(),
            patrol_spawner: PatrolSpawner::new(),
            trader_spawner: WanderingTraderSpawner::new(),
            cat_spawner: CatSpawner::new(),
            raids: RaidsManager::new(),
            delivered_scratch: Vec::new(),
            spawn_scratch: Vec::new(),
            rng: seed | 1,
        }
    }

    #[inline]
    pub fn poi(&self) -> &PoiManager {
        &self.poi
    }

    #[inline]
    pub fn poi_mut(&mut self) -> &mut PoiManager {
        &mut self.poi
    }

    #[inline]
    pub fn vibrations(&self) -> &VibrationDispatcher {
        &self.vibrations
    }

    #[inline]
    pub fn vibrations_mut(&mut self) -> &mut VibrationDispatcher {
        &mut self.vibrations
    }

    #[inline]
    pub fn raids(&self) -> &RaidsManager {
        &self.raids
    }

    #[inline]
    pub fn raids_mut(&mut self) -> &mut RaidsManager {
        &mut self.raids
    }

    #[inline]
    pub fn on_block_changed(&mut self, dim: DimensionId, pos: BlockPos, new_state: u16) {
        self.poi.on_block_changed(dim, pos, new_state);
    }

    #[inline]
    pub fn on_chunk_loaded(&mut self, dim: DimensionId, chunk: &Chunk) {
        self.poi.scan_chunk(dim, chunk);
    }

    #[inline]
    pub fn has_vibration_listeners(&self) -> bool {
        self.vibrations.listener_count() > 0
    }

    #[inline]
    pub fn register_vibration_listener(&mut self, eid: i32, dim: DimensionId, pos: [f64; 3], kind: VibrationListenerKind) {
        self.vibrations.upsert_entity(eid, dim, pos, kind);
    }

    #[inline]
    pub fn unregister_vibration_listener(&mut self, eid: i32) {
        self.vibrations.remove_entity(eid);
    }

    #[inline]
    pub fn emit_game_event<F>(
        &mut self,
        game_time: i64,
        dim: DimensionId,
        pos: [f64; 3],
        event: GameEvent,
        ctx: GameEventContext,
        get_block: F,
    ) -> usize
    where
        F: FnMut(i32, i32, i32) -> u16,
    {
        self.vibrations.emit_event(game_time, dim, pos, event, ctx, get_block)
    }

    /// Ticks vibration deliveries and returns the slice of arrived vibrations (reusing scratch buffer).
    pub fn tick_vibrations(&mut self, game_time: i64) -> &[DeliveredVibration] {
        self.delivered_scratch.clear();
        self.vibrations.tick_all(game_time, &mut self.delivered_scratch);
        &self.delivered_scratch
    }

    /// Ticks all 4 Overworld custom spawners and returns emitted spawn commands (reusing scratch buffer).
    pub fn tick_custom_spawners<V: CustomSpawnerView>(&mut self, view: &V, spawn_enemies: bool) -> &[CustomSpawnCmd] {
        self.spawn_scratch.clear();
        self.phantom_spawner
            .tick(view, spawn_enemies, &mut self.rng, &mut self.spawn_scratch);
        self.patrol_spawner
            .tick(view, &self.poi, spawn_enemies, &mut self.rng, &mut self.spawn_scratch);
        self.trader_spawner
            .tick(view, &self.poi, &mut self.rng, &mut self.spawn_scratch);
        self.cat_spawner
            .tick(view, &self.poi, &mut self.rng, &mut self.spawn_scratch);
        &self.spawn_scratch
    }

    pub fn check_bad_omen_trigger(&mut self, dim: DimensionId, player: &RaidPlayerInfo, difficulty: u8, raids_disabled: bool) -> Option<(i32, i32)> {
        self.raids.check_bad_omen_trigger(dim, player, difficulty, raids_disabled, &self.poi)
    }

    pub fn create_or_extend_raid(
        &mut self,
        dim: DimensionId,
        player_uuid: uuid::Uuid,
        fallback_pos: BlockPos,
        raid_omen_amp: i32,
        difficulty: u8,
        raids_disabled: bool,
    ) -> Option<i32> {
        self.raids.create_or_extend_raid(dim, player_uuid, fallback_pos, raid_omen_amp, difficulty, raids_disabled, &self.poi, &mut self.rng)
    }

    #[inline]
    pub fn is_village(&self, dim: DimensionId, pos: BlockPos) -> bool {
        self.poi.is_village(dim, pos)
    }

    #[inline]
    pub fn has_active_raids(&self) -> bool {
        self.raids.active_count() > 0
    }

    #[inline]
    pub fn register_raid_member(&mut self, raid_id: i32, eid: i32, wave: i32, hp: f32, is_leader: bool) {
        if let Some(raid) = self.raids.raid_mut(raid_id) {
            raid.register_raider(eid, wave, hp, is_leader);
        }
    }

    pub fn tick_raids<F>(
        &mut self,
        dim: DimensionId,
        difficulty: u8,
        raids_disabled: bool,
        players: &[RaidPlayerInfo],
        live_raiders: &ahash::AHashMap<i32, LiveRaiderInfo>,
        find_surface_y: F,
        out: &mut RaidTickEffects,
    ) where
        F: FnMut(i32, i32) -> i32,
    {
        self.raids.tick(dim, difficulty, raids_disabled, &self.poi, players, live_raiders, find_surface_y, &mut self.rng, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::behaviors::brain::PoiType;
    use super::super::equip;
    use crate::stack::Stack;
    use ahash::AHashMap;
    use uuid::Uuid;

    struct MockView {
        rules: AHashMap<&'static str, bool>,
        difficulty: u8,
        day_time: i64,
        sky_darken: u8,
        swamp_hut: bool,
        players: Vec<SpawnerPlayer>,
    }

    impl CustomSpawnerView for MockView {
        fn rule_bool(&self, name: &str) -> bool {
            self.rules.get(name).copied().unwrap_or(true)
        }
        fn difficulty(&self) -> u8 { self.difficulty }
        fn day_time(&self) -> i64 { self.day_time }
        fn sky_darken(&self) -> u8 { self.sky_darken }
        fn sea_level(&self) -> i32 { 63 }
        fn can_see_sky(&self, _pos: BlockPos) -> bool { true }
        fn height_motion_blocking_no_leaves(&self, _x: i32, _z: i32) -> i32 { 64 }
        fn has_chunks_around(&self, _x: i32, _z: i32, _r: i32) -> bool { true }
        fn is_valid_empty_spawn_block(&self, _pos: BlockPos) -> bool { true }
        fn is_solid_ground_spawn(&self, _pos: BlockPos) -> bool { true }
        fn is_mushroom_or_no_patrol_biome(&self, _pos: BlockPos) -> bool { false }
        fn is_without_wandering_trader_biome(&self, _pos: BlockPos) -> bool { false }
        fn is_in_swamp_hut(&self, _pos: BlockPos) -> bool { self.swamp_hut }
        fn count_cats_in_box(&self, _center: BlockPos, _h: f64, _v: f64) -> usize { 0 }
        fn effective_difficulty_at(&self, _pos: BlockPos) -> f32 { 2.5 }
        fn players(&self) -> &[SpawnerPlayer] { &self.players }
    }

    #[test]
    fn phantom_patrol_trader_and_cat_spawners_match_vanilla_rules() {
        rine_data::init();
        let p = SpawnerPlayer {
            eid: 1,
            uuid: Uuid::from_u128(10),
            pos: [0.5, 70.0, 0.5],
            is_spectator: false,
            is_creative: false,
            time_since_rest: 120_000,
        };

        // 1. PhantomSpawner: spawns at night with insomnia >= 72000; blocked when spawn_phantoms=false
        let mut view = MockView {
            rules: AHashMap::from([("spawn_phantoms", false)]),
            difficulty: 2,
            day_time: 18_000,
            sky_darken: 11,
            swamp_hut: false,
            players: vec![p],
        };
        let mut ps = PhantomSpawner::new();
        let mut rng = 7u64;
        let mut out = Vec::new();
        ps.set_next_tick(1);
        ps.tick(&view, true, &mut rng, &mut out);
        assert!(out.is_empty(), "spawn_phantoms=false must suppress phantoms");

        view.rules.insert("spawn_phantoms", true);
        for _ in 0..20 {
            ps.set_next_tick(1);
            ps.tick(&view, true, &mut rng, &mut out);
            if !out.is_empty() {
                break;
            }
        }
        assert!(out.iter().any(|c| c.entity_name == "phantom"), "phantoms must spawn with insomnia");

        // 2. PatrolSpawner: spawns after day 5 with patrol leader
        view.day_time = 6 * 24_000 + 6000;
        view.sky_darken = 0;
        let poi = PoiManager::new();
        let mut pat = PatrolSpawner::new();
        out.clear();
        for _ in 0..40 {
            pat.set_next_tick(1);
            pat.tick(&view, &poi, true, &mut rng, &mut out);
            if !out.is_empty() {
                break;
            }
        }
        assert!(out.iter().any(|c| c.entity_name == "pillager" && c.patrol_leader), "patrol must have leader");
        assert!(!ominous_banner_stack().is_empty());
        assert!(!ominous_bottle_stack(3).is_empty());

        // 3. WanderingTraderSpawner: spawns trader + 2 leashed trader_llamas
        let mut wts = WanderingTraderSpawner::new();
        out.clear();
        for _ in 0..50 {
            wts.configure(1, 1200, 75);
            wts.tick(&view, &poi, &mut rng, &mut out);
            if !out.is_empty() {
                break;
            }
        }
        assert!(out.iter().any(|c| c.entity_name == "wandering_trader" && c.despawn_delay == Some(48_000)));
        assert_eq!(out.iter().filter(|c| c.entity_name == "trader_llama" && c.leash_to_prev_trader).count(), 2);

        // 4. CatSpawner: village (>= 5 occupied beds) and swamp hut (persistent black cat)
        let mut village_poi = PoiManager::new();
        for i in 0..5 {
            let bp = BlockPos::new(i * 2, 64, 0);
            village_poi.add(DimensionId::Overworld, bp, PoiType::Home);
            assert!(village_poi.take(DimensionId::Overworld, bp, |_| true));
        }
        let mut cs = CatSpawner::new();
        out.clear();
        cs.set_next_tick(1);
        cs.tick(&view, &village_poi, &mut rng, &mut out);
        assert!(out.iter().any(|c| c.entity_name == "cat" && !c.force_cat_black));

        view.swamp_hut = true;
        out.clear();
        cs.set_next_tick(1);
        cs.tick(&view, &PoiManager::new(), &mut rng, &mut out);
        assert!(out.iter().any(|c| c.entity_name == "cat" && c.force_cat_black && c.persistence_required));
    }

    #[test]
    fn raid_lifecycle_bad_omen_waves_bossbar_bell_victory_and_nbt() {
        rine_data::init();
        let mut poi = PoiManager::new();
        let center = BlockPos::new(0, 64, 0);
        poi.add(DimensionId::Overworld, center, PoiType::Home);
        poi.take(DimensionId::Overworld, center, |_| true);

        let hero = Uuid::from_u128(99);
        let p_info = RaidPlayerInfo {
            uuid: hero,
            pos: center,
            alive: true,
            spectator: false,
            bad_omen_amp: Some(0),
            raid_omen: None,
        };
        let mut mgr = RaidsManager::new();
        let mut rng = 55u64;

        // Bad Omen -> Raid Omen trigger in village
        assert_eq!(
            mgr.check_bad_omen_trigger(DimensionId::Overworld, &p_info, 1, false, &poi),
            Some((RAID_OMEN_DURATION, 0))
        );
        // Raid Omen expires -> creates raid on Easy (3 waves, raid_omen_level=1 -> no bonus wave)
        let raid_id = mgr
            .create_or_extend_raid(DimensionId::Overworld, hero, center, 0, 1, false, &poi, &mut rng)
            .expect("raid created");
        assert_eq!(mgr.raid(raid_id).unwrap().num_groups(), 3);
        assert_eq!(mgr.raid(raid_id).unwrap().raid_omen_level(), 1);

        let mut live_raiders: AHashMap<i32, LiveRaiderInfo> = AHashMap::new();
        let mut next_eid = 1000;
        let mut saw_bossbar = false;
        let mut hero_awarded = false;

        // Drive 3 waves + victory
        for _tick in 0..1200 {
            let mut eff = RaidTickEffects::default();
            mgr.tick(
                DimensionId::Overworld,
                1,
                false,
                &poi,
                &[p_info],
                &live_raiders,
                |_, _| 64,
                &mut rng,
                &mut eff,
            );
            if !eff.bossbar_packets.is_empty() {
                saw_bossbar = true;
            }
            for sp in eff.spawns {
                let eid = next_eid;
                next_eid += 1;
                if let Some(r) = mgr.raid_mut(sp.raid_id) {
                    r.register_raider(eid, sp.wave, 24.0, sp.is_leader);
                }
                live_raiders.insert(
                    eid,
                    LiveRaiderInfo {
                        eid,
                        health: 24.0,
                        pos: BlockPos::new(10, 64, 0),
                        alive: true,
                    },
                );
            }
            // Test bell highlight while wave 1 is alive
            if !live_raiders.is_empty() {
                let glow = mgr.raiders_near_bell(DimensionId::Overworld, center, &live_raiders);
                assert!(!glow.is_empty(), "bell must highlight raiders within 48 blocks");
                // Player kills all raiders in wave
                if let Some(r) = mgr.raid_mut(raid_id) {
                    r.add_hero(hero);
                }
                live_raiders.clear();
            }
            if eff.hero_awards.iter().any(|&(u, dur, amp)| u == hero && dur == HERO_OF_THE_VILLAGE_DURATION && amp == 0) {
                hero_awarded = true;
                break;
            }
        }
        assert!(saw_bossbar, "raid must emit bossbar packets");
        assert!(hero_awarded, "raid victory must grant Hero of the Village");

        // NBT roundtrip
        let raid = mgr.raid(raid_id).unwrap();
        let tag = raid.save_nbt();
        let loaded = Raid::load_nbt(DimensionId::Overworld, &tag, &mut rng).expect("load raid nbt");
        assert_eq!(loaded.id(), raid.id());
        assert_eq!(loaded.status(), RaidStatus::Victory);
        assert_eq!(loaded.groups_spawned(), 3);
    }

    #[test]
    fn despawn_filter_and_mob_equipment_pickup_upgrade() {
        rine_data::init();
        let d = rine_data::get();
        let wither_ty = d.entities.id("wither").unwrap() as u16;
        let shulker_ty = d.entities.id("shulker").unwrap() as u16;
        let cod_ty = d.entities.id("cod").unwrap() as u16;
        let zombie_ty = d.entities.id("zombie").unwrap() as u16;

        assert!(!can_despawn_far_away(wither_ty, false, false, false, false));
        assert!(!can_despawn_far_away(shulker_ty, false, false, false, false));
        assert!(!can_despawn_far_away(cod_ty, false, false, true, false), "from_bucket fish must not despawn");
        assert!(can_despawn_far_away(zombie_ty, false, false, false, false));
        assert!(!can_despawn_far_away(zombie_ty, false, false, false, true), "leashed/passenger zombie must not despawn");

        // CanPickUpLoot upgrade: stone sword -> diamond sword, drop chance -> 2.0, carved pumpkin -> head
        let stone_sword = Stack::new(d.items.by_name("stone_sword").unwrap().id, 1);
        let diamond_sword = Stack::new(d.items.by_name("diamond_sword").unwrap().id, 1);
        let pumpkin = Stack::new(d.items.by_name("carved_pumpkin").unwrap().id, 1);
        let mut eq = equip::MobEquip { can_pick_up_loot: true, ..Default::default() };
        eq.set_slot(equip::SLOT_MAINHAND, stone_sword);
        eq.set_drop_chance(equip::SLOT_MAINHAND, 1.0);
        let mut rng = 77u64;
        let old = equip::try_equip_ground_item_for_mob(&mut eq, zombie_ty, &diamond_sword, &mut rng).expect("upgrade to diamond sword");
        assert_eq!(eq.slots[equip::SLOT_MAINHAND].item, diamond_sword.item);
        assert!((eq.drop_chances[equip::SLOT_MAINHAND] - equip::PRESERVED_DROP_CHANCE).abs() < 1e-6);
        assert!(!old.is_empty());

        assert!(equip::try_equip_ground_item_for_mob(&mut eq, zombie_ty, &pumpkin, &mut rng).is_some());
        assert_eq!(eq.slots[equip::SLOT_HEAD].item, pumpkin.item);
    }
}
