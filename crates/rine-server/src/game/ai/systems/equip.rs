//! Vanilla 26.3 `LivingEntity` / `Mob` equipment system.
//!
//! Stores 6 equipment slots (`mainhand`, `offhand`, `feet`, `legs`, `chest`, `head`)
//! plus vanilla `DropChances` (`0.085` default, `2.0` preserved/guaranteed) and
//! `CanPickUpLoot` in a compact heap-allocated `Box<MobEquip>` present ONLY on
//! mobs that actually hold/wear items or can pick up loot (8 bytes when `None`).
//!
//! Implements:
//! - Exact `ClientboundSetEquipmentPacket` wire encoding
//! - Exact 26.3 `equipment` / `drop_chances` / `CanPickUpLoot` NBT codec
//! - Exact `CombatRules.getDamageAfterAbsorb` (armor + toughness + Protection EPF)
//! - Mainhand weapon damage / knockback / fire aspect bonuses
//! - Undead helmet sun protection & durability wear (`Mob.burnUndead`)
//! - Death equipment drops with vanilla random wear (`Mob.dropCustomDeathLoot`)
//! - `Mob.equipItemIfPossible` / `canReplaceCurrentItem` ground item pickup

use super::super::mobs::{next_f32, next_int};
use crate::combat_data::item as item_combat;
use crate::components;
use crate::out;
use crate::stack::Stack;
use bytes::BytesMut;
use rine_protocol::nbt::Tag;
use rine_protocol::Writer;
use std::sync::OnceLock;

pub const SLOT_MAINHAND: usize = 0;
pub const SLOT_OFFHAND: usize = 1;
pub const SLOT_FEET: usize = 2;
pub const SLOT_LEGS: usize = 3;
pub const SLOT_CHEST: usize = 4;
pub const SLOT_HEAD: usize = 5;

pub const SLOT_NAMES: [&str; 6] = ["mainhand", "offhand", "feet", "legs", "chest", "head"];

/// Vanilla `DropChances.DEFAULT_EQUIPMENT_DROP_CHANCE`.
pub const DEFAULT_DROP_CHANCE: f32 = 0.085;
/// Vanilla `DropChances.PRESERVED_CHANCE` (guaranteed undamaged drop).
pub const PRESERVED_DROP_CHANCE: f32 = 2.0;

#[derive(Clone, Debug)]
pub struct MobEquip {
    pub slots: [Stack; 6],
    pub drop_chances: [f32; 6],
    pub can_pick_up_loot: bool,
    /// Bitmask of slots `0..6` modified since last `C_SET_EQUIPMENT` sync.
    pub dirty_mask: u8,
}

impl Default for MobEquip {
    fn default() -> Self {
        Self {
            slots: [Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY],
            drop_chances: [DEFAULT_DROP_CHANCE; 6],
            can_pick_up_loot: false,
            dirty_mask: 0,
        }
    }
}

impl MobEquip {
    #[inline]
    pub fn is_all_empty(&self) -> bool {
        self.slots.iter().all(Stack::is_empty)
    }

    #[inline]
    pub fn set_slot(&mut self, slot: usize, stack: Stack) {
        if slot < 6 {
            self.slots[slot] = stack;
            self.dirty_mask |= 1u8 << slot;
        }
    }

    #[inline]
    pub fn set_drop_chance(&mut self, slot: usize, chance: f32) {
        if slot < 6 {
            self.drop_chances[slot] = chance;
        }
    }

    #[inline]
    pub fn set_guaranteed_drop(&mut self, slot: usize) {
        self.set_drop_chance(slot, PRESERVED_DROP_CHANCE);
    }

    #[inline]
    pub fn mainhand(&self) -> &Stack {
        &self.slots[SLOT_MAINHAND]
    }

    #[inline]
    pub fn head(&self) -> &Stack {
        &self.slots[SLOT_HEAD]
    }
}

/// Encodes `ClientboundSetEquipmentPacket` (`C_SET_EQUIPMENT`) for all non-empty slots
/// (used on initial entity spawn). Returns `None` if all 6 slots are empty.
pub fn spawn_equipment_packet_raw(eid: i32, eq: &MobEquip) -> Option<BytesMut> {
    let mut mask = 0u8;
    for (i, st) in eq.slots.iter().enumerate() {
        if !st.is_empty() {
            mask |= 1u8 << i;
        }
    }
    if mask == 0 {
        return None;
    }
    Some(encode_equipment_mask(eid, eq, mask))
}

/// Encodes `ClientboundSetEquipmentPacket` for slots in `dirty_mask` and clears `dirty_mask`.
pub fn take_dirty_equipment_packet(eid: i32, eq: &mut MobEquip) -> Option<BytesMut> {
    let mask = eq.dirty_mask & 0x3F;
    if mask == 0 {
        return None;
    }
    eq.dirty_mask = 0;
    Some(encode_equipment_mask(eid, eq, mask))
}

fn encode_equipment_mask(eid: i32, eq: &MobEquip, mask: u8) -> BytesMut {
    rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_EQUIPMENT, |b| {
        b.w_varint(eid);
        let mut rem = mask & 0x3F;
        while rem != 0 {
            let slot = rem.trailing_zeros() as u8;
            rem &= rem - 1;
            let more = if rem != 0 { 0x80 } else { 0 };
            b.w_u8(slot | more);
            out::write_stack(b, &eq.slots[slot as usize]);
        }
    })
}

