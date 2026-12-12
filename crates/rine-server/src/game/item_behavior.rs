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
                            let heal = 4i32.wrapping_shl(m.amplifier as u32).max(0) as f32;
                            let max_hp = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
                            if let Some(p) = g.player(slot) {
                                p.health = (p.health + heal).min(max_hp);
                                let (h, f, sat) = (p.health, p.food, p.saturation);
                                p.send(out::set_health(h, f, sat));
                            }
                        }
                        crate::potion::EFF_INSTANT_DAMAGE => {
                            let dmg = 6i32.wrapping_shl(m.amplifier as u32).max(0) as f32;
                            super::interact::damage(g, slot, dmg, "magic");
                        }
                        crate::potion::EFF_SATURATION => {
                            super::survival::feed_player(g, slot, m.amplifier + 1, 1.0);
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
                if let Some((dim, at)) = g.player(slot).map(|p| (p.dim, p.pos)) {
                    super::track::sound_near_dim(g, dim, snd, super::survival::SOUND_PLAYERS, at, 1.0, 1.0, None);
                }
            }
        }
    }
}

/// `TeleportRandomlyConsumeEffect.apply`: 16 attempts within `diameter`, resets fall distance.
pub fn teleport_randomly(g: &mut Game, slot: usize, diameter: f64, seed: u64) {
    let rnd = |k: u64| super::entity::rand_f64(seed.wrapping_add(k));
    let Some((dim, orig, yaw, pitch)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.pos, p.yaw, p.pitch)) else { return };
    let (min_y, max_y) = (dim.min_y(), dim.min_y() + dim.logical_height() - 1);
    let b = &rine_data::get().blocks;
    let w = g.dim_world(dim);
    let mut dest = None;
    for attempt in 0..16u64 {
        let tx = orig[0] + (rnd(100 + attempt * 3) - 0.5) * diameter;
        let mut ty = (orig[1] + (rnd(101 + attempt * 3) - 0.5) * diameter)
            .clamp(min_y as f64 + 1.0, (max_y - 1) as f64);
        let tz = orig[2] + (rnd(102 + attempt * 3) - 0.5) * diameter;
        let (bx, bz) = (tx.floor() as i32, tz.floor() as i32);
        if !w.is_loaded(bx, bz) {
            continue;
        }
        let mut by = ty.floor() as i32;
        while by > min_y && b.has(w.get_block(bx, by - 1, bz), rine_data::blocks::flag::NO_COLLISION) {
            by -= 1;
        }
        let below = w.get_block(bx, by - 1, bz);
        let feet = w.get_block(bx, by, bz);
        let head = w.get_block(bx, by + 1, bz);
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
        super::track::sound_near_dim(g, dim, "minecraft:item.chorus_fruit.teleport", super::survival::SOUND_PLAYERS, orig, 1.0, 1.0, None);
        if let Some(p) = g.player(slot) {
            p.fall_distance = 0.0;
            p.teleport(d[0], d[1], d[2], yaw, pitch);
        }
        super::track::sound_near_dim(g, dim, "minecraft:item.chorus_fruit.teleport", super::survival::SOUND_PLAYERS, d, 1.0, 1.0, None);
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
    let Some((dim, shield_stack)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.inv.slots[shield_slot].clone())) else {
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
        super::track::sound_near_dim(g, dim, snd, super::survival::SOUND_NEUTRAL, ppos, 1.0, 0.9, None);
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
    let mut shield_disabled = false;
    if let Some((att_eid, from)) = attacker {
        if !crate::combat_data::is_projectile(cause) {
            let disable_secs = if let Some(&att_slot) = g.by_eid.get(&att_eid) {
                let s = g.players[att_slot].as_ref().map_or(0.0, |ap| {
                    let w = ap.inv.hotbar(ap.held);
                    weapon_disable_blocking_seconds(w.patch.as_deref()).unwrap_or_else(|| if crate::combat_data::item(w.item).disables_shield() { 5.0 } else { 0.0 })
                });
                if let Some(ap) = g.players[att_slot].as_mut() {
                    knock_player(ap, 0.5, ppos[0] - from[0], ppos[2] - from[2]);
                    let (ae, m) = (ap.eid, ap.vel);
                    ap.send(out::entity_motion(ae, m[0], m[1], m[2]));
                }
                s
            } else if let Some(midx) = g.entities.slot_of(att_eid) {
                let e = &mut g.entities.list[midx];
                if !e.removed {
                    let (on_g, ty, mut v) = (e.on_ground, e.ty, e.vel);
                    let mname = rine_data::get().entities.get(ty as u32).map_or("", |ei| ei.name.as_str());
                    let s = if let entity::Kind::Mob(mob) = &mut e.kind {
                        let s = if mname == "warden" { 5.0 } else if let Some(w) = mob.equip.as_deref().map(|eq| eq.mainhand()).filter(|w| !w.is_empty()) {
                            weapon_disable_blocking_seconds(w.patch.as_deref()).unwrap_or_else(|| if crate::combat_data::item(w.item).disables_shield() { 5.0 } else { 0.0 })
                        } else if matches!(mname, "vindicator" | "piglin_brute") { 5.0 } else { 0.0 };
                        entity::ai::knock_mob_dir(mob, &mut v, on_g, 0.5, ppos[0] - from[0], ppos[2] - from[2]);
                        e.vel = v;
                        g.entities.extra.push((att_eid, out::frame(out::entity_motion(att_eid, v[0], v[1], v[2]))));
                        s
                    } else { 0.0 };
                    s
                } else { 0.0 }
            } else { 0.0 };
            let disable_ticks = match &ba_ov {
                ComponentOverride::Custom(ba) => ba.disable_blocking_for_ticks(disable_secs),
                ComponentOverride::Default => (disable_secs * 20.0).round() as u32,
                ComponentOverride::Removed => 0,
            };
            if disable_ticks > 0 {
                shield_disabled = true;
                let tick_now = g.tick;
                let _ = super::survival::disable_shield_state(slot, eid, tick_now, disable_ticks);
                super::survival::set_living_flags(g, slot, 0);
                if let Some(dp) = g.player(slot) { add_item_cooldown(dp, &shield_stack, tick_now, disable_ticks); }
                let dis_snd = match &ba_ov {
                    ComponentOverride::Custom(ba) => ba.disable_sound.as_deref(),
                    ComponentOverride::Default => Some(super::survival::SHIELD_DISABLE_SOUND),
                    ComponentOverride::Removed => None,
                };
                if let Some(snd) = dis_snd { super::track::sound_near_dim(g, dim, snd, 7, ppos, 0.8, 0.9, None); }
            }
        }
    }
    let shield_ev = out::frame(out::entity_event(eid, if shield_disabled { 30 } else { 29 }));
    if let Some(dp) = g.player(slot) { dp.out.push(shield_ev.clone()); }
    super::track::send_to_trackers(g, eid, &shield_ev);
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
    g.check_consume_stack_advancements(slot, &used_stack);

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
                    let heal = 4i32.wrapping_shl(pe.amplifier as u32).max(0) as f32;
                    let max_hp = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
                    if let Some(p) = g.player(slot) {
                        p.health = (p.health + heal).min(max_hp);
                        let (h, f, sat) = (p.health, p.food, p.saturation);
                        p.send(out::set_health(h, f, sat));
                    }
                }
                crate::potion::EFF_INSTANT_DAMAGE => {
                    let dmg = 6i32.wrapping_shl(pe.amplifier as u32).max(0) as f32;
                    super::interact::damage(g, slot, dmg, "magic");
                }
                crate::potion::EFF_SATURATION => {
                    super::survival::feed_player(g, slot, pe.amplifier as i32 + 1, 1.0);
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

    let Some((dim, at)) = g.player(slot).map(|p| (p.dim, p.pos)) else { return };
    match &cons_ov {
        ComponentOverride::Custom(spec) => {
            if spec.animation == ConsumeAnim::Drink {
                super::track::sound_near_dim(g, dim, &spec.sound, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            } else {
                let vol = if rnd(1) < 0.5 { 0.5 } else { 1.0 };
                super::track::sound_near_dim(g, dim, &spec.sound, super::survival::SOUND_NEUTRAL, at, vol, (1.0 + 0.2 * (rnd(2) - rnd(3))) as f32, None);
            }
            if resolved_food.is_some() {
                super::track::sound_near_dim(g, dim, &spec.sound, super::survival::SOUND_NEUTRAL, at, 1.0, (1.0 + 0.4 * (rnd(4) - rnd(5))) as f32, None);
                super::track::sound_near_dim(g, dim, BURP_SOUND, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            }
        }
        _ => {
            if is_potion_drink || consume_spec.is_some_and(|c| c.is_drink) {
                let snd = consume_spec.filter(|c| c.is_drink).map_or("minecraft:entity.generic.drink", |c| c.drink_sound);
                super::track::sound_near_dim(g, dim, snd, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            } else {
                let vol = if rnd(1) < 0.5 { 0.5 } else { 1.0 };
                super::track::sound_near_dim(g, dim, EAT_SOUND, super::survival::SOUND_NEUTRAL, at, vol, (1.0 + 0.2 * (rnd(2) - rnd(3))) as f32, None);
                super::track::sound_near_dim(g, dim, EAT_SOUND, super::survival::SOUND_NEUTRAL, at, 1.0, (1.0 + 0.4 * (rnd(4) - rnd(5))) as f32, None);
                super::track::sound_near_dim(g, dim, BURP_SOUND, super::survival::SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
            }
        }
    }
}

// ------------------------------------------------------------------ Wave 1 DataComponent runtime

/// Vanilla `DebugStickItem.handleInteraction` (`DataComponents.DEBUG_STICK_STATE`).
/// `cycle = false` (LMB): selects next/previous block property and updates `minecraft:debug_stick_state`.
/// `cycle = true` (RMB): cycles selected property value (backward when sneaking) without neighbor updates.
pub fn debug_stick_interact(
    g: &mut Game,
    slot: usize,
    pos: rine_protocol::BlockPos,
    cycle: bool,
    inv_slot: usize,
) -> bool {
    use crate::components::{ids, specs};
    use rine_protocol::text::Text;

    let Some((dim, gm, op, sneaking, stack)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        (p.dim, p.gamemode, p.op, p.sneaking, p.inv.slots[inv_slot].clone())
    }) else {
        return false;
    };
    if stack.is_empty() {
        return false;
    }
    let is_debug_stick = rine_data::get()
        .items
        .get(stack.item)
        .is_some_and(|i| i.name == "minecraft:debug_stick");
    if !is_debug_stick {
        return false;
    }
    // Vanilla `Player.canUseGameMasterBlocks()`: creative mode + operator permission.
    if gm != 1 || !op {
        return false;
    }
    if stack.is_component_removed(ids().debug_stick_state) {
        return false;
    }

    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let blocks = &rine_data::get().blocks;
    let bi = blocks.block_of(state);
    if bi.props.is_empty() {
        if let Some(p) = g.player(slot) {
            let msg = Text::tr("item.minecraft.debug_stick.empty", vec![Text::plain(&bi.name)]);
            p.send(out::system_chat(&msg, true));
        }
        return false;
    }

    let cur_prop = specs::debug_stick_selected_prop(stack.patch.as_deref(), &bi.name);
    let cur_idx = cur_prop
        .as_deref()
        .and_then(|name| bi.props.iter().position(|pr| pr.name == name));

    if cycle {
        let p_idx = cur_idx.unwrap_or(0);
        let prop = &bi.props[p_idx];
        let cur_val = blocks.get_prop(state, &prop.name).unwrap_or("");
        let v_idx = prop.values.iter().position(|v| v == cur_val).unwrap_or(0);
        let next_v_idx = if sneaking {
            if v_idx == 0 { prop.values.len() - 1 } else { v_idx - 1 }
        } else {
            (v_idx + 1) % prop.values.len()
        };
        let next_val = &prop.values[next_v_idx];
        let new_state = blocks.with_prop(state, &prop.name, next_val).unwrap_or(state);
        // Vanilla `Block.UPDATE_CLIENTS | Block.UPDATE_KNOWN_SHAPE`: set block state without neighbor updates.
        g.dim_world_mut(dim).set_block(pos, new_state);
        if let Some(p) = g.player(slot) {
            let msg = Text::tr(
                "item.minecraft.debug_stick.update",
                vec![Text::plain(&prop.name), Text::plain(next_val)],
            );
            p.send(out::system_chat(&msg, true));
        }
        true
    } else {
        let next_p_idx = match cur_idx {
            Some(i) => {
                if sneaking {
                    if i == 0 { bi.props.len() - 1 } else { i - 1 }
                } else {
                    (i + 1) % bi.props.len()
                }
            }
            None => {
                if sneaking { bi.props.len() - 1 } else { 0 }
            }
        };
        let prop = &bi.props[next_p_idx];
        let cur_val = blocks.get_prop(state, &prop.name).unwrap_or("");
        let new_tag = specs::debug_stick_state_with(stack.patch.as_deref(), &bi.name, &prop.name);
        if let Some(p) = g.player(slot) {
            p.inv.slots[inv_slot].set_component_nbt(ids().debug_stick_state, new_tag);
            let sid = p.inv.state_id;
            let updated = p.inv.slots[inv_slot].clone();
            p.send(out::container_slot(0, sid, inv_slot as i16, &updated));
            let msg = Text::tr(
                "item.minecraft.debug_stick.select",
                vec![Text::plain(&prop.name), Text::plain(cur_val)],
            );
            p.send(out::system_chat(&msg, true));
        }
        true
    }
}

/// Vanilla 26.3 `DataComponents.BLOCK_TRANSFORMER` runtime for custom-patched items
/// (e.g. stick with `minecraft:block_transformer="minecraft:axe"`/`hoe`/`shovel`).
/// Returns `Some(true)` if transformed, `Some(false)` if transformer was explicitly removed,
/// or `None` to fall back to default `blocks::tools`.
pub fn try_custom_block_transformer(
    g: &mut Game,
    slot: usize,
    pos: rine_protocol::BlockPos,
    face: u8,
    inv_slot: usize,
) -> Option<bool> {
    use crate::components::specs::block_transformer_override;
    let (dim, stack) = g
        .players
        .get(slot)
        .and_then(|o| o.as_ref())
        .map(|p| (p.dim, p.inv.slots[inv_slot].clone()))?;
    let transformer = match block_transformer_override(stack.patch.as_deref()) {
        ComponentOverride::Default => return None,
        ComponentOverride::Removed => return Some(false),
        ComponentOverride::Custom(id) => id,
    };
    let blocks = &rine_data::get().blocks;
    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let bname = blocks.block_of(state).name.as_str();
    let short_name = bname.strip_prefix("minecraft:").unwrap_or(bname);
    let above_st = g.dim_world(dim).get_block(pos.x, pos.y + 1, pos.z);
    let air_above = blocks.has(above_st, rine_data::blocks::flag::AIR);

    let (new_state, sound, drop_roots, level_ev): (u16, &'static str, bool, Option<i32>) =
        match transformer.as_str() {
            "minecraft:shovel" => {
                if face == 0 || !air_above {
                    return Some(false);
                }
                let ok = matches!(
                    short_name,
                    "grass_block" | "dirt" | "podzol" | "coarse_dirt" | "mycelium" | "rooted_dirt"
                );
                if !ok {
                    return Some(false);
                }
                (blocks.default_state("minecraft:dirt_path"), "minecraft:item.shovel.flatten", false, None)
            }
            "minecraft:hoe" => {
                if short_name == "rooted_dirt" {
                    (blocks.default_state("minecraft:dirt"), "minecraft:item.hoe.till", true, None)
                } else {
                    if face == 0 || !air_above {
                        return Some(false);
                    }
                    let target = match short_name {
                        "grass_block" | "dirt" | "dirt_path" => "minecraft:farmland",
                        "coarse_dirt" => "minecraft:dirt",
                        _ => return Some(false),
                    };
                    (blocks.default_state(target), "minecraft:item.hoe.till", false, None)
                }
            }
            "minecraft:axe" => {
                let stripped = format!("minecraft:stripped_{short_name}");
                if let Some(base_st) = blocks.by_name.get(&stripped).map(|&id| blocks.blocks[id as usize].default_state as u16) {
                    let final_st = blocks
                        .get_prop(state, "axis")
                        .and_then(|ax| blocks.with_prop(base_st, "axis", ax))
                        .unwrap_or(base_st);
                    (final_st, "minecraft:item.axe.strip", false, None)
                } else if let Some(unwaxed) = short_name.strip_prefix("waxed_") {
                    let full = format!("minecraft:{unwaxed}");
                    let Some(&id) = blocks.by_name.get(&full) else {
                        return Some(false);
                    };
                    let mut st = blocks.blocks[id as usize].default_state as u16;
                    for pr in &blocks.block_of(state).props {
                        if let Some(v) = blocks.get_prop(state, &pr.name) {
                            st = blocks.with_prop(st, &pr.name, v).unwrap_or(st);
                        }
                    }
                    (st, "minecraft:item.axe.wax_off", false, Some(3004))
                } else {
                    return Some(false);
                }
            }
            _ => return Some(false),
        };

    if new_state == 0 {
        return Some(false);
    }
    g.dim_world_mut(dim).set_block(pos, new_state);
    super::redstone::placed_dim(g, dim, pos);
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    super::track::sound_near_dim(g, dim, sound, 4, at, 1.0, 1.0, None);
    if let Some(ev_id) = level_ev {
        let f = out::frame(out::level_event(ev_id, pos, 0));
        g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
    }
    if drop_roots {
        if let Some(hr) = super::items::id("hanging_roots") {
            entity::spawn_item_in(g, dim, [at[0], at[1] + 0.6, at[2]], [0.0, 0.1, 0.0], Stack::new(hr, 1), 10);
        }
    }
    super::durability::wear(g, slot, inv_slot, 1);
    Some(true)
}

/// Vanilla 26.3 `DataComponents.COMPOSTABLE` runtime on a composter block.
/// Returns `Some(true)` if custom `compostable` consumed the item, `Some(false)` if explicitly
/// removed/ineligible, or `None` to fall back to default `blocks::uses` composter table.
pub fn try_custom_compost(
    g: &mut Game,
    slot: usize,
    pos: rine_protocol::BlockPos,
    inv_slot: usize,
) -> Option<bool> {
    use crate::components::specs::compostable_spec_override;
    let (dim, gm, stack) = g
        .players
        .get(slot)
        .and_then(|o| o.as_ref())
        .map(|p| (p.dim, p.gamemode, p.inv.slots[inv_slot].clone()))?;
    let spec = match compostable_spec_override(stack.patch.as_deref()) {
        ComponentOverride::Default => return None,
        ComponentOverride::Removed => return Some(false),
        ComponentOverride::Custom(s) => s,
    };
    let blocks = &rine_data::get().blocks;
    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if blocks.block_of(state).name != "minecraft:composter" {
        return None;
    }
    let level: u8 = blocks
        .get_prop(state, "level")
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    if level >= 8 {
        return Some(false);
    }
    if level < 7 {
        let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ ((pos.x as u64) << 16)
            ^ ((pos.z as u64) << 32)
            ^ (level as u64);
        let r = entity::rand_f64(seed) as f32;
        let add = spec.resolve_layers(level, r);
        let new_level = (i32::from(level) + add).clamp(0, 7) as u8;
        let changed = new_level != level;
        if changed {
            let ns = blocks.with_prop(state, "level", &new_level.to_string()).unwrap_or(state);
            let w = g.dim_world_mut(dim);
            w.set_block(pos, ns);
            super::redstone::container_changed(w, pos);
            if new_level == 7 && (dim.min_y()..=dim.max_y()).contains(&pos.y) && w.is_loaded(pos.x, pos.z) {
                w.redstone.schedule_at(pos, blocks.state(ns).block, w.rs_time + 20, super::redstone::core::prio::NORMAL);
            }
        }
        let f = out::frame(out::level_event(1500, pos, i32::from(changed)));
        g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
        g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
        if gm != 1 {
            if let Some(p) = g.player(slot) {
                let sl = &mut p.inv.slots[inv_slot];
                sl.count -= 1;
                if sl.count <= 0 {
                    *sl = Stack::EMPTY;
                }
                let sid = p.inv.state_id;
                let it = p.inv.slots[inv_slot].clone();
                p.send(out::container_slot(0, sid, inv_slot as i16, &it));
            }
            super::track::equipment_changed(g, slot);
        }
    }
    Some(true)
}

/// Collects all custom `minecraft:attribute_modifiers` entries active across a player's
/// 6 equipment slots (`head`, `chest`, `legs`, `feet`, `mainhand`, `offhand`).
/// Returns `(attribute_name, modifier_id, amount, operation_u8)`.
pub fn collect_custom_attribute_modifiers(
    armor: &[Stack; 4],
    mainhand: &Stack,
    offhand: &Stack,
) -> Vec<(String, String, f64, u8)> {
    use crate::components::specs::attribute_modifiers_override;
    let slots: [(&str, &Stack); 6] = [
        ("head", &armor[0]),
        ("chest", &armor[1]),
        ("legs", &armor[2]),
        ("feet", &armor[3]),
        ("mainhand", mainhand),
        ("offhand", offhand),
    ];
    let mut out = Vec::new();
    for (slot_name, st) in slots {
        if st.is_empty() || st.patch.is_none() {
            continue;
        }
        if let ComponentOverride::Custom(list) = attribute_modifiers_override(st.patch.as_deref()) {
            for e in list {
                if e.matches_slot(slot_name) {
                    out.push((e.attribute, e.id, e.amount, e.operation as u8));
                }
            }
        }
    }
    out
}

/// Applies custom `minecraft:attribute_modifiers` from the player's equipped items to `g.cs.effect`
/// and sends `C_UPDATE_ATTRIBUTES` for any changed attribute.
pub fn sync_custom_attribute_modifiers(g: &mut Game, slot: usize) {
    use super::cmd::commands::effect;
    use std::sync::{Mutex, OnceLock};
    const PREFIX: &str = "rine:item_attr/";
    static APPLIED: OnceLock<Mutex<ahash::AHashMap<i32, Vec<(usize, String)>>>> = OnceLock::new();

    let Some((eid, armor, main, off)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        (
            p.eid,
            [p.inv.slots[5].clone(), p.inv.slots[6].clone(), p.inv.slots[7].clone(), p.inv.slots[8].clone()],
            p.inv.hotbar(p.held).clone(),
            p.inv.slots[45].clone(),
        )
    }) else {
        return;
    };
    let active = collect_custom_attribute_modifiers(&armor, &main, &off);
    let mut dirty_attrs = Vec::new();
    let prev = APPLIED
        .get_or_init(|| Mutex::new(ahash::AHashMap::new()))
        .lock()
        .ok()
        .and_then(|mut m| m.remove(&eid))
        .unwrap_or_default();
    for (aidx, scoped_id) in prev {
        if g.cs.effect.set_transient_mod(eid, aidx, &scoped_id, None, 0) && !dirty_attrs.contains(&aidx) {
            dirty_attrs.push(aidx);
        }
    }
    fn attr_index_of(short: &str) -> Option<usize> {
        const NAMES: [&str; 40] = [
            "max_health", "knockback_resistance", "movement_speed", "armor", "armor_toughness",
            "max_absorption", "step_height", "scale", "gravity", "safe_fall_distance",
            "fall_damage_multiplier", "jump_strength", "entity_interaction_range", "oxygen_bonus",
            "burning_time", "explosion_knockback_resistance", "water_movement_efficiency",
            "movement_efficiency", "attack_knockback", "camera_distance", "waypoint_transmit_range",
            "bounciness", "air_drag_modifier", "friction_modifier", "name_tag_distance",
            "below_name_distance", "attack_damage", "attack_speed", "luck", "block_interaction_range",
            "block_break_speed", "submerged_mining_speed", "sneaking_speed", "mining_efficiency",
            "sweeping_damage_ratio", "waypoint_receive_range", "flying_speed", "follow_range",
            "spawn_reinforcements", "tempt_range",
        ];
        NAMES.iter().position(|&n| n == short)
    }
    let mut next_applied = Vec::with_capacity(active.len());
    for (attr, id, amount, op) in active {
        let short = attr.strip_prefix("minecraft:").unwrap_or(&attr);
        if let Some(aidx) = attr_index_of(short) {
            let scoped_id = format!("{PREFIX}{id}");
            if g.cs.effect.set_transient_mod(eid, aidx, &scoped_id, Some(amount), op) && !dirty_attrs.contains(&aidx) {
                dirty_attrs.push(aidx);
            }
            next_applied.push((aidx, scoped_id));
        }
    }
    if !next_applied.is_empty() {
        if let Ok(mut m) = APPLIED.get_or_init(|| Mutex::new(ahash::AHashMap::new())).lock() {
            m.insert(eid, next_applied);
        }
    }
    for aidx in dirty_attrs {
        effect::sync_attr(g, eid, aidx);
    }
}

/// Vanilla `Player.cannotAttackWithItem` (`minecraft:minimum_attack_charge`).
pub fn cannot_attack_with_held(g: &Game, slot: usize, stack: &Stack, tolerance: i32) -> bool {
    let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
        return false;
    };
    let spd = g
        .cs
        .effect
        .attr_value(p.eid, super::cmd::commands::effect::ATTR_ATTACK_SPEED);
    let delay = if spd > 0.0 { (20.0 / spd) as f32 } else { 5.0 };
    crate::components::specs::cannot_attack_with_stack(
        stack.item,
        stack.patch.as_deref(),
        p.attack_ticks as i32,
        delay,
        tolerance,
    )
}

/// Vanilla `ItemStack.getDamageSource` (`minecraft:damage_type`).
#[inline]
pub fn effective_attack_damage_type(stack: &Stack) -> Option<String> {
    crate::components::specs::weapon_damage_type(stack.item, stack.patch.as_deref())
}

/// Vanilla `EnderMan.isLookingAtMe` disguise check (`carved_pumpkin` in head slot).
#[inline]
pub fn is_enderman_disguise(helmet: &Stack) -> bool {
    if helmet.is_empty() {
        return false;
    }
    rine_data::get()
        .items
        .get(helmet.item)
        .is_some_and(|i| i.name == "minecraft:carved_pumpkin")
}

/// Vanilla `LivingEntity.getVisibilityPercent` helmet factor (`minecraft:mob_visibility` + mob heads).
#[inline]
pub fn mob_visibility_factor(helmet: &Stack, targeting_mob: &str) -> f32 {
    if helmet.is_empty() {
        return 1.0;
    }
    crate::components::specs::effective_mob_visibility(helmet.item, helmet.patch.as_deref(), targeting_mob)
}

// ------------------------------------------------------------------ Wave 4: Enchantments, Potions, Equipment & Special Items

/// Vanilla `frost_walker.json` (`ReplaceDisk`): freezes still water at `y - 1` into `frosted_ice[age=0]`
/// in radius `min(16, 2 + level)` when player is on ground and not riding a vehicle.
pub fn frost_walker_tick(g: &mut Game, slot: usize) -> usize {
    static IDS: std::sync::OnceLock<(u16, u16)> = std::sync::OnceLock::new();
    let Some((eid, dim, pos, lvl)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
        if !p.on_ground || p.flying || p.inv.slots[8].is_empty() { return None; }
        let lvl = crate::item_use::enchantment_level(&p.inv.slots[8], "frost_walker") as i32;
        (lvl > 0).then_some((p.eid, p.dim, p.pos, lvl))
    }) else {
        return 0;
    };
    if g.entities.passengers.values().any(|ps| ps.contains(&eid)) { return 0; }
    let blocks = &rine_data::get().blocks;
    let &(still_water, frosted_ice) = IDS.get_or_init(|| {
        let w = blocks.default_state("minecraft:water");
        (blocks.with_prop(w, "level", "0").unwrap_or(w), blocks.default_state("minecraft:frosted_ice"))
    });
    if frosted_ice == 0 { return 0; }
    let fi_blk = blocks.state(frosted_ice).block;
    let radius = (2 + lvl).min(16);
    let r_sq = radius * radius;
    let (cx, cy, cz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
    let mut frozen = 0usize;
    let mut seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((cx as u64) << 16) ^ (cz as u64);
    for dx in -radius..=radius {
        for dz in -radius..=radius {
            if dx * dx + dz * dz > r_sq { continue; }
            let (bx, bz) = (cx + dx, cz + dz);
            if !g.dim_world(dim).is_loaded(bx, bz) { continue; }
            let below = g.dim_world(dim).get_block(bx, cy - 1, bz);
            let above = g.dim_world(dim).get_block(bx, cy, bz);
            if below != still_water || !blocks.has(above, rine_data::blocks::flag::AIR) { continue; }
            let bp = rine_protocol::BlockPos::new(bx, cy - 1, bz);
            g.dim_world_mut(dim).set_block(bp, frosted_ice);
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let melt_due = g.tick + 60 + ((seed >> 32) % 61);
            g.dim_world_mut(dim).redstone.schedule_at(bp, fi_blk, melt_due, 0);
            super::blocks::sculk::emit_block_event(g, dim, super::blocks::sculk::GameEvent::BlockPlace, bp, super::blocks::sculk::EventContext::from_block(frosted_ice));
            frozen += 1;
        }
    }
    frozen
}

/// Vanilla `frost_walker.json` (`damage_immunity` for `#minecraft:burn_from_stepping` / `magma_block`).
#[inline]
pub fn frost_walker_immune_to_magma(boots: &Stack) -> bool {
    !boots.is_empty() && crate::item_use::enchantment_level(boots, "frost_walker") > 0
}

/// Vanilla `soul_speed.json` (`LivingEntity.tryAddSoulSpeed`):
/// applies `0.0405 + 0.0105 * (lvl - 1)` to `movement_speed` and `+1.0` to `movement_efficiency`
/// on `soul_sand`/`soul_soil`, with 4% durability wear per moved block and soul particles/sound.
pub fn soul_speed_tick(g: &mut Game, slot: usize, moved_block: bool) -> bool {
    use super::cmd::commands::effect;
    const MOD_ID: &str = "minecraft:enchantment.soul_speed";
    static SOUL_IDS: std::sync::OnceLock<(u16, u16)> = std::sync::OnceLock::new();
    let Some((eid, dim, pos, on_ground, flying, lvl)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        let lvl = if p.inv.slots[8].is_empty() { 0 } else { crate::item_use::enchantment_level(&p.inv.slots[8], "soul_speed") as i32 };
        (p.eid, p.dim, p.pos, p.on_ground, p.flying, lvl)
    }) else {
        return false;
    };
    let riding = g.entities.passengers.values().any(|ps| ps.contains(&eid));
    let blocks = &rine_data::get().blocks;
    let &(soul_sand, soul_soil) = SOUL_IDS.get_or_init(|| {
        (blocks.block("minecraft:soul_sand").map_or(u16::MAX, |b| b.id as u16), blocks.block("minecraft:soul_soil").map_or(u16::MAX, |b| b.id as u16))
    });
    let (bx, by, bz) = (pos[0].floor() as i32, (pos[1] - 0.500001).floor() as i32, pos[2].floor() as i32);
    let on_soul = g.dim_world(dim).is_loaded(bx, bz) && {
        let bid = blocks.state(g.dim_world(dim).get_block(bx, by, bz)).block;
        bid == soul_sand || bid == soul_soil
    };
    let active = lvl > 0 && !flying && !riding && on_soul;
    let should_clear = lvl == 0 || flying || riding || (on_ground && !on_soul);
    if active {
        let bonus = 0.0405 + 0.0105 * (lvl - 1) as f64;
        let d1 = g.cs.effect.set_transient_mod(eid, effect::ATTR_MOVEMENT_SPEED, MOD_ID, Some(bonus), 0);
        let d2 = g.cs.effect.set_transient_mod(eid, effect::ATTR_MOVEMENT_EFFICIENCY, MOD_ID, Some(1.0), 0);
        if d1 { effect::sync_attr(g, eid, effect::ATTR_MOVEMENT_SPEED); }
        if d2 { effect::sync_attr(g, eid, effect::ATTR_MOVEMENT_EFFICIENCY); }
        if moved_block && on_ground {
            let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
            if entity::rand_f64(seed) < 0.04 { super::durability::wear(g, slot, 8, 1); }
            if g.tick % 5 == 0 {
                if let Some(pid) = rine_data::get().registries.id("minecraft:particle_type", "soul") {
                    let pf = out::frame(out::level_particles(pid, false, [pos[0], pos[1] + 0.1, pos[2]], [0.2, 0.0, 0.2], 0.1, 1));
                    super::track::send_near_dim(g, dim, pos, 32.0, None, &pf);
                }
                if entity::rand_f64(seed ^ 0x5555) < 0.35 {
                    super::track::sound_near_dim(g, dim, "minecraft:particle.soul_escape", super::survival::SOUND_PLAYERS, pos, 0.6, 0.8, None);
                }
            }
        }
        true
    } else {
        if should_clear {
            let d1 = g.cs.effect.set_transient_mod(eid, effect::ATTR_MOVEMENT_SPEED, MOD_ID, None, 0);
            let d2 = g.cs.effect.set_transient_mod(eid, effect::ATTR_MOVEMENT_EFFICIENCY, MOD_ID, None, 0);
            if d1 { effect::sync_attr(g, eid, effect::ATTR_MOVEMENT_SPEED); }
            if d2 { effect::sync_attr(g, eid, effect::ATTR_MOVEMENT_EFFICIENCY); }
        }
        false
    }
}

/// Vanilla `Arrow.setEffectsFromItem`: extracts scaled status effects from a `tipped_arrow`
/// (applying `potion_duration_scale`, default `0.125` = 1/8 duration, plus custom effects).
pub fn tipped_arrow_effects(stack: &Stack) -> Vec<crate::components::potion::ResolvedEffect> {
    if stack.is_empty() {
        return Vec::new();
    }
    let (contents, scale) = stack.potion_contents();
    let eff_scale = if stack.component_nbt(crate::components::ids().potion_duration_scale).is_some() {
        scale
    } else if rine_data::get().items.get(stack.item).is_some_and(|i| i.name == "minecraft:tipped_arrow") {
        0.125
    } else {
        scale
    };
    let mut out = Vec::new();
    contents.collect_scaled(eff_scale, &mut out);
    out
}

/// Vanilla `KnowledgeBookItem.use`: reads `minecraft:recipes`, consumes 1 book in survival/adventure,
/// validates recipe keys against `recipe_book::catalog()`, unlocks them in `book`, awards `ITEM_USED`,
/// and returns the `C_RECIPE_BOOK_ADD` packet to send to the player.
pub fn use_knowledge_book(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    book: &mut crate::components::recipe_book::ServerRecipeBook,
) -> Option<bytes::BytesMut> {
    let (gm, stack) = g
        .players
        .get(slot)
        .and_then(|o| o.as_ref())
        .map(|p| (p.gamemode, p.inv.slots[inv_slot].clone()))?;
    if stack.is_empty()
        || !rine_data::get()
            .items
            .get(stack.item)
            .is_some_and(|i| i.name == "minecraft:knowledge_book")
    {
        return None;
    }
    let keys = crate::components::specs::recipes_component(stack.patch.as_deref());
    if gm != 1 {
        if let Some(p) = g.player(slot) {
            let sl = &mut p.inv.slots[inv_slot];
            sl.count -= 1;
            if sl.count <= 0 {
                *sl = Stack::EMPTY;
            }
            let sid = p.inv.state_id;
            let it = p.inv.slots[inv_slot].clone();
            p.send(out::container_slot(0, sid, inv_slot as i16, &it));
        }
    }
    if keys.is_empty() {
        return None;
    }
    let cat = crate::components::recipe_book::catalog();
    for k in &keys {
        if cat.id_of(k).is_none() {
            return None;
        }
    }
    let key_refs: Vec<&str> = keys.iter().map(String::as_str).collect();
    let (_, pkt) = book.award_recipe_keys(&key_refs, true);
    g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
    pkt
}

/// Vanilla `Wolf.actuallyHurt` (`wolf_armor` absorbs non-bypassing damage, takes `ceil(damage)` wear up to 64).
/// Returns `(remaining_hp_damage, crack_level_0_to_3, armor_broke)`.
pub fn wolf_armor_absorb_damage(armor: &mut Stack, damage: f32, bypasses_armor: bool) -> (f32, u8, bool) {
    if armor.is_empty() || bypasses_armor || damage <= 0.0 {
        return (damage, 0, false);
    }
    let max_d = super::durability::effective_max_damage(armor).max(64);
    let wear = damage.ceil() as i32;
    let next = armor.damage as i32 + wear;
    if next >= max_d {
        *armor = Stack::EMPTY;
        return (0.0, 3, true);
    }
    armor.damage = next as u16;
    let rem_frac = (max_d - next) as f32 / max_d as f32;
    let crack = if rem_frac < 0.25 { 3 } else if rem_frac < 0.5 { 2 } else if rem_frac < 0.75 { 1 } else { 0 };
    (0.0, crack, false)
}

/// Vanilla `Wolf.mobInteract`: repairs `wolf_armor` by 8 durability using 1 `armadillo_scute`.
#[inline]
pub fn wolf_armor_repair_scute(armor: &mut Stack) -> bool {
    if armor.is_empty() || armor.damage == 0 {
        return false;
    }
    armor.damage = armor.damage.saturating_sub(8);
    true
}

/// Vanilla armor defense points for `horse_armor` and 26.3 `nautilus_armor`.
#[inline]
pub fn mount_armor_defense(stack: &Stack) -> f32 {
    let Some(info) = rine_data::get().items.get(stack.item) else {
        return 0.0;
    };
    let short = info.name.strip_prefix("minecraft:").unwrap_or(info.name.as_str());
    match short {
        "leather_horse_armor" => 3.0,
        "copper_horse_armor" | "copper_nautilus_armor" => 4.0,
        "iron_horse_armor" | "iron_nautilus_armor" => 5.0,
        "golden_horse_armor" | "golden_nautilus_armor" => 7.0,
        "diamond_horse_armor" | "diamond_nautilus_armor" => 11.0,
        "netherite_horse_armor" | "netherite_nautilus_armor" => 19.0,
        _ => 0.0,
    }
}

/// Vanilla 26.3 `Items.*_HARNESS` check for `happy_ghast`.
#[inline]
pub fn harness_color(item_id: u32) -> Option<&'static str> {
    let name = rine_data::get().items.get(item_id)?.name.as_str();
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    let prefix = short.strip_suffix("_harness")?;
    crate::components::DYE_COLORS.iter().copied().find(|&c| c == prefix)
}

