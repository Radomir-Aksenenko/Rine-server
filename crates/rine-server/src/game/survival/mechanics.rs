//! Vanilla 26.3 player combat, progression, effect, and physics attribute mechanics:
//! - `ExperienceOrb.repairPlayerItems` (`Mending` enchantment repair on XP orb pickup)
//! - `LivingEntity.getVisibilityPercent` (`Invisibility` armor-coverage detection scaling)
//! - 26.3 physics & display attributes (`bounciness`, `air_drag_modifier`, `friction_modifier`,
//!   `waypoint_transmit_range`, `waypoint_receive_range`)
//! - Omen effect sounds & `BadOmen` -> `TrialOmen` conversion, `HeroOfTheVillage` trade discount

use crate::game::{out, track, Game};
use crate::stack::Stack;
use rine_protocol::BlockPos;
use rine_world::DimensionId;

/// Attribute indices in `cmd::commands::effect::SPECS`.
pub const ATTR_WAYPOINT_TRANSMIT_RANGE: usize = crate::game::cmd::commands::effect::ATTR_WAYPOINT_TRANSMIT_RANGE;
pub const ATTR_BOUNCINESS: usize = 21;
pub const ATTR_AIR_DRAG_MODIFIER: usize = 22;
pub const ATTR_FRICTION_MODIFIER: usize = 23;
pub const ATTR_WAYPOINT_RECEIVE_RANGE: usize = crate::game::cmd::commands::effect::ATTR_WAYPOINT_RECEIVE_RANGE;

// -------------------------------------------------- Mending (`ExperienceOrb.repairPlayerItems`)

#[inline]
fn has_mending(st: &Stack) -> bool {
    if st.is_empty() || st.damage == 0 {
        return false;
    }
    if crate::combat_data::stack_enchants(st).get("mending") > 0 {
        return true;
    }
    let Some(tag) = st.component_nbt(crate::components::ids().enchantments) else {
        return false;
    };
    tag.get("mending").and_then(rine_protocol::nbt::Tag::as_int).unwrap_or(0) > 0
        || tag.get("minecraft:mending").and_then(rine_protocol::nbt::Tag::as_int).unwrap_or(0) > 0
}

/// Vanilla `ExperienceOrb.repairPlayerItems(ServerPlayer, int)`:
/// - Randomly selects one damaged equipped/held item (`head`, `chest`, `legs`, `feet`,
///   `mainhand`, `offhand`) that carries `minecraft:mending`.
/// - Repairs `min(amount * 2, item.damage)` durability (`2 durability per 1 XP`).
/// - Consumes `repair * amount / (amount * 2)` XP (`repair / 2` integer division in vanilla)
///   and recurses with the remaining XP until either XP reaches 0 or no damaged Mending items remain.
/// - Sends `C_CONTAINER_SET_SLOT` for every repaired slot.
/// Returns remaining XP points to award to the player's experience bar.
pub fn repair_player_items_mending(g: &mut Game, slot: usize, mut amount: i32, mut seed: u64) -> i32 {
    if amount <= 0 {
        return 0;
    }
    let Some(p) = g.player(slot) else {
        return amount;
    };
    let held_slot = 36 + (p.held as usize).min(8);
    let equip_slots = [5usize, 6, 7, 8, held_slot, 45];
    let mut dirty_slots = [false; 6];

    // Guarded loop matching recursive `repairPlayerItems` (at most 6 equipment slots can be repaired).
    for _ in 0..8 {
        if amount <= 0 {
            break;
        }
        let mut cands = [0usize; 6];
        let mut n = 0usize;
        for (idx, &inv_slot) in equip_slots.iter().enumerate() {
            if has_mending(&p.inv.slots[inv_slot]) {
                cands[n] = idx;
                n += 1;
            }
        }
        if n == 0 {
            break;
        }
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let chosen_idx = cands[((seed >> 33) as usize) % n];
        let inv_slot = equip_slots[chosen_idx];
        let stack = &mut p.inv.slots[inv_slot];
        let to_repair_from_xp = amount.saturating_mul(2);
        let repair = to_repair_from_xp.min(i32::from(stack.damage));
        if repair <= 0 {
            break;
        }
        stack.damage = (i32::from(stack.damage) - repair).max(0) as u16;
        dirty_slots[chosen_idx] = true;
        let consumed = (i64::from(repair) * i64::from(amount) / i64::from(to_repair_from_xp)) as i32;
        amount = (amount - consumed).max(0);
        if consumed <= 0 {
            // 1 durability repaired consumes 0 integer XP in vanilla's `repair * amount / (amount * 2)` ->
            // vanilla returns 0 when `remaining == amount` only if `repair > 0` loops, wait:
            // in Vanilla `repair = 1, amount = 1, toRepair = 2 => remaining = 1 - 1*1/2 = 1`,
            // next iteration item is no longer damaged so `selected` is empty and returns `1`!
            continue;
        }
    }

    let sid = p.inv.state_id;
    for (idx, &dirty) in dirty_slots.iter().enumerate() {
        if dirty {
            let inv_slot = equip_slots[idx];
            let cur = p.inv.slots[inv_slot].clone();
            p.send(out::container_slot(0, sid, inv_slot as i16, &cur));
        }
    }
    amount
}

