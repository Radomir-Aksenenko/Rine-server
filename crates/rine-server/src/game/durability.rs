//! Item durability (`minecraft:damage`): wear from mining, melee hits and
//! armor hits, breakage, Unbreaking (`RemoveBinomial`), `minecraft:max_damage`,
//! `minecraft:weapon.item_damage_per_attack`, `minecraft:equippable.damage_on_hurt`,
//! and the damage value read from a creative slot.
//!
//! Rules follow vanilla 26.3: `Item.mineBlock` (tool `damage_per_block`,
//! only where the block has hardness), `ShearsItem.mineBlock` (any non-fire
//! block), `ItemStack.postHurtEnemy` (`Weapon.item_damage_per_attack`),
//! `LivingEntity.doHurtEquipment`, `EnchantmentHelper.processDurabilityChange`
//! (`unbreaking.json`) and `ItemStack.hurtAndBreak`. Creative and spectator
//! players never wear their items.

use super::items;
use super::player::Player;
use crate::out;
use crate::stack::Stack;
use bytes::Bytes;
use rine_protocol::nbt::Tag;
use rine_protocol::{ProtoError, Reader};
use rine_world::DimensionId;
use std::sync::atomic::{AtomicU64, Ordering};

/// Zero-cost host boundary decoupling item durability wear/mending from `Game` and `track`.
pub trait DurabilityHost {
    fn tick(&self) -> u64;
    fn player_mut(&mut self, slot: usize) -> Option<&mut Player>;
    fn send_to_trackers(&mut self, eid: i32, frame: &Bytes);
    fn send_near_dim(&mut self, dim: DimensionId, pos: [f64; 3], range: f64, except: Option<usize>, frame: &Bytes);
    fn award_broken_stat(&mut self, slot: usize, item: u32);
    fn check_durability_advancements(&mut self, slot: usize, worn_snapshot: &Stack, total: i32, delta: i32);
    fn equipment_changed(&mut self, slot: usize);
}

static WEAR_NONCE: AtomicU64 = AtomicU64::new(1);

/// Tool family, as it decides wear.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Family {
    /// pickaxe, axe, shovel, hoe: `damage_per_block` 1, `item_damage_per_attack` 2.
    Digger,
    /// sword: 2 per block, 1 per attack.
    Sword,
    /// mace, trident: 2 per block, 1 per attack.
    Heavy,
    /// shears: 1 per block (not fire), no attack wear.
    Shears,
    Other,
}

const FAM_OTHER: u8 = 0;
const FAM_DIGGER: u8 = 1;
const FAM_SWORD: u8 = 2;
const FAM_HEAVY: u8 = 3;
const FAM_SHEARS: u8 = 4;
const ARMOR_BIT: u8 = 0x08;

fn family_slow(n: &str) -> Family {
    if n == "minecraft:shears" {
        Family::Shears
    } else if n == "minecraft:mace" || n == "minecraft:trident" {
        Family::Heavy
    } else if n.ends_with("_sword") {
        Family::Sword
    } else if n.ends_with("_pickaxe") || n.ends_with("_axe") || n.ends_with("_shovel") || n.ends_with("_hoe") {
        Family::Digger
    } else {
        Family::Other
    }
}

fn is_armor_slow(n: &str) -> bool {
    n.ends_with("_helmet") || n.ends_with("_chestplate") || n.ends_with("_leggings") || n.ends_with("_boots")
}

fn item_flags_lut() -> &'static [u8] {
    static LUT: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        rine_data::get()
            .items
            .items
            .iter()
            .map(|info| {
                let n = info.name.as_str();
                let fam = match family_slow(n) {
                    Family::Other => FAM_OTHER,
                    Family::Digger => FAM_DIGGER,
                    Family::Sword => FAM_SWORD,
                    Family::Heavy => FAM_HEAVY,
                    Family::Shears => FAM_SHEARS,
                };
                fam | if is_armor_slow(n) { ARMOR_BIT } else { 0 }
            })
            .collect()
    })
}

