//! Vanilla 26.3 Riding, Mounting, Vehicle Containers, Special Minecarts, Leashing, and Taming.
//!
//! Covers:
//! - Exact passenger slot counts, width restrictions (`AbstractBoat.canAddPassenger`), and
//!   `EntityAttachment.PASSENGER` 3D seat offsets (boats, minecarts, horses, camels 2-seat,
//!   `happy_ghast` 4-seat, `cushion`)
//! - Client vehicle control helpers (`S_MOVE_VEHICLE`, `S_PADDLE_BOAT`, `S_PLAYER_COMMAND` jump/dash)
//! - `VehicleEntity.hurtServer` damage accumulation & drops (boats, chest boats, all 7 minecarts)
//! - Container vehicles (`*_chest_boat`, `bamboo_chest_raft`, `chest_minecart`, `hopper_minecart`)
//!   with 27/5-slot storage, comparator redstone output (`0..=15`), and NBT `Items`/`LootTable`
//! - Special minecarts (`furnace_minecart` coal/fuel NBT, `spawner_minecart` `BaseSpawner` tick,
//!   `command_block_minecart` 4-tick activator rail execution + metadata/NBT)

pub mod leash;
pub mod proj_ext;
pub mod taming;

#[allow(unused_imports)]
pub use leash::{
    entity_link_frame, is_fence_block, LeashEntry, LeashManager, LeashTarget, LeashTickOut, LEASH_ELASTIC_DIST,
    LEASH_SNAP_DIST,
};
#[allow(unused_imports)]
pub use taming::{
    carpet_color_of_item, harness_color_of_item, resolve_breed_pair, roll_piglin_barter, ArmorCrackLevel,
    HorseGenetics, MountAndBreedState, PandaGene, SpecialBreedOutcome,
};

use crate::out;
use crate::stack::Stack;
use ahash::AHashMap;
use bytes::Bytes;
use rine_protocol::nbt::Tag;

/// Inserts `rem` into an existing slice of vehicle container slots (stacking identical items first),
/// returning any leftover uninserted stack.
pub fn insert_stack_into_slots(slots: &mut [Stack], mut rem: Stack) -> Stack {
    if rem.is_empty() {
        return Stack::EMPTY;
    }
    for slot in slots.iter_mut() {
        if rem.is_empty() {
            return Stack::EMPTY;
        }
        if !slot.is_empty() && slot.same_kind(&rem) {
            let max = slot.effective_max_stack().max(1);
            let space = (max - slot.count).max(0);
            let take = rem.count.min(space);
            if take > 0 {
                slot.count += take;
                rem.count -= take;
                if rem.count <= 0 {
                    return Stack::EMPTY;
                }
            }
        }
    }
    for slot in slots.iter_mut() {
        if slot.is_empty() {
            *slot = rem;
            return Stack::EMPTY;
        }
    }
    rem
}

/// Precomputed per-`EntityType` riding classification (O(1) LUT, zero string ops on tick).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum RideKind {
    None = 0,
    Boat = 1,
    ChestBoat = 2,
    Raft = 3,
    ChestRaft = 4,
    Minecart = 5,
    HappyGhast = 6,
    Camel = 7,
    Horse = 8,
    Llama = 9,
    Strider = 10,
    Pig = 11,
    Nautilus = 12,
    Cushion = 13,
}

fn ride_kind_of_name(name: &str) -> RideKind {
    if name == "bamboo_chest_raft" { return RideKind::ChestRaft; }
    if name == "bamboo_raft" { return RideKind::Raft; }
    if name.ends_with("_chest_boat") { return RideKind::ChestBoat; }
    if name.ends_with("_boat") { return RideKind::Boat; }
    match name {
        "minecart" => RideKind::Minecart,
        "happy_ghast" => RideKind::HappyGhast,
        "camel" | "camel_husk" => RideKind::Camel,
        "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" => RideKind::Horse,
        "llama" | "trader_llama" => RideKind::Llama,
        "strider" => RideKind::Strider,
        "pig" => RideKind::Pig,
        "nautilus" | "zombie_nautilus" => RideKind::Nautilus,
        "cushion" => RideKind::Cushion,
        _ => RideKind::None,
    }
}

