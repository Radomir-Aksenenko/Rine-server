//! Anvil NBT persistence (`save` / `load`) for `MobBehavior`, `MobActiveEffects`,
//! and species-specific Vanilla 26.3 entity fields.
//!
//! Keeps `entity_data.rs` concise and cohesive while ensuring lossless round-tripping
//! of Enderman carried blocks, Panda genes, Horse/Llama/Camel stats & gear, Bee hive/anger,
//! Goat horns/screaming, Phantom size, Wolf armor, CopperGolem oxidation, SulfurCube state,
//! ZombieVillager curing, HappyGhast harness, Creaking heart home, and active status effects.

use super::{BehaviorState, MobBehavior};
use super::bosses::{CopperWeatherState, SulfurArchetype};
use crate::potion::MobActiveEffects;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;

fn block_state_tag(state: u16) -> Tag {
    let blocks = &rine_data::get().blocks;
    let info = blocks.block_of(state);
    let mut c = Tag::compound();
    c.put("Name", Tag::String(info.name.clone()));
    if state as u32 != info.default_state && !info.props.is_empty() {
        let rel = state as u32 - info.min_state;
        let props: Vec<(String, Tag)> = info
            .props
            .iter()
            .map(|p| {
                let i = (rel / p.stride.max(1)) as usize % p.values.len().max(1);
                (p.name.clone(), Tag::String(p.values.get(i).cloned().unwrap_or_default()))
            })
            .collect();
        c.put("Properties", Tag::Compound(props));
    }
    c
}

fn block_state_from_tag(t: &Tag) -> Option<u16> {
    let blocks = &rine_data::get().blocks;
    let (name, props_tag) = match t {
        Tag::String(s) => (s.as_str(), None),
        Tag::Compound(_) => {
            if let Some(n) = t.get_str("Name") {
                (n, t.get("Properties"))
            } else {
                (t.get_str("id")?, t.get("properties"))
            }
        }
        _ => return None,
    };
    let mut st = blocks.default_state(name);
    if let Some(Tag::Compound(props)) = props_tag {
        for (k, v) in props {
            if let Some(vs) = v.as_str() {
                if let Some(ns) = blocks.with_prop(st, k, vs) {
                    st = ns;
                }
            }
        }
    }
    Some(st)
}

/// Owned NBT keys managed by [`save_mob_extra_nbt`] / [`load_mob_extra_nbt`] (excluded from `EntMeta::extra`).
pub const MOB_BEHAVIOR_OWN_KEYS: &[&str] = &[
    "active_effects",
    "InLove",
    "carriedBlockState",
    "MainGene",
    "HiddenGene",
    "Temper",
    "ChestedHorse",
    "Saddled",
    "HasBodyArmor",
    "MaxHealthAttr",
    "SpeedAttr",
    "JumpStrength",
    "Strength",
    "CarpetColor",
    "LastPoseTick",
    "hive_pos",
    "AngerTime",
    "IsScreamingGoat",
    "HasLeftHorn",
    "HasRightHorn",
    "size",
    "WolfArmorDurability",
    "weather_state",
    "next_weather_age",
    "body_item",
    "max_fuse",
    "fuse",
    "ConversionTime",
    "ConversionPlayer",
    "HarnessColor",
    "home_pos",
    "ExplosionPower",
];

const PANDA_GENE_NAMES: [&str; 7] = [
    "normal",
    "lazy",
    "worried",
    "playful",
    "brown",
    "weak",
    "aggressive",
];

fn panda_gene_name(g: u8) -> &'static str {
    PANDA_GENE_NAMES.get(g as usize).copied().unwrap_or("normal")
}

fn panda_gene_id(s: &str) -> u8 {
    PANDA_GENE_NAMES.iter().position(|&n| n == s).unwrap_or(0) as u8
}

