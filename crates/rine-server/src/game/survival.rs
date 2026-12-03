//! Survival stats: hunger, saturation, exhaustion, eating, regeneration,
//! starvation, drowning, void and lava damage.
//!
//! Numbers follow vanilla 26.3 `FoodData`, `FoodConstants` and the
//! `causeFoodExhaustion` call sites in `Player` / `ServerPlayer`.
//!
//! Per-player state lives in a thread-local map. The game loop runs on one
//! thread, and every entry is keyed by slot and checked against the eid, so a
//! reused slot never inherits the previous player's state.

use super::interact;
use super::Game;
use crate::out;
use crate::stack::Stack;
use std::cell::RefCell;
use std::sync::OnceLock;

#[path = "survival/core.rs"]
mod core;
#[path = "survival/combat_fx.rs"]
pub(crate) mod combat_fx;
#[path = "survival/anticheat.rs"]
pub(crate) mod anticheat;
pub use anticheat::{set_spectator_camera, validate_player_move};
pub use combat_fx::check_elytra_wall_impact;
use core::{
    can_player_freeze, climbable, eat_ticks, env_tick, find_arrow_slot, find_crossbow_ammo,
    food_of, raycast_any, survival_lut, LandKind, Probe,
    AIR_INDEX, BIG_FALL, BURP_SOUND, DROWN_AT, DROWN_DAMAGE, EAT_SOUND,
    ENV_DAMAGE, EXHAUSTION_CAP, EXHAUSTION_HEAL, FREEZE_DAMAGE, FREEZE_DAMAGE_PERIOD, FREEZE_INDEX,
    F_BUBBLE_COLUMN, F_CLIMBABLE, F_HONEY, F_SUFFOCATING, F_WITHER_ROSE,
    HONEY_SLIDE, LIVING_FLAGS_INDEX, LIVING_FLAG_HAND_ACTIVE, LIVING_FLAG_OFF_HAND, MAX_AIR,
    SHIELD_BLOCK_DELAY_TICKS, SMALL_FALL, SPEED_MODIFIER_POWDER_SNOW_ID, TELEPORT_DIST,
    TICKS_REQUIRED_TO_FREEZE,
};
pub use core::{
    add_exhaustion, air_tick, air_tick_with, apply_food, can_player_fit_scaled,
    compute_player_pose, compute_player_pose_scaled, elytra_wall_damage, fall_damage, food_tick,
    food_tick_difficulty, freeze_tick, has_horizontal_wall_collision, is_in_wall,
    is_in_wall_scaled, is_suffocating, jump_exhaustion, move_exhaustion, peaceful_regen_tick,
    void_y, Stats, EXHAUSTION_ATTACK, EXHAUSTION_DAMAGE, EXHAUSTION_MINE, MAX_FOOD,
    SHIELD_DISABLE_SOUND, SOUND_NEUTRAL, SOUND_PLAYERS,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UseKind {
    Consume,
    Shield { delay_ticks: u32 },
    Bow,
    Crossbow { charge_ticks: u32, played_start: bool, played_mid: bool },
    Trident,
    Spear,
    Spyglass,
    GoatHorn, Bundle, Brush,
}

#[derive(Clone, Copy, Debug)]
struct ActiveUse {
    kind: UseKind,
    inv_slot: usize,
    item: u32,
    off_hand: bool,
    start: u64,
    ticks: u32,
}

#[derive(Debug)]
struct PlayerSurvival {
    eid: i32,
    using: Option<ActiveUse>,
    shield_cooldown_until: u64,
    pearl_cooldown_until: u64,
    exhaustion: f32,
    timer: u32,
    last_pos: Option<[f64; 3]>,
    prev_on_ground: bool,
    air: i32,
    air_sent: i32,
    frozen_sent: i32,
    env_cooldown: u32,
    void_cooldown: u32,
    hazard_cooldown: u32,
    /// Vanilla `LivingEntity.currentImpulseImpactPos` (wind charge / wind burst / mace smash).
    current_impulse_impact_pos: Option<[f64; 3]>,
    /// Vanilla `LivingEntity.currentImpulseContextResetGraceTime` (40 ticks).
    current_impulse_grace: i32,
    /// Whether the current impulse came from an explosion (`FallAfterExplosionTrigger`).
    current_impulse_from_explosion: bool,
    /// Previous tick horizontal speed for `LivingEntity.handleFallFlyingCollisions`.
    prev_horiz_speed: f64,
    /// Last block position for `Frost Walker` / `Soul Speed` location-changed triggers.
    last_block_pos: Option<[i32; 3]>,
    /// Currently active `Soul Speed` level (0 = inactive).
    soul_speed_active: u8,
    criteria_cache: super::cmd::commands::scoreboard::PlayerCriteriaCache,
}

impl PlayerSurvival {
    fn new(eid: i32) -> Self {
        Self {
            eid,
            using: None,
            shield_cooldown_until: 0,
            pearl_cooldown_until: 0,
            exhaustion: 0.0,
            timer: 0,
            last_pos: None,
            prev_on_ground: false,
            air: MAX_AIR,
            air_sent: MAX_AIR,
            frozen_sent: 0,
            env_cooldown: 0,
            void_cooldown: 0,
            hazard_cooldown: 0,
            current_impulse_impact_pos: None,
            current_impulse_grace: 0,
            current_impulse_from_explosion: false,
            prev_horiz_speed: 0.0,
            last_block_pos: None,
            soul_speed_active: 0,
            criteria_cache: super::cmd::commands::scoreboard::PlayerCriteriaCache::default(),
        }
    }

    /// Called while dead. `air_sent` is kept so the client gets the new air
    /// value after respawn.
    fn reset(&mut self) {
        self.using = None;
        self.shield_cooldown_until = 0;
        self.pearl_cooldown_until = 0;
        self.exhaustion = 0.0;
        self.timer = 0;
        self.last_pos = None;
        self.prev_on_ground = false;
        self.air = MAX_AIR;
        self.env_cooldown = 0;
        self.void_cooldown = 0;
        self.hazard_cooldown = 0;
        self.current_impulse_impact_pos = None;
        self.current_impulse_grace = 0;
        self.current_impulse_from_explosion = false;
        self.prev_horiz_speed = 0.0;
        self.last_block_pos = None;
        self.soul_speed_active = 0;
    }
}

thread_local! {
    static STATE: RefCell<Vec<Option<PlayerSurvival>>> = RefCell::new(Vec::new());
}

fn take_state(slot: usize, eid: i32) -> PlayerSurvival {
    STATE.with(|m| {
        let mut v = m.borrow_mut();
        match v.get_mut(slot).and_then(|s| s.take()) {
            Some(s) if s.eid == eid => s,
            _ => PlayerSurvival::new(eid),
        }
    })
}

fn put_state(slot: usize, st: PlayerSurvival) {
    STATE.with(|m| {
        let mut v = m.borrow_mut();
        if v.len() <= slot {
            v.resize_with(slot + 1, || None);
        }
        v[slot] = Some(st);
    });
}

fn prune(g: &Game) {
    STATE.with(|m| {
        let mut v = m.borrow_mut();
        for (slot, entry) in v.iter_mut().enumerate() {
            if let Some(s) = entry.as_ref() {
                let alive = g.players.get(slot).and_then(|p| p.as_ref()).is_some_and(|p| p.eid == s.eid);
                if !alive {
                    *entry = None;
                }
            }
        }
    });
}

#[inline]
fn probe_at(g: &Game, dim: rine_world::DimensionId, pos: [f64; 3], eye: [f64; 3]) -> Probe {
    Probe::at_world(g.dim_world(dim), dim, pos, eye)
}

/// Vanilla `Entity.isInRain`: checks `Level.isRainingAt` at the entity's block
/// position and top of bounding box (scaled by `Attributes.SCALE`).
#[inline]
pub fn is_in_rain_scaled(g: &Game, dim: rine_world::DimensionId, pos: [f64; 3], pose: u8, scale: f64) -> bool {
    if !g.cs.world.weather.raining || !dim.has_skylight() {
        return false;
    }
    let w = g.dim_world(dim);
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    let feet_bp = rine_protocol::BlockPos::new(bx, by, bz);
    if w.is_raining_at(feet_bp, true) {
        return true;
    }
    let top_y = (pos[1] + super::player::scaled_pose_height(pose, scale)).floor() as i32;
    top_y != by && w.is_raining_at(rine_protocol::BlockPos::new(bx, top_y, bz), true)
}

#[inline]
pub fn is_in_rain(g: &Game, dim: rine_world::DimensionId, pos: [f64; 3], pose: u8) -> bool {
    is_in_rain_scaled(g, dim, pos, pose, 1.0)
}

fn send_meta(g: &mut Game, slot: usize, frame: bytes::Bytes, to_trackers: bool) {
    let Some(p) = g.player(slot) else { return };
    let eid = p.eid;
    p.out.push(frame.clone());
    if to_trackers {
        super::track::send_to_trackers(g, eid, &frame);
    }
}

/// Living entity flags (index 8): hand active and off-hand bits drive the eating pose.
fn set_living_flags(g: &mut Game, slot: usize, flags: u8) {
    let Some(eid) = g.player(slot).map(|p| p.eid) else { return };
    let f = out::frame(out::Meta::new(eid).byte(LIVING_FLAGS_INDEX, flags).finish());
    send_meta(g, slot, f, true);
}

fn shrink_slot(p: &mut super::player::Player, inv_slot: usize) {
    let s = &mut p.inv.slots[inv_slot];
    s.count -= 1;
    if s.count <= 0 { *s = Stack::EMPTY; }
    let (sid, cur) = (p.inv.state_id, p.inv.slots[inv_slot].clone());
    p.send(out::container_slot(0, sid, inv_slot as i16, &cur));
}

fn begin_use(slot: usize, eid: i32, u: ActiveUse) -> u8 {
    let flags = LIVING_FLAG_HAND_ACTIVE | if u.off_hand { LIVING_FLAG_OFF_HAND } else { 0 };
    let mut st = take_state(slot, eid);
    st.using = Some(u);
    put_state(slot, st);
    flags
}

/// Starts continuous brushing (`BrushItem.useOn`, 200 ticks) when view raycast hits a block.
pub fn start_brush(g: &mut Game, slot: usize, off_hand: bool, inv_slot: usize, item: u32) {
    if !super::structures::brush::can_start_brushing(g, slot) { return; }
    let Some(eid) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eid) else { return };
    let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Brush, inv_slot, item, off_hand, start: g.tick, ticks: super::structures::brush::BRUSH_USE_DURATION });
    set_living_flags(g, slot, f);
}

