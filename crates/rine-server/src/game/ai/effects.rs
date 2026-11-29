//! Main-thread deterministic side-effect dispatcher for mobs, projectiles, vehicles,
//! utility entities, and passenger/riding mechanics.
//!
//! Uses zero-cost static dependency inversion (`EffectHost`) so this module never
//! depends on `Game` or sibling gameplay modules, preserving a strict DAG.

use super::misc_ent::{UtilityKind, UtilityTickOut};
use super::mobs::{next_int, profile, MobArchetype, ROLE_SHULKER};
use super::sense::{dist_sq, MobTarget, ProjectileShot};
use super::spatial::MobSpatialGrid;
use super::vehicle::MinecartKind;
use crate::game::entity::{rand_f64, Ent, Entities, Kind};
use crate::game::projectile::{ArrowKind, HurtingProjHit, HurtingProjKind, SpecialProjKind, SpecialProjOut, ThrowableHit, ThrowableKind};
use crate::out;
use crate::stack::Stack;
use rine_protocol::BlockPos;
use std::sync::OnceLock;
use uuid::Uuid;

/// Static zero-cost host interface implemented by `Game` in `entity.rs`.
pub trait EffectHost {
    fn entities(&self) -> &Entities;
    fn entities_mut(&mut self) -> &mut Entities;
    fn alloc_eid(&mut self) -> i32;
    fn tick_now(&self) -> u64;
    fn difficulty(&self) -> u8;
    fn rule_bool(&self, name: &str) -> bool;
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
    fn teleport_player(&mut self, slot: usize, pos: [f64; 3], yaw: f32, pitch: f32);
    fn damage_player(&mut self, slot: usize, dmg: f32, cause: &'static str);
    fn damage_player_from_mob(&mut self, slot: usize, dmg: f32, mob_eid: i32, mob_pos: [f64; 3]);
    fn damage_player_from_proj(&mut self, slot: usize, dmg: f32, owner_eid: i32, pos: [f64; 3]);
    fn spawn_mob_at(&mut self, ty: u16, pos: [f64; 3]) -> i32;
    fn spawn_item_at(&mut self, pos: [f64; 3], vel: [f64; 3], stack: Stack, pickup_delay: i32);
    fn spawn_xp_at(&mut self, pos: [f64; 3], amount: i32, seed: u64);
    fn process_blasts(&mut self, blasts: Vec<[f64; 3]>);
    fn boost_player_elytra(&mut self, slot: usize);
    fn knock_player(&mut self, slot: usize, dv: [f64; 3]);
    fn apply_splash_effect_player(&mut self, slot: usize, effect_code: u8, mult: f32);
    fn send_entity_event_to_player(&mut self, slot: usize, eid: i32, ev: i8);
}

/// Collected side effects from parallel entity ticking, drained deterministically on main thread.
#[derive(Default)]
pub struct EntityFx {
    pub explode: Vec<[f64; 3]>,
    pub land: Vec<(BlockPos, u16, i32)>,
    pub path_reqs: Vec<super::pathfind::PathRequest>,
    pub mob_attacks_player: Vec<(usize, f32, i32, [f64; 3])>,
    pub mob_attacks_mob: Vec<(i32, f32, f32, i32, [f64; 3])>,
    pub shots: Vec<(i32, ProjectileShot)>,
    pub eat_blocks: Vec<(i32, [i32; 3], u8)>,
    pub trample_eggs: Vec<[i32; 3]>,
    pub lay_eggs: Vec<[f64; 3]>,
    pub summon_golems: Vec<[f64; 3]>,
    pub place_snow: Vec<[i32; 3]>,
    pub alert_others: Vec<(i32, [f64; 3], u64, MobTarget)>,
    pub arrow_hits_player: Vec<(usize, f32, ArrowKind, i32, [f64; 3])>,
    pub arrow_hits_mob: Vec<(usize, f32, ArrowKind, i32, [f64; 3], [f64; 3])>,
    pub arrow_block_hits: Vec<[f64; 3]>,
    pub throwable_hits: Vec<ThrowableHit>,
    pub hurting_hits: Vec<HurtingProjHit>,
    pub special_outs: Vec<SpecialProjOut>,
    pub utility_outs: Vec<UtilityTickOut>,
    pub hopper_carts: Vec<(i32, [f64; 3])>,
    pub eject_vehicles: Vec<i32>,
    pub deaths: Vec<(i32, u16, [f64; 3], u64, bool, bool, u8)>,
    pub poofs: Vec<i32>,
    pub hurt_events: Vec<(i32, &'static str)>,
    pub meta_frames: Vec<(i32, bytes::Bytes)>,
    pub sounds: Vec<(&'static str, i32, [f64; 3], f32, f32)>,
}

impl EntityFx {
    pub fn merge(mut self, b: Self) -> Self {
        self.explode.extend(b.explode);
        self.land.extend(b.land);
        self.path_reqs.extend(b.path_reqs);
        self.mob_attacks_player.extend(b.mob_attacks_player);
        self.mob_attacks_mob.extend(b.mob_attacks_mob);
        self.shots.extend(b.shots);
        self.eat_blocks.extend(b.eat_blocks);
        self.trample_eggs.extend(b.trample_eggs);
        self.lay_eggs.extend(b.lay_eggs);
        self.summon_golems.extend(b.summon_golems);
        self.place_snow.extend(b.place_snow);
        self.alert_others.extend(b.alert_others);
        self.arrow_hits_player.extend(b.arrow_hits_player);
        self.arrow_hits_mob.extend(b.arrow_hits_mob);
        self.arrow_block_hits.extend(b.arrow_block_hits);
        self.throwable_hits.extend(b.throwable_hits);
        self.hurting_hits.extend(b.hurting_hits);
        self.special_outs.extend(b.special_outs);
        self.utility_outs.extend(b.utility_outs);
        self.hopper_carts.extend(b.hopper_carts);
        self.eject_vehicles.extend(b.eject_vehicles);
        self.deaths.extend(b.deaths);
        self.poofs.extend(b.poofs);
        self.hurt_events.extend(b.hurt_events);
        self.meta_frames.extend(b.meta_frames);
        self.sounds.extend(b.sounds);
        self
    }
}

fn spawn_arrow_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], damage: f32, pickup: u8, crit: bool, kind: ArrowKind) {
    let eid = h.alloc_eid();
    let ents = &rine_data::get().entities;
    let name = match kind {
        ArrowKind::Normal => "arrow",
        ArrowKind::Spectral => "spectral_arrow",
        ArrowKind::Trident => "trident",
    };
    let ty = ents.id(name).map_or(0, |v| v as u16);
    let horiz = (vel[0] * vel[0] + vel[2] * vel[2]).sqrt();
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::Arrow { kind, owner_eid, damage, in_ground: false, in_ground_time: 0, pickup, crit }, pos, vel);
    e.rot = [vel[0].atan2(vel[2]).to_degrees() as f32, vel[1].atan2(horiz).to_degrees() as f32];
    e.spawn_data = owner_eid;
    h.entities_mut().spawn(e);
}