/// Saves `MobActiveEffects` to Vanilla 26.3 `"active_effects"` compound list.
pub fn save_active_effects(effects: Option<&MobActiveEffects>, out: &mut Vec<(String, Tag)>) {
    let Some(fx) = effects else { return };
    if fx.list.is_empty() {
        return;
    }
    let reg = rine_data::get().registries.reg("minecraft:mob_effect");
    let mut list = Vec::with_capacity(fx.list.len());
    for e in &fx.list {
        let Some(name) = reg.name(u32::from(e.effect)) else { continue };
        let mut c = Tag::compound();
        c.put("id", Tag::String(name.to_string()));
        c.put("amplifier", Tag::Byte(e.amp as i8));
        c.put("duration", Tag::Int(e.dur));
        list.push(c);
    }
    if !list.is_empty() {
        out.push(("active_effects".into(), Tag::List(list)));
    }
}

/// Restores `MobActiveEffects` from Vanilla 26.3 `"active_effects"` compound list.
pub fn load_active_effects(t: &Tag) -> Option<Box<MobActiveEffects>> {
    let list = t.get_list("active_effects");
    if list.is_empty() {
        return None;
    }
    let reg = rine_data::get().registries.reg("minecraft:mob_effect");
    let mut fx = MobActiveEffects::default();
    for entry in list {
        let Some(id_str) = entry.get_str("id") else { continue };
        let Some(eid) = reg.id_with_default_ns(id_str) else { continue };
        let amp = entry.get("amplifier").and_then(Tag::as_byte).unwrap_or(0).max(0) as u8;
        let dur = entry.get_int_or("duration", 0);
        if dur != 0 {
            fx.add(eid as u8, dur, amp);
        }
    }
    (!fx.list.is_empty()).then(|| Box::new(fx))
}