#[inline]
fn ride_kind_lut(ty: u16) -> RideKind {
    static LUT: std::sync::OnceLock<Vec<RideKind>> = std::sync::OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        rine_data::get()
            .entities
            .list
            .iter()
            .map(|e| ride_kind_of_name(&e.name))
            .collect()
    });
    tbl.get(ty as usize).copied().unwrap_or(RideKind::None)
}

#[inline]
const fn max_passengers_kind(k: RideKind, has_chest: bool) -> usize {
    match k {
        RideKind::ChestBoat | RideKind::ChestRaft => 1,
        RideKind::Boat | RideKind::Raft => if has_chest { 1 } else { 2 },
        RideKind::HappyGhast => 4,
        RideKind::Camel => 2,
        RideKind::Minecart | RideKind::Horse | RideKind::Llama | RideKind::Strider | RideKind::Pig | RideKind::Nautilus | RideKind::Cushion => 1,
        RideKind::None => 0,
    }
}

/// Hot-path O(1) `canAddPassenger` by `entity_type: u16` (zero string comparisons in tick).
#[inline]
pub fn can_add_passenger_by_ty(
    vehicle_ty: u16,
    vehicle_width: f64,
    has_chest: bool,
    rider_width: f64,
    rider_is_player: bool,
    current_passengers: usize,
) -> bool {
    let k = ride_kind_lut(vehicle_ty);
    if current_passengers >= max_passengers_kind(k, has_chest) {
        return false;
    }
    let is_boat = matches!(k, RideKind::Boat | RideKind::ChestBoat | RideKind::Raft | RideKind::ChestRaft);
    !(is_boat && !rider_is_player && rider_width >= vehicle_width)
}

/// Hot-path O(1) `EntityAttachment.PASSENGER` 3D seat offset by `entity_type: u16` (zero string comparisons in tick).
#[inline]
pub fn passenger_seat_offset_by_ty(
    vehicle_ty: u16,
    vehicle_yaw_deg: f32,
    seat_idx: usize,
    total_passengers: usize,
    has_chest: bool,
) -> [f64; 3] {
    seat_offset_for_kind(ride_kind_lut(vehicle_ty), vehicle_yaw_deg, seat_idx, total_passengers, has_chest)
}

#[inline]
fn seat_offset_for_kind(
    k: RideKind,
    vehicle_yaw_deg: f32,
    seat_idx: usize,
    total_passengers: usize,
    has_chest: bool,
) -> [f64; 3] {
    let rad = (vehicle_yaw_deg as f64).to_radians();
    let (sin, cos) = (rad.sin(), rad.cos());
    let rotate = |lx: f64, ly: f64, lz: f64| -> [f64; 3] { [lx * cos - lz * sin, ly, lx * sin + lz * cos] };
    match k {
        RideKind::Boat | RideKind::ChestBoat | RideKind::Raft | RideKind::ChestRaft => {
            let chest = has_chest || matches!(k, RideKind::ChestBoat | RideKind::ChestRaft);
            let local_z = if chest { 0.15 } else if total_passengers > 1 { if seat_idx == 0 { 0.2 } else { -0.6 } } else { 0.0 };
            let y = if matches!(k, RideKind::Raft | RideKind::ChestRaft) { 0.52 } else { 0.0 };
            rotate(0.0, y, local_z)
        }
        RideKind::HappyGhast => {
            const SEATS: [[f64; 3]; 4] = [[0.0, 4.0, 1.5], [-1.5, 4.0, 0.0], [0.0, 4.0, -1.5], [1.5, 4.0, 0.0]];
            let s = SEATS[seat_idx.min(3)];
            rotate(s[0], s[1], s[2])
        }
        RideKind::Camel => rotate(0.0, 2.275, if seat_idx == 0 { 0.5 } else { -0.7 }),
        RideKind::Horse => [0.0, 1.44, 0.0],
        RideKind::Llama => [0.0, 1.37, 0.0],
        RideKind::Strider => [0.0, 1.31875, 0.0],
        RideKind::Pig => [0.0, 0.86875, 0.0],
        RideKind::Nautilus => [0.0, 0.9, 0.0],
        RideKind::Cushion => [0.0, 0.15, 0.0],
        RideKind::Minecart => [0.0, 0.0, 0.0],
        RideKind::None => [0.0, 0.35, 0.0],
    }
}