/// Vanilla `Leashable.tickLeash`: returns `(pull_delta_vel, leash_snapped)`.
/// Breaks at distance > 10.0 blocks; applies elastic pull above 6.0 blocks.
#[inline]
pub fn leash_tension_step(holder_pos: [f64; 3], mob_pos: [f64; 3]) -> ([f64; 3], bool) {
    let dx = holder_pos[0] - mob_pos[0];
    let dy = holder_pos[1] - mob_pos[1];
    let dz = holder_pos[2] - mob_pos[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    if dist > 10.0 {
        return ([0.0; 3], true);
    }
    if dist > 6.0 {
        let f = (dist - 6.0) / dist;
        let scale = 0.08 * f;
        return ([dx * scale, dy * scale, dz * scale], false);
    }
    ([0.0; 3], false)
}

/// Vanilla `Saddleable` / `EntityTypeTags.CAN_EQUIP_SADDLE`.
#[inline]
pub fn can_saddle_mob(mob_short: &str, is_baby: bool) -> bool {
    !is_baby
        && matches!(
            mob_short,
            "pig" | "strider" | "horse" | "donkey" | "mule" | "camel" | "nautilus" | "zombie_nautilus" | "skeleton_horse" | "zombie_horse"
        )
}

/// Vanilla `NameTagItem.interactLivingEntity`: applies `custom_name` from a renamed `name_tag`
/// to a mob and sets `persistence_required = true`.
pub fn apply_name_tag(stack: &Stack) -> Option<rine_protocol::nbt::Tag> {
    let is_tag = rine_data::get()
        .items
        .get(stack.item)
        .is_some_and(|i| i.name == "minecraft:name_tag");
    if !is_tag {
        return None;
    }
    stack.component_nbt(crate::components::ids().custom_name).cloned()
}

/// Vanilla `FoodOnAStickItem.use`: returns `Some((durability_wear, fishing_rod_id))` when
/// using `carrot_on_a_stick` on a `pig` (wear 7) or `warped_fungus_on_a_stick` on a `strider` (wear 1).
#[inline]
pub fn food_on_a_stick_boost(item_id: u32, mount_short: &str) -> Option<(i32, u32)> {
    let name = rine_data::get().items.get(item_id)?.name.as_str();
    let wear = match (name, mount_short) {
        ("minecraft:carrot_on_a_stick", "pig") => 7,
        ("minecraft:warped_fungus_on_a_stick", "strider") => 1,
        _ => return None,
    };
    let rod = super::items::id("fishing_rod").unwrap_or(0);
    Some((wear, rod))
}

/// Vanilla 26.3 flower -> `SuspiciousStewEffects` mapping for brown mooshroom feeding (`MushroomCow.mobInteract`).
pub fn flower_suspicious_stew_effect(item_id: u32) -> Option<(&'static str, i32)> {
    let name = rine_data::get().items.get(item_id)?.name.as_str();
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    Some(match short {
        "dandelion" | "golden_dandelion" | "blue_orchid" => ("minecraft:saturation", 7),
        "poppy" | "torchflower" => ("minecraft:night_vision", 100),
        "allium" => ("minecraft:fire_resistance", 60),
        "azure_bluet" | "open_eyeblossom" => ("minecraft:blindness", 220),
        "red_tulip" | "orange_tulip" | "white_tulip" | "pink_tulip" => ("minecraft:weakness", 140),
        "oxeye_daisy" => ("minecraft:regeneration", 140),
        "cornflower" => ("minecraft:jump_boost", 100),
        "lily_of_the_valley" => ("minecraft:poison", 220),
        "wither_rose" => ("minecraft:wither", 140),
        "closed_eyeblossom" => ("minecraft:nausea", 140),
        _ => return None,
    })
}

/// Builds a `suspicious_stew` stack carrying `minecraft:suspicious_stew_effects`.
pub fn make_suspicious_stew(effect_id: &str, duration_ticks: i32) -> Stack {
    use rine_protocol::nbt::Tag;
    let Some(stew_id) = super::items::id("suspicious_stew") else {
        return Stack::EMPTY;
    };
    let mut s = Stack::new(stew_id, 1);
    s.set_component_nbt(
        crate::components::ids().suspicious_stew_effects,
        Tag::List(vec![Tag::compound()
            .with("id", Tag::String(effect_id.to_string()))
            .with("duration", Tag::Int(duration_ticks))]),
    );
    s
}

/// Vanilla `FlintAndSteelItem.useOn` / `FireChargeItem.useOn` for campfires, candles, and candle cakes.
pub fn try_ignite_lightable_block(
    g: &mut Game,
    dim: rine_world::DimensionId,
    pos: rine_protocol::BlockPos,
    is_fire_charge: bool,
) -> bool {
    let blocks = &rine_data::get().blocks;
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let bname = blocks.block_of(st).name.as_str();
    let short = bname.strip_prefix("minecraft:").unwrap_or(bname);
    let is_lightable = short == "campfire"
        || short == "soul_campfire"
        || short.ends_with("candle")
        || short.ends_with("candle_cake");
    if !is_lightable || blocks.get_prop(st, "lit") != Some("false") || blocks.get_prop(st, "waterlogged") == Some("true") {
        return false;
    }
    let Some(lit) = blocks.with_prop(st, "lit", "true") else {
        return false;
    };
    g.dim_world_mut(dim).set_block(pos, lit);
    let snd = if is_fire_charge { "minecraft:item.firecharge.use" } else { "minecraft:item.flintandsteel.use" };
    super::track::sound_near_dim(
        g,
        dim,
        snd,
        4,
        [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
        1.0,
        1.0,
        None,
    );
    true
}

/// Vanilla `ShearsItem` block interactions: pumpkin carving, full beehive/bee_nest honeycomb harvest,
/// and `GrowingPlantHeadBlock` tip cropping (`kelp`, `weeping_vines`, `twisting_vines`, `cave_vines`).
pub fn try_shear_block(
    g: &mut Game,
    slot: usize,
    pos: rine_protocol::BlockPos,
    face: u8,
    inv_slot: usize,
) -> bool {
    let Some((dim, stack)) = g
        .players
        .get(slot)
        .and_then(|o| o.as_ref())
        .map(|p| (p.dim, p.inv.slots[inv_slot].clone()))
    else {
        return false;
    };
    if stack.is_empty() || !rine_data::get().items.get(stack.item).is_some_and(|i| i.name == "minecraft:shears") {
        return false;
    }
    let blocks = &rine_data::get().blocks;
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let bname = blocks.block_of(st).name.as_str();
    let short = bname.strip_prefix("minecraft:").unwrap_or(bname);
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

    if short == "pumpkin" {
        let facing = match face {
            2 => "north",
            3 => "south",
            4 => "west",
            5 => "east",
            _ => "north",
        };
        let carved = blocks
            .with_prop(blocks.default_state("minecraft:carved_pumpkin"), "facing", facing)
            .unwrap_or_else(|| blocks.default_state("minecraft:carved_pumpkin"));
        g.dim_world_mut(dim).set_block(pos, carved);
        if let Some(seeds) = super::items::id("pumpkin_seeds") {
            entity::spawn_item_in(g, dim, [at[0], at[1] + 0.6, at[2]], [0.0, 0.1, 0.0], Stack::new(seeds, 4), 10);
        }
        super::track::sound_near_dim(g, dim, "minecraft:block.pumpkin.carve", 4, at, 1.0, 1.0, None);
        super::durability::wear(g, slot, inv_slot, 1);
        return true;
    }
    if (short == "beehive" || short == "bee_nest") && blocks.get_prop(st, "honey_level") == Some("5") {
        if let Some(empty_hive) = blocks.with_prop(st, "honey_level", "0") {
            g.dim_world_mut(dim).set_block(pos, empty_hive);
            if let Some(comb) = super::items::id("honeycomb") {
                entity::spawn_item_in(g, dim, [at[0], at[1] + 0.6, at[2]], [0.0, 0.1, 0.0], Stack::new(comb, 3), 10);
            }
            super::track::sound_near_dim(g, dim, "minecraft:block.beehive.shear", 4, at, 1.0, 1.0, None);
            super::durability::wear(g, slot, inv_slot, 1);
            return true;
        }
    }
    if matches!(short, "kelp" | "weeping_vines" | "twisting_vines" | "cave_vines") {
        if blocks.get_prop(st, "age") != Some("25") {
            if let Some(capped) = blocks.with_prop(st, "age", "25") {
                g.dim_world_mut(dim).set_block(pos, capped);
                super::track::sound_near_dim(g, dim, "minecraft:block.growing_plant.crop", 4, at, 1.0, 1.0, None);
                super::durability::wear(g, slot, inv_slot, 1);
                return true;
            }
        }
    }
    false
}

/// Vanilla `BoneMealItem` extended cases: tall flowers, rooted_dirt, mangrove_leaves,
/// moss_block, pink_petals/wildflowers/leaf_litter, and underwater seagrass (`growWaterPlant`).
pub fn try_bonemeal_extended(
    g: &mut Game,
    slot: usize,
    pos: rine_protocol::BlockPos,
    inv_slot: usize,
) -> bool {
    let Some((dim, gm, stack)) = g
        .players
        .get(slot)
        .and_then(|o| o.as_ref())
        .map(|p| (p.dim, p.gamemode, p.inv.slots[inv_slot].clone()))
    else {
        return false;
    };
    if stack.is_empty() || !rine_data::get().items.get(stack.item).is_some_and(|i| i.name == "minecraft:bone_meal") {
        return false;
    }
    let blocks = &rine_data::get().blocks;
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let bname = blocks.block_of(st).name.as_str();
    let short = bname.strip_prefix("minecraft:").unwrap_or(bname);
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

    let mut applied = false;
    if matches!(short, "sunflower" | "lilac" | "rose_bush" | "peony") {
        if let Some(item_id) = super::items::id(short) {
            entity::spawn_item_in(g, dim, at, [0.0, 0.1, 0.0], Stack::new(item_id, 1), 10);
            applied = true;
        }
    } else if short == "rooted_dirt" {
        let below = pos.offset(0, -1, 0);
        if blocks.has(g.dim_world(dim).get_block(below.x, below.y, below.z), rine_data::blocks::flag::AIR) {
            let hr = blocks.default_state("minecraft:hanging_roots");
            if hr != 0 {
                g.dim_world_mut(dim).set_block(below, hr);
                applied = true;
            }
        }
    } else if short == "mangrove_leaves" {
        let below = pos.offset(0, -1, 0);
        if blocks.has(g.dim_world(dim).get_block(below.x, below.y, below.z), rine_data::blocks::flag::AIR) {
            let prop = blocks
                .with_prop(blocks.default_state("minecraft:mangrove_propagule"), "hanging", "true")
                .unwrap_or_else(|| blocks.default_state("minecraft:mangrove_propagule"));
            if prop != 0 {
                g.dim_world_mut(dim).set_block(below, prop);
                applied = true;
            }
        }
    } else if matches!(short, "pink_petals" | "wildflowers") {
        let cur: u8 = blocks.get_prop(st, "flower_amount").and_then(|s| s.parse().ok()).unwrap_or(1);
        if cur < 4 {
            if let Some(ns) = blocks.with_prop(st, "flower_amount", &(cur + 1).to_string()) {
                g.dim_world_mut(dim).set_block(pos, ns);
                applied = true;
            }
        } else if let Some(item_id) = super::items::id(short) {
            entity::spawn_item_in(g, dim, at, [0.0, 0.1, 0.0], Stack::new(item_id, 1), 10);
            applied = true;
        }
    } else if short == "moss_block" {
        let moss = blocks.default_state("minecraft:moss_block");
        let carpet = blocks.default_state("minecraft:moss_carpet");
        for dx in -1..=1 {
            for dz in -1..=1 {
                let p = pos.offset(dx, 0, dz);
                let s = g.dim_world(dim).get_block(p.x, p.y, p.z);
                let sn = blocks.block_of(s).name.as_str();
                if matches!(sn, "minecraft:stone" | "minecraft:dirt" | "minecraft:grass_block" | "minecraft:deepslate") {
                    g.dim_world_mut(dim).set_block(p, moss);
                    applied = true;
                }
                let up = p.offset(0, 1, 0);
                if (dx != 0 || dz != 0)
                    && blocks.has(g.dim_world(dim).get_block(up.x, up.y, up.z), rine_data::blocks::flag::AIR)
                    && carpet != 0
                {
                    g.dim_world_mut(dim).set_block(up, carpet);
                    applied = true;
                }
            }
        }
    } else {
        // `BoneMealItem.growWaterPlant`: underwater seagrass growth when clicking solid underwater block.
        let above = pos.offset(0, 1, 0);
        let ast = g.dim_world(dim).get_block(above.x, above.y, above.z);
        if blocks.block_of(ast).name == "minecraft:water" && blocks.get_prop(ast, "level") == Some("0") {
            let sg = blocks.default_state("minecraft:seagrass");
            if sg != 0 {
                g.dim_world_mut(dim).set_block(above, sg);
                applied = true;
            }
        }
    }

    if applied {
        let ev = out::frame(out::level_event(1505, pos, 15));
        g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4), &ev);
        if gm != 1 {
            if let Some(p) = g.player(slot) {
                let sl = &mut p.inv.slots[inv_slot];
                sl.count -= 1;
                if sl.count <= 0 {
                    *sl = Stack::EMPTY;
                }
                let sid = p.inv.state_id;
                let it = p.inv.slots[inv_slot].clone();
                p.send(out::container_slot(0, sid, inv_slot as i16, &it));
            }
        }
    }
    applied
}

