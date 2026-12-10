//! Main-thread deterministic side-effect dispatcher for mobs, projectiles, vehicles,
//! utility entities, and passenger/riding mechanics.
//!
//! Uses zero-cost static dependency inversion (`EffectHost`) so this module never
//! depends on `Game` or sibling gameplay modules, preserving a strict DAG.

use super::super::misc_ent::{UtilityKind, UtilityTickOut};
use super::super::mobs::{next_int, profile, MobArchetype};
use super::super::sense::{dist_sq, MobTarget, ProjectileShot};
use super::super::spatial::MobSpatialGrid;
use super::super::vehicle::MinecartKind;
use crate::game::entity::{rand_f64, Ent, Entities, Kind};
use crate::game::projectile::{ArrowKind, HurtingProjHit, HurtingProjKind, SpecialProjKind, SpecialProjOut, ThrowableHit, ThrowableKind};
use crate::out;
use crate::stack::Stack;
use rine_protocol::BlockPos;
use std::sync::OnceLock;
use uuid::Uuid;

pub use super::EffectHost;

/// Collected side effects from parallel entity ticking, drained deterministically on main thread.
#[derive(Default)]
pub struct EntityFx {
    pub explode: Vec<(rine_world::DimensionId, [f64; 3], f32)>, pub mob_explode: Vec<(rine_world::DimensionId, [f64; 3], f32)>,
    pub land: Vec<(i32, BlockPos, u16, rine_world::DimensionId, f32)>,
    pub path_reqs: Vec<super::super::pathfind::PathRequest>, pub mob_attacks_player: Vec<(usize, f32, i32, [f64; 3])>,
    pub mob_attacks_mob: Vec<(i32, f32, f32, i32, [f64; 3])>, pub shots: Vec<(i32, ProjectileShot)>,
    pub eat_blocks: Vec<(i32, rine_world::DimensionId, [i32; 3], u8)>, pub trample_eggs: Vec<(rine_world::DimensionId, [i32; 3])>,
    pub trample_farmland: Vec<(rine_world::DimensionId, [i32; 3])>, pub melt_powder_snow: Vec<(rine_world::DimensionId, [i32; 3])>,
    pub lay_eggs: Vec<(rine_world::DimensionId, [f64; 3])>, pub summon_golems: Vec<(rine_world::DimensionId, [f64; 3])>,
    pub place_snow: Vec<(rine_world::DimensionId, [i32; 3])>, pub alert_others: Vec<(i32, rine_world::DimensionId, [f64; 3], u64, MobTarget)>,
    pub arrow_hits_player: Vec<(usize, f32, ArrowKind, i32, i32, [f64; 3])>,
    pub arrow_hits_mob: Vec<(usize, f32, ArrowKind, i32, i32, [f64; 3], [f64; 3])>,
    pub arrow_block_hits: Vec<(rine_world::DimensionId, BlockPos, u8, [f64; 3])>,
    pub throwable_hits: Vec<ThrowableHit>, pub hurting_hits: Vec<HurtingProjHit>,
    pub special_outs: Vec<(rine_world::DimensionId, SpecialProjOut)>, pub utility_outs: Vec<(rine_world::DimensionId, UtilityTickOut)>,
    pub cloud_pulses: Vec<(rine_world::DimensionId, crate::potion::AreaCloudPulse)>, pub infested_spawns: Vec<(rine_world::DimensionId, [f64; 3], u64, u8)>,
    pub hopper_carts: Vec<(i32, [f64; 3])>, pub eject_vehicles: Vec<i32>,
    pub deaths: Vec<(i32, u16, [f64; 3], u64, bool, bool, u8)>, pub poofs: Vec<i32>,
    pub hurt_events: Vec<(i32, &'static str)>, pub meta_frames: Vec<(i32, bytes::Bytes)>,
    pub sounds: Vec<(rine_world::DimensionId, &'static str, i32, [f64; 3], f32, f32)>,
    pub destroyed_containers: Vec<(rine_world::DimensionId, [f64; 3], Stack)>, pub conversions: Vec<(i32, &'static str, &'static str)>,
    pub elder_effects: Vec<(i32, [f64; 3], bool)>, pub discards: Vec<i32>,
    pub villager_works: Vec<(i32, [f64; 3])>, pub skeleton_traps: Vec<i32>,
    pub wither_spawn_explodes: Vec<(rine_world::DimensionId, [f64; 3], bool)>, pub wither_break_blocks: Vec<(rine_world::DimensionId, [f64; 3])>,
    pub bubble_surface_particles: Vec<(rine_world::DimensionId, [i32; 3])>,
    pub mob_drop_items: Vec<(rine_world::DimensionId, [f64; 3], &'static str, u8)>,
    pub mob_set_blocks: Vec<(rine_world::DimensionId, [i32; 3], u16)>,
    pub mob_player_effects: Vec<(usize, u8, i32, u8)>,
    pub mob_level_events: Vec<(rine_world::DimensionId, i32, [i32; 3], i32)>,
    pub enter_hives: Vec<(i32, rine_world::DimensionId, [i32; 3])>, pub piglin_barters: Vec<(i32, rine_world::DimensionId, [f64; 3])>,
    pub dragon_breath_clouds: Vec<(i32, rine_world::DimensionId, [f64; 3])>, pub warden_darkness: Vec<(rine_world::DimensionId, [f64; 3])>,
    pub warden_sonic_booms: Vec<(i32, rine_world::DimensionId, [f64; 3], Uuid)>, pub cmdblock_carts: Vec<i32>,
    pub spawner_carts: Vec<(rine_world::DimensionId, [f64; 3], u64)>,
    pub allay_drops: Vec<(rine_world::DimensionId, Uuid, [i32; 3], u32, u8)>,
    pub copper_golem_sorts: Vec<(i32, rine_world::DimensionId, [f64; 3])>,
}

impl EntityFx {
    pub fn merge(mut self, b: Self) -> Self {
        self.explode.extend(b.explode); self.mob_explode.extend(b.mob_explode); self.land.extend(b.land);
        self.path_reqs.extend(b.path_reqs); self.mob_attacks_player.extend(b.mob_attacks_player); self.mob_attacks_mob.extend(b.mob_attacks_mob);
        self.shots.extend(b.shots); self.eat_blocks.extend(b.eat_blocks); self.trample_eggs.extend(b.trample_eggs);
        self.trample_farmland.extend(b.trample_farmland); self.melt_powder_snow.extend(b.melt_powder_snow); self.lay_eggs.extend(b.lay_eggs);
        self.summon_golems.extend(b.summon_golems); self.place_snow.extend(b.place_snow); self.alert_others.extend(b.alert_others);
        self.arrow_hits_player.extend(b.arrow_hits_player); self.arrow_hits_mob.extend(b.arrow_hits_mob); self.arrow_block_hits.extend(b.arrow_block_hits);
        self.throwable_hits.extend(b.throwable_hits); self.hurting_hits.extend(b.hurting_hits); self.special_outs.extend(b.special_outs);
        self.utility_outs.extend(b.utility_outs); self.cloud_pulses.extend(b.cloud_pulses); self.infested_spawns.extend(b.infested_spawns);
        self.hopper_carts.extend(b.hopper_carts); self.eject_vehicles.extend(b.eject_vehicles); self.deaths.extend(b.deaths);
        self.poofs.extend(b.poofs); self.hurt_events.extend(b.hurt_events); self.meta_frames.extend(b.meta_frames);
        self.sounds.extend(b.sounds); self.destroyed_containers.extend(b.destroyed_containers); self.conversions.extend(b.conversions);
        self.elder_effects.extend(b.elder_effects); self.discards.extend(b.discards); self.villager_works.extend(b.villager_works);
        self.skeleton_traps.extend(b.skeleton_traps); self.wither_spawn_explodes.extend(b.wither_spawn_explodes);
        self.wither_break_blocks.extend(b.wither_break_blocks); self.bubble_surface_particles.extend(b.bubble_surface_particles);
        self.mob_drop_items.extend(b.mob_drop_items); self.mob_set_blocks.extend(b.mob_set_blocks);
        self.mob_player_effects.extend(b.mob_player_effects); self.mob_level_events.extend(b.mob_level_events);
        self.enter_hives.extend(b.enter_hives); self.piglin_barters.extend(b.piglin_barters);
        self.dragon_breath_clouds.extend(b.dragon_breath_clouds); self.warden_darkness.extend(b.warden_darkness);
        self.warden_sonic_booms.extend(b.warden_sonic_booms); self.cmdblock_carts.extend(b.cmdblock_carts);
        self.spawner_carts.extend(b.spawner_carts); self.allay_drops.extend(b.allay_drops);
        self.copper_golem_sorts.extend(b.copper_golem_sorts);
        self
    }

    /// Collects all outputs emitted by a single `tick_mob` call.
    pub fn push_mob_tick_out(&mut self, eid: i32, dim: rine_world::DimensionId, ty: u16, pos: [f64; 3], silent: bool, mob: &super::super::MobState, out: super::super::MobTickOut) {
        if let Some(req) = out.path_req { self.path_reqs.push(req); }
        if let Some(atk) = out.attack_player { self.mob_attacks_player.push(atk); }
        if let Some(atk) = out.attack_mob { self.mob_attacks_mob.push(atk); }
        if let Some(shot) = out.shot { self.shots.push((eid, shot)); }
        if let Some(exp) = out.explode { self.mob_explode.push((dim, exp, 3.0)); }
        if let Some(pow) = out.explode_power { self.mob_explode.push((dim, pos, pow)); }
        if let Some((bp, k)) = out.eat_block { self.eat_blocks.push((eid, dim, bp, k)); }
        if let Some(bp) = out.trample_egg { self.trample_eggs.push((dim, bp)); }
        if let Some(bp) = out.trample_farmland { self.trample_farmland.push((dim, bp)); }
        if let Some(bp) = out.melt_powder_snow { self.melt_powder_snow.push((dim, bp)); }
        if out.lay_egg { self.lay_eggs.push((dim, pos)); }
        if out.summon_golem { self.summon_golems.push((dim, pos)); }
        if let Some(bp) = out.place_snow { self.place_snow.push((dim, bp)); }
        if let Some((mask, tgt)) = out.alert_others { self.alert_others.push((eid, dim, pos, mask, tgt)); }
        if let Some(cause) = out.hurt_event { self.hurt_events.push((eid, cause)); }
        if let Some(mf) = out.meta_frame { self.meta_frames.push((eid, mf)); }
        if let Some(ef) = out.equip_frame { self.meta_frames.push((eid, ef)); }
        if let Some(ev) = out.entity_event {
            if !(ev == 21 && silent) {
                self.meta_frames.push((eid, out::frame(out::entity_event(eid, ev))));
            }
        }
        if out.elder_effect { self.elder_effects.push((eid, pos, silent)); }
        if out.discard { self.discards.push(eid); }
        if out.villager_work { self.villager_works.push((eid, pos)); }
        if out.trigger_skeleton_trap { self.skeleton_traps.push(eid); }
        if let Some(ep) = out.wither_spawn_explode {
            self.wither_spawn_explodes.push((dim, ep, out.wither_spawn_sound && !silent));
        }
        if out.wither_break_blocks {
            self.wither_break_blocks.push((dim, pos));
        }
        for side in out.wither_side_shots.into_iter().flatten() {
            self.shots.push((eid, ProjectileShot::WitherSkull { start: side.0, vel: side.1, dangerous: side.2 }));
        }
        if let Some((to_name, snd)) = out.convert_to { self.conversions.push((eid, to_name, snd)); }
        if out.infested_silverfish > 0 { self.infested_spawns.push((dim, pos, mob.rng, out.infested_silverfish)); }
        if out.died { self.deaths.push((eid, ty, pos, mob.rng, mob.fire_ticks > 0, false, mob.slime_size)); }
        if out.poof { self.poofs.push(eid); }
        if !silent { if let Some((s, c, v, p)) = out.sound { self.sounds.push((dim, s, c, pos, v, p)); } }
        if let Some(bp) = out.bubble_surface_pos { self.bubble_surface_particles.push((dim, bp)); }
        if let Some((iname, cnt)) = out.drop_item { self.mob_drop_items.push((dim, pos, iname, cnt)); }
        if let Some((bp, st)) = out.set_block { self.mob_set_blocks.push((dim, bp, st)); }
        for bp in out.break_blocks { self.mob_set_blocks.push((dim, bp, 0)); }
        if let Some(eff) = out.grant_player_effect { self.mob_player_effects.push(eff); }
        if let Some((ev, bp, data)) = out.level_event { self.mob_level_events.push((dim, ev, bp, data)); }
        if let Some(hp) = out.enter_hive { self.enter_hives.push((eid, dim, hp)); }
        if out.barter_complete { self.piglin_barters.push((eid, dim, pos)); }
        if let Some(bc) = out.dragon_breath_cloud { self.dragon_breath_clouds.push((eid, dim, bc)); }
        if out.warden_darkness { self.warden_darkness.push((dim, pos)); }
        if let Some(tu) = out.warden_sonic_boom { self.warden_sonic_booms.push((eid, dim, pos, tu)); }
        if let Some((puuid, nb, item_id, cnt)) = out.allay_drop { self.allay_drops.push((dim, puuid, nb, item_id, cnt)); }
        if out.copper_golem_sort { self.copper_golem_sorts.push((eid, dim, pos)); }
    }
    pub fn push_boat_tick_out(&mut self, eid: i32, bout: super::super::vehicle::BoatTickOut) {
        if let Some(bt) = bout.bubble_time_changed {
            self.meta_frames.push((eid, out::frame(out::Meta::new(eid).varint(13, bt).finish())));
        }
        if let Some(ev) = bout.entity_event {
            self.meta_frames.push((eid, out::frame(out::entity_event(eid, ev))));
        }
        if bout.eject_passengers {
            self.eject_vehicles.push(eid);
        }
    }
}

/// Maps compact splash/arrow effect codes to `(effect_id, base_duration_ticks)`.
pub fn splash_effect_spec(effect_code: u8) -> Option<(&'static str, i32)> {
    Some(match effect_code {
        1 => ("minecraft:speed", 3600), 2 => ("minecraft:slowness", 1800), 4 => ("minecraft:mining_fatigue", 6000),
        5 => ("minecraft:strength", 3600), 8 => ("minecraft:jump_boost", 3600), 10 => ("minecraft:regeneration", 900),
        12 => ("minecraft:fire_resistance", 3600), 13 => ("minecraft:water_breathing", 3600), 14 => ("minecraft:invisibility", 3600),
        15 => ("minecraft:blindness", 400), 16 => ("minecraft:night_vision", 3600), 17 => ("minecraft:hunger", 140),
        18 => ("minecraft:weakness", 1800), 19 => ("minecraft:poison", 900), 20 => ("minecraft:wither", 200),
        25 => ("minecraft:levitation", 200), 28 => ("minecraft:slow_falling", 1800), 30 => ("minecraft:dolphins_grace", 100),
        _ => return None,
    })
}

fn spawn_arrow_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], damage: f32, pickup: u8, crit: bool, kind: ArrowKind) {
    let dim = h.entities().get(owner_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
    let eid = h.alloc_eid();
    let ents = &rine_data::get().entities;
    let name = match kind {
        ArrowKind::Normal | ArrowKind::Tipped(_) => "arrow",
        ArrowKind::Spectral => "spectral_arrow",
        ArrowKind::Trident => "trident",
    };
    let ty = ents.id(name).map_or(0, |v| v as u16);
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::Arrow { kind, owner_eid, damage, in_ground: false, in_ground_time: 0, pickup, crit }, pos, vel);
    e.dim = dim;
    e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
    e.spawn_data = owner_eid;
    h.entities_mut().spawn(e);
}

fn spawn_throwable_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], kind: ThrowableKind) {
    let dim = h.entities().get(owner_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
    let eid = h.alloc_eid();
    let name = match kind {
        ThrowableKind::Snowball => "snowball",
        ThrowableKind::Egg => "egg",
        ThrowableKind::EnderPearl => "ender_pearl",
        ThrowableKind::ExperienceBottle => "experience_bottle",
        ThrowableKind::SplashPotion(_) => "splash_potion",
        ThrowableKind::LingeringPotion(_) => "lingering_potion",
        ThrowableKind::LlamaSpit => "llama_spit",
    };
    let ty = rine_data::get().entities.id(name).map_or(0, |v| v as u16);
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::Throwable { kind, owner_eid }, pos, vel);
    e.dim = dim;
    e.spawn_data = owner_eid;
    if let ThrowableKind::SplashPotion(pr) | ThrowableKind::LingeringPotion(pr) = kind {
        let item_name = if matches!(kind, ThrowableKind::LingeringPotion(_)) { "lingering_potion" } else { "splash_potion" };
        let st = Stack::from_potion(item_name, pr, None);
        if !st.is_empty() {
            e.spawn_meta = Some(out::frame(out::Meta::new(eid).item(8, &st).finish()));
        }
    }
    h.entities_mut().spawn(e);
}