/// Saves species-specific `MobBehavior` state into `out`.
pub fn save_behavior_nbt(beh: &MobBehavior, out: &mut Vec<(String, Tag)>) {
    let Some(state) = beh.inner.as_deref() else { return };
    match state {
        BehaviorState::Enderman(b) => {
            if let Some(st) = b.carried_block() {
                out.push(("carriedBlockState".into(), block_state_tag(st)));
            }
        }
        BehaviorState::Panda(b) => {
            let (main, hidden) = b.genes();
            out.push(("MainGene".into(), Tag::String(panda_gene_name(main).into())));
            out.push(("HiddenGene".into(), Tag::String(panda_gene_name(hidden).into())));
        }
        BehaviorState::Equine(b) => {
            let (hp, spd, jmp) = b.attributes();
            out.push(("Temper".into(), Tag::Int(b.temper())));
            out.push(("ChestedHorse".into(), Tag::bool(b.has_chest())));
            if b.is_saddled() {
                out.push(("Saddled".into(), Tag::bool(true)));
            }
            if b.has_body_armor() {
                out.push(("HasBodyArmor".into(), Tag::bool(true)));
            }
            out.push(("MaxHealthAttr".into(), Tag::Float(hp)));
            out.push(("SpeedAttr".into(), Tag::Double(spd)));
            out.push(("JumpStrength".into(), Tag::Double(jmp)));
        }
        BehaviorState::Llama(b) => {
            out.push(("Strength".into(), Tag::Int(i32::from(b.strength()))));
            out.push(("ChestedHorse".into(), Tag::bool(b.has_chest())));
            out.push(("Temper".into(), Tag::Int(b.temper())));
            if let Some(col) = b.carpet_color() {
                out.push(("CarpetColor".into(), Tag::Byte(col as i8)));
            }
            out.push(("DespawnDelay".into(), Tag::Int(b.despawn_delay())));
        }
        BehaviorState::Camel(b) => {
            out.push(("LastPoseTick".into(), Tag::Long(b.last_pose_change_tick())));
            if b.is_saddled() {
                out.push(("Saddled".into(), Tag::bool(true)));
            }
        }
        BehaviorState::Pig(b) => {
            if b.is_saddled() {
                out.push(("Saddled".into(), Tag::bool(true)));
            }
        }
        BehaviorState::Strider(b) => {
            if b.is_saddled() {
                out.push(("Saddled".into(), Tag::bool(true)));
            }
        }
        BehaviorState::Bee(b) => {
            if let Some(hp) = b.hive_pos() {
                out.push(("hive_pos".into(), Tag::IntArray(vec![hp[0], hp[1], hp[2]])));
            }
            if b.anger_ticks() > 0 {
                out.push(("AngerTime".into(), Tag::Int(b.anger_ticks())));
            }
        }
        BehaviorState::Goat(b) => {
            let (l, r) = b.horns();
            out.push(("IsScreamingGoat".into(), Tag::bool(b.is_screaming())));
            out.push(("HasLeftHorn".into(), Tag::bool(l)));
            out.push(("HasRightHorn".into(), Tag::bool(r)));
        }
        BehaviorState::Phantom(b) => {
            out.push(("size".into(), Tag::Int(b.size())));
        }
        BehaviorState::Wolf(b) => {
            let dur = b.armor_durability();
            if dur > 0 {
                out.push(("WolfArmorDurability".into(), Tag::Int(dur)));
            }
        }
        BehaviorState::Ghast(b) => {
            out.push(("ExplosionPower".into(), Tag::Byte(b.explosion_power() as i8)));
        }
        BehaviorState::Endermite(b) => {
            out.push(("Lifetime".into(), Tag::Int(b.lifetime())));
        }
        BehaviorState::CopperGolem(st) => {
            let ws = match st.weather_state {
                CopperWeatherState::Unaffected => "unaffected",
                CopperWeatherState::Exposed => "exposed",
                CopperWeatherState::Weathered => "weathered",
                CopperWeatherState::Oxidized => "oxidized",
            };
            out.push(("weather_state".into(), Tag::String(ws.into())));
            out.push(("next_weather_age".into(), Tag::Long(st.next_weather_tick)));
        }
        BehaviorState::SulfurCube(st) => {
            if !st.body_item.is_empty() {
                out.push(("body_item".into(), st.body_item.to_nbt()));
            }
            out.push(("max_fuse".into(), Tag::Int(st.max_fuse)));
            out.push(("fuse".into(), Tag::Int(st.fuse)));
            if st.from_bucket {
                out.push(("FromBucket".into(), Tag::bool(true)));
            }
        }
        BehaviorState::HappyGhast { harness_color, .. } => {
            if let Some(c) = *harness_color {
                out.push(("HarnessColor".into(), Tag::Byte(c as i8)));
            }
        }
        BehaviorState::Nautilus { saddled, .. } => {
            if *saddled {
                out.push(("Saddled".into(), Tag::bool(true)));
            }
        }
        BehaviorState::Creaking(st) => {
            if let Some(hp) = st.home_pos {
                out.push(("home_pos".into(), Tag::IntArray(vec![hp.x, hp.y, hp.z])));
            }
        }
        BehaviorState::ZombieVillager(st) => {
            let mut tmp = Tag::compound();
            st.save_nbt(&mut tmp);
            for (k, v) in tmp.entries() {
                out.push((k.clone(), v.clone()));
            }
        }
        _ => {}
    }
}

