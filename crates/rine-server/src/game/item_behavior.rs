//! Gameplay runtime for vanilla 26.3 item behavior components:
//! `Consumable`, `FoodProperties`, `UseRemainder`, `UseCooldown`,
//! `DeathProtection`, `BlocksAttacks`, `Equippable`, `Weapon`, and `ConsumeEffect`.

use super::{entity, out, Game};
use crate::components::item_behavior::{
    blocks_attacks_override, death_protection_override, use_cooldown_override,
    weapon_disable_blocking_seconds, ComponentOverride, ConsumeEffectSpec,
};
use crate::stack::Stack;

const SHIELD_BLOCK_SOUND: &str = "minecraft:item.shield.block";

/// Returns `true` if `stack` is currently on cooldown (`ItemCooldowns.isOnCooldown`).
#[inline]
pub fn is_item_on_cooldown(p: &super::player::Player, stack: &Stack, now: u64) -> bool {
    if let ComponentOverride::Custom(cd) = use_cooldown_override(stack.patch.as_deref()) {
        if let Some(ref grp) = cd.cooldown_group {
            return p.custom_cooldowns.get(grp).is_some_and(|&ready| now < ready);
        }
    }
    p.cooldowns.get(&stack.item).is_some_and(|&ready| now < ready)
}

/// Applies `ticks` cooldown to `stack`'s cooldown group (`ItemCooldowns.addCooldown`).
pub fn add_item_cooldown(p: &mut super::player::Player, stack: &Stack, now: u64, ticks: u32) {
    if ticks == 0 {
        return;
    }
    let ready = now.saturating_add(ticks as u64);
    if let ComponentOverride::Custom(cd) = use_cooldown_override(stack.patch.as_deref()) {
        if let Some(grp) = cd.cooldown_group {
            p.send(out::cooldown(&grp, ticks as i32));
            p.custom_cooldowns.insert(grp, ready);
            return;
        }
    }
    p.cooldowns.insert(stack.item, ready);
    if let Some(info) = rine_data::get().items.get(stack.item) {
        p.send(out::cooldown(&info.name, ticks as i32));
    }
}

/// Executes a list of vanilla `ConsumeEffect`s (shared by `Consumable.onConsume` and `DeathProtection.applyEffects`).
pub fn apply_consume_effects(
    g: &mut Game,
    slot: usize,
    eid: i32,
    effects: &[ConsumeEffectSpec],
    seed: u64,
) {
    let rnd = |k: u64| super::entity::rand_f64(seed.wrapping_add(k));
    for (idx, fx) in effects.iter().enumerate() {
        let base_k = 200 + (idx as u64) * 64;
        match fx {
            ConsumeEffectSpec::ApplyEffects { effects: list, probability } => {
                if *probability < 1.0 && (rnd(base_k) as f32) >= *probability {
                    continue;
                }
                for m in list {
                    let Some(edef) = crate::potion::effect_def(m.effect_id) else { continue };
                    match m.effect_id {
                        crate::potion::EFF_INSTANT_HEALTH => {
                            let heal = (4 << (m.amplifier as u32).min(4)) as f32;
                            let max_hp = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
                            if let Some(p) = g.player(slot) {
                                p.health = (p.health + heal).min(max_hp);
                                let (h, f, sat) = (p.health, p.food, p.saturation);
                                p.send(out::set_health(h, f, sat));
                            }
                        }
                        crate::potion::EFF_INSTANT_DAMAGE => {
                            let dmg = (6 << (m.amplifier as u32).min(4)) as f32;
                            super::interact::damage(g, slot, dmg, "magic");
                        }
                        crate::potion::EFF_SATURATION => {
                            super::survival::eat_block(g, slot, m.amplifier + 1, 1.0);
                        }
                        _ => {
                            let eff = super::cmd::commands::effect::Effect::new(
                                edef.id,
                                m.duration,
                                m.amplifier,
                                m.ambient,
                                m.show_particles,
                                m.show_icon,
                            );
                            super::cmd::commands::effect::add_effect(g, eid, eff);
                        }
                    }
                }
            }
            ConsumeEffectSpec::RemoveEffects(ids_list) => {
                for &mid in ids_list {
                    if let Some(edef) = crate::potion::effect_def(mid) {
                        super::cmd::commands::effect::remove_one(g, eid, edef.id);
                    }
                }
            }
            ConsumeEffectSpec::ClearAllEffects => {
                super::cmd::commands::effect::remove_all(g, eid);
            }
            ConsumeEffectSpec::TeleportRandomly { diameter, .. } => {
                teleport_randomly(g, slot, *diameter as f64, seed.wrapping_add(base_k));
            }
            ConsumeEffectSpec::PlaySound(snd) => {
                if let Some(at) = g.player(slot).map(|p| p.pos) {
                    super::track::sound_near(g, snd, super::survival::SOUND_PLAYERS, at, 1.0, 1.0, None);
                }
            }
        }
    }
}