fn spawn_throwable_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], kind: ThrowableKind) {
    let eid = h.alloc_eid();
    let name = match kind {
        ThrowableKind::Snowball => "snowball",
        ThrowableKind::Egg => "egg",
        ThrowableKind::EnderPearl => "ender_pearl",
        ThrowableKind::ExperienceBottle => "experience_bottle",
        ThrowableKind::SplashPotion { .. } => "splash_potion",
        ThrowableKind::LingeringPotion { .. } => "lingering_potion",
        ThrowableKind::LlamaSpit => "llama_spit",
    };
    let ty = rine_data::get().entities.id(name).map_or(0, |v| v as u16);
    let mut e = Ent::new(eid, Uuid::new_v4(), ty, Kind::Throwable { kind, owner_eid }, pos, vel);
    e.spawn_data = owner_eid;
    h.entities_mut().spawn(e);
}

fn spawn_hurting_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], kind: HurtingProjKind) {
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
    e.spawn_data = owner_eid;
    h.entities_mut().spawn(e);
}

fn spawn_special_ent<H: EffectHost>(h: &mut H, owner_eid: i32, pos: [f64; 3], vel: [f64; 3], kind: SpecialProjKind) {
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
fn handle_slime_split<H: EffectHost>(h: &mut H, ty: u16, pos: [f64; 3], slime_size: u8, rng: &mut u64) {
    if slime_size <= 1 || profile(ty).archetype != MobArchetype::Slime {
        return;
    }
    let child_size = slime_size / 2;
    let count = 2 + next_int(rng, 3);
    for i in 0..count {
        let ox = (((i % 2) as f64) - 0.5) * (slime_size as f64) * 0.25;
        let oz = (((i / 2) as f64) - 0.5) * (slime_size as f64) * 0.25;
        let cid = h.spawn_mob_at(ty, [pos[0] + ox, pos[1] + 0.5, pos[2] + oz]);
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
    h.entities_mut().extra.push((eid, out::frame(out::entity_event(eid, 3))));
    if h.rule_bool("mob_drops") {
        for st in super::mob_drops_ctx(ty, seed, on_fire, killed_by_player, slime_size) {
            h.spawn_item_at(
                [pos[0], pos[1] + 0.5, pos[2]],
                [(rand_f64(*seed) - 0.5) * 0.2, 0.2, (rand_f64(*seed ^ 1) - 0.5) * 0.2],
                st,
                10,
            );
        }
        if killed_by_player {
            let xp = crate::combat_data::mob_xp_drop(ty, *seed);
            if xp > 0 {
                h.spawn_xp_at(pos, xp, *seed);
            }
        }
    }
    handle_slime_split(h, ty, pos, slime_size, seed);
}

/// Applies all mob, projectile, utility, and vehicle side effects collected in `EntityFx`.
pub fn apply_all_fx<H: EffectHost>(h: &mut H, fx: EntityFx, spatial_grid: &MobSpatialGrid) {
    if !fx.meta_frames.is_empty() {
        h.entities_mut().extra.extend(fx.meta_frames);
    }
    for (sound, cat, pos, vol, pitch) in fx.sounds {
        h.sound_near(sound, cat, pos, vol, pitch);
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
        h.damage_player_from_mob(pslot, dmg, meid, mpos);
    }

    // Mob-vs-mob melee attacks
    for (target_eid, dmg, up_launch, attacker_eid, attacker_pos) in fx.mob_attacks_mob {
        let attacker_ty = h.entities().get(attacker_eid).map(|e| e.ty);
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
            let res = super::hurt_mob(mob, pos, &mut v, on_g, inv, dmg, "mob_attack", None, Some(attacker_pos), tick_now);
            if res.applied {
                mob.last_hurt_by = Some(MobTarget::Mob(attacker_eid));
                mob.last_hurt_by_timestamp = tick_now as i32;
                if up_launch > 0.0 {
                    let kb_scale = (1.0 - profile(ty).knockback_resistance as f64).max(0.0);
                    v[1] += (up_launch as f64) * kb_scale;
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
            if res.died {
                if attacker_ty.is_some_and(|at| profile(at).archetype == MobArchetype::Frog) && slime_sz <= 1 {
                    let tname = rine_data::get().entities.list.get(ty as usize).map_or("", |t| t.name.as_str());
                    if tname == "magma_cube" {
                        if let Some(fl) = rine_data::get().items.by_name("ochre_froglight") {
                            h.spawn_item_at([pos[0], pos[1] + 0.3, pos[2]], [0.0, 0.2, 0.0], Stack::new(fl.id, 1), 10);
                        }
                    }
                }
                handle_mob_death(h, target_eid, ty, pos, &mut seed, on_fire, false, slime_sz);
            }
        }
    }

    // AlertOthers propagation (Zombified Piglin, Wolf, Bee, Silverfish, Piglin, Illager, IronGolem)
    for (source_eid, pos, alert_mask, target) in fx.alert_others {
        let mut peer_eids = Vec::new();
        spatial_grid.for_each_in_radius(pos, 24.0, alert_mask, source_eid, |s, _| peer_eids.push(s.eid));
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
        match shot {
            ProjectileShot::Arrow { start, vel, damage } => {
                spawn_arrow_ent(h, shooter_eid, start, vel, damage, 2, false, ArrowKind::Normal);
                h.sound_near("minecraft:entity.skeleton.shoot", 7, start, 1.0, 1.0);
            }
            ProjectileShot::Snowball { start, vel } => spawn_throwable_ent(h, shooter_eid, start, vel, ThrowableKind::Snowball),
            ProjectileShot::SmallFireball { start, vel } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::SmallFireball),
            ProjectileShot::LargeFireball { start, vel, power } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::LargeFireball { power }),
            ProjectileShot::DragonFireball { start, vel } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::DragonFireball),
            ProjectileShot::WitherSkull { start, vel, dangerous } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::WitherSkull { dangerous }),
            ProjectileShot::BreezeWindCharge { start, vel } => spawn_hurting_ent(h, shooter_eid, start, vel, HurtingProjKind::BreezeWindCharge),
            ProjectileShot::ShulkerBullet { start, target_player, target_mob } => {
                spawn_special_ent(h, shooter_eid, start, [0.0, 0.1, 0.0], SpecialProjKind::ShulkerBullet { target_player, target_mob });
            }
            ProjectileShot::LlamaSpit { start, vel } => spawn_throwable_ent(h, shooter_eid, start, vel, ThrowableKind::LlamaSpit),
            ProjectileShot::SplashPotion { start, vel, effect } => spawn_throwable_ent(h, shooter_eid, start, vel, ThrowableKind::SplashPotion { effect }),
            ProjectileShot::EvokerFangs { pos } => {
                spawn_special_ent(h, shooter_eid, pos, [0.0; 3], SpecialProjKind::EvokerFangs { warmup: 0, life: 22, sent_event: false });
            }
            ProjectileShot::SummonVex { pos } => {
                if let Some(vex_ty) = ents.id("vex") {
                    h.spawn_mob_at(vex_ty as u16, pos);
                }
            }
            ProjectileShot::SonicBoom { target_player, target_mob, damage }
            | ProjectileShot::GuardianLaser { target_player, target_mob, damage } => {
                if let Some(pslot) = target_player {
                    let s_pos = h.entities().get(shooter_eid).map_or([0.0; 3], |e| e.pos);
                    h.damage_player_from_mob(pslot, damage, shooter_eid, s_pos);
                } else if let Some(meid) = target_mob {
                    hurt_mob_by_eid(h, meid, damage, "magic", Some(shooter_eid), None);
                }
            }
        }
    }

    // Sheep EatBlockGoal -> Observer Wool Farm, Turtle Egg trample, Snow Golem trail
    if h.rule_bool("mob_griefing") {
        static DIRT_ST: OnceLock<u16> = OnceLock::new();
        let dirt = *DIRT_ST.get_or_init(|| rine_data::get().blocks.default_state("dirt"));
        for (eid, bp, kind) in fx.eat_blocks {
            let pos = BlockPos::new(bp[0], bp[1], bp[2]);
            h.entities_mut().extra.push((eid, out::frame(out::entity_event(eid, 10))));
            h.set_block(pos, if kind == 1 { 0 } else { dirt });
        }
        for bp in fx.trample_eggs {
            let pos = BlockPos::new(bp[0], bp[1], bp[2]);
            let st = h.world_block(pos.x, pos.y, pos.z);
            let b = &rine_data::get().blocks;
            let eggs: u8 = b.get_prop(st, "eggs").and_then(|s| s.parse().ok()).unwrap_or(1);
            let next_st = match eggs {
                4 => b.with_prop(st, "eggs", "3").unwrap_or(0),
                3 => b.with_prop(st, "eggs", "2").unwrap_or(0),
                2 => b.with_prop(st, "eggs", "1").unwrap_or(0),
                _ => 0,
            };
            h.set_block(pos, next_st);
        }
        static SNOW_ST: OnceLock<u16> = OnceLock::new();
        let snow = *SNOW_ST.get_or_init(|| rine_data::get().blocks.default_state("snow"));
        for bp in fx.place_snow {
            let pos = BlockPos::new(bp[0], bp[1], bp[2]);
            if h.world_block(pos.x, pos.y, pos.z) == 0 {
                h.set_block(pos, snow);
            }
        }
    }

    // Chicken egg laying
    if !fx.lay_eggs.is_empty() {
        static EGG_ITEM: OnceLock<u32> = OnceLock::new();
        let egg_id = *EGG_ITEM.get_or_init(|| rine_data::get().items.by_name("egg").map_or(0, |i| i.id));
        if egg_id != 0 {
            for pos in fx.lay_eggs {
                h.spawn_item_at([pos[0], pos[1] + 0.2, pos[2]], [0.0, 0.1, 0.0], Stack::new(egg_id, 1), 10);
                h.sound_near("minecraft:entity.chicken.egg", 7, pos, 1.0, 1.0);
            }
        }
    }

    // Villager panic Iron Golem summoning (Vanilla Iron Farm!)
    if !fx.summon_golems.is_empty() {
        if let Some(ig_ty) = ents.id("iron_golem") {
            let mut rng = h.tick_now().wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
            for origin in fx.summon_golems {
                let (ox, oy, oz) = (origin[0].floor() as i32, origin[1].floor() as i32, origin[2].floor() as i32);
                'attempt: for _ in 0..10 {
                    let sx = ox + next_int(&mut rng, 17) - 8;
                    let sz = oz + next_int(&mut rng, 17) - 8;
                    for dy in (-6..=6).rev() {
                        let sy = oy + dy;
                        if h.world_block(sx, sy - 1, sz) != 0
                            && h.world_block(sx, sy, sz) == 0
                            && h.world_block(sx, sy + 1, sz) == 0
                            && h.world_block(sx, sy + 2, sz) == 0
                        {
                            h.spawn_mob_at(ig_ty as u16, [sx as f64 + 0.5, sy as f64, sz as f64 + 0.5]);
                            break 'attempt;
                        }
                    }
                }
            }
        }
    }

    // Arrow hits
    for (pslot, dmg, _kind, owner_eid, pos) in fx.arrow_hits_player {
        h.damage_player_from_proj(pslot, dmg, owner_eid, pos);
        h.sound_near("minecraft:entity.arrow.hit_player", 0, pos, 1.0, 1.2);
    }
    for (midx, dmg, _kind, owner_eid, pos, _vel) in fx.arrow_hits_mob {
        let deflected = h.entities().list.get(midx).is_some_and(|e| {
            if let Kind::Mob(mob) = &e.kind {
                let arch = profile(e.ty).archetype;
                (arch == MobArchetype::WitherBoss && mob.health <= mob.max_health * 0.5) || arch == MobArchetype::Breeze
            } else {
                false
            }
        });
        if !deflected {
            hurt_mob_by_idx(h, midx, dmg, "arrow", owner_eid, Some(pos));
        }
        h.sound_near("minecraft:entity.arrow.hit", 0, pos, 1.0, 1.2);
    }
    for pos in fx.arrow_block_hits {
        h.sound_near("minecraft:entity.arrow.hit", 0, pos, 1.0, 1.2);
    }

    // Throwable hits
    let blaze_ty = ents.id("blaze").map_or(u16::MAX, |v| v as u16);
    let chicken_ty = ents.id("chicken").map_or(0, |v| v as u16);
    let endermite_ty = ents.id("endermite").map_or(0, |v| v as u16);
    for hit in fx.throwable_hits {
        match hit.kind {
            ThrowableKind::Snowball => {
                h.entities_mut().extra.push((hit.eid, out::frame(out::entity_event(hit.eid, 3))));
                if let Some(midx) = hit.hit_mob {
                    let dmg = if h.entities().list.get(midx).is_some_and(|e| e.ty == blaze_ty) { 3.0 } else { 0.0 };
                    hurt_mob_by_idx(h, midx, dmg, "thrown", hit.owner_eid, Some(hit.hit_pos));
                }
            }
            ThrowableKind::Egg => {
                h.entities_mut().extra.push((hit.eid, out::frame(out::entity_event(hit.eid, 3))));
                if (hit.seed % 8) == 0 && chicken_ty != 0 {
                    let count = if ((hit.seed >> 3) % 32) == 0 { 4 } else { 1 };
                    for _ in 0..count {
                        let cid = h.spawn_mob_at(chicken_ty, hit.hit_pos);
                        if let Some(si) = h.entities().slot_of(cid) {
                            if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                                m.is_baby = true;
                                m.baby_age = -24000;
                            }
                        }
                    }
                }
            }
            ThrowableKind::EnderPearl => {
                let Some(owner_slot) = h.player_slot_of(hit.owner_eid) else { continue };
                let Some((pre_pos, yaw, pitch)) = h.player_pose_if_alive(owner_slot) else { continue };
                h.teleport_player(owner_slot, hit.old_pos, yaw, pitch);
                h.sound_near("minecraft:entity.player.teleport", 7, hit.old_pos, 1.0, 1.0);
                if rand_f64(hit.seed) < 0.05 && h.rule_bool("spawn_mobs") && h.difficulty() > 0 && endermite_ty != 0 {
                    h.spawn_mob_at(endermite_ty, pre_pos);
                }
                h.damage_player(owner_slot, 5.0, "ender_pearl");
            }
            ThrowableKind::ExperienceBottle => {
                let xp = 3 + ((hit.seed % 5) as i32) + (((hit.seed >> 4) % 5) as i32);
                h.spawn_xp_at(hit.hit_pos, xp, hit.seed);
                let bp = BlockPos::new(hit.hit_pos[0].floor() as i32, hit.hit_pos[1].floor() as i32, hit.hit_pos[2].floor() as i32);
                h.send_level_event_chunk(2002, bp, 0x385DC6);
                h.sound_near("minecraft:entity.splash_potion.break", 7, hit.hit_pos, 1.0, 1.0);
            }
            ThrowableKind::SplashPotion { effect } => {
                let bp = BlockPos::new(hit.hit_pos[0].floor() as i32, hit.hit_pos[1].floor() as i32, hit.hit_pos[2].floor() as i32);
                h.send_level_event_chunk(2002, bp, 0x385DC6);
                h.sound_near("minecraft:entity.splash_potion.break", 7, hit.hit_pos, 1.0, 1.0);
                // AoE splash (vanilla 4.0 block radius with distance falloff)
                for pslot in 0..h.player_count() {
                    if let Some(ppos) = h.player_pos_if_vulnerable(pslot) {
                        let d2 = dist_sq(ppos, hit.hit_pos);
                        if d2 < 16.0 {
                            let mult = if hit.hit_player == Some(pslot) { 1.0 } else { (1.0 - (d2.sqrt() / 4.0)) as f32 };
                            if effect == 7 {
                                h.damage_player_from_proj(pslot, (6.0 * mult).max(1.0), hit.owner_eid, hit.hit_pos);
                            } else {
                                h.apply_splash_effect_player(pslot, effect, mult);
                            }
                        }
                    }
                }
                if effect == 7 || effect == 19 {
                    let dmg = if effect == 7 { 6.0 } else { 2.0 };
                    let mut victims = Vec::new();
                    spatial_grid.for_each_in_radius(hit.hit_pos, 4.0, u64::MAX, 0, |s, _| victims.push((s.eid, s.pos)));
                    for (veid, mpos) in victims {
                        let d2 = dist_sq(mpos, hit.hit_pos);
                        if d2 < 16.0 {
                            let mult = (1.0 - (d2.sqrt() / 4.0)) as f32;
                            hurt_mob_by_eid(h, veid, (dmg * mult).max(1.0), "magic", Some(hit.owner_eid), Some(hit.hit_pos));
                        }
                    }
                }
            }
            ThrowableKind::LingeringPotion { effect } => {
                let bp = BlockPos::new(hit.hit_pos[0].floor() as i32, hit.hit_pos[1].floor() as i32, hit.hit_pos[2].floor() as i32);
                h.send_level_event_chunk(2007, bp, 0x385DC6);
                h.sound_near("minecraft:entity.lingering_potion.throw", 7, hit.hit_pos, 1.0, 1.0);
                spawn_utility_ent(
                    h,
                    "area_effect_cloud",
                    hit.hit_pos,
                    UtilityKind::AreaEffectCloud { radius: 3.0, radius_per_tick: -0.005, duration: 600, wait_time: 10, effect_id: effect, amplifier: 0 },
                );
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
    let mut pending_blasts = fx.explode;
    for hit in fx.hurting_hits {
        match hit.kind {
            HurtingProjKind::SmallFireball => {
                if let Some(pslot) = hit.hit_player {
                    h.damage_player_from_proj(pslot, 5.0, hit.owner_eid, hit.hit_pos);
                }
                if let Some(midx) = hit.hit_mob {
                    if let Some(e) = h.entities_mut().list.get_mut(midx) {
                        if let Kind::Mob(m) = &mut e.kind {
                            m.fire_ticks = m.fire_ticks.max(100);
                        }
                    }
                    hurt_mob_by_idx(h, midx, 5.0, "fireball", hit.owner_eid, Some(hit.hit_pos));
                }
                if let Some(bp) = hit.hit_block {
                    if h.rule_bool("mob_griefing") {
                        static FIRE_ST: OnceLock<u16> = OnceLock::new();
                        let fire = *FIRE_ST.get_or_init(|| rine_data::get().blocks.default_state("fire"));
                        let above = BlockPos::new(bp[0], bp[1] + 1, bp[2]);
                        if fire != 0 && h.world_block(above.x, above.y, above.z) == 0 {
                            h.set_block(above, fire);
                        }
                    }
                }
            }
            HurtingProjKind::LargeFireball { .. } => {
                if let Some(pslot) = hit.hit_player {
                    h.damage_player_from_proj(pslot, 6.0, hit.owner_eid, hit.hit_pos);
                }
                if let Some(midx) = hit.hit_mob {
                    hurt_mob_by_idx(h, midx, 6.0, "fireball", hit.owner_eid, Some(hit.hit_pos));
                }
                pending_blasts.push(hit.hit_pos);
            }
            HurtingProjKind::DragonFireball => {
                spawn_utility_ent(
                    h,
                    "area_effect_cloud",
                    hit.hit_pos,
                    UtilityKind::AreaEffectCloud { radius: 3.0, radius_per_tick: 0.006, duration: 600, wait_time: 10, effect_id: 7, amplifier: 1 },
                );
            }
            HurtingProjKind::WitherSkull { .. } => {
                if let Some(pslot) = hit.hit_player {
                    h.damage_player_from_proj(pslot, 8.0, hit.owner_eid, hit.hit_pos);
                }
                if let Some(midx) = hit.hit_mob {
                    hurt_mob_by_idx(h, midx, 8.0, "wither_skull", hit.owner_eid, Some(hit.hit_pos));
                }
                pending_blasts.push(hit.hit_pos);
            }
            HurtingProjKind::WindCharge | HurtingProjKind::BreezeWindCharge => {
                if let Some(pslot) = hit.hit_player {
                    h.damage_player_from_proj(pslot, 1.0, hit.owner_eid, hit.hit_pos);
                }
                if let Some(midx) = hit.hit_mob {
                    hurt_mob_by_idx(h, midx, 1.0, "wind_charge", hit.owner_eid, Some(hit.hit_pos));
                }
                let radius = if hit.kind == HurtingProjKind::BreezeWindCharge { 3.0 } else { 1.2 };
                let knock_scale = if hit.kind == HurtingProjKind::BreezeWindCharge { 0.6 } else { 1.22 };
                let mut pushed_eids = Vec::new();
                spatial_grid.for_each_in_radius(hit.hit_pos, radius * 2.0, u64::MAX, 0, |s, _| pushed_eids.push((s.eid, s.pos)));
                for (eid, mpos) in pushed_eids {
                    if let Some(si) = h.entities().slot_of(eid) {
                        let (dx, dy, dz) = (mpos[0] - hit.hit_pos[0], mpos[1] - hit.hit_pos[1] + 0.5, mpos[2] - hit.hit_pos[2]);
                        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(0.2);
                        let falloff = (1.0 - (len / (radius * 2.0))).max(0.0);
                        let e = &mut h.entities_mut().list[si];
                        e.vel[0] += dx / len * 0.6 * knock_scale * falloff;
                        e.vel[1] += (dy / len * 0.6 * knock_scale * falloff).max(0.45);
                        e.vel[2] += dz / len * 0.6 * knock_scale * falloff;
                    }
                }
                // Push players (including shooter, enabling vanilla wind-charge jumping)
                let p_rad = radius * 2.0;
                for pslot in 0..h.player_count() {
                    if let Some((ppos, _, _)) = h.player_pose_if_alive(pslot) {
                        let (dx, dy, dz) = (ppos[0] - hit.hit_pos[0], ppos[1] + 0.5 - hit.hit_pos[1], ppos[2] - hit.hit_pos[2]);
                        let dist = (dx * dx + dy * dy + dz * dz).sqrt();
                        if dist <= p_rad {
                            let inv = 1.0 / dist.max(0.1);
                            let str_k = (1.0 - dist / p_rad) * knock_scale;
                            let dv = [dx * inv * str_k, (dy * inv * str_k).max(0.58 * str_k.max(0.5)), dz * inv * str_k];
                            h.knock_player(pslot, dv);
                        }
                    }
                }
                h.sound_near("minecraft:entity.wind_charge.wind_burst", 7, hit.hit_pos, 1.0, 1.0);
            }
        }
    }

    // Special projectiles (ShulkerBullet duplication!, EvokerFangs, Firework, EyeOfEnder)
    for sp in fx.special_outs {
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
                                return Some((e.ty, e.pos, m.rng));
                            }
                        }
                        None
                    });
                    hurt_mob_by_idx(h, midx, 4.0, "mob_projectile", owner_eid, Some(hit_pos));
                    if let Some((sty, spos, mut rng)) = dup_info {
                        let mut count = 0usize;
                        spatial_grid.for_each_in_radius(spos, 8.0, ROLE_SHULKER, 0, |_, _| count += 1);
                        if super::mobs::next_f32(&mut rng) >= (count.saturating_sub(1)) as f32 / 5.0 {
                            h.spawn_mob_at(sty, [spos[0] + 1.0, spos[1], spos[2]]);
                        }
                    }
                }
            }
            SpecialProjOut::EvokerFangsStart { eid } => {
                h.entities_mut().extra.push((eid, out::frame(out::entity_event(eid, 4))));
            }
            SpecialProjOut::EvokerFangsBite { pos, owner_eid } => {
                for pslot in 0..h.player_count() {
                    if let Some(ppos) = h.player_pos_if_vulnerable(pslot) {
                        if dist_sq(ppos, pos) < 1.5 {
                            h.damage_player_from_proj(pslot, 6.0, owner_eid, pos);
                        }
                    }
                }
                let mut victims = Vec::new();
                spatial_grid.for_each_in_radius(pos, 1.2, u64::MAX, owner_eid, |s, _| victims.push(s.eid));
                for veid in victims {
                    hurt_mob_by_eid(h, veid, 6.0, "indirect_magic", Some(owner_eid), Some(pos));
                }
            }
            SpecialProjOut::FireworkBoost { slot } => {
                h.boost_player_elytra(slot);
            }
            SpecialProjOut::FireworkExplode { eid, pos, owner_eid, attached_player, explosions } => {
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
                        if attached_player == Some(pslot) {
                            continue;
                        }
                        if let Some(ppos) = h.player_pos_if_vulnerable(pslot) {
                            let d2 = dist_sq(ppos, pos);
                            if d2 <= 25.0 {
                                let dist = d2.sqrt();
                                let dmg = base_dmg * ((5.0 - dist) / 5.0).max(0.0).sqrt() as f32;
                                if dmg > 0.0 {
                                    h.damage_player(pslot, dmg, "fireworks");
                                }
                            }
                        }
                    }
                    let mut victims = Vec::new();
                    spatial_grid.for_each_in_radius(pos, 5.0, u64::MAX, 0, |s, _| victims.push((s.eid, s.pos)));
                    for (veid, mpos) in victims {
                        let d2 = dist_sq(mpos, pos);
                        if d2 <= 25.0 {
                            let dist = d2.sqrt();
                            let dmg = base_dmg * ((5.0 - dist) / 5.0).max(0.0).sqrt() as f32;
                            if dmg > 0.0 {
                                hurt_mob_by_eid(h, veid, dmg, "fireworks", Some(owner_eid), Some(pos));
                            }
                        }
                    }
                }
            }
            SpecialProjOut::EyeDrop { pos, survive } => {
                if survive {
                    if let Some(it) = rine_data::get().items.by_name("ender_eye") {
                        h.spawn_item_at(pos, [0.0, 0.1, 0.0], Stack::new(it.id, 1), 10);
                    }
                }
            }
        }
    }

    // Utility & Decoration outputs (LightningBolt transformations!, AreaEffectCloud, OminousItemSpawner, ItemFrame)
    for uo in fx.utility_outs {
        match uo {
            UtilityTickOut::None => {}
            UtilityTickOut::LightningStrike { pos, visual_only } => {
                h.sound_near("minecraft:entity.lightning_bolt.thunder", 1, pos, 100.0, 0.9);
                if !visual_only {
                    let mut hit_mobs = Vec::new();
                    spatial_grid.for_each_in_radius(pos, 3.5, u64::MAX, 0, |s, _| hit_mobs.push((s.eid, s.ty, s.pos)));
                    let zp_ty = ents.id("zombified_piglin").map(|v| v as u16);
                    let witch_ty = ents.id("witch").map(|v| v as u16);
                    for (eid, mty, mpos) in hit_mobs {
                        match ents.list.get(mty as usize).map_or("", |t| t.name.as_str()) {
                            "creeper" => {
                                if let Some(si) = h.entities().slot_of(eid) {
                                    if let Kind::Mob(m) = &mut h.entities_mut().list[si].kind {
                                        m.powered = true;
                                        h.entities_mut().extra.push((eid, out::frame(out::Meta::new(eid).boolean(17, true).finish())));
                                    }
                                }
                            }
                            "pig" => {
                                if let Some(zt) = zp_ty {
                                    if let Some(si) = h.entities().slot_of(eid) {
                                        h.entities_mut().list[si].removed = true;
                                    }
                                    h.spawn_mob_at(zt, mpos);
                                }
                            }
                            "villager" => {
                                if let Some(wt) = witch_ty {
                                    if let Some(si) = h.entities().slot_of(eid) {
                                        h.entities_mut().list[si].removed = true;
                                    }
                                    h.spawn_mob_at(wt, mpos);
                                }
                            }
                            _ => hurt_mob_by_eid(h, eid, 5.0, "lightning_bolt", None, Some(pos)),
                        }
                    }
                    for pslot in 0..h.player_count() {
                        if let Some(ppos) = h.player_pos_if_vulnerable(pslot) {
                            if dist_sq(ppos, pos) < 12.25 {
                                h.damage_player(pslot, 5.0, "lightning_bolt");
                            }
                        }
                    }
                }
            }
            UtilityTickOut::AreaCloudPulse { pos, radius, effect_id, .. } => {
                if effect_id == 7 || effect_id == 19 {
                    let dmg = if effect_id == 7 { 3.0 } else { 1.0 };
                    let mut victims = Vec::new();
                    spatial_grid.for_each_in_radius(pos, radius as f64, u64::MAX, 0, |s, _| victims.push(s.eid));
                    for veid in victims {
                        hurt_mob_by_eid(h, veid, dmg, "magic", None, Some(pos));
                    }
                }
            }
            UtilityTickOut::OminousSpawnItem { pos } => {
                if let Some(it) = rine_data::get().items.by_name("emerald") {
                    h.spawn_item_at(pos, [0.0, 0.15, 0.0], Stack::new(it.id, 1), 10);
                }
            }
            UtilityTickOut::FrameDetached { pos, glow, item_id } => {
                if let Some(it) = rine_data::get().items.by_name(if glow { "glow_item_frame" } else { "item_frame" }) {
                    h.spawn_item_at(pos, [0.0, 0.1, 0.0], Stack::new(it.id, 1), 10);
                }
                if item_id != 0 {
                    h.spawn_item_at(pos, [0.0, 0.15, 0.0], Stack::new(item_id, 1), 10);
                }
            }
        }
    }

    // HopperMinecart sucking items through full blocks (`MinecartHopper.suckInItems`)
    if !fx.hopper_carts.is_empty() {
        for (_cart_eid, cpos) in fx.hopper_carts {
            for e in &mut h.entities_mut().list {
                if e.removed {
                    continue;
                }
                if matches!(e.kind, Kind::Item { .. })
                    && (e.pos[0] - cpos[0]).abs() <= 0.75
                    && (e.pos[2] - cpos[2]).abs() <= 0.75
                    && e.pos[1] >= cpos[1] - 0.5
                    && e.pos[1] <= cpos[1] + 1.5
                {
                    e.removed = true;
                    break;
                }
            }
        }
    }

    // Activator rail ejections & vehicle passenger position sync
    for veid in fx.eject_vehicles {
        eject_all_passengers(h.entities_mut(), veid);
    }
    sync_vehicle_passengers(h, spatial_grid);

    // Falling blocks land
    for (bp, st, _) in fx.land {
        let cur = h.world_block(bp.x, bp.y, bp.z);
        let b = &rine_data::get().blocks;
        if crate::game::blocks::falling::breaks_on_landing(st) {
            h.send_level_event_chunk(2001, bp, st as i32);
            continue;
        }
        if b.is_air(cur) || b.has(cur, rine_data::blocks::flag::REPLACEABLE) {
            h.set_block(bp, st);
            if let Some(solid) = crate::game::blocks::falling::solidify_after_land(st, cur, |p| h.world_block(p.x, p.y, p.z), bp) {
                h.set_block(bp, solid);
            }
            if let Some(ev) = crate::game::blocks::falling::land_event(st) {
                h.send_level_event_chunk(ev, bp, 0);
            }
        } else {
            let item = b.state(st).item;
            h.spawn_item_at([bp.x as f64 + 0.5, bp.y as f64 + 0.5, bp.z as f64 + 0.5], [0.0, 0.1, 0.0], Stack::new(item, 1), 10);
        }
    }

    h.process_blasts(pending_blasts);
}