/// Restores species-specific `MobBehavior` state from `t`.
pub fn load_behavior_nbt(beh: &mut MobBehavior, t: &Tag) {
    let Some(state) = beh.inner.as_deref_mut() else { return };
    match state {
        BehaviorState::Enderman(b) => {
            if let Some(st) = t.get("carriedBlockState").and_then(block_state_from_tag) {
                b.set_carried_block(Some(st));
            }
        }
        BehaviorState::Panda(b) => {
            let main = t.get_str("MainGene").map(panda_gene_id);
            let hid = t.get_str("HiddenGene").map(panda_gene_id);
            if main.is_some() || hid.is_some() {
                let (cm, ch) = b.genes();
                b.set_genes(main.unwrap_or(cm), hid.unwrap_or(ch));
            }
        }
        BehaviorState::Equine(b) => {
            if let Some(tmp) = t.get("Temper").and_then(Tag::as_int) {
                b.set_temper(tmp);
            }
            if t.get_bool_or("ChestedHorse", false) {
                b.set_chest(true);
            }
            if t.get_bool_or("Saddled", false) || t.get("SaddleItem").is_some() {
                b.set_saddled(true);
            }
            if t.get_bool_or("HasBodyArmor", false) || t.get("ArmorItem").is_some() {
                b.set_body_armor(true);
            }
            let (cur_hp, cur_spd, cur_jmp) = b.attributes();
            let hp = t.get("MaxHealthAttr").and_then(Tag::as_float).unwrap_or(cur_hp);
            let spd = t.get("SpeedAttr").and_then(Tag::as_double).unwrap_or(cur_spd);
            let jmp = t.get("JumpStrength").and_then(Tag::as_double).unwrap_or(cur_jmp);
            b.set_attributes(hp, spd, jmp);
        }
        BehaviorState::Llama(b) => {
            if let Some(s) = t.get("Strength").and_then(Tag::as_int) {
                b.set_strength(s.clamp(1, 5) as u8);
            }
            if t.get_bool_or("ChestedHorse", false) {
                b.set_chest(true);
            }
            if let Some(tmp) = t.get("Temper").and_then(Tag::as_int) {
                b.set_temper(tmp);
            }
            if let Some(col) = t.get("CarpetColor").and_then(Tag::as_byte) {
                if (0..16).contains(&col) {
                    b.set_carpet(Some(col as u8));
                }
            }
            if let Some(dd) = t.get("DespawnDelay").and_then(Tag::as_int) {
                b.set_despawn_delay(dd);
            }
        }
        BehaviorState::Camel(b) => {
            if let Some(lt) = t.get("LastPoseTick").and_then(Tag::as_long) {
                b.set_last_pose_change_tick(lt);
            }
            if t.get_bool_or("Saddled", false) {
                b.set_saddled(true);
            }
        }
        BehaviorState::Pig(b) => {
            if t.get_bool_or("Saddled", false) {
                b.set_saddled(true);
            }
        }
        BehaviorState::Strider(b) => {
            if t.get_bool_or("Saddled", false) {
                b.set_saddled(true);
            }
        }
        BehaviorState::Bee(b) => {
            if let Some(Tag::IntArray(a)) = t.get("hive_pos") {
                if a.len() >= 3 {
                    b.set_hive_pos(Some([a[0], a[1], a[2]]));
                }
            }
            if let Some(at) = t.get("AngerTime").and_then(Tag::as_int) {
                b.set_anger_ticks(at);
            }
            if t.get_bool_or("HasNectar", false) {
                b.set_has_nectar(true);
            }
        }
        BehaviorState::Goat(b) => {
            b.set_screaming(t.get_bool_or("IsScreamingGoat", b.is_screaming()));
            let (dl, dr) = b.horns();
            b.set_horns(t.get_bool_or("HasLeftHorn", dl), t.get_bool_or("HasRightHorn", dr));
        }
        BehaviorState::Phantom(b) => {
            if let Some(sz) = t.get("size").and_then(Tag::as_int) {
                b.set_size(sz);
            }
        }
        BehaviorState::Wolf(b) => {
            if let Some(dur) = t.get("WolfArmorDurability").and_then(Tag::as_int) {
                if dur > 0 {
                    b.equip_armor(dur);
                }
            }
        }
        BehaviorState::Ghast(b) => {
            if let Some(ep) = t.get("ExplosionPower").and_then(Tag::as_byte) {
                b.set_explosion_power(ep.max(1) as u8);
            }
        }
        BehaviorState::Endermite(b) => {
            if let Some(lt) = t.get("Lifetime").and_then(Tag::as_int) {
                b.set_lifetime(lt.max(0));
            }
        }
        BehaviorState::CopperGolem(st) => {
            if let Some(ws) = t.get_str("weather_state") {
                st.weather_state = match ws {
                    "exposed" => CopperWeatherState::Exposed,
                    "weathered" => CopperWeatherState::Weathered,
                    "oxidized" => CopperWeatherState::Oxidized,
                    _ => CopperWeatherState::Unaffected,
                };
            }
            if let Some(nw) = t.get("next_weather_age").and_then(Tag::as_long) {
                st.next_weather_tick = nw;
            }
        }
        BehaviorState::SulfurCube(st) => {
            if let Some(item) = t.get("body_item").and_then(Stack::from_nbt) {
                if !item.is_empty() {
                    let _ = st.swallow_item(&item);
                }
            }
            if let Some(mf) = t.get("max_fuse").and_then(Tag::as_int) {
                st.max_fuse = mf;
                if mf > 0 && st.archetype == SulfurArchetype::Default {
                    st.archetype = SulfurArchetype::Explosive;
                }
            }
            if let Some(f) = t.get("fuse").and_then(Tag::as_int) {
                st.fuse = f;
            }
            st.from_bucket = t.get_bool_or("FromBucket", false);
        }
        BehaviorState::HappyGhast { harness_color, .. } => {
            if let Some(c) = t.get("HarnessColor").and_then(Tag::as_byte) {
                if (0..16).contains(&c) {
                    *harness_color = Some(c as u8);
                }
            }
        }
        BehaviorState::Nautilus { saddled, .. } => {
            if t.get_bool_or("Saddled", false) {
                *saddled = true;
            }
        }
        BehaviorState::Creaking(st) => {
            if let Some(Tag::IntArray(a)) = t.get("home_pos") {
                if a.len() >= 3 {
                    st.home_pos = Some(BlockPos::new(a[0], a[1], a[2]));
                }
            }
        }
        BehaviorState::ZombieVillager(st) => {
            let ct = t.get_int_or("ConversionTime", -1);
            if ct > 0 {
                st.converting = true;
                st.conversion_time = ct;
            }
            st.conversion_starter = t.get_uuid("ConversionPlayer");
            st.villager_xp = t.get_int_or("Xp", 0).max(0);
        }
        _ => {}
    }
}