/// Reads an enchantment level from a stack's `minecraft:enchantments` component (0 if absent).
#[inline]
pub fn enchantment_level(st: &Stack, short_name: &str) -> i32 {
    if st.is_empty() || st.patch.is_none() {
        return 0;
    }
    let fast = crate::combat_data::stack_enchants(st).get(short_name);
    if fast > 0 {
        return fast as i32;
    }
    let c = components::ids();
    let Some(tag) = st.component_nbt(c.enchantments) else { return 0 };
    if let Some(v) = tag.get(short_name).and_then(Tag::as_int) {
        return v;
    }
    let mut buf = [0u8; 64];
    let prefix = b"minecraft:";
    let nb = short_name.as_bytes();
    if prefix.len() + nb.len() <= buf.len() {
        buf[..prefix.len()].copy_from_slice(prefix);
        buf[prefix.len()..prefix.len() + nb.len()].copy_from_slice(nb);
        if let Ok(full) = std::str::from_utf8(&buf[..prefix.len() + nb.len()]) {
            if let Some(v) = tag.get(full).and_then(Tag::as_int) {
                return v;
            }
        }
    }
    0
}

/// Adds or updates one enchantment on a `Stack`'s `minecraft:enchantments` component.
pub fn add_enchantment(st: &mut Stack, full_name: &str, level: i32) {
    if st.is_empty() || level <= 0 {
        return;
    }
    let c = components::ids();
    let mut comp = st
        .component_nbt(c.enchantments)
        .cloned()
        .unwrap_or_else(Tag::compound);
    comp.put(full_name, Tag::Int(level));
    st.set_component_nbt(c.enchantments, comp);
}

/// Computes total `(armor, toughness, knockback_resistance, protection_epf)` from base mob
/// attributes plus all 4 worn armor slots (`feet..=head`).
#[inline]
pub fn armor_stats(base_armor: f32, base_kb_res: f32, eq: Option<&MobEquip>, cause: &str) -> (f32, f32, f32, i32) {
    let mut armor = base_armor;
    let mut toughness = 0.0_f32;
    let mut kb_res = base_kb_res;
    let mut epf = 0i32;
    if let Some(eq) = eq {
        for slot in SLOT_FEET..=SLOT_HEAD {
            let st = &eq.slots[slot];
            if st.is_empty() {
                continue;
            }
            let ic = item_combat(st.item);
            armor += ic.armor();
            toughness += ic.toughness();
            kb_res += ic.knockback_res();
        }
        epf = crate::combat_data::armor_protection_epf(
            [&eq.slots[SLOT_HEAD], &eq.slots[SLOT_CHEST], &eq.slots[SLOT_LEGS], &eq.slots[SLOT_FEET]],
            cause,
        );
    }
    (armor, toughness, kb_res.clamp(0.0, 1.0), epf.min(20))
}

/// Exact vanilla `CombatRules.getDamageAfterAbsorb` (with Breach) followed by
/// `LivingEntity.getDamageAfterMagicAbsorb` enchantment protection.
#[inline]
pub fn apply_armor_and_protection_ex(
    mut dmg: f32,
    armor: f32,
    toughness: f32,
    epf: i32,
    bypasses_armor: bool,
    bypasses_enchantments: bool,
    breach_lvl: u8,
) -> f32 {
    if !bypasses_armor && (armor > 0.0 || breach_lvl > 0) {
        dmg = crate::combat_data::damage_after_armor_with_breach(dmg, armor, toughness, breach_lvl);
    }
    if !bypasses_enchantments && epf > 0 {
        dmg *= 1.0 - (epf.min(20) as f32) / 25.0;
    }
    dmg
}

/// Exact vanilla `CombatRules.getDamageAfterAbsorb(damage, armor, toughness)`
/// followed by `CombatRules.getDamageAfterMagicAbsorb(damage, epf)`.
#[inline]
pub fn apply_armor_and_protection(dmg: f32, armor: f32, toughness: f32, epf: i32, bypasses_armor: bool) -> f32 {
    apply_armor_and_protection_ex(dmg, armor, toughness, epf, bypasses_armor, false, 0)
}

/// Returns `StackEnchants` for a mob's mainhand weapon.
#[inline]
pub fn mainhand_enchants(eq: Option<&MobEquip>) -> crate::combat_data::StackEnchants {
    match eq {
        Some(eq) => crate::combat_data::stack_enchants(&eq.slots[SLOT_MAINHAND]),
        None => crate::combat_data::StackEnchants::default(),
    }
}

/// Vanilla `Attributes.BURNING_TIME` multiplier across a mob's worn armor (`fire_protection`).
#[inline]
pub fn burning_time_mult(eq: Option<&MobEquip>) -> f32 {
    let Some(eq) = eq else { return 1.0 };
    let mut lvl = 0i32;
    for slot in SLOT_FEET..=SLOT_HEAD {
        lvl += crate::combat_data::stack_enchants(&eq.slots[slot]).fire_protection() as i32;
    }
    (1.0 - 0.15 * lvl as f32).max(0.0)
}

/// Wears `eq.slots[slot]` by `amount` durability (respecting Unbreaking); returns `EntityEvent.*_BREAK` if broken.
pub fn wear_mob_slot(eq: &mut MobEquip, slot: usize, amount: i32, rng: &mut u64) -> Option<i8> {
    if slot >= 6 || amount <= 0 {
        return None;
    }
    let st = &mut eq.slots[slot];
    if st.is_empty() || st.component_nbt(components::ids().unbreakable).is_some() {
        return None;
    }
    let max_d = rine_data::get().items.get(st.item).map_or(0, |i| i.max_damage);
    if max_d <= 0 {
        return None;
    }
    let unbreaking = crate::combat_data::stack_enchants(st).unbreaking() as i32;
    let mut actual = 0u16;
    for _ in 0..amount {
        if unbreaking > 0 && next_int(rng, unbreaking + 1) > 0 {
            continue;
        }
        actual = actual.saturating_add(1);
    }
    if actual == 0 {
        return None;
    }
    let next_d = st.damage.saturating_add(actual);
    if i32::from(next_d) >= max_d {
        eq.slots[slot] = Stack::EMPTY;
        eq.dirty_mask |= 1u8 << slot;
        let ev = match slot {
            SLOT_MAINHAND => 47,
            SLOT_OFFHAND => 48,
            SLOT_FEET => 52,
            SLOT_LEGS => 51,
            SLOT_CHEST => 50,
            _ => 49,
        };
        return Some(ev);
    }
    st.damage = next_d;
    None
}