fn spawn_hurting_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], kind: HurtingProjKind) {
    let dim = h.entities().get(owner_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
    let eid = h.alloc_eid();
    let name = match kind {
        HurtingProjKind::SmallFireball => "small_fireball",
        HurtingProjKind::LargeFireball { .. } => "fireball",
        HurtingProjKind::DragonFireball => "dragon_fireball",
        HurtingProjKind::WitherSkull { .. } => "wither_skull",
        HurtingProjKind::WindCharge => "wind_charge",
        HurtingProjKind::BreezeWindCharge => "breeze_wind_charge",
    };
    let ty = rine_data::get().entities.id(name).map_or(0, |v| v as u16);
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::HurtingProj { kind, owner_eid }, pos, vel);
    e.dim = dim;
    e.spawn_data = owner_eid;
    if matches!(kind, HurtingProjKind::WitherSkull { dangerous: true }) {
        e.spawn_meta = Some(out::frame(out::Meta::new(eid).boolean(8, true).finish()));
    }
    h.entities_mut().spawn(e);
}

fn spawn_special_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], kind: SpecialProjKind) {
    let dim = h.entities().get(owner_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
    let eid = h.alloc_eid();
    let name = match kind {
        SpecialProjKind::ShulkerBullet { .. } => "shulker_bullet",
        SpecialProjKind::EvokerFangs { .. } => "evoker_fangs",
        SpecialProjKind::FireworkRocket { .. } => "firework_rocket",
        SpecialProjKind::EyeOfEnder { .. } => "eye_of_ender",
        SpecialProjKind::FishingBobber { .. } => "fishing_bobber",
    };
    let ty = rine_data::get().entities.id(name).map_or(0, |v| v as u16);
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::SpecialProj { kind, owner_eid }, pos, vel);
    e.dim = dim;
    e.spawn_data = owner_eid;
    h.entities_mut().spawn(e);
}

fn spawn_utility_ent<H: EffectHost>(h: &mut H, name: &str, pos: [f64; 3], kind: UtilityKind) {
    let eid = h.alloc_eid();
    let ty = rine_data::get().entities.id(name).map_or(0, |v| v as u16);
    let e = Ent::new(eid, Uuid::new_v4(), ty, Kind::Utility(kind), pos, [0.0; 3]);
    h.entities_mut().spawn(e);
    h.register_meta(eid);
}

/// Spawns slime/magma_cube/sulfur_cube children on death if `slime_size > 1`.
fn handle_slime_split<H: EffectHost>(h: &mut H, dim: rine_world::DimensionId, ty: u16, pos: [f64; 3], slime_size: u8, rng: &mut u64) {
    if slime_size <= 1 || profile(ty).archetype != MobArchetype::Slime {
        return;
    }
    let child_size = slime_size / 2;
    let count = 2 + next_int(rng, 3);
    for i in 0..count {
        let ox = (((i % 2) as f64) - 0.5) * (slime_size as f64) * 0.25;
        let oz = (((i / 2) as f64) - 0.5) * (slime_size as f64) * 0.25;
        let cid = h.spawn_mob_in_dim(dim, ty, [pos[0] + ox, pos[1] + 0.5, pos[2] + oz]);
        if let Some(si) = h.entities().slot_of(cid) {
            if let Kind::Mob(cm) = &mut h.entities_mut().list[si].kind {
                cm.set_slime_size(child_size);
            }
        }
    }
}

/// Handles mob death drops, XP orbs, and slime splitting cleanly in one place.
#[allow(clippy::too_many_arguments)]
pub fn handle_mob_death<H: EffectHost>(
    h: &mut H,
    eid: i32,
    ty: u16,
    pos: [f64; 3],
    seed: &mut u64,
    on_fire: bool,
    killed_by_player: bool,
    slime_size: u8,
) {
    handle_mob_death_with_looting(h, eid, ty, pos, seed, on_fire, killed_by_player, slime_size, 0);
}