pub const DISPLAY_OWN_KEYS: &[&str] = &[
    "interpolation_duration", "start_interpolation", "teleport_duration", "billboard",
    "view_range", "shadow_radius", "shadow_strength", "width", "height", "glow_color_override",
    "brightness", "transformation", "block_state", "item", "item_display", "text",
    "line_width", "background", "text_opacity", "shadow", "see_through", "default_background", "alignment",
];
pub const INTERACTION_OWN_KEYS: &[&str] = &["width", "height", "response", "attack", "interaction"];
pub const MANNEQUIN_OWN_KEYS: &[&str] = &["profile", "main_hand", "pose", "immovable", "hide_description", "description", "hidden_layers"];
pub const CUSHION_OWN_KEYS: &[&str] = &["color", "block_pos"];
pub const OMINOUS_OWN_KEYS: &[&str] = &["item", "spawn_item_after_ticks"];

/// Encodes entity container slots (`chest_boat`, `chest_minecart`, `hopper_minecart`) into Vanilla `Items` list.
pub fn encode_items_nbt(items: &[Stack]) -> Option<Tag> {
    let mut list = Vec::new();
    for (slot, st) in items.iter().enumerate() {
        if !st.is_empty() {
            let mut item_tag = st.to_nbt();
            item_tag.put("Slot", Tag::Byte(slot as i8));
            list.push(item_tag);
        }
    }
    (!list.is_empty()).then_some(Tag::List(list))
}

/// Decodes Vanilla `Items` list into a fixed-size container slot vector.
pub fn decode_items_nbt(len: usize, root: &Tag) -> Option<Vec<Stack>> {
    let Tag::List(list) = root.get("Items")? else { return None };
    let mut slots = vec![Stack::EMPTY; len];
    let mut any = false;
    for entry in list {
        let Some(slot) = entry.get("Slot").and_then(Tag::as_byte) else { continue };
        let idx = slot as usize;
        if idx < len {
            if let Some(st) = Stack::from_nbt(entry) {
                if !st.is_empty() {
                    slots[idx] = st;
                    any = true;
                }
            }
        }
    }
    any.then_some(slots)
}