/// Mainhand melee bonus `(damage_add, knockback_add, fire_aspect_level)` for a mob holding a weapon.
#[inline]
pub fn mainhand_attack_bonus(eq: Option<&MobEquip>) -> (f32, f32, u8) {
    let Some(eq) = eq else { return (0.0, 0.0, 0) };
    let main = &eq.slots[SLOT_MAINHAND];
    if main.is_empty() {
        return (0.0, 0.0, 0);
    }
    let mut dmg = item_combat(main.item).attack_damage_mod();
    let mut kb = 0.0_f32;
    let mut fire = 0u8;
    if main.patch.is_some() {
        let sharp = enchantment_level(main, "sharpness");
        if sharp > 0 {
            dmg += 0.5 * (sharp as f32) + 0.5;
        }
        let kb_lvl = enchantment_level(main, "knockback");
        if kb_lvl > 0 {
            kb += kb_lvl as f32;
        }
        let fa = enchantment_level(main, "fire_aspect");
        if fa > 0 {
            fire = fa.min(255) as u8;
        }
    }
    (dmg, kb, fire)
}

/// Returns bow enchantment bonuses `(power_level, punch_level, has_flame)` for a mob's mainhand/offhand bow.
#[inline]
pub fn bow_enchants(eq: Option<&MobEquip>) -> (i32, i32, bool) {
    let Some(eq) = eq else { return (0, 0, false) };
    let bow = if !eq.slots[SLOT_MAINHAND].is_empty() && item_combat(eq.slots[SLOT_MAINHAND].item).is_bow() {
        &eq.slots[SLOT_MAINHAND]
    } else if !eq.slots[SLOT_OFFHAND].is_empty() && item_combat(eq.slots[SLOT_OFFHAND].item).is_bow() {
        &eq.slots[SLOT_OFFHAND]
    } else {
        return (0, 0, false);
    };
    if bow.patch.is_none() {
        return (0, 0, false);
    }
    (
        enchantment_level(bow, "power"),
        enchantment_level(bow, "punch"),
        enchantment_level(bow, "flame") > 0,
    )
}

/// True if the mob holds a bow in either hand (`AbstractSkeleton.reassessWeaponGoal`).
#[inline]
pub fn holds_bow(eq: Option<&MobEquip>) -> bool {
    let Some(eq) = eq else { return false };
    (!eq.slots[SLOT_MAINHAND].is_empty() && item_combat(eq.slots[SLOT_MAINHAND].item).is_bow())
        || (!eq.slots[SLOT_OFFHAND].is_empty() && item_combat(eq.slots[SLOT_OFFHAND].item).is_bow())
}

/// True if the mob holds a crossbow in either hand.
#[inline]
pub fn holds_crossbow(eq: Option<&MobEquip>) -> bool {
    let Some(eq) = eq else { return false };
    (!eq.slots[SLOT_MAINHAND].is_empty() && item_combat(eq.slots[SLOT_MAINHAND].item).is_crossbow())
        || (!eq.slots[SLOT_OFFHAND].is_empty() && item_combat(eq.slots[SLOT_OFFHAND].item).is_crossbow())
}

/// True if the mob holds a trident in either hand.
#[inline]
pub fn holds_trident(eq: Option<&MobEquip>) -> bool {
    let Some(eq) = eq else { return false };
    (!eq.slots[SLOT_MAINHAND].is_empty() && item_combat(eq.slots[SLOT_MAINHAND].item).is_trident())
        || (!eq.slots[SLOT_OFFHAND].is_empty() && item_combat(eq.slots[SLOT_OFFHAND].item).is_trident())
}

/// True if the mob is wearing anything in the head slot (`Mob.burnUndead`).
#[inline]
pub fn has_sun_helmet(eq: Option<&MobEquip>) -> bool {
    eq.is_some_and(|e| !e.slots[SLOT_HEAD].is_empty())
}

/// Exact vanilla `Mob.burnUndead`: damages the head-slot item by `random.nextInt(2)` if damageable;
/// if it breaks, clears `SLOT_HEAD`, marks `dirty_mask`, and returns `Some(49)` (`EQUIPMENT_BREAK_HEAD`).
pub fn wear_sun_helmet(eq: &mut MobEquip, rng: &mut u64) -> Option<i8> {
    let head = &mut eq.slots[SLOT_HEAD];
    if head.is_empty() {
        return None;
    }
    let max_d = rine_data::get().items.get(head.item).map_or(0, |i| i.max_damage);
    if max_d <= 0 {
        return None;
    }
    let wear = next_int(rng, 2) as u16;
    if wear == 0 {
        return None;
    }
    // Unbreaking enchantment reduces wear chance: `1 / (level + 1)`
    let unbreaking = enchantment_level(head, "unbreaking");
    if unbreaking > 0 && next_int(rng, unbreaking + 1) > 0 {
        return None;
    }
    let next_d = head.damage.saturating_add(wear);
    if i32::from(next_d) >= max_d {
        eq.slots[SLOT_HEAD] = Stack::EMPTY;
        eq.dirty_mask |= 1u8 << SLOT_HEAD;
        return Some(49); // EntityEvent.EQUIPMENT_BREAK_HEAD
    }
    head.damage = next_d;
    None
}

