//! Vanilla 26.3 World Migration & DataFixer pipeline (`DataFixers`, `FileFixerUpper`,
//! `DimensionStorageFileFix`, `LevelDatToSavedDataFileFix`, `PlayerStorageFileFix`,
//! `WorldUpgrader` -> `DATA_VERSION_26_3 = 5023`).
//!
//! Matches `Paper-26.3/.../util/{datafix,filefix,worldupdate}/`.

use crate::anvil::{
    fix_block_id_ver, fix_item_id_ver, nbt_data_version, upgrade_chunk_nbt_in_place,
    upgrade_item_stack_nbt_in_place, AnvilStore, DATA_VERSION_26_3,
};
use crate::chunk::ChunkPos;
use crate::dim::DimensionId;
use crate::level::{LevelMeta, WorldSavedData, DATA_VERSION};
use rine_protocol::nbt::Tag;
use std::fs;
use std::path::Path;

/// Vanilla 26.1+ `FileFixerUpper.FILE_FIXER_INTRODUCTION_VERSION`.
pub const FILE_FIXER_INTRODUCTION_VERSION: i32 = 4772;
/// DataVersion for Minecraft 1.18 (`ChunkHeightAndBiomeFix`).
pub const DATA_VERSION_1_18: i32 = 2860;
/// DataVersion for Minecraft 1.20.3 (`grass` -> `short_grass`).
pub const DATA_VERSION_1_20_3: i32 = 3698;
/// DataVersion for Minecraft 1.20.5 (Item `tag` -> `components`, `scute` -> `turtle_scute`).
pub const DATA_VERSION_1_20_5: i32 = 3837;
/// DataVersion for Minecraft 1.21.9 (`chain` -> `iron_chain`).
pub const DATA_VERSION_1_21_9: i32 = 4541;
/// DataVersion for Minecraft 26.3 explorer map renames.
pub const DATA_VERSION_26_3_MAPS: i32 = 5012;

/// Vanilla `DataFixTypes` categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataFixType {
    Level,
    Player,
    Chunk,
    EntityChunk,
    PoiChunk,
    SavedData,
}

/// Summary of a `FileFixerUpper` + `WorldUpgrader` run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpgradeReport {
    pub source_version: i32,
    pub target_version: i32,
    pub files_moved: usize,
    pub saved_data_extracted: bool,
    pub chunks_upgraded: usize,
    pub chunks_skipped: usize,
    pub entity_chunks_upgraded: usize,
    pub poi_chunks_upgraded: usize,
}

/// Vanilla `DataFixers`: upgrades NBT payloads from pre-26.3 `DataVersion` (1.18–1.21.x)
/// to Vanilla 26.3 (`DATA_VERSION_26_3 = 5023`).
pub struct DataFixers;

impl DataFixers {
    /// Returns the `DataVersion` integer inside an NBT compound, or `0` if absent.
    #[inline]
    pub fn data_version(tag: &Tag) -> i32 {
        nbt_data_version(tag)
    }

    /// True if `data_version` requires upgrading to `DATA_VERSION_26_3`.
    #[inline]
    pub const fn needs_upgrade(data_version: i32) -> bool {
        data_version < DATA_VERSION_26_3
    }

    /// Renames pre-26.3 block ids to their Vanilla 26.3 canonical ids.
    #[inline]
    pub fn fix_block_id(id: &str, from_version: i32) -> &str {
        fix_block_id_ver(id, from_version)
    }

    /// Renames pre-26.3 item ids to their Vanilla 26.3 canonical ids.
    #[inline]
    pub fn fix_item_id(id: &str, from_version: i32) -> &str {
        fix_item_id_ver(id, from_version)
    }

    /// Upgrades a Chunk NBT compound (`DataFixTypes.CHUNK`) from `from_version` to `DATA_VERSION_26_3`.
    /// Returns `true` if any migration was applied.
    #[inline]
    pub fn upgrade_chunk_nbt(root: &mut Tag, erase_cache: bool) -> bool {
        upgrade_chunk_nbt_in_place(root, erase_cache)
    }

    /// Upgrades an Entity Chunk NBT compound (`DataFixTypes.ENTITY_CHUNK`) to `DATA_VERSION_26_3`.
    pub fn upgrade_entity_chunk_nbt(root: &mut Tag) -> bool {
        let from_ver = Self::data_version(root);
        if from_ver >= DATA_VERSION_26_3 {
            return false;
        }
        if let Tag::Compound(entries) = root {
            if let Some((_, Tag::List(entities))) = entries.iter_mut().find(|(k, _)| k == "Entities") {
                for ent in entities.iter_mut() {
                    upgrade_entity_nbt(ent, from_ver, 0);
                }
            }
            set_int_field(entries, "DataVersion", DATA_VERSION_26_3);
        }
        true
    }