/// `TeleportRandomlyConsumeEffect.apply`: 16 attempts within `diameter`, resets fall distance.
pub fn teleport_randomly(g: &mut Game, slot: usize, diameter: f64, seed: u64) {
    let rnd = |k: u64| super::entity::rand_f64(seed.wrapping_add(k));
    let Some((orig, yaw, pitch)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.pos, p.yaw, p.pitch)) else {
        return;
    };
    let b = &rine_data::get().blocks;
    let mut dest = None;
    for attempt in 0..16u64 {
        let tx = orig[0] + (rnd(100 + attempt * 3) - 0.5) * diameter;
        let mut ty = (orig[1] + (rnd(101 + attempt * 3) - 0.5) * diameter)
            .clamp(rine_world::MIN_Y as f64 + 1.0, rine_world::MAX_Y as f64 - 2.0);
        let tz = orig[2] + (rnd(102 + attempt * 3) - 0.5) * diameter;
        let (bx, bz) = (tx.floor() as i32, tz.floor() as i32);
        if !g.world.is_loaded(bx, bz) {
            continue;
        }
        let mut by = ty.floor() as i32;
        while by > rine_world::MIN_Y && b.has(g.world.get_block(bx, by - 1, bz), rine_data::blocks::flag::NO_COLLISION) {
            by -= 1;
        }
        let below = g.world.get_block(bx, by - 1, bz);
        let feet = g.world.get_block(bx, by, bz);
        let head = g.world.get_block(bx, by + 1, bz);
        if !b.has(below, rine_data::blocks::flag::NO_COLLISION)
            && !b.has(below, rine_data::blocks::flag::WATER)
            && !b.has(below, rine_data::blocks::flag::LAVA)
            && b.has(feet, rine_data::blocks::flag::NO_COLLISION)
            && b.has(head, rine_data::blocks::flag::NO_COLLISION)
            && !b.has(feet, rine_data::blocks::flag::WATER)
            && !b.has(feet, rine_data::blocks::flag::LAVA)
        {
            ty = by as f64;
            dest = Some([tx, ty, tz]);
            break;
        }
    }
    if let Some(d) = dest {
        super::track::sound_near(g, "minecraft:item.chorus_fruit.teleport", super::survival::SOUND_PLAYERS, orig, 1.0, 1.0, None);
        if let Some(p) = g.player(slot) {
            p.fall_distance = 0.0;
            p.teleport(d[0], d[1], d[2], yaw, pitch);
        }
        super::track::sound_near(g, "minecraft:item.chorus_fruit.teleport", super::survival::SOUND_PLAYERS, d, 1.0, 1.0, None);
    }
}

