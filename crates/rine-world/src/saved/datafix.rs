//! Vanilla 26.3 World Migration & DataFixer pipeline (`DataFixers`, `FileFixerUpper`,
//! `DimensionStorageFileFix`, `LevelDatToSavedDataFileFix`, `PlayerStorageFileFix`,
//! `WorldUpgrader` -> `DATA_VERSION_26_3 = 5023`).
//!
//! Matches `Paper-26.3/.../util/{datafix,filefix,worldupdate}/`.

use crate::anvil::{AnvilStore, DATA_VERSION_26_3};
use crate::chunk::ChunkPos;
use crate::dim::DimensionId;
use crate::level::{LevelMeta, WorldSavedData, DATA_VERSION};
use rine_protocol::nbt::Tag;
use std::fs;
use std::path::Path;

/// Vanilla 26.1+ `FileFixerUpper.FILE_FIXER_INTRODUCTION_VERSION`.
pub const FILE_FIXER_INTRODUCTION_VERSION: i32 = 4772;
/// DataVersion for Minecraft 1.20.3 (`grass` -> `short_grass`).
pub const DATA_VERSION_1_20_3: i32 = 3698;
/// DataVersion for Minecraft 1.20.5 (Item `tag` -> `components`, `scute` -> `turtle_scute`).
pub const DATA_VERSION_1_20_5: i32 = 3837;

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
        match tag.get("DataVersion") {
            Some(Tag::Int(v)) => *v,
            Some(Tag::Compound(_)) => 0,
            _ => match tag.get("Data").and_then(|d| d.get("DataVersion")) {
                Some(Tag::Int(v)) => *v,
                _ => 0,
            },
        }
    }

    /// True if `data_version` requires upgrading to `DATA_VERSION_26_3`.
    #[inline]
    pub const fn needs_upgrade(data_version: i32) -> bool {
        data_version < DATA_VERSION_26_3
    }

    /// Renames pre-26.3 block ids to their Vanilla 26.3 canonical ids.
    pub fn fix_block_id(id: &str, from_version: i32) -> &str {
        if from_version < DATA_VERSION_1_20_3 && (id == "minecraft:grass" || id == "grass") {
            return "minecraft:short_grass";
        }
        id
    }

    /// Renames pre-26.3 item ids to their Vanilla 26.3 canonical ids.
    pub fn fix_item_id(id: &str, from_version: i32) -> &str {
        if from_version < DATA_VERSION_1_20_3 && (id == "minecraft:grass" || id == "grass") {
            return "minecraft:short_grass";
        }
        if from_version < DATA_VERSION_1_20_5 && (id == "minecraft:scute" || id == "scute") {
            return "minecraft:turtle_scute";
        }
        id
    }

    /// Upgrades a Chunk NBT compound (`DataFixTypes.CHUNK`) from `from_version` to `DATA_VERSION_26_3`.
    /// Returns `true` if any migration was applied.
    pub fn upgrade_chunk_nbt(root: &mut Tag, erase_cache: bool) -> bool {
        let from_ver = Self::data_version(root);
        if from_ver >= DATA_VERSION_26_3 && !erase_cache {
            return false;
        }
        // 1. Pre-1.18 `Level` wrapper flattening -> flat 1.18+ chunk schema.
        if let Tag::Compound(entries) = root {
            if let Some(pos) = entries.iter().position(|(k, _)| k == "Level") {
                if let (_, Tag::Compound(level_fields)) = entries.remove(pos) {
                    for (k, v) in level_fields {
                        let mapped_k = match k.as_str() {
                            "Sections" => "sections".to_string(),
                            "TileEntities" => "block_entities".to_string(),
                            "TileTicks" => "block_ticks".to_string(),
                            "LiquidTicks" => "fluid_ticks".to_string(),
                            "Structures" => "structures".to_string(),
                            _ => k,
                        };
                        if !entries.iter().any(|(ek, _)| ek == &mapped_k) {
                            entries.push((mapped_k, v));
                        }
                    }
                }
            }
        }

        // 2. Normalize `Status` (`noise`/`surface`/`carvers`/`liquid_carvers` -> `minecraft:terrain`).
        if let Tag::Compound(entries) = root {
            for (k, v) in entries.iter_mut() {
                if k == "Status" {
                    if let Tag::String(s) = v {
                        let short = s.strip_prefix("minecraft:").unwrap_or(s.as_str());
                        match short {
                            "noise" | "surface" | "carvers" | "liquid_carvers" | "protochunk" => {
                                *s = "minecraft:terrain".to_string();
                            }
                            "postprocessed" => *s = "minecraft:full".to_string(),
                            other if !s.contains(':') => *s = format!("minecraft:{other}"),
                            _ => {}
                        }
                    }
                }
            }

            // 3. Upgrade block palettes in `sections`: `{Name, Properties}` -> 26.3 `{id, properties}` / bare string + block renames.
            if let Some((_, Tag::List(sections))) = entries.iter_mut().find(|(k, _)| k == "sections") {
                for sec in sections.iter_mut() {
                    if let Tag::Compound(sec_fields) = sec {
                        if let Some((_, Tag::Compound(bs_fields))) = sec_fields.iter_mut().find(|(k, _)| k == "block_states") {
                            if let Some((_, Tag::List(pal))) = bs_fields.iter_mut().find(|(k, _)| k == "palette") {
                                for entry in pal.iter_mut() {
                                    upgrade_palette_entry(entry, from_ver);
                                }
                            }
                        }
                        if erase_cache {
                            sec_fields.retain(|(k, _)| k != "BlockLight" && k != "SkyLight");
                        }
                    }
                }
            }

            // 4. Upgrade item stacks inside `block_entities` (`Items` lists).
            if let Some((_, Tag::List(bes))) = entries.iter_mut().find(|(k, _)| k == "block_entities") {
                for be in bes.iter_mut() {
                    if let Tag::Compound(be_fields) = be {
                        if let Some((_, Tag::List(items))) = be_fields.iter_mut().find(|(k, _)| k == "Items") {
                            for item in items.iter_mut() {
                                upgrade_item_stack_nbt(item, from_ver);
                            }
                        }
                    }
                }
            }

            if erase_cache {
                entries.retain(|(k, _)| k != "Heightmaps" && k != "isLightOn");
            }
            set_int_field(entries, "DataVersion", DATA_VERSION_26_3);
        }
        true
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
                    if let Tag::Compound(ef) = ent {
                        if let Some((_, item)) = ef.iter_mut().find(|(k, _)| k == "Item") {
                            upgrade_item_stack_nbt(item, from_ver);
                        }
                        if let Some((_, Tag::List(inv))) = ef.iter_mut().find(|(k, _)| k == "Inventory" || k == "Items") {
                            for it in inv.iter_mut() {
                                upgrade_item_stack_nbt(it, from_ver);
                            }
                        }
                    }
                }
            }
            set_int_field(entries, "DataVersion", DATA_VERSION_26_3);
        }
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