// -------------------------------------------------- Invisibility (`LivingEntity.getVisibilityPercent`)

/// Vanilla `LivingEntity.getArmorCoverPercentage`: fraction of the 4 armor slots occupied (`0.0..=1.0`).
#[inline]
pub fn armor_cover_percentage(armor: [&Stack; 4]) -> f32 {
    let equipped = armor.iter().filter(|s| !s.is_empty()).count();
    equipped as f32 / 4.0
}

/// Vanilla 26.3 `LivingEntity.getVisibilityPercent(ServerLevel, @Nullable Entity)`:
/// - Starts at `1.0`.
/// - `sneaking` (`isDiscrete`): `*= 0.8`.
/// - `invisible`: `cover = max(armor_cover_percentage, 0.1)`, `*= 0.7 * cover`
///   (0 armor -> `0.07`, 1 piece -> `0.175`, 2 pieces -> `0.35`, 4 pieces -> `0.7`).
/// - Helmet `mob_visibility_factor` (mob heads / `minecraft:mob_visibility` component).
/// - Clamped to `[0.0, 10.0]`.
#[inline]
pub fn living_visibility_percent(
    armor: [&Stack; 4],
    invisible: bool,
    sneaking: bool,
    targeting_mob: &str,
) -> f64 {
    let mut vis = 1.0_f64;
    if sneaking {
        vis *= 0.8;
    }
    if invisible {
        let cover = armor_cover_percentage(armor).max(0.1);
        vis *= 0.7 * f64::from(cover);
    }
    if !targeting_mob.is_empty() && !armor[0].is_empty() {
        vis *= f64::from(crate::game::item_behavior::mob_visibility_factor(armor[0], targeting_mob));
    }
    vis.clamp(0.0, 10.0)
}

/// Computes `LivingEntity.getVisibilityPercent` for online player `slot` against `targeting_mob`.
pub fn player_visibility_percent(g: &Game, slot: usize, targeting_mob: &str) -> f64 {
    let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else {
        return 1.0;
    };
    let invisible = g.cs.effect.summary(p.eid).invisible();
    let armor = [&p.inv.slots[5], &p.inv.slots[6], &p.inv.slots[7], &p.inv.slots[8]];
    living_visibility_percent(armor, invisible, p.sneaking, targeting_mob)
}

// -------------------------------------------------- 26.3 Physics & Waypoint Attributes

/// Vanilla 26.3 `LivingEntity.computeModifiedFriction`:
/// `clamp(1.0 - (1.0 - friction) * modifier, 0.0, 1.0)`.
#[inline]
pub fn compute_modified_friction(friction: f32, modifier: f32) -> f32 {
    (1.0 - (1.0 - friction) * modifier).clamp(0.0, 1.0)
}

/// Vanilla 26.3 `Entity.move` bounce calculation (`Attributes.BOUNCINESS` + block bounciness):
/// - Horizontal X/Z collisions reflect with `-vel * entity_bounciness` unless `suppressing_bounce`.
/// - Vertical ground collision reflects with `-vel.y * max(entity_bounciness, block_bounciness)`
///   when `-vel.y > gravity` and neither `suppressing_bounce` nor `block_suppresses_bounce`.
#[allow(clippy::too_many_arguments)]
pub fn compute_entity_bounce(
    vel: [f64; 3],
    x_coll: bool,
    z_coll: bool,
    y_coll_below: bool,
    suppressing_bounce: bool,
    entity_bounciness: f64,
    block_bounciness: f64,
    block_suppresses_bounce: bool,
    gravity: f64,
) -> ([f64; 3], bool) {
    let mut rest = if suppressing_bounce { 0.0 } else { entity_bounciness.clamp(0.0, 1.0) };
    let mut out = vel;
    if x_coll {
        out[0] = -vel[0] * rest;
    }
    if z_coll {
        out[2] = -vel[2] * rest;
    }
    let mut bounced = rest > 0.0 && (x_coll || z_coll);
    if y_coll_below {
        rest = if -vel[1] > gravity && !suppressing_bounce && !block_suppresses_bounce {
            rest.max(block_bounciness.clamp(0.0, 1.0))
        } else {
            0.0
        };
        if rest > 0.0 {
            out[1] = -vel[1] * rest;
            bounced = true;
        } else {
            out[1] = 0.0;
        }
    }
    (out, bounced)
}