/// `LivingEntity.applyItemBlocking` + `BlocksAttacks`: returns `(remaining_damage, fully_blocked)`.
pub fn try_block_attack(
    g: &mut Game,
    slot: usize,
    eid: i32,
    ppos: [f64; 3],
    pyaw: f32,
    amount: f32,
    cause: &str,
    attacker: Option<(i32, [f64; 3])>,
) -> (f32, bool) {
    let Some(shield_slot) = super::survival::is_blocking(slot, eid, g.tick) else {
        return (amount, false);
    };
    let Some(shield_stack) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.inv.slots[shield_slot].clone()) else {
        return (amount, false);
    };
    let ba_ov = blocks_attacks_override(shield_stack.patch.as_deref());
    let bypassed = match &ba_ov {
        ComponentOverride::Removed => true,
        ComponentOverride::Custom(ba) => ba.is_bypassed_by(cause),
        ComponentOverride::Default => crate::combat_data::bypasses_shield(cause),
    };
    if bypassed {
        return (amount, false);
    }
    let angle = if let Some((_, from)) = attacker {
        let yaw_rad = pyaw.to_radians() as f64;
        let (vx, vz) = (-yaw_rad.sin(), yaw_rad.cos());
        let (dx, dz) = (from[0] - ppos[0], from[2] - ppos[2]);
        let len = (dx * dx + dz * dz).sqrt();
        if len <= 1e-6 {
            0.0
        } else {
            ((vx * dx + vz * dz) / len).clamp(-1.0, 1.0).acos()
        }
    } else {
        std::f64::consts::PI
    };
    let blocked_dmg = match &ba_ov {
        ComponentOverride::Custom(ba) => ba.resolve_blocked_damage(cause, amount, angle),
        ComponentOverride::Default => {
            if angle <= std::f64::consts::FRAC_PI_2 { amount } else { 0.0 }
        }
        ComponentOverride::Removed => 0.0,
    };
    if blocked_dmg <= 0.0 {
        return (amount, false);
    }
    let block_snd = match &ba_ov {
        ComponentOverride::Custom(ba) => ba.block_sound.as_deref(),
        ComponentOverride::Default => Some(SHIELD_BLOCK_SOUND),
        ComponentOverride::Removed => None,
    };
    if let Some(snd) = block_snd {
        super::track::sound_near(g, snd, super::survival::SOUND_NEUTRAL, ppos, 1.0, 0.9, None);
    }
    g.award_custom_stat(slot, crate::stats::custom::DAMAGE_BLOCKED_BY_SHIELD, (blocked_dmg * 10.0).round() as i32);
    g.award_stat(slot, crate::stats::StatKey::used(shield_stack.item), 1);
    let wear = match &ba_ov {
        ComponentOverride::Custom(ba) => ba.item_damage.apply(blocked_dmg),
        ComponentOverride::Default => {
            if blocked_dmg >= 3.0 { (1.0 + blocked_dmg).floor() as i32 } else { 0 }
        }
        ComponentOverride::Removed => 0,
    };
    if wear > 0 {
        super::durability::wear(g, slot, shield_slot, wear);
    }
    if let Some((att_eid, from)) = attacker {
        if !crate::combat_data::is_projectile(cause) {
            if let Some(&att_slot) = g.by_eid.get(&att_eid) {
                let disable_secs = g.players[att_slot].as_ref().map_or(0.0, |ap| {
                    let w = ap.inv.hotbar(ap.held);
                    weapon_disable_blocking_seconds(w.patch.as_deref()).unwrap_or_else(|| {
                        if crate::combat_data::item(w.item).disables_shield() { 5.0 } else { 0.0 }
                    })
                });
                let disable_ticks = match &ba_ov {
                    ComponentOverride::Custom(ba) => ba.disable_blocking_for_ticks(disable_secs),
                    ComponentOverride::Default => (disable_secs * 20.0).round() as u32,
                    ComponentOverride::Removed => 0,
                };
                if disable_ticks > 0 {
                    let tick_now = g.tick;
                    if super::survival::disable_shield_state(slot, eid, tick_now, disable_ticks) {
                        super::survival::release_use_item(g, slot);
                    }
                    if let Some(dp) = g.player(slot) {
                        add_item_cooldown(dp, &shield_stack, tick_now, disable_ticks);
                    }
                    let dis_snd = match &ba_ov {
                        ComponentOverride::Custom(ba) => ba.disable_sound.as_deref(),
                        ComponentOverride::Default => Some(super::survival::SHIELD_DISABLE_SOUND),
                        ComponentOverride::Removed => None,
                    };
                    if let Some(snd) = dis_snd {
                        super::track::sound_near(g, snd, 7, ppos, 0.8, 0.9, None);
                    }
                }
                if let Some(ap) = g.players[att_slot].as_mut() {
                    knock_player(ap, 0.5, ppos[0] - from[0], ppos[2] - from[2]);
                    let (ae, m) = (ap.eid, ap.vel);
                    ap.send(out::entity_motion(ae, m[0], m[1], m[2]));
                }
            } else if let Some(midx) = g.entities.slot_of(att_eid) {
                let e = &mut g.entities.list[midx];
                if !e.removed {
                    let on_g = e.on_ground;
                    let mut v = e.vel;
                    if let entity::Kind::Mob(mob) = &mut e.kind {
                        entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.5, ppos[0] - from[0], ppos[2] - from[2]);
                        e.vel = v;
                        g.entities.extra.push((att_eid, out::frame(out::entity_motion(att_eid, v[0], v[1], v[2]))));
                    }
                }
            }
        }
    }
    let rem = (amount - blocked_dmg).max(0.0);
    if rem <= 0.0 {
        g.check_entity_hurt_player_advancements(slot, true, crate::combat_data::is_projectile(cause));
        (0.0, true)
    } else {
        (rem, false)
    }
}