    /// Upgrades a legacy `playerdata/<uuid>.dat` NBT compound (`DataFixTypes.PLAYER`) to `DATA_VERSION_26_3`.
    /// Migrates pre-1.16 numeric `Dimension`, pre-1.20.5 item `tag` -> `components`, and pre-1.21.5
    /// `Inventory` armor/offhand slots (`100..=103`, `-106`) into 26.3 `equipment` (`PlayerEquipmentFix`).
    pub fn upgrade_player_nbt(root: &mut Tag) -> bool {
        let from_ver = Self::data_version(root);
        if from_ver >= DATA_VERSION_26_3 {
            return false;
        }
        let Tag::Compound(entries) = root else { return false };
        let mut migrated_equipment: Vec<(String, Tag)> = Vec::new();
        let mut migrated_effects: Option<Vec<Tag>> = None;
        let mut migrated_attrs: Option<Vec<Tag>> = None;
        let has_active_effects = entries.iter().any(|(k, _)| k == "active_effects");
        let has_attributes = entries.iter().any(|(k, _)| k == "attributes");
        for (k, v) in entries.iter_mut() {
            if k == "Dimension" {
                if let Tag::Int(dim_i) = *v {
                    let s = match dim_i {
                        -1 => "minecraft:the_nether",
                        1 => "minecraft:the_end",
                        _ => "minecraft:overworld",
                    };
                    *v = Tag::String(s.into());
                }
            } else if k == "Inventory" {
                if let Tag::List(items) = v {
                    let mut kept = Vec::with_capacity(items.len());
                    for mut it in items.drain(..) {
                        upgrade_item_stack_nbt(&mut it, from_ver);
                        if let Some(eq_slot) = legacy_player_equipment_slot(&it) {
                            if let Tag::Compound(ref mut fields) = it {
                                fields.retain(|(fk, _)| fk != "Slot");
                            }
                            migrated_equipment.push((eq_slot.to_string(), it));
                        } else {
                            kept.push(it);
                        }
                    }
                    *items = kept;
                }
            } else if k == "EnderItems" {
                if let Tag::List(items) = v {
                    for it in items.iter_mut() {
                        upgrade_item_stack_nbt(it, from_ver);
                    }
                }
            } else if k == "equipment" {
                if let Tag::Compound(eq_fields) = v {
                    for (_, item) in eq_fields.iter_mut() {
                        upgrade_item_stack_nbt(item, from_ver);
                    }
                }
            } else if k == "SelectedItem" {
                upgrade_item_stack_nbt(v, from_ver);
            } else if k == "RootVehicle" {
                if let Tag::Compound(rv) = v {
                    if let Some((_, ent)) = rv.iter_mut().find(|(rk, _)| rk == "Entity") {
                        upgrade_entity_nbt(ent, from_ver, 0);
                    }
                }
            } else if k == "ActiveEffects" && !has_active_effects {
                if let Tag::List(list) = v {
                    migrated_effects = Some(list.iter().map(|e| upgrade_mob_effect_instance(e, 0)).collect());
                }
            } else if k == "active_effects" {
                if let Tag::List(list) = v {
                    for e in list.iter_mut() {
                        *e = upgrade_mob_effect_instance(e, 0);
                    }
                }
            } else if k == "Attributes" && !has_attributes {
                if let Tag::List(list) = v {
                    migrated_attrs = Some(list.iter().map(upgrade_attribute_entry).collect());
                }
            } else if k == "attributes" {
                if let Tag::List(list) = v {
                    for a in list.iter_mut() {
                        *a = upgrade_attribute_entry(a);
                    }
                }
            }
        }
        if let Some(fx) = migrated_effects {
            entries.retain(|(k, _)| k != "ActiveEffects");
            entries.push(("active_effects".to_string(), Tag::List(fx)));
        }
        if let Some(attrs) = migrated_attrs {
            entries.retain(|(k, _)| k != "Attributes");
            entries.push(("attributes".to_string(), Tag::List(attrs)));
        }
        if !migrated_equipment.is_empty() {
            if let Some((_, Tag::Compound(eq_fields))) = entries.iter_mut().find(|(k, _)| k == "equipment") {
                for (ek, ev) in migrated_equipment {
                    if !eq_fields.iter().any(|(k, _)| k == &ek) {
                        eq_fields.push((ek, ev));
                    }
                }
            } else {
                entries.push(("equipment".to_string(), Tag::Compound(migrated_equipment)));
            }
        }
        set_int_field(entries, "DataVersion", DATA_VERSION_26_3);
        true
    }

    /// Upgrades a POI Chunk NBT compound (`DataFixTypes.POI_CHUNK`) to `DATA_VERSION_26_3`.
    pub fn upgrade_poi_chunk_nbt(root: &mut Tag) -> bool {
        let from_ver = Self::data_version(root);
        if from_ver >= DATA_VERSION_26_3 {
            return false;
        }
        if let Tag::Compound(entries) = root {
            set_int_field(entries, "DataVersion", DATA_VERSION_26_3);
        }
        true
    }
}

/// Migrates a pre-1.20.5/1.21 item stack (`tag: {Damage, Unbreakable, Enchantments, StoredEnchantments, display, RepairCost, Potion}`)
/// to 26.3 `components` schema (`ItemStackComponentizationFix`).
#[inline]
pub fn upgrade_item_stack_nbt(stack: &mut Tag, from_ver: i32) {
    upgrade_item_stack_nbt_in_place(stack, from_ver);
}

fn legacy_player_equipment_slot(item: &Tag) -> Option<&'static str> {
    let slot = match item.get("Slot")? {
        Tag::Byte(b) => i32::from(*b),
        Tag::Short(s) => i32::from(*s),
        Tag::Int(i) => *i,
        _ => return None,
    };
    match slot {
        100 => Some("feet"),
        101 => Some("legs"),
        102 => Some("chest"),
        103 => Some("head"),
        -106 => Some("offhand"),
        _ => None,
    }
}