/// Same as [`handle_mob_death`] with explicit `looting_lvl` from the killer's mainhand weapon.
#[allow(clippy::too_many_arguments)]
pub fn handle_mob_death_with_looting<H: EffectHost>(
    h: &mut H,
    eid: i32,
    ty: u16,
    pos: [f64; 3],
    seed: &mut u64,
    on_fire: bool,
    killed_by_player: bool,
    slime_size: u8,
    looting_lvl: i32,
) {
    let death_dim = h.entities().get(eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
    h.on_entity_death(eid, ty);
    h.entities_mut().extra.push((eid, out::frame(out::entity_event(eid, 3))));
    if h.rule_bool("mob_drops") {
        let mut drops = super::super::mob_drops_ctx_with_looting(ty, seed, on_fire, killed_by_player, slime_size, looting_lvl);
        if let Some(slot) = h.entities().slot_of(eid) {
            if let Some(e) = h.entities_mut().list.get_mut(slot) {
                if let Kind::Mob(mob) = &mut e.kind {
                    if rine_data::get().entities.list.get(ty as usize).is_some_and(|et| et.name == "sheep") {
                        static SHEEP_WOOL: OnceLock<[u32; 16]> = OnceLock::new();
                        let wool = SHEEP_WOOL.get_or_init(|| {
                            let items = &rine_data::get().items;
                            let colors = [
                                "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
                                "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
                            ];
                            let mut arr = [0u32; 16];
                            for (i, c) in colors.iter().enumerate() {
                                arr[i] = items.by_name(&format!("{c}_wool")).map_or(0, |it| it.id);
                            }
                            arr
                        });
                        if mob.sheared {
                            drops.retain(|s| s.item != wool[0]);
                        } else {
                            let colored = wool[(mob.variant & 0x0F) as usize];
                            if colored != 0 && colored != wool[0] {
                                for s in &mut drops {
                                    if s.item == wool[0] {
                                        s.item = colored;
                                    }
                                }
                            }
                        }
                    }
                    if let Some(eq) = mob.equip.as_deref_mut() {
                        super::equip::collect_equipment_drops(eq, killed_by_player, looting_lvl, seed, &mut drops);
                    }
                }
            }
        }
        for st in drops {
            h.spawn_item_in(
                death_dim,
                [pos[0], pos[1] + 0.5, pos[2]],
                [(rand_f64(*seed) - 0.5) * 0.2, 0.2, (rand_f64(*seed ^ 1) - 0.5) * 0.2],
                st,
                10,
            );
        }
        if killed_by_player {
            let xp = crate::combat_data::mob_xp_drop(ty, *seed);
            if xp > 0 {
                h.spawn_xp_in(death_dim, pos, xp, *seed);
            }
        }
    }
    handle_slime_split(h, death_dim, ty, pos, slime_size, seed);
    super::potion_fx::apply_mob_death_effects(h, eid, pos, seed);
}

/// Vanilla `EndCrystal.hurtServer`: projectiles (except from EnderDragon) destroy non-invulnerable End Crystals with a power-6 explosion.
fn try_destroy_end_crystal_by_idx<H: EffectHost>(h: &mut H, midx: usize, owner_eid: i32) -> bool {
    let Some((eid, dim, pos)) = h.entities().list.get(midx).and_then(|e| {
        (!e.removed && matches!(e.kind, Kind::Utility(UtilityKind::EndCrystal { .. }))).then_some((e.eid, e.dim, e.pos))
    }) else { return false };
    if h.is_invulnerable(eid) { return true; }
    if owner_eid != 0 && h.entities().get(owner_eid).is_some_and(|e| profile(e.ty).archetype == MobArchetype::EnderDragon) {
        return true;
    }
    if let Some(e) = h.entities_mut().list.get_mut(midx) { e.removed = true; }
    h.on_end_crystal_destroyed(dim, eid, pos);
    true
}

/// Applies all mob, projectile, utility, and vehicle side effects collected in `EntityFx`.
pub fn apply_all_fx<H: EffectHost>(h: &mut H, fx: EntityFx, spatial_grid: &MobSpatialGrid) {
    if !fx.meta_frames.is_empty() { h.entities_mut().extra.extend(fx.meta_frames); }
    if !fx.bubble_surface_particles.is_empty() && h.player_count() > 0 {
        let mut seed = h.tick_now().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xBF58_476D_1CE4_E5B9;
        for (dim, bp) in fx.bubble_surface_particles {
            super::super::fluid::for_each_bubble_surface_particle(&mut seed, bp, |pid, pos, delta, speed| {
                h.send_near_dim(dim, pos, 32.0, &out::frame(out::level_particles(pid, false, pos, delta, speed, 1)));
            });
        }
    }
    for (dim, sound, cat, pos, vol, pitch) in fx.sounds {
        h.sound_near_dim(dim, sound, cat, pos, vol, pitch);
    }
    for (eid, cause) in fx.hurt_events {
        h.broadcast_entity_damage(eid, cause, None);
    }
    for (eid, ty, pos, mut seed, on_fire, by_player, slime_size) in fx.deaths {
        handle_mob_death(h, eid, ty, pos, &mut seed, on_fire, by_player, slime_size);
    }
    for eid in fx.poofs {
        h.entities_mut().extra.push((eid, out::frame(out::entity_event(eid, 60))));
    }
    for (pslot, dmg, meid, mpos) in fx.mob_attacks_player {
        h.entities_mut().extra.push((meid, out::frame_swing(meid, 0)));
        let hurt_ok = h.damage_player_from_mob(pslot, dmg, meid, mpos);
        if hurt_ok {
            let fa = h
                .entities()
                .get(meid)
                .and_then(|e| match &e.kind {
                    Kind::Mob(m) => Some(super::equip::mainhand_enchants(m.equip.as_deref()).fire_aspect()),
                    _ => None,
                })
                .unwrap_or(0);
            if fa > 0 {
                h.ignite_player_from_attack(pslot, fa);
            }
            h.trigger_player_thorns(pslot, meid);
        }
        // Vanilla on-hit status effects (`WitherSkeleton`, `Husk`, `CaveSpider`, `Bee`, `Pufferfish`)
        let attacker_name = h
            .entities()
            .get(meid)
            .and_then(|e| rine_data::get().entities.list.get(e.ty as usize))
            .map_or("", |t| t.name.as_str());
        let diff = h.difficulty();
        match attacker_name {
            "wither_skeleton" => h.apply_splash_effect_player(pslot, 20, 1.0), // Wither 10s
            "husk" => h.apply_splash_effect_player(pslot, 17, diff.max(1) as f32), // Hunger 7s * diff
            "cave_spider" if diff >= 2 => {
                h.apply_splash_effect_player(pslot, 19, if diff >= 3 { 0.33 } else { 0.16 });
            }
            "bee" => {
                if diff >= 2 {
                    h.apply_splash_effect_player(pslot, 19, if diff >= 3 { 0.40 } else { 0.22 });
                }
                if let Some(si) = h.entities().slot_of(meid) {
                    if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                        m.bee_flags |= 0x04; // HAS_STUNG
                        m.sting_death_ticks = 200 + next_int(&mut m.rng, 1000);
                        m.target = None;
                    }
                }
            }
            // Pufferfish poison is applied once in `aquatic.rs::PufferfishBehavior::tick` (`mob_player_effects`).
            _ => {}
        }
    }

    // Mob-vs-mob melee attacks
    for (target_eid, dmg, up_launch, attacker_eid, attacker_pos) in fx.mob_attacks_mob {
        h.entities_mut().extra.push((attacker_eid, out::frame_swing(attacker_eid, 0)));
        let (attacker_ty, attacker_ench) = h
            .entities()
            .get(attacker_eid)
            .map_or((None, crate::combat_data::StackEnchants::default()), |e| {
                let ench = match &e.kind {
                    Kind::Mob(m) => super::equip::mainhand_enchants(m.equip.as_deref()),
                    _ => crate::combat_data::StackEnchants::default(),
                };
                (Some(e.ty), ench)
            });
        let Some(t_slot) = h.entities().slot_of(target_eid) else { continue };
        let tick_now = h.tick_now();
        let inv = h.is_invulnerable(target_eid);
        let res_info = h.entities_mut().list.get_mut(t_slot).and_then(|e| {
            if e.removed {
                return None;
            }
            let pos = e.pos;
            let on_g = e.on_ground;
            let mut v = e.vel;
            let ty = e.ty;
            let Kind::Mob(mob) = &mut e.kind else { return None };
            let on_fire = mob.fire_ticks > 0;
            let slime_sz = mob.slime_size;
            let res = super::super::hurt_mob_with_breach(
                mob,
                pos,
                &mut v,
                on_g,
                inv,
                dmg,
                "mob_attack",
                None,
                Some(attacker_pos),
                tick_now,
                attacker_ench.breach(),
            );
            if res.applied {
                mob.last_hurt_by = Some(MobTarget::Mob(attacker_eid));
                mob.last_hurt_by_timestamp = tick_now as i32;
                if attacker_ench.fire_aspect() > 0 {
                    let mult = super::equip::burning_time_mult(mob.equip.as_deref());
                    let ft = (80.0 * attacker_ench.fire_aspect() as f32 * mult).ceil().clamp(0.0, i16::MAX as f32) as i16;
                    mob.fire_ticks = mob.fire_ticks.max(ft);
                }
                if up_launch > 0.0 {
                    let kb_scale = (1.0 - profile(ty).knockback_resistance as f64).max(0.0);
                    v[1] += (up_launch as f64) * kb_scale;
                }
                if attacker_ty.is_some_and(|at| rine_data::get().entities.list.get(at as usize).is_some_and(|et| et.name == "pufferfish")) {
                    mob.add_effect(19, 60 * 2, 0);
                }
            }
            e.vel = v;
            Some((ty, pos, mob.rng, on_fire, slime_sz, res))
        });
        if let Some((ty, pos, mut seed, on_fire, slime_sz, res)) = res_info {
            if res.applied && res.took_full {
                h.broadcast_entity_damage(target_eid, "mob_attack", Some(attacker_eid));
                h.entities_mut().extra.push((target_eid, out::frame(out::entity_motion(target_eid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
            }
            if res.squirt_ink {
                emit_squid_ink_fx(h, target_eid, ty, pos);
            }
            if res.applied {
                trigger_guardian_thorns(h, target_eid, attacker_eid);
            }
            if res.died {
                if let Some(at) = attacker_ty {
                    if profile(at).archetype == MobArchetype::Frog && slime_sz <= 1 {
                        let tname = rine_data::get().entities.list.get(ty as usize).map_or("", |t| t.name.as_str());
                        if tname == "magma_cube" {
                            let frog_var = h
                                .entities()
                                .get(attacker_eid)
                                .and_then(|e| match &e.kind {
                                    Kind::Mob(m) => Some(m.variant),
                                    _ => None,
                                })
                                .unwrap_or(0);
                            let fl_name = match frog_var {
                                1 => "pearlescent_froglight",
                                2 => "verdant_froglight",
                                _ => "ochre_froglight",
                            };
                            if let Some(fl) = rine_data::get().items.by_name(fl_name) {
                                let tdim = h.entities().get(target_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
                                h.spawn_item_in(tdim, [pos[0], pos[1] + 0.3, pos[2]], [0.0, 0.2, 0.0], Stack::new(fl.id, 1), 10);
                            }
                        }
                    } else if rine_data::get().entities.list.get(at as usize).is_some_and(|e| e.name == "axolotl") {
                        // Vanilla `Axolotl.onStopAttacking` / `applySupportingEffects`:
                        // 2400t hunting cooldown + grant Regeneration I & clear Mining Fatigue for players within 20b.
                        let adim = h.entities().get(attacker_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
                        if let Some(asi) = h.entities().slot_of(attacker_eid) {
                            if let Kind::Mob(am) = &mut h.entities_mut().list[asi].kind {
                                am.behavior.axolotl_on_kill_prey();
                            }
                        }
                        for pslot in 0..h.player_count() {
                            if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, adim) {
                                if dist_sq(ppos, pos) <= 400.0 {
                                    let existing = h.get_player_effect_rem(pslot, "minecraft:regeneration").map_or(0, |(_, d)| d);
                                    let dur = super::super::behaviors::aquatic::AxolotlBehavior::supporting_effect_duration(existing);
                                    h.apply_effect_player(pslot, "minecraft:regeneration", dur, 0, false, true, true);
                                    if h.has_player_effect(pslot, "minecraft:mining_fatigue") {
                                        h.remove_player_effect(pslot, "minecraft:mining_fatigue");
                                    }
                                }
                            }
                        }
                    }
                }
                handle_mob_death(h, target_eid, ty, pos, &mut seed, on_fire, false, slime_sz);
            } else if res.applied {
                trigger_mob_thorns(h, target_eid, attacker_eid);
            }
        }
    }

    // AlertOthers propagation (Zombified Piglin, Wolf, Bee, Silverfish, Piglin, Illager, IronGolem)
    for (source_eid, dim, pos, alert_mask, target) in fx.alert_others {
        let mut peer_eids = Vec::new();
        spatial_grid.for_each_in_radius(dim, pos, 24.0, alert_mask, source_eid, |s, _| peer_eids.push(s.eid));
        let tick_now = h.tick_now() as i32;
        for peid in peer_eids {
            if let Some(si) = h.entities().slot_of(peid) {
                if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                    if m.target.is_none() {
                        m.target = Some(target);
                        m.last_hurt_by = Some(target);
                        m.last_hurt_by_timestamp = tick_now;
                    }
                }
            }
        }
    }

    // Mob ranged shots
    let ents = &rine_data::get().entities;
    for (shooter_eid, shot) in fx.shots {
        let sdim = h.entities().get(shooter_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
        match shot {
            ProjectileShot::Arrow { start, vel, damage } => {
                spawn_arrow_ent(h, shooter_eid, start, vel, damage, 2, false, ArrowKind::Normal);
                h.sound_near_dim(sdim, "minecraft:entity.skeleton.shoot", 7, start, 1.0, 1.0);
            }
            ProjectileShot::Trident { start, vel } => {
                spawn_arrow_ent(h, shooter_eid, start, vel, 8.0, 2, false, ArrowKind::Trident);
                h.sound_near_dim(sdim, "minecraft:entity.drowned.shoot", 7, start, 1.0, 1.0);
            }
            ProjectileShot::Snowball { start, vel } => spawn_throwable_ent(h, shooter_eid, start, vel, ThrowableKind::Snowball),
            ProjectileShot::SmallFireball { start, vel } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::SmallFireball),
            ProjectileShot::LargeFireball { start, vel, power } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::LargeFireball { power }),
            ProjectileShot::DragonFireball { start, vel } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::DragonFireball),
            ProjectileShot::WitherSkull { start, vel, dangerous } => {
                spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::WitherSkull { dangerous });
                let bp = BlockPos::new(start[0].floor() as i32, start[1].floor() as i32, start[2].floor() as i32);
                h.send_level_event_chunk_in(sdim, super::super::wither::LEVEL_EVENT_BOSS_SHOOT, bp, 0);
            }
            ProjectileShot::BreezeWindCharge { start, vel } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::BreezeWindCharge),
            ProjectileShot::ShulkerBullet { start, target_player, target_mob } => {
                spawn_special_ent(h, shooter_eid, start, [0.0, 0.1, 0.0], SpecialProjKind::ShulkerBullet { target_player, target_mob });
            }
            ProjectileShot::LlamaSpit { start, vel } => spawn_throwable_ent(h, shooter_eid, start, vel, ThrowableKind::LlamaSpit),
            ProjectileShot::SplashPotion { start, vel, potion_id } => {
                spawn_throwable_ent(h, shooter_eid, start, vel, ThrowableKind::SplashPotion(crate::potion::PotionRef::from_potion(potion_id, 1.0)));
            }
            ProjectileShot::EvokerFangs { pos } => {
                spawn_special_ent(h, shooter_eid, pos, [0.0; 3], SpecialProjKind::EvokerFangs { warmup: 0, life: 22, sent_event: false });
            }
            ProjectileShot::SummonVex { pos } => {
                if let Some(vex_ty) = ents.id("vex") {
                    let sdim = h.entities().get(shooter_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
                    let veid = h.spawn_mob_in_dim(sdim, vex_ty as u16, pos);
                    let diff = super::finalize::DifficultyInstance::new(h.difficulty(), 0, 0);
                    if let Some(si) = h.entities().slot_of(veid) {
                        if let Kind::Mob(vm) = &mut h.entities_mut().list[si].kind {
                            let _ = super::finalize::finalize_mob_spawn(vm, 0, diff, false, 0);
                        }
                    }
                }
            }
            ProjectileShot::SonicBoom { target_player, target_mob, damage } => {
                if let Some(pslot) = target_player {
                    let s_pos = h.entities().get(shooter_eid).map_or([0.0; 3], |e| e.pos);
                    h.damage_player_from_sonic_boom(pslot, damage, shooter_eid, s_pos);
                } else if let Some(meid) = target_mob {
                    hurt_mob_by_eid(h, meid, damage, "magic", Some(shooter_eid), None);
                }
            }
            ProjectileShot::GuardianLaser { target_player, target_mob, magic_damage, attack_damage } => {
                let s_pos = h.entities().get(shooter_eid).map_or([0.0; 3], |e| e.pos);
                if let Some(pslot) = target_player {
                    h.damage_player_from_indirect_magic(pslot, magic_damage, shooter_eid, s_pos);
                    h.damage_player_from_mob(pslot, attack_damage, shooter_eid, s_pos);
                } else if let Some(meid) = target_mob {
                    hurt_mob_by_eid(h, meid, magic_damage, "indirect_magic", Some(shooter_eid), Some(s_pos));
                    hurt_mob_by_eid(h, meid, attack_damage, "mob_attack", Some(shooter_eid), Some(s_pos));
                }
            }
        }
    }

    // Sheep EatBlockGoal -> Observer Wool Farm, Turtle Egg trample, Snow Golem trail
    if h.rule_bool("mob_griefing") {
        static DIRT_ST: OnceLock<u16> = OnceLock::new();
        let dirt = *DIRT_ST.get_or_init(|| rine_data::get().blocks.default_state("dirt"));
        for (_eid, dim, bp, kind) in fx.eat_blocks {
            h.set_block_in(dim, BlockPos::new(bp[0], bp[1], bp[2]), if kind == 1 { 0 } else { dirt });
        }
        for (dim, bp) in fx.trample_eggs {
            let pos = BlockPos::new(bp[0], bp[1], bp[2]);
            let st = h.world_block_in(dim, pos.x, pos.y, pos.z);
            let b = &rine_data::get().blocks;
            let eggs: u8 = b.get_prop(st, "eggs").and_then(|s| s.parse().ok()).unwrap_or(1);
            let next_st = match eggs {
                4 => b.with_prop(st, "eggs", "3").unwrap_or(0),
                3 => b.with_prop(st, "eggs", "2").unwrap_or(0),
                2 => b.with_prop(st, "eggs", "1").unwrap_or(0),
                _ => 0,
            };
            h.set_block_in(dim, pos, next_st);
        }
        static SNOW_ST: OnceLock<u16> = OnceLock::new();
        let snow = *SNOW_ST.get_or_init(|| rine_data::get().blocks.default_state("snow"));
        for (dim, bp) in fx.place_snow {
            let pos = BlockPos::new(bp[0], bp[1], bp[2]);
            if h.world_block_in(dim, pos.x, pos.y, pos.z) == 0 { h.set_block_in(dim, pos, snow); }
        }
        static FARMLAND_BLK: OnceLock<u16> = OnceLock::new();
        let farmland_blk = *FARMLAND_BLK.get_or_init(|| rine_data::get().blocks.block("farmland").map_or(u16::MAX, |i| i.id as u16));
        for (dim, bp) in fx.trample_farmland {
            let pos = BlockPos::new(bp[0], bp[1], bp[2]);
            let st = h.world_block_in(dim, pos.x, pos.y, pos.z);
            if rine_data::get().blocks.state(st).block == farmland_blk { h.set_block_in(dim, pos, dirt); }
        }
        static POWDER_SNOW_ST: OnceLock<u16> = OnceLock::new();
        let powder_snow = *POWDER_SNOW_ST.get_or_init(|| rine_data::get().blocks.default_state("powder_snow"));
        for (dim, bp) in fx.melt_powder_snow {
            let pos = BlockPos::new(bp[0], bp[1], bp[2]);
            if h.world_block_in(dim, pos.x, pos.y, pos.z) == powder_snow { h.set_block_in(dim, pos, 0); }
        }
    }

    // Chicken egg laying
    if !fx.lay_eggs.is_empty() {
        static EGG_ITEM: OnceLock<u32> = OnceLock::new();
        let egg_id = *EGG_ITEM.get_or_init(|| rine_data::get().items.by_name("egg").map_or(0, |i| i.id));
        if egg_id != 0 {
            for (dim, pos) in fx.lay_eggs {
                h.spawn_item_in(dim, [pos[0], pos[1] + 0.2, pos[2]], [0.0, 0.1, 0.0], Stack::new(egg_id, 1), 10);
                h.sound_near_dim(dim, "minecraft:entity.chicken.egg", 7, pos, 1.0, 1.0);
            }
        }
    }

    // Villager panic Iron Golem summoning (Vanilla Iron Farm!)
    if !fx.summon_golems.is_empty() {
        if let Some(ig_ty) = ents.id("iron_golem") {
            let mut rng = h.tick_now().wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            for (dim, origin) in fx.summon_golems {
                let (ox, oy, oz) = (origin[0].floor() as i32, origin[1].floor() as i32, origin[2].floor() as i32);
                'attempt: for _ in 0..10 {
                    let sx = ox + next_int(&mut rng, 17) - 8;
                    let sz = oz + next_int(&mut rng, 17) - 8;
                    for dy in (-6..=6).rev() {
                        let sy = oy + dy;
                        if h.world_block_in(dim, sx, sy - 1, sz) != 0
                            && h.world_block_in(dim, sx, sy, sz) == 0
                            && h.world_block_in(dim, sx, sy + 1, sz) == 0
                            && h.world_block_in(dim, sx, sy + 2, sz) == 0
                        {
                            h.spawn_mob_in_dim(dim, ig_ty as u16, [sx as f64 + 0.5, sy as f64, sz as f64 + 0.5]);
                            break 'attempt;
                        }
                    }
                }
            }
        }
    }

    // Arrow hits (Stray Slowness, Bogged Poison, Spectral Glowing, Tipped Arrow effects, Enderman & closed Shulker deflection)
    for (pslot, dmg, kind, arrow_eid, owner_eid, pos) in fx.arrow_hits_player {
        let hurt_ok = h.damage_player_from_proj_ex(pslot, dmg, crate::game::projectile::arrow_damage_cause(kind), owner_eid, arrow_eid, pos);
        if hurt_ok && owner_eid != 0 {
            h.trigger_player_thorns(pslot, owner_eid);
        }
        let shooter_name = h
            .entities()
            .get(owner_eid)
            .and_then(|e| rine_data::get().entities.list.get(e.ty as usize))
            .map_or("", |t| t.name.as_str());
        if shooter_name == "stray" {
            h.apply_splash_effect_player(pslot, 2, 0.33); // Slowness 30s
        } else if shooter_name == "bogged" {
            h.apply_splash_effect_player(pslot, 19, 0.09); // Poison 4s
        } else if shooter_name == "parched" {
            h.apply_splash_effect_player(pslot, 18, 0.33); // Weakness 30s
        }
        let adim = h.entities().get(arrow_eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
        super::potion_fx::apply_arrow_effects_player(h, pslot, kind, arrow_eid, owner_eid, pos);
        h.sound_near_dim(adim, if kind == ArrowKind::Trident { "minecraft:item.trident.hit" } else { "minecraft:entity.arrow.hit_player" }, 0, pos, 1.0, 1.2);
    }
    for (midx, dmg, kind, arrow_eid, owner_eid, pos, vel) in fx.arrow_hits_mob {
        if try_destroy_end_crystal_by_idx(h, midx, owner_eid) {
            continue;
        }
        if !super::effects_extra::handle_arrow_deflect_or_dodge(h, midx, arrow_eid, kind, pos, vel) {
            let (veid, vty, vdim) = h.entities().list.get(midx).map_or((0, 0, rine_world::DimensionId::Overworld), |e| (e.eid, e.ty, e.dim));
            if hurt_mob_by_idx(h, midx, dmg, crate::game::projectile::arrow_damage_cause(kind), owner_eid, Some(pos)) {
                if owner_eid != 0 {
                    h.on_player_hurt_mob_proj(owner_eid, vty, kind, dmg);
                    let died = h.entities().list.get(midx).is_some_and(|e| matches!(&e.kind, Kind::Mob(m) if m.dead));
                    if died {
                        h.on_player_arrow_kill_mob(owner_eid, arrow_eid, vty, pos);
                    }
                }
                if owner_eid != 0 && veid != 0 {
                    trigger_mob_thorns(h, veid, owner_eid);
                }
                super::potion_fx::apply_arrow_effects_mob(h, midx, kind, arrow_eid, owner_eid, pos);
            }
            h.sound_near_dim(vdim, if kind == ArrowKind::Trident { "minecraft:item.trident.hit" } else { "minecraft:entity.arrow.hit" }, 0, pos, 1.0, 1.2);
        }
    }
    for (dim, bpos, face, pos) in fx.arrow_block_hits {
        h.on_projectile_block_hit(dim, bpos, face, pos, true);
        if h.rule_bool("projectiles_can_break_blocks") {
            let st = h.world_block_in(dim, bpos.x, bpos.y, bpos.z);
            let bn = rine_data::get().blocks.block_of(st).name.as_str();
            if bn == "minecraft:chorus_flower" || bn == "minecraft:pointed_dripstone" {
                h.set_block_in(dim, bpos, 0);
                h.send_level_event_chunk_in(dim, 2001, bpos, st as i32);
            }
        }
        h.sound_near_dim(dim, "minecraft:entity.arrow.hit", 0, pos, 1.0, 1.2);
    }

    // Throwable hits
    let blaze_ty = ents.id("blaze").map_or(u16::MAX, |v| v as u16);
    let chicken_ty = ents.id("chicken").map_or(0, |v| v as u16);
    let endermite_ty = ents.id("endermite").map_or(0, |v| v as u16);
    for hit in fx.throwable_hits {
        let dim = h.entities().get(hit.eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
        if let Some((bp, face)) = hit.hit_block {
            h.on_projectile_block_hit(dim, BlockPos::new(bp[0], bp[1], bp[2]), face, hit.hit_pos, false);
        }
        match hit.kind {
            ThrowableKind::Snowball => {
                h.entities_mut().extra.push((hit.eid, out::frame(out::entity_event(hit.eid, 3))));
                if let Some(midx) = hit.hit_mob {
                    if !try_destroy_end_crystal_by_idx(h, midx, hit.owner_eid) {
                        let dmg = if h.entities().list.get(midx).is_some_and(|e| e.ty == blaze_ty) { 3.0 } else { 0.0 };
                        hurt_mob_by_idx(h, midx, dmg, "thrown", hit.owner_eid, Some(hit.hit_pos));
                    }
                }
            }
            ThrowableKind::Egg => {
                h.entities_mut().extra.push((hit.eid, out::frame(out::entity_event(hit.eid, 3))));
                if let Some(midx) = hit.hit_mob {
                    let _ = try_destroy_end_crystal_by_idx(h, midx, hit.owner_eid);
                }
                if (hit.seed % 8) == 0 && chicken_ty != 0 {
                    let count = if ((hit.seed >> 3) % 32) == 0 { 4 } else { 1 };
                    for _ in 0..count {
                        let cid = h.spawn_mob_in_dim(dim, chicken_ty, hit.hit_pos);
                        if let Some(si) = h.entities().slot_of(cid) {
                            if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                                m.is_baby = true;
                                m.baby_age = -24000;
                                m.sent_is_baby = true;
                            }
                        }
                    }
                }
            }
            ThrowableKind::EnderPearl => {
                let Some(owner_slot) = h.player_slot_of(hit.owner_eid) else { continue };
                let Some((pre_pos, yaw, pitch)) = h.player_pose_if_alive(owner_slot) else { continue };
                let dst = crate::game::projectile::clip_projectile_to_border(pre_pos, hit.old_pos, h.border_bounds(dim)).unwrap_or(hit.old_pos);
                h.teleport_player(owner_slot, dst, yaw, pitch);
                h.sound_near_dim(dim, "minecraft:entity.player.teleport", 7, dst, 1.0, 1.0);
                if rand_f64(hit.seed) < 0.05 && h.rule_bool("spawn_mobs") && h.difficulty() > 0 && endermite_ty != 0 {
                    h.spawn_mob_in_dim(dim, endermite_ty, pre_pos);
                }
                h.damage_player(owner_slot, 5.0, "ender_pearl");
            }
            ThrowableKind::ExperienceBottle => {
                let xp = 3 + ((hit.seed % 5) as i32) + (((hit.seed >> 4) % 5) as i32);
                h.spawn_xp_in(dim, hit.hit_pos, xp, hit.seed);
                let bp = BlockPos::new(hit.hit_pos[0].floor() as i32, hit.hit_pos[1].floor() as i32, hit.hit_pos[2].floor() as i32);
                h.send_level_event_chunk_in(dim, 2002, bp, 0x385DC6);
                h.sound_near_dim(dim, "minecraft:entity.splash_potion.break", 7, hit.hit_pos, 1.0, 1.0);
            }
            ThrowableKind::SplashPotion(pref) => {
                super::potion_fx::apply_thrown_potion(h, dim, &hit, pref, false, spatial_grid);
            }
            ThrowableKind::LingeringPotion(pref) => {
                super::potion_fx::apply_thrown_potion(h, dim, &hit, pref, true, spatial_grid);
            }
            ThrowableKind::LlamaSpit => {
                if let Some(pslot) = hit.hit_player {
                    h.damage_player_from_proj(pslot, 1.0, hit.owner_eid, hit.hit_pos);
                }
                if let Some(midx) = hit.hit_mob {
                    hurt_mob_by_idx(h, midx, 1.0, "thrown", hit.owner_eid, Some(hit.hit_pos));
                }
            }
        }
    }

    // Hurting projectiles
    let pending_blasts = fx.explode;
    let mut mob_blasts = fx.mob_explode;
    let mut skull_blasts: Vec<(rine_world::DimensionId, [f64; 3], bool)> = Vec::new();
    for hit in fx.hurting_hits {
        let dim = h.entities().get(hit.eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
        if let Some(bp) = hit.hit_block {
            let ds = [(hit.hit_pos[1] - bp[1] as f64).abs(), (hit.hit_pos[1] - (bp[1] + 1) as f64).abs(), (hit.hit_pos[2] - bp[2] as f64).abs(), (hit.hit_pos[2] - (bp[2] + 1) as f64).abs(), (hit.hit_pos[0] - bp[0] as f64).abs(), (hit.hit_pos[0] - (bp[0] + 1) as f64).abs()];
            let face = ds.iter().enumerate().min_by(|a, b| a.1.total_cmp(b.1)).map_or(1, |(i, _)| i as u8);
            h.on_projectile_block_hit(dim, BlockPos::new(bp[0], bp[1], bp[2]), face, hit.hit_pos, false);
        }
        match hit.kind {
            HurtingProjKind::SmallFireball => {
                if let Some(pslot) = hit.hit_player {
                    h.damage_player_from_proj(pslot, 5.0, hit.owner_eid, hit.hit_pos);
                }
                if let Some(midx) = hit.hit_mob {
                    if !try_destroy_end_crystal_by_idx(h, midx, hit.owner_eid) {
                        if let Some(e) = h.entities_mut().list.get_mut(midx) {
                            if let Kind::Mob(m) = &mut e.kind { m.fire_ticks = m.fire_ticks.max(100); }
                        }
                        hurt_mob_by_idx(h, midx, 5.0, "fireball", hit.owner_eid, Some(hit.hit_pos));
                    }
                }
                if let Some(bp) = hit.hit_block {
                    let hit_bp = BlockPos::new(bp[0], bp[1], bp[2]);
                    let hit_st = h.world_block_in(dim, hit_bp.x, hit_bp.y, hit_bp.z);
                    if crate::game::blocks::campfire::can_light(hit_st) {
                        h.set_block_in(dim, hit_bp, crate::game::blocks::campfire::state_with_lit(hit_st, true));
                    } else if h.rule_bool("mob_griefing") {
                        static FIRE_ST: OnceLock<u16> = OnceLock::new();
                        let fire = *FIRE_ST.get_or_init(|| rine_data::get().blocks.default_state("fire"));
                        let above = BlockPos::new(bp[0], bp[1] + 1, bp[2]);
                        if fire != 0 && h.world_block_in(dim, above.x, above.y, above.z) == 0 {
                            h.set_block_in(dim, above, fire);
                        }
                    }
                }
            }
            HurtingProjKind::LargeFireball { power } => {
                if let Some(pslot) = hit.hit_player { h.damage_player_from_proj(pslot, 6.0, hit.owner_eid, hit.hit_pos); }
                if let Some(midx) = hit.hit_mob { hurt_mob_by_idx(h, midx, 6.0, "fireball", hit.owner_eid, Some(hit.hit_pos)); }
                mob_blasts.push((dim, hit.hit_pos, f32::from(power.max(1))));
            }
            HurtingProjKind::DragonFireball => {
                let owner_uuid = h.player_slot_of(hit.owner_eid).and_then(|s| h.player_uuid(s));
                let bp = BlockPos::new(hit.hit_pos[0].floor() as i32, hit.hit_pos[1].floor() as i32, hit.hit_pos[2].floor() as i32);
                h.send_level_event_chunk_in(dim, 2006, bp, 1);
                super::potion_fx::spawn_area_effect_cloud_in(
                    h, dim, hit.hit_pos,
                    crate::potion::AreaEffectCloudState::dragon_breath(hit.owner_eid, owner_uuid),
                );
            }
            HurtingProjKind::WitherSkull { dangerous } => {
                let has_living_owner = hit.owner_eid != 0
                    && (h.player_slot_of(hit.owner_eid).is_some()
                        || h.entities().get(hit.owner_eid).is_some_and(|e| matches!(e.kind, Kind::Mob(_))));
                let owner_is_wither = hit.owner_eid != 0
                    && h.entities().get(hit.owner_eid).is_some_and(|e| profile(e.ty).archetype == MobArchetype::WitherBoss);
                let (dmg, cause) = if has_living_owner { (8.0_f32, "wither_skull") } else { (5.0_f32, "magic") };
                let wither_dur = super::super::wither::skull_wither_duration(h.difficulty());
                if let Some(pslot) = hit.hit_player {
                    let was_hurt = h.damage_player_from_proj(pslot, dmg, hit.owner_eid, hit.hit_pos);
                    if was_hurt {
                        if h.player_pose_if_alive(pslot).is_none() {
                            heal_wither_skull_owner(h, hit.owner_eid);
                            if owner_is_wither { create_wither_rose(h, dim, hit.hit_pos); }
                        } else if wither_dur > 0 {
                            h.apply_effect_player(pslot, "minecraft:wither", wither_dur, 1, false, true, true);
                        }
                    }
                }
                if let Some(midx) = hit.hit_mob {
                    let (vdim, vpos) = h.entities().list.get(midx).map_or((dim, hit.hit_pos), |e| (e.dim, e.pos));
                    let was_hurt = hurt_mob_by_idx(h, midx, dmg, cause, hit.owner_eid, Some(hit.hit_pos));
                    if was_hurt {
                        let victim_alive = h.entities().list.get(midx).is_some_and(|e| {
                            !e.removed && matches!(&e.kind, Kind::Mob(m) if !m.dead && m.health > 0.0)
                        });
                        if !victim_alive {
                            heal_wither_skull_owner(h, hit.owner_eid);
                            if owner_is_wither { create_wither_rose(h, vdim, vpos); }
                        } else if wither_dur > 0 {
                            if let Some(e) = h.entities_mut().list.get_mut(midx) {
                                if let Kind::Mob(m) = &mut e.kind { m.add_effect(crate::potion::EFF_WITHER, wither_dur, 1); }
                            }
                        }
                    }
                }
                skull_blasts.push((dim, hit.hit_pos, dangerous));
            }
            HurtingProjKind::WindCharge | HurtingProjKind::BreezeWindCharge => {
                if let Some(pslot) = hit.hit_player {
                    h.damage_player_from_proj_ex(pslot, 1.0, "wind_charge", hit.owner_eid, hit.eid, hit.hit_pos);
                }
                if let Some(midx) = hit.hit_mob {
                    let deflected = h.entities().list.get(midx).is_some_and(|e| {
                        matches!(&e.kind, Kind::Mob(m) if profile(e.ty).archetype == MobArchetype::WitherBoss && super::super::wither::WitherState::is_powered(m.health, m.max_health))
                    });
                    if !deflected {
                        hurt_mob_by_idx(h, midx, 1.0, "wind_charge", hit.owner_eid, Some(hit.hit_pos));
                    }
                }
                let is_breeze = hit.kind == HurtingProjKind::BreezeWindCharge;
                let (radius, knock_scale) = if is_breeze { (3.0_f64, 0.6_f64) } else { (1.2_f64, 1.22_f64) };
                let dim = h.entities().get(hit.eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
                if !h.explode_wind_charge_in(dim, hit.hit_pos, radius as f32, knock_scale as f32, hit.owner_eid, is_breeze) {
                    if let Some(bp) = hit.hit_block {
                        let st = h.world_block_in(dim, bp[0], bp[1], bp[2]);
                        if let Some((nst, _)) = super::riding::proj_ext::apply_wind_charge_to_block_state(st) {
                            if nst != st { h.set_block_in(dim, BlockPos::new(bp[0], bp[1], bp[2]), nst); }
                        }
                    }
                    let mut pushed = Vec::new();
                    spatial_grid.for_each_in_radius(dim, hit.hit_pos, radius * 2.0, u64::MAX, 0, |s, _| pushed.push((s.eid, s.pos)));
                    for (eid, mpos) in pushed {
                        if let Some(si) = h.entities().slot_of(eid) {
                            let (dx, dy, dz) = (mpos[0] - hit.hit_pos[0], mpos[1] - hit.hit_pos[1] + 0.5, mpos[2] - hit.hit_pos[2]);
                            let len = (dx * dx + dy * dy + dz * dz).sqrt().max(0.2);
                            let f = (1.0 - (len / (radius * 2.0))).max(0.0) * 0.6 * knock_scale;
                            let e = &mut h.entities_mut().list[si];
                            e.vel[0] += dx / len * f; e.vel[1] += (dy / len * f).max(0.45); e.vel[2] += dz / len * f;
                        }
                    }
                    for pslot in 0..h.player_count() {
                        if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, dim) {
                            let (dx, dy, dz) = (ppos[0] - hit.hit_pos[0], ppos[1] + 0.5 - hit.hit_pos[1], ppos[2] - hit.hit_pos[2]);
                            let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                            if dist <= radius * 2.0 {
                                let inv = 1.0 / dist.max(0.1);
                                let k = (1.0 - dist / (radius * 2.0)) * knock_scale;
                                h.knock_player(pslot, [dx * inv * k, (dy * inv * k).max(0.58 * k.max(0.5)), dz * inv * k]);
                                h.on_wind_charge_player_knock(pslot, hit.hit_pos);
                            }
                        }
                    }
                    h.sound_near_dim(dim, "minecraft:entity.wind_charge.wind_burst", 7, hit.hit_pos, 1.0, 1.0);
                }
            }
        }
    }

    // Special projectiles (ShulkerBullet duplication!, EvokerFangs, Firework, EyeOfEnder)
    for (sp_dim, sp) in fx.special_outs {
        match sp {
            SpecialProjOut::None => {}
            SpecialProjOut::ShulkerBulletHit { hit_pos, owner_eid, hit_player, hit_mob } => {
                if let Some(pslot) = hit_player {
                    h.damage_player_from_proj(pslot, 4.0, owner_eid, hit_pos);
                }
                if let Some(midx) = hit_mob {
                    let dup_info = h.entities().list.get(midx).and_then(|e| {
                        if let Kind::Mob(m) = &e.kind {
                            if profile(e.ty).archetype == MobArchetype::Shulker && m.shulker_peek > 0 {
                                return Some((e.dim, e.ty, e.pos, m.rng));
                            }
                        }
                        None
                    });
                    hurt_mob_by_idx(h, midx, 4.0, "mob_projectile", owner_eid, Some(hit_pos));
                    if let Some((sdim, sty, spos, rng)) = dup_info {
                        super::effects_extra::duplicate_shulker_in_dim(h, sdim, sty, spos, rng, spatial_grid);
                    }
                }
            }
            SpecialProjOut::EvokerFangsStart { eid } => {
                h.entities_mut().extra.push((eid, out::frame(out::entity_event(eid, 4))));
            }
            SpecialProjOut::EvokerFangsBite { pos, owner_eid } => {
                for pslot in 0..h.player_count() {
                    if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, sp_dim) {
                        if dist_sq(ppos, pos) < 1.5 {
                            h.damage_player_from_proj(pslot, 6.0, owner_eid, pos);
                        }
                    }
                }
                let mut victims = Vec::new();
                spatial_grid.for_each_in_radius(sp_dim, pos, 1.2, u64::MAX, owner_eid, |s, _| victims.push(s.eid));
                for veid in victims {
                    hurt_mob_by_eid(h, veid, 6.0, "indirect_magic", Some(owner_eid), Some(pos));
                }
            }
            SpecialProjOut::FireworkBoost { slot } => {
                h.boost_player_elytra(slot);
            }
            SpecialProjOut::FireworkExplode { eid, pos, owner_eid, attached_player, explosions } => {
                let fw_dim = sp_dim;
                h.entities_mut().extra.push((eid, out::frame(out::entity_event(eid, 17))));
                if let Some(slot) = attached_player {
                    h.send_entity_event_to_player(slot, eid, 17);
                }
                let base_dmg = crate::item_use::firework_damage(explosions);
                if base_dmg > 0.0 {
                    if let Some(slot) = attached_player {
                        h.damage_player(slot, base_dmg, "fireworks");
                    }
                    for pslot in 0..h.player_count() {
                        if attached_player == Some(pslot) { continue; }
                        if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, fw_dim) {
                            let d2 = dist_sq(ppos, pos);
                            if d2 <= 25.0 && super::riding::proj_ext::firework_has_line_of_sight(pos, ppos, 1.8, |x, y, z| !rine_data::get().blocks.is_air(h.world_block_in(fw_dim, x, y, z))) {
                                let dmg = base_dmg * ((5.0 - d2.sqrt()) / 5.0).max(0.0).sqrt() as f32;
                                if dmg > 0.0 { h.damage_player(pslot, dmg, "fireworks"); }
                            }
                        }
                    }
                    let mut victims = Vec::new();
                    spatial_grid.for_each_in_radius(fw_dim, pos, 5.0, u64::MAX, 0, |s, _| victims.push((s.eid, s.pos)));
                    for (veid, mpos) in victims {
                        let d2 = dist_sq(mpos, pos);
                        if d2 <= 25.0 && super::riding::proj_ext::firework_has_line_of_sight(pos, mpos, 1.5, |x, y, z| !rine_data::get().blocks.is_air(h.world_block_in(fw_dim, x, y, z))) {
                            let dmg = base_dmg * ((5.0 - d2.sqrt()) / 5.0).max(0.0).sqrt() as f32;
                            if dmg > 0.0 { hurt_mob_by_eid(h, veid, dmg, "fireworks", Some(owner_eid), Some(pos)); }
                        }
                    }
                }
            }
            SpecialProjOut::EyeDrop { pos, survive } => {
                // Vanilla `EyeOfEnder.tick` (`EyeOfEnder.java:113-119`)
                h.sound_near_dim(sp_dim, "minecraft:entity.ender_eye.death", 6, pos, 1.0, 1.0);
                if survive {
                    if let Some(it) = rine_data::get().items.by_name("ender_eye") {
                        h.spawn_item_in(sp_dim, pos, [0.0, 0.1, 0.0], Stack::new(it.id, 1), 10);
                    }
                } else {
                    let bp = BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
                    h.send_level_event_chunk_in(sp_dim, 2003, bp, 0);
                }
            }
            SpecialProjOut::FishingTick { eid, owner_eid, out } => {
                super::fishing::apply_fishing_tick(h, eid, owner_eid, out);
            }
        }
    }

    // Utility & Decoration outputs (LightningBolt transformations!, AreaEffectCloud, OminousItemSpawner, ItemFrame)
    for (u_dim, uo) in fx.utility_outs {
        match uo {
            UtilityTickOut::None | UtilityTickOut::BubbleSurface { .. } => {}
            UtilityTickOut::LightningStrike {
                eid: bolt_eid,
                dim,
                pos,
                initial_strike,
                flash_fire,
                hit_entities,
                visual_only,
                seed,
            } => {
                if initial_strike {
                    h.sound_near_dim(dim, "minecraft:entity.lightning_bolt.thunder", 1, pos, 100.0, 0.9);
                }
                if initial_strike || flash_fire {
                    let fire_sources = if initial_strike {
                        if h.difficulty() >= 2 { Some(4) } else { None }
                    } else {
                        Some(0)
                    };
                    h.apply_lightning_strike_blocks(dim, pos, initial_strike, visual_only, fire_sources, seed);
                }
                if hit_entities {
                    let aabb_min = [pos[0] - 3.0, pos[1] - 3.0, pos[2] - 3.0];
                    let aabb_max = [pos[0] + 3.0, pos[1] + 9.0, pos[2] + 3.0];
                    let mut hit_mobs = Vec::new();
                    spatial_grid.for_each_in_aabb(dim, aabb_min, aabb_max, u64::MAX, |s| {
                        hit_mobs.push((s.eid, s.ty, s.pos));
                    });
                    let diff_lvl = h.difficulty();
                    let zp_ty = ents.id("zombified_piglin").map(|v| v as u16);
                    let witch_ty = ents.id("witch").map(|v| v as u16);
                    for (eid, mty, mpos) in hit_mobs {
                        if h.entities().get(eid).is_none_or(|e| e.removed || e.dim != dim) {
                            continue;
                        }
                        let mname = ents.list.get(mty as usize).map_or("", |t| t.name.as_str());
                        match mname {
                            "pig" if diff_lvl != 0 => {
                                if let Some(zt) = zp_ty {
                                    if let Some(si) = h.entities().slot_of(eid) {
                                        h.entities_mut().list[si].removed = true;
                                    }
                                    let ne = h.spawn_mob_in_dim(dim, zt, mpos);
                                    let inh = h.chunk_inhabited_time(dim, mpos[0].floor() as i32, mpos[2].floor() as i32);
                                    let diff = super::finalize::DifficultyInstance::new(diff_lvl, h.day_time(), inh);
                                    if let Some(ni) = h.entities().slot_of(ne) {
                                        if let Kind::Mob(nm) = &mut h.entities_mut().list[ni].kind {
                                            let _ = super::finalize::finalize_mob_spawn(nm, 0, diff, false, 0);
                                            nm.persistence_required = true;
                                        }
                                    }
                                }
                            }
                            "villager" if diff_lvl != 0 => {
                                if let Some(wt) = witch_ty {
                                    if let Some(si) = h.entities().slot_of(eid) {
                                        h.entities_mut().list[si].removed = true;
                                    }
                                    let ne = h.spawn_mob_in_dim(dim, wt, mpos);
                                    let inh = h.chunk_inhabited_time(dim, mpos[0].floor() as i32, mpos[2].floor() as i32);
                                    let diff = super::finalize::DifficultyInstance::new(diff_lvl, h.day_time(), inh);
                                    if let Some(ni) = h.entities().slot_of(ne) {
                                        if let Kind::Mob(nm) = &mut h.entities_mut().list[ni].kind {
                                            let _ = super::finalize::finalize_mob_spawn(nm, 0, diff, false, 0);
                                            nm.persistence_required = true;
                                        }
                                    }
                                }
                            }
                            "mooshroom" => {
                                let converted = if let Some(si) = h.entities().slot_of(eid) {
                                    if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                                        if m.last_lightning_eid != bolt_eid {
                                            m.last_lightning_eid = bolt_eid;
                                            m.variant = 1 - m.variant.clamp(0, 1);
                                            let v = m.variant;
                                            h.entities_mut().extra.push((eid, out::frame(out::Meta::new(eid).varint(18, v).finish())));
                                            true
                                        } else {
                                            false
                                        }
                                    } else {
                                        false
                                    }
                                } else {
                                    false
                                };
                                if converted {
                                    h.sound_near_dim(dim, "minecraft:entity.mooshroom.convert", 4, mpos, 2.0, 1.0);
                                }
                            }
                            "turtle" => {
                                hurt_mob_by_eid(h, eid, f32::MAX, "lightning_bolt", None, Some(pos));
                            }
                            "armor_stand" => {}
                            _ => {
                                // `Entity.thunderHit`: ignite 8s (160 ticks) if not burning, else +1 tick; then 5.0 damage.
                                let fire_immune = ents.list.get(mty as usize).is_some_and(|t| t.fire_immune);
                                if let Some(si) = h.entities().slot_of(eid) {
                                    if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                                        if !fire_immune {
                                            if m.fire_ticks <= 0 {
                                                m.fire_ticks = 160;
                                            } else {
                                                m.fire_ticks = m.fire_ticks.saturating_add(1);
                                            }
                                        }
                                        if mname == "creeper" && !m.powered {
                                            m.powered = true;
                                            h.entities_mut().extra.push((eid, out::frame(out::Meta::new(eid).boolean(17, true).finish())));
                                        } else if mname == "copper_golem" && m.last_lightning_eid != bolt_eid {
                                            m.last_lightning_eid = bolt_eid;
                                            if m.variant > 0 {
                                                m.variant -= 1;
                                                let v = m.variant;
                                                m.behavior.copper_golem_set_weather_state(v.clamp(0, 3) as u8);
                                                h.entities_mut().extra.push((eid, out::frame(out::Meta::new(eid).typed_varint(16, 38, v).finish())));
                                            }
                                        }
                                    }
                                }
                                hurt_mob_by_eid(h, eid, 5.0, "lightning_bolt", None, Some(pos));
                            }
                        }
                    }
                    for pslot in 0..h.player_count() {
                        if let Some(ppos) = h.player_pos_in_dim_if_vulnerable(pslot, dim) {
                            if ppos[0] + 0.3 >= aabb_min[0]
                                && ppos[0] - 0.3 <= aabb_max[0]
                                && ppos[1] + 1.8 >= aabb_min[1]
                                && ppos[1] <= aabb_max[1]
                                && ppos[2] + 0.3 >= aabb_min[2]
                                && ppos[2] - 0.3 <= aabb_max[2]
                            {
                                h.ignite_player_lightning(pslot);
                                h.damage_player(pslot, 5.0, "lightning_bolt");
                            }
                        }
                    }
                }
            }
            UtilityTickOut::OminousAboutToSpawn { pos } => {
                h.sound_near_dim(u_dim, "minecraft:block.trial_spawner.about_to_spawn_item", 7, pos, 1.0, 1.0);
            }
            UtilityTickOut::OminousSpawnItem { eid, pos, as_projectile } => {
                let st = h.entities().get(eid).and_then(|e| match &e.kind {
                    Kind::Utility(UtilityKind::OminousItemSpawner { state, .. }) if !state.item.is_empty() => Some(state.item.clone()),
                    _ => None,
                });
                if let Some(item) = st {
                    let iname = rine_data::get().items.get(item.item).map_or("", |i| i.name.strip_prefix("minecraft:").unwrap_or(&i.name));
                    if as_projectile {
                        match iname {
                            "arrow" | "tipped_arrow" => spawn_arrow_ent(h, 0, pos, [0.0, -0.35, 0.0], 2.0, 0, false, ArrowKind::Normal),
                            "spectral_arrow" => spawn_arrow_ent(h, 0, pos, [0.0, -0.35, 0.0], 2.0, 0, false, ArrowKind::Spectral),
                            "wind_charge" => spawn_hurting_ent(h, 0, pos, [0.0, -0.5, 0.0], HurtingProjKind::WindCharge),
                            "fire_charge" => spawn_hurting_ent(h, 0, pos, [0.0, -0.35, 0.0], HurtingProjKind::SmallFireball),
                            "snowball" => spawn_throwable_ent(h, 0, pos, [0.0, -0.35, 0.0], ThrowableKind::Snowball),
                            "egg" => spawn_throwable_ent(h, 0, pos, [0.0, -0.35, 0.0], ThrowableKind::Egg),
                            "experience_bottle" => spawn_throwable_ent(h, 0, pos, [0.0, -0.35, 0.0], ThrowableKind::ExperienceBottle),
                            _ => h.spawn_item_in(u_dim, pos, [0.0, 0.15, 0.0], item, 10),
                        }
                    } else {
                        h.spawn_item_in(u_dim, pos, [0.0, 0.15, 0.0], item, 10);
                    }
                    h.sound_near_dim(u_dim, "minecraft:block.trial_spawner.spawn_item", 7, pos, 1.0, 1.0);
                }
            }
            UtilityTickOut::FrameDetached { eid, check_coexist_only } => {
                let entity_drops = h.rule_bool("entity_drops");
                let custom_name = h.custom_name_nbt(eid);
                let roll = rand_f64(h.tick_now() ^ (eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) as f32;
                let info = h.entities().slot_of(eid).and_then(|si| {
                    let e = &h.entities().list[si];
                    let Kind::Utility(UtilityKind::ItemFrame(f)) = &e.kind else { return None };
                    if check_coexist_only {
                        let (pmin, pmax) = f.pop_box();
                        let facing = f.facing();
                        let conflict = h.entities().list.iter().any(|o| {
                            !o.removed && o.eid != eid && o.dim == e.dim && match &o.kind {
                                Kind::Utility(UtilityKind::ItemFrame(of)) => {
                                    of.facing() == facing && super::super::misc_ent::aabb_intersects(pmin, pmax, of.bounding_box().0, of.bounding_box().1)
                                }
                                Kind::Utility(UtilityKind::Painting(p)) => {
                                    let (bmin, bmax) = p.bounding_box();
                                    p.facing() == facing && super::super::misc_ent::aabb_intersects(pmin, pmax, bmin, bmax)
                                }
                                _ => false,
                            }
                        });
                        if !conflict {
                            return None;
                        }
                    }
                    Some((si, e.dim))
                });
                if let Some((si, dim)) = info {
                    let drops = {
                        let e = &mut h.entities_mut().list[si];
                        e.removed = true;
                        let Kind::Utility(UtilityKind::ItemFrame(f)) = &mut e.kind else { continue };
                        f.detach_drops(entity_drops, roll, custom_name.as_ref())
                    };
                    h.entities_mut().item_frames.unregister(eid);
                    let (frame_drop, item_drop, drop_pos, sound, bp) = drops;
                    h.sound_near_dim(dim, sound, 6, drop_pos, 1.0, 1.0);
                    if let Some(st) = frame_drop {
                        h.spawn_item_in(dim, drop_pos, [0.0, 0.2, 0.0], st, 10);
                    }
                    if let Some(st) = item_drop {
                        h.spawn_item_in(dim, drop_pos, [0.0, 0.2, 0.0], st, 10);
                    }
                    h.notify_comparators(dim, BlockPos::new(bp[0], bp[1], bp[2]));
                }
            }
            UtilityTickOut::PaintingDetached { eid, check_coexist_only } => {
                let entity_drops = h.rule_bool("entity_drops");
                let custom_name = h.custom_name_nbt(eid);
                let info = h.entities().slot_of(eid).and_then(|si| {
                    let e = &h.entities().list[si];
                    let Kind::Utility(UtilityKind::Painting(p)) = &e.kind else { return None };
                    if check_coexist_only {
                        let (pmin, pmax) = p.bounding_box();
                        let facing = p.facing();
                        let conflict = h.entities().list.iter().any(|o| {
                            !o.removed && o.eid != eid && o.dim == e.dim && match &o.kind {
                                Kind::Utility(UtilityKind::ItemFrame(of)) => {
                                    of.facing() == facing && super::super::misc_ent::aabb_intersects(pmin, pmax, of.bounding_box().0, of.bounding_box().1)
                                }
                                Kind::Utility(UtilityKind::Painting(op)) => {
                                    let (bmin, bmax) = op.bounding_box();
                                    super::super::misc_ent::aabb_intersects(pmin, pmax, bmin, bmax)
                                }
                                _ => false,
                            }
                        });
                        if !conflict {
                            return None;
                        }
                    }
                    Some((si, e.dim))
                });
                if let Some((si, dim)) = info {
                    let (drop_stack, drop_pos, sound) = {
                        let e = &mut h.entities_mut().list[si];
                        e.removed = true;
                        let Kind::Utility(UtilityKind::Painting(p)) = &e.kind else { continue };
                        p.drop_result(false, entity_drops, custom_name.as_ref())
                    };
                    h.entities_mut().item_frames.unregister_painting();
                    h.sound_near_dim(dim, sound, 6, drop_pos, 1.0, 1.0);
                    if let Some(st) = drop_stack {
                        h.spawn_item_in(dim, drop_pos, [0.0, 0.2, 0.0], st, 10);
                    }
                }
            }
        }
    }

    for (_dim, pulse) in fx.cloud_pulses {
        super::potion_fx::apply_area_cloud_pulse(h, pulse, spatial_grid);
    }
    for (dim, pos, mut rng, cnt) in fx.infested_spawns {
        super::potion_fx::spawn_infested_silverfish(h, dim, pos, cnt, &mut rng);
    }

    // HopperMinecart sucking items through full blocks (`MinecartHopper.suckInItems`)
    for (cart_eid, cpos) in fx.hopper_carts {
        let mut found: Option<(usize, Stack)> = None;
        for (idx, e) in h.entities().list.iter().enumerate() {
            if !e.removed && (e.pos[0] - cpos[0]).abs() <= 0.75 && (e.pos[2] - cpos[2]).abs() <= 0.75 && e.pos[1] >= cpos[1] - 0.5 && e.pos[1] <= cpos[1] + 1.5 {
                if let Kind::Item { stack, .. } = &e.kind {
                    if !stack.is_empty() { found = Some((idx, stack.clone())); break; }
                }
            }
        }
        if let Some((idx, st)) = found {
            let rem = h.insert_vehicle_container_item(cart_eid, st);
            if let Some(e) = h.entities_mut().list.get_mut(idx) {
                if rem.is_empty() { e.removed = true; } else if let Kind::Item { stack, .. } = &mut e.kind { *stack = rem; }
            }
        }
    }

    // Activator rail ejections & vehicle passenger position sync
    for veid in fx.eject_vehicles { eject_all_passengers(h.entities_mut(), veid); }
    sync_vehicle_passengers(h, spatial_grid);

    // Falling blocks land
    for (eid, bp, st, dim, fall_dist) in fx.land {
        let seed = h.tick_now() ^ ((bp.x as u64).wrapping_mul(341873128712)) ^ ((bp.z as u64).wrapping_mul(132897987541));
        if h.land_falling_block_in(eid, dim, bp, st, fall_dist, seed) { continue; }
        let cur = h.world_block_in(dim, bp.x, bp.y, bp.z);
        let b = &rine_data::get().blocks;
        if crate::game::blocks::falling::breaks_on_landing(st) {
            h.send_level_event_chunk_in(dim, 2001, bp, st as i32);
        } else if b.is_air(cur) || b.has(cur, rine_data::blocks::flag::REPLACEABLE) {
            h.set_block_in(dim, bp, st);
            if let Some(solid) = crate::game::blocks::falling::solidify_after_land(st, cur, |p| h.world_block_in(dim, p.x, p.y, p.z), bp) {
                h.set_block_in(dim, bp, solid);
            }
            if let Some(ev) = crate::game::blocks::falling::land_event(st) { h.send_level_event_chunk_in(dim, ev, bp, 0); }
        } else {
            let item = b.state(st).item;
            h.spawn_item_in(dim, [bp.x as f64 + 0.5, bp.y as f64 + 0.5, bp.z as f64 + 0.5], [0.0, 0.1, 0.0], Stack::new(item, 1), 10);
        }
    }

    // Destroyed container / bundle item entities (`BlockItem.onDestroyed` / `BundleItem.onDestroyed` -> `ItemUtils.onContainerDestroyed`)
    for (dim, pos, stack) in fx.destroyed_containers {
        crate::item_drops::for_each_destroyed_container_item(pos, &stack, |at, vel, inner| {
            h.spawn_item_in(dim, at, vel, inner, 0);
        });
    }

    // Mob conversions (Piglin->ZombifiedPiglin, Hoglin->Zoglin, Zombie->Drowned, Husk->Zombie, Tadpole->Frog, ZombieVillager->Villager)
    for (old_eid, target_name, snd) in fx.conversions {
        let Some(new_ty) = ents.id(target_name) else { continue };
        let Some(old_slot) = h.entities().slot_of(old_eid) else { continue };
        let info = {
            let e = &mut h.entities_mut().list[old_slot];
            if e.removed {
                None
            } else {
                let (dim, old_ty, pos, rot, is_baby, equip, cure_starter) = match &mut e.kind {
                    Kind::Mob(m) => (e.dim, e.ty, e.pos, e.rot, m.is_baby, m.equip.take(), m.behavior.zombie_villager_starter()),
                    _ => (e.dim, e.ty, e.pos, e.rot, false, None, None),
                };
                e.removed = true;
                Some((dim, old_ty, pos, rot, is_baby, equip, cure_starter))
            }
        };
        if let Some((dim, old_ty, pos, rot, is_baby, equip, cure_starter)) = info {
            let ne = h.spawn_mob_in_dim(dim, new_ty as u16, pos);
            let inh = h.chunk_inhabited_time(dim, pos[0].floor() as i32, pos[2].floor() as i32);
            let diff = super::finalize::DifficultyInstance::new(h.difficulty(), h.day_time(), inh);
            let frog_var = if target_name == "frog" {
                let bname = h.biome_name_in(dim, pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
                Some(super::super::behaviors::aquatic::TadpoleBehavior::frog_variant_for_biome(bname))
            } else {
                None
            };
            if let Some(ni) = h.entities().slot_of(ne) {
                h.entities_mut().list[ni].rot = rot;
                if let Kind::Mob(nm) = &mut h.entities_mut().list[ni].kind {
                    let _ = super::finalize::finalize_mob_spawn(nm, 0, diff, false, 0);
                    if let Some(fv) = frog_var { nm.variant = fv; }
                    if is_baby && profile(new_ty as u16).baby_meta_idx != 0 {
                        nm.is_baby = true;
                        nm.sent_is_baby = true;
                    }
                    if let Some(eq) = equip { nm.equip = Some(eq); }
                }
            }
            if target_name == "villager" && ents.list.get(old_ty as usize).is_some_and(|e| e.name == "zombie_villager") {
                if let Some(u) = cure_starter {
                    // Vanilla `Villager.onReputationEventFrom(ZOMBIE_VILLAGER_CURED)`:
                    // cured villager gets MajorPositive(+20) + MinorPositive(+25); peers within 16b get MinorPositive(+25).
                    if let Some(ni) = h.entities().slot_of(ne) {
                        if let Kind::Mob(nm) = &mut h.entities_mut().list[ni].kind {
                            if let Some(m) = nm.merchant.as_deref_mut() {
                                m.gossips.add(u, crate::trading::GossipType::MajorPositive, 20);
                                m.gossips.add(u, crate::trading::GossipType::MinorPositive, 25);
                            }
                        }
                    }
                    let vty = new_ty as u16;
                    for other in &mut h.entities_mut().list {
                        if !other.removed && other.dim == dim && other.eid != ne && other.ty == vty && dist_sq(other.pos, pos) <= 256.0 {
                            if let Kind::Mob(om) = &mut other.kind {
                                if let Some(m) = om.merchant.as_deref_mut() {
                                    m.gossips.add(u, crate::trading::GossipType::MinorPositive, 25);
                                }
                            }
                        }
                    }
                }
                h.on_cured_zombie_villager(cure_starter, old_ty, new_ty as u16);
            }
            h.sound_near_dim(dim, snd, 7, pos, 1.0, 1.0);
        }
    }

    for (eid, pos, silent) in fx.elder_effects {
        let dim = h.entities().get(eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
        h.apply_elder_guardian_effect(dim, pos, silent);
    }

    for eid in fx.discards {
        if let Some(si) = h.entities().slot_of(eid) {
            h.entities_mut().list[si].removed = true;
        }
    }

    for (eid, pos) in fx.villager_works {
        super::effects_extra::villager_work_step(h, eid, pos);
    }

    for (dim, pos, iname, cnt) in fx.mob_drop_items {
        if let Some(it) = rine_data::get().items.by_name(iname) { h.spawn_item_in(dim, [pos[0], pos[1] + 0.5, pos[2]], [0.0, 0.15, 0.0], Stack::new(it.id, i32::from(cnt.max(1))), 10); }
    }
    for (dim, bp, st) in fx.mob_set_blocks { h.set_block_in(dim, BlockPos::new(bp[0], bp[1], bp[2]), st); }
    for (pslot, code, dur, amp) in fx.mob_player_effects {
        if let Some((eid_str, _)) = splash_effect_spec(code) { h.apply_effect_player(pslot, eid_str, dur, i32::from(amp), false, true, true); }
    }
    for (dim, ev, bp, data) in fx.mob_level_events { h.send_level_event_chunk_in(dim, ev, BlockPos::new(bp[0], bp[1], bp[2]), data); }
    for (eid, dim, hp) in fx.enter_hives { super::effects_extra::enter_beehive_for_bee(h, eid, dim, hp); }
    for (eid, dim, pos) in fx.piglin_barters { super::effects_extra::complete_piglin_barter(h, eid, dim, pos); }
    for (eid, dim, pos) in fx.dragon_breath_clouds { super::potion_fx::spawn_area_effect_cloud_in(h, dim, pos, crate::potion::AreaEffectCloudState::dragon_breath(eid, None)); }
    for (dim, pos) in fx.warden_darkness { super::effects_extra::apply_warden_darkness(h, dim, pos); }
    for (eid, dim, pos, tu) in fx.warden_sonic_booms { super::effects_extra::apply_warden_sonic_boom(h, eid, dim, pos, tu); }
    for (dim, puuid, nb, item_id, cnt) in fx.allay_drops {
        if item_id != 0 {
            h.on_allay_drop_item_on_block(dim, puuid, nb, &Stack::new(item_id, i32::from(cnt.max(1))));
        }
    }
    for (eid, dim, pos) in fx.copper_golem_sorts {
        h.try_copper_golem_sort(eid, dim, pos);
    }
    for eid in fx.cmdblock_carts { h.activate_command_block_minecart(eid); }
    for (dim, pos, seed) in fx.spawner_carts { super::effects_extra::spawn_spawner_cart_mob(h, dim, pos, seed); }

    for horse_eid in fx.skeleton_traps {
        trigger_skeleton_trap(h, horse_eid);
    }

    let forgive_dead = h.rule_bool("forgive_dead_players");
    let universal_anger = h.rule_bool("universal_anger");
    if forgive_dead || universal_anger {
        let pcount = h.player_count();
        let mut pinfo: [(bool, Option<([f64; 3], rine_world::DimensionId)>); 64] = [(false, None); 64];
        let n = pcount.min(64);
        for (slot, dst) in pinfo.iter_mut().enumerate().take(n) {
            let alive = h.player_pose_if_alive(slot).is_some();
            let vuln = [rine_world::DimensionId::Overworld, rine_world::DimensionId::Nether, rine_world::DimensionId::End]
                .into_iter()
                .find_map(|d| h.player_pos_in_dim_if_vulnerable(slot, d).map(|p| (p, d)));
            *dst = (alive, vuln);
        }
        super::super::behaviors::brain::anger::apply_live_neutral_gamerules(
            h.entities_mut(), forgive_dead, universal_anger,
            |s| pinfo.get(s).is_some_and(|x| x.0),
            |mpos, dim| (0..n).filter_map(|s| pinfo[s].1.filter(|&(_, d)| d == dim).map(|(p, _)| (s, dist_sq(mpos, p)))).filter(|&(_, d2)| d2 <= 256.0).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(s, _)| s),
        );
    }

    for (dim, pos, radius) in pending_blasts {
        h.process_tnt_blasts_in(dim, vec![(pos, radius)]);
    }
    for (dim, pos, power) in mob_blasts {
        h.process_mob_blasts_in(dim, vec![pos], power, false);
    }
    for (dim, pos, dangerous) in skull_blasts {
        h.process_mob_blasts_in(dim, vec![pos], 1.0, dangerous);
    }
    for (dim, ep, play_sound) in fx.wither_spawn_explodes {
        if play_sound {
            let bp = BlockPos::new(ep[0].floor() as i32, ep[1].floor() as i32, ep[2].floor() as i32);
            h.send_level_event_global(super::super::wither::LEVEL_EVENT_BOSS_SPAWN, bp, 0);
        }
        h.process_mob_blasts_in(dim, vec![ep], 7.0, false);
    }
    for (dim, wpos) in fx.wither_break_blocks {
        let bx = wpos[0].floor() as i32;
        let by = wpos[1].floor() as i32;
        let bz = wpos[2].floor() as i32;
        let mut destroyed = false;
        let drop_blocks = h.rule_bool("block_drops");
        let mut drops = Vec::new();
        for y in by..=(by + 3) {
            for z in (bz - 1)..=(bz + 1) {
                for x in (bx - 1)..=(bx + 1) {
                    let st = h.world_block_in(dim, x, y, z);
                    if super::super::wither::can_destroy_state(st) {
                        let bp = BlockPos::new(x, y, z);
                        h.set_block_in(dim, bp, 0);
                        h.send_level_event_chunk_in(dim, 2001, bp, st as i32);
                        if drop_blocks {
                            crate::game::loot::block_drops_into(st, 0, &mut drops);
                            for s in drops.drain(..) {
                                let (at, vel) = crate::item_drops::pop_resource_pos_vel(bp);
                                h.spawn_item_in(dim, at, vel, s, 10);
                            }
                        }
                        destroyed = true;
                    }
                }
            }
        }
        if destroyed {
            h.send_level_event_chunk_in(dim, super::super::wither::LEVEL_EVENT_BLOCK_BREAK, BlockPos::new(bx, by, bz), 0);
        }
    }
}

