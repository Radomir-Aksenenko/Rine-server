//! Cohesive mob lifecycle & combat-outcome systems (drops, effects, equipment,
//! `finalizeSpawn` variants/riders, and player interactions/breeding).


pub mod drops;
pub mod effects;
pub(crate) mod effects_extra;
pub mod equip;
pub mod finalize;
pub mod fishing;
pub mod interact_mob;
pub(crate) mod potion_fx;
pub mod riding;
pub mod trading;
pub mod wither;
pub mod world_events;

use crate::game::entity::Entities;
use crate::stack::Stack;
use rine_protocol::BlockPos;
use uuid::Uuid;

/// Static zero-cost host interface implemented by `Game` in `entity.rs`.
pub trait EffectHost {
    fn entities(&self) -> &Entities;
    fn entities_mut(&mut self) -> &mut Entities;
    fn alloc_eid(&mut self) -> i32;
    fn tick_now(&self) -> u64;
    fn difficulty(&self) -> u8;
    fn rule_bool(&self, name: &str) -> bool;
    fn rule_int(&self, name: &str) -> i32;
    fn is_invulnerable(&self, eid: i32) -> bool;
    fn register_meta(&mut self, eid: i32);
    fn world_block(&self, x: i32, y: i32, z: i32) -> u16;
    fn set_block(&mut self, pos: BlockPos, st: u16);
    fn send_level_event_chunk(&mut self, ev: i32, pos: BlockPos, data: i32);
    fn sound_near(&mut self, sound: &str, cat: i32, pos: [f64; 3], vol: f32, pitch: f32);
    fn broadcast_entity_damage(&mut self, eid: i32, cause: &str, attacker_eid: Option<i32>);
    fn player_slot_of(&self, eid: i32) -> Option<usize>;
    fn player_count(&self) -> usize;
    fn player_pos_if_vulnerable(&self, slot: usize) -> Option<[f64; 3]>;
    fn player_pose_if_alive(&self, slot: usize) -> Option<([f64; 3], f32, f32)>;
    fn player_info_for_potion(&self, slot: usize) -> Option<(i32, [f64; 3], bool)>;
    fn player_uuid(&self, slot: usize) -> Option<Uuid>;
    fn extinguish_player(&mut self, slot: usize);
    fn heal_player(&mut self, slot: usize, amt: f32);
    fn feed_player(&mut self, slot: usize, nutrition: i32, sat_mod: f32);
    fn apply_effect_player(&mut self, slot: usize, effect_id: &'static str, dur: i32, amp: i32, ambient: bool, visible: bool, show_icon: bool);
    fn teleport_player(&mut self, slot: usize, pos: [f64; 3], yaw: f32, pitch: f32);
    fn damage_player(&mut self, slot: usize, dmg: f32, cause: &'static str);
    fn damage_player_from_mob(&mut self, slot: usize, dmg: f32, mob_eid: i32, mob_pos: [f64; 3]) -> bool;
    fn damage_player_from_indirect_magic(&mut self, slot: usize, dmg: f32, mob_eid: i32, mob_pos: [f64; 3]) -> bool;
    fn damage_player_from_proj(&mut self, slot: usize, dmg: f32, owner_eid: i32, pos: [f64; 3]) -> bool;
    fn damage_player_from_proj_ex(&mut self, slot: usize, dmg: f32, cause: &'static str, shooter_eid: i32, direct_eid: i32, pos: [f64; 3]) -> bool;
    fn damage_player_from_sonic_boom(&mut self, slot: usize, dmg: f32, warden_eid: i32, warden_pos: [f64; 3]) -> bool;
    fn on_wind_charge_player_knock(&mut self, slot: usize, impact_pos: [f64; 3]);
    fn apply_elder_guardian_effect(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], silent: bool);
    fn damage_player_from_thorns(&mut self, slot: usize, dmg: f32, source_eid: i32, source_pos: [f64; 3]);
    fn trigger_player_thorns(&mut self, victim_slot: usize, attacker_eid: i32);
    fn ignite_player_from_attack(&mut self, slot: usize, fire_aspect_lvl: u8);
    fn spawn_mob_at(&mut self, ty: u16, pos: [f64; 3]) -> i32;
    fn spawn_item_at(&mut self, pos: [f64; 3], vel: [f64; 3], stack: Stack, pickup_delay: i32);
    fn spawn_xp_at(&mut self, pos: [f64; 3], amount: i32, seed: u64);
    fn hurt_mob_idx(&mut self, midx: usize, dmg: f32, cause: &'static str, owner_eid: i32, from_pos: Option<[f64; 3]>) -> bool;
    fn hurt_mob_eid(&mut self, eid: i32, dmg: f32, cause: &'static str, attacker_eid: Option<i32>, from_pos: Option<[f64; 3]>);
    fn process_blasts(&mut self, blasts: Vec<[f64; 3]>);
    fn process_mob_blasts(&mut self, blasts: Vec<[f64; 3]>);
    fn process_mob_blasts_power(&mut self, blasts: Vec<[f64; 3]>, power: f32, wither_dangerous: bool);
    fn send_level_event_global(&mut self, ev: i32, pos: BlockPos, data: i32);
    fn boost_player_elytra(&mut self, slot: usize);
    fn knock_player(&mut self, slot: usize, dv: [f64; 3]);
    fn apply_splash_effect_player(&mut self, slot: usize, effect_code: u8, mult: f32);
    fn send_entity_event_to_player(&mut self, slot: usize, eid: i32, ev: i8);
    fn clear_player_fishing_bobber(&mut self, slot: usize, bobber_eid: i32);
    fn spawn_item_in(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], vel: [f64; 3], stack: Stack, pickup_delay: i32);
    fn spawn_xp_in(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], amount: i32, seed: u64);
    fn broadcast_entity_event_trackers(&mut self, eid: i32, ev: i8);
    fn sound_near_dim(&mut self, dim: rine_world::DimensionId, sound: &str, cat: i32, pos: [f64; 3], vol: f32, pitch: f32);
    fn custom_name_nbt(&self, eid: i32) -> Option<rine_protocol::nbt::Tag>;
    fn notify_comparators(&mut self, dim: rine_world::DimensionId, pos: BlockPos);
    fn day_time(&self) -> i64;
    fn world_block_in(&self, dim: rine_world::DimensionId, x: i32, y: i32, z: i32) -> u16;
    fn set_block_in(&mut self, dim: rine_world::DimensionId, pos: BlockPos, st: u16);
    fn send_level_event_chunk_in(&mut self, dim: rine_world::DimensionId, ev: i32, pos: BlockPos, data: i32);
    fn locate_structure_2d(&self, dim: rine_world::DimensionId, origin: [f64; 3], query: &str) -> Option<(i32, i32)>;
    fn refresh_merchant_offers(&mut self, eid: i32);
    fn apply_lightning_strike_blocks(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], initial_strike: bool, visual_only: bool, fire_sources: Option<usize>, seed: u64);
    fn ignite_player_lightning(&mut self, slot: usize);
    fn player_pos_in_dim_if_vulnerable(&self, slot: usize, dim: rine_world::DimensionId) -> Option<[f64; 3]>;
    fn spawn_lightning_bolt(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], visual_only: bool) -> i32;
    fn spawn_mob_in_dim(&mut self, dim: rine_world::DimensionId, ty: u16, pos: [f64; 3]) -> i32;
    fn on_player_hurt_mob_proj(&mut self, owner_eid: i32, target_ty: u16, kind: crate::game::projectile::ArrowKind, dmg: f32);
    fn on_projectile_block_hit(&mut self, dim: rine_world::DimensionId, pos: BlockPos, face: u8, hit_pos: [f64; 3], is_arrow: bool) -> bool;
    fn send_near_dim(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], range: f64, frame: &bytes::Bytes);
    /// Chunk `inhabited_time` for Vanilla `DifficultyInstance` regional difficulty.
    #[inline]
    fn chunk_inhabited_time(&self, _dim: rine_world::DimensionId, _x: i32, _z: i32) -> i64 { 0 }
    /// World border bounds `(min_x, max_x, min_z, max_z)` for dimension `dim`.
    #[inline]
    fn border_bounds(&self, _dim: rine_world::DimensionId) -> (f64, f64, f64, f64) {
        (-29_999_984.0, 29_999_984.0, -29_999_984.0, 29_999_984.0)
    }
    /// Delegates Wind Charge burst to `explosion::explode_wind_charge`; returns `true` if handled.
    #[inline]
    fn explode_wind_charge_in(&mut self, _dim: rine_world::DimensionId, _center: [f64; 3], _radius: f32, _kb_mult: f32, _owner_eid: i32, _is_breeze: bool) -> bool {
        false
    }
    /// Delegates falling block landing to `blocks::falling::land_falling_block_in_game`; returns `true` if handled.
    #[inline]
    fn land_falling_block_in(&mut self, _eid: i32, _dim: rine_world::DimensionId, _pos: BlockPos, _state: u16, _fall_dist: f32, _seed: u64) -> bool {
        false
    }
    /// Inserts an item sucked by a `hopper_minecart` into its container storage, returning leftover stack.
    #[inline]
    fn insert_vehicle_container_item(&mut self, _vehicle_eid: i32, stack: Stack) -> Stack { stack }
    #[inline]
    fn biome_name_in(&self, _dim: rine_world::DimensionId, _x: i32, _y: i32, _z: i32) -> &'static str { "minecraft:plains" }
    #[inline]
    fn process_mob_blasts_in(&mut self, _dim: rine_world::DimensionId, blasts: Vec<[f64; 3]>, power: f32, wither_dangerous: bool) {
        self.process_mob_blasts_power(blasts, power, wither_dangerous);
    }
    #[inline]
    fn process_tnt_blasts_in(&mut self, _dim: rine_world::DimensionId, blasts: Vec<([f64; 3], f32)>) {
        self.process_blasts(blasts.into_iter().map(|(p, _)| p).collect());
    }
    #[inline]
    fn on_creaking_hurt_in(&mut self, _dim: rine_world::DimensionId, _pos: [f64; 3], _eid: i32) -> bool { false }
    #[inline]
    fn try_enter_beehive(&mut self, _dim: rine_world::DimensionId, _pos: BlockPos, _has_nectar: bool) -> bool { false }
    #[inline]
    fn activate_command_block_minecart(&mut self, _eid: i32) {}
    #[inline]
    fn on_cured_zombie_villager(&mut self, _starter: Option<Uuid>, _zombie_ty: u16, _villager_ty: u16) {}
    #[inline]
    fn on_allay_drop_item_on_block(&mut self, _dim: rine_world::DimensionId, _liked_player: Uuid, _nb_pos: [i32; 3], _stack: &Stack) {}
    #[inline]
    fn on_player_arrow_kill_mob(&mut self, _owner_eid: i32, _arrow_eid: i32, _victim_ty: u16, _victim_pos: [f64; 3]) {}
    #[inline]
    fn try_copper_golem_sort(&mut self, _eid: i32, _dim: rine_world::DimensionId, _pos: [f64; 3]) {}
    #[inline]
    fn has_player_effect(&self, _slot: usize, _effect_id: &str) -> bool { false }
    #[inline]
    fn get_player_effect_amp(&self, _slot: usize, _effect_id: &str) -> Option<u8> { None }
    #[inline]
    fn get_player_effect_rem(&self, _slot: usize, _effect_id: &str) -> Option<(i32, i32)> { None }
    #[inline]
    fn remove_player_effect(&mut self, _slot: usize, _effect_id: &str) {}
    #[inline]
    fn send_packet_to_player(&mut self, _slot: usize, _frame: &bytes::Bytes) {}
    #[inline]
    fn player_spawner_snap(&self, _slot: usize) -> Option<world_events::SpawnerPlayer> { None }
    #[inline]
    fn overworld_surface_y(&self, _x: i32, _z: i32) -> i32 { 64 }
    #[inline]
    fn has_overworld_chunks_around(&self, _x: i32, _z: i32, _radius_blocks: i32) -> bool { false }
    #[inline]
    fn player_slot_by_uuid(&self, _uuid: Uuid) -> Option<usize> { None }
    #[inline]
    fn award_custom_stat(&mut self, _slot: usize, _stat: u32, _delta: i32) {}
    #[inline]
    fn on_raid_advancement(&mut self, _slot: usize, _hero: bool) {}
    #[inline]
    fn player_time_since_rest(&self, _slot: usize) -> i32 { 0 }
    #[inline]
    fn is_near_village_bed(&self, _dim: rine_world::DimensionId, _pos: [f64; 3]) -> Option<BlockPos> { None }
    #[inline]
    fn is_raining_overworld(&self) -> bool { false }
    #[inline]
    fn is_thundering_overworld(&self) -> bool { false }
}