fn upgrade_entity_nbt(ent: &mut Tag, from_ver: i32, depth: u8) {
    if depth >= 16 {
        return;
    }
    let Tag::Compound(ef) = ent else { return };
    // Upgrade item stacks first so ThrownPotionSplitFix inspects canonical item IDs.
    for (k, v) in ef.iter_mut() {
        match k.as_str() {
            "Item" => upgrade_item_stack_nbt(v, from_ver),
            "Inventory" | "Items" | "ArmorItems" | "HandItems" => {
                if let Tag::List(inv) = v {
                    for it in inv.iter_mut() {
                        upgrade_item_stack_nbt(it, from_ver);
                    }
                }
            }
            "equipment" => {
                if let Tag::Compound(eq) = v {
                    for (_, it) in eq.iter_mut() {
                        upgrade_item_stack_nbt(it, from_ver);
                    }
                }
            }
            "Passengers" => {
                if let Tag::List(passengers) = v {
                    for p in passengers.iter_mut() {
                        upgrade_entity_nbt(p, from_ver, depth + 1);
                    }
                }
            }
            _ => {}
        }
    }
    let potion_is_lingering = ef
        .iter()
        .find(|(k, _)| k == "Item")
        .and_then(|(_, item)| item.get_str("id"))
        .is_some_and(|s| s == "minecraft:lingering_potion" || s == "lingering_potion");
    let boat_type = ef
        .iter()
        .find(|(k, _)| k == "Type")
        .and_then(|(_, v)| match v {
            Tag::String(s) => Some(s.clone()),
            _ => None,
        });
    let mut consumed_boat_type = false;
    if let Some((_, Tag::String(id))) = ef.iter_mut().find(|(k, _)| k == "id") {
        let short = id.strip_prefix("minecraft:").unwrap_or(id.as_str());
        if (short == "potion" || short == "ThrownPotion") && potion_is_lingering {
            *id = "minecraft:lingering_potion".to_string();
        } else if matches!(short, "Boat" | "boat" | "chest_boat") {
            let chest = short == "chest_boat";
            let wood = boat_type.as_deref().unwrap_or("oak");
            *id = match (wood, chest) {
                ("bamboo", false) => "minecraft:bamboo_raft".to_string(),
                ("bamboo", true) => "minecraft:bamboo_chest_raft".to_string(),
                (w, false) => format!("minecraft:{w}_boat"),
                (w, true) => format!("minecraft:{w}_chest_boat"),
            };
            consumed_boat_type = boat_type.is_some();
        } else {
            let fixed = crate::legacy_datafix::fix_entity_id_ver(id);
            if fixed != id.as_str() {
                *id = fixed.to_string();
            }
        }
    }
    if consumed_boat_type {
        ef.retain(|(k, _)| k != "Type");
    }
    if let Some((_, Tag::List(list))) = ef.iter_mut().find(|(k, _)| k == "active_effects") {
        for e in list.iter_mut() {
            *e = upgrade_mob_effect_instance(e, 0);
        }
    } else if let Some(pos) = ef.iter().position(|(k, _)| k == "ActiveEffects") {
        if let (_, Tag::List(list)) = ef.remove(pos) {
            let converted = list.iter().map(|e| upgrade_mob_effect_instance(e, 0)).collect();
            ef.push(("active_effects".to_string(), Tag::List(converted)));
        }
    }
    if let Some((_, Tag::List(list))) = ef.iter_mut().find(|(k, _)| k == "attributes") {
        for a in list.iter_mut() {
            *a = upgrade_attribute_entry(a);
        }
    } else if let Some(pos) = ef.iter().position(|(k, _)| k == "Attributes") {
        if let (_, Tag::List(list)) = ef.remove(pos) {
            let converted = list.iter().map(upgrade_attribute_entry).collect();
            ef.push(("attributes".to_string(), Tag::List(converted)));
        }
    }
}

/// Maps pre-1.20.2 numeric mob effect IDs (`MobEffectIdFix`) to canonical 26.3 IDs.
fn legacy_mob_effect_id(id: i32) -> Option<&'static str> {
    Some(match id {
        1 => "minecraft:speed",
        2 => "minecraft:slowness",
        3 => "minecraft:haste",
        4 => "minecraft:mining_fatigue",
        5 => "minecraft:strength",
        6 => "minecraft:instant_health",
        7 => "minecraft:instant_damage",
        8 => "minecraft:jump_boost",
        9 => "minecraft:nausea",
        10 => "minecraft:regeneration",
        11 => "minecraft:resistance",
        12 => "minecraft:fire_resistance",
        13 => "minecraft:water_breathing",
        14 => "minecraft:invisibility",
        15 => "minecraft:blindness",
        16 => "minecraft:night_vision",
        17 => "minecraft:hunger",
        18 => "minecraft:weakness",
        19 => "minecraft:poison",
        20 => "minecraft:wither",
        21 => "minecraft:health_boost",
        22 => "minecraft:absorption",
        23 => "minecraft:saturation",
        24 => "minecraft:glowing",
        25 => "minecraft:levitation",
        26 => "minecraft:luck",
        27 => "minecraft:unluck",
        28 => "minecraft:slow_falling",
        29 => "minecraft:conduit_power",
        30 => "minecraft:dolphins_grace",
        31 => "minecraft:bad_omen",
        32 => "minecraft:hero_of_the_village",
        33 => "minecraft:darkness",
        _ => return None,
    })
}