/// `SkeletonTrapGoal.tick`: untrap & tame triggering horse, strike visual lightning,
/// mount a helmeted enchanted skeleton, and spawn 3 additional skeleton-horse jockeys.
fn trigger_skeleton_trap<H: EffectHost>(h: &mut H, horse_eid: i32) {
    let Some(si) = h.entities().slot_of(horse_eid) else { return };
    let (dim, pos, mut rng) = {
        let e = &mut h.entities_mut().list[si];
        if e.removed {
            return;
        }
        let Kind::Mob(m) = &mut e.kind else { return };
        if !m.skeleton_trap {
            return;
        }
        m.skeleton_trap = false;
        m.tamed = true;
        m.baby_age = 0;
        (e.dim, e.pos, m.rng)
    };
    h.entities_mut().extra.push((horse_eid, out::frame(out::Meta::new(horse_eid).byte(18, 0x02).finish())));
    h.spawn_lightning_bolt(dim, pos, true);

    let inh = h.chunk_inhabited_time(dim, pos[0].floor() as i32, pos[2].floor() as i32);
    let diff = super::finalize::DifficultyInstance::new(h.difficulty(), h.day_time(), inh);
    let ents = &rine_data::get().entities;
    let Some(skel_ty) = ents.id("skeleton").map(|v| v as u16) else { return };
    let Some(horse_ty) = ents.id("skeleton_horse").map(|v| v as u16) else { return };

    let spawn_trap_skeleton = |h: &mut H, rng: &mut u64| -> i32 {
        let seid = h.spawn_mob_in_dim(dim, skel_ty, pos);
        if let Some(ssi) = h.entities().slot_of(seid) {
            if let Kind::Mob(sm) = &mut h.entities_mut().list[ssi].kind {
                let _ = super::finalize::finalize_mob_spawn(sm, 0, diff, false, 0);
                sm.hurt_cooldown = 60;
                sm.persistence_required = true;
                let mut eq = sm.equip.take().unwrap_or_else(|| Box::new(super::equip::MobEquip::default()));
                if eq.slots[super::equip::SLOT_HEAD].is_empty() {
                    if let Some(helm) = rine_data::get().items.by_name("iron_helmet") {
                        eq.set_slot(super::equip::SLOT_HEAD, Stack::new(helm.id, 1));
                    }
                }
                super::finalize::enchant_spawned_stack(&mut eq.slots[super::equip::SLOT_MAINHAND], super::equip::SLOT_MAINHAND, diff, rng);
                super::finalize::enchant_spawned_stack(&mut eq.slots[super::equip::SLOT_HEAD], super::equip::SLOT_HEAD, diff, rng);
                eq.dirty_mask = 0;
                sm.equip = Some(eq);
            }
        }
        seid
    };

    let rider0 = spawn_trap_skeleton(h, &mut rng);
    mount_entity(h.entities_mut(), |_| false, rider0, horse_eid);

    for _ in 0..3 {
        let heid = h.spawn_mob_in_dim(dim, horse_ty, pos);
        if let Some(hsi) = h.entities().slot_of(heid) {
            let tri = |r: &mut u64| -> f64 {
                let a = super::super::mobs::next_f64(r);
                let b = super::super::mobs::next_f64(r);
                1.1485 * (a - b)
            };
            let vx = tri(&mut rng);
            let vz = tri(&mut rng);
            let he = &mut h.entities_mut().list[hsi];
            he.vel[0] += vx;
            he.vel[2] += vz;
            if let Kind::Mob(hm) = &mut he.kind {
                let _ = super::finalize::finalize_mob_spawn(hm, 0, diff, false, 0);
                hm.hurt_cooldown = 60;
                hm.persistence_required = true;
                hm.tamed = true;
                hm.baby_age = 0;
            }
        }
        let rider = spawn_trap_skeleton(h, &mut rng);
        mount_entity(h.entities_mut(), |_| false, rider, heid);
    }
    if let Some(si) = h.entities().slot_of(horse_eid) {
        if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
            m.rng = rng;
        }
    }
}