/// Serverbound use_item (right click in air).
pub fn use_item(g: &mut Game, slot: usize, hand: i32, seq: i32) {
    use crate::item_use::ItemUseKind as Uk;
    let now = g.tick;
    if super::fluids::use_bucket(g, slot, hand) || g.spawn_egg_use_air(slot, hand) || super::handle::use_book_item(g, slot, hand) {
        if let Some(p) = g.player(slot) { p.ack(seq); }
        return;
    }
    let Some(p) = g.player(slot) else { return };
    p.ack(seq);
    if p.dead || p.gamemode == 3 { return; }
    let off_hand = hand == 1;
    let inv_slot = if off_hand { 45 } else { 36 + p.held as usize };
    let stack = p.inv.slots[inv_slot].clone();
    if stack.is_empty() || super::item_behavior::is_item_on_cooldown(p, &stack, now) { return; }
    let eid = p.eid;
    let ic = crate::combat_data::item(stack.item);
    let ukind = crate::item_use::kind(stack.item);
    let (pdim, pos, eye, yaw, pitch, vel, on_ground, creative, fall_flying) = (p.dim, p.pos, p.eye(), p.yaw, p.pitch, p.vel, p.on_ground, p.gamemode == 1, p.fall_flying);
    let seed = now.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);

    // `EmptyMapItem.use`: create a new filled map centered on the player's chunk grid
    if stack.item == super::blocks::cartography::empty_map_item_id() {
        let bx = pos[0].floor() as i32;
        let bz = pos[2].floor() as i32;
        let dim = p.dim;
        let empty_id = stack.item;
        let map_stack = super::blocks::cartography::create_map_stack(&mut g.maps, bx, bz, 0, true, false, dim);
        let mut overflow = None;
        if let Some(p) = g.player(slot) {
            if !creative {
                p.inv.slots[inv_slot].count -= 1;
                if p.inv.slots[inv_slot].count <= 0 {
                    p.inv.slots[inv_slot] = crate::stack::Stack::EMPTY;
                }
            }
            if p.inv.slots[inv_slot].is_empty() {
                p.inv.slots[inv_slot] = map_stack;
            } else {
                let left = p.inv.add(map_stack.clone());
                if left > 0 {
                    overflow = Some(map_stack.with_count(left));
                }
            }
            let pk = p.inventory_packet();
            p.send(pk);
        }
        g.award_stat(slot, crate::stats::StatKey::new(crate::stats::TYPE_USED, empty_id), 1);
        super::track::sound_near(g, "minecraft:ui.cartography_table.take_result", 7, pos, 1.0, 1.0, None);
        super::track::equipment_changed(g, slot);
        if let Some(drop_stack) = overflow {
            super::entity::drop_from_player(g, slot, drop_stack, false);
        }
        return;
    }

    // Firework rocket boost while fall-flying (`FireworkRocketItem.use`)
    if ukind == Uk::FireworkRocket {
        if !fall_flying { return; }
        let pdim = p.dim;
        let used_item = stack.item;
        p.stats.increment(crate::stats::StatKey::used(used_item), 1);
        if !creative { shrink_slot(p, inv_slot); }
        super::entity_data::spawn_firework_rocket_in(&mut g.entities, &mut g.next_eid, pdim, eid, pos, vel, &stack, Some((slot, eid)), false, seed);
        super::track::sound_near_dim(g, pdim, "minecraft:entity.firework_rocket.launch", 9, pos, 3.0, 1.0, None);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Bow draw (`BowItem.use`)
    if ic.is_bow() {
        if !creative && find_arrow_slot(&p.inv).is_none() { return; }
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Bow, inv_slot, item: stack.item, off_hand, start: now, ticks: 72000 });
        set_living_flags(g, slot, f);
        return;
    }

    // Crossbow (`CrossbowItem.use`): fire if charged, else start charging
    if ukind == Uk::Crossbow {
        let charged = crate::item_use::crossbow_charged(&stack);
        if !charged.is_empty() {
            let pdim = p.dim;
            let xbow_ench = crate::combat_data::stack_enchants(&stack);
            let piercing = xbow_ench.piercing();
            let intang_id = crate::components::ids().intangible_projectile;
            let mut next_stack = stack.clone();
            crate::item_use::set_crossbow_charged(&mut next_stack, &[]);
            if let Some(p) = g.player(slot) {
                p.inv.slots[inv_slot] = next_stack;
                let (sid, cur) = (p.inv.state_id, p.inv.slots[inv_slot].clone());
                p.send(out::container_slot(0, sid, inv_slot as i16, &cur));
            }
            let has_fw = charged.iter().any(|s| crate::item_use::is_firework(s.item));
            let power = if has_fw { 1.6f32 } else { 3.15f32 };
            // `CrossbowItem.performShooting`: projectile 0 is center (0 deg), sides are -10 / +10 deg.
            let angles: &[f32] = if charged.len() >= 3 { &[0.0, -10.0, 10.0] } else { &[0.0] };
            let shoot_pos = [eye[0], eye[1] - 0.15, eye[2]];
            let mut wear = 0i32;
            for (i, proj) in charged.iter().enumerate() {
                let dir = crate::item_use::multishot_direction(yaw, pitch, angles.get(i).copied().unwrap_or(0.0));
                if crate::item_use::is_firework(proj.item) {
                    let v = [dir[0] * power as f64, dir[1] * power as f64, dir[2] * power as f64];
                    let feid = super::entity_data::spawn_firework_rocket(&mut g.entities, &mut g.next_eid, eid, shoot_pos, v, proj, None, true, seed ^ (i as u64));
                    if let Some(si) = g.entities.slot_of(feid) { g.entities.list[si].dim = pdim; }
                    wear += 3;
                } else {
                    let (ak, custom_p) = match rine_data::get().items.get(proj.item).map(|it| it.name.as_str()) {
                        Some("minecraft:spectral_arrow") => (super::projectile::ArrowKind::Spectral, None),
                        Some("minecraft:tipped_arrow") => {
                            let (contents, scale) = proj.potion_contents();
                            let (pr, c) = crate::potion::PotionRef::from_contents(&contents, scale);
                            (super::projectile::ArrowKind::Tipped(pr), c)
                        }
                        _ => (super::projectile::ArrowKind::Normal, None),
                    };
                    let intangible = proj.has_component(intang_id);
                    let pickup = if creative || intangible || i > 0 { 2 } else { 1 };
                    let aeid = super::entity_data::spawn_directed_arrow(&mut g.entities, &mut g.next_eid, eid, shoot_pos, dir, power, 2.0, pickup, true, ak);
                    if let Some(si) = g.entities.slot_of(aeid) {
                        g.entities.list[si].dim = pdim;
                    }
                    if piercing > 0 {
                        super::projectile::register_arrow_meta(aeid, super::projectile::ArrowMeta {
                            piercing,
                            ..Default::default()
                        });
                    }
                    if let Some(cp) = custom_p {
                        let col = cp.color();
                        g.entities.custom_potions.insert(aeid, cp);
                        if let Some(si) = g.entities.slot_of(aeid) {
                            let mut m = out::Meta::new(aeid).byte(8, 1);
                            if piercing > 0 { m = m.byte(9, piercing); }
                            g.entities.list[si].spawn_meta = Some(out::frame(m.varint(11, col).finish()));
                        }
                    } else if piercing > 0 {
                        if let Some(si) = g.entities.slot_of(aeid) {
                            g.entities.list[si].spawn_meta = Some(out::frame(out::Meta::new(aeid).byte(8, 1).byte(9, piercing).finish()));
                        }
                    }
                    wear += 1;
                }
                let sp = if i == 0 { 1.0 } else { 1.0 / (super::entity::rand_f64(seed ^ (i as u64)) as f32 * 0.5 + 1.8) + if (i & 1) == 1 { 0.63 } else { 0.43 } };
                super::track::sound_near(g, "minecraft:item.crossbow.shoot", SOUND_PLAYERS, eye, 1.0, sp, None);
            }
            super::durability::wear(g, slot, inv_slot, wear.max(1));
            g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
            let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
            super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::ProjectileShoot, eye, ev_ctx);
            g.check_shot_crossbow_advancements(slot, &stack);
            super::track::equipment_changed(g, slot);
            return;
        }
        if !creative && find_crossbow_ammo(&p.inv).is_none() { return; }
        let ct = crate::item_use::crossbow_charge_ticks(&stack);
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Crossbow { charge_ticks: ct, played_start: false, played_mid: false }, inv_slot, item: stack.item, off_hand, start: now, ticks: 72000 });
        set_living_flags(g, slot, f);
        return;
    }

    // Trident draw (`TridentItem.use`)
    if ukind == Uk::Trident {
        if stack.damage as i32 + 1 >= super::durability::effective_max_damage(&stack).max(1) { return; }
        if crate::item_use::trident_riptide_strength(&stack) > 0.0 {
            let (dim, pose) = g.players.get(slot).and_then(|o| o.as_ref()).map_or((rine_world::DimensionId::Overworld, super::player::POSE_STANDING), |p| (p.dim, p.pose));
            let probe = probe_at(g, dim, pos, eye);
            if !(probe.feet_in_water || probe.eye_in_water || is_in_rain(g, dim, pos, pose)) { return; }
        }
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Trident, inv_slot, item: stack.item, off_hand, start: now, ticks: 72000 });
        set_living_flags(g, slot, f);
        return;
    }

    // Spear charge (`KineticWeapon`, 26.3)
    if combat_fx::is_kinetic_weapon(&stack) {
        combat_fx::reset_spear_charge(eid);
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Spear, inv_slot, item: stack.item, off_hand, start: now, ticks: 72000 });
        set_living_flags(g, slot, f);
        let snd = match stack.kinetic_weapon() {
            crate::components::item_behavior::ComponentOverride::Custom(kw) => kw.sound.unwrap_or_else(|| "minecraft:item.spear.use".to_string()),
            _ => if crate::combat_data::spear_defaults(stack.item).is_some_and(|d| d.is_wood) { "minecraft:item.spear_wood.use" } else { "minecraft:item.spear.use" }.to_string(),
        };
        super::track::sound_near_dim(g, pdim, &snd, SOUND_PLAYERS, eye, 1.0, 1.0, None);
        return;
    }

    // Wind charge (`WindChargeItem.use`, 10-tick cooldown)
    if ukind == Uk::WindCharge {
        if let Some(p) = g.player(slot) {
            p.cooldowns.insert(stack.item, now.saturating_add(10));
            p.send(out::cooldown("minecraft:wind_charge", 10));
            if !creative { shrink_slot(p, inv_slot); }
        }
        let v = super::projectile::shoot_from_rotation(yaw, pitch, 0.0, 1.5, 1.0, vel, on_ground, seed);
        super::entity_data::spawn_hurting_proj(&mut g.entities, &mut g.next_eid, super::projectile::HurtingProjKind::WindCharge, eid, eye, v);
        let sp = 0.4 / (super::entity::rand_f64(seed) as f32 * 0.4 + 0.8);
        super::track::sound_near(g, "minecraft:entity.wind_charge.throw", SOUND_NEUTRAL, eye, 0.5, sp, None);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Throwables (`Snowball`, `Egg`, `EnderPearl`, `ExperienceBottle`, `SplashPotion`, `LingeringPotion`)
    let throwable = if ic.is_snowball() {
        Some((super::entity::ThrowableKind::Snowball, "minecraft:entity.snowball.throw", 0.0f32, 1.5f32, false))
    } else if ic.is_egg() {
        Some((super::entity::ThrowableKind::Egg, "minecraft:entity.egg.throw", 0.0, 1.5, false))
    } else if ic.is_ender_pearl() {
        Some((super::entity::ThrowableKind::EnderPearl, "minecraft:entity.ender_pearl.throw", 0.0, 1.5, false))
    } else if ukind == Uk::ExperienceBottle {
        Some((super::entity::ThrowableKind::ExperienceBottle, "minecraft:entity.experience_bottle.throw", -20.0, 0.7, false))
    } else if ukind == Uk::SplashPotion {
        let (contents, scale) = stack.potion_contents();
        let (pr, _) = crate::potion::PotionRef::from_contents(&contents, scale);
        Some((super::entity::ThrowableKind::SplashPotion(pr), "minecraft:entity.splash_potion.throw", -20.0, 0.5, true))
    } else if ukind == Uk::LingeringPotion {
        let (contents, scale) = stack.potion_contents();
        let (pr, _) = crate::potion::PotionRef::from_contents(&contents, scale);
        Some((super::entity::ThrowableKind::LingeringPotion(pr), "minecraft:entity.lingering_potion.throw", -20.0, 0.5, true))
    } else {
        None
    };
    if let Some((tkind, sound, roll, speed, send_meta_item)) = throwable {
        if tkind == super::entity::ThrowableKind::EnderPearl {
            let mut st = take_state(slot, eid);
            if now < st.pearl_cooldown_until { put_state(slot, st); return; }
            st.pearl_cooldown_until = now.saturating_add(20);
            put_state(slot, st);
        }
        if let Some(p) = g.player(slot) {
            if !creative { shrink_slot(p, inv_slot); }
            if tkind == super::entity::ThrowableKind::EnderPearl {
                p.cooldowns.insert(stack.item, now.saturating_add(20));
                p.send(out::cooldown("minecraft:ender_pearl", 20));
            }
        }
        let meta_stack = send_meta_item.then(|| stack.with_count(1));
        super::entity_data::spawn_throwable_with(&mut g.entities, &mut g.next_eid, tkind, eid, eye, yaw, pitch, roll, speed, vel, on_ground, meta_stack.as_ref(), seed);
        let sp = 0.4 / (super::entity::rand_f64(seed) as f32 * 0.4 + 0.8);
        super::track::sound_near(g, sound, SOUND_NEUTRAL, eye, 0.5, sp, None);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Eye of Ender (`EnderEyeItem.use`): locates nearest stronghold in current dimension; refuses if none.
    if ukind == Uk::EnderEye {
        let Some((tx, tz)) = g
            .dim_world(pdim)
            .locate_structure_2d(pos, "stronghold")
        else {
            return;
        };
        if !creative { if let Some(p) = g.player(slot) { shrink_slot(p, inv_slot); } }
        let survive = super::entity::rand_f64(seed) < 0.8;
        let eye_eid = super::entity_data::spawn_eye_of_ender(&mut g.entities, &mut g.next_eid, eid, [pos[0], pos[1] + 0.9, pos[2]], tx, tz, survive);
        if let Some(ei) = g.entities.slot_of(eye_eid) {
            g.entities.list[ei].dim = pdim;
        }
        let sp = 0.33 + super::entity::rand_f64(seed ^ 7) as f32 * 0.17;
        super::track::sound_near_dim(g, pdim, "minecraft:entity.ender_eye.launch", SOUND_NEUTRAL, pos, 1.0, sp, None);
        let ddx = tx as f64 - pos[0];
        let ddz = tz as f64 - pos[2];
        g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
        g.check_used_ender_eye_advancements(slot, ddx * ddx + ddz * ddz);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Fishing rod cast / retrieve (`FishingRodItem.use`)
    if ukind == Uk::FishingRod {
        let pdim = p.dim;
        let existing_eid = p.fishing_bobber.filter(|&beid| g.entities.slot_of(beid).is_some_and(|i| !g.entities.list[i].removed));
        let sp = 0.4 / (super::entity::rand_f64(seed) as f32 * 0.4 + 0.8);
        if let Some(beid) = existing_eid {
            let owner_luck = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_LUCK);
            let biome_id = g.entities.get(beid).map_or(0, |b| {
                let (bx, by, bz) = (b.pos[0].floor() as i32, b.pos[1].floor() as i32, b.pos[2].floor() as i32);
                g.dim_world(b.dim).chunks.get(&rine_world::ChunkPos::new(bx >> 4, bz >> 4))
                    .map_or(0, |c| c.chunk.biome_at(bx & 15, by, bz & 15))
            });
            let (dmg, caught_item) = super::entity::ai::systems::fishing::retrieve_bobber(g, slot, pos, pdim, owner_luck, beid, biome_id, seed);
            if dmg > 0 {
                super::durability::wear(g, slot, inv_slot, dmg);
            }
            if let Some(citem) = caught_item {
                g.award_custom_stat(slot, crate::stats::custom::FISH_CAUGHT, 1);
                g.check_fishing_advancements(slot, stack.item, citem);
            }
            super::track::sound_near(g, "minecraft:entity.fishing_bobber.retrieve", SOUND_NEUTRAL, pos, 1.0, sp, None);
        } else {
            let luck = crate::item_use::enchantment_level(&stack, "luck_of_the_sea");
            let lure_speed = (crate::item_use::enchantment_level(&stack, "lure") as u16).saturating_mul(100);
            let beid = super::entity_data::spawn_fishing_bobber(&mut g.entities, &mut g.next_eid, eid, pdim, pos, eye[1], yaw, pitch, luck, lure_speed, seed);
            if let Some(p) = g.player(slot) { p.fishing_bobber = Some(beid); }
            g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
            super::track::sound_near(g, "minecraft:entity.fishing_bobber.throw", SOUND_NEUTRAL, pos, 0.5, sp, None);
        }
        return;
    }

    // Spyglass & Goat Horn
    if ukind == Uk::Spyglass {
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Spyglass, inv_slot, item: stack.item, off_hand, start: now, ticks: 1200 });
        set_living_flags(g, slot, f);
        g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
        g.check_using_item_advancements(slot, &stack);
        super::track::sound_near(g, "minecraft:item.spyglass.use", SOUND_PLAYERS, eye, 1.0, 1.0, None);
        return;
    }
    if ukind == Uk::GoatHorn {
        let (sound, vol, cd) = crate::item_use::goat_horn_spec(&stack);
        if let Some(p) = g.player(slot) {
            p.cooldowns.insert(stack.item, now.saturating_add(cd as u64));
            p.send(out::cooldown("minecraft:goat_horn", cd as i32));
        }
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::GoatHorn, inv_slot, item: stack.item, off_hand, start: now, ticks: cd });
        set_living_flags(g, slot, f);
        g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
        super::track::sound_near(g, sound, 2, eye, vol, 1.0, None);
        let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
        super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::InstrumentPlay, pos, ev_ctx);
        return;
    }

    // Glass Bottle water fill (`BottleItem.use`)
    if ukind == Uk::GlassBottle {
        if let Some((bp, _, st)) = raycast_any(&g.world, eye, yaw, pitch, if creative { 5.0 } else { 4.5 }) {
            if rine_data::get().blocks.has(st, rine_data::blocks::flag::WATER) {
                g.give_or_drop_slot(slot, inv_slot, crate::item_use::water_potion_stack());
                super::track::sound_near(g, "minecraft:item.bottle.fill", SOUND_NEUTRAL, eye, 1.0, 1.0, None);
                let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, Some(st));
                super::blocks::sculk::emit_block_event(g, pdim, super::blocks::sculk::GameEvent::FluidPickup, bp, ev_ctx);
            }
        }
        return;
    }

    // Boat / Raft placement (`BoatItem.use`)
    if let Uk::Boat(boat_ty) = ukind {
        if let Some((bp, hit, _)) = raycast_any(&g.world, eye, yaw, pitch, 5.0) {
            let spawn_pos = [hit[0], hit[1].ceil().min(bp.y as f64 + 1.0), hit[2]];
            let new_eid = g.alloc_eid();
            let mut e = super::entity::Ent::new(new_eid, uuid::Uuid::new_v4(), boat_ty, super::entity_data::other_kind(boat_ty), spawn_pos, [0.0; 3]);
            e.rot = [yaw, 0.0];
            e.sent_pos = spawn_pos;
            g.entities.spawn(e);
            g.ent_meta.entry(new_eid).or_default();
            if !creative {
                if let Some(p) = g.player(slot) { shrink_slot(p, inv_slot); }
                super::track::equipment_changed(g, slot);
            }
            let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
            super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::EntityPlace, spawn_pos, ev_ctx);
        }
        return;
    }

    // Bundle (`BundleItem.use`, 200-tick continuous item drop)
    if ukind == Uk::Bundle {
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Bundle, inv_slot, item: stack.item, off_hand, start: now, ticks: crate::item_use::bundle::BUNDLE_USE_DURATION });
        set_living_flags(g, slot, f);
        return;
    }

    // Generic `Item.use` component priority: Consumable -> Equippable -> BlocksAttacks
    use crate::components::item_behavior::{
        blocks_attacks_override, consumable_override, equippable_override, food_override,
        ComponentOverride,
    };

    // 1. Consumable (`DataComponents.CONSUMABLE` / default potions, drinks, food)
    let patch_ref = stack.patch.as_deref();
    let cons_ov = consumable_override(patch_ref);
    let can_consume_ticks: Option<u32> = match &cons_ov {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(spec) => {
            let can_eat_food = match food_override(patch_ref) {
                ComponentOverride::Removed => true,
                ComponentOverride::Custom(f) => creative || p.food < MAX_FOOD || f.can_always_eat,
                ComponentOverride::Default => food_of(stack.item).is_none_or(|f| creative || p.food < MAX_FOOD || f.always),
            };
            can_eat_food.then_some(spec.consume_ticks())
        }
        ComponentOverride::Default => {
            if matches!(ukind, Uk::DrinkPotion | Uk::OminousBottle) {
                Some(32)
            } else {
                let consume_spec = crate::combat_data::consume(stack.item);
                if consume_spec.is_some_and(|c| c.is_drink) {
                    Some(consume_spec.map_or(32, |c| c.drink_ticks))
                } else {
                    let food_ok = match food_override(patch_ref) {
                        ComponentOverride::Removed => None,
                        ComponentOverride::Custom(f) => Some(creative || p.food < MAX_FOOD || f.can_always_eat),
                        ComponentOverride::Default => food_of(stack.item).map(|f| creative || p.food < MAX_FOOD || f.always),
                    };
                    match food_ok {
                        Some(true) => Some(consume_spec.map_or_else(|| eat_ticks(stack.item), |c| c.drink_ticks)),
                        _ => None,
                    }
                }
            }
        }
    };
    if let Some(ticks) = can_consume_ticks {
        if ticks == 0 {
            let is_drink = matches!(ukind, Uk::DrinkPotion | Uk::OminousBottle)
                || crate::combat_data::consume(stack.item).is_some_and(|c| c.is_drink);
            let def_food = food_of(stack.item).map(|f| crate::components::item_behavior::FoodSpec {
                nutrition: f.nutrition,
                saturation: f.saturation,
                can_always_eat: f.always,
            });
            super::item_behavior::finish_consume_stack(g, slot, inv_slot, stack.item, def_food);
            let ev = if is_drink {
                super::blocks::sculk::GameEvent::Drink
            } else {
                super::blocks::sculk::GameEvent::Eat
            };
            let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
            super::blocks::sculk::emit_game_event(g, pdim, ev, pos, ev_ctx);
        } else {
            let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Consume, inv_slot, item: stack.item, off_hand, start: now, ticks });
            set_living_flags(g, slot, f);
            let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
            super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::ItemInteractStart, pos, ev_ctx);
        }
        return;
    }

    // 2. Equippable right-click swap (`Equippable.swapWithEquipmentSlot`)
    let equip_target: Option<(usize, String)> = match equippable_override(patch_ref) {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(eq) => {
            if eq.swappable && eq.allows_player {
                eq.player_slot.map(|s| (s, eq.sound))
            } else {
                None
            }
        }
        ComponentOverride::Default => match ukind {
            Uk::Equippable(eq) => Some((eq.slot as usize, eq.sound.to_string())),
            _ => None,
        },
    };
    if let Some((eq_slot, eq_sound)) = equip_target {
        let mut drop_old = Stack::EMPTY;
        let swapped = g.player(slot).is_some_and(|p| {
            let current = p.inv.slots[eq_slot].clone();
            if !(creative || !crate::item_use::has_binding_curse(&current)) || stack.same_kind(&current) { return false; }
            p.inv.slots[eq_slot] = stack.with_count(1);
            if stack.count <= 1 {
                p.inv.slots[inv_slot] = if current.is_empty() { if creative { stack.clone() } else { Stack::EMPTY } } else { current };
            } else {
                if !creative { p.inv.slots[inv_slot].count -= 1; }
                if !current.is_empty() && p.inv.add(current.clone()) > 0 { drop_old = current; }
            }
            let pkt = p.inventory_packet();
            p.send(pkt);
            true
        });
        if swapped {
            g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
            if !drop_old.is_empty() { super::entity::drop_from_player(g, slot, drop_old, false); }
            super::track::sound_near(g, &eq_sound, SOUND_PLAYERS, eye, 1.0, 1.0, None);
            super::track::equipment_changed(g, slot);
            let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
            super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::Equip, pos, ev_ctx);
        }
        return;
    }

    // 3. BlocksAttacks (`DataComponents.BLOCKS_ATTACKS` / default shield)
    let block_delay: Option<u32> = match blocks_attacks_override(patch_ref) {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(ba) => Some(ba.block_delay_ticks()),
        ComponentOverride::Default => ic.is_shield().then_some(SHIELD_BLOCK_DELAY_TICKS as u32),
    };
    if let Some(delay_ticks) = block_delay {
        let mut st = take_state(slot, eid);
        if ic.is_shield() && now < st.shield_cooldown_until {
            put_state(slot, st);
            return;
        }
        st.using = Some(ActiveUse {
            kind: UseKind::Shield { delay_ticks },
            inv_slot,
            item: stack.item,
            off_hand,
            start: now,
            ticks: 72000,
        });
        put_state(slot, st);
        set_living_flags(g, slot, LIVING_FLAG_HAND_ACTIVE | if off_hand { LIVING_FLAG_OFF_HAND } else { 0 });
    }
}

