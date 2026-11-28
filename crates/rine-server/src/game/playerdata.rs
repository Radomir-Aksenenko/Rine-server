//! Player data: position, rotation, gamemode, health, hunger, held slot,
//! inventory, ender chest and respawn point, in the vanilla 26.3 file
//! `<world_dir>/players/data/<uuid>.dat` (gzip NBT, `Player` /
//! `ServerPlayer.addAdditionalSaveData` keys) with the previous file kept as
//! `<uuid>.dat_old` (`PlayerDataStorage.save`, `Util.safeReplaceFile`).
//! Reading falls back to `.dat_old`, then to the JSON files older Rine builds
//! wrote (`<world_dir>/playerdata/<uuid>.json`), so no inventory is lost.
//! Experience is not modelled yet.
//!
//! Writes are atomic (temp file, then rename) and run on the rayon pool, so
//! the tick never waits on disk. A process-wide pending map holds the newest
//! snapshot per player until its file is in place: a rejoin right after a
//! leave reads that snapshot, and a write only renames over the file while it
//! is still the newest one for its player, so an older write can't win.

use super::items;
use crate::game::cmd::commands::world::Respawn;
use super::player::{max_stack, Player};
use crate::stack::Stack;
use super::Game;
use ahash::{AHashMap, AHashSet};
use parking_lot::{Mutex, MutexGuard};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use rine_protocol::nbt::Tag;
use std::time::{Duration, Instant};
use uuid::Uuid;

const VERSION: u32 = 1;
/// Inventory slots in window-0 numbering.
const SLOTS: usize = 46;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerData {
    pub version: u32,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub gamemode: u8,
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    /// Hunger exhaustion accumulated since the last food drop.
    pub exhaustion: f32,
    pub held: u8,
    /// Non-empty inventory slots only.
    pub slots: Vec<SlotData>,
    /// Item on the cursor when the player left.
    pub cursor: Option<ItemData>,
    /// Ender chest contents (`EnderItems`), non-empty slots only.
    pub ender: Vec<SlotData>,
    /// Respawn point, as the vanilla `respawn` compound (`RespawnConfig`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub respawn: Option<RespawnData>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SlotData {
    pub slot: u8,
    #[serde(flatten)]
    pub item: ItemData,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ItemData {
    /// Registry name, e.g. `minecraft:iron_pickaxe`.
    pub id: String,
    pub count: i32,
    #[serde(skip_serializing_if = "is_zero")]
    pub damage: u16,
}

fn is_zero(v: &u16) -> bool {
    *v == 0
}

fn is_false(v: &bool) -> bool {
    !*v
}

/// `RespawnData` + `forced` of `RespawnConfig`: `dimension`, `pos`, `yaw`, `pitch`, `forced`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RespawnData {
    pub dimension: String,
    pub pos: [i32; 3],
    pub yaw: f32,
    pub pitch: f32,
    #[serde(skip_serializing_if = "is_false")]
    pub forced: bool,
}

impl ItemData {
    fn of(s: &Stack) -> Self {
        Self { id: items::info(s.item).map(|i| i.name.clone()).unwrap_or_default(), count: s.count, damage: s.damage }
    }

    /// `None` for names this server does not know.
    fn stack(&self) -> Option<Stack> {
        let id = items::id(&self.id)?;
        Some(Stack::damaged(id, self.count.clamp(1, max_stack(id)), self.damage))
    }
}

impl PlayerData {
    /// Snapshot of `p` on the game thread. `exhaustion` comes from survival.
    pub fn capture(p: &Player, exhaustion: f32) -> Self {
        let slots = p
            .inv
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, s)| SlotData { slot: i as u8, item: ItemData::of(s) })
            .collect();
        Self {
            version: VERSION,
            respawn: p.respawn.map(|r| RespawnData { dimension: "minecraft:overworld".into(), pos: r.pos, yaw: r.yaw, pitch: r.pitch, forced: r.forced }),
            pos: p.pos,
            yaw: p.yaw,
            pitch: p.pitch,
            gamemode: p.gamemode,
            health: p.health,
            food: p.food,
            saturation: p.saturation,
            exhaustion,
            held: p.held,
            slots,
            cursor: (!p.inv.cursor.is_empty()).then(|| ItemData::of(&p.inv.cursor)),
            ender: super::containers::ender_items(p.uuid)
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.is_empty())
                .map(|(i, s)| SlotData { slot: i as u8, item: ItemData::of(s) })
                .collect(),
        }
    }
}

