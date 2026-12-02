//! Vanilla 26.3 mob variant component runtime propagation (`Entity.applyImplicitComponents`,
//! `SpawnEggItem`, `MobBucketItem`, `Bucketable.saveDefaultDataToBucketTag`).
//!
//! Covers all 17 mob variant component groups (including all 5 `sound_variant` components),
//! collar/color components (`wolf/collar`, `cat/collar`, `sheep/color`, `shulker/color`,
//! `tropical_fish/base_color`, `tropical_fish/pattern_color`), and `minecraft:bucket_entity_data`.

use super::{ids, ComponentPatch, DYE_COLORS};
use rine_protocol::nbt::Tag;

// Enum-backed variant lookup tables matching Vanilla 26.3 `ByIdMap` + `StringRepresentable`.
const AXOLOTL_VARIANTS: &[(i32, &str)] = &[(0, "lucy"), (1, "wild"), (2, "gold"), (3, "cyan"), (4, "blue")];
const FOX_VARIANTS: &[(i32, &str)] = &[(0, "red"), (1, "snow")];
const HORSE_VARIANTS: &[(i32, &str)] = &[
    (0, "white"),
    (1, "creamy"),
    (2, "chestnut"),
    (3, "brown"),
    (4, "black"),
    (5, "gray"),
    (6, "dark_brown"),
];
const LLAMA_VARIANTS: &[(i32, &str)] = &[(0, "creamy"), (1, "white"), (2, "brown"), (3, "gray")];
const MOOSHROOM_VARIANTS: &[(i32, &str)] = &[(0, "red"), (1, "brown")];
const PARROT_VARIANTS: &[(i32, &str)] = &[(0, "red_blue"), (1, "blue"), (2, "green"), (3, "yellow_blue"), (4, "gray")];
const RABBIT_VARIANTS: &[(i32, &str)] = &[
    (0, "brown"),
    (1, "white"),
    (2, "black"),
    (3, "white_splotched"),
    (4, "gold"),
    (5, "salt"),
    (99, "evil"),
];
const SALMON_SIZES: &[(i32, &str)] = &[(0, "small"), (1, "medium"), (2, "large")];
/// `TropicalFish.Pattern`: `packedId = base.id | (index << 8)` (`SMALL = 0`, `LARGE = 1`).
const TROPICAL_FISH_PATTERNS: &[(i32, &str)] = &[
    (0, "kob"),
    (256, "sunstreak"),
    (512, "snooper"),
    (768, "dasher"),
    (1024, "brinely"),
    (1280, "spotty"),
    (1, "flopper"),
    (257, "stripey"),
    (513, "glitter"),
    (769, "blockfish"),
    (1025, "betty"),
    (1281, "clayfish"),
];

#[inline]
fn short_id(s: &str) -> &str {
    s.strip_prefix("minecraft:").unwrap_or(s)
}

#[inline]
fn ensure_ns(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("minecraft:{s}")
    }
}

#[inline]
fn enum_id_from_tag(tag: &Tag, table: &[(i32, &str)]) -> Option<i32> {
    match tag {
        Tag::String(s) => {
            let short = short_id(s);
            table.iter().find(|(_, n)| *n == short).map(|(id, _)| *id)
        }
        _ => tag.as_int().filter(|id| table.iter().any(|(tid, _)| tid == id)),
    }
}