fn upgrade_palette_entry(entry: &mut Tag, from_ver: i32) {
    match entry {
        Tag::String(s) => {
            let fixed = DataFixers::fix_block_id(s, from_ver);
            if fixed != s.as_str() {
                *s = fixed.to_string();
            }
        }
        Tag::Compound(fields) => {
            let mut id_val: Option<String> = None;
            let mut props_val: Option<Tag> = None;
            for (k, v) in fields.drain(..) {
                match k.as_str() {
                    "Name" | "id" => {
                        if let Tag::String(s) = v {
                            id_val = Some(DataFixers::fix_block_id(&s, from_ver).to_string());
                        }
                    }
                    "Properties" | "properties" => {
                        if matches!(&v, Tag::Compound(p) if !p.is_empty()) {
                            props_val = Some(v);
                        }
                    }
                    _ => {}
                }
            }
            let Some(id) = id_val else { return };
            match props_val {
                Some(props) => {
                    fields.push(("id".to_string(), Tag::String(id)));
                    fields.push(("properties".to_string(), props));
                }
                None => {
                    *entry = Tag::String(id);
                }
            }
        }
        _ => {}
    }
}

/// Migrates a pre-1.20.5 item stack (`tag: {Damage, Unbreakable, Enchantments, display: {Name}}`)
/// to 1.20.5–26.3 `components` schema (`ItemStackComponentizationFix`).
pub fn upgrade_item_stack_nbt(stack: &mut Tag, from_ver: i32) {
    let Tag::Compound(fields) = stack else { return };
    for (k, v) in fields.iter_mut() {
        if k == "id" {
            if let Tag::String(s) = v {
                let fixed = DataFixers::fix_item_id(s, from_ver);
                if fixed != s.as_str() {
                    *s = fixed.to_string();
                }
            }
        }
    }
    // Rename legacy `Count` (byte) -> `count` (int).
    if let Some(pos) = fields.iter().position(|(k, _)| k == "Count") {
        let count_i32 = match &fields[pos].1 {
            Tag::Byte(b) => i32::from(*b),
            Tag::Int(i) => *i,
            Tag::Short(s) => i32::from(*s),
            _ => 1,
        };
        fields.remove(pos);
        if !fields.iter().any(|(k, _)| k == "count") {
            fields.push(("count".to_string(), Tag::Int(count_i32.max(1))));
        }
    }
    // Migrate legacy `tag` compound into `components`.
    if from_ver < DATA_VERSION_1_20_5 {
        if let Some(pos) = fields.iter().position(|(k, _)| k == "tag") {
            if let (_, Tag::Compound(legacy)) = fields.remove(pos) {
                let mut comps = Vec::new();
                for (lk, lv) in legacy {
                    match lk.as_str() {
                        "Damage" => comps.push(("minecraft:damage".to_string(), lv)),
                        "CustomModelData" => comps.push(("minecraft:custom_model_data".to_string(), lv)),
                        "Unbreakable" => {
                            if matches!(lv, Tag::Byte(b) if b != 0) || matches!(lv, Tag::Int(i) if i != 0) {
                                comps.push(("minecraft:unbreakable".to_string(), Tag::compound()));
                            }
                        }
                        "display" => {
                            if let Tag::Compound(disp) = lv {
                                for (dk, dv) in disp {
                                    if dk == "Name" {
                                        comps.push(("minecraft:custom_name".to_string(), dv));
                                    } else if dk == "Lore" {
                                        comps.push(("minecraft:lore".to_string(), dv));
                                    }
                                }
                            }
                        }
                        "Enchantments" => comps.push(("minecraft:enchantments".to_string(), lv)),
                        _ => {}
                    }
                }
                if !comps.is_empty() && !fields.iter().any(|(k, _)| k == "components") {
                    fields.push(("components".to_string(), Tag::Compound(comps)));
                }
            }
        }
    }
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
        Ok(report)
    }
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
}