/// Vanilla `WrittenBookItem.resolveBookComponents` + `WrittenBookContent` limits
/// (title <= 32 chars, <= 100 pages; resolves `{"selector":"@p"}` / `@s` on open and marks `resolved: true`).
pub fn resolve_written_book(stack: &mut Stack, player_name: &str) -> bool {
    use rine_protocol::nbt::Tag;
    let cid = crate::components::ids().written_book_content;
    let Some(tag) = stack.component_nbt(cid).cloned() else {
        return false;
    };
    if tag.get_bool_or("resolved", false) {
        return false;
    }
    let mut next = tag.clone();
    if let Some(Tag::List(pages)) = tag.get("pages") {
        let mut resolved_pages = Vec::with_capacity(pages.len().min(100));
        for page in pages.iter().take(100) {
            let resolve_str = |s: &str| -> String {
                if s.contains("\"selector\"") && (s.contains("\"@p\"") || s.contains("\"@s\"")) {
                    format!("{{\"text\":\"{player_name}\"}}")
                } else {
                    s.to_string()
                }
            };
            let new_page = match page {
                Tag::String(s) => Tag::String(resolve_str(s)),
                Tag::Compound(_) => {
                    let mut c = page.clone();
                    if let Some(raw) = page.get_str("raw") {
                        c.put("raw", Tag::String(resolve_str(raw)));
                    }
                    c
                }
                other => other.clone(),
            };
            resolved_pages.push(new_page);
        }
        next.put("pages", Tag::List(resolved_pages));
    }
    next.put("resolved", Tag::bool(true));
    stack.set_component_nbt(cid, next);
    true
}