#[inline]
fn enum_name_by_id(id: i32, table: &[(i32, &'static str)]) -> &'static str {
    table.iter().find(|(tid, _)| *tid == id).map_or(table[0].1, |(_, n)| *n)
}

#[inline]
fn dye_id_from_tag(tag: &Tag) -> Option<u8> {
    match tag {
        Tag::String(s) => {
            let short = short_id(s);
            DYE_COLORS.iter().position(|&c| c == short).map(|i| i as u8)
        }
        _ => tag.as_int().and_then(|v| (0..16).contains(&v).then_some(v as u8)),
    }
}

#[inline]
fn dye_name_by_id(id: u8) -> &'static str {
    DYE_COLORS.get(id as usize).copied().unwrap_or("white")
}

#[inline]
fn registry_id_from_tag(reg_name: &str, tag: &Tag) -> Option<i32> {
    let reg = rine_data::get().registries.find(reg_name)?;
    match tag {
        Tag::String(s) => reg.id_with_default_ns(s).map(|id| id as i32),
        _ => tag
            .as_int()
            .filter(|&v| v >= 0 && (v as usize) < reg.entries.len()),
    }
}

#[inline]
fn registry_name_by_id(reg_name: &str, id: i32) -> Option<String> {
    let reg = rine_data::get().registries.find(reg_name)?;
    let uid = u32::try_from(id).ok()?;
    reg.name(uid).map(str::to_string)
}

#[inline]
fn put_nbt(root: &mut Tag, key: &str, val: Tag) {
    if let Tag::Compound(entries) = root {
        if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == key) {
            *existing = val;
        } else {
            entries.push((key.to_string(), val));
        }
    }
}

/// Applies all vanilla 26.3 mob variant, collar, color, and `bucket_entity_data` components
/// from `patch` onto entity NBT `load_tag` (mirrors `Entity.applyImplicitComponents` +
/// `MobBucketItem.spawn` + `SpawnEggItem`). Returns `true` if any key was written.
pub fn apply_mob_components_to_nbt(entity_name: &str, patch: Option<&ComponentPatch>, load_tag: &mut Tag) -> bool {
    let Some(patch) = patch else {
        return false;
    };
    let c = ids();
    let short = short_id(entity_name);
    let mut changed = false;

    // 1. `minecraft:bucket_entity_data` (`Bucketable.loadDefaultDataFromBucketTag` + mob-specific keys)
    if let Some(Tag::Compound(fields)) = patch.get_nbt(c.bucket_entity_data) {
        for (k, v) in fields {
            if matches!(
                k.as_str(),
                "NoAI"
                    | "Silent"
                    | "NoGravity"
                    | "Glowing"
                    | "Invulnerable"
                    | "PersistenceRequired"
                    | "Health"
                    | "Age"
                    | "BucketVariantTag"
            ) {
                if k == "BucketVariantTag" && short == "tropical_fish" {
                    put_nbt(load_tag, "Variant", v.clone());
                } else {
                    put_nbt(load_tag, k, v.clone());
                }
                changed = true;
            }
        }
    }

    // 2. Mob-specific variant & sound_variant components
    match short {
        "axolotl" => {
            if let Some(id) = patch.get_nbt(c.axolotl_variant).and_then(|t| enum_id_from_tag(t, AXOLOTL_VARIANTS)) {
                put_nbt(load_tag, "Variant", Tag::Int(id));
                changed = true;
            }
        }
        "cat" => {
            if let Some(s) = patch.get_nbt(c.cat_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
            if let Some(s) = patch.get_nbt(c.cat_sound_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "sound_variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
            if let Some(col) = patch.get_nbt(c.cat_collar).and_then(dye_id_from_tag) {
                put_nbt(load_tag, "CollarColor", Tag::Byte(col as i8));
                changed = true;
            }
        }
        "chicken" => {
            if let Some(s) = patch.get_nbt(c.chicken_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
            if let Some(s) = patch.get_nbt(c.chicken_sound_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "sound_variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
        }
        "cow" => {
            if let Some(s) = patch.get_nbt(c.cow_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
            if let Some(s) = patch.get_nbt(c.cow_sound_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "sound_variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
        }
        "fox" => {
            if let Some(id) = patch.get_nbt(c.fox_variant).and_then(|t| enum_id_from_tag(t, FOX_VARIANTS)) {
                put_nbt(load_tag, "Type", Tag::String(enum_name_by_id(id, FOX_VARIANTS).to_string()));
                changed = true;
            }
        }
        "frog" => {
            if let Some(s) = patch.get_nbt(c.frog_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
        }
        "horse" => {
            if let Some(color_id) = patch.get_nbt(c.horse_variant).and_then(|t| enum_id_from_tag(t, HORSE_VARIANTS)) {
                let existing = load_tag.get_int_or("Variant", 0);
                let packed = (existing & 0xFF00) | (color_id & 0xFF);
                put_nbt(load_tag, "Variant", Tag::Int(packed));
                changed = true;
            }
        }
        "llama" | "trader_llama" => {
            if let Some(id) = patch.get_nbt(c.llama_variant).and_then(|t| enum_id_from_tag(t, LLAMA_VARIANTS)) {
                put_nbt(load_tag, "Variant", Tag::Int(id));
                changed = true;
            }
        }
        "mooshroom" => {
            if let Some(id) = patch.get_nbt(c.mooshroom_variant).and_then(|t| enum_id_from_tag(t, MOOSHROOM_VARIANTS)) {
                put_nbt(load_tag, "Type", Tag::String(enum_name_by_id(id, MOOSHROOM_VARIANTS).to_string()));
                changed = true;
            }
        }
        "parrot" => {
            if let Some(id) = patch.get_nbt(c.parrot_variant).and_then(|t| enum_id_from_tag(t, PARROT_VARIANTS)) {
                put_nbt(load_tag, "Variant", Tag::Int(id));
                changed = true;
            }
        }
        "pig" => {
            if let Some(s) = patch.get_nbt(c.pig_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
            if let Some(s) = patch.get_nbt(c.pig_sound_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "sound_variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
        }
        "rabbit" => {
            if let Some(id) = patch.get_nbt(c.rabbit_variant).and_then(|t| enum_id_from_tag(t, RABBIT_VARIANTS)) {
                put_nbt(load_tag, "RabbitType", Tag::Int(id));
                changed = true;
            }
        }
        "salmon" => {
            if let Some(id) = patch.get_nbt(c.salmon_size).and_then(|t| enum_id_from_tag(t, SALMON_SIZES)) {
                put_nbt(load_tag, "type", Tag::String(enum_name_by_id(id, SALMON_SIZES).to_string()));
                changed = true;
            }
        }
        "tropical_fish" => {
            let pat = patch.get_nbt(c.tropical_fish_pattern).and_then(|t| enum_id_from_tag(t, TROPICAL_FISH_PATTERNS));
            let base = patch.get_nbt(c.tropical_fish_base_color).and_then(dye_id_from_tag);
            let pcol = patch.get_nbt(c.tropical_fish_pattern_color).and_then(dye_id_from_tag);
            if pat.is_some() || base.is_some() || pcol.is_some() {
                let mut packed = load_tag.get_int_or("Variant", 0);
                if let Some(p) = pat {
                    packed = (packed & !0xFFFF) | (p & 0xFFFF);
                }
                if let Some(b) = base {
                    packed = (packed & !(0xFF << 16)) | ((i32::from(b) & 0xFF) << 16);
                }
                if let Some(pc) = pcol {
                    packed = (packed & !(0xFF << 24)) | ((i32::from(pc) & 0xFF) << 24);
                }
                put_nbt(load_tag, "Variant", Tag::Int(packed));
                changed = true;
            }
        }
        "villager" | "zombie_villager" => {
            if let Some(s) = patch.get_nbt(c.villager_variant).and_then(Tag::as_str) {
                let mut vd = load_tag
                    .get("VillagerData")
                    .cloned()
                    .filter(|t| matches!(t, Tag::Compound(_)))
                    .unwrap_or_else(Tag::compound);
                put_nbt(&mut vd, "type", Tag::String(ensure_ns(s)));
                put_nbt(load_tag, "VillagerData", vd);
                changed = true;
            }
        }
        "wolf" => {
            if let Some(s) = patch.get_nbt(c.wolf_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
            if let Some(s) = patch.get_nbt(c.wolf_sound_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "sound_variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
            if let Some(col) = patch.get_nbt(c.wolf_collar).and_then(dye_id_from_tag) {
                put_nbt(load_tag, "CollarColor", Tag::Byte(col as i8));
                changed = true;
            }
        }
        "zombie_nautilus" => {
            if let Some(s) = patch.get_nbt(c.zombie_nautilus_variant).and_then(Tag::as_str) {
                put_nbt(load_tag, "variant", Tag::String(ensure_ns(s)));
                changed = true;
            }
        }
        "sheep" => {
            if let Some(col) = patch.get_nbt(c.sheep_color).and_then(dye_id_from_tag) {
                put_nbt(load_tag, "Color", Tag::Byte(col as i8));
                changed = true;
            }
        }
        "shulker" => {
            if let Some(col) = patch.get_nbt(c.shulker_color).and_then(dye_id_from_tag) {
                put_nbt(load_tag, "Color", Tag::Byte(col as i8));
                changed = true;
            }
        }
        _ => {}
    }

    changed
}

/// Snapshot of bucketable mob state for `Bucketable.saveDefaultDataToBucketTag` + mob-specific
/// variant components (`Axolotl`, `Salmon`, `TropicalFish`, `Tadpole`, `Pufferfish`, `Cod`).
#[derive(Clone, Debug)]
pub struct BucketMobSnapshot<'a> {
    pub entity_name: &'a str,
    pub variant: i32,
    pub baby_age: i32,
    pub health: f32,
    pub no_ai: bool,
    pub silent: bool,
    pub no_gravity: bool,
    pub glowing: bool,
    pub invulnerable: bool,
    pub custom_name: Option<&'a Tag>,
}

/// Builds the component patch (`minecraft:custom_name`, `minecraft:bucket_entity_data`,
/// and mob variant components) for a captured mob bucket (`axolotl_bucket`, `salmon_bucket`,
/// `tropical_fish_bucket`, etc.).
pub fn populate_mob_bucket_patch(snap: &BucketMobSnapshot<'_>, patch: &mut ComponentPatch) {
    let c = ids();
    if let Some(cn) = snap.custom_name {
        patch.set_nbt(c.custom_name, cn.clone());
    }
    let mut bdata = Tag::compound();
    if snap.no_ai {
        put_nbt(&mut bdata, "NoAI", Tag::bool(true));
    }
    if snap.silent {
        put_nbt(&mut bdata, "Silent", Tag::bool(true));
    }
    if snap.no_gravity {
        put_nbt(&mut bdata, "NoGravity", Tag::bool(true));
    }
    if snap.glowing {
        put_nbt(&mut bdata, "Glowing", Tag::bool(true));
    }
    if snap.invulnerable {
        put_nbt(&mut bdata, "Invulnerable", Tag::bool(true));
    }
    put_nbt(&mut bdata, "Health", Tag::Float(snap.health));

    let short = short_id(snap.entity_name);
    match short {
        "axolotl" => {
            put_nbt(&mut bdata, "Age", Tag::Int(snap.baby_age));
            let name = enum_name_by_id(snap.variant, AXOLOTL_VARIANTS);
            patch.set_nbt(c.axolotl_variant, Tag::String(name.to_string()));
        }
        "tadpole" => {
            put_nbt(&mut bdata, "Age", Tag::Int(snap.baby_age));
        }
        "salmon" => {
            let name = enum_name_by_id(snap.variant, SALMON_SIZES);
            patch.set_nbt(c.salmon_size, Tag::String(name.to_string()));
        }
        "tropical_fish" => {
            let pat_packed = snap.variant & 0xFFFF;
            let base_col = ((snap.variant >> 16) & 0xFF) as u8;
            let pat_col = ((snap.variant >> 24) & 0xFF) as u8;
            patch.set_nbt(
                c.tropical_fish_pattern,
                Tag::String(enum_name_by_id(pat_packed, TROPICAL_FISH_PATTERNS).to_string()),
            );
            patch.set_nbt(
                c.tropical_fish_base_color,
                Tag::String(dye_name_by_id(base_col).to_string()),
            );
            patch.set_nbt(
                c.tropical_fish_pattern_color,
                Tag::String(dye_name_by_id(pat_col).to_string()),
            );
        }
        _ => {}
    }
    patch.set_nbt(c.bucket_entity_data, bdata);
}

/// Resolves `(variant_id, sound_variant_id)` from entity NBT for `entity_data::load`.
/// Supports all 17 vanilla 26.3 mob variant types (registry-backed and enum-backed).
pub fn resolve_entity_variant_from_nbt(entity_name: &str, tag: &Tag) -> (Option<i32>, Option<i32>) {
    let short = short_id(entity_name);
    match short {
        "cat" => (
            tag.get("variant").and_then(|t| registry_id_from_tag("minecraft:cat_variant", t)),
            tag.get("sound_variant").and_then(|t| registry_id_from_tag("minecraft:cat_sound_variant", t)),
        ),
        "chicken" => (
            tag.get("variant").and_then(|t| registry_id_from_tag("minecraft:chicken_variant", t)),
            tag.get("sound_variant").and_then(|t| registry_id_from_tag("minecraft:chicken_sound_variant", t)),
        ),
        "cow" => (
            tag.get("variant").and_then(|t| registry_id_from_tag("minecraft:cow_variant", t)),
            tag.get("sound_variant").and_then(|t| registry_id_from_tag("minecraft:cow_sound_variant", t)),
        ),
        "pig" => (
            tag.get("variant").and_then(|t| registry_id_from_tag("minecraft:pig_variant", t)),
            tag.get("sound_variant").and_then(|t| registry_id_from_tag("minecraft:pig_sound_variant", t)),
        ),
        "wolf" => (
            tag.get("variant").and_then(|t| registry_id_from_tag("minecraft:wolf_variant", t)),
            tag.get("sound_variant").and_then(|t| registry_id_from_tag("minecraft:wolf_sound_variant", t)),
        ),
        "frog" => (
            tag.get("variant").and_then(|t| registry_id_from_tag("minecraft:frog_variant", t)),
            None,
        ),
        "zombie_nautilus" => (
            tag.get("variant").and_then(|t| registry_id_from_tag("minecraft:zombie_nautilus_variant", t)),
            None,
        ),
        "fox" => (
            tag.get("Type").and_then(|t| enum_id_from_tag(t, FOX_VARIANTS)),
            None,
        ),
        "mooshroom" => (
            tag.get("Type").and_then(|t| enum_id_from_tag(t, MOOSHROOM_VARIANTS)),
            None,
        ),
        "salmon" => (
            tag.get("type").and_then(|t| enum_id_from_tag(t, SALMON_SIZES)),
            None,
        ),
        "rabbit" => (
            tag.get("RabbitType").and_then(|t| enum_id_from_tag(t, RABBIT_VARIANTS)),
            None,
        ),
        "axolotl" => (
            tag.get("Variant").and_then(|t| enum_id_from_tag(t, AXOLOTL_VARIANTS)),
            None,
        ),
        "llama" | "trader_llama" => (
            tag.get("Variant").and_then(|t| enum_id_from_tag(t, LLAMA_VARIANTS)),
            None,
        ),
        "parrot" => (
            tag.get("Variant").and_then(|t| enum_id_from_tag(t, PARROT_VARIANTS)),
            None,
        ),
        "horse" | "tropical_fish" => (
            tag.get("Variant").and_then(Tag::as_int),
            None,
        ),
        "villager" | "zombie_villager" => (
            tag.get("VillagerData")
                .and_then(|vd| vd.get("type"))
                .and_then(|t| registry_id_from_tag("minecraft:villager_type", t)),
            None,
        ),
        _ => (None, None),
    }
}

/// Serializes `(variant_entry, sound_variant_entry)` NBT pairs for `entity_data::save`.
pub fn variant_nbt_for_save(
    entity_name: &str,
    variant: i32,
    sound_variant: i32,
) -> (Option<(&'static str, Tag)>, Option<(&'static str, Tag)>) {
    let short = short_id(entity_name);
    match short {
        "cat" => (
            registry_name_by_id("minecraft:cat_variant", variant).map(|n| ("variant", Tag::String(n))),
            registry_name_by_id("minecraft:cat_sound_variant", sound_variant).map(|n| ("sound_variant", Tag::String(n))),
        ),
        "chicken" => (
            registry_name_by_id("minecraft:chicken_variant", variant).map(|n| ("variant", Tag::String(n))),
            registry_name_by_id("minecraft:chicken_sound_variant", sound_variant).map(|n| ("sound_variant", Tag::String(n))),
        ),
        "cow" => (
            registry_name_by_id("minecraft:cow_variant", variant).map(|n| ("variant", Tag::String(n))),
            registry_name_by_id("minecraft:cow_sound_variant", sound_variant).map(|n| ("sound_variant", Tag::String(n))),
        ),
        "pig" => (
            registry_name_by_id("minecraft:pig_variant", variant).map(|n| ("variant", Tag::String(n))),
            registry_name_by_id("minecraft:pig_sound_variant", sound_variant).map(|n| ("sound_variant", Tag::String(n))),
        ),
        "wolf" => (
            registry_name_by_id("minecraft:wolf_variant", variant).map(|n| ("variant", Tag::String(n))),
            registry_name_by_id("minecraft:wolf_sound_variant", sound_variant).map(|n| ("sound_variant", Tag::String(n))),
        ),
        "frog" => (
            registry_name_by_id("minecraft:frog_variant", variant).map(|n| ("variant", Tag::String(n))),
            None,
        ),
        "zombie_nautilus" => (
            registry_name_by_id("minecraft:zombie_nautilus_variant", variant).map(|n| ("variant", Tag::String(n))),
            None,
        ),
        "fox" => (Some(("Type", Tag::String(enum_name_by_id(variant, FOX_VARIANTS).to_string()))), None),
        "mooshroom" => (Some(("Type", Tag::String(enum_name_by_id(variant, MOOSHROOM_VARIANTS).to_string()))), None),
        "salmon" => (Some(("type", Tag::String(enum_name_by_id(variant, SALMON_SIZES).to_string()))), None),
        "rabbit" => (Some(("RabbitType", Tag::Int(variant))), None),
        "axolotl" | "horse" | "llama" | "trader_llama" | "parrot" | "tropical_fish" => {
            (Some(("Variant", Tag::Int(variant))), None)
        }
        _ => (None, None),
    }
}

/// Returns the entity type name spawned by a mob bucket item (`axolotl_bucket` -> `"axolotl"`, etc.).
#[inline]
pub fn mob_bucket_entity_name(item: u32) -> Option<&'static str> {
    let it = rine_data::get().items.get(item)?;
    match short_id(&it.name) {
        "cod_bucket" => Some("cod"),
        "salmon_bucket" => Some("salmon"),
        "pufferfish_bucket" => Some("pufferfish"),
        "tropical_fish_bucket" => Some("tropical_fish"),
        "axolotl_bucket" => Some("axolotl"),
        "tadpole_bucket" => Some("tadpole"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_17_mob_variants_and_sound_variants_propagate_to_and_from_entity_nbt() {
        rine_data::init();
        let c = ids();
        let regs = &rine_data::get().registries;

        // 1. Enum-backed variants
        let enum_cases: [(&str, u32, &str, i32); 9] = [
            ("axolotl", c.axolotl_variant, "blue", 4),
            ("fox", c.fox_variant, "snow", 1),
            ("horse", c.horse_variant, "dark_brown", 6),
            ("llama", c.llama_variant, "gray", 3),
            ("mooshroom", c.mooshroom_variant, "brown", 1),
            ("parrot", c.parrot_variant, "yellow_blue", 3),
            ("rabbit", c.rabbit_variant, "evil", 99),
            ("salmon", c.salmon_size, "large", 2),
            ("tropical_fish", c.tropical_fish_pattern, "glitter", 513),
        ];
        for (mob, cid, val, expected_id) in enum_cases {
            let mut p = ComponentPatch::default();
            p.set_nbt(cid, Tag::String(val.into()));
            let mut nbt = Tag::compound();
            assert!(apply_mob_components_to_nbt(mob, Some(&p), &mut nbt), "failed apply for {mob}");
            let (vid, svid) = resolve_entity_variant_from_nbt(mob, &nbt);
            assert_eq!(vid, Some(expected_id), "variant mismatch for {mob}");
            assert_eq!(svid, None);
            let (saved, _) = variant_nbt_for_save(mob, expected_id, 0);
            assert!(saved.is_some(), "save failed for {mob}");
        }

        // Horse preserves existing markings high byte when horse/variant component is applied
        let mut hp = ComponentPatch::default();
        hp.set_nbt(c.horse_variant, Tag::String("black".into())); // 4
        let mut hnbt = Tag::compound().with("Variant", Tag::Int(3 << 8));
        assert!(apply_mob_components_to_nbt("horse", Some(&hp), &mut hnbt));
        assert_eq!(hnbt.get_int_or("Variant", 0), (3 << 8) | 4);

        // Tropical fish combines pattern + base_color + pattern_color into packed Variant
        let mut tp = ComponentPatch::default();
        tp.set_nbt(c.tropical_fish_pattern, Tag::String("glitter".into())); // 513
        tp.set_nbt(c.tropical_fish_base_color, Tag::String("orange".into())); // 1
        tp.set_nbt(c.tropical_fish_pattern_color, Tag::String("blue".into())); // 11
        let mut tnbt = Tag::compound();
        assert!(apply_mob_components_to_nbt("tropical_fish", Some(&tp), &mut tnbt));
        let expected_tf = 513 | (1 << 16) | (11 << 24);
        assert_eq!(tnbt.get_int_or("Variant", 0), expected_tf);

        // 2. Registry-backed variants (+ 5 sound_variants + villager + zombie_nautilus)
        let reg_cases: [(&str, u32, &str, Option<(u32, &str)>); 8] = [
            ("cat", c.cat_variant, "minecraft:cat_variant", Some((c.cat_sound_variant, "minecraft:cat_sound_variant"))),
            ("chicken", c.chicken_variant, "minecraft:chicken_variant", Some((c.chicken_sound_variant, "minecraft:chicken_sound_variant"))),
            ("cow", c.cow_variant, "minecraft:cow_variant", Some((c.cow_sound_variant, "minecraft:cow_sound_variant"))),
            ("pig", c.pig_variant, "minecraft:pig_variant", Some((c.pig_sound_variant, "minecraft:pig_sound_variant"))),
            ("wolf", c.wolf_variant, "minecraft:wolf_variant", Some((c.wolf_sound_variant, "minecraft:wolf_sound_variant"))),
            ("frog", c.frog_variant, "minecraft:frog_variant", None),
            ("villager", c.villager_variant, "minecraft:villager_type", None),
            ("zombie_nautilus", c.zombie_nautilus_variant, "minecraft:zombie_nautilus_variant", None),
        ];
        for (mob, vcid, vreg_name, sc) in reg_cases {
            let vreg = regs.find(vreg_name).unwrap_or_else(|| panic!("missing {vreg_name}"));
            let vidx = if vreg.entries.len() > 1 { 1 } else { 0 };
            let vname = vreg.name(vidx).unwrap();
            let mut p = ComponentPatch::default();
            p.set_nbt(vcid, Tag::String(vname.to_string()));
            let mut expected_sv = None;
            if let Some((scid, sreg_name)) = sc {
                let sreg = regs.find(sreg_name).unwrap_or_else(|| panic!("missing {sreg_name}"));
                let sidx = if sreg.entries.len() > 1 { 1 } else { 0 };
                let sname = sreg.name(sidx).unwrap();
                p.set_nbt(scid, Tag::String(sname.to_string()));
                expected_sv = Some(sidx as i32);
            }
            let mut nbt = Tag::compound();
            assert!(apply_mob_components_to_nbt(mob, Some(&p), &mut nbt), "apply failed for {mob}");
            let (vid, svid) = resolve_entity_variant_from_nbt(mob, &nbt);
            assert_eq!(vid, Some(vidx as i32), "reg variant mismatch for {mob}");
            assert_eq!(svid, expected_sv, "sound_variant mismatch for {mob}");
            if mob != "villager" {
                let (sv_tag, ssv_tag) = variant_nbt_for_save(mob, vidx as i32, expected_sv.unwrap_or(0));
                assert!(sv_tag.is_some(), "save missing variant for {mob}");
                assert_eq!(ssv_tag.is_some(), sc.is_some(), "save sound_variant mismatch for {mob}");
            }
        }
    }

    #[test]
    fn mob_bucket_capture_and_restore_preserves_variants_and_bucket_entity_data() {
        rine_data::init();
        let c = ids();
        let mut ax_patch = ComponentPatch::default();
        let cname = Tag::String("Bluey".into());
        populate_mob_bucket_patch(
            &BucketMobSnapshot {
                entity_name: "axolotl",
                variant: 4, // blue
                baby_age: -12000,
                health: 11.5,
                no_ai: false,
                silent: true,
                no_gravity: false,
                glowing: true,
                invulnerable: false,
                custom_name: Some(&cname),
            },
            &mut ax_patch,
        );
        assert_eq!(ax_patch.get_nbt(c.axolotl_variant), Some(&Tag::String("blue".into())));
        assert_eq!(ax_patch.get_nbt(c.custom_name), Some(&cname));
        let mut restored = Tag::compound();
        assert!(apply_mob_components_to_nbt("axolotl", Some(&ax_patch), &mut restored));
        assert_eq!(restored.get_int_or("Variant", -1), 4);
        assert_eq!(restored.get_int_or("Age", 0), -12000);
        assert_eq!(restored.get_bool_or("Silent", false), true);
        assert_eq!(restored.get_bool_or("Glowing", false), true);

        // Tropical fish bucket round-trip
        let mut tf_patch = ComponentPatch::default();
        let packed = 769 | (14 << 16) | (4 << 24); // blockfish, red base, yellow pattern
        populate_mob_bucket_patch(
            &BucketMobSnapshot {
                entity_name: "tropical_fish",
                variant: packed,
                baby_age: 0,
                health: 3.0,
                no_ai: false,
                silent: false,
                no_gravity: false,
                glowing: false,
                invulnerable: false,
                custom_name: None,
            },
            &mut tf_patch,
        );
        assert_eq!(tf_patch.get_nbt(c.tropical_fish_pattern), Some(&Tag::String("blockfish".into())));
        assert_eq!(tf_patch.get_nbt(c.tropical_fish_base_color), Some(&Tag::String("red".into())));
        assert_eq!(tf_patch.get_nbt(c.tropical_fish_pattern_color), Some(&Tag::String("yellow".into())));
        let mut tf_restored = Tag::compound();
        assert!(apply_mob_components_to_nbt("tropical_fish", Some(&tf_patch), &mut tf_restored));
        assert_eq!(tf_restored.get_int_or("Variant", 0), packed);

        // Salmon bucket round-trip
        let mut sal_patch = ComponentPatch::default();
        populate_mob_bucket_patch(
            &BucketMobSnapshot {
                entity_name: "salmon",
                variant: 2, // large
                baby_age: 0,
                health: 3.0,
                no_ai: false,
                silent: false,
                no_gravity: false,
                glowing: false,
                invulnerable: false,
                custom_name: None,
            },
            &mut sal_patch,
        );
        assert_eq!(sal_patch.get_nbt(c.salmon_size), Some(&Tag::String("large".into())));
        let mut sal_restored = Tag::compound();
        assert!(apply_mob_components_to_nbt("salmon", Some(&sal_patch), &mut sal_restored));
        assert_eq!(resolve_entity_variant_from_nbt("salmon", &sal_restored), (Some(2), None));
    }
}