pub fn hurt_mob_by_eid<H: EffectHost>(h: &mut H, eid: i32, dmg: f32, cause: &'static str, attacker_eid: Option<i32>, from_pos: Option<[f64; 3]>) {
    if let Some(idx) = h.entities().slot_of(eid) {
        hurt_mob_by_idx(h, idx, dmg, cause, attacker_eid.unwrap_or(0), from_pos);
    }
}

/// Vanilla `WitherSkull.onHitEntity`: owner heals 5.0 HP when a skull kills its target.
fn heal_wither_skull_owner<H: EffectHost>(h: &mut H, owner_eid: i32) {
    if owner_eid == 0 {
        return;
    }
    if let Some(pslot) = h.player_slot_of(owner_eid) {
        h.heal_player(pslot, 5.0);
        return;
    }
    if let Some(si) = h.entities().slot_of(owner_eid) {
        if let Some(e) = h.entities_mut().list.get_mut(si) {
            if let Kind::Mob(m) = &mut e.kind {
                if !m.dead && m.health > 0.0 {
                    m.health = (m.health + 5.0).min(m.max_health);
                }
            }
        }
    }
}

/// Vanilla `LivingEntity.createWitherRose`: plants `wither_rose` if air & valid ground & `mob_griefing`,
/// otherwise drops 1 `wither_rose` item entity.
fn create_wither_rose<H: EffectHost>(h: &mut H, dim: rine_world::DimensionId, pos: [f64; 3]) {
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    let mut planted = false;
    if h.rule_bool("mob_griefing") {
        let at_st = h.world_block_in(dim, bx, by, bz);
        let below_st = h.world_block_in(dim, bx, by - 1, bz);
        let d = rine_data::get();
        if d.blocks.is_air(at_st) && super::super::wither::wither_rose_can_survive_on(below_st) {
            let rose_st = d.blocks.default_state("minecraft:wither_rose");
            if rose_st != 0 {
                h.set_block_in(dim, BlockPos::new(bx, by, bz), rose_st);
                planted = true;
            }
        }
    }
    if !planted {
        if let Some(it) = rine_data::get().items.by_name("wither_rose") {
            h.spawn_item_in(dim, pos, [0.0, 0.2, 0.0], Stack::new(it.id, 1), 10);
        }
    }
}

