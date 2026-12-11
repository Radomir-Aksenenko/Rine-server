//! Player data persistence: position, rotation, gamemode, health, hunger, held slot,
//! inventory, ender chest and respawn point, in the vanilla 26.3 file
//! `<world_dir>/players/data/<uuid>.dat` (gzip NBT, `Player` /
//! `ServerPlayer.addAdditionalSaveData` keys) with the previous file kept as
//! `<uuid>.dat_old` (`PlayerDataStorage.save`, `Util.safeReplaceFile`).
//! Reading falls back to `.dat_old`, then to the JSON files older Rine builds
//! wrote (`<world_dir>/playerdata/<uuid>.json`), so no inventory is lost.
//!
//! Pure storage layer below `net` and `game`: holds serializable snapshots and
//! atomic disk I/O with an in-flight pending map, without depending on `Player`
//! or `Game`.

use crate::stack::Stack;
use ahash::{AHashMap, AHashSet};
use parking_lot::{Mutex, MutexGuard};
use rine_protocol::nbt::Tag;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const VERSION: u32 = 1;
/// Inventory slots in window-0 numbering.
pub const SLOTS: usize = 46;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerData {
    pub version: u32,
    pub pos: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub gamemode: u8,
    /// Vanilla `previousPlayerGameType`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_gamemode: Option<u8>,
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    /// Hunger exhaustion accumulated since the last food drop.
    pub exhaustion: f32,
    /// Vanilla `foodTickTimer` (`FoodData.tickTimer`).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub food_tick_timer: i32,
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
    /// Vanilla `XpLevel`, `XpP`, `XpTotal`.
    pub xp_level: i32,
    pub xp_progress: f32,
    pub xp_total: i32,
    /// Vanilla `XpSeed` (`Player.enchantmentSeed`).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub xp_seed: i32,
    /// Vanilla `AbsorptionAmount`.
    pub absorption: f32,
    /// Vanilla `Fire` (`remainingFireTicks`; <= 0 when not burning).
    pub fire_ticks: i16,
    /// Vanilla `Air` (`Entity.DATA_AIR_SUPPLY_ID`, default `300`).
    #[serde(default = "default_air")]
    pub air: i16,
    /// Vanilla `fall_distance` (`Entity.fallDistance`).
    #[serde(default)]
    pub fall_distance: f64,
    /// Vanilla `Motion` (`Entity.deltaMovement`).
    #[serde(default)]
    pub motion: [f64; 3],
    /// Vanilla `OnGround`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub on_ground: bool,
    /// Vanilla `Score` (`Player.DATA_SCORE_ID`).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub score: i32,
    /// Vanilla `PortalCooldown` (`Entity.portalCooldown`).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub portal_cooldown: i32,
    /// Vanilla `abilities` (`Abilities.Packed`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub abilities: Option<AbilitiesData>,
    /// Vanilla `LastDeathLocation` (`GlobalPos`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_death_location: Option<GlobalPosData>,
    /// Vanilla `entered_nether_pos` (`Vec3`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entered_nether_pos: Option<[f64; 3]>,
    /// Vanilla `warden_spawn_tracker` (`WardenSpawnTracker`).
    #[serde(default)]
    pub warden_spawn_tracker: WardenSpawnTrackerData,
    /// Vanilla `SleepTimer` (`Player.sleepCounter`).
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub sleep_timer: i16,
    /// Vanilla `HurtTime` (`LivingEntity.hurtTime`).
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub hurt_time: i16,
    /// Vanilla `DeathTime` (`LivingEntity.deathTime`).
    #[serde(default, skip_serializing_if = "is_zero_i16")]
    pub death_time: i16,
    /// Vanilla `HurtByTimestamp` (`LivingEntity.lastHurtByMobTimestamp`).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub hurt_by_timestamp: i32,
    /// Vanilla `current_explosion_impact_pos` / `last_explosion_impact_pos` (`Player.currentImpulseImpactPos`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_explosion_impact_pos: Option<[f64; 3]>,
    /// Vanilla `spawn_extra_particles_on_fall` (`Player.spawnExtraParticlesOnFall`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub spawn_extra_particles_on_fall: bool,
    /// Vanilla `raid_omen_position` (`ServerPlayer.raidOmenPosition`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raid_omen_position: Option<[i32; 3]>,
    /// Vanilla `TicksFrozen` (`Entity.DATA_TICKS_FROZEN`, `0..=140`).
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub ticks_frozen: i32,
    /// Vanilla `active_effects` (`MobEffectInstance`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<EffectData>,
    /// Vanilla `Dimension` (`minecraft:overworld`, `minecraft:the_nether`, `minecraft:the_end`).
    #[serde(default = "default_overworld_dim")]
    pub dimension: String,
    /// Vanilla `seenCredits`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub seen_credits: bool,
    /// Vanilla `attributes` (`AttributeInstance.Packed.LIST_CODEC`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<AttributeData>,
    /// Vanilla `recipeBook` (`ServerRecipeBook.Packed.CODEC`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_book: Option<RecipeBookData>,
    /// Vanilla `RootVehicle` (`Attach` UUID + `Entity` NBT compound).
    #[serde(skip)]
    pub root_vehicle: Option<RootVehicleData>,
    /// Vanilla `ShoulderEntityLeft` NBT compound.
    #[serde(skip)]
    pub shoulder_left: Option<Tag>,
    /// Vanilla `ShoulderEntityRight` NBT compound.
    #[serde(skip)]
    pub shoulder_right: Option<Tag>,
}