/// player_action RELEASE_USE_ITEM (6): releases bow/trident/spyglass, cancels eating/drinking, or lowers shield.
pub fn release_use_item(g: &mut Game, slot: usize) {
    let now = g.tick;
    let Some(eid) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.eid) else { return };
    let mut st = take_state(slot, eid);
    let active = st.using.take();
    put_state(slot, st);
    let Some(u) = active else { return };
    set_living_flags(g, slot, 0);

    if u.kind == UseKind::Spear {
        combat_fx::reset_spear_charge(eid);
        return;
    }
    if u.kind == UseKind::Spyglass {
        if let Some(eye) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eye()) {
            super::track::sound_near(g, "minecraft:item.spyglass.stop_using", SOUND_PLAYERS, eye, 1.0, 1.0, None);
        }
        return;
    }

    if u.kind == UseKind::Trident {
        if (now.saturating_sub(u.start) as u32) < 10 { return; }
        let Some((eye, yaw, pitch, creative, stack, pos)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            (!p.dead && p.gamemode != 3 && p.inv.slots[u.inv_slot].item == u.item)
                .then(|| (p.eye(), p.yaw, p.pitch, p.gamemode == 1, p.inv.slots[u.inv_slot].clone(), p.pos))
        }) else { return };
        if stack.damage as i32 + 1 >= super::durability::effective_max_damage(&stack).max(1) { return; }
        let riptide = crate::item_use::trident_riptide_strength(&stack);
        if riptide > 0.0 {
            let (dim, pose) = g.players.get(slot).and_then(|o| o.as_ref()).map_or((rine_world::DimensionId::Overworld, super::player::POSE_STANDING), |p| (p.dim, p.pose));
            let probe = probe_at(g, dim, pos, eye);
            if !(probe.feet_in_water || probe.eye_in_water || is_in_rain(g, dim, pos, pose)) { return; }
            let dir = crate::item_use::multishot_direction(yaw, pitch, 0.0);
            if let Some(p) = g.player(slot) {
                for i in 0..3 { p.vel[i] += dir[i] * riptide as f64; }
                p.spin_attack_ticks = 20;
                p.pose = super::player::POSE_SPIN_ATTACK;
                let (vx, vy, vz) = (p.vel[0], p.vel[1], p.vel[2]);
                p.send(out::entity_motion(eid, vx, vy, vz));
            }
            set_living_flags(g, slot, 0x04);
            super::track::flags_changed(g, slot);
            super::durability::wear(g, slot, u.inv_slot, 1);
            let snd = match crate::item_use::enchantment_level(&stack, "riptide").clamp(1, 3) {
                1 => "minecraft:item.trident.riptide_1",
                2 => "minecraft:item.trident.riptide_2",
                _ => "minecraft:item.trident.riptide_3",
            };
            super::track::sound_near(g, snd, SOUND_PLAYERS, eye, 1.0, 1.0, None);
            return;
        }
        let pdim = g.players.get(slot).and_then(|o| o.as_ref()).map_or(rine_world::DimensionId::Overworld, |p| p.dim);
        if !creative {
            super::durability::wear(g, slot, u.inv_slot, 1);
        }
        let thrown_stack = g
            .players
            .get(slot)
            .and_then(|o| o.as_ref())
            .map(|p| p.inv.slots[u.inv_slot].with_count(1))
            .unwrap_or_else(|| stack.with_count(1));
        let ench = crate::combat_data::stack_enchants(&thrown_stack);
        let loyalty = ench.loyalty();
        let channeling = ench.channeling() > 0;
        let impaling = ench.impaling();
        let has_foil = thrown_stack.has_component(crate::components::ids().enchantments);
        let dir = crate::item_use::multishot_direction(yaw, pitch, 0.0);
        let teid = super::entity_data::spawn_directed_arrow(&mut g.entities, &mut g.next_eid, eid, [eye[0], eye[1] - 0.1, eye[2]], dir, 2.5, 8.0, if creative { 2 } else { 1 }, false, super::projectile::ArrowKind::Trident);
        if let Some(si) = g.entities.slot_of(teid) {
            let e = &mut g.entities.list[si];
            e.dim = pdim;
            if loyalty > 0 || has_foil {
                e.spawn_meta = Some(out::frame(out::Meta::new(teid).byte(11, loyalty).boolean(12, has_foil).finish()));
            }
        }
        if loyalty > 0 || channeling || impaling > 0 {
            super::projectile::register_arrow_meta(teid, super::projectile::ArrowMeta {
                loyalty,
                channeling,
                impaling,
                trident_item: Some(thrown_stack),
                ..Default::default()
            });
        }
        if !creative {
            if let Some(p) = g.player(slot) { shrink_slot(p, u.inv_slot); }
            super::track::equipment_changed(g, slot);
        }
        super::track::sound_near(g, "minecraft:item.trident.throw", SOUND_PLAYERS, eye, 1.0, 1.0, None);
        let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
        super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::ProjectileShoot, pos, ev_ctx);
        return;
    }

    if u.kind == UseKind::Bow {
        let power = crate::combat_data::bow_power_for_time(now.saturating_sub(u.start) as u32);
        if power < 0.1 { return; }
        let Some((pdim, eye, yaw, pitch, vel, on_ground, creative, bow_stack, ammo_slot, ammo_stack)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            if p.dead || p.gamemode == 3 || p.inv.slots[u.inv_slot].item != u.item { return None; }
            let bow_stack = p.inv.slots[u.inv_slot].clone();
            let creative = p.gamemode == 1;
            if creative {
                let s = find_arrow_slot(&p.inv).map(|aslot| p.inv.slots[aslot].clone());
                Some((p.dim, p.eye(), p.yaw, p.pitch, p.vel, p.on_ground, true, bow_stack, None, s))
            } else {
                let aslot = find_arrow_slot(&p.inv)?;
                Some((p.dim, p.eye(), p.yaw, p.pitch, p.vel, p.on_ground, false, bow_stack, Some(aslot), Some(p.inv.slots[aslot].clone())))
            }
        }) else { return };
        let (ak, custom_p) = match ammo_stack.as_ref().and_then(|s| rine_data::get().items.get(s.item).map(|it| (s, it.name.as_str()))) {
            Some((_, "minecraft:spectral_arrow")) => (super::projectile::ArrowKind::Spectral, None),
            Some((s, "minecraft:tipped_arrow")) => {
                let (contents, scale) = s.potion_contents();
                let (pr, c) = crate::potion::PotionRef::from_contents(&contents, scale);
                (super::projectile::ArrowKind::Tipped(pr), c)
            }
            _ => (super::projectile::ArrowKind::Normal, None),
        };
        let bow_ench = crate::combat_data::stack_enchants(&bow_stack);
        // `infinity.json`: preserves only plain `minecraft:arrow` (not spectral/tipped) and marks pickup = CREATIVE_ONLY (2).
        let infinite_arrow = bow_ench.infinity() > 0 && matches!(ak, super::projectile::ArrowKind::Normal);
        let ammo_intangible = ammo_stack
            .as_ref()
            .is_some_and(|s| s.has_component(crate::components::ids().intangible_projectile));
        if !infinite_arrow {
            if let Some(aslot) = ammo_slot {
                if let Some(p) = g.player(slot) { shrink_slot(p, aslot); }
                super::track::equipment_changed(g, slot);
            }
        }
        let pickup = if creative || infinite_arrow || ammo_intangible { 2 } else { 1 };
        let crit = power >= 1.0;
        let seed = now.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
        let aeid = g.entities.spawn_player_arrow(&mut g.next_eid, eid, eye, yaw, pitch, vel, on_ground, power, pickup, crit, seed, ak, custom_p);
        let base_dmg = super::projectile::power_base_damage(bow_ench.power());
        let flame = bow_ench.flame() > 0;
        let punch = bow_ench.punch();
        if let Some(si) = g.entities.slot_of(aeid) {
            let custom_col = g.entities.custom_potions.get(&aeid).map(|cp| cp.color());
            let e = &mut g.entities.list[si];
            e.dim = pdim;
            if let super::entity::Kind::Arrow { damage, .. } = &mut e.kind {
                *damage = base_dmg;
            }
            if flame {
                let mut m = out::Meta::new(aeid).byte(0, 0x01);
                if crit { m = m.byte(8, 1); }
                if let Some(col) = custom_col {
                    m = m.varint(11, col);
                }
                e.spawn_meta = Some(out::frame(m.finish()));
            }
        }
        if punch > 0 || flame {
            super::projectile::register_arrow_meta(aeid, super::projectile::ArrowMeta {
                punch,
                flame,
                ..Default::default()
            });
        }
        super::durability::wear(g, slot, u.inv_slot, 1);
        let snd_pitch = 1.0 / (super::entity::rand_f64(seed) as f32 * 0.4 + 1.2) + power * 0.5;
        super::track::sound_near(g, "minecraft:entity.arrow.shoot", SOUND_PLAYERS, eye, 1.0, snd_pitch, None);
        let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
        super::blocks::sculk::emit_game_event(g, pdim, super::blocks::sculk::GameEvent::ProjectileShoot, eye, ev_ctx);
    }
}