/// Validates Vanilla `WrittenBookContent` title (<= 32 chars) and page count (<= 100).
#[inline]
pub fn validate_written_book_limits(title: &str, page_count: usize) -> bool {
    title.chars().count() <= 32 && page_count <= 100
}

/// Vanilla `EyeOfEnder.signalTo`: returns `survive_after_death` (80% drop item, 20% shatter).
#[inline]
pub fn ender_eye_survives_after_death(seed: u64) -> bool {
    (entity::rand_f64(seed) * 5.0) as i32 > 0
}

/// Vanilla `EyeOfEnder.signalTo` initial horizontal direction vector toward `stronghold_xz`.
#[inline]
pub fn ender_eye_direction(from: [f64; 3], stronghold_xz: [f64; 2]) -> [f64; 3] {
    let dx = stronghold_xz[0] - from[0];
    let dz = stronghold_xz[1] - from[2];
    let dist = (dx * dx + dz * dz).sqrt();
    if dist <= 1e-6 {
        [0.0, 0.1, 0.0]
    } else {
        let step = dist.min(12.0) / dist;
        [dx * step * 0.04, 0.15, dz * step * 0.04]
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
            vanilla_vegetation: false,
            generate_structures: false,
            view_distance: 2,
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

    fn make_test_game(tag: &str) -> (Game, i32, [i32; 3]) {
        let mut g = crate::game::redstone::game_tests::setup(tag);
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let (out_tx, _out_rx) = tokio::sync::mpsc::unbounded_channel();
        let np = crate::net::NewPlayer {
            name: "Tester".into(), uuid: uuid::Uuid::new_v4(), properties: Vec::new(), info: crate::net::ClientInfo::default(),
            inbound: in_rx, outbound: out_tx, alive: Arc::new(AtomicBool::new(true)), backlog: Arc::new(AtomicUsize::new(0)),
            addr: std::net::SocketAddr::from(([127, 0, 0, 1], 0)), saved: None,
        };
        let eid = g.alloc_eid();
        let px = g.spawn[0].floor() + 0.5;
        let pz = g.spawn[2].floor() + 0.5;
        let mut p = crate::game::player::Player::new(np, 0, eid, [px, 64.0, pz], 0, 8);
        p.on_ground = true;
        g.by_eid.insert(eid, 0);
        g.players.push(Some(p));
        (g, eid, [px.floor() as i32, 64, pz.floor() as i32])
    }

    #[test]
    fn wave1_and_wave3_components_and_containers_runtime() {
        let (mut g, eid, org) = make_test_game("wave13");
        let c = crate::components::ids();
        let items = &rine_data::get().items;
        let blocks = &rine_data::get().blocks;
        let bp = rine_protocol::BlockPos::new(org[0] + 2, org[1], org[2] + 2);

        // 1. DebugStickItem (creative + op selects and cycles oak_stairs properties)
        let stairs = blocks.default_state("minecraft:oak_stairs");
        g.world.set_block(bp, stairs);
        if let Some(p) = g.player(0) {
            p.gamemode = 1;
            p.op = true;
            p.inv.slots[36] = Stack::new(items.by_name("debug_stick").unwrap().id, 1);
        }
        assert!(debug_stick_interact(&mut g, 0, bp, false, 36));
        let selected = crate::components::specs::debug_stick_selected_prop(
            g.player(0).unwrap().inv.slots[36].patch.as_deref(),
            "minecraft:oak_stairs",
        );
        assert!(selected.is_some());
        let before_st = g.world.get_block(bp.x, bp.y, bp.z);
        assert!(debug_stick_interact(&mut g, 0, bp, true, 36));
        assert_ne!(g.world.get_block(bp.x, bp.y, bp.z), before_st);

        // 2. Custom block_transformer on stick (axe strips oak_log)
        g.world.set_block(bp, blocks.default_state("minecraft:oak_log"));
        let mut axe_stick = Stack::new(items.by_name("stick").unwrap().id, 1);
        axe_stick.set_component_nbt(c.block_transformer, Tag::String("minecraft:axe".into()));
        g.player(0).unwrap().inv.slots[36] = axe_stick;
        assert_eq!(try_custom_block_transformer(&mut g, 0, bp, 1, 36), Some(true));
        assert_eq!(blocks.block_of(g.world.get_block(bp.x, bp.y, bp.z)).name, "minecraft:stripped_oak_log");

        // 3. Custom compostable on stick raises composter by 2 layers
        g.world.set_block(bp, blocks.default_state("minecraft:composter"));
        let mut comp_stick = Stack::new(items.by_name("stick").unwrap().id, 2);
        comp_stick.set_component_nbt(c.compostable, Tag::compound().with("layers", Tag::Int(2)));
        g.player(0).unwrap().gamemode = 0;
        g.player(0).unwrap().inv.slots[36] = comp_stick;
        assert_eq!(try_custom_compost(&mut g, 0, bp, 36), Some(true));
        assert_eq!(blocks.get_prop(g.world.get_block(bp.x, bp.y, bp.z), "level"), Some("2"));

        // 4. Custom attribute_modifiers synced to g.cs.effect
        let mut dmg_stick = Stack::new(items.by_name("stick").unwrap().id, 1);
        dmg_stick.set_component_nbt(
            c.attribute_modifiers,
            Tag::List(vec![Tag::compound()
                .with("type", Tag::String("minecraft:attack_damage".into()))
                .with("id", Tag::String("custom:big_stick".into()))
                .with("amount", Tag::Double(9.0))
                .with("operation", Tag::String("add_value".into()))
                .with("slot", Tag::String("mainhand".into()))]),
        );
        g.player(0).unwrap().inv.slots[36] = dmg_stick;
        sync_custom_attribute_modifiers(&mut g, 0);
        let dmg_val = g.cs.effect.attr_value(eid, crate::game::cmd::commands::effect::ATTR_ATTACK_DAMAGE);
        assert!((dmg_val - 10.0).abs() < 1e-6, "base 1 + custom 9 = 10, got {dmg_val}");

        // 5. minimum_attack_charge + damage_type
        let mut mac_stick = Stack::new(items.by_name("stick").unwrap().id, 1);
        mac_stick.set_component_nbt(c.minimum_attack_charge, Tag::Float(1.0));
        mac_stick.set_component_nbt(c.damage_type, Tag::String("minecraft:magic".into()));
        g.player(0).unwrap().attack_ticks = 1;
        assert!(cannot_attack_with_held(&g, 0, &mac_stick, 0));
        assert_eq!(effective_attack_damage_type(&mac_stick).as_deref(), Some("magic"));

        // 6. Mending repairs damaged equipped pickaxe (2 durability per 1 XP)
        let mut pick = Stack::damaged(items.by_name("diamond_pickaxe").unwrap().id, 1, 10);
        pick.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:mending", Tag::Int(1)));
        g.player(0).unwrap().inv.slots[36] = pick;
        let left_xp = crate::game::durability::mending_repair_player(&mut g, 0, 7);
        assert_eq!(g.player(0).unwrap().inv.slots[36].damage, 0);
        assert_eq!(left_xp, 2, "10 durability consumes 5 XP, leaving 2 XP");

        // 7. Mount inventory & entity container (chest_minecart) & S_PLACE_RECIPE
        let mount_win = crate::game::containers::open_mount_inventory(&mut g, 0, 999, 5, crate::game::containers::MountInvKind::Horse);
        assert!(mount_win.is_some());
        let cart_win = crate::game::containers::open_entity_container(
            &mut g,
            0,
            1000,
            27,
            rine_protocol::text::Text::key("entity.minecraft.chest_minecart"),
        );
        assert!(cart_win.is_some());

        // 8. Sitting cat blocks chest
        let cat_ty = rine_data::get().entities.id("cat").unwrap() as u16;
        let chest_bp = rine_protocol::BlockPos::new(org[0] + 4, org[1], org[2] + 4);
        g.world.set_block(chest_bp, blocks.default_state("minecraft:chest"));
        g.world.set_block(chest_bp.offset(0, 1, 0), blocks.default_state("minecraft:air"));
        assert!(!crate::game::blockinv::chest_blocked(&g, rine_world::DimensionId::Overworld, chest_bp));
        let cat_eid = crate::game::entity::spawn_mob_in(
            &mut g,
            rine_world::DimensionId::Overworld,
            cat_ty,
            [chest_bp.x as f64 + 0.5, (chest_bp.y + 1) as f64, chest_bp.z as f64 + 0.5],
        );
        if let Some(si) = g.entities.slot_of(cat_eid) {
            if let entity::Kind::Mob(ref mut m) = g.entities.list[si].kind {
                m.sitting = true;
            }
        }
        assert!(crate::game::blockinv::chest_blocked(&g, rine_world::DimensionId::Overworld, chest_bp));

        // 9. Equippable dispenser equips helmet onto player in front
        let disp_bp = rine_protocol::BlockPos::new(org[0], org[1], org[2] + 1);
        let helm = Stack::new(items.by_name("diamond_helmet").unwrap().id, 1);
        g.player(0).unwrap().pos = [org[0] as f64 + 0.5, org[1] as f64, org[2] as f64 + 0.5];
        g.player(0).unwrap().inv.slots[5] = Stack::EMPTY;
        assert!(crate::game::blockinv::try_dispense_equipment(
            &mut g,
            rine_world::DimensionId::Overworld,
            disp_bp,
            [0, 0, -1],
            &helm,
        ));
        assert_eq!(g.player(0).unwrap().inv.slots[5].item, helm.item);
    }

    #[test]
    fn wave4_enchantments_potions_equipment_and_special_items() {
        let (mut g, eid, org) = make_test_game("wave4");
        let c = crate::components::ids();
        let items = &rine_data::get().items;
        let blocks = &rine_data::get().blocks;

        // 1. Frost Walker freezes still water into frosted_ice & grants magma immunity
        let water_bp = rine_protocol::BlockPos::new(org[0] + 1, org[1] - 1, org[2]);
        let above_bp = rine_protocol::BlockPos::new(org[0] + 1, org[1], org[2]);
        g.world.set_block(water_bp, blocks.default_state("minecraft:water"));
        g.world.set_block(above_bp, blocks.default_state("minecraft:air"));
        let mut fw_boots = Stack::new(items.by_name("diamond_boots").unwrap().id, 1);
        fw_boots.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:frost_walker", Tag::Int(2)));
        g.player(0).unwrap().inv.slots[8] = fw_boots.clone();
        assert!(frost_walker_immune_to_magma(&fw_boots));
        assert!(frost_walker_tick(&mut g, 0) >= 1);
        assert_eq!(blocks.block_of(g.world.get_block(water_bp.x, water_bp.y, water_bp.z)).name, "minecraft:frosted_ice");

        // 2. Soul Speed boosts speed on soul_sand
        g.world.set_block(rine_protocol::BlockPos::new(org[0], org[1] - 1, org[2]), blocks.default_state("minecraft:soul_sand"));
        let mut ss_boots = Stack::new(items.by_name("diamond_boots").unwrap().id, 1);
        ss_boots.set_component_nbt(c.enchantments, Tag::compound().with("minecraft:soul_speed", Tag::Int(3)));
        g.player(0).unwrap().inv.slots[8] = ss_boots;
        assert!(soul_speed_tick(&mut g, 0, true));
        let spd = g.cs.effect.attr_value(eid, crate::game::cmd::commands::effect::ATTR_MOVEMENT_SPEED);
        assert!(spd > 0.15, "soul_speed III must boost movement_speed above 0.15, got {spd}");

        // 3. Tipped arrow 1/8 duration scaling
        let mut ta = Stack::new(items.by_name("tipped_arrow").unwrap().id, 1);
        ta.set_component_nbt(c.potion_contents, Tag::compound().with("potion", Tag::String("minecraft:poison".into())));
        let ta_fx = tipped_arrow_effects(&ta);
        assert_eq!(ta_fx.len(), 1);
        assert_eq!(ta_fx[0].duration, 900 / 8);

        // 4. KnowledgeBookItem unlocks recipes and consumes book
        let mut kbook = Stack::new(items.by_name("knowledge_book").unwrap().id, 1);
        kbook.set_component_nbt(c.recipes, Tag::List(vec![Tag::String("minecraft:chest".into())]));
        g.player(0).unwrap().inv.slots[36] = kbook;
        let mut rbook = crate::components::recipe_book::ServerRecipeBook::default();
        assert!(use_knowledge_book(&mut g, 0, 36, &mut rbook).is_some());
        assert!(rbook.contains(crate::components::recipe_book::catalog().id_of("minecraft:chest").unwrap()));
        assert!(g.player(0).unwrap().inv.slots[36].is_empty());

        // 5. Wolf armor, mount armor, harness, leash, saddle, name tag, food on a stick, suspicious stew
        let mut wa = Stack::new(items.by_name("wolf_armor").unwrap().id, 1);
        let (rem, _crack, broke) = wolf_armor_absorb_damage(&mut wa, 10.0, false);
        assert_eq!(rem, 0.0);
        assert!(!broke);
        assert_eq!(wa.damage, 10);
        assert!(wolf_armor_repair_scute(&mut wa));
        assert_eq!(wa.damage, 2);

        assert_eq!(mount_armor_defense(&Stack::new(items.by_name("diamond_horse_armor").unwrap().id, 1)), 11.0);
        assert_eq!(mount_armor_defense(&Stack::new(items.by_name("netherite_horse_armor").unwrap().id, 1)), 19.0);
        assert_eq!(harness_color(items.by_name("red_harness").unwrap().id), Some("red"));
        assert!(leash_tension_step([0.0, 0.0, 0.0], [12.0, 0.0, 0.0]).1);
        assert!(can_saddle_mob("pig", false) && !can_saddle_mob("pig", true));
        let mut nt = Stack::new(items.by_name("name_tag").unwrap().id, 1);
        nt.set_component_nbt(c.custom_name, Tag::String("Bessie".into()));
        assert!(apply_name_tag(&nt).is_some());
        assert_eq!(food_on_a_stick_boost(items.by_name("carrot_on_a_stick").unwrap().id, "pig").map(|x| x.0), Some(7));
        assert_eq!(flower_suspicious_stew_effect(items.by_name("dandelion").unwrap().id), Some(("minecraft:saturation", 7)));
        assert_eq!(flower_suspicious_stew_effect(items.by_name("golden_dandelion").unwrap().id), Some(("minecraft:saturation", 7)));
        assert!(!make_suspicious_stew("minecraft:saturation", 7).is_empty());

        // 6. Ignite unlit campfire, shear pumpkin/beehive/kelp, bonemeal tall flower, written book resolve, ender eye
        let bp = rine_protocol::BlockPos::new(org[0] + 5, org[1], org[2] + 5);
        let unlit_camp = blocks.with_prop(blocks.default_state("minecraft:campfire"), "lit", "false").unwrap();
        g.world.set_block(bp, unlit_camp);
        assert!(try_ignite_lightable_block(&mut g, rine_world::DimensionId::Overworld, bp, false));
        assert_eq!(blocks.get_prop(g.world.get_block(bp.x, bp.y, bp.z), "lit"), Some("true"));

        g.world.set_block(bp, blocks.default_state("minecraft:pumpkin"));
        g.player(0).unwrap().inv.slots[36] = Stack::new(items.by_name("shears").unwrap().id, 1);
        assert!(try_shear_block(&mut g, 0, bp, 2, 36));
        assert_eq!(blocks.block_of(g.world.get_block(bp.x, bp.y, bp.z)).name, "minecraft:carved_pumpkin");

        g.world.set_block(bp, blocks.default_state("minecraft:sunflower"));
        g.player(0).unwrap().inv.slots[36] = Stack::new(items.by_name("bone_meal").unwrap().id, 2);
        assert!(try_bonemeal_extended(&mut g, 0, bp, 36));
        assert_eq!(g.player(0).unwrap().inv.slots[36].count, 1);
        g.world.set_block(bp, blocks.default_state("minecraft:leaf_litter"));
        assert!(!try_bonemeal_extended(&mut g, 0, bp, 36));

        let mut wb = Stack::new(items.by_name("written_book").unwrap().id, 1);
        wb.set_component_nbt(
            c.written_book_content,
            Tag::compound()
                .with("title", Tag::compound().with("raw", Tag::String("Test".into())))
                .with("author", Tag::String("Tester".into()))
                .with("pages", Tag::List(vec![Tag::compound().with("raw", Tag::String("{\"selector\":\"@p\"}".into()))])),
        );
        assert!(resolve_written_book(&mut wb, "Alice"));
        assert!(validate_written_book_limits("Short Title", 10));
        assert!(!validate_written_book_limits("This title is definitely longer than thirty two characters", 1));

        let mut surv = 0;
        for s in 1..=1000u64 {
            if ender_eye_survives_after_death(s * 7919) {
                surv += 1;
            }
        }
        assert!((740..=860).contains(&surv), "ender_eye should survive ~80% of throws, got {surv}/1000");
    }
}