fn upgrade_mob_effect_instance(tag: &Tag, depth: u8) -> Tag {
    let Tag::Compound(fields) = tag else { return tag.clone() };
    let mut out = Vec::with_capacity(fields.len());
    for (k, v) in fields {
        match k.as_str() {
            "Id" | "id" => {
                let mapped = match v {
                    Tag::Byte(b) => legacy_mob_effect_id(i32::from(*b)).map(|s| Tag::String(s.to_string())),
                    Tag::Short(s) => legacy_mob_effect_id(i32::from(*s)).map(|s| Tag::String(s.to_string())),
                    Tag::Int(i) => legacy_mob_effect_id(*i).map(|s| Tag::String(s.to_string())),
                    Tag::Long(l) => legacy_mob_effect_id(*l as i32).map(|s| Tag::String(s.to_string())),
                    Tag::String(s) => Some(Tag::String(if s.contains(':') { s.clone() } else { format!("minecraft:{s}") })),
                    _ => None,
                };
                if let Some(nv) = mapped {
                    out.push(("id".to_string(), nv));
                }
            }
            "Ambient" | "ambient" => out.push(("ambient".to_string(), v.clone())),
            "Amplifier" | "amplifier" => out.push(("amplifier".to_string(), v.clone())),
            "Duration" | "duration" => out.push(("duration".to_string(), v.clone())),
            "ShowParticles" | "show_particles" => out.push(("show_particles".to_string(), v.clone())),
            "ShowIcon" | "show_icon" => out.push(("show_icon".to_string(), v.clone())),
            "HiddenEffect" | "hidden_effect" if depth < 16 => {
                out.push(("hidden_effect".to_string(), upgrade_mob_effect_instance(v, depth + 1)));
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    Tag::Compound(out)
}

fn normalize_attribute_id(raw: &str) -> String {
    let legacy_mapped = match raw {
        "generic.maxHealth" | "Max Health" => "minecraft:generic.max_health",
        "zombie.spawnReinforcements" | "Spawn Reinforcements Chance" => "minecraft:zombie.spawn_reinforcements",
        "horse.jumpStrength" | "Jump Strength" => "minecraft:horse.jump_strength",
        "generic.followRange" | "Follow Range" => "minecraft:generic.follow_range",
        "generic.knockbackResistance" | "Knockback Resistance" => "minecraft:generic.knockback_resistance",
        "generic.movementSpeed" | "Movement Speed" => "minecraft:generic.movement_speed",
        "generic.flyingSpeed" | "Flying Speed" => "minecraft:generic.flying_speed",
        "generic.attackDamage" => "minecraft:generic.attack_damage",
        "generic.attackKnockback" => "minecraft:generic.attack_knockback",
        "generic.attackSpeed" => "minecraft:generic.attack_speed",
        "generic.armorToughness" => "minecraft:generic.armor_toughness",
        other => other,
    };
    let namespaced = if legacy_mapped.contains(':') {
        legacy_mapped
    } else {
        return strip_attr_prefix(&format!("minecraft:{legacy_mapped}"));
    };
    strip_attr_prefix(namespaced)
}

fn strip_attr_prefix(namespaced: &str) -> String {
    for prefix in ["minecraft:generic.", "minecraft:horse.", "minecraft:player.", "minecraft:zombie."] {
        if let Some(rest) = namespaced.strip_prefix(prefix) {
            return format!("minecraft:{rest}");
        }
    }
    namespaced.to_string()
}

fn upgrade_attribute_modifier(tag: &Tag) -> Tag {
    let Tag::Compound(fields) = tag else { return tag.clone() };
    let mut id_val = fields.iter().find(|(k, _)| k == "id").and_then(|(_, v)| match v {
        Tag::String(s) => Some(s.clone()),
        _ => None,
    });
    if id_val.is_none() {
        let name = fields.iter().find(|(k, _)| k == "Name" || k == "name").and_then(|(_, v)| match v {
            Tag::String(s) => Some(s.as_str()),
            _ => None,
        });
        let uuid_hex = fields
            .iter()
            .find(|(k, _)| k == "UUID" || k == "uuid")
            .and_then(|(_, v)| match v {
                Tag::IntArray(a) if a.len() == 4 => {
                    let hi = ((a[0] as u32 as u64) << 32) | (a[1] as u32 as u64);
                    let lo = ((a[2] as u32 as u64) << 32) | (a[3] as u32 as u64);
                    Some((hi, lo))
                }
                _ => None,
            })
            .or_else(|| {
                let hi = fields.iter().find(|(k, _)| k == "UUIDMost").and_then(|(_, v)| match v { Tag::Long(l) => Some(*l as u64), _ => None })?;
                let lo = fields.iter().find(|(k, _)| k == "UUIDLeast").and_then(|(_, v)| match v { Tag::Long(l) => Some(*l as u64), _ => None })?;
                Some((hi, lo))
            })
            .map(|(hi, lo)| {
                format!(
                    "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
                    (hi >> 32) as u32,
                    ((hi >> 16) & 0xFFFF) as u16,
                    (hi & 0xFFFF) as u16,
                    (lo >> 48) as u16,
                    lo & 0xFFFF_FFFF_FFFF,
                )
            });
        let mapped = match name {
            Some("Random spawn bonus") => Some("minecraft:random_spawn_bonus".to_string()),
            Some("Random zombie-spawn bonus") => Some("minecraft:zombie_random_spawn_bonus".to_string()),
            Some("Leader zombie bonus") => Some("minecraft:leader_zombie_bonus".to_string()),
            _ => uuid_hex.map(|u| format!("minecraft:{u}")),
        };
        id_val = mapped;
    }
    let mut out = Vec::with_capacity(fields.len());
    if let Some(id) = id_val {
        out.push(("id".to_string(), Tag::String(id)));
    }
    for (k, v) in fields {
        match k.as_str() {
            "id" | "Name" | "name" | "UUID" | "uuid" | "UUIDMost" | "UUIDLeast" => {}
            "Amount" | "amount" => out.push(("amount".to_string(), v.clone())),
            "Operation" | "operation" => {
                let op = match v {
                    Tag::Int(0) | Tag::Byte(0) | Tag::Short(0) => Tag::String("add_value".into()),
                    Tag::Int(1) | Tag::Byte(1) | Tag::Short(1) => Tag::String("add_multiplied_base".into()),
                    Tag::Int(2) | Tag::Byte(2) | Tag::Short(2) => Tag::String("add_multiplied_total".into()),
                    other => other.clone(),
                };
                out.push(("operation".to_string(), op));
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    Tag::Compound(out)
}

fn upgrade_attribute_entry(tag: &Tag) -> Tag {
    let Tag::Compound(fields) = tag else { return tag.clone() };
    let mut out = Vec::with_capacity(fields.len());
    for (k, v) in fields {
        match k.as_str() {
            "Name" | "id" => {
                if let Tag::String(s) = v {
                    out.push(("id".to_string(), Tag::String(normalize_attribute_id(s))));
                } else {
                    out.push(("id".to_string(), v.clone()));
                }
            }
            "Base" | "base" => out.push(("base".to_string(), v.clone())),
            "Modifiers" | "modifiers" => {
                if let Tag::List(mods) = v {
                    out.push(("modifiers".to_string(), Tag::List(mods.iter().map(upgrade_attribute_modifier).collect())));
                } else {
                    out.push(("modifiers".to_string(), v.clone()));
                }
            }
            _ => out.push((k.clone(), v.clone())),
        }
    }
    Tag::Compound(out)
}

fn set_int_field(entries: &mut Vec<(String, Tag)>, key: &str, val: i32) {
    if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| k == key) {
        *existing = Tag::Int(val);
    } else {
        entries.push((key.to_string(), Tag::Int(val)));
    }
}

/// Vanilla 26.3 `FileFixerUpper` (`DimensionStorageFileFix`, `PlayerStorageFileFix`,
/// `LevelDatToSavedDataFileFix`): migrates a pre-26.3 world folder layout in-place
/// to Vanilla 26.3 layout (`dimensions/minecraft/<dim>/{region,entities,poi,data/minecraft}`,
/// `players/{data,advancements,stats}`, `data/minecraft/*.dat`).
pub struct FileFixerUpper;

impl FileFixerUpper {
    #[inline]
    pub const fn requires_file_fixing(level_data_version: i32) -> bool {
        level_data_version < FILE_FIXER_INTRODUCTION_VERSION
    }

    /// Detects whether `world_dir` is a pre-26.3 world layout and migrates it in-place if needed.
    /// Returns `Ok(None)` with zero mutations for brand-new or already-26.3 worlds.
    pub fn migrate_world_dir_if_needed(world_dir: &Path) -> std::io::Result<Option<UpgradeReport>> {
        if !world_dir.is_dir() {
            return Ok(None);
        }
        let level_path = world_dir.join("level.dat");
        let needs_fix = if let Some(root) = crate::level::read_nbt_file(&level_path) {
            Self::requires_file_fixing(DataFixers::data_version(&root))
        } else {
            !world_dir.join("dimensions").is_dir()
                && (world_dir.join("region").is_dir()
                    || world_dir.join("DIM-1").is_dir()
                    || world_dir.join("DIM1").is_dir()
                    || world_dir.join("playerdata").is_dir())
        };
        if !needs_fix {
            return Ok(None);
        }
        Self::migrate_world_dir(world_dir).map(Some)
    }

    /// Migrates directory structure and splits legacy `level.dat` fields into 26.3 SavedData files.
    pub fn migrate_world_dir(world_dir: &Path) -> std::io::Result<UpgradeReport> {
        let mut report = UpgradeReport { target_version: DATA_VERSION_26_3, ..Default::default() };

        // Detect existing DataVersion from `level.dat`.
        let level_path = world_dir.join("level.dat");
        if let Some(root) = crate::level::read_nbt_file(&level_path) {
            report.source_version = DataFixers::data_version(&root);
        }

        // 1. DimensionStorageFileFix: move legacy `region/`, `entities/`, `poi/`, `DIM-1/`, `DIM1/`.
        let dir_moves: &[(&str, &str)] = &[
            ("region", "dimensions/minecraft/overworld/region"),
            ("entities", "dimensions/minecraft/overworld/entities"),
            ("poi", "dimensions/minecraft/overworld/poi"),
            ("DIM-1/region", "dimensions/minecraft/the_nether/region"),
            ("DIM-1/entities", "dimensions/minecraft/the_nether/entities"),
            ("DIM-1/poi", "dimensions/minecraft/the_nether/poi"),
            ("DIM1/region", "dimensions/minecraft/the_end/region"),
            ("DIM1/entities", "dimensions/minecraft/the_end/entities"),
            ("DIM1/poi", "dimensions/minecraft/the_end/poi"),
            // PlayerStorageFileFix:
            ("playerdata", "players/data"),
            ("advancements", "players/advancements"),
            ("stats", "players/stats"),
        ];
        for &(src_rel, dst_rel) in dir_moves {
            let src = world_dir.join(src_rel);
            let dst = world_dir.join(dst_rel);
            if src.is_dir() && !dst.exists() {
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&src, &dst)?;
                report.files_moved += 1;
            }
        }

        // 2. SavedData file moves (`DimensionStorageFileFix`).
        let file_moves: &[(&str, &str)] = &[
            ("data/chunks.dat", "dimensions/minecraft/overworld/data/minecraft/chunk_tickets.dat"),
            ("data/raids.dat", "dimensions/minecraft/overworld/data/minecraft/raids.dat"),
            ("DIM-1/data/chunks.dat", "dimensions/minecraft/the_nether/data/minecraft/chunk_tickets.dat"),
            ("DIM-1/data/raids.dat", "dimensions/minecraft/the_nether/data/minecraft/raids.dat"),
            ("DIM1/data/chunks.dat", "dimensions/minecraft/the_end/data/minecraft/chunk_tickets.dat"),
            ("DIM1/data/raids_end.dat", "dimensions/minecraft/the_end/data/minecraft/raids.dat"),
            ("data/scoreboard.dat", "data/minecraft/scoreboard.dat"),
            ("data/stopwatches.dat", "data/minecraft/stopwatches.dat"),
            ("data/random_sequences.dat", "data/minecraft/random_sequences.dat"),
            ("data/idcounts.dat", "data/minecraft/maps/last_id.dat"),
        ];
        for &(src_rel, dst_rel) in file_moves {
            let src = world_dir.join(src_rel);
            let dst = world_dir.join(dst_rel);
            if src.is_file() && !dst.exists() {
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(&src, &dst)?;
                report.files_moved += 1;
            }
        }

        // Migrate `data/map_<id>.dat` -> `data/minecraft/maps/<id>.dat` and `data/command_storage_<ns>.dat`.
        let data_dir = world_dir.join("data");
        if let Ok(entries) = fs::read_dir(&data_dir) {
            for ent in entries.flatten() {
                let p = ent.path();
                if !p.is_file() {
                    continue;
                }
                let Some(fname) = p.file_name().and_then(|s| s.to_str()) else { continue };
                if let Some(rest) = fname.strip_prefix("map_").and_then(|s| s.strip_suffix(".dat")) {
                    if rest.bytes().all(|b| b.is_ascii_digit()) {
                        let dst = data_dir.join("minecraft").join("maps").join(format!("{rest}.dat"));
                        if !dst.exists() {
                            if let Some(par) = dst.parent() {
                                fs::create_dir_all(par)?;
                            }
                            fs::rename(&p, &dst)?;
                            report.files_moved += 1;
                        }
                    }
                } else if let Some(ns) = fname.strip_prefix("command_storage_").and_then(|s| s.strip_suffix(".dat")) {
                    let dst = data_dir.join(ns).join("command_storage.dat");
                    if !dst.exists() {
                        if let Some(par) = dst.parent() {
                            fs::create_dir_all(par)?;
                        }
                        fs::rename(&p, &dst)?;
                        report.files_moved += 1;
                    }
                }
            }
        }

        // 3. LevelDatToSavedDataFileFix: load via LevelMeta + WorldSavedData (which reads legacy fields)
        //    and re-save into Vanilla 26.3 split files + updated `DataVersion = 5023` & `version_history`!
        let wdir_s = world_dir.to_string_lossy().into_owned();
        if let Some(mut meta) = LevelMeta::load(&wdir_s) {
            if report.source_version > 0 && !meta.version_history.contains(&report.source_version) {
                meta.version_history.push(report.source_version);
            }
            if meta.version_history.last().copied() != Some(DATA_VERSION) {
                meta.version_history.push(DATA_VERSION);
            }
            let saved = WorldSavedData::load(&wdir_s);
            meta.save_sync(&wdir_s)?;
            saved.save_sync(&wdir_s)?;
            report.saved_data_extracted = true;
        }
        // 4. Pre-1.17 chunk-embedded `Entities` -> `entities/r.x.z.mca` (`DataVersion = 5023`).
        if report.source_version < DATA_VERSION_1_18 {
            migrate_pre_1_17_chunk_entities(world_dir, report.source_version, &mut report)?;
        }
        Ok(report)
    }
}

fn has_nonempty_chunk_entities(root: &Tag) -> bool {
    let Tag::Compound(entries) = root else { return false };
    if entries.iter().any(|(k, v)| k == "Entities" && matches!(v, Tag::List(l) if !l.is_empty())) {
        return true;
    }
    entries
        .iter()
        .find(|(k, _)| k == "Level")
        .and_then(|(_, v)| match v { Tag::Compound(lf) => Some(lf), _ => None })
        .is_some_and(|lf| lf.iter().any(|(k, v)| k == "Entities" && matches!(v, Tag::List(l) if !l.is_empty())))
}

fn take_nonempty_chunk_entities(root: &mut Tag) -> Option<Vec<Tag>> {
    let Tag::Compound(entries) = root else { return None };
    if let Some(pos) = entries.iter().position(|(k, v)| k == "Entities" && matches!(v, Tag::List(l) if !l.is_empty())) {
        if let (_, Tag::List(list)) = entries.remove(pos) {
            return Some(list);
        }
    }
    if let Some((_, Tag::Compound(lf))) = entries.iter_mut().find(|(k, _)| k == "Level") {
        if let Some(pos) = lf.iter().position(|(k, v)| k == "Entities" && matches!(v, Tag::List(l) if !l.is_empty())) {
            if let (_, Tag::List(list)) = lf.remove(pos) {
                return Some(list);
            }
        }
    }
    None
}

fn migrate_pre_1_17_chunk_entities(
    world_dir: &Path,
    default_ver: i32,
    report: &mut UpgradeReport,
) -> std::io::Result<()> {
    let wdir_s = world_dir.to_string_lossy().into_owned();
    for dim in DimensionId::ALL {
        let region_dir = world_dir.join(dim.storage_subpath()).join("region");
        let Ok(rd) = fs::read_dir(&region_dir) else { continue };
        let mcas: Vec<(i32, i32)> = rd
            .flatten()
            .filter_map(|e| e.file_name().to_str().and_then(parse_mca_coords))
            .collect();
        if mcas.is_empty() {
            continue;
        }
        let chunk_store = AnvilStore::open_dim(&wdir_s, dim);
        let ent_store = AnvilStore::open_entities_dim(&wdir_s, dim);
        let mut wrote_any = false;
        for (rx, rz) in mcas {
            for lz in 0..32i32 {
                for lx in 0..32i32 {
                    let cp = ChunkPos::new(rx * 32 + lx, rz * 32 + lz);
                    let Some(mut chunk_tag) = chunk_store.load_raw_nbt(cp) else { continue };
                    if !has_nonempty_chunk_entities(&chunk_tag) || ent_store.load_raw_nbt(cp).is_some() {
                        continue;
                    }
                    let Some(mut entities) = take_nonempty_chunk_entities(&mut chunk_tag) else { continue };
                    let chunk_ver = match DataFixers::data_version(&chunk_tag) {
                        0 => default_ver,
                        v => v,
                    };
                    for ent in &mut entities {
                        upgrade_entity_nbt(ent, chunk_ver, 0);
                    }
                    chunk_store.save_raw_nbt(cp, &chunk_tag)?;
                    let ent_chunk = Tag::compound()
                        .with("DataVersion", Tag::Int(DATA_VERSION_26_3))
                        .with("Position", Tag::IntArray(vec![cp.x, cp.z]))
                        .with("Entities", Tag::List(entities));
                    ent_store.save_raw_nbt(cp, &ent_chunk)?;
                    report.entity_chunks_upgraded += 1;
                    wrote_any = true;
                }
            }
        }
        if wrote_any {
            chunk_store.flush();
            ent_store.flush();
        }
    }
    Ok(())
}

/// Vanilla 26.3 `WorldUpgrader`: runs `FileFixerUpper` + upgrades all `.mca` region,
/// entity, and POI files across all dimensions to `DATA_VERSION_26_3 = 5023`.
pub struct WorldUpgrader;

impl WorldUpgrader {
    /// Upgrades an entire world directory (layout + `level.dat` + all `.mca` chunks/entities/POIs).
    pub fn upgrade_world(world_dir: &Path, erase_cache: bool) -> std::io::Result<UpgradeReport> {
        let mut report = FileFixerUpper::migrate_world_dir(world_dir)?;
        let wdir_s = world_dir.to_string_lossy().into_owned();
        for dim in DimensionId::ALL {
            let chunk_store = AnvilStore::open_dim(&wdir_s, dim);
            let region_dir = world_dir.join(dim.storage_subpath()).join("region");
            upgrade_mca_folder(&region_dir, &chunk_store, |tag| DataFixers::upgrade_chunk_nbt(tag, erase_cache), &mut report.chunks_upgraded, &mut report.chunks_skipped)?;

            let ent_store = AnvilStore::open_entities_dim(&wdir_s, dim);
            let ent_dir = world_dir.join(dim.storage_subpath()).join("entities");
            let mut ent_skip = 0usize;
            upgrade_mca_folder(&ent_dir, &ent_store, DataFixers::upgrade_entity_chunk_nbt, &mut report.entity_chunks_upgraded, &mut ent_skip)?;

            let poi_store = AnvilStore::open_poi_dim(&wdir_s, dim);
            let poi_dir = world_dir.join(dim.storage_subpath()).join("poi");
            let mut poi_skip = 0usize;
            upgrade_mca_folder(&poi_dir, &poi_store, DataFixers::upgrade_poi_chunk_nbt, &mut report.poi_chunks_upgraded, &mut poi_skip)?;
        }
        Ok(report)
    }
}

fn parse_mca_coords(name: &str) -> Option<(i32, i32)> {
    let rest = name.strip_prefix("r.")?.strip_suffix(".mca")?;
    let (rx, rz) = rest.split_once('.')?;
    Some((rx.parse().ok()?, rz.parse().ok()?))
}

fn upgrade_mca_folder(
    dir: &Path,
    store: &AnvilStore,
    mut fix: impl FnMut(&mut Tag) -> bool,
    upgraded: &mut usize,
    skipped: &mut usize,
) -> std::io::Result<()> {
    let Ok(entries) = fs::read_dir(dir) else { return Ok(()) };
    for entry in entries.flatten() {
        let Some(fname) = entry.file_name().to_str().map(ToOwned::to_owned) else { continue };
        let Some((rx, rz)) = parse_mca_coords(&fname) else { continue };
        for lz in 0..32i32 {
            for lx in 0..32i32 {
                let cp = ChunkPos::new(rx * 32 + lx, rz * 32 + lz);
                let Some(mut tag) = store.load_raw_nbt(cp) else { continue };
                if fix(&mut tag) {
                    store.save_raw_nbt(cp, &tag)?;
                    *upgraded += 1;
                } else {
                    *skipped += 1;
                }
            }
        }
    }
    store.flush();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;

    #[test]
    fn upgrades_legacy_1_20_world_layout_chunk_palettes_items_and_data_version() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-upgrader-120-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("region")).unwrap();
        fs::create_dir_all(dir.join("data")).unwrap();
        fs::create_dir_all(dir.join("playerdata")).unwrap();

        // 1. Write a legacy 1.20.1 `level.dat` (`DataVersion = 3465`, classic fields).
        let legacy_level = Tag::compound().with(
            "Data",
            Tag::compound()
                .with("DataVersion", Tag::Int(3465))
                .with("LevelName", Tag::String("OldWorld120".into()))
                .with("RandomSeed", Tag::Long(998877))
                .with("SpawnX", Tag::Int(12))
                .with("SpawnY", Tag::Int(68))
                .with("SpawnZ", Tag::Int(-4))
                .with("Time", Tag::Long(5000))
                .with("DayTime", Tag::Long(1234))
                .with("raining", Tag::Byte(1))
                .with("rainTime", Tag::Int(4321))
                .with("Difficulty", Tag::Byte(3)),
        );
        let mut raw = Vec::new();
        legacy_level.write_named(&mut raw, "");
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&raw).unwrap();
        fs::write(dir.join("level.dat"), enc.finish().unwrap()).unwrap();

        // 2. Write a legacy 1.20.1 chunk in `<world>/region/r.0.0.mca` with `minecraft:grass` palette
        //    and a chest block entity holding a pre-1.20.5 `minecraft:scute` with `tag.Damage`.
        let legacy_chunk = Tag::compound()
            .with("DataVersion", Tag::Int(3465))
            .with("xPos", Tag::Int(0))
            .with("zPos", Tag::Int(0))
            .with("yPos", Tag::Int(-4))
            .with("Status", Tag::String("minecraft:noise".into()))
            .with(
                "sections",
                Tag::List(vec![Tag::compound()
                    .with("Y", Tag::Byte(4))
                    .with(
                        "block_states",
                        Tag::compound().with(
                            "palette",
                            Tag::List(vec![Tag::compound().with("Name", Tag::String("minecraft:grass".into()))]),
                        ),
                    )]),
            )
            .with(
                "block_entities",
                Tag::List(vec![Tag::compound()
                    .with("id", Tag::String("minecraft:chest".into()))
                    .with("x", Tag::Int(1))
                    .with("y", Tag::Int(64))
                    .with("z", Tag::Int(1))
                    .with(
                        "Items",
                        Tag::List(vec![Tag::compound()
                            .with("id", Tag::String("minecraft:scute".into()))
                            .with("Count", Tag::Byte(3))
                            .with("tag", Tag::compound().with("Damage", Tag::Int(5)))]),
                    )]),
            );
        // Save into legacy `<world>/region/r.0.0.mca` using AnvilStore::open_raw_dir or open_dim on legacy folder.
        let legacy_store = AnvilStore::open_region_dir(dir.join("region"));
        legacy_store.save_raw_nbt(ChunkPos::new(0, 0), &legacy_chunk).unwrap();
        legacy_store.flush();
        drop(legacy_store);

        // 3. Run full Vanilla 26.3 `WorldUpgrader::upgrade_world`!
        let report = WorldUpgrader::upgrade_world(&dir, false).expect("upgrade world");
        assert_eq!(report.source_version, 3465);
        assert_eq!(report.target_version, DATA_VERSION_26_3);
        assert!(report.saved_data_extracted);
        assert_eq!(report.chunks_upgraded, 1);

        // Verify directory layout migrated to 26.3 (`dimensions/minecraft/overworld/region`, `players/data`).
        assert!(dir.join("dimensions/minecraft/overworld/region/r.0.0.mca").is_file());
        assert!(dir.join("players/data").is_dir());
        assert!(dir.join("data/minecraft/weather.dat").is_file());
        assert!(dir.join("data/minecraft/world_gen_settings.dat").is_file());

        // Verify `level.dat` updated to DataVersion 5023 with version_history `[3465, 5023]`.
        let meta = LevelMeta::load(&dir.to_string_lossy()).expect("load upgraded level.dat");
        assert_eq!(meta.seed, Some(998877));
        assert_eq!(meta.spawn, Some((12, 68, -4)));
        assert!(meta.version_history.contains(&3465));
        assert_eq!(meta.version_history.last().copied(), Some(DATA_VERSION_26_3));

        // Verify upgraded chunk NBT has `DataVersion = 5023`, `Status = minecraft:terrain`,
        // `minecraft:short_grass`, `minecraft:turtle_scute`, `count = 3`, `components.minecraft:damage = 5`!
        let upgraded_store = AnvilStore::open_dim(&dir.to_string_lossy(), DimensionId::Overworld);
        let chunk_nbt = upgraded_store.load_raw_nbt(ChunkPos::new(0, 0)).expect("load upgraded chunk");
        assert_eq!(DataFixers::data_version(&chunk_nbt), DATA_VERSION_26_3);
        assert_eq!(chunk_nbt.get("Status"), Some(&Tag::String("minecraft:terrain".into())));
        let pal0 = chunk_nbt
            .get("sections")
            .and_then(|t| match t { Tag::List(l) => l.first(), _ => None })
            .and_then(|s| s.get("block_states"))
            .and_then(|b| b.get("palette"))
            .and_then(|p| match p { Tag::List(l) => l.first(), _ => None });
        assert_eq!(pal0, Some(&Tag::String("minecraft:short_grass".into())));

        let item0 = chunk_nbt
            .get("block_entities")
            .and_then(|t| match t { Tag::List(l) => l.first(), _ => None })
            .and_then(|b| b.get("Items"))
            .and_then(|p| match p { Tag::List(l) => l.first(), _ => None })
            .expect("item0");
        assert_eq!(item0.get("id"), Some(&Tag::String("minecraft:turtle_scute".into())));
        assert_eq!(item0.get("count"), Some(&Tag::Int(3)));
        assert_eq!(
            item0.get("components").and_then(|c| c.get("minecraft:damage")),
            Some(&Tag::Int(5))
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgrades_enchantment_lists_chain_explorer_maps_and_auto_upgrades_in_anvil_import() {
        rine_data::init();
        // 1. Enchantments list -> flat map + sweeping -> sweeping_edge + explorer maps + chain -> iron_chain.
        let mut sword = Tag::compound()
            .with("id", Tag::String("minecraft:chain".into()))
            .with("Count", Tag::Byte(2))
            .with(
                "tag",
                Tag::compound()
                    .with("RepairCost", Tag::Int(7))
                    .with(
                        "Enchantments",
                        Tag::List(vec![Tag::compound()
                            .with("id", Tag::String("minecraft:sweeping".into()))
                            .with("lvl", Tag::Short(3))]),
                    ),
            );
        upgrade_item_stack_nbt(&mut sword, 3465);
        assert_eq!(sword.get("id"), Some(&Tag::String("minecraft:iron_chain".into())));
        assert_eq!(sword.get("count"), Some(&Tag::Int(2)));
        assert_eq!(
            sword.get("components").and_then(|c| c.get("minecraft:repair_cost")),
            Some(&Tag::Int(7))
        );
        assert_eq!(
            sword
                .get("components")
                .and_then(|c| c.get("minecraft:enchantments"))
                .and_then(|e| e.get("minecraft:sweeping_edge")),
            Some(&Tag::Int(3))
        );
        assert_eq!(DataFixers::fix_item_id("minecraft:ocean_explorer_map", 5000), "minecraft:ocean_monument_map");

        // 2. Anvil `import_chunk_nbt` auto-upgrades pre-26.3 chunks (`minecraft:chain` -> `minecraft:iron_chain`,
        //    void `SkyLight` sections, `blending_data.{densities, biomes}`, `PostProcessing`, `UpgradeData`).
        let legacy_chunk = Tag::compound()
            .with("DataVersion", Tag::Int(4000))
            .with("xPos", Tag::Int(0))
            .with("zPos", Tag::Int(0))
            .with("yPos", Tag::Int(-4))
            .with("Status", Tag::String("minecraft:full".into()))
            .with("isLightOn", Tag::Byte(1))
            .with(
                "sections",
                Tag::List(vec![
                    Tag::compound()
                        .with("Y", Tag::Byte(-5))
                        .with("SkyLight", Tag::ByteArray(vec![0x77i8; 2048])),
                    Tag::compound()
                        .with("Y", Tag::Byte(4))
                        .with(
                            "block_states",
                            Tag::compound().with(
                                "palette",
                                Tag::List(vec![Tag::compound().with("Name", Tag::String("minecraft:chain".into()))]),
                            ),
                        )
                        .with("SkyLight", Tag::ByteArray(vec![-1i8; 2048])),
                    Tag::compound()
                        .with("Y", Tag::Byte(20))
                        .with("SkyLight", Tag::ByteArray(vec![-1i8; 2048])),
                ]),
            )
            .with(
                "blending_data",
                Tag::compound()
                    .with("min_section", Tag::Int(-4))
                    .with("max_section", Tag::Int(20))
                    .with("densities", Tag::List(vec![Tag::List(vec![Tag::Double(0.25), Tag::Double(-0.5)])]))
                    .with("biomes", Tag::List(vec![Tag::List(vec![Tag::String("minecraft:plains".into())])])),
            )
            .with("PostProcessing", Tag::List(vec![Tag::List(vec![Tag::Short(42)])]))
            .with("UpgradeData", Tag::compound().with("Sides", Tag::Byte(1)));

        let chunk = crate::anvil::import_chunk_nbt(ChunkPos::new(0, 0), &legacy_chunk).expect("import upgraded chunk");
        let iron_chain = rine_data::get().blocks.default_state("minecraft:iron_chain");
        assert_eq!(chunk.get(0, 64, 0), iron_chain, "legacy minecraft:chain upgraded on load");
        assert!(chunk.sky_light_below.is_some());
        assert!(chunk.sky_light_above.is_some());
        let bd = chunk.blending_data.as_ref().expect("blending_data preserved");
        assert_eq!(bd.densities[0].as_deref(), Some(&[0.25, -0.5][..]));
        assert_eq!(bd.biomes[0].as_deref(), Some(&["minecraft:plains".to_string()][..]));
        let exported = crate::anvil::export_chunk_nbt(&chunk);
        assert!(exported.get("PostProcessing").is_some());
        assert!(exported.get("UpgradeData").is_some());
        let round = crate::anvil::import_chunk_nbt(ChunkPos::new(0, 0), &exported).expect("re-import");
        assert_eq!(round.blending_data, chunk.blending_data);
        assert_eq!(round.post_processing, chunk.post_processing);
        assert_eq!(round.upgrade_data, chunk.upgrade_data);
        assert!(round.sky_light_below.is_some());
        assert!(round.sky_light_above.is_some());
    }
}