/// Applies Vanilla 26.3 `Attributes.BOUNCINESS` restitution on player landing, updating velocity
/// and emitting `C_SET_ENTITY_MOTION` + `GameEvent::Bounce` when the player bounces.
pub fn apply_player_bounciness_on_land(
    g: &mut Game,
    slot: usize,
    fall_distance: f64,
    block_bounciness: f64,
    suppresses_bounce: bool,
) -> bool {
    let Some((eid, dim, pos, sneaking, cur_vel)) = g
        .players
        .get(slot)
        .and_then(|o| o.as_ref())
        .map(|p| (p.eid, p.dim, p.pos, p.sneaking, p.vel))
    else {
        return false;
    };
    let entity_bounce = g.cs.effect.attr_value(eid, ATTR_BOUNCINESS).clamp(0.0, 1.0);
    if entity_bounce <= 0.0 && block_bounciness <= 0.0 {
        return false;
    }
    // Estimate downward impact velocity from fall distance if client-driven `vel[1]` is near 0.
    let approx_vy = if cur_vel[1] < -0.08 {
        cur_vel[1]
    } else if fall_distance > 0.1 {
        -(2.0 * 0.08 * fall_distance).sqrt().min(3.92)
    } else {
        0.0
    };
    let (new_vel, bounced) = compute_entity_bounce(
        [cur_vel[0], approx_vy, cur_vel[2]],
        false,
        false,
        true,
        sneaking,
        entity_bounce,
        block_bounciness,
        suppresses_bounce,
        0.08,
    );
    if !bounced || new_vel[1] <= 0.0 {
        return false;
    }
    if let Some(p) = g.player(slot) {
        p.vel[1] = new_vel[1];
        p.send(out::entity_motion(eid, p.vel[0], p.vel[1], p.vel[2]));
    }
    let ctx = crate::game::blocks::sculk::EventContext::from_player(g, slot, None);
    crate::game::blocks::sculk::emit_game_event(g, dim, crate::game::blocks::sculk::GameEvent::Bounce, pos, ctx);
    true
}

/// Vanilla 26.3 `WaypointTransmitter.doesSourceIgnoreReceiver`:
/// returns `true` if `receiver` CAN see `source`'s locator-bar waypoint.
/// Spectators always see non-spectator waypoints; otherwise `dist_sq < min(transmit, receive)^2`.
pub fn waypoint_visible_in_range(
    g: &Game,
    source_eid: i32,
    source_pos: [f64; 3],
    source_spectator: bool,
    receiver_eid: i32,
    receiver_pos: [f64; 3],
    receiver_spectator: bool,
) -> bool {
    if receiver_spectator {
        return !source_spectator;
    }
    if source_spectator {
        return false;
    }
    let tx = g.cs.effect.attr_value(source_eid, ATTR_WAYPOINT_TRANSMIT_RANGE).max(0.0);
    let rx = g.cs.effect.attr_value(receiver_eid, ATTR_WAYPOINT_RECEIVE_RANGE).max(0.0);
    let range = tx.min(rx);
    if range <= 0.0 {
        return false;
    }
    let dx = source_pos[0] - receiver_pos[0];
    let dy = source_pos[1] - receiver_pos[1];
    let dz = source_pos[2] - receiver_pos[2];
    dx * dx + dy * dy + dz * dz < range * range
}

// -------------------------------------------------- Omen Effects & Hero of the Village

/// Vanilla `MobEffects.withSoundOnAdded` sound event for Omen status effects.
#[inline]
pub fn effect_apply_sound(effect_id: &str) -> Option<&'static str> {
    let short = effect_id.strip_prefix("minecraft:").unwrap_or(effect_id);
    match short {
        "bad_omen" => Some("minecraft:entity.player.apply_effect.bad_omen"),
        "raid_omen" => Some("minecraft:entity.player.apply_effect.raid_omen"),
        "trial_omen" => Some("minecraft:entity.player.apply_effect.trial_omen"),
        _ => None,
    }
}