/// Vanilla max passengers per vehicle/mount entity type.
#[inline]
pub fn max_passengers_for(entity_name: &str, has_chest: bool) -> usize {
    max_passengers_kind(ride_kind_of_name(entity_name), has_chest)
}

/// Vanilla `AbstractBoat.canAddPassenger` / `Entity.canAddPassenger`:
/// rejects wide mobs (`iron_golem`, `warden`, `ravager`, `ghast`, etc.) from entering boats.
#[inline]
pub fn can_add_passenger(
    vehicle_name: &str,
    vehicle_width: f64,
    has_chest: bool,
    rider_width: f64,
    rider_is_player: bool,
    current_passengers: usize,
) -> bool {
    let k = ride_kind_of_name(vehicle_name);
    if current_passengers >= max_passengers_kind(k, has_chest) {
        return false;
    }
    let is_boat = matches!(k, RideKind::Boat | RideKind::ChestBoat | RideKind::Raft | RideKind::ChestRaft);
    !(is_boat && !rider_is_player && rider_width >= vehicle_width)
}

/// Exact Vanilla 26.3 `Entity.positionRider` (`EntityAttachment.PASSENGER`) 3D seat offset.
#[inline]
pub fn passenger_seat_offset(
    vehicle_name: &str,
    vehicle_yaw_deg: f32,
    seat_idx: usize,
    total_passengers: usize,
    has_chest: bool,
) -> [f64; 3] {
    seat_offset_for_kind(ride_kind_of_name(vehicle_name), vehicle_yaw_deg, seat_idx, total_passengers, has_chest)
}

/// Vanilla `AbstractBoat` paddle metadata (`DATA_ID_PADDLE_LEFT = 11`, `DATA_ID_PADDLE_RIGHT = 12`).
#[inline]
pub fn boat_paddle_meta_frame(eid: i32, left: bool, right: bool) -> Bytes {
    out::frame(out::Meta::new(eid).boolean(11, left).boolean(12, right).finish())
}

/// Vanilla `VehicleEntity.hurtServer` outcome.
#[derive(Clone, Debug)]
pub struct VehicleHurtOut {
    pub destroyed: bool,
    pub drop_item: Option<Stack>,
    pub meta_frame: Bytes,
}

/// Applies Vanilla `VehicleEntity.hurtServer` damage accumulation (`damage > 40.0` destroys).
/// Synchronizes `DATA_ID_HURT (8)`, `DATA_ID_HURTDIR (9)`, and `DATA_ID_DAMAGE (10)`.
pub fn hurt_vehicle(
    eid: i32,
    entity_name: &str,
    damage_acc: &mut f32,
    hurt_dir: &mut i8,
    dmg: f32,
    is_creative: bool,
    entity_drops: bool,
) -> VehicleHurtOut {
    *hurt_dir = if *hurt_dir == 0 { 1 } else { -*hurt_dir };
    *damage_acc += dmg * 10.0;
    let destroyed = is_creative || *damage_acc > 40.0;
    let drop_item = if destroyed && !is_creative && entity_drops {
        rine_data::get()
            .items
            .by_name(vehicle_drop_item_name(entity_name))
            .map(|i| Stack::new(i.id, 1))
    } else {
        None
    };
    let meta_frame = out::frame(
        out::Meta::new(eid)
            .varint(8, 10)
            .varint(9, i32::from(*hurt_dir))
            .float(10, *damage_acc)
            .finish(),
    );
    VehicleHurtOut { destroyed, drop_item, meta_frame }
}

/// Maps any of the 29 Vanilla 26.3 vehicle entity names to its drop item name.
#[inline]
pub fn vehicle_drop_item_name(entity_name: &str) -> &str {
    match entity_name {
        "minecart" => "minecart",
        "chest_minecart" => "chest_minecart",
        "furnace_minecart" => "furnace_minecart",
        "hopper_minecart" => "hopper_minecart",
        "tnt_minecart" => "tnt_minecart",
        "spawner_minecart" => "minecart",
        "command_block_minecart" => "command_block_minecart",
        other => other, // All 22 boat/raft names match item names 1:1 (including poplar_boat, bamboo_raft)
    }
}