/// `LivingEntity.checkTotemDeathProtection` + `DeathProtection`: returns `true` if player was saved.
pub fn try_death_protection(g: &mut Game, slot: usize, eid: i32) -> bool {
    let found = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
        let main_slot = 36 + p.held as usize;
        for cand in [main_slot, 45] {
            let st = &p.inv.slots[cand];
            if st.is_empty() { continue; }
            match death_protection_override(st.patch.as_deref()) {
                ComponentOverride::Removed => {}
                ComponentOverride::Custom(fx) => return Some((cand, st.item, Some(fx))),
                ComponentOverride::Default => {
                    if crate::combat_data::item(st.item).is_totem() {
                        return Some((cand, st.item, None));
                    }
                }
            }
        }
        None
    });
    let Some((tslot, item_id, custom_effects)) = found else {
        return false;
    };
    if let Some(p) = g.player(slot) {
        let sl = &mut p.inv.slots[tslot];
        sl.count -= 1;
        if sl.count <= 0 {
            *sl = Stack::EMPTY;
        }
        let sid = p.inv.state_id;
        let it = p.inv.slots[tslot].clone();
        p.send(out::container_slot(0, sid, tslot as i16, &it));
        p.health = 1.0;
        p.fire_ticks = 0;
        let (h, f, s) = (p.health, p.food, p.saturation);
        p.send(out::set_health(h, f, s));
        let ev = out::frame(out::entity_event(eid, 35));
        p.out.push(ev.clone());
        super::track::send_to_trackers(g, eid, &ev);
    }
    super::track::equipment_changed(g, slot);
    g.award_stat(slot, crate::stats::StatKey::used(item_id), 1);
    if let Some(fx) = custom_effects {
        let seed = g.tick ^ ((eid as u64) << 20);
        apply_consume_effects(g, slot, eid, &fx, seed);
    } else {
        super::cmd::commands::effect::remove_all(g, eid);
        super::cmd::commands::effect::add_effect(
            g,
            eid,
            super::cmd::commands::effect::Effect::new("minecraft:regeneration", 900, 1, false, true, true),
        );
        super::cmd::commands::effect::add_effect(
            g,
            eid,
            super::cmd::commands::effect::Effect::new("minecraft:absorption", 100, 1, false, true, true),
        );
        super::cmd::commands::effect::add_effect(
            g,
            eid,
            super::cmd::commands::effect::Effect::new("minecraft:fire_resistance", 800, 0, false, true, true),
        );
    }
    super::track::flags_changed(g, slot);
    g.check_totem_advancements(slot);
    true
}

#[inline]
fn knock_player(p: &mut super::player::Player, strength: f64, dx: f64, dz: f64) {
    let len = (dx * dx + dz * dz).sqrt();
    if len <= 1e-6 {
        return;
    }
    p.vel[0] = p.vel[0] * 0.5 - (dx / len) * strength;
    p.vel[2] = p.vel[2] * 0.5 - (dz / len) * strength;
    if p.on_ground {
        p.vel[1] = (p.vel[1] * 0.5 + strength).min(0.4);
    }
}