/// Puts saved state onto a freshly constructed player. The caller sends the
/// packets afterwards, so the client sees the restored inventory and position.
/// Health 0 (died offline) comes back as full health.
pub fn apply(p: &mut Player, d: &PlayerData) {
    // a player who logged out dead comes back at the spawn point (kept from Player::new)
    if d.health > 0.0 {
        p.pos = d.pos;
        p.sent_pos = d.pos;
        p.fall_distance = 0.0;
        p.yaw = d.yaw;
        p.pitch = d.pitch;
    }
    p.respawn = d.respawn.as_ref().map(|r| Respawn { pos: r.pos, yaw: r.yaw, pitch: r.pitch, forced: r.forced });
    p.gamemode = d.gamemode;
    p.health = if d.health > 0.0 { d.health.min(20.0) } else { 20.0 };
    p.food = d.food.clamp(0, 20);
    p.saturation = d.saturation.clamp(0.0, 20.0);
    p.held = d.held.min(8);
    for s in &d.slots {
        let i = s.slot as usize;
        if i >= SLOTS {
            continue;
        }
        match s.item.stack() {
            Some(st) => p.inv.slots[i] = st,
            None => tracing::warn!("playerdata {}: unknown item {}", p.name, s.item.id),
        }
    }
    p.inv.cursor = d.cursor.as_ref().and_then(|c| c.stack()).unwrap_or(Stack::EMPTY);
    let mut ender = vec![Stack::EMPTY; 27];
    for s in &d.ender {
        if let (Some(st), true) = (s.item.stack(), (s.slot as usize) < 27) {
            ender[s.slot as usize] = st;
        }
    }
    super::containers::set_ender(p.uuid, ender);
}

struct Pending {
    gen: u64,
    data: Arc<PlayerData>,
}

fn pending() -> MutexGuard<'static, AHashMap<Uuid, Pending>> {
    static P: OnceLock<Mutex<AHashMap<Uuid, Pending>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(AHashMap::new())).lock()
}