#[inline]
fn family(item: u32) -> Family {
    match item_flags_lut().get(item as usize).copied().unwrap_or(FAM_OTHER) & 0x07 {
        FAM_DIGGER => Family::Digger,
        FAM_SWORD => Family::Sword,
        FAM_HEAVY => Family::Heavy,
        FAM_SHEARS => Family::Shears,
        _ => Family::Other,
    }
}

/// Armor pieces that wear when hit (`Equippable.damageOnHurt`, elytra excluded).
#[inline]
fn is_armor(item: u32) -> bool {
    (item_flags_lut().get(item as usize).copied().unwrap_or(0) & ARMOR_BIT) != 0
}

/// Wear for one block broken with `item` (`block` is the block name, `hardness`
/// the block hardness, where `-1` means unbreakable and never reaches here).
pub fn mine_wear(item: u32, block: &str, hardness: f32) -> i32 {
    match family(item) {
        Family::Digger => i32::from(hardness != 0.0),
        Family::Sword | Family::Heavy => {
            if hardness != 0.0 {
                2
            } else {
                0
            }
        }
        Family::Shears => i32::from(block != "minecraft:fire" && block != "minecraft:soul_fire"),
        Family::Other => 0,
    }
}

/// Vanilla `Item.canDestroyBlock`: returns `false` in creative mode if `minecraft:tool`
/// sets `can_destroy_blocks_in_creative: false` (or for default swords/tridents/maces/debug_stick).
pub fn can_destroy_block_in_creative(s: &Stack) -> bool {
    use crate::components::item_behavior::ComponentOverride;
    if s.is_empty() {
        return true;
    }
    if rine_data::get()
        .items
        .get(s.item)
        .is_some_and(|i| i.name == "minecraft:debug_stick")
    {
        return false;
    }
    match crate::components::specs::tool_override(s.patch.as_deref()) {
        ComponentOverride::Removed => true,
        ComponentOverride::Custom(tool) => tool.can_destroy_blocks_in_creative,
        ComponentOverride::Default => !matches!(family(s.item), Family::Sword | Family::Heavy),
    }
}

/// Resolves the custom `minecraft:break_sound` if explicitly patched on `s` (`None` if default or removed).
pub fn custom_break_sound(s: &Stack) -> Option<String> {
    use crate::components::item_behavior::ComponentOverride;
    if s.is_empty() {
        return None;
    }
    match crate::components::specs::break_sound_override(s.patch.as_deref()) {
        ComponentOverride::Custom(snd) => Some(snd),
        ComponentOverride::Removed | ComponentOverride::Default => None,
    }
}

/// Wear for one melee hit that lands with `item` in hand (default vanilla LUT).
pub fn attack_wear(item: u32) -> i32 {
    match family(item) {
        Family::Digger => 2,
        Family::Sword | Family::Heavy => 1,
        Family::Shears | Family::Other => 0,
    }
}

/// Vanilla `ItemStack.getMaxDamage()`: respects `minecraft:max_damage` component
/// overrides and removals, falling back to the item's default `max_damage`.
#[inline]
pub fn effective_max_damage(s: &Stack) -> i32 {
    if s.is_empty() {
        return 0;
    }
    let c = crate::components::ids();
    if s.is_component_removed(c.max_damage) {
        return 0;
    }
    if let Some(Tag::Int(n)) = s.component_nbt(c.max_damage) {
        return (*n).max(0);
    }
    items::info(s.item).map_or(0, |i| i.max_damage)
}

/// Vanilla `ItemStack.mineBlock` (`Tool.damagePerBlock`): respects `minecraft:tool`
/// component override/removal, falling back to `mine_wear`.
#[inline]
pub fn stack_mine_wear(s: &Stack, block: &str, hardness: f32) -> i32 {
    if s.is_empty() {
        return 0;
    }
    let c = crate::components::ids();
    if s.is_component_removed(c.tool) {
        return 0;
    }
    if let Some(tag) = s.component_nbt(c.tool) {
        let dpb = tag.get_int_or("damage_per_block", 1).max(0);
        return if hardness != 0.0 { dpb } else { 0 };
    }
    mine_wear(s.item, block, hardness)
}

