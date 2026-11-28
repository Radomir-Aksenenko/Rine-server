//! Vanilla 26.3 and classic Java `level.dat` / `data/minecraft/*.dat` world metadata loader.
//!
//! Reads world seed, spawn coordinates/rotation, day time, game time, gamemode,
//! and level name from vanilla worlds without panicking or mutating existing files.

use flate2::read::GzDecoder;
use rine_protocol::nbt::read::read_named_with;
use rine_protocol::nbt::{Accounter, Tag};
use rine_protocol::Reader;
use std::io::Read;
use std::path::Path;

const MAX_META_NBT: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct LevelMeta {
    pub seed: Option<i64>,
    pub spawn: Option<(i32, i32, i32)>,
    pub spawn_yaw: f32,
    pub spawn_pitch: f32,
    pub day_time: Option<i64>,
    pub game_time: Option<i64>,
    pub gamemode: Option<u8>,
    pub level_name: Option<String>,
}

impl LevelMeta {
    /// Loads world metadata from vanilla `level.dat`, `data/minecraft/world_gen_settings.dat`,
    /// and `data/minecraft/world_clocks.dat` if present under `world_dir`.
    pub fn load(world_dir: &str) -> Option<Self> {
        let root_dir = Path::new(world_dir);
        let level_path = root_dir.join("level.dat");
        let wgs_path = root_dir.join("data").join("minecraft").join("world_gen_settings.dat");
        let clocks_path = root_dir.join("data").join("minecraft").join("world_clocks.dat");

        if !level_path.is_file() && !wgs_path.is_file() && !clocks_path.is_file() {
            return None;
        }

        let mut meta = Self::default();
        let mut any = false;

        if let Some(level_root) = read_nbt_file(&level_path) {
            any = true;
            let data = level_root.get("Data").unwrap_or(&level_root);
            if let Some(t) = long_field(data, "Time") {
                meta.game_time = Some(t);
            }
            if let Some(dt) = long_field(data, "DayTime") {
                meta.day_time = Some(dt);
            }
            if let Some(gm) = int_field(data, "GameType") {
                if (0..=3).contains(&gm) {
                    meta.gamemode = Some(gm as u8);
                }
            }
            if let Some(Tag::String(name)) = data.get("LevelName") {
                meta.level_name = Some(name.clone());
            }

            // Vanilla 26.3 spawn (`LevelData.RespawnData`: `{ dimension, pos: int[3], yaw, pitch }`).
            if let Some(sp) = data.get("spawn") {
                let overworld_ok = match sp.get("dimension") {
                    Some(Tag::String(dim)) => dim == "minecraft:overworld" || dim == "overworld",
                    None => true,
                    _ => false,
                };
                if overworld_ok {
                    if let Some(Tag::IntArray(pos)) = sp.get("pos") {
                        if pos.len() >= 3 {
                            meta.spawn = Some((pos[0], pos[1], pos[2]));
                            meta.spawn_yaw = float_field(sp, "yaw").unwrap_or(0.0);
                            meta.spawn_pitch = float_field(sp, "pitch").unwrap_or(0.0);
                        }
                    }
                }
            } else if let (Some(sx), Some(sy), Some(sz)) = (int_field(data, "SpawnX"), int_field(data, "SpawnY"), int_field(data, "SpawnZ")) {
                meta.spawn = Some((sx, sy, sz));
                meta.spawn_yaw = float_field(data, "SpawnAngle").unwrap_or(0.0);
            }

            if let Some(seed) = data
                .get("WorldGenSettings")
                .and_then(|w| long_field(w, "seed"))
                .or_else(|| long_field(data, "RandomSeed"))
            {
                meta.seed = Some(seed);
            }
        }

        // Vanilla 26.3 split saved data: `data/minecraft/world_gen_settings.dat` -> `data.seed`.
        if let Some(wgs_root) = read_nbt_file(&wgs_path) {
            any = true;
            if let Some(seed) = wgs_root.get("data").and_then(|d| long_field(d, "seed")).or_else(|| long_field(&wgs_root, "seed")) {
                meta.seed = Some(seed);
            }
        }

        // Vanilla 26.3 split saved data: `data/minecraft/world_clocks.dat` -> `data."minecraft:overworld".total_ticks`.
        if let Some(clocks_root) = read_nbt_file(&clocks_path) {
            any = true;
            let data = clocks_root.get("data").unwrap_or(&clocks_root);
            if let Some(ov) = data.get("minecraft:overworld").or_else(|| data.get("overworld")) {
                if let Some(ticks) = long_field(ov, "total_ticks") {
                    meta.day_time = Some(ticks);
                }
            }
        }

        if any { Some(meta) } else { None }
    }
}