fn hurt_mob_by_eid<H: EffectHost>(h: &mut H, eid: i32, dmg: f32, cause: &'static str, attacker_eid: Option<i32>, from_pos: Option<[f64; 3]>) {
    if let Some(idx) = h.entities().slot_of(eid) {
        hurt_mob_by_idx(h, idx, dmg, cause, attacker_eid.unwrap_or(0), from_pos);
    }
}

fn hurt_mob_by_idx<H: EffectHost>(h: &mut H, midx: usize, dmg: f32, cause: &'static str, owner_eid: i32, from_pos: Option<[f64; 3]>) {
    let shooter_slot = if owner_eid != 0 { h.player_slot_of(owner_eid) } else { None };
    let tick_now = h.tick_now();
    let mid_opt = h.entities().list.get(midx).map(|e| e.eid);
    let inv = mid_opt.is_some_and(|id| h.is_invulnerable(id));
    let Some((mid, mty, mpos, mut rng_seed, on_fire, slime_sz, res)) = h.entities_mut().list.get_mut(midx).and_then(|e| {
        if e.removed {
            return None;
        }
        let (mid, mty, mpos, on_g) = (e.eid, e.ty, e.pos, e.on_ground);
        let mut v = e.vel;
        let Kind::Mob(mob) = &mut e.kind else { return None };
        let (on_fire, slime_sz) = (mob.fire_ticks > 0, mob.slime_size);
        let res = super::hurt_mob(mob, mpos, &mut v, on_g, inv, dmg, cause, shooter_slot, from_pos, tick_now);
        e.vel = v;
        Some((mid, mty, mpos, mob.rng, on_fire, slime_sz, res))
    }) else {
        return;
    };
    if res.applied && res.took_full {
        h.broadcast_entity_damage(mid, cause, (owner_eid != 0).then_some(owner_eid));
        h.entities_mut().extra.push((mid, out::frame(out::entity_motion(mid, res.knock_vel[0], res.knock_vel[1], res.knock_vel[2]))));
    }
    if res.died {
        handle_mob_death(h, mid, mty, mpos, &mut rng_seed, on_fire, shooter_slot.is_some(), slime_sz);
    }
}