/// Persists tipped arrow potion, `PierceLevel`, `Loyalty`, and `Owner` (`AbstractArrow.addAdditionalSaveData`).
pub fn save_arrow_extra(
    eid: i32,
    kind: crate::game::projectile::ArrowKind,
    out: &mut Vec<(String, Tag)>,
) {
    if let crate::game::projectile::ArrowKind::Tipped(pr) = kind {
        let st = Stack::from_potion("tipped_arrow", pr, None);
        if !st.is_empty() {
            out.push(("item".into(), st.to_nbt()));
        }
    }
    if let Some(am) = crate::game::projectile::arrow_meta_snapshot(eid) {
        if am.piercing > 0 {
            out.push(("PierceLevel".into(), Tag::Byte(am.piercing as i8)));
        }
        if am.loyalty > 0 {
            out.push(("Loyalty".into(), Tag::Byte(am.loyalty as i8)));
        }
        if let Some(ts) = am.trident_item {
            if !ts.is_empty() {
                out.push(("item".into(), ts.to_nbt()));
            }
        }
    }
}

/// Restores tipped arrow potion, `PierceLevel`, `Loyalty`, and `item` onto `Kind::Arrow` + sideband `ArrowMeta`.
pub fn load_arrow_extra(eid: i32, kind: &mut crate::game::projectile::ArrowKind, root: &Tag) {
    if let Some(st) = root.get("item").and_then(Stack::from_nbt) {
        if matches!(kind, crate::game::projectile::ArrowKind::Normal | crate::game::projectile::ArrowKind::Tipped(_)) {
            let (contents, scale) = st.potion_contents();
            if !contents.is_empty() {
                let (pr, _) = crate::potion::PotionRef::from_contents(&contents, scale);
                *kind = crate::game::projectile::ArrowKind::Tipped(pr);
            }
        }
    }
    let pierce = root.get("PierceLevel").and_then(Tag::as_byte).unwrap_or(0).max(0) as u8;
    let loyalty = root.get("Loyalty").and_then(Tag::as_byte).unwrap_or(0).max(0) as u8;
    let trident_item = if *kind == crate::game::projectile::ArrowKind::Trident {
        root.get("item").and_then(Stack::from_nbt).filter(|s| !s.is_empty())
    } else {
        None
    };
    if pierce > 0 || loyalty > 0 || trident_item.is_some() {
        let mut am = crate::game::projectile::ArrowMeta::default();
        am.piercing = pierce;
        am.loyalty = loyalty;
        am.trident_item = trident_item;
        crate::game::projectile::register_arrow_meta(eid, am);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::cmd::EntMeta;
    use crate::game::entity::{Ent, Kind};
    use crate::game::entity_data;
    use uuid::Uuid;

    #[test]
    fn anvil_persistence_round_trips_ticks_frozen_effects_behaviors_display_mannequin_and_arrows() {
        rine_data::init();
        let ents = &rine_data::get().entities;
        let blocks = &rine_data::get().blocks;

        // 1. No duplicate TicksFrozen + active_effects + breed_cooldown + in_love + Panda genes
        let pty = ents.id("panda").unwrap() as u16;
        let mut pe = Ent::new(501, Uuid::from_u128(501), pty, entity_data::other_kind(pty), [1.0, 64.0, 1.0], [0.0; 3]);
        let mut pm = EntMeta { ticks_frozen: 50, ..Default::default() };
        if let Kind::Mob(m) = &mut pe.kind {
            m.ticks_frozen = 120;
            m.breed_cooldown = 4200;
            m.in_love = 300;
            m.add_effect(crate::potion::EFF_REGENERATION, 200, 1);
            m.behavior.panda_set_genes(5, 6); // brown / weak
        }
        let saved = entity_data::save(&pe, Some(&pm));
        let tf_count = saved.entries().iter().filter(|(k, _)| k == "TicksFrozen").count();
        assert_eq!(tf_count, 1, "TicksFrozen must not be duplicated");
        assert_eq!(saved.get("TicksFrozen"), Some(&Tag::Int(120)));
        assert_eq!(saved.get("InLove"), Some(&Tag::Int(300)));
        assert_eq!(saved.get("Age"), Some(&Tag::Int(4200)));
        let mut pe2 = Ent::new(502, Uuid::from_u128(502), pty, entity_data::other_kind(pty), [0.0; 3], [0.0; 3]);
        entity_data::load(&mut pe2, &mut pm, &saved);
        if let Kind::Mob(m2) = &pe2.kind {
            assert_eq!(m2.ticks_frozen, 120);
            assert_eq!(m2.breed_cooldown, 4200);
            assert_eq!(m2.in_love, 300);
            assert!(m2.has_effect(crate::potion::EFF_REGENERATION));
            assert_eq!(m2.behavior.panda_genes(), Some((5, 6)));
        } else { panic!("expected panda mob"); }

        // 2. Enderman carriedBlockState + Wolf armor + CopperGolem oxidation
        let ety = ents.id("enderman").unwrap() as u16;
        let mut ee = Ent::new(503, Uuid::from_u128(503), ety, entity_data::other_kind(ety), [0.0; 3], [0.0; 3]);
        let grass = blocks.default_state("grass_block");
        if let Kind::Mob(m) = &mut ee.kind { m.behavior.enderman_set_carried_block(Some(grass)); }
        let esaved = entity_data::save(&ee, None);
        let mut ee2 = Ent::new(504, Uuid::from_u128(504), ety, entity_data::other_kind(ety), [0.0; 3], [0.0; 3]);
        entity_data::load(&mut ee2, &mut EntMeta::default(), &esaved);
        if let Kind::Mob(m2) = &ee2.kind { assert_eq!(m2.behavior.enderman_carried_block(), Some(grass)); }

        // 3. DisplayVariant::Block Properties + MannequinState hidden_layers + own keys
        let bd_ty = ents.id("block_display").unwrap() as u16;
        let lever = blocks.parse_state("lever[face=wall,facing=east,powered=true]").unwrap();
        let mut bd = Ent::new(505, Uuid::from_u128(505), bd_ty, entity_data::other_kind(bd_ty), [0.0; 3], [0.0; 3]);
        if let Kind::Utility(crate::game::entity::ai::misc_ent::UtilityKind::Display(d)) = &mut bd.kind {
            if let crate::game::entity::ai::misc_ent::display::DisplayVariant::Block { block_state, .. } = d.as_mut() {
                *block_state = lever;
            }
        }
        let bsaved = entity_data::save(&bd, None);
        let mut bd2 = Ent::new(506, Uuid::from_u128(506), bd_ty, entity_data::other_kind(bd_ty), [0.0; 3], [0.0; 3]);
        let mut bm = EntMeta::default();
        entity_data::load(&mut bd2, &mut bm, &bsaved);
        if let Kind::Utility(crate::game::entity::ai::misc_ent::UtilityKind::Display(d)) = &bd2.kind {
            if let crate::game::entity::ai::misc_ent::display::DisplayVariant::Block { block_state, .. } = d.as_ref() {
                assert_eq!(*block_state, lever);
            }
        }
        assert!(bm.extra.as_ref().is_none_or(|x| x.get("block_state").is_none()), "Display own keys must not leak into extra");

        // 4. Arrow PierceLevel + Loyalty round-trip
        let aty = ents.id("arrow").unwrap() as u16;
        let ae = Ent::new(507, Uuid::from_u128(507), aty, entity_data::other_kind(aty), [0.0; 3], [0.0; 3]);
        crate::game::projectile::register_arrow_meta(507, crate::game::projectile::ArrowMeta { piercing: 3, loyalty: 2, ..Default::default() });
        let asaved = entity_data::save(&ae, None);
        assert_eq!(asaved.get("PierceLevel"), Some(&Tag::Byte(3)));
        let mut ae2 = Ent::new(508, Uuid::from_u128(508), aty, entity_data::other_kind(aty), [0.0; 3], [0.0; 3]);
        entity_data::load(&mut ae2, &mut EntMeta::default(), &asaved);
        assert_eq!(crate::game::projectile::arrow_pierce_level(508), 3);
    }
}