/// Exact vanilla `Mob.dropCustomDeathLoot`: collects dropped equipment stacks and clears dropped slots.
pub fn collect_equipment_drops(
    eq: &mut MobEquip,
    killed_by_player: bool,
    looting_lvl: i32,
    rng: &mut u64,
    out: &mut Vec<Stack>,
) {
    let items = &rine_data::get().items;
    for slot in 0..6 {
        let chance = eq.drop_chances[slot];
        if chance <= 0.0 || eq.slots[slot].is_empty() {
            continue;
        }
        let preserve = chance > 1.0;
        let eff_chance = if preserve {
            chance
        } else {
            chance + 0.01 * (looting_lvl.max(0) as f32)
        };
        if (killed_by_player || preserve) && next_f32(rng) < eff_chance {
            let mut st = std::mem::replace(&mut eq.slots[slot], Stack::EMPTY);
            eq.dirty_mask |= 1u8 << slot;
            if !preserve {
                let max_d = items.get(st.item).map_or(0, |i| i.max_damage);
                if max_d > 0 {
                    let span = (max_d - 3).max(1);
                    let r1 = next_int(rng, span);
                    let r2 = next_int(rng, 1 + r1);
                    st.damage = (max_d - r2).clamp(0, u16::MAX as i32) as u16;
                }
            }
            out.push(st);
        }
    }
}

/// Returns `true` if `item_id` is a wearable head item (`carved_pumpkin` or mob skull/head).
#[inline]
fn is_wearable_head_item(item_id: u32) -> bool {
    static LUT: OnceLock<Vec<bool>> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        let items = &rine_data::get().items;
        let mut v = vec![false; items.items.len()];
        for name in [
            "carved_pumpkin",
            "skeleton_skull",
            "wither_skeleton_skull",
            "zombie_head",
            "player_head",
            "creeper_head",
            "dragon_head",
            "piglin_head",
        ] {
            if let Some(info) = items.by_name(name) {
                if let Some(slot) = v.get_mut(info.id as usize) {
                    *slot = true;
                }
            }
        }
        v
    });
    table.get(item_id as usize).copied().unwrap_or(false)
}

/// Counts total enchantment entries on a stack (`Mob.canReplaceEqualItem`).
#[inline]
fn enchantment_count(st: &Stack) -> usize {
    if st.is_empty() || st.patch.is_none() {
        return 0;
    }
    let c = components::ids();
    match st.component_nbt(c.enchantments) {
        Some(Tag::Compound(entries)) => entries.len(),
        _ => 0,
    }
}

/// Exact Vanilla 26.3 `Mob.canReplaceEqualItem`:
/// prefers more enchantments, then lower damage, then having a `custom_name`.
#[inline]
pub fn can_replace_equal_item(candidate: &Stack, current: &Stack) -> bool {
    let new_ench = enchantment_count(candidate);
    let cur_ench = enchantment_count(current);
    if new_ench != cur_ench {
        return new_ench > cur_ench;
    }
    if candidate.damage != current.damage {
        return candidate.damage < current.damage;
    }
    let c = components::ids();
    candidate.component_nbt(c.custom_name).is_some() && current.component_nbt(c.custom_name).is_none()
}

/// Preferred weapon check for `Mob.compareWeapons` (`getPreferredWeaponType`).
#[inline]
fn is_preferred_weapon_for(mob_ty: u16, item_id: u32) -> bool {
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        let ents = &rine_data::get().entities.list;
        ents.iter()
            .map(|e| match e.name.as_str() {
                "skeleton" | "stray" | "bogged" | "parched" => 1,
                "pillager" | "piglin" => 2,
                "drowned" => 3,
                _ => 0,
            })
            .collect()
    });
    let pref = table.get(mob_ty as usize).copied().unwrap_or(0);
    if pref == 0 {
        return false;
    }
    let ic = item_combat(item_id);
    match pref {
        1 => ic.is_bow(),
        2 => ic.is_crossbow(),
        3 => ic.is_trident(),
        _ => false,
    }
}

/// Exact vanilla `Mob.equipItemIfPossible` + `canReplaceCurrentItem` + `canReplaceEqualItem`.
/// Returns `Some(replaced_old_stack)` if `candidate` was equipped (with `replaced_old_stack` possibly empty).
pub fn try_equip_ground_item_for_mob(
    eq: &mut MobEquip,
    mob_ty: u16,
    candidate: &Stack,
    rng: &mut u64,
) -> Option<Stack> {
    if !eq.can_pick_up_loot || candidate.is_empty() {
        return None;
    }
    let ic = item_combat(candidate.item);
    let mut target_slot = match ic.armor_slot() {
        5 => SLOT_HEAD,
        6 => SLOT_CHEST,
        7 => SLOT_LEGS,
        8 => SLOT_FEET,
        _ if is_wearable_head_item(candidate.item) => SLOT_HEAD,
        _ => SLOT_MAINHAND,
    };
    let is_armor_slot = |s: usize| (SLOT_FEET..=SLOT_HEAD).contains(&s);
    let mut should_replace = can_replace_current_item(mob_ty, candidate, &eq.slots[target_slot], target_slot);
    // Vanilla `Mob.equipItemIfPossible`: if armor cannot replace worn armor, fall back to empty mainhand.
    if is_armor_slot(target_slot) && !should_replace {
        target_slot = SLOT_MAINHAND;
        should_replace = eq.slots[SLOT_MAINHAND].is_empty();
    }
    if !should_replace {
        return None;
    }
    let drop_chance = eq.drop_chances[target_slot];
    let old = std::mem::replace(&mut eq.slots[target_slot], candidate.with_count(1));
    eq.drop_chances[target_slot] = PRESERVED_DROP_CHANCE;
    eq.dirty_mask |= 1u8 << target_slot;
    let dropped = if !old.is_empty() && (next_f32(rng) - 0.1).max(0.0) < drop_chance {
        old
    } else {
        Stack::EMPTY
    };
    Some(dropped)
}