pub fn hurt_mob_by_idx<H: EffectHost>(h: &mut H, midx: usize, dmg: f32, cause: &'static str, owner_eid: i32, from_pos: Option<[f64; 3]>) -> bool {
    let shooter_slot = if owner_eid != 0 { h.player_slot_of(owner_eid) } else { None };
    // Vanilla `Creaking.hurtServer`: forward hits on a heart-bound Creaking to its CreakingHeart (spreads resin, blocks damage).
    if !crate::combat_data::bypasses_invulnerability(cause) {
        if let Some((cdim, cpos, ceid)) = h.entities().list.get(midx).and_then(|e| {
            (profile(e.ty).archetype == MobArchetype::Creaking && !e.removed).then_some((e.dim, e.pos, e.eid))
        }) {
            if h.on_creaking_hurt_in(cdim, cpos, ceid) {
                h.sound_near_dim(cdim, "minecraft:entity.creaking.sway", 5, cpos, 1.0, 1.0);
                return false;
            }
        }
    }
    // Vanilla `WitherBoss.hurtServer`: immune to damage from another WitherBoss or `#minecraft:wither_friends`.
    if owner_eid != 0
        && h.entities().list.get(midx).is_some_and(|e| profile(e.ty).archetype == MobArchetype::WitherBoss)
        && h.entities().get(owner_eid).is_some_and(|src| {
            profile(src.ty).archetype == MobArchetype::WitherBoss || super::super::wither::is_wither_friend(src.ty)
        })
    {
        return false;
    }
    let tick_now = h.tick_now();
    let mid_opt = h.entities().list.get(midx).map(|e| e.eid);
    let inv = mid_opt.is_some_and(|id| h.is_invulnerable(id));
    let Some((mid, mdim, mty, mpos, mut rng_seed, on_fire, slime_sz, res)) = h.entities_mut().list.get_mut(midx).and_then(|e| {
        if e.removed {
            return None;
        }
        let (mid, mdim, mty, mpos, on_g) = (e.eid, e.dim, e.ty, e.pos, e.on_ground);
        let mut v = e.vel;
        let Kind::Mob(mob) = &mut e.kind else { return None };
        let (on_fire, slime_sz) = (mob.fire_ticks > 0, mob.slime_size);
        let res = super::super::hurt_mob(mob, mpos, &mut v, on_g, inv, dmg, cause, shooter_slot, from_pos, tick_now);
        e.vel = v;
        Some((mid, mdim, mty, mpos, mob.rng, on_fire, slime_sz, res))
    }) else {
        return false;
    };
    if res.applied && res.took_full {
        h.broadcast_entity_damage(mid, cause, (owner_eid != 0).then_some(owner_eid));
        h.entities_mut().extra.push((mid, out::frame(out::entity_motion(mid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
    }
    if res.squirt_ink {
        emit_squid_ink_fx(h, mid, mty, mpos);
    }
    if res.infested_silverfish > 0 {
        super::potion_fx::spawn_infested_silverfish(h, mdim, mpos, res.infested_silverfish, &mut rng_seed);
    }
    if res.died {
        handle_mob_death(h, mid, mty, mpos, &mut rng_seed, on_fire, shooter_slot.is_some(), slime_sz);
    }
    res.applied
}

/// Vanilla `Enchantments.THORNS` (`POST_ATTACK` victim->attacker) for a mob victim.
pub fn trigger_mob_thorns<H: EffectHost>(h: &mut H, victim_eid: i32, attacker_eid: i32) {
    if victim_eid == 0 || attacker_eid == 0 || victim_eid == attacker_eid {
        return;
    }
    let Some(v_idx) = h.entities().slot_of(victim_eid) else { return };
    let mut total_dmg = 0.0_f32;
    let mut vpos = [0.0; 3];
    let mut equip_pkt: Option<bytes::BytesMut> = None;
    let mut break_evs: [Option<i8>; 6] = [None; 6];
    if let Some(e) = h.entities_mut().list.get_mut(v_idx) {
        if e.removed {
            return;
        }
        vpos = e.pos;
        if let Kind::Mob(mob) = &mut e.kind {
            if let Some(eq) = mob.equip.as_deref_mut() {
                for slot in 0..6 {
                    let lvl = crate::combat_data::stack_enchants(&eq.slots[slot]).thorns();
                    if let Some(tdmg) = crate::combat_data::roll_thorns(lvl, &mut mob.rng) {
                        total_dmg += tdmg;
                        break_evs[slot] = super::equip::wear_mob_slot(eq, slot, 2, &mut mob.rng);
                    }
                }
                equip_pkt = super::equip::take_dirty_equipment_packet(victim_eid, eq);
            }
        }
    }
    if let Some(pkt) = equip_pkt {
        h.entities_mut().extra.push((victim_eid, out::frame(pkt)));
    }
    for ev in break_evs.into_iter().flatten() {
        h.entities_mut().extra.push((victim_eid, out::frame(out::entity_event(victim_eid, ev))));
    }
    if total_dmg <= 0.0 {
        return;
    }
    if let Some(pslot) = h.player_slot_of(attacker_eid) {
        h.damage_player_from_thorns(pslot, total_dmg, victim_eid, vpos);
    } else if let Some(a_idx) = h.entities().slot_of(attacker_eid) {
        hurt_mob_by_idx(h, a_idx, total_dmg, "thorns", victim_eid, Some(vpos));
    }
}

/// Vanilla `Guardian.hurtServer`: reflects 2.0 thorns damage when spikes are extended (`!isMoving`).
pub fn trigger_guardian_thorns<H: EffectHost>(h: &mut H, victim_eid: i32, attacker_eid: i32) {
    if victim_eid == 0 || attacker_eid == 0 || victim_eid == attacker_eid { return; }
    let Some(v_idx) = h.entities().slot_of(victim_eid) else { return };
    let Some(vpos) = h.entities_mut().list.get_mut(v_idx).and_then(|e| {
        if e.removed { return None; }
        let Kind::Mob(mob) = &mut e.kind else { return None };
        mob.on_guardian_hurt().then_some(e.pos)
    }) else { return };
    if let Some(pslot) = h.player_slot_of(attacker_eid) { h.damage_player_from_thorns(pslot, 2.0, victim_eid, vpos); }
    else if let Some(a_idx) = h.entities().slot_of(attacker_eid) { hurt_mob_by_idx(h, a_idx, 2.0, "thorns", victim_eid, Some(vpos)); }
}

fn emit_squid_ink_fx<H: EffectHost>(h: &mut H, eid: i32, ty: u16, pos: [f64; 3]) {
    let dim = h.entities().get(eid).map_or(rine_world::DimensionId::Overworld, |e| e.dim);
    let is_glow = rine_data::get().entities.list.get(ty as usize).is_some_and(|e| e.name == "glow_squid");
    h.sound_near_dim(dim, if is_glow { "minecraft:entity.glow_squid.squirt" } else { "minecraft:entity.squid.squirt" }, 6, pos, 0.4, 1.0);
    let pname = if is_glow { "minecraft:glow_squid_ink" } else { "minecraft:squid_ink" };
    if let Some(pid) = rine_data::get().registries.id("minecraft:particle_type", pname) {
        h.entities_mut().extra.push((eid, out::frame(out::level_particles(pid, false, [pos[0], pos[1] + 0.5, pos[2]], [0.35, 0.35, 0.35], 0.1, 30))));
    }
}

/// Mounts `rider_eid` onto `vehicle_eid`, broadcasting `ClientboundSetPassengersPacket`.
pub fn mount_entity(entities: &mut Entities, is_player: impl Fn(i32) -> bool, rider_eid: i32, vehicle_eid: i32) -> bool {
    if rider_eid == vehicle_eid || (entities.slot_of(vehicle_eid).is_none() && !is_player(vehicle_eid)) {
        return false;
    }
    dismount_entity(entities, rider_eid);
    if let Some(si) = entities.slot_of(rider_eid) { entities.list[si].vehicle_eid = vehicle_eid; }
    let list = entities.passengers.entry(vehicle_eid).or_default();
    if !list.contains(&rider_eid) { list.push(rider_eid); }
    let pkt = out::frame(set_passengers_packet(vehicle_eid, list));
    entities.extra.push((vehicle_eid, pkt));
    true
}

/// Dismounts `rider_eid` from its current vehicle, broadcasting updated `ClientboundSetPassengersPacket`.
pub fn dismount_entity(entities: &mut Entities, rider_eid: i32) -> bool {
    let mut prev_v = 0i32;
    if let Some(si) = entities.slot_of(rider_eid) {
        prev_v = entities.list[si].vehicle_eid;
        entities.list[si].vehicle_eid = 0;
    }
    if prev_v == 0 {
        prev_v = entities.passengers.iter().find(|(_, ps)| ps.contains(&rider_eid)).map_or(0, |(&v, _)| v);
    }
    if prev_v == 0 { return false; }
    if let Some(list) = entities.passengers.get_mut(&prev_v) {
        list.retain(|&p| p != rider_eid);
        let pkt = out::frame(set_passengers_packet(prev_v, list));
        entities.extra.push((prev_v, pkt));
        if list.is_empty() { entities.passengers.remove(&prev_v); }
    }
    true
}

fn eject_all_passengers(entities: &mut Entities, vehicle_eid: i32) {
    if let Some(ps) = entities.passengers.remove(&vehicle_eid) {
        for pid in ps {
            if let Some(si) = entities.slot_of(pid) { entities.list[si].vehicle_eid = 0; }
        }
        entities.extra.push((vehicle_eid, out::frame(set_passengers_packet(vehicle_eid, &[]))));
    }
}

/// Keeps all mounted passengers positioned on their vehicles + auto-picks up colliding mobs into empty boats/minecarts.
fn sync_vehicle_passengers<H: EffectHost>(h: &mut H, spatial_grid: &MobSpatialGrid) {
    let mut mounts: Vec<(i32, i32)> = Vec::new();
    {
        let ents = h.entities();
        for e in &ents.list {
            if e.removed {
                continue;
            }
            let max_p = match e.kind {
                Kind::Boat(b) => if b.has_chest { 1 } else { 2 },
                Kind::Minecart(mc) if mc.kind == MinecartKind::Rideable => 1,
                _ => continue,
            };
            if ents.passengers.get(&e.eid).map_or(0, Vec::len) >= max_p {
                continue;
            }
            if let Some((snap, _)) = spatial_grid.nearest_matching(e.dim, e.pos, 1.0, u64::MAX, 0, e.eid, None) {
                if let Some(ent) = ents.list.get(snap.ent_idx as usize) {
                    let cur = ents.passengers.get(&e.eid).map_or(0, Vec::len);
                    let (vw, rw) = (e.size().0, ent.size().0);
                    if !ent.removed && ent.vehicle_eid == 0 && super::riding::can_add_passenger_by_ty(e.ty, vw, matches!(e.kind, Kind::Boat(b) if b.has_chest), rw, false, cur) {
                        mounts.push((snap.eid, e.eid));
                    }
                }
            }
        }
    }
    for (rider, vehicle) in mounts {
        let _ = mount_entity(h.entities_mut(), |_| false, rider, vehicle);
    }

    if h.entities().passengers.is_empty() {
        return;
    }
    let keys: Vec<i32> = h.entities().passengers.keys().copied().collect();
    for veid in keys {
        let (vpos, vyaw, vty, has_chest) = if let Some(e) = h.entities().get(veid) {
            if e.removed {
                eject_all_passengers(h.entities_mut(), veid);
                continue;
            }
            (e.pos, e.rot[0], e.ty, matches!(e.kind, Kind::Boat(b) if b.has_chest))
        } else if let Some(ps) = h.player_slot_of(veid) {
            h.player_pose_if_alive(ps).map_or(([0.0; 3], 0.0, u16::MAX, false), |(p, y, _)| (p, y, u16::MAX, false))
        } else {
            eject_all_passengers(h.entities_mut(), veid);
            continue;
        };
        let Some(ps) = h.entities().passengers.get(&veid).cloned() else { continue };
        super::effects_extra::apply_nautilus_rider_breath(h, vty, &ps);
        let total = ps.len();
        for (idx, pid) in ps.iter().copied().enumerate() {
            if let Some(si) = h.entities().slot_of(pid) {
                if h.entities().list[si].removed {
                    dismount_entity(h.entities_mut(), pid);
                } else {
                    let off = super::riding::passenger_seat_offset_by_ty(vty, vyaw, idx, total, has_chest);
                    let re: &mut Ent = &mut h.entities_mut().list[si];
                    re.pos = [vpos[0] + off[0], vpos[1] + off[1], vpos[2] + off[2]];
                    re.vel = [0.0; 3];
                    re.on_ground = true;
                }
            }
        }
    }
}

/// Encodes `ClientboundSetPassengersPacket` (`GameProtocols.java:275`).
fn set_passengers_packet(vehicle_eid: i32, passengers: &[i32]) -> bytes::BytesMut {
    use rine_protocol::Writer;
    let mut w = bytes::BytesMut::with_capacity(16 + passengers.len() * 5);
    w.w_varint(rine_protocol::ids::play::C_SET_PASSENGERS); w.w_varint(vehicle_eid); w.w_varint(passengers.len() as i32);
    for &p in passengers { w.w_varint(p); }
    w
}