/// Mount jump / dash computation for `S_PLAYER_COMMAND` (`START_RIDING_JUMP`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RideJumpResult {
    pub vel_add: [f64; 3],
    pub dash_cooldown_ticks: i32,
}

/// Computes Vanilla riding jump / dash impulse from jump scale (`0..=100`) and mount look yaw.
pub fn compute_riding_jump(mount_name: &str, jump_scale_0_100: i32, jump_strength: f64, yaw_deg: f32) -> RideJumpResult {
    let clamped = (jump_scale_0_100.clamp(0, 100) as f64) / 100.0;
    let scale = if clamped >= 0.9 { 1.0 } else { 0.4 + 0.4 * clamped / 0.9 };
    let rad = (yaw_deg as f64).to_radians();
    let fwd_x = -rad.sin();
    let fwd_z = rad.cos();
    match mount_name {
        "camel" | "camel_husk" => {
            // Vanilla `Camel.executeRidersJump`: horizontal dash + 0.5 Y, 55-tick cooldown
            let dash = 22.2222 * scale * 0.05;
            RideJumpResult {
                vel_add: [fwd_x * dash, 1.4285 * scale * 0.35, fwd_z * dash],
                dash_cooldown_ticks: 55,
            }
        }
        "nautilus" | "zombie_nautilus" => {
            // Vanilla 26.3 `AbstractNautilus`: underwater dash, 40-tick cooldown
            let dash = 1.2 * scale;
            RideJumpResult {
                vel_add: [fwd_x * dash, 0.15 * scale, fwd_z * dash],
                dash_cooldown_ticks: 40,
            }
        }
        _ => RideJumpResult {
            vel_add: [0.0, jump_strength * scale, 0.0],
            dash_cooldown_ticks: 0,
        },
    }
}

/// Container storage for `*_chest_boat`, `bamboo_chest_raft`, `chest_minecart` (27 slots),
/// and `hopper_minecart` (5 slots).
#[derive(Clone, Debug)]
pub struct VehicleContainer {
    slots: Vec<Stack>,
    loot_table: Option<String>,
    loot_table_seed: i64,
}