/// Vanilla `ItemStack.postHurtEnemy` (`Weapon.itemDamagePerAttack`):
/// respects `minecraft:weapon` component override/removal, falling back to `attack_wear`.
#[inline]
pub fn stack_attack_wear(s: &Stack) -> i32 {
    if s.is_empty() {
        return 0;
    }
    let c = crate::components::ids();
    if s.is_component_removed(c.weapon) {
        return 0;
    }
    if let Some(tag) = s.component_nbt(c.weapon) {
        return tag.get_int_or("item_damage_per_attack", 1).max(0);
    }
    attack_wear(s.item)
}

/// Vanilla `LivingEntity.doHurtEquipment`: checks `minecraft:equippable.damage_on_hurt`
/// (default `true` when custom `equippable` component is present; falls back to `is_armor`).
#[inline]
pub fn armor_damage_on_hurt(s: &Stack) -> bool {
    if s.is_empty() {
        return false;
    }
    let c = crate::components::ids();
    if s.is_component_removed(c.equippable) {
        return false;
    }
    if let Some(tag) = s.component_nbt(c.equippable) {
        return tag.get_bool_or("damage_on_hurt", true);
    }
    is_armor(s.item)
}

/// Vanilla 26.3 `unbreaking.json` (`RemoveBinomial` in `EnchantmentHelper.processDurabilityChange`):
/// - `#minecraft:enchantable/armor`: each damage point is negated with chance `2*lvl / (5*(lvl+1))`
///   (i.e. kept with probability `0.6 + 0.4 / (lvl + 1)`).
/// - All other damageable items (tools, weapons, shields, elytra): each damage point is negated
///   with chance `lvl / (lvl + 1)` (i.e. kept with probability `1 / (lvl + 1)`).
pub fn apply_unbreaking(amount: i32, level: i32, armor: bool, seed: u64) -> i32 {
    if amount <= 0 || level <= 0 {
        return amount.max(0);
    }
    let lvl = level as f64;
    let negate_chance = if armor {
        (2.0 * lvl) / (5.0 * (lvl + 1.0))
    } else {
        lvl / (lvl + 1.0)
    };
    let mut state = seed ^ 0x9E37_79B9_7F4A_7C15;
    let mut kept = 0i32;
    for _ in 0..amount {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let r = ((z >> 11) as f64) * (1.0 / ((1u64 << 53) as f64));
        if r >= negate_chance {
            kept += 1;
        }
    }
    kept
}