/// True when `slot` has held a blocking item up for at least its `block_delay_ticks`.
pub fn is_blocking(slot: usize, eid: i32, now: u64) -> Option<usize> {
    STATE.with(|m| {
        let v = m.borrow();
        let st = v.get(slot)?.as_ref()?;
        if st.eid != eid {
            return None;
        }
        let u = st.using?;
        if let UseKind::Shield { delay_ticks } = u.kind {
            if now >= u.start + delay_ticks as u64 {
                return Some(u.inv_slot);
            }
        }
        None
    })
}

/// Sets shield cooldown and stops active shield use (pure state update, no `Game`).
/// Returns `true` if the player was actively holding the shield.
pub fn disable_shield_state(slot: usize, eid: i32, now: u64, ticks: u32) -> bool {
    let mut st = take_state(slot, eid);
    st.shield_cooldown_until = now.saturating_add(ticks as u64);
    let was_using = st.using.take().is_some();
    put_state(slot, st);
    was_using
}

/// Exhaustion of the player in `slot` (0 when no state exists for `eid`).
pub fn exhaustion_of(slot: usize, eid: i32) -> f32 {
    STATE.with(|m| m.borrow().get(slot).and_then(|s| s.as_ref()).filter(|s| s.eid == eid).map_or(0.0, |s| s.exhaustion))
}

/// Restores saved exhaustion for a player who just joined.
pub fn set_exhaustion(slot: usize, eid: i32, value: f32) {
    let mut st = take_state(slot, eid);
    st.exhaustion = value.clamp(0.0, EXHAUSTION_CAP);
    put_state(slot, st);
}

/// Air supply ticks of the player in `slot` (`MAX_AIR = 300` when no state exists for `eid`).
pub fn air_of(slot: usize, eid: i32) -> i32 {
    STATE.with(|m| m.borrow().get(slot).and_then(|s| s.as_ref()).filter(|s| s.eid == eid).map_or(MAX_AIR, |s| s.air))
}