/// Exact Vanilla 26.3 `Mob.canReplaceCurrentItem` (`compareArmor` + `compareWeapons`).
pub fn can_replace_current_item(mob_ty: u16, candidate: &Stack, current: &Stack, slot: usize) -> bool {
    if current.is_empty() {
        return true;
    }
    if (SLOT_FEET..=SLOT_HEAD).contains(&slot) {
        if enchantment_level(current, "binding_curse") > 0 {
            return false;
        }
        let new_ic = item_combat(candidate.item);
        let cur_ic = item_combat(current.item);
        let new_def = new_ic.armor();
        let cur_def = cur_ic.armor();
        if (new_def - cur_def).abs() > 1e-4 {
            return new_def > cur_def;
        }
        let new_tough = new_ic.toughness();
        let cur_tough = cur_ic.toughness();
        if (new_tough - cur_tough).abs() > 1e-4 {
            return new_tough > cur_tough;
        }
        return can_replace_equal_item(candidate, current);
    }
    if slot == SLOT_MAINHAND {
        let cur_pref = is_preferred_weapon_for(mob_ty, current.item);
        let new_pref = is_preferred_weapon_for(mob_ty, candidate.item);
        if cur_pref && !new_pref {
            return false;
        }
        if !cur_pref && new_pref {
            return true;
        }
        let new_dmg = item_combat(candidate.item).attack_damage_mod();
        let cur_dmg = item_combat(current.item).attack_damage_mod();
        if (new_dmg - cur_dmg).abs() > 1e-4 {
            return new_dmg > cur_dmg;
        }
        return can_replace_equal_item(candidate, current);
    }
    false
}

/// Backwards-compatible convenience wrapper around `try_equip_ground_item_for_mob`.
pub fn try_equip_ground_item(eq: &mut MobEquip, candidate: &Stack) -> Option<Stack> {
    let mut rng = 1u64;
    try_equip_ground_item_for_mob(eq, u16::MAX, candidate, &mut rng)
}

/// Encodes `MobEquip` into vanilla 26.3 `(equipment_tag, drop_chances_tag)`.
pub fn equip_to_nbt(eq: &MobEquip) -> (Option<Tag>, Option<Tag>) {
    let mut eq_entries = Vec::new();
    let mut dc_entries = Vec::new();
    for slot in 0..6 {
        if !eq.slots[slot].is_empty() {
            eq_entries.push((SLOT_NAMES[slot].to_string(), eq.slots[slot].to_nbt()));
        }
        if (eq.drop_chances[slot] - DEFAULT_DROP_CHANCE).abs() > 1e-6 {
            dc_entries.push((SLOT_NAMES[slot].to_string(), Tag::Float(eq.drop_chances[slot])));
        }
    }
    let eq_tag = (!eq_entries.is_empty()).then_some(Tag::Compound(eq_entries));
    let dc_tag = (!dc_entries.is_empty()).then_some(Tag::Compound(dc_entries));
    (eq_tag, dc_tag)
}

/// Decodes vanilla 26.3 `equipment`, `drop_chances`, and `CanPickUpLoot` from an entity NBT compound.
pub fn equip_from_nbt(root: &Tag) -> Option<Box<MobEquip>> {
    let eq_tag = root.get_compound("equipment");
    let dc_tag = root.get_compound("drop_chances");
    let pickup = root.get_bool_or("CanPickUpLoot", false);
    if eq_tag.is_none() && dc_tag.is_none() && !pickup {
        return None;
    }
    let mut eq = Box::new(MobEquip { can_pick_up_loot: pickup, ..MobEquip::default() });
    if let Some(ct) = eq_tag {
        for (slot, name) in SLOT_NAMES.iter().enumerate() {
            if let Some(st) = ct.get(name).and_then(Stack::from_nbt) {
                if !st.is_empty() {
                    eq.slots[slot] = st;
                }
            }
        }
    }
    if let Some(dt) = dc_tag {
        for (slot, name) in SLOT_NAMES.iter().enumerate() {
            if let Some(v) = dt.get(name).and_then(Tag::as_float) {
                eq.drop_chances[slot] = v;
            }
        }
    }
    Some(eq)
}