/// `ItemStack.hurtAndBreak` for the inventory slot `idx`. Only survival and
/// adventure players wear items. Breaking empties the slot and sends the
/// equipment break entity event (47 main hand, 48 off hand, 49-52 head,
/// chest, legs, feet) to the player and its trackers before the slot update.
pub fn wear<H: DurabilityHost>(g: &mut H, slot: usize, idx: usize, amount: i32) {
    if amount <= 0 {
        return;
    }
    let now = g.tick();
    let Some(p) = g.player_mut(slot) else { return };
    if !(p.gamemode == 0 || p.gamemode == 2) {
        return;
    }
    let s = &p.inv.slots[idx];
    let max = effective_max_damage(s);
    if max <= 0 || s.is_empty() {
        return;
    }
    if s.component_nbt(crate::components::ids().unbreakable).is_some() {
        return;
    }
    let unbreaking_lvl = crate::item_use::enchantment_level(s, "unbreaking");
    let effective = if unbreaking_lvl > 0 {
        let nonce = WEAR_NONCE.fetch_add(1, Ordering::Relaxed);
        let seed = now.wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ ((p.eid as u64) << 32)
            ^ ((idx as u64) << 16)
            ^ (s.damage as u64)
            ^ nonce.wrapping_mul(0x517C_C1B7_2722_0A95);
        apply_unbreaking(amount, unbreaking_lvl as i32, is_armor(s.item), seed)
    } else {
        amount
    };
    if effective <= 0 {
        return;
    }
    let eid = p.eid;
    let sid = p.inv.state_id;
    let broken_item = s.item;
    let total = s.damage as i32 + effective;
    let mut broke = false;
    let p_dim = p.dim;
    let p_pos = p.pos;
    let worn_snapshot = if total >= max {
        let custom_break_sound: Option<String> = s
            .component_nbt(crate::components::ids().break_sound)
            .and_then(|t| match t {
                rine_protocol::nbt::Tag::String(n) => Some(n.clone()),
                rine_protocol::nbt::Tag::Compound(_) => t.get_str("sound_id").map(str::to_string),
                _ => None,
            });
        let mut snap = std::mem::replace(&mut p.inv.slots[idx], Stack::EMPTY);
        snap.damage = max as u16;
        let ev = out::frame(out::entity_event(eid, break_event(idx)));
        p.out.push(ev.clone());
        g.send_to_trackers(eid, &ev);
        if let Some(ref snd) = custom_break_sound {
            if let Some(sid_ev) = rine_data::get().registries.reg("minecraft:sound_event").id_with_default_ns(snd) {
                let sf = out::frame(out::sound(sid_ev, 7, p_pos[0], p_pos[1], p_pos[2], 0.8, 1.0, now as i64));
                if let Some(p) = g.player_mut(slot) {
                    p.out.push(sf.clone());
                }
                g.send_near_dim(p_dim, p_pos, 16.0, Some(slot), &sf);
            }
        }
        broke = true;
        snap
    } else {
        let actual = total - s.damage as i32;
        if actual <= 0 {
            return;
        }
        p.inv.slots[idx].damage = total as u16;
        p.inv.slots[idx].clone()
    };
    if broke {
        g.award_broken_stat(slot, broken_item);
    }
    g.check_durability_advancements(slot, &worn_snapshot, total, -effective);
    let Some(p) = g.player_mut(slot) else { return };
    let pkt = out::container_slot(0, sid, idx as i16, &p.inv.slots[idx]);
    p.send(pkt);
    g.equipment_changed(slot);
}

/// Equipment break event for an inventory slot (`EntityEvent.*_BREAK`).
fn break_event(idx: usize) -> i8 {
    match idx {
        45 => 48,
        5 => 49,
        6 => 50,
        7 => 51,
        8 => 52,
        _ => 47,
    }
}

/// A block was broken by `slot` with the held item (survival or adventure).
pub fn on_mine<H: DurabilityHost>(g: &mut H, slot: usize, block: &str, hardness: f32) {
    let Some(p) = g.player_mut(slot) else { return };
    let idx = 36 + p.held as usize;
    let n = stack_mine_wear(&p.inv.slots[idx], block, hardness);
    wear(g, slot, idx, n);
}

/// A melee hit landed with the held item.
pub fn on_attack<H: DurabilityHost>(g: &mut H, slot: usize) {
    let Some(p) = g.player_mut(slot) else { return };
    let idx = 36 + p.held as usize;
    let n = stack_attack_wear(&p.inv.slots[idx]);
    wear(g, slot, idx, n);
}