impl VehicleContainer {
    pub fn new(slot_count: usize) -> Self {
        Self {
            slots: vec![Stack::EMPTY; slot_count],
            loot_table: None,
            loot_table_seed: 0,
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.slots.iter().all(Stack::is_empty)
    }

    #[inline]
    pub fn slot(&self, idx: usize) -> &Stack {
        self.slots.get(idx).unwrap_or(&Stack::EMPTY)
    }

    #[inline]
    pub fn set_slot(&mut self, idx: usize, stack: Stack) {
        if let Some(s) = self.slots.get_mut(idx) {
            *s = stack;
        }
    }

    /// Inserts `stack` into the first matching/empty slots, returning any uninserted remainder.
    pub fn insert_stack(&mut self, mut stack: Stack) -> Stack {
        if stack.is_empty() {
            return Stack::EMPTY;
        }
        let max_st = crate::game::player::max_stack(stack.item);
        // Pass 1: merge with identical stacks
        for slot in &mut self.slots {
            if !slot.is_empty() && slot.same_kind(&stack) && slot.count < max_st {
                let take = (max_st - slot.count).min(stack.count);
                slot.count += take;
                stack.count -= take;
                if stack.count <= 0 {
                    return Stack::EMPTY;
                }
            }
        }
        // Pass 2: empty slots
        for slot in &mut self.slots {
            if slot.is_empty() {
                let take = max_st.min(stack.count);
                *slot = stack.with_count(take);
                stack.count -= take;
                if stack.count <= 0 {
                    return Stack::EMPTY;
                }
            }
        }
        stack
    }

    /// Extracts one item from the first non-empty slot (for hopper transfer to lower containers).
    pub fn extract_one(&mut self) -> Option<Stack> {
        for slot in &mut self.slots {
            if !slot.is_empty() {
                let one = slot.with_count(1);
                if slot.count <= 1 {
                    *slot = Stack::EMPTY;
                } else {
                    slot.count -= 1;
                }
                return Some(one);
            }
        }
        None
    }

    /// Exact Vanilla `AbstractContainerMenu.getRedstoneSignalFromContainer` (`0..=15`) for `detector_rail`.
    pub fn comparator_signal(&self) -> u8 {
        if self.slots.is_empty() {
            return 0;
        }
        let mut non_empty = 0usize;
        let mut fill = 0.0_f32;
        for st in &self.slots {
            if !st.is_empty() {
                non_empty += 1;
                let max_st = crate::game::player::max_stack(st.item).max(1) as f32;
                fill += (st.count as f32) / max_st;
            }
        }
        fill /= self.slots.len() as f32;
        ((fill * 14.0).floor() as u8 + u8::from(non_empty > 0)).min(15)
    }

    /// Drains all non-empty items to drop when the vehicle is destroyed.
    pub fn drain_drops(&mut self) -> Vec<Stack> {
        let mut out = Vec::new();
        for slot in &mut self.slots {
            if !slot.is_empty() {
                out.push(std::mem::replace(slot, Stack::EMPTY));
            }
        }
        out
    }

    /// Vanilla `ContainerEntity.addChestVehicleSaveData`.
    pub fn save_nbt(&self, root: &mut Tag) {
        if let Some(lt) = &self.loot_table {
            root.put("LootTable", Tag::String(lt.clone()));
            if self.loot_table_seed != 0 {
                root.put("LootTableSeed", Tag::Long(self.loot_table_seed));
            }
            return;
        }
        let mut list = Vec::new();
        for (idx, st) in self.slots.iter().enumerate() {
            if !st.is_empty() {
                let mut item_tag = st.to_nbt();
                item_tag.put("Slot", Tag::Byte(idx as i8));
                list.push(item_tag);
            }
        }
        root.put("Items", Tag::List(list));
    }

    /// Vanilla `ContainerEntity.readChestVehicleSaveData`.
    pub fn load_nbt(&mut self, root: &Tag) {
        for s in &mut self.slots {
            *s = Stack::EMPTY;
        }
        self.loot_table = root.get("LootTable").and_then(Tag::as_str).map(String::from);
        self.loot_table_seed = root.get("LootTableSeed").and_then(Tag::as_long).unwrap_or(0);
        if self.loot_table.is_none() {
            if let Some(Tag::List(items)) = root.get("Items") {
                for item in items {
                    let slot = item.get("Slot").and_then(Tag::as_byte).unwrap_or(-1);
                    if slot >= 0 && (slot as usize) < self.slots.len() {
                        if let Some(st) = Stack::from_nbt(item) {
                            self.slots[slot as usize] = st;
                        }
                    }
                }
            }
        }
    }
}

/// Vanilla `MinecartCommandBlock` runtime state.
#[derive(Clone, Debug, Default)]
pub struct CommandBlockCartState {
    pub command: String,
    pub last_output: String,
    pub success_count: i32,
    pub last_activated_tick: u64,
}

impl CommandBlockCartState {
    /// Vanilla `MinecartCommandBlock.activateMinecart`: runs at most once every 4 ticks.
    pub fn try_activate(&mut self, tick_now: u64) -> Option<&str> {
        if self.command.is_empty() || tick_now.saturating_sub(self.last_activated_tick) < 4 {
            return None;
        }
        self.last_activated_tick = tick_now;
        Some(self.command.as_str())
    }

    pub fn save_nbt(&self, root: &mut Tag) {
        root.put("Command", Tag::String(self.command.clone()));
        root.put("SuccessCount", Tag::Int(self.success_count));
        if !self.last_output.is_empty() {
            root.put("LastOutput", Tag::String(self.last_output.clone()));
        }
    }