/// Mounts `rider_eid` onto `vehicle_eid`, broadcasting `ClientboundSetPassengersPacket`.
pub fn mount_entity(entities: &mut Entities, is_player: impl Fn(i32) -> bool, rider_eid: i32, vehicle_eid: i32) -> bool {
    if rider_eid == vehicle_eid {
        return false;
    }
    if entities.slot_of(vehicle_eid).is_none() && !is_player(vehicle_eid) {
        return false;
    }
    dismount_entity(entities, rider_eid);
    if let Some(si) = entities.slot_of(rider_eid) {
        entities.list[si].vehicle_eid = vehicle_eid;
    }
    let list = entities.passengers.entry(vehicle_eid).or_default();
    if !list.contains(&rider_eid) {
        list.push(rider_eid);
    }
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
        for (&v, ps) in &entities.passengers {
            if ps.contains(&rider_eid) {
                prev_v = v;
                break;
            }
        }
    }
    if prev_v == 0 {
        return false;
    }
    if let Some(list) = entities.passengers.get_mut(&prev_v) {
        list.retain(|&p| p != rider_eid);
        let pkt = out::frame(set_passengers_packet(prev_v, list));
        entities.extra.push((prev_v, pkt));
        if list.is_empty() {
            entities.passengers.remove(&prev_v);
        }
    }
    true
}