/// Restores saved air supply ticks (`Air` NBT tag) for a player who just joined.
pub fn set_air(slot: usize, eid: i32, value: i32) {
    let mut st = take_state(slot, eid);
    st.air = value.clamp(DROWN_AT, MAX_AIR);
    put_state(slot, st);
}

/// `FoodData.tickTimer` (`foodTickTimer` NBT tag) of the player in `slot`.
pub fn food_tick_timer_of(slot: usize, eid: i32) -> u32 {
    STATE.with(|m| m.borrow().get(slot).and_then(|s| s.as_ref()).filter(|s| s.eid == eid).map_or(0, |s| s.timer))
}

/// Vanilla `LivingEntity.setIgnoreFallDamageFromCurrentImpulse`: records the impulse
/// impact position and arms a 40-tick grace window (`currentImpulseContextResetGraceTime`).
pub fn set_ignore_fall_damage_from_current_impulse(
    slot: usize,
    eid: i32,
    ignore: bool,
    impact_pos: [f64; 3],
    from_explosion: bool,
) {
    let mut st = take_state(slot, eid);
    if ignore {
        st.current_impulse_grace = st.current_impulse_grace.max(40);
        st.current_impulse_impact_pos = Some(impact_pos);
        st.current_impulse_from_explosion = from_explosion;
    } else {
        st.current_impulse_grace = 0;
    }
    put_state(slot, st);
}

/// Vanilla `MaceItem.calculateImpactPosition`: preserves an earlier lower impulse impact Y.
pub fn calculate_mace_impact_pos(slot: usize, eid: i32, attacker_pos: [f64; 3]) -> [f64; 3] {
    STATE.with(|m| {
        let v = m.borrow();
        if let Some(st) = v.get(slot).and_then(|o| o.as_ref()).filter(|s| s.eid == eid) {
            if let Some(prev) = st.current_impulse_impact_pos {
                if prev[1] <= attacker_pos[1] {
                    return prev;
                }
            }
        }
        attacker_pos
    })
}

/// Vanilla `LivingEntity.resetCurrentImpulseContext`.
pub fn reset_current_impulse_context(slot: usize, eid: i32) {
    let mut st = take_state(slot, eid);
    st.current_impulse_impact_pos = None;
    st.current_impulse_grace = 0;
    st.current_impulse_from_explosion = false;
    put_state(slot, st);
}

/// Returns the active `currentImpulseImpactPos` for `(slot, eid)` if set.
pub fn current_impulse_impact_pos(slot: usize, eid: i32) -> Option<[f64; 3]> {
    STATE.with(|m| {
        m.borrow()
            .get(slot)
            .and_then(|o| o.as_ref())
            .filter(|s| s.eid == eid)
            .and_then(|s| s.current_impulse_impact_pos)
    })
}

/// Hook for WindCharge / BreezeWindCharge explosion knockback on a player (`ServerExplosion.hurtEntities`).
pub fn on_wind_charge_knock(g: &mut Game, slot: usize, impact_pos: [f64; 3]) {
    let Some((eid, pos)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.eid, p.pos)) else {
        return;
    };
    let effective_pos = [pos[0], pos[1].min(impact_pos[1]), pos[2]];
    set_ignore_fall_damage_from_current_impulse(slot, eid, true, effective_pos, true);
}

/// Restores saved `foodTickTimer` for a player who just joined.
pub fn set_food_tick_timer(slot: usize, eid: i32, value: u32) {
    let mut st = take_state(slot, eid);
    st.timer = value;
    put_state(slot, st);
}

/// Adds exhaustion for an action taken by `slot` (attack, mining, damage taken).
/// Ignored for creative, spectator and dead players, as in vanilla.
pub fn exhaust(g: &mut Game, slot: usize, amount: f32) {
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
    if p.dead || !(p.gamemode == 0 || p.gamemode == 2) {
        return;
    }
    let eid = p.eid;
    let mut st = take_state(slot, eid);
    st.exhaustion = (st.exhaustion + amount).min(EXHAUSTION_CAP);
    put_state(slot, st);
}

/// Called once per tick.
pub fn tick(g: &mut Game) {
    prune(&*g);
    anticheat::prune(&*g);
    for slot in 0..g.players.len() {
        let Some(eid) = g.players[slot].as_ref().map(|p| p.eid) else { continue };
        // Player.tick (attack strength recovers) and ServerPlayer.tick (the hit window counts down)
        if let Some(p) = g.players[slot].as_mut() {
            p.attack_ticks = p.attack_ticks.saturating_add(1);
            p.hurt_cooldown = (p.hurt_cooldown - 1).max(0);
        }
        anticheat::tick_spectator_camera(g, slot);
        let mut st = take_state(slot, eid);
        tick_player(g, slot, &mut st);
        put_state(slot, st);
        anticheat::tick_player_anticheat_and_motion(g, slot);
    }
    g.tick_advancements_tick();
    combat_fx::tick_player_cramming(g);
    combat_fx::tick_combat_trackers(g);
    anticheat::tick_enchanted_arrows(g);
}