/// Finishes consuming an item stack (`Consumable.onConsume` + `FoodProperties.onConsume`
/// + `UseRemainder` + `UseCooldown`).
pub fn finish_consume_stack(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    item_id: u32,
    default_food: Option<crate::components::item_behavior::FoodSpec>,
) {
    use crate::components::item_behavior::{
        consumable_override, food_override, use_remainder_override, ConsumeAnim, FoodSpec,
    };
    const ENTITY_EVENT_USE_COMPLETE: i8 = 9;
    const EAT_SOUND: &str = "minecraft:entity.generic.eat";
    const BURP_SOUND: &str = "minecraft:entity.player.burp";

    let Some(p) = g.player(slot) else { return };
    let eid = p.eid;
    let used_stack = p.inv.slots[inv_slot].clone();
    if used_stack.is_empty() || used_stack.item != item_id {
        return;
    }

    let used_patch = used_stack.patch.as_deref();
    let cons_ov = consumable_override(used_patch);
    if matches!(cons_ov, ComponentOverride::Removed) {
        return;
    }
    let ukind = crate::item_use::kind(item_id);
    let is_potion_drink = matches!(
        ukind,
        crate::item_use::ItemUseKind::DrinkPotion | crate::item_use::ItemUseKind::OminousBottle
    );
    let consume_spec = crate::combat_data::consume(item_id);
    let resolved_food: Option<FoodSpec> = match food_override(used_patch) {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(f) => Some(f),
        ComponentOverride::Default => default_food,
    };
    if matches!(cons_ov, ComponentOverride::Default)
        && !is_potion_drink
        && resolved_food.is_none()
        && consume_spec.is_none()
    {
        return;
    }

    if let Some(food) = resolved_food {
        p.food = (p.food + food.nutrition).clamp(0, super::survival::MAX_FOOD);
        p.saturation = (p.saturation + food.saturation).clamp(0.0, p.food as f32);
    }
    let (h, f, sat) = (p.health, p.food, p.saturation);

    let consumed = p.gamemode != 1;
    let remainder_stack: Option<Stack> = match use_remainder_override(used_patch) {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(tpl) => Some(Stack::with_patch(
            tpl.item,
            tpl.count.max(1),
            tpl.damage,
            tpl.patch.as_deref().cloned(),
        )),
        ComponentOverride::Default => {
            let rem_id = if ukind == crate::item_use::ItemUseKind::DrinkPotion {
                let gb = crate::item_use::glass_bottle_id();
                (gb != 0).then_some(gb)
            } else {
                consume_spec.map(|c| c.remainder_item).filter(|&r| r != 0)
            };
            rem_id.map(|r| Stack::new(r, 1))
        }
    };
    let mut drop_remainder = Stack::EMPTY;
    if consumed {
        let sl = &mut p.inv.slots[inv_slot];
        sl.count -= 1;
        if sl.count <= 0 {
            if let Some(rem) = remainder_stack {
                *sl = rem;
            } else {
                *sl = Stack::EMPTY;
            }
        } else if let Some(rem) = remainder_stack {
            if p.inv.add(rem.clone()) == 0 {
                let inv_pkt = p.inventory_packet();
                p.send(inv_pkt);
            } else {
                drop_remainder = rem;
            }
        }
        let sid = p.inv.state_id;
        let it = p.inv.slots[inv_slot].clone();
        p.send(out::container_slot(0, sid, inv_slot as i16, &it));
    }
    p.send(out::set_health(h, f, sat));
    p.out.push(out::frame(out::entity_event(eid, ENTITY_EVENT_USE_COMPLETE)));
    if !drop_remainder.is_empty() {
        super::entity::drop_from_player(g, slot, drop_remainder, false);
    }
    if consumed {
        super::track::equipment_changed(g, slot);
    }
    g.award_stat(slot, crate::stats::StatKey::used(item_id), 1);
    g.check_consume_advancements(slot, item_id);

    if ukind == crate::item_use::ItemUseKind::OminousBottle {
        let amp = used_stack
            .component_nbt(crate::components::ids().ominous_bottle_amplifier)
            .and_then(|t| t.as_int())
            .unwrap_or(0)
            .clamp(0, 4);
        let eff = super::cmd::commands::effect::Effect::new("minecraft:bad_omen", 120_000, amp, false, true, true);
        super::cmd::commands::effect::add_effect(g, eid, eff);
    } else if is_potion_drink {
        let (contents, scale) = used_stack.potion_contents();
        let mut resolved = Vec::new();
        contents.collect_scaled(scale, &mut resolved);
        for pe in resolved {
            let Some(edef) = crate::potion::effect_def(pe.effect) else { continue };
            match pe.effect {
                crate::potion::EFF_INSTANT_HEALTH => {
                    let heal = (4 << pe.amplifier.min(4)) as f32;
                    let max_hp = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
                    if let Some(p) = g.player(slot) {
                        p.health = (p.health + heal).min(max_hp);
                        let (h, f, sat) = (p.health, p.food, p.saturation);
                        p.send(out::set_health(h, f, sat));
                    }
                }
                crate::potion::EFF_INSTANT_DAMAGE => {
                    let dmg = (6 << pe.amplifier.min(4)) as f32;
                    super::interact::damage(g, slot, dmg, "magic");
                }
                crate::potion::EFF_SATURATION => {
                    super::survival::eat_block(g, slot, pe.amplifier as i32 + 1, 1.0);
                }
                _ => {
                    let eff = super::cmd::commands::effect::Effect::new(
                        edef.id,
                        pe.duration,
                        pe.amplifier as i32,
                        pe.ambient,
                        pe.visible,
                        pe.show_icon,
                    );
                    super::cmd::commands::effect::add_effect(g, eid, eff);
                }
            }
        }
    }

    // `SuspiciousStewEffects.onConsume`: apply every entry as `new MobEffectInstance(effect, duration)`.
    if let Some(rine_protocol::nbt::Tag::List(stew_effects)) =
        used_stack.component_nbt(crate::components::ids().suspicious_stew_effects)
    {
        for entry in stew_effects.iter().take(256) {
            if let Some(mid) = entry
                .get_str("id")
                .and_then(crate::components::potion::effect_id_from_str)
            {
                if let Some(edef) = crate::potion::effect_def(mid) {
                    let dur = entry.get_int_or("duration", 160);
                    let eff = super::cmd::commands::effect::Effect::new(edef.id, dur, 0, false, true, true);
                    super::cmd::commands::effect::add_effect(g, eid, eff);
                }
            }
        }
    }

    let seed = g.tick ^ ((eid as u64) << 20);
    let rnd = |k: u64| super::entity::rand_f64(seed.wrapping_add(k));
    match &cons_ov {
        ComponentOverride::Custom(spec) => {
            apply_consume_effects(g, slot, eid, &spec.on_consume_effects, seed);
        }
        ComponentOverride::Default => {
            if let Some(spec) = consume_spec {
                if spec.clear_all {
                    super::cmd::commands::effect::remove_all(g, eid);
                }
                if let Some(rem_eff) = spec.remove_effect {
                    super::cmd::commands::effect::remove_one(g, eid, rem_eff);
                }
                for (i, fx) in spec.effects.iter().enumerate() {
                    if fx.probability >= 1.0 || (rnd(10 + i as u64) as f32) < fx.probability {
                        let eff = super::cmd::commands::effect::Effect::new(
                            fx.effect_id,
                            fx.duration,
                            fx.amplifier,
                            false,
                            true,
                            true,
                        );
                        super::cmd::commands::effect::add_effect(g, eid, eff);
                    }
                }
            }
            if crate::item_use::is_chorus_fruit(item_id) {
                teleport_randomly(g, slot, 16.0, seed);
            }
        }
        ComponentOverride::Removed => {}
    }

    let now = g.tick;
    match use_cooldown_override(used_patch) {
        ComponentOverride::Custom(cd) => {
            let ticks = cd.ticks();
            if let Some(p) = g.player(slot) {
                add_item_cooldown(p, &used_stack, now, ticks);
            }
        }
        ComponentOverride::Default => {
            if crate::item_use::is_chorus_fruit(item_id) {
                if let Some(p) = g.player(slot) {
                    p.cooldowns.insert(item_id, now.saturating_add(20));
                    p.send(out::cooldown("minecraft:chorus_fruit", 20));
                }
            }
        }
        ComponentOverride::Removed => {}
    }

    let Some(at) = g.player(slot).map(|p| p.pos) else { return };
    match &cons_ov {
        ComponentOverride::Custom(spec) => {
            if spec.animation == ConsumeAnim::Drink {
                super::track::sound_near(g, &spec.sound, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            } else {
                let vol = if rnd(1) < 0.5 { 0.5 } else { 1.0 };
                super::track::sound_near(g, &spec.sound, super::survival::SOUND_NEUTRAL, at, vol, (1.0 + 0.2 * (rnd(2) - rnd(3))) as f32, None);
            }
            if resolved_food.is_some() {
                super::track::sound_near(g, &spec.sound, super::survival::SOUND_NEUTRAL, at, 1.0, (1.0 + 0.4 * (rnd(4) - rnd(5))) as f32, None);
                super::track::sound_near(g, BURP_SOUND, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            }
        }
        _ => {
            if is_potion_drink || consume_spec.is_some_and(|c| c.is_drink) {
                let snd = consume_spec.filter(|c| c.is_drink).map_or("minecraft:entity.generic.drink", |c| c.drink_sound);
                super::track::sound_near(g, snd, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            } else {
                let vol = if rnd(1) < 0.5 { 0.5 } else { 1.0 };
                super::track::sound_near(g, EAT_SOUND, super::survival::SOUND_NEUTRAL, at, vol, (1.0 + 0.2 * (rnd(2) - rnd(3))) as f32, None);
                super::track::sound_near(g, EAT_SOUND, super::survival::SOUND_NEUTRAL, at, 1.0, (1.0 + 0.4 * (rnd(4) - rnd(5))) as f32, None);
                super::track::sound_near(g, BURP_SOUND, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::nbt::Tag;
    use std::sync::{
        atomic::{AtomicBool, AtomicUsize},
        Arc,
    };

    #[test]
    fn suspicious_stew_effects_applies_on_consume() {
        rine_data::init();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rine-stew-test-{}-{nanos}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::unbounded();
        let shared = Arc::new(crate::net::Shared {
            config: cfg,
            online: AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: "StewTester".into(),
            uuid: uuid::Uuid::new_v4(),
            properties: Vec::new(),
            info: crate::net::ClientInfo::default(),
            inbound: in_rx,
            outbound: out_tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)),
            saved: None,
        };
        let eid = g.alloc_eid();
        let mut p = crate::game::player::Player::new(np, 0, eid, [0.5, 64.0, 0.5], 0, 8);
        p.food = 10;
        p.saturation = 0.0;
        let stew_id = rine_data::get().items.by_name("suspicious_stew").unwrap().id;
        let mut stew = Stack::new(stew_id, 1);
        stew.set_component_nbt(
            crate::components::ids().suspicious_stew_effects,
            Tag::List(vec![
                Tag::compound()
                    .with("id", Tag::String("minecraft:saturation".into()))
                    .with("duration", Tag::Int(7)),
                Tag::compound()
                    .with("id", Tag::String("minecraft:night_vision".into()))
                    .with("duration", Tag::Int(100)),
            ]),
        );
        p.inv.slots[36] = stew;
        g.by_eid.insert(eid, 0);
        g.players.push(Some(p));

        let def_food = Some(crate::components::item_behavior::FoodSpec {
            nutrition: 6,
            saturation: 7.2,
            can_always_eat: true,
        });
        finish_consume_stack(&mut g, 0, 36, stew_id, def_food);

        let active = g.cs.effect.effects.get(&eid).expect("player should receive stew effects");
        assert!(active.iter().any(|e| e.id == "minecraft:saturation" && e.dur == 7));
        assert!(active.iter().any(|e| e.id == "minecraft:night_vision" && e.dur == 100));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