fn eject_all_passengers(entities: &mut Entities, vehicle_eid: i32) {
    if let Some(ps) = entities.passengers.remove(&vehicle_eid) {
        for pid in ps {
            if let Some(si) = entities.slot_of(pid) {
                entities.list[si].vehicle_eid = 0;
            }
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
            if let Some((snap, _)) = spatial_grid.nearest_matching(e.pos, 1.0, u64::MAX, 0, e.eid, None) {
                if let Some(ent) = ents.list.get(snap.ent_idx as usize) {
                    if !ent.removed && ent.vehicle_eid == 0 {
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
        let vpos = if let Some(e) = h.entities().get(veid) {
            if e.removed {
                eject_all_passengers(h.entities_mut(), veid);
                continue;
            }
            e.pos
        } else if let Some(ps) = h.player_slot_of(veid) {
            h.player_pose_if_alive(ps).map_or([0.0; 3], |(p, _, _)| p)
        } else {
            eject_all_passengers(h.entities_mut(), veid);
            continue;
        };
        let Some(ps) = h.entities().passengers.get(&veid).cloned() else { continue };
        for (idx, pid) in ps.iter().copied().enumerate() {
            if let Some(si) = h.entities().slot_of(pid) {
                let removed = h.entities().list[si].removed;
                if removed {
                    dismount_entity(h.entities_mut(), pid);
                } else {
                    let re: &mut Ent = &mut h.entities_mut().list[si];
                    re.pos = [vpos[0] + (idx as f64) * 0.2, vpos[1] + 0.35, vpos[2]];
                    re.vel = [0.0; 3];
                    re.on_ground = true;
                }
            }
        }
    }
}

/// Encodes `ClientboundSetPassengersPacket` (`GameProtocols.java:275`, ID 109).
fn set_passengers_packet(vehicle_eid: i32, passengers: &[i32]) -> bytes::BytesMut {
    use rine_protocol::Writer;
    const C_SET_PASSENGERS: i32 = 109;
    let mut w = bytes::BytesMut::with_capacity(16 + passengers.len() * 5);
    w.w_varint(C_SET_PASSENGERS);
    w.w_varint(vehicle_eid);
    w.w_varint(passengers.len() as i32);
    for &p in passengers {
        w.w_varint(p);
    }
    w
}