impl Default for PlayerData {
    fn default() -> Self {
        Self {
            version: 0,
            pos: [0.0; 3],
            yaw: 0.0,
            pitch: 0.0,
            gamemode: 0,
            previous_gamemode: None,
            health: 0.0,
            food: 0,
            saturation: 0.0,
            exhaustion: 0.0,
            food_tick_timer: 0,
            held: 0,
            slots: Vec::new(),
            cursor: None,
            ender: Vec::new(),
            respawn: None,
            xp_level: 0,
            xp_progress: 0.0,
            xp_total: 0,
            xp_seed: 0,
            absorption: 0.0,
            fire_ticks: 0,
            air: default_air(),
            fall_distance: 0.0,
            motion: [0.0; 3],
            on_ground: false,
            score: 0,
            portal_cooldown: 0,
            abilities: None,
            last_death_location: None,
            entered_nether_pos: None,
            warden_spawn_tracker: WardenSpawnTrackerData::default(),
            sleep_timer: 0,
            hurt_time: 0,
            death_time: 0,
            hurt_by_timestamp: 0,
            last_explosion_impact_pos: None,
            spawn_extra_particles_on_fall: false,
            raid_omen_position: None,
            ticks_frozen: 0,
            effects: Vec::new(),
            dimension: default_overworld_dim(),
            seen_credits: false,
            attributes: Vec::new(),
            recipe_book: None,
            root_vehicle: None,
            shoulder_left: None,
            shoulder_right: None,
        }
    }
}

/// Vanilla `AttributeModifier` (`id`, `amount`, `operation`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AttrModData {
    pub id: String,
    pub amount: f64,
    /// `0 = add_value`, `1 = add_multiplied_base`, `2 = add_multiplied_total`.
    pub op: u8,
}

impl Default for AttrModData {
    fn default() -> Self {
        Self { id: String::new(), amount: 0.0, op: 0 }
    }
}

/// Vanilla `AttributeInstance.Packed` (`attributes` list entry).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AttributeData {
    pub id: String,
    pub base: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modifiers: Vec<AttrModData>,
}

/// Vanilla `ServerRecipeBook.Packed` (`recipeBook` compound).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecipeBookData {
    pub recipes: Vec<String>,
    pub to_be_displayed: Vec<String>,
    pub gui_open: bool,
    pub filtering_craftable: bool,
    pub furnace_gui_open: bool,
    pub furnace_filtering_craftable: bool,
    pub blast_furnace_gui_open: bool,
    pub blast_furnace_filtering_craftable: bool,
    pub smoker_gui_open: bool,
    pub smoker_filtering_craftable: bool,
}

/// Vanilla `RootVehicle` (`Attach` UUID int[4] + `Entity` NBT compound).
#[derive(Clone, Debug, PartialEq)]
pub struct RootVehicleData {
    pub attach: [i32; 4],
    pub entity: Tag,
}

/// Vanilla `Abilities.Packed` (`abilities` compound in player NBT).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AbilitiesData {
    pub flying: bool,
    pub invulnerable: bool,
    pub may_fly: bool,
    pub instabuild: bool,
    pub may_build: bool,
    pub fly_speed: f32,
    pub walk_speed: f32,
}

impl Default for AbilitiesData {
    fn default() -> Self {
        Self {
            flying: false,
            invulnerable: false,
            may_fly: false,
            instabuild: false,
            may_build: true,
            fly_speed: 0.05,
            walk_speed: 0.1,
        }
    }
}

impl AbilitiesData {
    pub fn for_gamemode(gm: u8) -> Self {
        Self {
            flying: gm == 3,
            invulnerable: gm == 1 || gm == 3,
            may_fly: gm == 1 || gm == 3,
            instabuild: gm == 1,
            may_build: gm != 2 && gm != 3,
            fly_speed: 0.05,
            walk_speed: 0.1,
        }
    }
}

/// Vanilla `GlobalPos` (`LastDeathLocation`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlobalPosData {
    pub dimension: String,
    pub pos: [i32; 3],
}

impl Default for GlobalPosData {
    fn default() -> Self {
        Self { dimension: default_overworld_dim(), pos: [0; 3] }
    }
}

/// Vanilla `WardenSpawnTracker` (`warden_spawn_tracker` compound).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WardenSpawnTrackerData {
    pub ticks_since_last_warning: i32,
    pub warning_level: i32,
    pub cooldown_ticks: i32,
}

fn default_air() -> i16 {
    300
}

fn default_overworld_dim() -> String {
    "minecraft:overworld".to_string()
}

fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}

fn is_zero_i16(v: &i16) -> bool {
    *v == 0
}

/// Serializable `MobEffectInstance` (`active_effects` list entry).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectData {
    pub id: String,
    pub amplifier: i32,
    pub duration: i32,
    pub ambient: bool,
    pub show_particles: bool,
    pub show_icon: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden_effect: Option<Box<EffectData>>,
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
    /// Full component patch persisted via vanilla NBT `<uuid>.dat`.
    #[serde(skip)]
    pub patch: Option<Arc<crate::components::ComponentPatch>>,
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
    pub fn of(s: &Stack) -> Self {
        let id = rine_data::get().items.get(s.item).map(|i| i.name.clone()).unwrap_or_default();
        Self { id, count: s.count, damage: s.damage, patch: s.patch.clone() }
    }

    /// `None` for names this server does not know.
    pub fn stack(&self) -> Option<Stack> {
        let info = rine_data::get().items.by_name(&self.id)?;
        let max = info.max_stack;
        Some(Stack {
            item: info.id,
            count: self.count.clamp(1, max),
            damage: self.damage,
            patch: self.patch.clone(),
        })
    }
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
/// Writes handed to background workers and not finished yet.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

fn file_of(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("players").join("data").join(format!("{uuid}.dat"))
}

fn legacy_dat_file_of(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("playerdata").join(format!("{uuid}.dat"))
}

fn legacy_file_of(world_dir: &str, uuid: Uuid) -> PathBuf {
    Path::new(world_dir).join("playerdata").join(format!("{uuid}.json"))
}

/// In-flight async save snapshot for `uuid`, if any (zero disk I/O).
pub fn read_pending(uuid: Uuid) -> Option<PlayerData> {
    pending().get(&uuid).map(|p| (*p.data).clone())
}