/// Vanilla `ExperienceOrb.repairPlayerItems` (`minecraft:mending` / `REPAIR_WITH_XP`):
/// randomly selects a damaged equipped item (mainhand, offhand, armor 5..=8) with `mending`,
/// repairs `min(amount * 2, damage)` durability, recurses with remaining XP, syncs modified
/// slots, and returns leftover XP for the player.
pub fn mending_repair_player<H: DurabilityHost>(g: &mut H, slot: usize, mut amount: i32) -> i32 {
    if amount <= 0 {
        return amount;
    }
    let mut synced_mask = 0u8;
    let mut seed = g
        .tick()
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ WEAR_NONCE.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x517C_C1B7_2722_0A95);
    let Some(p) = g.player_mut(slot) else { return amount };
    let equip_slots = [36 + p.held as usize, 45, 5, 6, 7, 8];
    let sid = p.inv.state_id;

    for _ in 0..6 {
        if amount <= 0 {
            break;
        }
        let mut cands = [0usize; 6];
        let mut cand_bits = [0u8; 6];
        let mut n = 0usize;
        for (bit, &sidx) in equip_slots.iter().enumerate() {
            let st = &p.inv.slots[sidx];
            if !st.is_empty()
                && st.damage > 0
                && crate::item_use::enchantment_level(st, "mending") > 0
            {
                cands[n] = sidx;
                cand_bits[n] = 1u8 << bit;
                n += 1;
            }
        }
        if n == 0 {
            break;
        }
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let pick = ((seed >> 32) as usize) % n;
        let sidx = cands[pick];
        let to_repair_from_xp = amount.saturating_mul(2);
        if to_repair_from_xp <= 0 {
            break;
        }
        let dmg = p.inv.slots[sidx].damage as i32;
        let repair = to_repair_from_xp.min(dmg);
        if repair <= 0 {
            break;
        }
        p.inv.slots[sidx].damage = (dmg - repair) as u16;
        synced_mask |= cand_bits[pick];
        let consumed = (repair as i64 * amount as i64 / to_repair_from_xp as i64) as i32;
        amount -= consumed;
    }

    if synced_mask != 0 {
        for (bit, &sidx) in equip_slots.iter().enumerate() {
            if (synced_mask & (1u8 << bit)) != 0 {
                let it = p.inv.slots[sidx].clone();
                p.send(out::container_slot(0, sid, sidx as i16, &it));
            }
        }
        g.equipment_changed(slot);
    }
    amount.max(0)
}

/// `LivingEntity.doHurtEquipment`: each worn armor piece with `equippable.damage_on_hurt`
/// takes `max(1, damage / 4)`. Callers skip damage that bypasses armor.
pub fn hurt_armor<H: DurabilityHost>(g: &mut H, slot: usize, damage: f32) {
    if damage <= 0.0 {
        return;
    }
    let n = (damage / 4.0).max(1.0) as i32;
    let Some(p) = g.player_mut(slot) else { return };
    let mut worn = [0usize; 4];
    let mut wn = 0usize;
    for i in [5usize, 6, 7, 8] {
        if armor_damage_on_hurt(&p.inv.slots[i]) {
            worn[wn] = i;
            wn += 1;
        }
    }
    for &idx in &worn[..wn] {
        wear(g, slot, idx, n);
    }
}