fn tick_player(g: &mut Game, slot: usize, st: &mut PlayerSurvival) {
    let now = g.tick;
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
    if p.dead {
        st.reset();
        return;
    }
    let eid = p.eid;
    let gm = p.gamemode;
    let dim = p.dim;
    let pos = p.pos;
    let mut eye = p.eye();
    let on_ground = p.on_ground;
    let sprinting = p.sprinting;
    let held_slot = 36 + p.held as usize;
    let sneaking = p.sneaking;
    let sleeping = p.sleep.is_some();
    let can_freeze = can_player_freeze(gm, &p.inv);
    let (mut cancel_use, mut finish_consume, mut finish_spyglass, mut finish_horn, mut finish_bundle) = (false, false, false, false, false);
    let (mut bundle_drop_slot, mut brush_tick, mut spear_tick): (Option<(usize, u64)>, Option<(usize, u64)>, Option<(usize, u64)>) = (None, None, None);
    let mut xbow_sound: Option<&'static str> = None;
    let mut xbow_finish: Option<usize> = None;
    if let Some(u) = &mut st.using {
        let stack = &p.inv.slots[u.inv_slot];
        let slot_ok = u.off_hand || u.inv_slot == held_slot;
        if gm == 3 || !slot_ok || stack.is_empty() || stack.item != u.item {
            cancel_use = true;
        } else {
            match &mut u.kind {
                UseKind::Consume if now >= u.start + u.ticks as u64 => finish_consume = true,
                UseKind::Spyglass if now >= u.start + u.ticks as u64 => finish_spyglass = true,
                UseKind::GoatHorn if now >= u.start + u.ticks as u64 => finish_horn = true,
                UseKind::Bundle => {
                    let elapsed = now.saturating_sub(u.start);
                    if elapsed < u.ticks as u64 && crate::item_use::bundle::use_tick_should_drop(elapsed) { bundle_drop_slot = Some((u.inv_slot, elapsed)); }
                    if elapsed + 1 >= u.ticks as u64 { finish_bundle = true; }
                }
                UseKind::Brush => {
                    let elapsed = now.saturating_sub(u.start);
                    if elapsed < u.ticks as u64 { brush_tick = Some((u.inv_slot, elapsed)); }
                    if elapsed + 1 >= u.ticks as u64 { cancel_use = true; }
                }
                UseKind::Spear => {
                    spear_tick = Some((u.inv_slot, now.saturating_sub(u.start)));
                }
                UseKind::Crossbow { charge_ticks, played_start, played_mid } => {
                    let elapsed = now.saturating_sub(u.start) as f32;
                    let pct = elapsed / (*charge_ticks).max(1) as f32;
                    if pct >= 0.2 && !*played_start {
                        *played_start = true;
                        xbow_sound = Some("minecraft:item.crossbow.loading_start");
                    }
                    if pct >= 0.5 && !*played_mid {
                        *played_mid = true;
                        xbow_sound = Some("minecraft:item.crossbow.loading_middle");
                    }
                    if pct >= 1.0 && crate::item_use::crossbow_charged(stack).is_empty() {
                        xbow_finish = Some(u.inv_slot);
                    }
                }
                _ => {}
            }
        }
    }
    let mut probe = probe_at(g, dim, pos, eye);
    // Entity.updateFluidInteraction and baseTick, LivingEntity.handleOnClimbable,
    // HoneyBlock.entityInside and Player.tick: water, climbing, honey and flight
    // reset the fall, lava halves it.
    let mut flags_dirty = false;
    let mut wear_elytra = false;
    let mut pose_changed = false;
    let (next_swim, next_pose) = {
        let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else { return };
        // Vanilla `Entity.updateSwimming`
        let swim = if p.swimming {
            p.sprinting && probe.feet_in_water && !sleeping && gm != 3
        } else {
            p.sprinting && probe.eye_in_water && probe.feet_in_water && !sleeping && gm != 3
        };
        let mut desired = p.desired_pose();
        if swim && !sleeping {
            desired = super::player::POSE_SWIMMING;
        } else if !swim && p.swimming {
            desired = if p.sleep.is_some() {
                super::player::POSE_SLEEPING
            } else if p.fall_flying {
                super::player::POSE_FALL_FLYING
            } else if p.spin_attack_ticks > 0 {
                super::player::POSE_SPIN_ATTACK
            } else if p.sneaking && !p.flying {
                super::player::POSE_CROUCHING
            } else {
                super::player::POSE_STANDING
            };
        }
        // Vanilla `Player.updatePlayerPose` scaled by `Attributes.SCALE`
        let pose = compute_player_pose_scaled(g.dim_world(dim), pos, p.pose, desired, gm == 3, p.scale);
        (swim, pose)
    };
    if let Some(p) = g.player(slot) {
        if next_swim != p.swimming {
            p.swimming = next_swim;
            flags_dirty = true;
        }
        if next_pose != p.pose {
            p.pose = next_pose;
            pose_changed = true;
            flags_dirty = true;
        }
        if st.current_impulse_grace > 0 {
            st.current_impulse_grace -= 1;
        }
        if st.current_impulse_grace == 0
            && st.current_impulse_impact_pos.is_some()
            && (on_ground
                || probe.feet_in_water
                || probe.eye_in_water
                || probe.feet_climbable
                || p.flying
                || p.fall_flying)
        {
            st.current_impulse_impact_pos = None;
            st.current_impulse_from_explosion = false;
        }
        if probe.feet_in_water
            || probe.eye_in_water
            || p.flying
            || p.fall_flying
            || probe.feet_climbable
            || probe.feet_honey
            || probe.in_cobweb
            || probe.in_berry_bush_any
            || probe.feet_powder_snow
            || probe.eye_powder_snow
        {
            p.fall_distance = 0.0;
        } else if probe.feet_in_lava {
            p.fall_distance *= 0.5;
        }
        // Elytra glide tick (`LivingEntity.updateFallFlying`): 1 damage / 20 ticks, respects Unbreaking & max_damage
        if p.fall_flying {
            if p.on_ground || p.flying || probe.feet_in_water || !crate::item_use::can_elytra_glide(&p.inv.slots[crate::item_use::SLOT_CHEST]) {
                p.fall_flying = false;
                p.fall_flying_ticks = 0;
                p.pose = p.desired_pose();
                pose_changed = true;
                flags_dirty = true;
            } else {
                p.fall_flying_ticks = p.fall_flying_ticks.saturating_add(1);
                if p.fall_flying_ticks % 20 == 0 && p.gamemode != 1 {
                    wear_elytra = true;
                }
            }
        }
        // Riptide spin attack countdown
        if p.spin_attack_ticks > 0 {
            p.spin_attack_ticks -= 1;
            if p.spin_attack_ticks == 0 {
                p.pose = p.desired_pose();
                pose_changed = true;
                flags_dirty = true;
            }
        }
        if pose_changed {
            eye = p.eye();
        }
    }
    if pose_changed {
        probe = probe_at(g, dim, pos, eye);
    }
    if wear_elytra {
        let should_wear = g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| {
            let chest = &p.inv.slots[crate::item_use::SLOT_CHEST];
            let max = super::durability::effective_max_damage(chest);
            crate::item_use::can_elytra_glide(chest) && max > 1 && (chest.damage as i32) + 1 < max
        });
        if should_wear {
            super::durability::wear(g, slot, crate::item_use::SLOT_CHEST, 1);
        }
    }
    if g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.fall_flying && p.fall_flying_ticks > 0 && p.fall_flying_ticks % 10 == 0) {
        let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
        super::blocks::sculk::emit_game_event(g, dim, super::blocks::sculk::GameEvent::ElytraGlide, pos, ev_ctx);
    }
    if flags_dirty {
        if g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.spin_attack_ticks == 0 && st.using.is_none()) {
            set_living_flags(g, slot, 0);
        }
        super::track::flags_changed(g, slot);
    }

    if let Some(snd) = xbow_sound {
        super::track::sound_near(g, snd, SOUND_PLAYERS, pos, 0.5, 1.0, None);
    }
    if let Some(xslot) = xbow_finish {
        let ammo = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            let creative = p.gamemode == 1;
            if let Some(aslot) = find_crossbow_ammo(&p.inv) {
                Some((Some(aslot), p.inv.slots[aslot].with_count(1), creative))
            } else if creative {
                let arrow = rine_data::get().items.by_name("arrow").map_or(0, |i| i.id);
                (arrow != 0).then(|| (None, crate::stack::Stack::new(arrow, 1), true))
            } else {
                None
            }
        });
        if let Some((aslot, proj_stack, creative)) = ammo {
            if let Some(p) = g.player(slot) {
                if !creative {
                    if let Some(sidx) = aslot {
                        let s = &mut p.inv.slots[sidx];
                        s.count -= 1;
                        if s.count <= 0 {
                            *s = crate::stack::Stack::EMPTY;
                        }
                        let sid = p.inv.state_id;
                        let cur = p.inv.slots[sidx].clone();
                        p.send(out::container_slot(0, sid, sidx as i16, &cur));
                    }
                }
                let multishot = crate::item_use::enchantment_level(&p.inv.slots[xslot], "multishot") > 0;
                let projs = if multishot {
                    // `CrossbowItem.useItem`: Multishot side arrows carry `minecraft:intangible_projectile`.
                    let mut side = proj_stack.clone();
                    side.set_component_nbt(
                        crate::components::ids().intangible_projectile,
                        rine_protocol::nbt::Tag::compound(),
                    );
                    vec![proj_stack, side.clone(), side]
                } else {
                    vec![proj_stack]
                };
                crate::item_use::set_crossbow_charged(&mut p.inv.slots[xslot], &projs);
                let sid = p.inv.state_id;
                let cur = p.inv.slots[xslot].clone();
                p.send(out::container_slot(0, sid, xslot as i16, &cur));
            }
            let pitch_snd = 1.0 / (super::entity::rand_f64(now ^ (eid as u64)) as f32 * 0.5 + 1.0) + 0.2;
            super::track::sound_near(g, "minecraft:item.crossbow.loading_end", SOUND_PLAYERS, pos, 1.0, pitch_snd, None);
            super::track::equipment_changed(g, slot);
        }
        st.using = None;
        set_living_flags(g, slot, 0);
    }

    if let Some((bslot, elapsed)) = bundle_drop_slot {
        let dropped = g.player(slot).and_then(|p| {
            let mut st_b = p.inv.slots[bslot].clone();
            let item = crate::item_use::bundle::remove_one(&mut st_b)?;
            p.inv.slots[bslot] = st_b;
            let sid = p.inv.state_id;
            let cur = p.inv.slots[bslot].clone();
            p.send(out::container_slot(0, sid, bslot as i16, &cur));
            Some(item)
        });
        if let Some(item) = dropped {
            let seed = now.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64) ^ elapsed;
            let p1 = 0.8 + super::entity::rand_f64(seed) as f32 * 0.4;
            let p2 = 0.8 + super::entity::rand_f64(seed ^ 1) as f32 * 0.4;
            super::entity::drop_from_player(g, slot, item, true);
            super::track::sound_near(g, "minecraft:item.bundle.remove_one", SOUND_PLAYERS, pos, 0.8, p1, Some(slot));
            super::track::sound_near(g, "minecraft:item.bundle.drop_contents", SOUND_PLAYERS, pos, 0.8, p2, None);
            super::track::equipment_changed(g, slot);
        }
    }

    if let Some((bslot, elapsed)) = brush_tick { if !super::structures::brush::on_use_tick(g, slot, bslot, elapsed) { cancel_use = true; } }
    if let Some((sslot, elapsed)) = spear_tick { combat_fx::tick_kinetic_spear(g, slot, sslot, elapsed); }
    combat_fx::update_player_climbable_location(g, slot, eid, dim, pos, on_ground);

    if cancel_use || finish_spyglass || finish_horn || finish_bundle {
        if cancel_use && st.using.is_some_and(|u| u.kind == UseKind::Spear) {
            combat_fx::reset_spear_charge(eid);
        }
        st.using = None;
        set_living_flags(g, slot, 0);
        if finish_spyglass {
            super::track::sound_near(g, "minecraft:item.spyglass.stop_using", SOUND_PLAYERS, pos, 1.0, 1.0, None);
        }
    }
    if finish_consume {
        complete_meal(g, slot, st);
    }

    // Vanilla `Player.tick` -> `Player.turtleHelmetTick`: wearing `turtle_helmet`
    // while eyes are out of water grants 200 ticks of Water Breathing (ambient=false, particles=false, icon=true).
    if !probe.eye_in_water {
        let th_id = survival_lut().turtle_helmet_item;
        let wearing_turtle = th_id != 0
            && g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| {
                let head = &p.inv.slots[crate::item_use::SLOT_HEAD];
                !head.is_empty() && head.item == th_id
            });
        if wearing_turtle {
            super::cmd::commands::effect::add_effect(
                g,
                eid,
                super::cmd::commands::effect::Effect::new("minecraft:water_breathing", 200, 0, false, false, true),
            );
        }
    }

    // Vanilla `frost_walker.json` (`ReplaceDisk`) & `soul_speed.json` (`location_changed` + `tick`).
    {
        static BOOT_ENCH_LUT: OnceLock<(u16, u16, u16, u16)> = OnceLock::new();
        let &(water_src, frosted_ice, soul_sand_blk, soul_soil_blk) = BOOT_ENCH_LUT.get_or_init(|| {
            let b = &rine_data::get().blocks;
            (
                b.default_state("water"),
                b.default_state("frosted_ice"),
                b.block("soul_sand").map_or(u16::MAX, |bi| bi.id as u16),
                b.block("soul_soil").map_or(u16::MAX, |bi| bi.id as u16),
            )
        });
        let (boots_frost, boots_soul, flying_now) = g
            .players
            .get(slot)
            .and_then(|o| o.as_ref())
            .map_or((0u8, 0u8, false), |p| {
                let b = &p.inv.slots[crate::item_use::SLOT_FEET];
                (
                    crate::item_use::enchantment_level(b, "frost_walker"),
                    crate::item_use::enchantment_level(b, "soul_speed"),
                    p.flying,
                )
            });
        let bpos = [pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32];
        let block_changed = st.last_block_pos != Some(bpos);
        st.last_block_pos = Some(bpos);

        // Frost Walker: freeze water[level=0] disk at y-1 when on ground and block changed.
        if block_changed && on_ground && !flying_now && boots_frost > 0 && frosted_ice != 0 {
            let r = (2 + boots_frost as i32).min(16);
            let r2 = r * r;
            let by = bpos[1] - 1;
            let blocks = &rine_data::get().blocks;
            let mut to_freeze: Vec<rine_protocol::BlockPos> = Vec::new();
            for dx in -r..=r {
                for dz in -r..=r {
                    if dx * dx + dz * dz > r2 {
                        continue;
                    }
                    let (x, z) = (bpos[0] + dx, bpos[2] + dz);
                    let w = g.dim_world(dim);
                    if w.get_block(x, by, z) == water_src && blocks.is_air(w.get_block(x, by + 1, z)) {
                        to_freeze.push(rine_protocol::BlockPos::new(x, by, z));
                    }
                }
            }
            for fp in to_freeze {
                g.dim_world_mut(dim).set_block(fp, frosted_ice);
                let delay = 60 + ((g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (fp.x as u64) ^ ((fp.z as u64) << 16)) % 61) as u64;
                let fi_blk = blocks.state(frosted_ice).block;
                let due = g.tick + delay;
                g.dim_world_mut(dim).redstone.schedule_at(fp, fi_blk, due, 0);
                super::blocks::sculk::emit_block_event(g, dim, super::blocks::sculk::GameEvent::BlockPlace, fp, super::blocks::sculk::EventContext::from_block(frosted_ice));
            }
        }

        // Soul Speed: movement_speed + movement_efficiency modifiers, 4% boot wear on new soul block, soul particles.
        let under_st = g.dim_world(dim).get_block(bpos[0], (pos[1] - 0.500001).floor() as i32, bpos[2]);
        let under_blk = rine_data::get().blocks.state(under_st).block;
        let on_soul = under_blk == soul_sand_blk || under_blk == soul_soil_blk;
        let want_soul = if boots_soul > 0 && !flying_now && (on_soul || (st.soul_speed_active > 0 && !on_ground)) {
            boots_soul
        } else {
            0
        };
        if want_soul != st.soul_speed_active {
            st.soul_speed_active = want_soul;
            let spd_val = (want_soul > 0).then(|| 0.0405 + (want_soul as f64 - 1.0) * 0.0105);
            let eff_val = (want_soul > 0).then_some(1.0);
            if let Some(af) = g.cs.effect.set_transient_attr_mod(
                eid,
                super::cmd::commands::effect::ATTR_MOVEMENT_SPEED,
                "minecraft:enchantment.soul_speed",
                spd_val,
                0,
            ) {
                if let Some(p) = g.player(slot) { p.out.push(af.clone()); }
                super::track::send_to_trackers(g, eid, &af);
            }
            if let Some(af) = g.cs.effect.set_transient_attr_mod(
                eid,
                super::cmd::commands::effect::ATTR_WATER_MOVEMENT_EFFICIENCY + 1,
                "minecraft:enchantment.soul_speed",
                eff_val,
                0,
            ) {
                if let Some(p) = g.player(slot) { p.out.push(af.clone()); }
                super::track::send_to_trackers(g, eid, &af);
            }
        }
        if block_changed && on_ground && on_soul && boots_soul > 0 && !flying_now {
            let sseed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64) ^ (bpos[0] as u64) ^ ((bpos[2] as u64) << 24);
            if super::entity::rand_f64(sseed) < 0.04 {
                super::durability::wear(g, slot, crate::item_use::SLOT_FEET, 1);
            }
        }
        if on_ground && on_soul && boots_soul > 0 && !flying_now && g.tick % 5 == 0 {
            let horiz_sq = st.last_pos.map_or(0.0, |pr| {
                let (dx, dz) = (pos[0] - pr[0], pos[2] - pr[2]);
                dx * dx + dz * dz
            });
            if horiz_sq > 1e-10 {
                let sseed = g.tick.wrapping_mul(0x517C_C1B7_2722_0A95) ^ (eid as u64);
                if let Some(pid) = rine_data::get().registries.id("minecraft:particle_type", "soul") {
                    let pf = out::frame(out::level_particles(pid, false, [pos[0], pos[1] + 0.1, pos[2]], [0.2, 0.0, 0.2], 0.1, 1));
                    super::track::send_near_dim(g, dim, pos, 32.0, None, &pf);
                }
                if super::entity::rand_f64(sseed) < 0.35 {
                    let pitch = 0.6 + (super::entity::rand_f64(sseed ^ 17) as f32) * 0.4;
                    super::track::sound_near_dim(g, dim, "minecraft:particle.soul_escape", SOUND_PLAYERS, pos, 0.6, pitch, None);
                }
            }
        }
    }

    // survival and adventure have hunger, drowning and exposure damage
    let mortal = gm == 0 || gm == 2;
    let max_hp = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
    let natural_regen = g.rules.bool("natural_health_regeneration");
    let difficulty = super::cmd::commands::world::difficulty(g);
    let fx_sum = g.cs.effect.summary(eid);

    let (mut moved_dist, mut move_delta, mut jumped) = (0.0f64, None, false);
    let Some(p) = g.player(slot) else { return };
    let (p_swimming, p_fall_flying, before) = (p.swimming, p.fall_flying, (p.health, p.food, p.saturation));
    let mut s = Stats { health: p.health, food: p.food, saturation: p.saturation, exhaustion: st.exhaustion, timer: st.timer };

    let mut cur_horiz = 0.0f64;
    if let Some(prev) = st.last_pos {
        let (dx, dy, dz) = (pos[0] - prev[0], pos[1] - prev[1], pos[2] - prev[2]);
        let horiz = (dx * dx + dz * dz).sqrt();
        let dist = (horiz * horiz + dy * dy).sqrt();
        moved_dist = dist;
        if dist <= TELEPORT_DIST {
            cur_horiz = horiz;
        }
        if dist <= TELEPORT_DIST && (dx != 0.0 || dy != 0.0 || dz != 0.0) {
            move_delta = Some((dx, dy, dz, horiz, dist));
            jumped = st.prev_on_ground && !on_ground && dy > 0.0;
        }
        if mortal && dist <= TELEPORT_DIST {
            add_exhaustion(&mut s, move_exhaustion(sprinting, probe.eye_in_water, probe.feet_in_water, horiz, dist));
            if jumped { add_exhaustion(&mut s, jump_exhaustion(sprinting)); }
        }
    }
    let prev_horiz = st.prev_horiz_speed;
    st.prev_horiz_speed = if p_fall_flying { cur_horiz } else { 0.0 };
    st.last_pos = Some(pos);
    st.prev_on_ground = on_ground;

    // Vanilla `ServerPlayer.tickRegeneration` runs on Peaceful regardless of food timer.
    peaceful_regen_tick(&mut s, max_hp, natural_regen, difficulty, now);

    let mut starve = false;
    if mortal {
        starve = food_tick_difficulty(&mut s, max_hp, natural_regen, difficulty).starve;
    }
    st.exhaustion = s.exhaustion;
    st.timer = s.timer;

    let changed = (s.health, s.food, s.saturation) != before;
    p.health = s.health;
    p.food = s.food;
    p.saturation = s.saturation;
    if changed {
        p.send(out::set_health(s.health, s.food, s.saturation));
    }

    if starve {
        interact::damage(g, slot, 1.0, "starve");
    }
    // Vanilla `LivingEntity.travelFallFlying` -> `handleFallFlyingCollisions` (`DamageTypes.FLY_INTO_WALL`).
    if p_fall_flying && mortal && prev_horiz > cur_horiz {
        check_elytra_wall_impact(g, slot, prev_horiz, cur_horiz);
    }

    // Powder snow freezing (`PowderSnowBlock.entityInside` + `LivingEntity.aiStep`).
    let in_powder_snow = probe.feet_powder_snow || probe.eye_powder_snow;
    let mut melt_snow: [Option<rine_protocol::BlockPos>; 2] = [None, None];
    let mut extinguished_in_snow = false;
    let mut cur_frozen = 0i32;

    // Fire ticks & extinguishment (`Entity.baseTick` + `BaseFireBlock` + `LavaFluid` + `PowderSnowBlock`)
    if gm != 3 {
        let in_water_or_snow = probe.feet_in_water || probe.eye_in_water || in_powder_snow;
        let mut fire_burn_hit = false;
        let mut fire_flag_changed = false;
        let burn_mult = g
            .players
            .get(slot)
            .and_then(|o| o.as_ref())
            .map_or(1.0, |p| g.cs.effect.attr_value(p.eid, super::cmd::commands::effect::ATTR_BURNING_TIME));
        if let Some(p) = g.player(slot) {
            let was_on_fire = p.fire_ticks > 0;
            if in_water_or_snow {
                if was_on_fire && in_powder_snow {
                    extinguished_in_snow = true;
                    if probe.feet_powder_snow {
                        melt_snow[0] = Some(rine_protocol::BlockPos::new(
                            pos[0].floor() as i32,
                            pos[1].floor() as i32,
                            pos[2].floor() as i32,
                        ));
                    }
                    if probe.eye_powder_snow {
                        let ebp = rine_protocol::BlockPos::new(
                            eye[0].floor() as i32,
                            eye[1].floor() as i32,
                            eye[2].floor() as i32,
                        );
                        if melt_snow[0] != Some(ebp) {
                            melt_snow[1] = Some(ebp);
                        }
                    }
                }
                p.fire_ticks = 0;
            } else if mortal {
                if probe.feet_in_lava {
                    let t = (300.0 * burn_mult).ceil().clamp(0.0, i16::MAX as f64) as i16;
                    p.fire_ticks = p.fire_ticks.max(t);
                } else if probe.feet_fire || probe.feet_soul_fire {
                    let t = (160.0 * burn_mult).ceil().clamp(0.0, i16::MAX as f64) as i16;
                    p.fire_ticks = p.fire_ticks.max(t);
                }
                if p.fire_ticks > 0 {
                    if p.fire_ticks % 20 == 0 && !probe.feet_in_lava {
                        fire_burn_hit = true;
                    }
                    p.fire_ticks -= 1;
                }
            }
            let now_on_fire = p.fire_ticks > 0;
            fire_flag_changed = was_on_fire != now_on_fire;
        }
        for bp in melt_snow.into_iter().flatten() {
            let old_st = g.dim_world_mut(dim).set_block(bp, 0);
            if old_st != 0 {
                // `Level.destroyBlock`: emit break particles + sound (`LevelEvent.PARTICLES_AND_SOUND_DESTROY_BLOCK = 2001`).
                let ev_frame = out::frame(out::level_event(2001, bp, old_st as i32));
                if let Some(p) = g.player(slot) {
                    p.out.push(ev_frame.clone());
                }
                super::track::send_to_trackers(g, eid, &ev_frame);
            }
        }
        if extinguished_in_snow {
            super::track::sound_near(g, "minecraft:entity.generic.extinguish_fire", SOUND_PLAYERS, pos, 0.7, 1.6, None);
        }
        if fire_flag_changed {
            super::track::flags_changed(g, slot);
        }
        if fire_burn_hit {
            interact::damage(g, slot, 1.0, "on_fire");
        }
    }

    // Update `ticks_frozen` for all non-dead players (`LivingEntity.aiStep`).
    if let Some(p) = g.player(slot) {
        let on_fire = p.fire_ticks > 0;
        freeze_tick(&mut p.ticks_frozen, in_powder_snow, can_freeze, on_fire);
        cur_frozen = p.ticks_frozen;
    }
    let frost_slow = if cur_frozen > 0 && !probe.below_air {
        let pct = cur_frozen.min(TICKS_REQUIRED_TO_FREEZE) as f32 / TICKS_REQUIRED_TO_FREEZE as f32;
        Some((-0.05_f32 * pct) as f64)
    } else {
        None
    };
    if g.cs.effect.set_transient_mod(
        eid,
        super::cmd::commands::effect::ATTR_MOVEMENT_SPEED,
        SPEED_MODIFIER_POWDER_SNOW_ID,
        frost_slow,
        0,
    ) {
        super::cmd::commands::effect::sync_attr(g, eid, super::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
    }

    // Vanilla `Entity.checkBelowWorld`: runs for ALL gamemodes (including Creative & Spectator)
    // using per-dimension `min_y - 64` (`-128.0` Overworld, `-64.0` Nether & End).
    let in_void = pos[1] < void_y(dim);
    if env_tick(&mut st.void_cooldown, in_void) {
        interact::damage(g, slot, ENV_DAMAGE, "void");
    }

    if mortal {
        if now % FREEZE_DAMAGE_PERIOD == 0 && cur_frozen >= TICKS_REQUIRED_TO_FREEZE && can_freeze {
            interact::damage(g, slot, FREEZE_DAMAGE, "freeze");
        }

        if env_tick(&mut st.env_cooldown, probe.feet_in_lava) {
            interact::damage(g, slot, ENV_DAMAGE, "lava");
        }

        // Contact block hazards: fire, campfire, magma, cactus, mature sweet berry bush
        let hazard: Option<(&'static str, f32)> = if probe.feet_soul_fire {
            Some(("in_fire", 2.0))
        } else if probe.feet_fire {
            Some(("in_fire", 1.0))
        } else if probe.feet_soul_campfire {
            Some(("campfire", 2.0))
        } else if probe.feet_campfire {
            Some(("campfire", 1.0))
        } else if on_ground
            && !sneaking
            && probe.below_magma
            && !g
                .players
                .get(slot)
                .and_then(|o| o.as_ref())
                .is_some_and(|p| crate::item_use::enchantment_level(&p.inv.slots[crate::item_use::SLOT_FEET], "frost_walker") > 0)
        {
            Some(("hot_floor", 1.0))
        } else if probe.feet_cactus {
            Some(("cactus", 1.0))
        } else if probe.feet_berry_bush && moved_dist > 0.003 && moved_dist <= TELEPORT_DIST {
            Some(("sweet_berry_bush", 1.0))
        } else {
            None
        };
        if let Some((cause, dmg)) = hazard {
            if env_tick(&mut st.hazard_cooldown, true) {
                interact::damage(g, slot, dmg, cause);
            }
        } else {
            st.hazard_cooldown = 0;
        }

        // Wither rose (`WitherRoseBlock.entityInside`): Wither I for 40 ticks.
        if probe.feet_wither_rose {
            super::cmd::commands::effect::add_effect(
                g,
                eid,
                super::cmd::commands::effect::Effect::new("minecraft:wither", 40, 0, false, true, true),
            );
        }

        // Drowning (`LivingEntity.baseTick`): skipped in bubble columns or under Water Breathing;
        // Respiration (`Attributes.OXYGEN_BONUS`) probabilistically preserves air.
        let underwater_lose_air = probe.eye_in_water && !probe.eye_bubble_column && !fx_sum.water_breathing();
        let oxygen_bonus = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_OXYGEN_BONUS);
        let r01 = super::entity::rand_f64(now.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64));
        if air_tick_with(&mut st.air, underwater_lose_air, oxygen_bonus, r01) {
            interact::damage(g, slot, DROWN_DAMAGE, "drown");
        }

        // Suffocation takes precedence over world border damage (`LivingEntity.baseTick`).
        let pscale = g.players.get(slot).and_then(|o| o.as_ref()).map_or(1.0, |p| p.scale);
        if !sleeping && is_in_wall_scaled(g.dim_world(dim), eye, pscale) {
            interact::damage(g, slot, 1.0, "in_wall");
        } else if let Some(bdmg) = g.cs.world.border.damage_at(pos, now) {
            interact::damage(g, slot, bdmg, "outside_border");
        }
    }

    if st.air != st.air_sent {
        st.air_sent = st.air;
        let alive = g.player(slot).is_some_and(|p| !p.dead);
        if alive {
            let f = out::frame(out::Meta::new(eid).varint(AIR_INDEX, st.air).finish());
            send_meta(g, slot, f, false);
        }
    }
    if cur_frozen != st.frozen_sent {
        st.frozen_sent = cur_frozen;
        let alive = g.player(slot).is_some_and(|p| !p.dead);
        if alive {
            let f = out::frame(out::Meta::new(eid).varint(FREEZE_INDEX, cur_frozen).finish());
            send_meta(g, slot, f, true);
        }
    }
    let mflags = (p_swimming as u8) | ((probe.eye_in_water as u8) << 1) | ((probe.feet_in_water as u8) << 2) | ((probe.feet_climbable as u8) << 3) | ((on_ground as u8) << 4) | ((sprinting as u8) << 5) | ((sneaking as u8) << 6) | ((p_fall_flying as u8) << 7);
    if let Some((horiz, _, _, _, _)) = move_delta {
        if let Some(veid) = anticheat::vehicle_of_eid(g, eid) {
            anticheat::award_vehicle_travel_stat(g, slot, veid, horiz);
        }
    }
    super::cmd::commands::scoreboard::tick_player_stats_and_criteria(g, slot, eid, st.air, sleeping, jumped, mflags, move_delta, &mut st.criteria_cache);
}