    pub fn load_nbt(&mut self, root: &Tag) {
        self.command = root.get("Command").and_then(Tag::as_str).unwrap_or("").to_string();
        self.success_count = root.get("SuccessCount").and_then(Tag::as_int).unwrap_or(0);
        self.last_output = root.get("LastOutput").and_then(Tag::as_str).unwrap_or("").to_string();
    }
}

/// Vanilla `MinecartSpawner` `BaseSpawner` runtime state.
#[derive(Clone, Debug)]
pub struct SpawnerCartState {
    pub entity_name: String,
    pub delay: i16,
    pub min_spawn_delay: i16,
    pub max_spawn_delay: i16,
    pub spawn_count: u8,
    pub required_player_range: u8,
    pub spawn_range: u8,
}

impl Default for SpawnerCartState {
    fn default() -> Self {
        Self {
            entity_name: "pig".to_string(),
            delay: 20,
            min_spawn_delay: 200,
            max_spawn_delay: 800,
            spawn_count: 4,
            required_player_range: 16,
            spawn_range: 4,
        }
    }
}

impl SpawnerCartState {
    /// Advances the spawner minecart timer by 1 tick when a player is within `required_player_range`.
    /// Returns `Some((entity_name, spawn_count))` when ready to spawn.
    pub fn tick(&mut self, player_in_range: bool, rng: &mut u64) -> Option<(&str, u8)> {
        if !player_in_range {
            return None;
        }
        if self.delay > 0 {
            self.delay -= 1;
            return None;
        }
        let span = (i32::from(self.max_spawn_delay) - i32::from(self.min_spawn_delay)).max(1);
        self.delay = self.min_spawn_delay + super::super::mobs::next_int(rng, span) as i16;
        Some((self.entity_name.as_str(), self.spawn_count))
    }

    pub fn save_nbt(&self, root: &mut Tag) {
        root.put("Delay", Tag::Short(self.delay));
        root.put("MinSpawnDelay", Tag::Short(self.min_spawn_delay));
        root.put("MaxSpawnDelay", Tag::Short(self.max_spawn_delay));
        root.put("SpawnCount", Tag::Short(i16::from(self.spawn_count)));
        root.put("RequiredPlayerRange", Tag::Short(i16::from(self.required_player_range)));
        root.put("SpawnRange", Tag::Short(i16::from(self.spawn_range)));
        let mut ent = Tag::compound();
        ent.put("id", Tag::String(format!("minecraft:{}", self.entity_name)));
        let mut sd = Tag::compound();
        sd.put("entity", ent);
        root.put("SpawnData", sd);
    }

    pub fn load_nbt(&mut self, root: &Tag) {
        self.delay = root.get("Delay").and_then(Tag::as_short).unwrap_or(20);
        self.min_spawn_delay = root.get("MinSpawnDelay").and_then(Tag::as_short).unwrap_or(200);
        self.max_spawn_delay = root.get("MaxSpawnDelay").and_then(Tag::as_short).unwrap_or(800);
        self.spawn_count = root.get("SpawnCount").and_then(Tag::as_short).unwrap_or(4).clamp(1, 32) as u8;
        self.required_player_range = root
            .get("RequiredPlayerRange")
            .and_then(Tag::as_short)
            .unwrap_or(16)
            .clamp(1, 128) as u8;
        self.spawn_range = root.get("SpawnRange").and_then(Tag::as_short).unwrap_or(4).clamp(1, 16) as u8;
        if let Some(id) = root
            .get("SpawnData")
            .and_then(|sd| sd.get("entity"))
            .and_then(|e| e.get("id"))
            .and_then(Tag::as_str)
        {
            self.entity_name = id.strip_prefix("minecraft:").unwrap_or(id).to_string();
        }
    }
}

/// Unified per-server side-band store for vehicle containers, special minecarts,
/// mount/breeding states, and active leashes (zero overhead on unrelated entities).
#[derive(Default)]
pub struct RidingSystemState {
    leashes: LeashManager,
    containers: AHashMap<i32, VehicleContainer>,
    cmd_carts: AHashMap<i32, CommandBlockCartState>,
    spawner_carts: AHashMap<i32, SpawnerCartState>,
    mounts: AHashMap<i32, MountAndBreedState>,
}

impl RidingSystemState {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn leashes(&self) -> &LeashManager {
        &self.leashes
    }