/// Vanilla `Villager.updateSpecialPrices` discount for `MobEffects.HERO_OF_THE_VILLAGE`:
/// `discount = max(1, floor(base_cost * (0.3 + 0.0625 * amplifier)))` (returned as negative delta).
#[inline]
pub fn hero_of_the_village_discount(base_cost: i32, amplifier: i32) -> i32 {
    if base_cost <= 0 {
        return 0;
    }
    let mult = 0.3 + 0.0625 * f64::from(amplifier.max(0));
    let discount = (f64::from(base_cost) * mult).floor() as i32;
    -(discount.max(1))
}

/// Vanilla `TrialSpawnerData.tryDetectPlayers` `BadOmen` -> `TrialOmen` conversion:
/// replaces active `bad_omen` on `slot` with `trial_omen` of duration `18000 * (amp + 1)` ticks
/// and plays `entity.player.apply_effect.trial_omen`.
pub fn convert_bad_omen_to_trial_omen(g: &mut Game, slot: usize, dim: DimensionId, pos: BlockPos) -> bool {
    let Some((eid, ppos)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.eid, p.pos)) else {
        return false;
    };
    let bad_amp = g
        .cs
        .effect
        .active_effects(eid)
        .iter()
        .find(|e| e.id == "minecraft:bad_omen")
        .map(|e| e.amp);
    let Some(amp) = bad_amp else {
        return false;
    };
    let _ = crate::game::cmd::commands::effect::remove_one(g, eid, "minecraft:bad_omen");
    let dur = 18_000 * (amp + 1).max(1);
    let fx = crate::game::cmd::commands::effect::Effect::new("minecraft:trial_omen", dur, 0, false, true, true);
    crate::game::cmd::commands::effect::add_effect(g, eid, fx);
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    track::sound_near_dim(g, dim, "minecraft:entity.player.apply_effect.trial_omen", 7, ppos, 1.0, 1.0, None);
    let _ = at;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::cmd::commands::effect::{add_effect, Effect};
    use rine_protocol::nbt::Tag;

    fn enchanted_pick(damage: u16, mending: bool) -> Stack {
        let id = rine_data::get().items.by_name("diamond_pickaxe").unwrap().id;
        let mut s = Stack::new(id, 1);
        s.damage = damage;
        if mending {
            s.set_component_nbt(
                crate::components::ids().enchantments,
                Tag::compound().with("minecraft:mending", Tag::Int(1)),
            );
        }
        s
    }

    #[test]
    fn mending_repairs_two_durability_per_xp_and_returns_overflow() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("mending");
        let slot = crate::game::redstone::game_tests::add_test_player(&mut g, "Mender", [0.5, 64.0, 0.5]);
        {
            let pl = g.player(slot).unwrap();
            pl.inv.slots[36] = enchanted_pick(16, true); // needs 8 XP to fully repair
            pl.held = 0;
        }

        // 10 XP orb -> 16 durability repaired (8 XP spent), 2 XP remaining
        let rem = repair_player_items_mending(&mut g, slot, 10, 42);
        assert_eq!(g.player(slot).unwrap().inv.slots[36].damage, 0);
        assert_eq!(rem, 2);

        // Non-mending damaged item is untouched and full XP returns
        g.player(slot).unwrap().inv.slots[36] = enchanted_pick(30, false);
        let rem2 = repair_player_items_mending(&mut g, slot, 10, 43);
        assert_eq!(g.player(slot).unwrap().inv.slots[36].damage, 30);
        assert_eq!(rem2, 10);
    }

    #[test]
    fn invisibility_visibility_percent_matches_vanilla_armor_coverage() {
        rine_data::init();
        let empty = Stack::EMPTY;
        let helm = Stack::new(rine_data::get().items.by_name("iron_helmet").unwrap().id, 1);
        let chest = Stack::new(rine_data::get().items.by_name("iron_chestplate").unwrap().id, 1);
        let legs = Stack::new(rine_data::get().items.by_name("iron_leggings").unwrap().id, 1);
        let boots = Stack::new(rine_data::get().items.by_name("iron_boots").unwrap().id, 1);

        // Visible, standing: 1.0
        assert!((living_visibility_percent([&empty; 4], false, false, "zombie") - 1.0).abs() < 1e-6);
        // Invisible, no armor: max(0.0, 0.1) * 0.7 = 0.07
        assert!((living_visibility_percent([&empty; 4], true, false, "zombie") - 0.07).abs() < 1e-6);
        // Invisible, 1 piece armor: 0.25 * 0.7 = 0.175
        assert!((living_visibility_percent([&helm, &empty, &empty, &empty], true, false, "zombie") - 0.175).abs() < 1e-6);
        // Invisible, full armor: 1.0 * 0.7 = 0.7
        assert!((living_visibility_percent([&helm, &chest, &legs, &boots], true, false, "zombie") - 0.7).abs() < 1e-6);
        // Sneaking + invisible no armor: 0.8 * 0.07 = 0.056
        assert!((living_visibility_percent([&empty; 4], true, true, "zombie") - 0.056).abs() < 1e-6);
    }

    #[test]
    fn physics_26_3_attributes_and_waypoint_range() {
        rine_data::init();
        // Modified friction: default modifier 1.0 keeps 0.6; modifier 2.0 reduces slipperiness to 0.2; 0.0 makes frictionless 1.0
        assert!((compute_modified_friction(0.6, 1.0) - 0.6).abs() < 1e-6);
        assert!((compute_modified_friction(0.6, 2.0) - 0.2).abs() < 1e-6);
        assert!((compute_modified_friction(0.6, 0.0) - 1.0).abs() < 1e-6);

        // Entity bounciness reflects downward velocity
        let (v, bounced) = compute_entity_bounce([0.2, -1.0, 0.0], false, false, true, false, 0.8, 0.0, false, 0.08);
        assert!(bounced);
        assert!((v[1] - 0.8).abs() < 1e-6);
        // Suppressing bounce (sneaking) zeroes bounce
        let (v2, bounced2) = compute_entity_bounce([0.2, -1.0, 0.0], false, false, true, true, 0.8, 0.0, false, 0.08);
        assert!(!bounced2);
        assert_eq!(v2[1], 0.0);

        // Waypoint transmit/receive range filtering
        let mut g = crate::game::redstone::game_tests::setup("wp_range");
        assert!(waypoint_visible_in_range(&g, 1, [0.0, 64.0, 0.0], false, 2, [50.0, 64.0, 0.0], false));
        // Restrict source transmit range to 20 blocks -> 50 blocks is hidden, 10 blocks is visible
        g.cs.effect.set_transient_attr_mod(1, ATTR_WAYPOINT_TRANSMIT_RANGE, "test:cap", Some(-59_999_980.0), 0);
        assert!(!waypoint_visible_in_range(&g, 1, [0.0, 64.0, 0.0], false, 2, [50.0, 64.0, 0.0], false));
        assert!(waypoint_visible_in_range(&g, 1, [0.0, 64.0, 0.0], false, 2, [10.0, 64.0, 0.0], false));
        // Spectator receiver bypasses range check
        assert!(waypoint_visible_in_range(&g, 1, [0.0, 64.0, 0.0], false, 2, [50.0, 64.0, 0.0], true));
    }

    #[test]
    fn omen_sounds_bad_to_trial_omen_and_hero_discount() {
        rine_data::init();
        assert_eq!(effect_apply_sound("minecraft:bad_omen"), Some("minecraft:entity.player.apply_effect.bad_omen"));
        assert_eq!(effect_apply_sound("raid_omen"), Some("minecraft:entity.player.apply_effect.raid_omen"));
        assert_eq!(effect_apply_sound("trial_omen"), Some("minecraft:entity.player.apply_effect.trial_omen"));
        assert_eq!(effect_apply_sound("speed"), None);

        // Hero of the Village I (amp=0): floor(10 * 0.3) = 3 -> -3; amp=1: floor(10 * 0.3625) = 3; base 1 -> -1
        assert_eq!(hero_of_the_village_discount(10, 0), -3);
        assert_eq!(hero_of_the_village_discount(20, 4), -11); // floor(20 * (0.3 + 0.25)) = 11
        assert_eq!(hero_of_the_village_discount(1, 0), -1);

        let mut g = crate::game::redstone::game_tests::setup("trial_omen");
        let slot = crate::game::redstone::game_tests::add_test_player(&mut g, "OmenPlayer", [0.5, 64.0, 0.5]);
        let peid = g.player(slot).unwrap().eid;
        add_effect(&mut g, peid, Effect::new("minecraft:bad_omen", 1200, 1, false, true, true));
        assert!(convert_bad_omen_to_trial_omen(&mut g, slot, DimensionId::Overworld, BlockPos::new(0, 64, 0)));
        assert!(!g.cs.effect.active_effects(peid).iter().any(|e| e.id == "minecraft:bad_omen"));
        let to = g.cs.effect.active_effects(peid).iter().find(|e| e.id == "minecraft:trial_omen").unwrap();
        assert_eq!(to.dur, 36_000, "bad_omen II (amp=1) converts to 36000-tick trial_omen");
    }

    #[test]
    fn nautilus_breath_saturation_stat_and_mob_shield_disable() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("wave1c_fx");
        let slot = crate::game::redstone::game_tests::add_test_player(&mut g, "NautTester", [0.5, 64.0, 0.5]);
        let eid = g.player(slot).unwrap().eid;

        // 1. BreathOfTheNautilus prevents underwater air loss without refilling air underwater
        g.world.ensure_chunk(rine_world::ChunkPos::new(0, 0), 0);
        let water = rine_data::get().blocks.default_state("minecraft:water");
        assert_ne!(water, 0);
        g.world.set_block(BlockPos::new(0, 64, 0), water);
        g.world.set_block(BlockPos::new(0, 65, 0), water);
        crate::game::survival::set_air(slot, eid, 150);
        add_effect(&mut g, eid, Effect::new("minecraft:breath_of_the_nautilus", 200, 0, false, true, true));
        let sum = g.cs.effect.summary(eid);
        assert!(sum.water_breathing());
        assert!(!sum.refills_air_underwater());
        for _ in 0..5 {
            g.tick += 1;
            crate::game::survival::tick(&mut g);
        }
        assert_eq!(crate::game::survival::air_of(slot, eid), 150, "BreathOfTheNautilus must freeze air underwater");
        // Adding Water Breathing enables underwater air refill
        add_effect(&mut g, eid, Effect::new("minecraft:water_breathing", 200, 0, false, true, true));
        assert!(g.cs.effect.summary(eid).refills_air_underwater());
        g.tick += 1;
        crate::game::survival::tick(&mut g);
        assert!(crate::game::survival::air_of(slot, eid) > 150);

        // 2. EFF_SATURATION feeds player without incrementing EAT_CAKE_SLICE
        crate::game::cmd::commands::effect::remove_all(&mut g, eid);
        if let Some(p) = g.player(slot) {
            p.food = 10;
            p.saturation = 0.0;
        }
        add_effect(&mut g, eid, Effect::new("minecraft:saturation", 1, 1, false, true, true));
        g.tick += 1;
        crate::game::cmd::commands::effect::tick(&mut g);
        assert_eq!(g.player(slot).unwrap().food, 12);
        let cake = g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::EAT_CAKE_SLICE));
        assert_eq!(cake, 0, "Saturation effect must NOT increment EAT_CAKE_SLICE");

        // 3. Shield disabled by axe-wielding mob (Warden) stops blocking, adds cooldown, emits EntityEvent 30
        let shield_id = rine_data::get().items.by_name("shield").unwrap().id;
        {
            let p = g.player(slot).unwrap();
            p.pos = [0.5, 64.0, 0.5];
            p.yaw = 0.0;
            p.inv.slots[36] = Stack::new(shield_id, 1);
            p.held = 0;
        }
        crate::game::survival::use_item(&mut g, slot, 0, 1);
        g.tick += 10;
        assert!(crate::game::survival::is_blocking(slot, eid, g.tick).is_some());
        let warden_ty = rine_data::get().entities.id("warden").unwrap() as u16;
        let weid = crate::game::entity::spawn_mob(&mut g, warden_ty, [0.5, 64.0, 2.5]);
        let (rem, blocked) = crate::game::item_behavior::try_block_attack(
            &mut g,
            slot,
            eid,
            [0.5, 64.0, 0.5],
            0.0,
            10.0,
            "mob_attack",
            Some((weid, [0.5, 64.0, 2.5])),
        );
        assert!(blocked && rem == 0.0);
        assert!(crate::game::survival::is_blocking(slot, eid, g.tick).is_none(), "Warden hit must disable shield");
        let tick = g.tick;
        assert!(crate::game::item_behavior::is_item_on_cooldown(g.player(slot).unwrap(), &Stack::new(shield_id, 1), tick));
    }
}