/// Vanilla `Mob.aiStep` ground item pickup (`CanPickUpLoot`, `ITEM_PICKUP_REACH = (1, 0, 1)`).
/// Fast-paths in O(N) with zero heap allocations when no pickup-ready items or eligible mobs exist.
pub fn tick_mob_item_pickup(entities: &mut crate::game::entity::Entities, next_eid: &mut i32, mob_griefing: bool) -> Vec<(i32, Stack, u16)> {
    let mut picked_events: Vec<(i32, Stack, u16)> = Vec::new();
    if !mob_griefing {
        return picked_events;
    }
    let mut item_slots: [usize; 64] = [0; 64];
    let mut n_items = 0usize;
    let mut any_mob = false;
    let ents_list = &rine_data::get().entities.list;
    let gold_ingot_id = rine_data::get().items.by_name("gold_ingot").map_or(0, |i| i.id);
    for (i, e) in entities.list.iter().enumerate() {
        if e.removed {
            continue;
        }
        match &e.kind {
            crate::game::entity::Kind::Item { pickup_delay, stack, .. } if *pickup_delay <= 0 && !stack.is_empty() => {
                if n_items < 64 {
                    item_slots[n_items] = i;
                    n_items += 1;
                }
            }
            crate::game::entity::Kind::Mob(m) if !m.dead && !m.no_ai => {
                let mname = ents_list.get(m.ty as usize).map_or("", |et| et.name.as_str());
                if m.equip.as_deref().is_some_and(|eq| eq.can_pick_up_loot)
                    || matches!(mname, "piglin" | "allay" | "sulfur_cube" | "villager")
                {
                    any_mob = true;
                }
            }
            _ => {}
        }
    }
    if n_items == 0 || !any_mob {
        return picked_events;
    }

    let mut dropped_old: Vec<(rine_world::DimensionId, [f64; 3], Stack)> = Vec::new();
    let len = entities.list.len();
    for mi in 0..len {
        let (meid, mty, mpos, mdim, mw, mh, mname) = {
            let e = &entities.list[mi];
            if e.removed {
                continue;
            }
            let crate::game::entity::Kind::Mob(m) = &e.kind else { continue };
            if m.dead || m.no_ai {
                continue;
            }
            let mname = ents_list.get(m.ty as usize).map_or("", |et| et.name.as_str());
            if !m.equip.as_deref().is_some_and(|eq| eq.can_pick_up_loot)
                && !matches!(mname, "piglin" | "allay" | "sulfur_cube" | "villager")
            {
                continue;
            }
            let (w, h) = e.size();
            (e.eid, e.ty, e.pos, e.dim, w, h, mname)
        };
        let hw = mw * 0.5 + 1.0;
        for &ii in &item_slots[..n_items] {
            let (ieid, ipos, stack) = {
                let ie = &entities.list[ii];
                if ie.removed || ie.dim != mdim {
                    continue;
                }
                if (ie.pos[0] - mpos[0]).abs() > hw || (ie.pos[2] - mpos[2]).abs() > hw || ie.pos[1] < mpos[1] - 0.5 || ie.pos[1] > mpos[1] + mh + 0.5 {
                    continue;
                }
                let crate::game::entity::Kind::Item { stack, .. } = &ie.kind else { continue };
                if stack.is_empty() {
                    continue;
                }
                (ie.eid, ie.pos, stack.clone())
            };
            // Adult Piglin picks up dropped `gold_ingot` to start Vanilla 120t bartering cycle.
            if mname == "piglin" && gold_ingot_id != 0 && stack.item == gold_ingot_id {
                let started = {
                    let crate::game::entity::Kind::Mob(m) = &mut entities.list[mi].kind else { break };
                    if !m.is_baby && m.behavior.piglin_start_admiring_gold() {
                        let eq = m.equip.get_or_insert_with(|| Box::new(MobEquip::default()));
                        eq.set_slot(SLOT_OFFHAND, Stack::new(gold_ingot_id, 1));
                        Some(take_dirty_equipment_packet(meid, eq))
                    } else {
                        None
                    }
                };
                if let Some(pkt_opt) = started {
                    picked_events.push((ieid, stack.with_count(1), mty));
                    entities.extra.push((ieid, out::frame(out::take_item(ieid, meid, 1))));
                    if let Some(pkt) = pkt_opt {
                        entities.extra.push((meid, out::frame(pkt)));
                    }
                    let ie = &mut entities.list[ii];
                    if let crate::game::entity::Kind::Item { stack: s, .. } = &mut ie.kind {
                        if s.count > 1 { *s = s.with_count(s.count - 1); } else { ie.removed = true; }
                    }
                    break;
                }
            }
            // Sulfur Cube swallows dropped TNT / gunpowder / sponge / etc. (`SulfurCubeState::swallow_item`).
            if mname == "sulfur_cube" {
                let swallowed = {
                    let crate::game::entity::Kind::Mob(m) = &mut entities.list[mi].kind else { break };
                    m.behavior.sulfur_cube_swallow_item(&stack)
                };
                if swallowed {
                    picked_events.push((ieid, stack.with_count(1), mty));
                    entities.extra.push((ieid, out::frame(out::take_item(ieid, meid, 1))));
                    let ie = &mut entities.list[ii];
                    if let crate::game::entity::Kind::Item { stack: s, .. } = &mut ie.kind {
                        if s.count > 1 { *s = s.with_count(s.count - 1); } else { ie.removed = true; }
                    }
                    break;
                }
                continue;
            }
            // Villager picks up bread, carrots, potatoes, beetroots, wheat, seeds into 8-slot inventory (`Villager.pickUpItem`).
            if mname == "villager" {
                let taken = {
                    let crate::game::entity::Kind::Mob(m) = &mut entities.list[mi].kind else { break };
                    m.behavior.villager_try_pickup_food(&stack)
                };
                if taken > 0 {
                    picked_events.push((ieid, stack.with_count(taken), mty));
                    entities.extra.push((ieid, out::frame(out::take_item(ieid, meid, taken))));
                    let ie = &mut entities.list[ii];
                    if let crate::game::entity::Kind::Item { stack: s, .. } = &mut ie.kind {
                        if s.count > taken { *s = s.with_count(s.count - taken); } else { ie.removed = true; }
                    }
                    break;
                }
                continue;
            }
            // Allay picks up ground items matching its held item (`Allay.pickUpItem`).
            if mname == "allay" {
                let taken = {
                    let crate::game::entity::Kind::Mob(m) = &mut entities.list[mi].kind else { break };
                    m.behavior.allay_try_pickup_item(stack.item, stack.count.clamp(0, 64) as u8)
                };
                if taken > 0 {
                    picked_events.push((ieid, stack.with_count(i32::from(taken)), mty));
                    entities.extra.push((ieid, out::frame(out::take_item(ieid, meid, i32::from(taken)))));
                    let ie = &mut entities.list[ii];
                    if let crate::game::entity::Kind::Item { stack: s, .. } = &mut ie.kind {
                        if s.count > i32::from(taken) { *s = s.with_count(s.count - i32::from(taken)); } else { ie.removed = true; }
                    }
                    break;
                }
                continue;
            }
            let equipped = {
                let crate::game::entity::Kind::Mob(m) = &mut entities.list[mi].kind else { break };
                let mob_ty = m.ty;
                let mut rng = m.rng;
                let res = if let Some(eq) = m.equip.as_deref_mut() {
                    if let Some(old) = try_equip_ground_item_for_mob(eq, mob_ty, &stack, &mut rng) {
                        m.persistence_required = true;
                        let pkt = take_dirty_equipment_packet(meid, eq);
                        Some((old, pkt))
                    } else {
                        None
                    }
                } else {
                    None
                };
                m.rng = rng;
                res
            };
            if let Some((old, eq_pkt)) = equipped {
                picked_events.push((ieid, stack.with_count(1), mty));
                entities.extra.push((ieid, out::frame(out::take_item(ieid, meid, 1))));
                if let Some(pkt) = eq_pkt {
                    entities.extra.push((meid, out::frame(pkt)));
                }
                let ie = &mut entities.list[ii];
                if let crate::game::entity::Kind::Item { stack: s, .. } = &mut ie.kind {
                    if s.count > 1 {
                        *s = s.with_count(s.count - 1);
                        let rest = s.clone();
                        entities.extra.push((ieid, out::frame(out::Meta::new(ieid).item(8, &rest).finish())));
                    } else {
                        ie.removed = true;
                    }
                }
                if !old.is_empty() {
                    dropped_old.push((mdim, ipos, old));
                }
                break;
            }
        }
    }
    let item_ty = crate::game::entity_data::ids().item;
    for (dim, pos, stack) in dropped_old {
        let eid = *next_eid;
        *next_eid += 1;
        let mut e = crate::game::entity::Ent::new(
            eid,
            uuid::Uuid::new_v4(),
            item_ty,
            crate::game::entity::Kind::Item { stack, pickup_delay: 10, health: 5 },
            [pos[0], pos[1] + 0.5, pos[2]],
            [0.0, 0.2, 0.0],
        );
        e.dim = dim;
        entities.spawn(e);
    }
    picked_events
}