fn read_nbt_file(path: &Path) -> Option<Tag> {
    let bytes = std::fs::read(path).ok()?;
    let raw = if bytes.len() >= 2 && bytes[0] == 0x1F && bytes[1] == 0x8B {
        let mut out = Vec::with_capacity(bytes.len() * 2);
        GzDecoder::new(bytes.as_slice())
            .take(MAX_META_NBT as u64 + 1)
            .read_to_end(&mut out)
            .ok()?;
        if out.len() > MAX_META_NBT {
            return None;
        }
        out
    } else {
        if bytes.len() > MAX_META_NBT {
            return None;
        }
        bytes
    };
    let mut r = Reader::new(&raw);
    let mut acc = Accounter::new(Accounter::UNCOMPRESSED_QUOTA);
    let (_, root) = read_named_with(&mut r, &mut acc).ok()??;
    Some(root)
}

#[inline]
fn int_field(t: &Tag, k: &str) -> Option<i32> {
    match t.get(k)? {
        Tag::Int(v) => Some(*v),
        Tag::Byte(v) => Some(i32::from(*v)),
        Tag::Short(v) => Some(i32::from(*v)),
        Tag::Long(v) => Some(*v as i32),
        _ => None,
    }
}

#[inline]
fn long_field(t: &Tag, k: &str) -> Option<i64> {
    match t.get(k)? {
        Tag::Long(v) => Some(*v),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Byte(v) => Some(i64::from(*v)),
        _ => None,
    }
}

#[inline]
fn float_field(t: &Tag, k: &str) -> Option<f32> {
    match t.get(k)? {
        Tag::Float(v) => Some(*v),
        Tag::Double(v) => Some(*v as f32),
        Tag::Int(v) => Some(*v as f32),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rine-level-{tag}-{}-{nanos}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_gz_nbt(path: &Path, tag: &Tag) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut raw = Vec::new();
        tag.write_named(&mut raw, "");
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&raw).unwrap();
        std::fs::write(path, enc.finish().unwrap()).unwrap();
    }

    #[test]
    fn loads_real_vanilla_26_3_world_metadata() {
        let wdir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("vanilla-data")
            .join("run")
            .join("world");
        if !wdir.is_dir() {
            return;
        }
        let meta = LevelMeta::load(&wdir.to_string_lossy()).expect("expected vanilla 26.3 level metadata");
        assert!(meta.seed.is_some(), "expected seed from world_gen_settings.dat");
        assert!(meta.spawn.is_some(), "expected spawn from level.dat");
        assert!(meta.day_time.is_some(), "expected day_time from world_clocks.dat");
        assert!(meta.game_time.is_some(), "expected Time from level.dat");
    }

    #[test]
    fn loads_classic_pre_26_3_level_dat_and_handles_missing_safely() {
        let missing = temp_dir("missing");
        assert!(LevelMeta::load(&missing.to_string_lossy()).is_none());

        let dir = temp_dir("classic");
        let level_tag = Tag::compound().with(
            "Data",
            Tag::compound()
                .with("SpawnX", Tag::Int(123))
                .with("SpawnY", Tag::Int(71))
                .with("SpawnZ", Tag::Int(-45))
                .with("SpawnAngle", Tag::Float(90.0))
                .with("Time", Tag::Long(5000))
                .with("DayTime", Tag::Long(12345))
                .with("GameType", Tag::Int(1))
                .with("LevelName", Tag::String("ClassicTest".into()))
                .with("WorldGenSettings", Tag::compound().with("seed", Tag::Long(-987654321))),
        );
        write_gz_nbt(&dir.join("level.dat"), &level_tag);

        let meta = LevelMeta::load(&dir.to_string_lossy()).expect("classic level.dat should load");
        assert_eq!(meta.seed, Some(-987654321));
        assert_eq!(meta.spawn, Some((123, 71, -45)));
        assert_eq!(meta.spawn_yaw, 90.0);
        assert_eq!(meta.day_time, Some(12345));
        assert_eq!(meta.game_time, Some(5000));
        assert_eq!(meta.gamemode, Some(1));
        assert_eq!(meta.level_name.as_deref(), Some("ClassicTest"));

        // Corrupt level.dat must return None cleanly.
        let corrupt = temp_dir("corrupt");
        std::fs::write(corrupt.join("level.dat"), b"not-valid-nbt").unwrap();
        assert!(LevelMeta::load(&corrupt.to_string_lossy()).is_none());

        let _ = std::fs::remove_dir_all(&missing);
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&corrupt);
    }
}