/// `FoodData.eat(nutrition, saturationModifier)` from a block (cake slice):
/// saturation gained is `nutrition * modifier * 2`.
pub fn eat_block(g: &mut Game, slot: usize, nutrition: i32, modifier: f32) {
    let Some(eid) = g.player(slot).map(|p| p.eid) else { return };
    g.award_custom_stat(slot, crate::stats::custom::EAT_CAKE_SLICE, 1);
    let mut st = take_state(slot, eid);
    if let Some(p) = g.player(slot) {
        let mut s = Stats { health: p.health, food: p.food, saturation: p.saturation, exhaustion: st.exhaustion, timer: st.timer };
        apply_food(&mut s, nutrition, nutrition as f32 * modifier * 2.0);
        p.health = s.health;
        p.food = s.food;
        p.saturation = s.saturation;
        st.exhaustion = s.exhaustion;
        st.timer = s.timer;
        p.send(out::set_health(s.health, s.food, s.saturation));
    }
    put_state(slot, st);
}

/// `Player.canEat(false)`: hungry, or invulnerable (creative).
pub fn can_eat(p: &super::player::Player) -> bool {
    p.gamemode == 1 || p.food < MAX_FOOD
}

/// Finishes the eaten or drunk item (`Consumable.onConsume` + `FoodProperties.onConsume`
/// + `UseRemainder` + `UseCooldown`).
fn complete_meal(g: &mut Game, slot: usize, st: &mut PlayerSurvival) {
    let Some(e) = st.using.take() else { return };
    set_living_flags(g, slot, 0);
    let ukind = crate::item_use::kind(e.item);
    let is_drink = matches!(ukind, crate::item_use::ItemUseKind::DrinkPotion | crate::item_use::ItemUseKind::OminousBottle)
        || crate::combat_data::consume(e.item).is_some_and(|c| c.is_drink);
    let def_food = food_of(e.item).map(|f| crate::components::item_behavior::FoodSpec {
        nutrition: f.nutrition,
        saturation: f.saturation,
        can_always_eat: f.always,
    });
    super::item_behavior::finish_consume_stack(g, slot, e.inv_slot, e.item, def_food);
    if let Some((pdim, ppos)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.pos)) {
        let ev = if is_drink {
            super::blocks::sculk::GameEvent::Drink
        } else {
            super::blocks::sculk::GameEvent::Eat
        };
        let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, None);
        super::blocks::sculk::emit_game_event(g, pdim, ev, ppos, ev_ctx);
    }
}