// ============================================================================
// Vanilla 26.3 Mob Suffocation (`Entity.isInWall`) & Freezing (`TicksFrozen`)
// ============================================================================

/// Bitflag for `#minecraft:freeze_immune_entity_types`.
pub const FREEZE_FLAG_IMMUNE: u8 = 1 << 0;
/// Bitflag for `#minecraft:freeze_hurts_extra_types` (5.0 HP instead of 1.0 HP).
pub const FREEZE_FLAG_EXTRA_DAMAGE: u8 = 1 << 1;

/// O(1) lookup for Vanilla 26.3 `#minecraft:freeze_immune_entity_types` (`stray`, `polar_bear`,
/// `snow_golem`, `wither`) and `#minecraft:freeze_hurts_extra_types` (`strider`, `blaze`, `magma_cube`).
#[inline]
pub fn freeze_entity_flags(ty: u16) -> u8 {
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        rine_data::get()
            .entities
            .list
            .iter()
            .map(|e| match e.name.as_str() {
                "stray" | "polar_bear" | "snow_golem" | "wither" => FREEZE_FLAG_IMMUNE,
                "strider" | "blaze" | "magma_cube" => FREEZE_FLAG_EXTRA_DAMAGE,
                _ => 0,
            })
            .collect()
    });
    table.get(ty as usize).copied().unwrap_or(0)
}

/// O(1) lookup for Vanilla 26.3 `#minecraft:freeze_immune_wearables`
/// (`leather_boots`, `leather_leggings`, `leather_chestplate`, `leather_helmet`, `leather_horse_armor`).
#[inline]
pub fn is_freeze_immune_wearable(item_id: u32) -> bool {
    static LUT: OnceLock<Vec<bool>> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        let items = &rine_data::get().items;
        let mut v = vec![false; items.items.len()];
        for name in [
            "leather_boots",
            "leather_leggings",
            "leather_chestplate",
            "leather_helmet",
            "leather_horse_armor",
        ] {
            if let Some(info) = items.by_name(name) {
                if let Some(slot) = v.get_mut(info.id as usize) {
                    *slot = true;
                }
            }
        }
        v
    });
    table.get(item_id as usize).copied().unwrap_or(false)
}

/// Returns `true` if `eq` wears any `#minecraft:freeze_immune_wearables` armor piece.
#[inline]
pub fn mob_has_freeze_immune_wearable(eq: Option<&MobEquip>) -> bool {
    eq.is_some_and(|e| {
        e.slots[SLOT_FEET..=SLOT_HEAD]
            .iter()
            .any(|s| !s.is_empty() && is_freeze_immune_wearable(s.item))
    })
}

/// Exact Vanilla 26.3 `LivingEntity.tryAddFrost` movement speed additive penalty (`-0.05 * percentFrozen`).
#[inline]
pub fn freeze_speed_penalty(ticks_frozen: i32) -> f32 {
    if ticks_frozen <= 0 {
        return 0.0;
    }
    let pct = (ticks_frozen.min(140) as f32) / 140.0;
    -0.05 * pct
}