fn ensure_dir(dir: &Path) -> std::io::Result<()> {
    static DIRS: OnceLock<Mutex<AHashSet<PathBuf>>> = OnceLock::new();
    let mut set = DIRS.get_or_init(|| Mutex::new(AHashSet::new())).lock();
    if set.contains(dir) {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    set.insert(dir.to_path_buf());
    Ok(())
}

static GEN: AtomicU64 = AtomicU64::new(1);
/// Writes handed to rayon and not finished yet.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

fn file_of(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("players").join("data").join(format!("{uuid}.dat"))
}

fn legacy_file_of(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("playerdata").join(format!("{uuid}.json"))
}

/// In-flight async save snapshot for `uuid`, if any (zero disk I/O).
pub fn read_pending(uuid: Uuid) -> Option<PlayerData> {
    pending().get(&uuid).map(|p| (*p.data).clone())
}

/// Saved state for `uuid`, if any: `.dat`, else `.dat_old`, else the legacy
/// JSON. An unreadable `.dat` is copied aside (`backup`, `_corrupted_`).
pub fn read(world_dir: &str, uuid: Uuid) -> Option<PlayerData> {
    if let Some(d) = read_pending(uuid) {
        return Some(d);
    }
    let path = file_of(world_dir, uuid);
    for (i, f) in [path.clone(), path.with_extension("dat_old")].iter().enumerate() {
        match rine_protocol::nbt::io::read_file_compressed(f) {
            Ok(t) => return Some(from_nbt(&t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                tracing::warn!("playerdata {} is unreadable ({e})", f.display());
                if i == 0 {
                    let _ = fs::copy(f, path.with_extension(format!("dat_corrupted_{}", Uuid::new_v4().simple())));
                }
            }
        }
    }
    let legacy = legacy_file_of(world_dir, uuid);
    let text = fs::read_to_string(&legacy).ok()?;
    match serde_json::from_str::<PlayerData>(&text) {
        Ok(d) => Some(d),
        Err(e) => {
            tracing::warn!("playerdata {} is unreadable ({e}), moved aside", legacy.display());
            let _ = fs::rename(&legacy, legacy.with_extension("json.bad"));
            None
        }
    }
}

/// `SharedConstants` data version of 26.3, as vanilla writes `DataVersion`.
const DATA_VERSION: i32 = 5023;

/// Window-0 slot of a vanilla inventory index (0-8 hotbar, 9-35 main).
fn window_slot(vanilla: usize) -> usize {
    if vanilla < 9 {
        36 + vanilla
    } else {
        vanilla
    }
}

/// `equipment` keys (`EquipmentSlot` names) and their window-0 slots.
const EQUIPMENT: [(&str, usize); 5] = [("head", 5), ("chest", 6), ("legs", 7), ("feet", 8), ("offhand", 45)];

fn item_nbt(d: &ItemData) -> Option<Tag> {
    d.stack().map(|s| s.to_nbt())
}

fn item_of(t: &Tag) -> Option<ItemData> {
    Stack::from_nbt(t).map(|s| ItemData::of(&s))
}

/// The player's saved NBT with the keys of `Player.addAdditionalSaveData`
/// and its parents that Rine models. The item on the cursor goes back into
/// the inventory, as when the inventory menu closes (`placeItemBackInInventory`).
pub fn to_nbt(uuid: Uuid, d: &PlayerData) -> Tag {
    let mut main: Vec<(u8, Tag)> = Vec::with_capacity(d.slots.len());
    let mut equipment = Tag::compound();
    let mut used = [false; SLOTS];
    for s in &d.slots {
        let i = s.slot as usize;
        let Some(item) = item_nbt(&s.item) else { continue };
        if i >= SLOTS {
            continue;
        }
        used[i] = true;
        if let Some((name, _)) = EQUIPMENT.iter().find(|(_, w)| *w == i) {
            equipment.put(name, item);
        } else if (9..45).contains(&i) {
            let vanilla = if i >= 36 { i - 36 } else { i };
            main.push((vanilla as u8, item));
        }
    }
    if let Some(item) = d.cursor.as_ref().and_then(item_nbt) {
        // first free hotbar slot, then main inventory (Inventory.getFreeSlot)
        if let Some(v) = (0..36usize).find(|&v| !used[window_slot(v)]) {
            main.push((v as u8, item));
        }
    }
    main.sort_by_key(|(v, _)| *v);
    let slotted = |v: Vec<(u8, Tag)>| {
        Tag::List(
            v.into_iter()
                .map(|(slot, item)| {
                    let mut c = item;
                    c.put("Slot", Tag::Byte(slot as i8));
                    c
                })
                .collect(),
        )
    };
    let ender: Vec<(u8, Tag)> = d.ender.iter().filter_map(|s| Some((s.slot, item_nbt(&s.item)?))).collect();
    let gm = d.gamemode;
    let mut t = Tag::compound()
        .with("DataVersion", Tag::Int(DATA_VERSION))
        .with("Pos", Tag::doubles(&d.pos))
        .with("Motion", Tag::doubles(&[0.0; 3]))
        .with("Rotation", Tag::floats(&[d.yaw, d.pitch]))
        .with("fall_distance", Tag::Double(0.0))
        // remainingFireTicks starts at -getFireImmuneTicks() (20 for players)
        .with("Fire", Tag::Short(-20))
        .with("Air", Tag::Short(300))
        .with("OnGround", Tag::bool(false))
        .with("Invulnerable", Tag::bool(false))
        .with("PortalCooldown", Tag::Int(0))
        .with("UUID", rine_protocol::nbt::uuid_tag(uuid))
        .with("Health", Tag::Float(d.health))
        .with("foodLevel", Tag::Int(d.food))
        .with("foodSaturationLevel", Tag::Float(d.saturation))
        .with("foodExhaustionLevel", Tag::Float(d.exhaustion))
        .with("foodTickTimer", Tag::Int(0))
        .with("playerGameType", Tag::Int(i32::from(gm)))
        .with("SelectedItemSlot", Tag::Int(i32::from(d.held)))
        .with("Inventory", slotted(main))
        .with("EnderItems", slotted(ender))
        .with(
            "abilities",
            Tag::compound()
                .with("flying", Tag::bool(gm == 3))
                .with("invulnerable", Tag::bool(gm == 1 || gm == 3))
                .with("mayfly", Tag::bool(gm == 1 || gm == 3))
                .with("instabuild", Tag::bool(gm == 1))
                .with("mayBuild", Tag::bool(gm != 2))
                .with("flySpeed", Tag::Float(0.05))
                .with("walkSpeed", Tag::Float(0.1)),
        )
        .with("Dimension", Tag::String("minecraft:overworld".into()));
    if !equipment.entries().is_empty() {
        t.put("equipment", equipment);
    }
    if let Some(r) = &d.respawn {
        let mut c = Tag::compound()
            .with("dimension", Tag::String(r.dimension.clone()))
            .with("pos", Tag::IntArray(r.pos.to_vec()))
            .with("yaw", Tag::Float(r.yaw))
            .with("pitch", Tag::Float(r.pitch));
        if r.forced {
            c.put("forced", Tag::bool(true));
        }
        t.put("respawn", c);
    }
    t
}

/// `Player.readAdditionalSaveData` for the modelled keys.
pub fn from_nbt(t: &Tag) -> PlayerData {
    let pos = t.get_doubles::<3>("Pos").unwrap_or([0.0; 3]);
    let rot = t.get_floats::<2>("Rotation").unwrap_or([0.0; 2]);
    let mut slots = Vec::new();
    for e in t.get_list("Inventory") {
        let v = (e.get_byte_or("Slot", 0) as u8) as usize;
        if v < 36 {
            if let Some(item) = item_of(e) {
                slots.push(SlotData { slot: window_slot(v) as u8, item });
            }
        }
    }
    if let Some(eq) = t.get_compound("equipment") {
        for (name, w) in EQUIPMENT {
            if let Some(item) = eq.get(name).and_then(item_of) {
                slots.push(SlotData { slot: w as u8, item });
            }
        }
    }
    let ender = t
        .get_list("EnderItems")
        .iter()
        .filter_map(|e| Some(SlotData { slot: e.get_byte_or("Slot", 0) as u8, item: item_of(e)? }))
        .filter(|s| s.slot < 27)
        .collect();
    let respawn = t.get_compound("respawn").and_then(|r| {
        let p = match r.get("pos")? {
            Tag::IntArray(v) if v.len() == 3 => [v[0], v[1], v[2]],
            _ => return None,
        };
        Some(RespawnData {
            dimension: r.get_str("dimension").unwrap_or("minecraft:overworld").to_string(),
            pos: p,
            yaw: r.get_float_or("yaw", 0.0),
            pitch: r.get_float_or("pitch", 0.0),
            forced: r.get_bool_or("forced", false),
        })
    });
    PlayerData {
        version: VERSION,
        pos,
        yaw: rot[0],
        pitch: rot[1],
        gamemode: t.get_int_or("playerGameType", 0).clamp(0, 3) as u8,
        health: t.get_float_or("Health", 20.0),
        food: t.get_int_or("foodLevel", 20),
        saturation: t.get_float_or("foodSaturationLevel", 5.0),
        exhaustion: t.get_float_or("foodExhaustionLevel", 0.0),
        held: t.get_int_or("SelectedItemSlot", 0).clamp(0, 8) as u8,
        slots,
        cursor: None,
        ender,
        respawn,
    }
}

/// Queues a save of `data` for `uuid`. `sync` writes on this thread (shutdown).
fn store(world_dir: &str, uuid: Uuid, data: PlayerData, sync: bool) {
    let gen = GEN.fetch_add(1, Ordering::Relaxed);
    let data = Arc::new(data);
    pending().insert(uuid, Pending { gen, data: data.clone() });
    let path = file_of(world_dir, uuid);
    if sync {
        write_job(&path, uuid, gen, &data);
    } else {
        IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
        super::world::spawn_background(move || {
            write_job(&path, uuid, gen, &data);
            IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

fn write_job(path: &Path, uuid: Uuid, gen: u64, data: &PlayerData) {
    let bytes = match rine_protocol::nbt::io::write_compressed(&to_nbt(uuid, data)) {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!("playerdata {uuid}: cannot encode: {e}");
            return;
        }
    };
    let Some(dir) = path.parent() else { return };
    let tmp = dir.join(format!("{uuid}.{gen}.tmp"));
    let written = (|| -> std::io::Result<()> {
        ensure_dir(dir)?;
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&bytes)?;
        f.sync_data()?;
        Ok(())
    })();
    if let Err(e) = written {
        tracing::warn!("playerdata {uuid}: cannot write {}: {e}", tmp.display());
        let _ = fs::remove_file(&tmp);
        return;
    }
    // check and rename under the lock: only the newest snapshot may land
    let mut m = pending();
    if matches!(m.get(&uuid), Some(p) if p.gen == gen) {
        // Util.safeReplaceFile: the previous file becomes .dat_old
        let _ = fs::rename(path, path.with_extension("dat_old"));
        match fs::rename(&tmp, path) {
            Ok(()) => {
                m.remove(&uuid);
            }
            Err(e) => {
                tracing::warn!("playerdata {uuid}: cannot replace {}: {e}", path.display());
                let _ = fs::remove_file(&tmp);
            }
        }
    } else {
        let _ = fs::remove_file(&tmp);
    }
}

/// Saves one player. `exhaustion` is the survival value for its slot.
pub fn save_player(world_dir: &str, p: &Player, exhaustion: f32, sync: bool) {
    store(world_dir, p.uuid, PlayerData::capture(p, exhaustion), sync);
}

/// Saves every online player (periodic save and shutdown).
pub fn save_all(g: &Game, sync: bool) {
    let dir = &g.shared.config.world_dir;
    for p in g.players.iter().flatten() {
        let exh = super::survival::exhaustion_of(p.slot, p.eid);
        save_player(dir, p, exh, sync);
    }
}

/// Waits (at most 10 s) until the queued background writes have finished.
pub fn flush() {
    let until = Instant::now() + Duration::from_secs(10);
    while IN_FLIGHT.load(Ordering::SeqCst) > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_data_round_trips_damage_and_skips_zero() {
        let d = ItemData { id: "minecraft:iron_pickaxe".into(), count: 1, damage: 0 };
        let text = serde_json::to_string(&d).unwrap();
        assert!(!text.contains("damage"), "{text}");
        let back: ItemData = serde_json::from_str(r#"{"id":"minecraft:iron_pickaxe","count":1,"damage":37,"future":true}"#).unwrap();
        assert_eq!(back.damage, 37);
    }

    #[test]
    fn synchronous_save_lands_on_disk_and_reads_back() {
        rine_data::init();
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("playerdata-test-{}", Uuid::new_v4()));
        let dir = root.to_string_lossy().to_string();
        let uuid = Uuid::new_v4();
        let mut d = PlayerData { gamemode: 1, held: 3, health: 12.5, ..Default::default() };
        d.slots.push(SlotData { slot: 39, item: ItemData { id: "minecraft:iron_pickaxe".into(), count: 1, damage: 9 } });
        store(&dir, uuid, d, true);
        // the pending map must not be the source of this read
        pending().remove(&uuid);
        let back = read(&dir, uuid).expect("saved file");
        assert_eq!(back.gamemode, 1);
        assert_eq!(back.held, 3);
        assert_eq!(back.slots[0].slot, 39);
        assert_eq!(back.slots[0].item.damage, 9);
        assert_eq!(back.slots[0].item.stack().unwrap().damage, 9);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn respawn_point_keeps_vanilla_field_names_and_skips_forced_when_false() {
        let d = PlayerData { respawn: Some(RespawnData { dimension: "minecraft:overworld".into(), pos: [10, 64, -3], yaw: 90.0, pitch: 0.0, forced: false }), ..Default::default() };
        let text = serde_json::to_string(&d).unwrap();
        assert!(text.contains(r#""respawn":{"dimension":"minecraft:overworld","pos":[10,64,-3],"yaw":90.0,"pitch":0.0}"#), "{text}");
        let back: PlayerData = serde_json::from_str(&text).unwrap();
        let r = back.respawn.unwrap();
        assert_eq!((r.pos, r.forced), ([10, 64, -3], false));
        // a point without the field is none
        let none: PlayerData = serde_json::from_str("{}").unwrap();
        assert!(none.respawn.is_none());
        assert!(!serde_json::to_string(&none).unwrap().contains("respawn"));
    }

    #[test]
    fn nbt_round_trip_maps_slots_equipment_and_cursor() {
        rine_data::init();
        let uuid = Uuid::new_v4();
        let pick = ItemData { id: "minecraft:iron_pickaxe".into(), count: 1, damage: 9 };
        let mut d = PlayerData { gamemode: 1, held: 2, health: 12.5, food: 17, pos: [1.5, 64.0, -3.0], yaw: 90.0, ..Default::default() };
        for slot in [36u8, 9, 5, 45] {
            d.slots.push(SlotData { slot, item: pick.clone() });
        }
        d.cursor = Some(ItemData { id: "minecraft:stone".into(), count: 3, damage: 0 });
        d.respawn = Some(RespawnData { dimension: "minecraft:overworld".into(), pos: [1, 2, 3], yaw: 0.0, pitch: 0.0, forced: false });
        let t = to_nbt(uuid, &d);
        let inv = t.get_list("Inventory");
        // hotbar 36 -> vanilla 0, main 9 stays 9, cursor into the first free slot (vanilla 1)
        let slots: Vec<i8> = inv.iter().map(|e| e.get_byte_or("Slot", -1)).collect();
        assert_eq!(slots, vec![0, 1, 9]);
        assert!(t.get_compound("equipment").is_some_and(|e| e.get("head").is_some() && e.get("offhand").is_some()));
        let back = from_nbt(&t);
        let mut got: Vec<u8> = back.slots.iter().map(|s| s.slot).collect();
        got.sort();
        assert_eq!(got, vec![5, 9, 36, 37, 45]);
        assert_eq!((back.gamemode, back.held, back.food, back.yaw), (1, 2, 17, 90.0));
        assert_eq!(back.respawn.unwrap().pos, [1, 2, 3]);
        assert_eq!(back.slots.iter().find(|s| s.slot == 36).unwrap().item.damage, 9);
    }

    #[test]
    fn reads_a_vanilla_player_file_and_falls_back_to_legacy_json() {
        rine_data::init();
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vanilla-data/run/world/players/data");
        if let Some(f) = fs::read_dir(&dir).ok().and_then(|mut r| r.find_map(|e| e.ok().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "dat")))) {
            let d = from_nbt(&rine_protocol::nbt::io::read_file_compressed(&f).unwrap());
            assert!(d.health > 0.0 && d.food >= 0, "{}", f.display());
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("playerdata-legacy-{}", Uuid::new_v4()));
        let world = root.to_string_lossy().to_string();
        let uuid = Uuid::new_v4();
        fs::create_dir_all(root.join("playerdata")).unwrap();
        fs::write(legacy_file_of(&world, uuid), r#"{"gamemode":2,"held":4}"#).unwrap();
        let d = read(&world, uuid).expect("legacy json");
        assert_eq!((d.gamemode, d.held), (2, 4));
        // the next save writes the vanilla file, which then wins over the JSON
        store(&world, uuid, PlayerData { gamemode: 1, ..d }, true);
        pending().remove(&uuid);
        assert!(file_of(&world, uuid).exists());
        assert_eq!(read(&world, uuid).unwrap().gamemode, 1);
        store(&world, uuid, PlayerData { gamemode: 3, ..Default::default() }, true);
        pending().remove(&uuid);
        assert!(file_of(&world, uuid).with_extension("dat_old").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let d: PlayerData = serde_json::from_str(r#"{"gamemode":1}"#).unwrap();
        assert_eq!(d.gamemode, 1);
        assert!(d.slots.is_empty());
        assert!(d.cursor.is_none());
    }
}