/// `Player.canCriticalAttack` terrain part (Overworld wrapper for backwards compatibility).
pub fn crit_terrain_ok(g: &Game, pos: [f64; 3], eye: [f64; 3]) -> bool {
    crit_terrain_ok_in(g, rine_world::DimensionId::Overworld, pos, eye)
}

/// `Player.canCriticalAttack` terrain part in `dim`: not in water, not on a climbable block.
pub fn crit_terrain_ok_in(g: &Game, dim: rine_world::DimensionId, pos: [f64; 3], eye: [f64; 3]) -> bool {
    let probe = probe_at(g, dim, pos, eye);
    !(probe.feet_in_water || probe.eye_in_water || probe.feet_climbable)
}

/// `Entity.checkFallDamage` for one client move, as vanilla
/// `ServerGamePacketListenerImpl.handleMovePlayer` → `doCheckFallDamage`: `dy` is
/// the vertical move of this packet and `on_ground` the client's flag.
pub fn check_fall(g: &mut Game, slot: usize, dy: f64, on_ground: bool) {
    let Some(p) = g.player(slot) else { return };
    let (dim, pos, eye, sneaking) = (p.dim, p.pos, p.eye(), p.sneaking);
    let probe = probe_at(g, dim, pos, eye);
    let Some(p) = g.player(slot) else { return };
    if probe.feet_in_water
        || probe.eye_in_water
        || probe.feet_climbable
        || probe.in_cobweb
        || probe.in_berry_bush_any
        || probe.feet_powder_snow
        || probe.eye_powder_snow
    {
        p.fall_distance = 0.0;
    } else if dy < 0.0 {
        p.fall_distance -= dy;
    }
    if !on_ground {
        return;
    }
    let (fall, may_fly) = (std::mem::take(&mut p.fall_distance), p.gamemode == 1 || p.gamemode == 3);
    if fall > 0.0 {
        if !may_fly && fall >= 2.0 { g.award_custom_stat(slot, crate::stats::custom::FALL_ONE_CM, (fall * 100.0).round() as i32); }
        land(g, slot, dim, fall, pos, sneaking);
    }
}

/// `Block.fallOn` for the block under the feet (vanilla `getOnPosLegacy`, y - 0.2).
fn land(g: &mut Game, slot: usize, dim: rine_world::DimensionId, fall: f64, pos: [f64; 3], sneaking: bool) {
    let y = (pos[1] - 0.2).floor() as i32;
    let state = if (dim.min_y()..=dim.max_y()).contains(&y) {
        g.dim_world(dim).get_block(pos[0].floor() as i32, y, pos[2].floor() as i32)
    } else {
        0
    };
    let kind = survival_lut().land.get(state as usize).copied().unwrap_or(LandKind::Normal);
    match kind {
        LandKind::Hay => {
            cause_fall(g, slot, fall, 0.2);
        }
        // Vanilla 26.3 `SlimeBlock.fallOn` (`SlimeBlock.java:15-19`):
        // `if (!entity.isSuppressingBounce()) { entity.causeFallDamage(fallDistance, 0.0F, fall()); }`
        // (No `super.fallOn` fallback in 26.3.)
        LandKind::Slime => {
            if !sneaking {
                cause_fall(g, slot, fall, 0.0);
                if fall > 0.0 {
                    let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, Some(state));
                    super::blocks::sculk::emit_game_event(g, dim, super::blocks::sculk::GameEvent::Bounce, pos, ev_ctx);
                }
            }
        }
        LandKind::Honey => {
            super::track::sound_near(g, HONEY_SLIDE, SOUND_NEUTRAL, pos, 1.0, 1.0, None);
            if let Some(eid) = g.player(slot).map(|p| p.eid) {
                let pkt = super::out::entity_event(eid, 54); // EntityEvent.HONEY_JUMP
                let f = super::out::frame(pkt.clone());
                if let Some(p) = g.player(slot) {
                    p.send(pkt);
                }
                super::track::send_to_trackers(g, eid, &f);
            }
            cause_fall(g, slot, fall, 0.2);
        }
        // PowderSnowBlock.fallOn: sounds only, the snow takes no damage
        LandKind::PowderSnow => {
            if fall >= 4.0 {
                let sound = if fall < 7.0 { SMALL_FALL } else { BIG_FALL };
                super::track::sound_near(g, sound, SOUND_NEUTRAL, pos, 1.0, 1.0, None);
            }
        }
        // Block.fallOn: beds halve the distance (fallDistanceReduction 0.5), modifier 1
        LandKind::HalfFall => {
            cause_fall(g, slot, fall * 0.5, 1.0);
        }
        // PointedDripstoneBlock.fallOn: stalagmite tip deals 2x damage with +2.5 fall distance
        LandKind::Stalagmite => {
            cause_fall_with(g, slot, fall + 2.5, 2.0, "stalagmite");
        }
        // FarmlandBlock.fallOn: normal fall damage + random trample to dirt when fall > 0.5
        LandKind::Farmland => {
            cause_fall(g, slot, fall, 1.0);
            let is_spectator = g.player(slot).is_none_or(|p| p.gamemode == 3);
            if !is_spectator {
                let bx = pos[0].floor() as i32;
                let bz = pos[2].floor() as i32;
                let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    ^ ((bx as u64) << 32)
                    ^ ((bz as u64) & 0xFFFF_FFFF)
                    ^ (slot as u64);
                let rf = super::entity::rand_f64(seed) as f32;
                if super::entity::ai::fluid::should_trample_farmland(fall, 0.6, 1.8, rf, true) {
                    static DIRT_ST: OnceLock<u16> = OnceLock::new();
                    let dirt = *DIRT_ST.get_or_init(|| rine_data::get().blocks.default_state("dirt"));
                    let bp = rine_protocol::BlockPos::new(bx, y, bz);
                    if dim == rine_world::DimensionId::Overworld {
                        super::redstone::set_block(g, bp, dirt);
                    } else {
                        g.dim_world_mut(dim).set_block(bp, dirt);
                    }
                }
            }
        }
        LandKind::Normal => {
            cause_fall(g, slot, fall, 1.0);
            anticheat::mechanics::apply_player_bounciness_on_land(g, slot, fall, 0.0, sneaking);
        }
    }
}

/// `LivingEntity.causeFallDamage`: respects `slow_falling`, `safe_fall_distance`,
/// and `fall_damage_multiplier` attributes, then plays the fall sound.
fn cause_fall(g: &mut Game, slot: usize, distance: f64, modifier: f32) -> bool {
    cause_fall_with(g, slot, distance, modifier, "fall")
}

fn cause_fall_with(g: &mut Game, slot: usize, distance: f64, modifier: f32, cause: &'static str) -> bool {
    let Some((eid, dim, pos)) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| (p.eid, p.dim, p.pos)) else {
        return false;
    };
    if distance > 0.0 {
        g.check_fall_from_height_advancements(slot, dim.index() as u8, [pos[0], pos[1] + distance, pos[2]], pos);
    }
    if g.cs.effect.summary(eid).slow_falling() {
        return false;
    }
    // Vanilla `LivingEntity.causeFallDamage`: `currentImpulseImpactPos` suppresses fall damage
    // when landing at or above the impulse impact Y (wind charge / wind burst / mace smash).
    let (effective_distance, exp_imp) = {
        let mut st = take_state(slot, eid);
        let exp_imp = st.current_impulse_from_explosion.then_some(st.current_impulse_impact_pos).flatten();
        let eff = if let Some(impact) = st.current_impulse_impact_pos {
            let eff_dist = distance.min(impact[1] - pos[1]);
            if eff_dist <= 0.0 {
                st.current_impulse_impact_pos = None;
                st.current_impulse_grace = 0;
                st.current_impulse_from_explosion = false;
            } else if st.current_impulse_grace == 0 {
                st.current_impulse_impact_pos = None;
                st.current_impulse_from_explosion = false;
            }
            eff_dist
        } else {
            distance
        };
        put_state(slot, st);
        (eff, exp_imp)
    };
    if let Some(imp) = exp_imp {
        g.check_fall_after_explosion_advancements(slot, dim.index() as u8, imp, pos, None);
    }
    if effective_distance <= 0.0 {
        return false;
    }
    let safe_dist = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_SAFE_FALL_DISTANCE);
    let attr_mult = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_FALL_DAMAGE_MULT) as f32;
    let dmg = ((effective_distance + 1e-6 - safe_dist) * (modifier * attr_mult) as f64).floor() as i32;
    if dmg <= 0 || !interact::damage(g, slot, dmg as f32, cause) {
        return false;
    }
    reset_current_impulse_context(slot, eid);
    let Some(at) = g.player(slot).map(|p| p.pos) else { return true };
    let sound = if dmg > 4 { BIG_FALL } else { SMALL_FALL };
    super::track::sound_near(g, sound, SOUND_NEUTRAL, at, 1.0, 1.0, None);
    true
}

#[cfg(test)]
#[path = "survival_tests.rs"]
mod survival_tests;