/// O(1) lookup for `noPhysics` mob types exempt from `Entity.isInWall` suffocation (`vex`, `ender_dragon`).
#[inline]
pub fn is_suffocation_exempt(ty: u16) -> bool {
    static LUT: OnceLock<Vec<bool>> = OnceLock::new();
    let table = LUT.get_or_init(|| {
        rine_data::get()
            .entities
            .list
            .iter()
            .map(|e| matches!(e.name.as_str(), "vex" | "ender_dragon"))
            .collect()
    });
    table.get(ty as usize).copied().unwrap_or(false)
}

/// Exact Vanilla 26.3 `Entity.isInWall`: tests whether the eye-level AABB
/// `AABB.ofSize(eyePos, width * 0.8, 1.0e-6, width * 0.8)` intersects a suffocating block's collision shape.
#[inline]
pub fn is_in_wall_box(
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
    pos: [f64; 3],
    width: f64,
    eye_height: f32,
) -> bool {
    let eye_y_f = pos[1] + eye_height as f64;
    let hw = width * 0.4;
    let x0 = (pos[0] - hw).floor() as i32;
    let x1 = (pos[0] + hw).floor() as i32;
    let y0 = (eye_y_f - 5.0e-7).floor() as i32;
    let y1 = (eye_y_f + 5.0e-7).floor() as i32;
    let z0 = (pos[2] - hw).floor() as i32;
    let z1 = (pos[2] + hw).floor() as i32;
    let blocks = &rine_data::get().blocks;
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let st = get_block(x, y, z);
                if !crate::game::survival::is_suffocating(st) {
                    continue;
                }
                let si = blocks.state(st);
                for bb in &blocks.shapes[si.shape as usize] {
                    if (x as f64 + bb[0] as f64) < pos[0] + hw
                        && (x as f64 + bb[3] as f64) > pos[0] - hw
                        && (y as f64 + bb[1] as f64) < eye_y_f + 5.0e-7
                        && (y as f64 + bb[4] as f64) > eye_y_f - 5.0e-7
                        && (z as f64 + bb[2] as f64) < pos[2] + hw
                        && (z as f64 + bb[5] as f64) > pos[2] - hw
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(test)]
mod env_tests {
    use super::*;

    #[test]
    fn suffocation_and_freezing_vanilla_parity() {
        rine_data::init();
        let d = rine_data::get();
        let stone = d.blocks.default_state("stone");
        let slab_bottom = d.blocks.parse_state("stone_slab[type=bottom]").unwrap();

        // 1. `Entity.isInWall`: eye inside solid stone suffocates; eye above bottom slab does not; vex/dragon exempt
        assert!(is_in_wall_box(|_, y, _| if y == 65 { stone } else { 0 }, [0.5, 64.0, 0.5], 0.6, 1.62));
        assert!(!is_in_wall_box(|_, y, _| if y == 65 { slab_bottom } else { 0 }, [0.5, 64.0, 0.5], 0.6, 1.62));
        let vex_ty = d.entities.id("vex").unwrap() as u16;
        let dragon_ty = d.entities.id("ender_dragon").unwrap() as u16;
        let zombie_ty = d.entities.id("zombie").unwrap() as u16;
        assert!(is_suffocation_exempt(vex_ty));
        assert!(is_suffocation_exempt(dragon_ty));
        assert!(!is_suffocation_exempt(zombie_ty));

        // 2. `#minecraft:freeze_immune_entity_types` & `#minecraft:freeze_hurts_extra_types`
        for name in ["stray", "polar_bear", "snow_golem", "wither"] {
            let ty = d.entities.id(name).unwrap() as u16;
            assert_eq!(freeze_entity_flags(ty) & FREEZE_FLAG_IMMUNE, FREEZE_FLAG_IMMUNE, "{name} must be freeze-immune");
        }
        for name in ["strider", "blaze", "magma_cube"] {
            let ty = d.entities.id(name).unwrap() as u16;
            assert_eq!(
                freeze_entity_flags(ty) & FREEZE_FLAG_EXTRA_DAMAGE,
                FREEZE_FLAG_EXTRA_DAMAGE,
                "{name} must take extra freeze damage (5.0 HP)"
            );
        }
        assert_eq!(freeze_entity_flags(zombie_ty), 0);

        // 3. `#minecraft:freeze_immune_wearables` + `MobEquip` check + exact `-0.05` frost speed penalty
        for name in ["leather_boots", "leather_leggings", "leather_chestplate", "leather_helmet", "leather_horse_armor"] {
            let id = d.items.by_name(name).unwrap().id;
            assert!(is_freeze_immune_wearable(id), "{name} must grant freeze immunity");
        }
        let iron_boots = d.items.by_name("iron_boots").unwrap().id;
        assert!(!is_freeze_immune_wearable(iron_boots));

        let mut eq = MobEquip::default();
        assert!(!mob_has_freeze_immune_wearable(Some(&eq)));
        eq.set_slot(SLOT_FEET, Stack::new(d.items.by_name("leather_boots").unwrap().id, 1));
        assert!(mob_has_freeze_immune_wearable(Some(&eq)));

        assert_eq!(freeze_speed_penalty(0), 0.0);
        assert!((freeze_speed_penalty(70) + 0.025).abs() < 1e-6);
        assert!((freeze_speed_penalty(140) + 0.05).abs() < 1e-6);
        assert!((freeze_speed_penalty(300) + 0.05).abs() < 1e-6);
    }
}