    #[inline]
    pub fn leashes_mut(&mut self) -> &mut LeashManager {
        &mut self.leashes
    }

    pub fn container(&self, eid: i32) -> Option<&VehicleContainer> {
        self.containers.get(&eid)
    }

    pub fn container_mut(&mut self, eid: i32, default_slots: usize) -> &mut VehicleContainer {
        self.containers.entry(eid).or_insert_with(|| VehicleContainer::new(default_slots))
    }

    pub fn take_container_drops(&mut self, eid: i32) -> Vec<Stack> {
        self.containers.remove(&eid).map(|mut c| c.drain_drops()).unwrap_or_default()
    }

    pub fn cmd_cart_mut(&mut self, eid: i32) -> &mut CommandBlockCartState {
        self.cmd_carts.entry(eid).or_default()
    }

    pub fn spawner_cart_mut(&mut self, eid: i32) -> &mut SpawnerCartState {
        self.spawner_carts.entry(eid).or_default()
    }

    pub fn mount(&self, eid: i32) -> Option<&MountAndBreedState> {
        self.mounts.get(&eid)
    }

    pub fn mount_mut(&mut self, eid: i32) -> &mut MountAndBreedState {
        self.mounts.entry(eid).or_default()
    }

    pub fn remove_entity(&mut self, eid: i32) {
        self.leashes.detach(eid);
        self.containers.remove(&eid);
        self.cmd_carts.remove(&eid);
        self.spawner_carts.remove(&eid);
        self.mounts.remove(&eid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::BlockPos;
    use rine_world::DimensionId;
    use uuid::Uuid;

    #[test]
    fn leash_attach_knot_elastic_pull_snap_and_nbt_roundtrip() {
        rine_data::init();
        let fence = rine_data::get().blocks.default_state("oak_fence");
        let mut lm = LeashManager::new();
        let player_uuid = Uuid::from_u128(42);

        // Attach sheep (10) to player (1)
        assert!(lm.attach_to_entity(10, DimensionId::Overworld, 1, Some(player_uuid), false).is_some());
        assert_eq!(lm.holder_of(10), Some(1));
        assert!(lm.pairing_packet(10).is_some());

        // NBT roundtrip for entity leash
        let tag = lm.save_entity_leash_nbt(10).expect("leash nbt");
        assert_eq!(LeashManager::parse_leash_nbt(&tag), Some(Ok(player_uuid)));

        // Transfer to fence knot (50) at (5, 64, 5)
        let fpos = BlockPos::new(5, 64, 5);
        let (moved, pkts) = lm.transfer_holder_to_knot(1, DimensionId::Overworld, 50, fpos);
        assert_eq!(moved, 1);
        assert_eq!(pkts.len(), 1);
        assert_eq!(lm.holder_of(10), Some(50));

        // NBT roundtrip for fence knot leash
        let ktag = lm.save_entity_leash_nbt(10).expect("knot nbt");
        assert_eq!(LeashManager::parse_leash_nbt(&ktag), Some(Err(fpos)));

        // Elastic pull at distance 8.0 (< 12.0 snap)
        let mut out = LeashTickOut::default();
        lm.tick(
            true,
            |eid| match eid {
                10 => Some((DimensionId::Overworld, [13.0, 64.5, 5.5], 0.9)),
                50 => Some((DimensionId::Overworld, [5.5, 64.5, 5.5], 0.375)),
                _ => None,
            },
            |_, _| fence,
            &mut out,
        );
        assert_eq!(out.impulses.len(), 1);
        assert!(out.impulses[0].1[0] < 0.0, "must pull sheep toward knot");
        assert!(out.broken.is_empty());

        // Snap at distance > 12.0 -> breaks and drops lead + removes empty knot
        out = LeashTickOut::default();
        lm.tick(
            true,
            |eid| match eid {
                10 => Some((DimensionId::Overworld, [25.0, 64.5, 5.5], 0.9)),
                50 => Some((DimensionId::Overworld, [5.5, 64.5, 5.5], 0.375)),
                _ => None,
            },
            |_, _| fence,
            &mut out,
        );
        assert_eq!(out.broken.len(), 1);
        assert!(out.broken[0].3, "must drop lead");
        assert_eq!(out.empty_knots, vec![50]);
        assert!(!lm.is_leashed(10));
    }

    #[test]
    fn mount_taming_wolf_armor_genetics_breeding_and_piglin_barter() {
        rine_data::init();
        let d = rine_data::get();
        let mut rng = 777u64;

        // 1. Wolf armor absorbs damage & repairs with armadillo_scute
        let mut ms = MountAndBreedState::default();
        let wa_id = d.items.by_name("wolf_armor").unwrap().id;
        ms.body_armor = Stack::new(wa_id, 1);
        let (wolf_dmg, broke, _) = ms.absorb_wolf_armor_damage(10.0, false);
        assert_eq!(wolf_dmg, 0.0);
        assert!(!broke);
        assert_eq!(ms.body_armor.damage, 10);
        assert!(ms.repair_wolf_armor());
        assert_eq!(ms.body_armor.damage, 2);

        // 2. Horse + Donkey = Mule; Frog = FrogPregnant; Turtle = TurtleGravid; Sniffer = SnifferEgg
        assert_eq!(resolve_breed_pair("horse", "donkey"), Some(SpecialBreedOutcome::Baby("mule")));
        assert_eq!(resolve_breed_pair("frog", "frog"), Some(SpecialBreedOutcome::FrogPregnant));
        assert_eq!(resolve_breed_pair("turtle", "turtle"), Some(SpecialBreedOutcome::TurtleGravid));
        assert_eq!(resolve_breed_pair("sniffer", "sniffer"), Some(SpecialBreedOutcome::SnifferEgg));

        // 3. Horse genetics & Panda genetics
        let ha = HorseGenetics::random(&mut rng);
        let hb = HorseGenetics::random(&mut rng);
        let child = HorseGenetics::breed(ha, hb, &mut rng);
        assert!((15.0..=30.0).contains(&child.max_health));
        assert!((0.1125..=0.3375).contains(&child.movement_speed));
        assert!((0.4..=1.0).contains(&child.jump_strength));

        assert_eq!(PandaGene::displayed_gene(PandaGene::Brown, PandaGene::Brown), PandaGene::Brown);
        assert_eq!(PandaGene::displayed_gene(PandaGene::Brown, PandaGene::Normal), PandaGene::Normal);

        // 4. Brown mooshroom flower -> suspicious_stew
        let dandelion = d.items.by_name("dandelion").unwrap().id;
        assert!(ms.feed_mooshroom_flower(dandelion));
        let stew = ms.take_mooshroom_stew().expect("suspicious stew");
        assert_eq!(stew.item, d.items.by_name("suspicious_stew").unwrap().id);

        // 5. Piglin 120-tick admire -> vanilla barter loot table
        assert!(ms.start_piglin_admire());
        let mut drop = None;
        for _ in 0..120 {
            if let Some(s) = ms.tick_piglin_admire(&mut rng) {
                drop = Some(s);
            }
        }
        assert!(drop.is_some_and(|s| !s.is_empty()), "piglin must drop barter item after 120 ticks");

        // 6. Vehicle containers, comparator signal, passenger limits & offsets
        assert!(!can_add_passenger("oak_boat", 1.375, false, 1.4, false, 0), "wide mob (ravager/iron_golem) must not fit in boat");
        assert!(can_add_passenger("oak_boat", 1.375, false, 0.9, false, 1));
        assert!(!can_add_passenger("oak_boat", 1.375, false, 0.9, false, 2));
        assert_eq!(max_passengers_for("happy_ghast", false), 4);

        let mut vc = VehicleContainer::new(27);
        let iron = Stack::new(d.items.by_name("iron_ingot").unwrap().id, 64);
        assert!(vc.insert_stack(iron).is_empty());
        assert!(vc.comparator_signal() >= 1);
        let mut nbt = Tag::compound();
        vc.save_nbt(&mut nbt);
        let mut vc2 = VehicleContainer::new(27);
        vc2.load_nbt(&nbt);
        assert_eq!(vc2.slot(0).count, 64);
    }
}