/// Saved state for `uuid`, if any: 26.3 `players/data/<uuid>.dat` / `.dat_old`,
/// else classic pre-26.3 `playerdata/<uuid>.dat` / `.dat_old`, else legacy Rine JSON.
/// Pre-26.3 NBT files are upgraded via `DataFixers::upgrade_player_nbt` on load.
/// An unreadable primary `.dat` is copied aside (`_corrupted_`).
pub fn read(world_dir: &str, uuid: Uuid) -> Option<PlayerData> {
    if let Some(d) = read_pending(uuid) {
        return Some(d);
    }
    let path = file_of(world_dir, uuid);
    let legacy_dat = legacy_dat_file_of(world_dir, uuid);
    let candidates = [
        (&path, true),
        (&path.with_extension("dat_old"), false),
        (&legacy_dat, true),
        (&legacy_dat.with_extension("dat_old"), false),
    ];
    for (f, backup_on_err) in candidates {
        match rine_protocol::nbt::io::read_file_compressed(f) {
            Ok(mut t) => {
                rine_world::saved::datafix::DataFixers::upgrade_player_nbt(&mut t);
                return Some(from_nbt_upgraded(&t));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => {
                tracing::warn!("playerdata {} is unreadable ({e})", f.display());
                if backup_on_err {
                    let _ = fs::copy(f, f.with_extension(format!("dat_corrupted_{}", Uuid::new_v4().simple())));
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

fn effect_to_nbt(e: &EffectData, depth: u8) -> Tag {
    let mut c = Tag::compound()
        .with("id", Tag::String(e.id.clone()))
        .with("amplifier", Tag::Byte(e.amplifier.clamp(0, 255) as i8))
        .with("duration", Tag::Int(e.duration))
        .with("ambient", Tag::bool(e.ambient))
        .with("show_particles", Tag::bool(e.show_particles))
        .with("show_icon", Tag::bool(e.show_icon));
    if depth < 16 {
        if let Some(h) = &e.hidden_effect {
            c.put("hidden_effect", effect_to_nbt(h, depth + 1));
        }
    }
    c
}

fn effect_from_nbt(e: &Tag, parent_id: Option<&str>, depth: u8) -> Option<EffectData> {
    let id = e.get_str("id").or(parent_id)?.to_string();
    let duration = e.get_int_or("duration", 0);
    if duration == 0 {
        return None;
    }
    let show_particles = e.get_bool_or("show_particles", true);
    let hidden_effect = if depth < 16 {
        e.get_compound("hidden_effect")
            .and_then(|h| effect_from_nbt(h, Some(&id), depth + 1))
            .map(Box::new)
    } else {
        None
    };
    Some(EffectData {
        id,
        amplifier: (e.get_byte_or("amplifier", 0) as u8) as i32,
        duration,
        ambient: e.get_bool_or("ambient", false),
        show_particles,
        show_icon: e.get_bool_or("show_icon", show_particles),
        hidden_effect,
    })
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
    let ab = d.abilities.unwrap_or_else(|| AbilitiesData::for_gamemode(gm));
    let mut t = Tag::compound()
        .with("DataVersion", Tag::Int(DATA_VERSION))
        .with("Pos", Tag::doubles(&d.pos))
        .with("Motion", Tag::doubles(&d.motion))
        .with("Rotation", Tag::floats(&[d.yaw, d.pitch]))
        .with("fall_distance", Tag::Double(d.fall_distance))
        // remainingFireTicks starts at -getFireImmuneTicks() (20 for players)
        .with("Fire", Tag::Short(if d.fire_ticks > 0 { d.fire_ticks } else { -20 }))
        .with("Air", Tag::Short(d.air))
        .with("OnGround", Tag::bool(d.on_ground))
        .with("Invulnerable", Tag::bool(false))
        .with("PortalCooldown", Tag::Int(d.portal_cooldown.max(0)))
        .with("UUID", rine_protocol::nbt::uuid_tag(uuid))
        .with("Health", Tag::Float(d.health))
        .with("HurtTime", Tag::Short(d.hurt_time))
        .with("DeathTime", Tag::Short(d.death_time))
        .with("SleepTimer", Tag::Short(d.sleep_timer))
        .with("AbsorptionAmount", Tag::Float(d.absorption.max(0.0)))
        .with("FallFlying", Tag::bool(false))
        .with("current_impulse_context_reset_grace_time", Tag::Int(0))
        .with("Brain", Tag::compound().with("memories", Tag::compound()))
        .with("spawn_extra_particles_on_fall", Tag::bool(d.spawn_extra_particles_on_fall))
        .with("post_effects", Tag::List(Vec::new()))
        .with("Score", Tag::Int(d.score))
        .with("XpLevel", Tag::Int(d.xp_level))
        .with("XpP", Tag::Float(d.xp_progress))
        .with("XpTotal", Tag::Int(d.xp_total))
        .with("XpSeed", Tag::Int(d.xp_seed))
        .with("foodLevel", Tag::Int(d.food))
        .with("foodSaturationLevel", Tag::Float(d.saturation))
        .with("foodExhaustionLevel", Tag::Float(d.exhaustion))
        .with("foodTickTimer", Tag::Int(d.food_tick_timer.max(0)))
        .with("playerGameType", Tag::Int(i32::from(gm)))
        .with("SelectedItemSlot", Tag::Int(i32::from(d.held)))
        .with("Inventory", slotted(main))
        .with("EnderItems", slotted(ender))
        .with(
            "abilities",
            Tag::compound()
                .with("flying", Tag::bool(ab.flying || gm == 3))
                .with("invulnerable", Tag::bool(ab.invulnerable))
                .with("mayfly", Tag::bool(ab.may_fly))
                .with("instabuild", Tag::bool(ab.instabuild))
                .with("mayBuild", Tag::bool(ab.may_build))
                .with("flySpeed", Tag::Float(ab.fly_speed))
                .with("walkSpeed", Tag::Float(ab.walk_speed)),
        )
        .with(
            "warden_spawn_tracker",
            Tag::compound()
                .with("ticks_since_last_warning", Tag::Int(d.warden_spawn_tracker.ticks_since_last_warning.max(0)))
                .with("warning_level", Tag::Int(d.warden_spawn_tracker.warning_level.clamp(0, 4)))
                .with("cooldown_ticks", Tag::Int(d.warden_spawn_tracker.cooldown_ticks.max(0))),
        )
        .with("seenCredits", Tag::bool(d.seen_credits))
        .with("Dimension", Tag::String(if d.dimension.is_empty() { "minecraft:overworld".into() } else { d.dimension.clone() }));
    if let Some(prev) = d.previous_gamemode {
        t.put("previousPlayerGameType", Tag::Int(i32::from(prev.min(3))));
    }
    if let Some(death) = &d.last_death_location {
        t.put(
            "LastDeathLocation",
            Tag::compound()
                .with("dimension", Tag::String(death.dimension.clone()))
                .with("pos", Tag::IntArray(death.pos.to_vec())),
        );
    }
    if let Some(ep) = d.entered_nether_pos {
        t.put("entered_nether_pos", Tag::doubles(&ep));
    }
    if let Some(imp) = d.last_explosion_impact_pos {
        t.put("current_explosion_impact_pos", Tag::doubles(&imp));
    }
    if d.hurt_by_timestamp != 0 {
        t.put("HurtByTimestamp", Tag::Int(d.hurt_by_timestamp));
    }
    if let Some(rp) = d.raid_omen_position {
        t.put("raid_omen_position", Tag::IntArray(rp.to_vec()));
    }
    if d.ticks_frozen > 0 {
        t = t.with("TicksFrozen", Tag::Int(d.ticks_frozen));
    }
    if !equipment.entries().is_empty() {
        t.put("equipment", equipment);
    }
    if !d.effects.is_empty() {
        let fx_list: Vec<Tag> = d.effects.iter().map(|e| effect_to_nbt(e, 0)).collect();
        t.put("active_effects", Tag::List(fx_list));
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
    if !d.attributes.is_empty() {
        let attr_list: Vec<Tag> = d
            .attributes
            .iter()
            .map(|a| {
                let mut c = Tag::compound()
                    .with("id", Tag::String(a.id.clone()))
                    .with("base", Tag::Double(a.base));
                if !a.modifiers.is_empty() {
                    let mods: Vec<Tag> = a
                        .modifiers
                        .iter()
                        .map(|m| {
                            let op_name = match m.op {
                                1 => "add_multiplied_base",
                                2 => "add_multiplied_total",
                                _ => "add_value",
                            };
                            Tag::compound()
                                .with("id", Tag::String(m.id.clone()))
                                .with("amount", Tag::Double(m.amount))
                                .with("operation", Tag::String(op_name.into()))
                        })
                        .collect();
                    c.put("modifiers", Tag::List(mods));
                }
                c
            })
            .collect();
        t.put("attributes", Tag::List(attr_list));
    }
    if let Some(rb) = &d.recipe_book {
        t.put(
            "recipeBook",
            Tag::compound()
                .with("recipes", Tag::List(rb.recipes.iter().cloned().map(Tag::String).collect()))
                .with("toBeDisplayed", Tag::List(rb.to_be_displayed.iter().cloned().map(Tag::String).collect()))
                .with("isGuiOpen", Tag::bool(rb.gui_open))
                .with("isFilteringCraftable", Tag::bool(rb.filtering_craftable))
                .with("isFurnaceGuiOpen", Tag::bool(rb.furnace_gui_open))
                .with("isFurnaceFilteringCraftable", Tag::bool(rb.furnace_filtering_craftable))
                .with("isBlastingFurnaceGuiOpen", Tag::bool(rb.blast_furnace_gui_open))
                .with("isBlastingFurnaceFilteringCraftable", Tag::bool(rb.blast_furnace_filtering_craftable))
                .with("isSmokerGuiOpen", Tag::bool(rb.smoker_gui_open))
                .with("isSmokerFilteringCraftable", Tag::bool(rb.smoker_filtering_craftable)),
        );
    }
    if let Some(rv) = &d.root_vehicle {
        t.put(
            "RootVehicle",
            Tag::compound()
                .with("Attach", Tag::IntArray(rv.attach.to_vec()))
                .with("Entity", rv.entity.clone()),
        );
    }
    if let Some(sl) = &d.shoulder_left {
        t.put("ShoulderEntityLeft", sl.clone());
    }
    if let Some(sr) = &d.shoulder_right {
        t.put("ShoulderEntityRight", sr.clone());
    }
    t
}

/// `Player.readAdditionalSaveData` for the modelled keys.
/// Automatically upgrades pre-26.3 player NBT via `DataFixers::upgrade_player_nbt`.
pub fn from_nbt(t: &Tag) -> PlayerData {
    if rine_world::saved::datafix::DataFixers::needs_upgrade(rine_world::saved::datafix::DataFixers::data_version(t)) {
        let mut upgraded = t.clone();
        rine_world::saved::datafix::DataFixers::upgrade_player_nbt(&mut upgraded);
        return from_nbt_upgraded(&upgraded);
    }
    from_nbt_upgraded(t)
}

fn from_nbt_upgraded(t: &Tag) -> PlayerData {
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
    let effects = t
        .get_list("active_effects")
        .iter()
        .filter_map(|e| effect_from_nbt(e, None, 0))
        .collect();
    let fire_raw = t.get_short_or("Fire", -20);
    let dimension = t.get_str("Dimension").unwrap_or("minecraft:overworld").to_string();
    let seen_credits = t.get_bool_or("seenCredits", false);
    let gamemode = t.get_int_or("playerGameType", 0).clamp(0, 3) as u8;
    let previous_gamemode = match t.get("previousPlayerGameType") {
        Some(Tag::Int(v)) if (0..=3).contains(v) => Some(*v as u8),
        Some(Tag::Byte(v)) if (0..=3).contains(v) => Some(*v as u8),
        _ => None,
    };
    let fall_distance = match t.get("fall_distance").or_else(|| t.get("FallDistance")) {
        Some(Tag::Double(v)) if v.is_finite() => (*v).max(0.0),
        Some(Tag::Float(v)) if v.is_finite() => f64::from(*v).max(0.0),
        _ => 0.0,
    };
    let motion = t.get_doubles::<3>("Motion").unwrap_or([0.0; 3]);
    let abilities = t.get_compound("abilities").map(|a| {
        let def = AbilitiesData::for_gamemode(gamemode);
        AbilitiesData {
            flying: a.get_bool_or("flying", def.flying),
            invulnerable: a.get_bool_or("invulnerable", def.invulnerable),
            may_fly: a.get_bool_or("mayfly", def.may_fly),
            instabuild: a.get_bool_or("instabuild", def.instabuild),
            may_build: a.get_bool_or("mayBuild", def.may_build),
            fly_speed: a.get_float_or("flySpeed", def.fly_speed),
            walk_speed: a.get_float_or("walkSpeed", def.walk_speed),
        }
    });
    let last_death_location = t.get_compound("LastDeathLocation").and_then(|c| {
        let p = match c.get("pos")? {
            Tag::IntArray(v) if v.len() == 3 => [v[0], v[1], v[2]],
            _ => return None,
        };
        Some(GlobalPosData {
            dimension: c.get_str("dimension").unwrap_or("minecraft:overworld").to_string(),
            pos: p,
        })
    });
    let entered_nether_pos = t.get_doubles::<3>("entered_nether_pos");
    let last_explosion_impact_pos = t
        .get_doubles::<3>("current_explosion_impact_pos")
        .or_else(|| t.get_doubles::<3>("last_explosion_impact_pos"));
    let spawn_extra_particles_on_fall = t.get_bool_or("spawn_extra_particles_on_fall", false);
    let raid_omen_position = match t.get("raid_omen_position") {
        Some(Tag::IntArray(v)) if v.len() >= 3 => Some([v[0], v[1], v[2]]),
        _ => None,
    };
    let warden_spawn_tracker = t
        .get_compound("warden_spawn_tracker")
        .map(|w| WardenSpawnTrackerData {
            ticks_since_last_warning: w.get_int_or("ticks_since_last_warning", 0).max(0),
            warning_level: w.get_int_or("warning_level", 0).clamp(0, 4),
            cooldown_ticks: w.get_int_or("cooldown_ticks", 0).max(0),
        })
        .unwrap_or_default();
    let attributes = t
        .get_list("attributes")
        .iter()
        .filter_map(|e| {
            let id = e.get_str("id")?.to_string();
            let base = e.get_double_or("base", 0.0);
            let modifiers = e
                .get_list("modifiers")
                .iter()
                .filter_map(|m| {
                    let mid = m.get_str("id")?.to_string();
                    let amount = m.get_double_or("amount", 0.0);
                    let op = match m.get_str("operation") {
                        Some("add_multiplied_base") => 1,
                        Some("add_multiplied_total") => 2,
                        _ => 0,
                    };
                    Some(AttrModData { id: mid, amount, op })
                })
                .collect();
            Some(AttributeData { id, base, modifiers })
        })
        .collect();
    let recipe_book = t.get_compound("recipeBook").map(|rb| {
        let str_list = |k: &str| -> Vec<String> {
            rb.get_list(k)
                .iter()
                .filter_map(|v| match v {
                    Tag::String(s) => Some(s.clone()),
                    _ => None,
                })
                .collect()
        };
        RecipeBookData {
            recipes: str_list("recipes"),
            to_be_displayed: str_list("toBeDisplayed"),
            gui_open: rb.get_bool_or("isGuiOpen", false),
            filtering_craftable: rb.get_bool_or("isFilteringCraftable", false),
            furnace_gui_open: rb.get_bool_or("isFurnaceGuiOpen", false),
            furnace_filtering_craftable: rb.get_bool_or("isFurnaceFilteringCraftable", false),
            blast_furnace_gui_open: rb.get_bool_or("isBlastingFurnaceGuiOpen", false),
            blast_furnace_filtering_craftable: rb.get_bool_or("isBlastingFurnaceFilteringCraftable", false),
            smoker_gui_open: rb.get_bool_or("isSmokerGuiOpen", false),
            smoker_filtering_craftable: rb.get_bool_or("isSmokerFilteringCraftable", false),
        }
    });
    let root_vehicle = t.get_compound("RootVehicle").and_then(|rv| {
        let attach = match rv.get("Attach")? {
            Tag::IntArray(a) if a.len() >= 4 => [a[0], a[1], a[2], a[3]],
            _ => return None,
        };
        let entity = rv.get("Entity")?.clone();
        Some(RootVehicleData { attach, entity })
    });
    let shoulder_left = t.get("ShoulderEntityLeft").filter(|v| !v.entries().is_empty()).cloned();
    let shoulder_right = t.get("ShoulderEntityRight").filter(|v| !v.entries().is_empty()).cloned();
    PlayerData {
        version: VERSION,
        pos,
        yaw: rot[0],
        pitch: rot[1],
        gamemode,
        previous_gamemode,
        health: t.get_float_or("Health", 20.0),
        food: t.get_int_or("foodLevel", 20),
        saturation: t.get_float_or("foodSaturationLevel", 5.0),
        exhaustion: t.get_float_or("foodExhaustionLevel", 0.0),
        food_tick_timer: t.get_int_or("foodTickTimer", 0).max(0),
        held: t.get_int_or("SelectedItemSlot", 0).clamp(0, 8) as u8,
        slots,
        cursor: None,
        ender,
        respawn,
        xp_level: t.get_int_or("XpLevel", 0).max(0),
        xp_progress: t.get_float_or("XpP", 0.0).clamp(0.0, 1.0),
        xp_total: t.get_int_or("XpTotal", 0).max(0),
        xp_seed: t.get_int_or("XpSeed", 0),
        absorption: t.get_float_or("AbsorptionAmount", 0.0).max(0.0),
        fire_ticks: fire_raw.max(0),
        air: t.get_short_or("Air", 300),
        fall_distance,
        motion,
        on_ground: t.get_bool_or("OnGround", false),
        score: t.get_int_or("Score", 0),
        portal_cooldown: t.get_int_or("PortalCooldown", 0).max(0),
        abilities,
        last_death_location,
        entered_nether_pos,
        warden_spawn_tracker,
        sleep_timer: t.get_short_or("SleepTimer", 0).max(0),
        hurt_time: t.get_short_or("HurtTime", 0).max(0),
        death_time: t.get_short_or("DeathTime", 0).max(0),
        hurt_by_timestamp: t.get_int_or("HurtByTimestamp", 0),
        last_explosion_impact_pos,
        spawn_extra_particles_on_fall,
        raid_omen_position,
        ticks_frozen: t.get_int_or("TicksFrozen", 0).clamp(0, 140),
        effects,
        dimension,
        seen_credits,
        attributes,
        recipe_book,
        root_vehicle,
        shoulder_left,
        shoulder_right,
    }
}

/// Writes `data` for `uuid` synchronously on this thread (shutdown or tests).
pub fn store_sync(world_dir: &str, uuid: Uuid, data: PlayerData) {
    let gen = GEN.fetch_add(1, Ordering::Relaxed);
    let data = Arc::new(data);
    pending().insert(uuid, Pending { gen, data: data.clone() });
    let path = file_of(world_dir, uuid);
    write_job(&path, uuid, gen, &data);
}

/// Queues an asynchronous write of `data` for `uuid` using `spawn_bg`.
pub fn store_async(world_dir: &str, uuid: Uuid, data: PlayerData, spawn_bg: impl FnOnce(Box<dyn FnOnce() + Send>)) {
    let gen = GEN.fetch_add(1, Ordering::Relaxed);
    let data = Arc::new(data);
    pending().insert(uuid, Pending { gen, data: data.clone() });
    let path = file_of(world_dir, uuid);
    IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    spawn_bg(Box::new(move || {
        write_job(&path, uuid, gen, &data);
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }));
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
        let d = ItemData { id: "minecraft:iron_pickaxe".into(), count: 1, damage: 0, patch: None };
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
        d.slots.push(SlotData { slot: 39, item: ItemData { id: "minecraft:iron_pickaxe".into(), count: 1, damage: 9, patch: None } });
        store_sync(&dir, uuid, d);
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
        let pick = ItemData { id: "minecraft:iron_pickaxe".into(), count: 1, damage: 9, patch: None };
        let mut d = PlayerData { gamemode: 1, held: 2, health: 12.5, food: 17, pos: [1.5, 64.0, -3.0], yaw: 90.0, ..Default::default() };
        for slot in [36u8, 9, 5, 45] {
            d.slots.push(SlotData { slot, item: pick.clone() });
        }
        d.cursor = Some(ItemData { id: "minecraft:stone".into(), count: 3, damage: 0, patch: None });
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
        store_sync(&world, uuid, PlayerData { gamemode: 1, ..d });
        pending().remove(&uuid);
        assert!(file_of(&world, uuid).exists());
        assert_eq!(read(&world, uuid).unwrap().gamemode, 1);
        store_sync(&world, uuid, PlayerData { gamemode: 3, ..Default::default() });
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

    #[test]
    fn xp_absorption_fire_and_effects_round_trip_in_nbt() {
        rine_data::init();
        let d = PlayerData {
            health: 18.0,
            xp_level: 12,
            xp_progress: 0.45,
            xp_total: 230,
            absorption: 8.0,
            fire_ticks: 120,
            ticks_frozen: 95,
            effects: vec![EffectData {
                id: "minecraft:speed".into(),
                amplifier: 1,
                duration: 600,
                ambient: false,
                show_particles: true,
                show_icon: true,
                hidden_effect: Some(Box::new(EffectData {
                    id: "minecraft:speed".into(),
                    amplifier: 0,
                    duration: 1200,
                    ambient: true,
                    show_particles: false,
                    show_icon: true,
                    hidden_effect: None,
                })),
            }],
            sleep_timer: 42,
            hurt_time: 7,
            death_time: 3,
            hurt_by_timestamp: 999,
            last_explosion_impact_pos: Some([1.5, 65.0, -2.5]),
            spawn_extra_particles_on_fall: true,
            raid_omen_position: Some([10, 64, -20]),
            ..Default::default()
        };
        let t = to_nbt(Uuid::new_v4(), &d);
        assert_eq!(t.get_int_or("XpLevel", 0), 12);
        assert_eq!(t.get_int_or("XpTotal", 0), 230);
        assert!((t.get_float_or("AbsorptionAmount", 0.0) - 8.0).abs() < 1e-5);
        assert_eq!(t.get_short_or("Fire", 0), 120);
        assert_eq!(t.get_int_or("TicksFrozen", 0), 95);
        assert_eq!(t.get_short_or("SleepTimer", 0), 42);
        assert_eq!(t.get_short_or("HurtTime", 0), 7);
        assert_eq!(t.get_short_or("DeathTime", 0), 3);
        assert_eq!(t.get_int_or("HurtByTimestamp", 0), 999);
        assert_eq!(t.get_doubles::<3>("current_explosion_impact_pos"), Some([1.5, 65.0, -2.5]));
        assert!(t.get_bool_or("spawn_extra_particles_on_fall", false));
        assert_eq!(t.get_list("active_effects").len(), 1);
        let back = from_nbt(&t);
        assert_eq!((back.xp_level, back.xp_total, back.fire_ticks, back.ticks_frozen), (12, 230, 120, 95));
        assert_eq!((back.sleep_timer, back.hurt_time, back.death_time, back.hurt_by_timestamp), (42, 7, 3, 999));
        assert_eq!(back.last_explosion_impact_pos, Some([1.5, 65.0, -2.5]));
        assert!(back.spawn_extra_particles_on_fall);
        assert_eq!(back.raid_omen_position, Some([10, 64, -20]));
        assert!((back.xp_progress - 0.45).abs() < 1e-5);
        assert!((back.absorption - 8.0).abs() < 1e-5);
        assert_eq!(back.effects, d.effects);
    }

    #[test]
    fn vanilla_extended_player_fields_round_trip_in_nbt() {
        rine_data::init();
        let d = PlayerData {
            health: 15.0,
            gamemode: 1,
            previous_gamemode: Some(0),
            air: 120,
            fall_distance: 7.5,
            motion: [0.25, -0.5, 0.75],
            on_ground: true,
            score: 420,
            portal_cooldown: 240,
            food_tick_timer: 37,
            seen_credits: true,
            abilities: Some(AbilitiesData {
                flying: true,
                invulnerable: true,
                may_fly: true,
                instabuild: true,
                may_build: false,
                fly_speed: 0.12,
                walk_speed: 0.2,
            }),
            last_death_location: Some(GlobalPosData {
                dimension: "minecraft:the_nether".into(),
                pos: [12, 64, -34],
            }),
            entered_nether_pos: Some([100.5, 70.0, -200.25]),
            warden_spawn_tracker: WardenSpawnTrackerData {
                ticks_since_last_warning: 500,
                warning_level: 3,
                cooldown_ticks: 150,
            },
            attributes: vec![AttributeData {
                id: "minecraft:max_health".into(),
                base: 30.0,
                modifiers: vec![AttrModData { id: "test:bonus".into(), amount: 4.0, op: 0 }],
            }],
            recipe_book: Some(RecipeBookData {
                recipes: vec!["minecraft:oak_planks".into()],
                to_be_displayed: vec!["minecraft:oak_planks".into()],
                gui_open: true,
                filtering_craftable: true,
                ..Default::default()
            }),
            root_vehicle: Some(RootVehicleData {
                attach: [1, 2, 3, 4],
                entity: Tag::compound().with("id", Tag::String("minecraft:horse".into())),
            }),
            shoulder_left: Some(Tag::compound().with("id", Tag::String("minecraft:parrot".into()))),
            shoulder_right: Some(Tag::compound().with("id", Tag::String("minecraft:parrot".into()))),
            ..Default::default()
        };
        let t = to_nbt(Uuid::new_v4(), &d);
        assert_eq!(t.get_short_or("Air", 0), 120);
        assert!((t.get_double_or("fall_distance", 0.0) - 7.5).abs() < 1e-9);
        assert_eq!(t.get_doubles::<3>("Motion"), Some([0.25, -0.5, 0.75]));
        assert!(t.get_bool_or("OnGround", false));
        assert_eq!(t.get_int_or("Score", 0), 420);
        assert_eq!(t.get_int_or("PortalCooldown", 0), 240);
        assert_eq!(t.get_int_or("foodTickTimer", 0), 37);
        assert_eq!(t.get_int_or("previousPlayerGameType", -1), 0);
        assert!(t.get_bool_or("seenCredits", false));
        assert_eq!(t.get_doubles::<3>("entered_nether_pos"), Some([100.5, 70.0, -200.25]));
        assert_eq!(t.get_list("attributes").len(), 1);
        assert!(t.get_compound("recipeBook").is_some());
        assert!(t.get_compound("RootVehicle").is_some());
        assert!(t.get_compound("ShoulderEntityLeft").is_some());
        assert!(t.get_compound("ShoulderEntityRight").is_some());

        let back = from_nbt(&t);
        assert_eq!(back.air, 120);
        assert!((back.fall_distance - 7.5).abs() < 1e-9);
        assert_eq!(back.motion, [0.25, -0.5, 0.75]);
        assert!(back.on_ground);
        assert_eq!(back.score, 420);
        assert_eq!(back.portal_cooldown, 240);
        assert_eq!(back.food_tick_timer, 37);
        assert_eq!(back.previous_gamemode, Some(0));
        assert!(back.seen_credits);
        assert_eq!(back.abilities, d.abilities);
        assert_eq!(back.last_death_location, d.last_death_location);
        assert_eq!(back.entered_nether_pos, d.entered_nether_pos);
        assert_eq!(back.warden_spawn_tracker, d.warden_spawn_tracker);
        assert_eq!(back.attributes, d.attributes);
        assert_eq!(back.recipe_book, d.recipe_book);
        assert_eq!(back.root_vehicle, d.root_vehicle);
        assert_eq!(back.shoulder_left, d.shoulder_left);
        assert_eq!(back.shoulder_right, d.shoulder_right);
    }

    #[test]
    fn reads_classic_playerdata_dat_fallback_and_migrates_1_12_to_1_21_4_equipment_and_items() {
        rine_data::init();
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("playerdata-phase4-{}", Uuid::new_v4()));
        let world = root.to_string_lossy().to_string();
        fs::create_dir_all(root.join("playerdata")).unwrap();

        // 1. 1.12.2 (DataVersion 1343) in classic `playerdata/<uuid>.dat`:
        //    numeric Dimension (-1 -> the_nether), armor slots 100..=103, offhand -106,
        //    numeric `tag.ench` on sword & helmet, legacy `wool` Damage=14 in EnderItems.
        let uuid_112 = Uuid::new_v4();
        let p112 = Tag::compound()
            .with("DataVersion", Tag::Int(1343))
            .with("Dimension", Tag::Int(-1))
            .with("Health", Tag::Float(16.0))
            .with("foodLevel", Tag::Int(18))
            .with(
                "Inventory",
                Tag::List(vec![
                    Tag::compound()
                        .with("Slot", Tag::Byte(0))
                        .with("id", Tag::String("minecraft:diamond_sword".into()))
                        .with("Count", Tag::Byte(1))
                        .with(
                            "tag",
                            Tag::compound().with(
                                "ench",
                                Tag::List(vec![
                                    Tag::compound().with("id", Tag::Short(16)).with("lvl", Tag::Short(5)),
                                    Tag::compound().with("id", Tag::Short(70)).with("lvl", Tag::Short(1)),
                                ]),
                            ),
                        ),
                    Tag::compound()
                        .with("Slot", Tag::Byte(100))
                        .with("id", Tag::String("minecraft:diamond_boots".into()))
                        .with("Count", Tag::Byte(1))
                        .with("tag", Tag::compound().with("Damage", Tag::Int(12))),
                    Tag::compound()
                        .with("Slot", Tag::Byte(101))
                        .with("id", Tag::String("minecraft:diamond_leggings".into()))
                        .with("Count", Tag::Byte(1)),
                    Tag::compound()
                        .with("Slot", Tag::Byte(102))
                        .with("id", Tag::String("minecraft:diamond_chestplate".into()))
                        .with("Count", Tag::Byte(1)),
                    Tag::compound()
                        .with("Slot", Tag::Byte(103))
                        .with("id", Tag::String("minecraft:diamond_helmet".into()))
                        .with("Count", Tag::Byte(1))
                        .with(
                            "tag",
                            Tag::compound().with(
                                "ench",
                                Tag::List(vec![Tag::compound()
                                    .with("id", Tag::Short(0))
                                    .with("lvl", Tag::Short(4))]),
                            ),
                        ),
                    Tag::compound()
                        .with("Slot", Tag::Byte(-106))
                        .with("id", Tag::String("minecraft:shield".into()))
                        .with("Count", Tag::Byte(1))
                        .with("tag", Tag::compound().with("Unbreakable", Tag::Byte(1))),
                ]),
            )
            .with(
                "EnderItems",
                Tag::List(vec![Tag::compound()
                    .with("Slot", Tag::Byte(0))
                    .with("id", Tag::String("minecraft:wool".into()))
                    .with("Count", Tag::Byte(16))
                    .with("Damage", Tag::Short(14))]),
            );
        fs::write(
            legacy_dat_file_of(&world, uuid_112),
            rine_protocol::nbt::io::write_compressed(&p112).unwrap(),
        )
        .unwrap();

        let d112 = read(&world, uuid_112).expect("read classic 1.12.2 playerdata/<uuid>.dat");
        assert_eq!(d112.dimension, "minecraft:the_nether");
        let slot = |w: u8| d112.slots.iter().find(|s| s.slot == w).map(|s| &s.item);
        // Hotbar 0 -> window slot 36, armor -> 5..=8, offhand -> 45
        let sword = slot(36).expect("hotbar sword");
        assert_eq!(sword.id, "minecraft:diamond_sword");
        let sword_nbt = sword.stack().expect("sword stack").to_nbt();
        let sword_enchs = sword_nbt
            .get_compound("components")
            .and_then(|c| c.get_compound("minecraft:enchantments"))
            .expect("sword enchantments component");
        assert_eq!(sword_enchs.get_int_or("minecraft:sharpness", 0), 5);
        assert_eq!(sword_enchs.get_int_or("minecraft:mending", 0), 1);
        assert_eq!(slot(8).expect("feet boots").id, "minecraft:diamond_boots");
        assert_eq!(slot(8).unwrap().damage, 12);
        assert_eq!(slot(7).expect("legs").id, "minecraft:diamond_leggings");
        assert_eq!(slot(6).expect("chest").id, "minecraft:diamond_chestplate");
        let helmet = slot(5).expect("head helmet");
        assert_eq!(helmet.id, "minecraft:diamond_helmet");
        let helmet_nbt = helmet.stack().expect("helmet stack").to_nbt();
        assert_eq!(
            helmet_nbt
                .get_compound("components")
                .and_then(|c| c.get_compound("minecraft:enchantments"))
                .map(|e| e.get_int_or("minecraft:protection", 0)),
            Some(4)
        );
        let offhand = slot(45).expect("offhand shield");
        assert_eq!(offhand.id, "minecraft:shield");
        let offhand_nbt = offhand.stack().expect("offhand stack").to_nbt();
        assert!(offhand_nbt
            .get_compound("components")
            .and_then(|c| c.get("minecraft:unbreakable"))
            .is_some());
        assert_eq!(d112.ender.len(), 1);
        assert_eq!(d112.ender[0].item.id, "minecraft:red_wool");
        assert_eq!(d112.ender[0].item.count, 16);

        // 2. 1.20.4 (DataVersion 3700) & 1.21.4 (DataVersion 4189):
        //    pre-PlayerEquipmentFix armor/offhand slots + sweeping/scute/chain/explorer_map renames
        let uuid_1214 = Uuid::new_v4();
        let p1214 = Tag::compound()
            .with("DataVersion", Tag::Int(4189))
            .with("Dimension", Tag::String("minecraft:overworld".into()))
            .with(
                "Inventory",
                Tag::List(vec![
                    Tag::compound()
                        .with("Slot", Tag::Byte(0))
                        .with("id", Tag::String("minecraft:chain".into()))
                        .with("count", Tag::Int(8)),
                    Tag::compound()
                        .with("Slot", Tag::Byte(1))
                        .with("id", Tag::String("minecraft:ocean_explorer_map".into()))
                        .with("count", Tag::Int(1)),
                    Tag::compound()
                        .with("Slot", Tag::Byte(103))
                        .with("id", Tag::String("minecraft:netherite_helmet".into()))
                        .with("count", Tag::Int(1)),
                    Tag::compound()
                        .with("Slot", Tag::Byte(-106))
                        .with("id", Tag::String("minecraft:totem_of_undying".into()))
                        .with("count", Tag::Int(1)),
                ]),
            );
        fs::write(
            legacy_dat_file_of(&world, uuid_1214),
            rine_protocol::nbt::io::write_compressed(&p1214).unwrap(),
        )
        .unwrap();

        let d1214 = read(&world, uuid_1214).expect("read classic 1.21.4 playerdata/<uuid>.dat");
        assert_eq!(
            d1214.slots.iter().find(|s| s.slot == 36).map(|s| s.item.id.as_str()),
            Some("minecraft:iron_chain")
        );
        assert_eq!(
            d1214.slots.iter().find(|s| s.slot == 37).map(|s| s.item.id.as_str()),
            Some("minecraft:ocean_monument_map")
        );
        assert_eq!(
            d1214.slots.iter().find(|s| s.slot == 5).map(|s| s.item.id.as_str()),
            Some("minecraft:netherite_helmet")
        );
        assert_eq!(
            d1214.slots.iter().find(|s| s.slot == 45).map(|s| s.item.id.as_str()),
            Some("minecraft:totem_of_undying")
        );

        let _ = fs::remove_dir_all(&root);
    }
}