/// Reads an ItemStack body from a creative slot packet (the untrusted,
/// length-prefixed component patch) preserving all data components.
pub fn read_creative_stack(r: &mut Reader, item: u32, count: i32) -> Result<Stack, ProtoError> {
    let (raw_damage, patch) = crate::components::read_delimited_patch(r)?;
    let c = crate::components::ids();
    let max = match patch.as_ref() {
        Some(p) if p.is_removed(c.max_damage) => 0,
        Some(p) => match p.get_nbt(c.max_damage) {
            Some(Tag::Int(n)) => (*n).max(0),
            _ => items::info(item).map_or(0, |i| i.max_damage),
        },
        None => items::info(item).map_or(0, |i| i.max_damage),
    };
    let damage = if max > 0 { raw_damage.min((max - 1).max(0) as u16) } else { raw_damage };
    Ok(Stack::with_patch(item, count.min(99), damage, patch))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::Writer;
    use bytes::BytesMut;

    fn id(name: &str) -> u32 {
        rine_data::init();
        items::id(name).unwrap_or_else(|| panic!("no item {name}"))
    }

    #[test]
    fn mining_wear_follows_vanilla_families() {
        let stone = "minecraft:stone";
        assert_eq!(mine_wear(id("minecraft:iron_pickaxe"), stone, 1.5), 1);
        assert_eq!(mine_wear(id("minecraft:iron_pickaxe"), "minecraft:grass_block", 0.0), 0);
        assert_eq!(mine_wear(id("minecraft:iron_sword"), stone, 1.5), 2);
        assert_eq!(mine_wear(id("minecraft:iron_sword"), "minecraft:grass_block", 0.0), 0);
        assert_eq!(mine_wear(id("minecraft:shears"), "minecraft:oak_leaves", 0.0), 1);
        assert_eq!(mine_wear(id("minecraft:shears"), "minecraft:fire", 0.0), 0);
        assert_eq!(mine_wear(id("minecraft:stick"), stone, 1.5), 0);
    }

    #[test]
    fn attack_wear_follows_weapon_component() {
        assert_eq!(attack_wear(id("minecraft:iron_axe")), 2);
        assert_eq!(attack_wear(id("minecraft:iron_pickaxe")), 2);
        assert_eq!(attack_wear(id("minecraft:iron_sword")), 1);
        assert_eq!(attack_wear(id("minecraft:stick")), 0);
    }

    #[test]
    fn break_event_codes_match_equipment_slots() {
        assert_eq!(break_event(36), 47);
        assert_eq!(break_event(45), 48);
        assert_eq!(break_event(5), 49);
        assert_eq!(break_event(8), 52);
    }

    #[test]
    fn creative_patch_keeps_damage_and_skips_other_components() {
        rine_data::init();
        let damage_id = out::damage_component_id();
        let mut buf = BytesMut::new();
        buf.w_varint(2); // added
        buf.w_varint(0); // removed
        buf.w_varint(9999); // unknown component, length-prefixed body
        buf.w_varint(1);
        buf.w_u8(0x01);
        buf.w_varint(damage_id as i32);
        buf.w_varint(1);
        buf.w_varint(5);
        let mut r = Reader::new(&buf);
        let s = read_creative_stack(&mut r, id("minecraft:iron_pickaxe"), 1).unwrap();
        assert_eq!(s.damage, 5);
        assert_eq!(s.count, 1);
        assert_eq!(r.pos, buf.len());
    }

    #[test]
    fn durability_lut_matches_item_names() {
        rine_data::init();
        for (i, info) in rine_data::get().items.items.iter().enumerate() {
            let id = i as u32;
            assert_eq!(family(id), family_slow(info.name.as_str()), "family {}", info.name);
            assert_eq!(is_armor(id), is_armor_slow(info.name.as_str()), "armor {}", info.name);
        }
    }

    #[test]
    fn unbreaking_tool_and_armor_rates_match_vanilla() {
        // Tool Unbreaking III: expected wear = 1 / (3 + 1) = 0.25
        let mut tool_wear = 0i32;
        for i in 0..4000u64 {
            tool_wear += apply_unbreaking(1, 3, false, i.wrapping_mul(17) ^ 0x1234);
        }
        let tool_rate = tool_wear as f64 / 4000.0;
        assert!((tool_rate - 0.25).abs() < 0.03, "tool Unbreaking III rate expected ~0.25, got {tool_rate}");

        // Armor Unbreaking III: expected wear = 0.6 + 0.4 / (3 + 1) = 0.70
        let mut armor_wear = 0i32;
        for i in 0..4000u64 {
            armor_wear += apply_unbreaking(1, 3, true, i.wrapping_mul(31) ^ 0xABCD);
        }
        let armor_rate = armor_wear as f64 / 4000.0;
        assert!((armor_rate - 0.70).abs() < 0.03, "armor Unbreaking III rate expected ~0.70, got {armor_rate}");

        // Level 0 leaves wear unchanged
        assert_eq!(apply_unbreaking(5, 0, false, 42), 5);
        assert_eq!(apply_unbreaking(5, 0, true, 42), 5);
    }

    #[test]
    fn max_damage_weapon_and_equippable_components() {
        rine_data::init();
        let c = crate::components::ids();

        // Custom max_damage=10 on iron_pickaxe (default 250)
        let mut patch = crate::components::ComponentPatch::default();
        patch.set_nbt(c.max_damage, Tag::Int(10));
        let pick = Stack::with_patch(id("minecraft:iron_pickaxe"), 1, 0, Some(patch));
        assert_eq!(effective_max_damage(&pick), 10);

        // Removed max_damage -> 0 (not damageable)
        let mut patch_rm = crate::components::ComponentPatch::default();
        patch_rm.remove(c.max_damage);
        let pick_rm = Stack::with_patch(id("minecraft:iron_pickaxe"), 1, 0, Some(patch_rm));
        assert_eq!(effective_max_damage(&pick_rm), 0);

        // Custom weapon.item_damage_per_attack=5 on iron_sword (default 1)
        let mut wp = crate::components::ComponentPatch::default();
        wp.set_nbt(c.weapon, Tag::compound().with("item_damage_per_attack", Tag::Int(5)));
        let sword = Stack::with_patch(id("minecraft:iron_sword"), 1, 0, Some(wp));
        assert_eq!(stack_attack_wear(&sword), 5);

        // Removed weapon -> 0
        let mut wp_rm = crate::components::ComponentPatch::default();
        wp_rm.remove(c.weapon);
        let sword_rm = Stack::with_patch(id("minecraft:iron_sword"), 1, 0, Some(wp_rm));
        assert_eq!(stack_attack_wear(&sword_rm), 0);

        // Custom equippable.damage_on_hurt=false on iron_helmet
        let mut ep = crate::components::ComponentPatch::default();
        ep.set_nbt(
            c.equippable,
            Tag::compound().with("slot", Tag::String("head".into())).with("damage_on_hurt", Tag::Byte(0)),
        );
        let helm = Stack::with_patch(id("minecraft:iron_helmet"), 1, 0, Some(ep));
        assert!(!armor_damage_on_hurt(&helm));

        // Custom equippable.damage_on_hurt=true on non-armor item (stick)
        let mut ep2 = crate::components::ComponentPatch::default();
        ep2.set_nbt(
            c.equippable,
            Tag::compound().with("slot", Tag::String("head".into())).with("damage_on_hurt", Tag::Byte(1)),
        );
        let hat = Stack::with_patch(id("minecraft:stick"), 1, 0, Some(ep2));
        assert!(armor_damage_on_hurt(&hat));

        // Creative stack clamps damage against custom minecraft:max_damage=10
        let damage_id = out::damage_component_id();
        let mut buf = BytesMut::new();
        buf.w_varint(2); // added: max_damage=10, damage=50
        buf.w_varint(0); // removed
        buf.w_varint(c.max_damage as i32);
        buf.w_varint(1);
        buf.w_varint(10);
        buf.w_varint(damage_id as i32);
        buf.w_varint(1);
        buf.w_varint(50);
        let mut r = Reader::new(&buf);
        let s = read_creative_stack(&mut r, id("minecraft:iron_pickaxe"), 1).unwrap();
        assert_eq!(s.damage, 9, "damage 50 must clamp to custom max_damage - 1 = 9");

        // Custom minecraft:tool damage_per_block and can_destroy_blocks_in_creative
        let mut tp = crate::components::ComponentPatch::default();
        tp.set_nbt(
            c.tool,
            Tag::compound()
                .with("rules", Tag::List(Vec::new()))
                .with("damage_per_block", Tag::Int(4))
                .with("can_destroy_blocks_in_creative", Tag::Byte(0)),
        );
        let custom_tool = Stack::with_patch(id("minecraft:stick"), 1, 0, Some(tp));
        assert_eq!(stack_mine_wear(&custom_tool, "minecraft:stone", 1.5), 4);
        assert_eq!(stack_mine_wear(&custom_tool, "minecraft:short_grass", 0.0), 0);
        assert!(!can_destroy_block_in_creative(&custom_tool));
        assert!(!can_destroy_block_in_creative(&Stack::new(id("minecraft:iron_sword"), 1)));
        assert!(!can_destroy_block_in_creative(&Stack::new(id("minecraft:debug_stick"), 1)));
        assert!(can_destroy_block_in_creative(&Stack::new(id("minecraft:iron_pickaxe"), 1)));

        // Custom break_sound
        let mut bp = crate::components::ComponentPatch::default();
        bp.set_nbt(c.break_sound, Tag::String("minecraft:entity.wolf.howl".into()));
        let noisy = Stack::with_patch(id("minecraft:iron_pickaxe"), 1, 0, Some(bp));
        assert_eq!(custom_break_sound(&noisy).as_deref(), Some("minecraft:entity.wolf.howl"));
    }
}
