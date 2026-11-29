//! Survival stats: hunger, saturation, exhaustion, eating, regeneration,
//! starvation, drowning, void and lava damage.
//!
//! Numbers follow vanilla 26.3 `FoodData`, `FoodConstants` and the
//! `causeFoodExhaustion` call sites in `Player` / `ServerPlayer`.
//!
//! Per-player state lives in a thread-local map. The game loop runs on one
//! thread, and every entry is keyed by slot and checked against the eid, so a
//! reused slot never inherits the previous player's state.

use super::interact;
use crate::stack::Stack;
use super::Game;
use crate::out;
use std::cell::RefCell;
use std::sync::OnceLock;

const MAX_FOOD: i32 = 20;
const MAX_HEALTH: f32 = 20.0;
/// `FoodConstants.EXHAUSTION_DROP`: exhaustion spent per saturation/food point.
const EXHAUSTION_DROP: f32 = 4.0;
/// `FoodData.addExhaustion` cap.
const EXHAUSTION_CAP: f32 = 40.0;
/// `FoodConstants.EXHAUSTION_HEAL`: exhaustion caused by an unsaturated regen tick.
const EXHAUSTION_HEAL: f32 = 6.0;
const EXHAUSTION_JUMP: f32 = 0.05;
const EXHAUSTION_SPRINT_JUMP: f32 = 0.2;
/// Per metre, horizontal.
const EXHAUSTION_SPRINT: f32 = 0.1;
/// Per metre, swimming or underwater.
const EXHAUSTION_SWIM: f32 = 0.01;
/// Exhaustion for a melee hit landed by the player.
pub const EXHAUSTION_ATTACK: f32 = 0.1;
/// Exhaustion for damage taken.
pub const EXHAUSTION_DAMAGE: f32 = 0.1;
/// Exhaustion for breaking a block.
pub const EXHAUSTION_MINE: f32 = 0.005;

const HEAL_TICKS_SATURATED: u32 = 10;
const HEAL_TICKS: u32 = 80;
const HEAL_LEVEL: i32 = 18;
const STARVE_TICKS: u32 = 80;

const MAX_AIR: i32 = 300;
const AIR_RECOVER: i32 = 4;
const DROWN_AT: i32 = -20;
const DROWN_DAMAGE: f32 = 2.0;
const ENV_DAMAGE: f32 = 4.0;
/// Environmental damage repeats every 10 ticks while the player stays exposed.
const ENV_PERIOD: u32 = 10;
const VOID_Y: f64 = -128.0;
/// Position jumps larger than this are teleports, not movement.
const TELEPORT_DIST: f64 = 8.0;

const LIVING_FLAGS_INDEX: u8 = 8;
const AIR_INDEX: u8 = 1;
const LIVING_FLAG_HAND_ACTIVE: u8 = 0x01;
const LIVING_FLAG_OFF_HAND: u8 = 0x02;
const ENTITY_EVENT_USE_COMPLETE: i8 = 9;

/// Sound categories (`SoundSource` ordinals).
pub const SOUND_NEUTRAL: i32 = 6;
const SOUND_PLAYERS: i32 = 7;
const EAT_SOUND: &str = "minecraft:entity.generic.eat";
const BURP_SOUND: &str = "minecraft:entity.player.burp";
const SMALL_FALL: &str = "minecraft:entity.player.small_fall";
const BIG_FALL: &str = "minecraft:entity.player.big_fall";
const HONEY_SLIDE: &str = "minecraft:block.honey_block.slide";
/// `Attributes.SAFE_FALL_DISTANCE` default for players.
const SAFE_FALL_DISTANCE: f64 = 3.0;

/// Hunger state a player carries besides the fields on `Player`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub health: f32,
    pub food: i32,
    pub saturation: f32,
    pub exhaustion: f32,
    pub timer: u32,
}

/// Side effects `food_tick` asks the caller to apply.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct HungerOut {
    /// One point of starvation damage (NORMAL difficulty, stops at 1 HP).
    pub starve: bool,
}

pub fn add_exhaustion(s: &mut Stats, amount: f32) {
    s.exhaustion = (s.exhaustion + amount).min(EXHAUSTION_CAP);
}

/// One tick of vanilla `FoodData.tick` for NORMAL difficulty.
pub fn food_tick(s: &mut Stats) -> HungerOut {
    food_tick_with(s, MAX_HEALTH, true)
}

/// Vanilla `FoodData.tick` parameterized by player `max_health` and the
/// `natural_health_regeneration` gamerule.
pub fn food_tick_with(s: &mut Stats, max_health: f32, natural_regen: bool) -> HungerOut {
    let mut out = HungerOut::default();
    if s.exhaustion > EXHAUSTION_DROP {
        s.exhaustion -= EXHAUSTION_DROP;
        if s.saturation > 0.0 {
            s.saturation = (s.saturation - 1.0).max(0.0);
        } else {
            s.food = (s.food - 1).max(0);
        }
    }
    let hurt = natural_regen && s.health < max_health;
    if hurt && s.food >= MAX_FOOD && s.saturation > 0.0 {
        s.timer += 1;
        if s.timer >= HEAL_TICKS_SATURATED {
            let spent = s.saturation.min(6.0);
            s.health = (s.health + spent / 6.0).min(max_health);
            add_exhaustion(s, spent);
            s.timer = 0;
        }
    } else if hurt && s.food >= HEAL_LEVEL {
        s.timer += 1;
        if s.timer >= HEAL_TICKS {
            s.health = (s.health + 1.0).min(max_health);
            add_exhaustion(s, EXHAUSTION_HEAL);
            s.timer = 0;
        }
    } else if s.food <= 0 {
        s.timer += 1;
        if s.timer >= STARVE_TICKS {
            out.starve = s.health > 1.0;
            s.timer = 0;
        }
    } else {
        s.timer = 0;
    }
    out
}

/// Vanilla `FoodData.add`: food is clamped to 0..=20, saturation to 0..=food.
pub fn apply_food(s: &mut Stats, nutrition: i32, saturation: f32) {
    s.food = (s.food + nutrition).clamp(0, MAX_FOOD);
    s.saturation = (s.saturation + saturation).clamp(0.0, s.food as f32);
}

/// Exhaustion caused by moving this tick. `horiz` and `dist` are in blocks.
pub fn move_exhaustion(sprinting: bool, eye_in_water: bool, feet_in_water: bool, horiz: f64, dist: f64) -> f32 {
    if eye_in_water {
        EXHAUSTION_SWIM * dist as f32
    } else if feet_in_water {
        EXHAUSTION_SWIM * horiz as f32
    } else if sprinting {
        EXHAUSTION_SPRINT * horiz as f32
    } else {
        0.0
    }
}

pub fn jump_exhaustion(sprinting: bool) -> f32 {
    if sprinting {
        EXHAUSTION_SPRINT_JUMP
    } else {
        EXHAUSTION_JUMP
    }
}

/// Air supply step. Returns true when the player takes drowning damage.
pub fn air_tick(air: &mut i32, eye_in_water: bool) -> bool {
    if eye_in_water {
        *air -= 1;
        if *air <= DROWN_AT {
            *air = 0;
            return true;
        }
    } else if *air < MAX_AIR {
        *air = (*air + AIR_RECOVER).min(MAX_AIR);
    }
    false
}

/// Exposure damage (void, lava). Hits on the first exposed tick, then every
/// `ENV_PERIOD` ticks, and the cooldown resets once the player is out.
fn env_tick(cooldown: &mut u32, exposed: bool) -> bool {
    if !exposed {
        *cooldown = 0;
        return false;
    }
    if *cooldown == 0 {
        *cooldown = ENV_PERIOD - 1;
        true
    } else {
        *cooldown -= 1;
        false
    }
}

#[derive(Clone, Copy, Debug)]
struct FoodProps {
    nutrition: i32,
    saturation: f32,
    always: bool,
}

const F_WATER: u16 = 1 << 0;
const F_LAVA: u16 = 1 << 1;
const F_CLIMBABLE: u16 = 1 << 2;
const F_HONEY: u16 = 1 << 3;
const F_FIRE: u16 = 1 << 4;
const F_SOUL_FIRE: u16 = 1 << 5;
const F_CAMPFIRE_LIT: u16 = 1 << 6;
const F_SOUL_CAMPFIRE_LIT: u16 = 1 << 7;
const F_MAGMA: u16 = 1 << 8;
const F_CACTUS: u16 = 1 << 9;
const F_BERRY_BUSH: u16 = 1 << 10;
const F_POWDER_SNOW: u16 = 1 << 11;

const SHIELD_BLOCK_DELAY_TICKS: u64 = 5;
pub const SHIELD_DISABLE_SOUND: &str = "minecraft:item.shield.break";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum LandKind {
    Normal = 0,
    Hay = 1,
    Slime = 2,
    Honey = 3,
    PowderSnow = 4,
    HalfFall = 5,
}

struct SurvivalLut {
    flags: Vec<u16>,
    land: Vec<LandKind>,
    food: Vec<Option<FoodProps>>,
    eat_ticks: Vec<u32>,
}

static SURVIVAL_LUT: OnceLock<SurvivalLut> = OnceLock::new();

fn survival_lut() -> &'static SurvivalLut {
    SURVIVAL_LUT.get_or_init(|| {
        let d = rine_data::get();
        let n_blocks = d.blocks.states.len();
        let mut flags = vec![0u16; n_blocks];
        let mut land = vec![LandKind::Normal; n_blocks];
        for s in 0..n_blocks {
            let st = s as u16;
            let mut fl = 0u16;
            if d.blocks.has(st, rine_data::blocks::flag::WATER) {
                fl |= F_WATER;
            }
            if d.blocks.has(st, rine_data::blocks::flag::LAVA) {
                fl |= F_LAVA;
            }
            let name = d.blocks.block_of(st).name.as_str();
            if climbable(name) {
                fl |= F_CLIMBABLE;
            }
            match name {
                "minecraft:honey_block" => fl |= F_HONEY,
                "minecraft:fire" => fl |= F_FIRE,
                "minecraft:soul_fire" => fl |= F_SOUL_FIRE,
                "minecraft:campfire" if d.blocks.get_prop(st, "lit") == Some("true") => fl |= F_CAMPFIRE_LIT,
                "minecraft:soul_campfire" if d.blocks.get_prop(st, "lit") == Some("true") => fl |= F_SOUL_CAMPFIRE_LIT,
                "minecraft:magma_block" => fl |= F_MAGMA,
                "minecraft:cactus" => fl |= F_CACTUS,
                "minecraft:sweet_berry_bush" if d.blocks.get_prop(st, "age") != Some("0") => fl |= F_BERRY_BUSH,
                "minecraft:powder_snow" => fl |= F_POWDER_SNOW,
                _ => {}
            }
            flags[s] = fl;
            land[s] = match name {
                "minecraft:hay_block" => LandKind::Hay,
                "minecraft:slime_block" => LandKind::Slime,
                "minecraft:honey_block" => LandKind::Honey,
                "minecraft:powder_snow" => LandKind::PowderSnow,
                n if n.ends_with("_bed") || n.contains("shelf_mushroom") => LandKind::HalfFall,
                _ => LandKind::Normal,
            };
        }
        let n_items = d.items.items.len();
        let mut food = Vec::with_capacity(n_items);
        let mut eat_ticks = Vec::with_capacity(n_items);
        for it in &d.items.items {
            let fp = it.food.as_ref().and_then(|v| {
                let nutrition = v.get("nutrition")?.as_i64()? as i32;
                let saturation = v.get("saturation")?.as_f64()? as f32;
                let always = v.get("canAlwaysEat").and_then(|b| b.as_bool()).unwrap_or(false);
                Some(FoodProps { nutrition, saturation, always })
            });
            food.push(fp);
            let ticks = if it.name == "minecraft:dried_kelp" {
                16
            } else if it.name == "minecraft:honey_bottle" {
                40
            } else {
                32
            };
            eat_ticks.push(ticks);
        }
        SurvivalLut { flags, land, food, eat_ticks }
    })
}

/// Food data from the generated items table. `None` for non-food items.
fn food_of(item: u32) -> Option<FoodProps> {
    survival_lut().food.get(item as usize).copied().flatten()
}

fn eat_ticks(item: u32) -> u32 {
    survival_lut().eat_ticks.get(item as usize).copied().unwrap_or(32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UseKind {
    Consume,
    Shield,
    Bow,
    Crossbow { charge_ticks: u32, played_start: bool, played_mid: bool },
    Trident,
    Spyglass,
    GoatHorn,
}

#[derive(Clone, Copy, Debug)]
struct ActiveUse {
    kind: UseKind,
    inv_slot: usize,
    item: u32,
    off_hand: bool,
    start: u64,
    ticks: u32,
}

#[derive(Debug)]
struct PlayerSurvival {
    eid: i32,
    using: Option<ActiveUse>,
    shield_cooldown_until: u64,
    pearl_cooldown_until: u64,
    exhaustion: f32,
    timer: u32,
    last_pos: Option<[f64; 3]>,
    prev_on_ground: bool,
    air: i32,
    air_sent: i32,
    env_cooldown: u32,
    hazard_cooldown: u32,
}

impl PlayerSurvival {
    fn new(eid: i32) -> Self {
        Self {
            eid,
            using: None,
            shield_cooldown_until: 0,
            pearl_cooldown_until: 0,
            exhaustion: 0.0,
            timer: 0,
            last_pos: None,
            prev_on_ground: false,
            air: MAX_AIR,
            air_sent: MAX_AIR,
            env_cooldown: 0,
            hazard_cooldown: 0,
        }
    }

    /// Called while dead. `air_sent` is kept so the client gets the new air
    /// value after respawn.
    fn reset(&mut self) {
        self.using = None;
        self.shield_cooldown_until = 0;
        self.pearl_cooldown_until = 0;
        self.exhaustion = 0.0;
        self.timer = 0;
        self.last_pos = None;
        self.prev_on_ground = false;
        self.air = MAX_AIR;
        self.env_cooldown = 0;
        self.hazard_cooldown = 0;
    }
}

/// Vanilla `Player.getProjectile` search order for arrows: offhand -> hotbar -> main inventory.
fn find_arrow_slot(inv: &super::player::Inventory) -> Option<usize> {
    if !inv.slots[45].is_empty() && (crate::combat_data::item(inv.slots[45].item).is_arrow() || crate::item_use::is_arrow_item(inv.slots[45].item)) {
        return Some(45);
    }
    for s in 36..45 {
        if !inv.slots[s].is_empty() && (crate::combat_data::item(inv.slots[s].item).is_arrow() || crate::item_use::is_arrow_item(inv.slots[s].item)) {
            return Some(s);
        }
    }
    for s in 9..36 {
        if !inv.slots[s].is_empty() && (crate::combat_data::item(inv.slots[s].item).is_arrow() || crate::item_use::is_arrow_item(inv.slots[s].item)) {
            return Some(s);
        }
    }
    None
}

/// Crossbow ammo search (`CrossbowItem.getSupportedHeldProjectiles`): offhand firework first, else arrow.
fn find_crossbow_ammo(inv: &super::player::Inventory) -> Option<usize> {
    if !inv.slots[45].is_empty() && crate::item_use::is_firework(inv.slots[45].item) {
        return Some(45);
    }
    find_arrow_slot(inv)
}

thread_local! {
    static STATE: RefCell<Vec<Option<PlayerSurvival>>> = RefCell::new(Vec::new());
}

fn take_state(slot: usize, eid: i32) -> PlayerSurvival {
    STATE.with(|m| {
        let mut v = m.borrow_mut();
        match v.get_mut(slot).and_then(|s| s.take()) {
            Some(s) if s.eid == eid => s,
            _ => PlayerSurvival::new(eid),
        }
    })
}

fn put_state(slot: usize, st: PlayerSurvival) {
    STATE.with(|m| {
        let mut v = m.borrow_mut();
        if v.len() <= slot {
            v.resize_with(slot + 1, || None);
        }
        v[slot] = Some(st);
    });
}

fn prune(g: &Game) {
    STATE.with(|m| {
        let mut v = m.borrow_mut();
        for (slot, entry) in v.iter_mut().enumerate() {
            if let Some(s) = entry.as_ref() {
                let alive = g.players.get(slot).and_then(|p| p.as_ref()).is_some_and(|p| p.eid == s.eid);
                if !alive {
                    *entry = None;
                }
            }
        }
    });
}

/// Block facts around the player, read before any mutable borrow of `Game`.
#[derive(Clone, Copy, Debug, Default)]
struct Probe {
    eye_in_water: bool,
    feet_in_water: bool,
    feet_in_lava: bool,
    feet_climbable: bool,
    feet_honey: bool,
    feet_fire: bool,
    feet_soul_fire: bool,
    feet_campfire: bool,
    feet_soul_campfire: bool,
    feet_cactus: bool,
    feet_berry_bush: bool,
    feet_powder_snow: bool,
    below_magma: bool,
}

impl Probe {
    fn at(g: &Game, pos: [f64; 3], eye: [f64; 3]) -> Self {
        let lut = survival_lut();
        let (fx, fy, fz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
        let (ex, ey, ez) = (eye[0].floor() as i32, eye[1].floor() as i32, eye[2].floor() as i32);
        let by = (pos[1] - 0.2).floor() as i32;
        let f_valid = (rine_world::MIN_Y..=rine_world::MAX_Y).contains(&fy);
        let e_valid = (rine_world::MIN_Y..=rine_world::MAX_Y).contains(&ey);
        let b_valid = (rine_world::MIN_Y..=rine_world::MAX_Y).contains(&by);
        let fcp = rine_world::ChunkPos::new(fx >> 4, fz >> 4);
        let ecp = rine_world::ChunkPos::new(ex >> 4, ez >> 4);
        let mut feet_fl = 0u16;
        let mut eye_fl = 0u16;
        let mut below_fl = 0u16;
        if let Some(fslot) = g.world.chunks.get(&fcp) {
            if f_valid {
                let fst = fslot.chunk.get(fx & 15, fy, fz & 15);
                feet_fl = lut.flags.get(fst as usize).copied().unwrap_or(0);
            }
            if b_valid {
                let bst = fslot.chunk.get(fx & 15, by, fz & 15);
                below_fl = lut.flags.get(bst as usize).copied().unwrap_or(0);
            }
            if e_valid && ecp == fcp {
                let est = fslot.chunk.get(ex & 15, ey, ez & 15);
                eye_fl = lut.flags.get(est as usize).copied().unwrap_or(0);
            }
        }
        if e_valid && ecp != fcp {
            if let Some(eslot) = g.world.chunks.get(&ecp) {
                let est = eslot.chunk.get(ex & 15, ey, ez & 15);
                eye_fl = lut.flags.get(est as usize).copied().unwrap_or(0);
            }
        }
        Self {
            eye_in_water: eye_fl & F_WATER != 0,
            feet_in_water: feet_fl & F_WATER != 0,
            feet_in_lava: feet_fl & F_LAVA != 0,
            feet_climbable: feet_fl & F_CLIMBABLE != 0,
            feet_honey: feet_fl & F_HONEY != 0,
            feet_fire: feet_fl & F_FIRE != 0,
            feet_soul_fire: feet_fl & F_SOUL_FIRE != 0,
            feet_campfire: feet_fl & F_CAMPFIRE_LIT != 0,
            feet_soul_campfire: feet_fl & F_SOUL_CAMPFIRE_LIT != 0,
            feet_cactus: feet_fl & F_CACTUS != 0,
            feet_berry_bush: feet_fl & F_BERRY_BUSH != 0,
            feet_powder_snow: feet_fl & F_POWDER_SNOW != 0,
            below_magma: below_fl & F_MAGMA != 0,
        }
    }
}

fn send_meta(g: &mut Game, slot: usize, frame: bytes::Bytes, to_trackers: bool) {
    let Some(p) = g.player(slot) else { return };
    let eid = p.eid;
    p.out.push(frame.clone());
    if to_trackers {
        super::track::send_to_trackers(g, eid, &frame);
    }
}

/// Living entity flags (index 8): hand active and off-hand bits drive the eating pose.
fn set_living_flags(g: &mut Game, slot: usize, flags: u8) {
    let Some(eid) = g.player(slot).map(|p| p.eid) else { return };
    let f = out::frame(out::Meta::new(eid).byte(LIVING_FLAGS_INDEX, flags).finish());
    send_meta(g, slot, f, true);
}

fn shrink_slot(p: &mut super::player::Player, inv_slot: usize) {
    let s = &mut p.inv.slots[inv_slot];
    s.count -= 1;
    if s.count <= 0 { *s = Stack::EMPTY; }
    let (sid, cur) = (p.inv.state_id, p.inv.slots[inv_slot].clone());
    p.send(out::container_slot(0, sid, inv_slot as i16, &cur));
}

fn begin_use(slot: usize, eid: i32, u: ActiveUse) -> u8 {
    let flags = LIVING_FLAG_HAND_ACTIVE | if u.off_hand { LIVING_FLAG_OFF_HAND } else { 0 };
    let mut st = take_state(slot, eid);
    st.using = Some(u);
    put_state(slot, st);
    flags
}

fn raycast_any(world: &super::world::World, eye: [f64; 3], yaw: f32, pitch: f32, reach: f64) -> Option<(rine_protocol::BlockPos, [f64; 3], u16)> {
    let (yr, pr) = ((yaw as f64).to_radians(), (pitch as f64).to_radians());
    let dir = [-yr.sin() * pr.cos(), -pr.sin(), yr.cos() * pr.cos()];
    let b = &rine_data::get().blocks;
    for i in 1..=((reach / 0.1) as i32) {
        let d = i as f64 * 0.1;
        let hit = [eye[0] + dir[0] * d, eye[1] + dir[1] * d, eye[2] + dir[2] * d];
        let bp = rine_protocol::BlockPos::new(hit[0].floor() as i32, hit[1].floor() as i32, hit[2].floor() as i32);
        if !world.is_loaded(bp.x, bp.z) { break; }
        let st = world.get_block(bp.x, bp.y, bp.z);
        if !b.is_air(st) { return Some((bp, hit, st)); }
    }
    None
}

/// Serverbound use_item (right click in air).
pub fn use_item(g: &mut Game, slot: usize, hand: i32, seq: i32) {
    use crate::item_use::ItemUseKind as Uk;
    let now = g.tick;
    if super::fluids::use_bucket(g, slot, hand) || g.spawn_egg_use_air(slot, hand) {
        if let Some(p) = g.player(slot) { p.ack(seq); }
        return;
    }
    let Some(p) = g.player(slot) else { return };
    p.ack(seq);
    if p.dead || p.gamemode == 3 { return; }
    let off_hand = hand == 1;
    let inv_slot = if off_hand { 45 } else { 36 + p.held as usize };
    let stack = p.inv.slots[inv_slot].clone();
    if stack.is_empty() || p.cooldowns.get(&stack.item).is_some_and(|&ready| now < ready) { return; }
    let eid = p.eid;
    let ic = crate::combat_data::item(stack.item);
    let ukind = crate::item_use::kind(stack.item);
    let (pos, eye, yaw, pitch, vel, on_ground, creative, fall_flying) = (p.pos, p.eye(), p.yaw, p.pitch, p.vel, p.on_ground, p.gamemode == 1, p.fall_flying);
    let seed = now.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);

    // Firework rocket boost while fall-flying (`FireworkRocketItem.use`)
    if ukind == Uk::FireworkRocket {
        if !fall_flying { return; }
        if !creative { shrink_slot(p, inv_slot); }
        super::entity_data::spawn_firework_rocket(&mut g.entities, &mut g.next_eid, eid, pos, vel, &stack, Some((slot, eid)), false, seed);
        super::track::sound_near(g, "minecraft:entity.firework_rocket.launch", 9, pos, 3.0, 1.0, None);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Shield raise (`ShieldItem.use` + `BlocksAttacks`, 5-tick block delay)
    if ic.is_shield() {
        let mut st = take_state(slot, eid);
        if now < st.shield_cooldown_until { put_state(slot, st); return; }
        st.using = Some(ActiveUse { kind: UseKind::Shield, inv_slot, item: stack.item, off_hand, start: now, ticks: u32::MAX });
        put_state(slot, st);
        set_living_flags(g, slot, LIVING_FLAG_HAND_ACTIVE | if off_hand { LIVING_FLAG_OFF_HAND } else { 0 });
        return;
    }

    // Bow draw (`BowItem.use`)
    if ic.is_bow() {
        if !creative && find_arrow_slot(&p.inv).is_none() { return; }
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Bow, inv_slot, item: stack.item, off_hand, start: now, ticks: 72000 });
        set_living_flags(g, slot, f);
        return;
    }

    // Crossbow (`CrossbowItem.use`): fire if charged, else start charging
    if ukind == Uk::Crossbow {
        let charged = crate::item_use::crossbow_charged(&stack);
        if !charged.is_empty() {
            let mut next_stack = stack.clone();
            crate::item_use::set_crossbow_charged(&mut next_stack, &[]);
            if let Some(p) = g.player(slot) {
                p.inv.slots[inv_slot] = next_stack;
                let (sid, cur) = (p.inv.state_id, p.inv.slots[inv_slot].clone());
                p.send(out::container_slot(0, sid, inv_slot as i16, &cur));
            }
            let has_fw = charged.iter().any(|s| crate::item_use::is_firework(s.item));
            let power = if has_fw { 1.6f32 } else { 3.15f32 };
            let angles: &[f32] = if charged.len() >= 3 { &[-10.0, 0.0, 10.0] } else { &[0.0] };
            let shoot_pos = [eye[0], eye[1] - 0.15, eye[2]];
            let mut wear = 0i32;
            for (i, proj) in charged.iter().enumerate() {
                let dir = crate::item_use::multishot_direction(yaw, pitch, angles.get(i).copied().unwrap_or(0.0));
                if crate::item_use::is_firework(proj.item) {
                    let v = [dir[0] * power as f64, dir[1] * power as f64, dir[2] * power as f64];
                    super::entity_data::spawn_firework_rocket(&mut g.entities, &mut g.next_eid, eid, shoot_pos, v, proj, None, true, seed ^ (i as u64));
                    wear += 3;
                } else {
                    let ak = if rine_data::get().items.get(proj.item).is_some_and(|it| it.name == "minecraft:spectral_arrow") {
                        super::projectile::ArrowKind::Spectral
                    } else {
                        super::projectile::ArrowKind::Normal
                    };
                    let pickup = if creative || i > 0 { 2 } else { 1 };
                    super::entity_data::spawn_directed_arrow(&mut g.entities, &mut g.next_eid, eid, shoot_pos, dir, power, 2.0, pickup, true, ak);
                    wear += 1;
                }
                let sp = if i == 0 { 1.0 } else { 1.0 / (super::entity::rand_f64(seed ^ (i as u64)) as f32 * 0.5 + 1.8) + if (i & 1) == 1 { 0.63 } else { 0.43 } };
                super::track::sound_near(g, "minecraft:item.crossbow.shoot", SOUND_PLAYERS, eye, 1.0, sp, None);
            }
            super::durability::wear(g, slot, inv_slot, wear.max(1));
            super::track::equipment_changed(g, slot);
            return;
        }
        if !creative && find_crossbow_ammo(&p.inv).is_none() { return; }
        let ct = crate::item_use::crossbow_charge_ticks(&stack);
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Crossbow { charge_ticks: ct, played_start: false, played_mid: false }, inv_slot, item: stack.item, off_hand, start: now, ticks: 72000 });
        set_living_flags(g, slot, f);
        return;
    }

    // Trident draw (`TridentItem.use`)
    if ukind == Uk::Trident {
        if stack.damage + 1 >= 250 { return; }
        if crate::item_use::trident_riptide_strength(&stack) > 0.0 {
            let probe = Probe::at(g, pos, eye);
            if !(probe.feet_in_water || probe.eye_in_water || g.cs.world.weather.raining) { return; }
        }
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Trident, inv_slot, item: stack.item, off_hand, start: now, ticks: 72000 });
        set_living_flags(g, slot, f);
        return;
    }

    // Wind charge (`WindChargeItem.use`, 10-tick cooldown)
    if ukind == Uk::WindCharge {
        if let Some(p) = g.player(slot) {
            p.cooldowns.insert(stack.item, now.saturating_add(10));
            p.send(out::cooldown("minecraft:wind_charge", 10));
            if !creative { shrink_slot(p, inv_slot); }
        }
        let v = super::projectile::shoot_from_rotation(yaw, pitch, 0.0, 1.5, 1.0, vel, on_ground, seed);
        super::entity_data::spawn_hurting_proj(&mut g.entities, &mut g.next_eid, super::projectile::HurtingProjKind::WindCharge, eid, eye, v);
        let sp = 0.4 / (super::entity::rand_f64(seed) as f32 * 0.4 + 0.8);
        super::track::sound_near(g, "minecraft:entity.wind_charge.throw", SOUND_NEUTRAL, eye, 0.5, sp, None);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Throwables (`Snowball`, `Egg`, `EnderPearl`, `ExperienceBottle`, `SplashPotion`, `LingeringPotion`)
    let throwable = if ic.is_snowball() {
        Some((super::entity::ThrowableKind::Snowball, "minecraft:entity.snowball.throw", 0.0f32, 1.5f32, false))
    } else if ic.is_egg() {
        Some((super::entity::ThrowableKind::Egg, "minecraft:entity.egg.throw", 0.0, 1.5, false))
    } else if ic.is_ender_pearl() {
        Some((super::entity::ThrowableKind::EnderPearl, "minecraft:entity.ender_pearl.throw", 0.0, 1.5, false))
    } else if ukind == Uk::ExperienceBottle {
        Some((super::entity::ThrowableKind::ExperienceBottle, "minecraft:entity.experience_bottle.throw", -20.0, 0.7, false))
    } else if ukind == Uk::SplashPotion {
        Some((super::entity::ThrowableKind::SplashPotion { effect: crate::item_use::potion_effect_code(&stack) }, "minecraft:entity.splash_potion.throw", -20.0, 0.5, true))
    } else if ukind == Uk::LingeringPotion {
        Some((super::entity::ThrowableKind::LingeringPotion { effect: crate::item_use::potion_effect_code(&stack) }, "minecraft:entity.lingering_potion.throw", -20.0, 0.5, true))
    } else {
        None
    };
    if let Some((tkind, sound, roll, speed, send_meta_item)) = throwable {
        if tkind == super::entity::ThrowableKind::EnderPearl {
            let mut st = take_state(slot, eid);
            if now < st.pearl_cooldown_until { put_state(slot, st); return; }
            st.pearl_cooldown_until = now.saturating_add(20);
            put_state(slot, st);
        }
        if let Some(p) = g.player(slot) {
            if !creative { shrink_slot(p, inv_slot); }
            if tkind == super::entity::ThrowableKind::EnderPearl {
                p.cooldowns.insert(stack.item, now.saturating_add(20));
                p.send(out::cooldown("minecraft:ender_pearl", 20));
            }
        }
        let meta_stack = send_meta_item.then(|| stack.with_count(1));
        super::entity_data::spawn_throwable_with(&mut g.entities, &mut g.next_eid, tkind, eid, eye, yaw, pitch, roll, speed, vel, on_ground, meta_stack.as_ref(), seed);
        let sp = 0.4 / (super::entity::rand_f64(seed) as f32 * 0.4 + 0.8);
        super::track::sound_near(g, sound, SOUND_NEUTRAL, eye, 0.5, sp, None);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Eye of Ender (`EnderEyeItem.use`)
    if ukind == Uk::EnderEye {
        if !creative { shrink_slot(p, inv_slot); }
        let angle = (g.world_seed as u64 % 360) as f64 * std::f64::consts::PI / 180.0;
        let (tx, tz) = ((angle.cos() * 1536.0) as i32, (angle.sin() * 1536.0) as i32);
        let survive = super::entity::rand_f64(seed) < 0.8;
        super::entity_data::spawn_eye_of_ender(&mut g.entities, &mut g.next_eid, eid, [pos[0], pos[1] + 0.9, pos[2]], tx, tz, survive);
        let sp = 0.33 + super::entity::rand_f64(seed ^ 7) as f32 * 0.17;
        super::track::sound_near(g, "minecraft:entity.ender_eye.launch", SOUND_NEUTRAL, pos, 1.0, sp, None);
        if !creative { super::track::equipment_changed(g, slot); }
        return;
    }

    // Fishing rod cast / retrieve (`FishingRodItem.use`)
    if ukind == Uk::FishingRod {
        let existing = p.fishing_bobber.and_then(|beid| g.entities.slot_of(beid).filter(|&i| !g.entities.list[i].removed));
        let sp = 0.4 / (super::entity::rand_f64(seed) as f32 * 0.4 + 0.8);
        if let Some(idx) = existing {
            g.entities.list[idx].removed = true;
            if let Some(p) = g.player(slot) { p.fishing_bobber = None; }
            super::durability::wear(g, slot, inv_slot, 1);
            super::track::sound_near(g, "minecraft:entity.fishing_bobber.retrieve", SOUND_NEUTRAL, eye, 1.0, sp, None);
        } else {
            let beid = super::entity_data::spawn_fishing_bobber(&mut g.entities, &mut g.next_eid, eid, eye, yaw, pitch, seed);
            if let Some(p) = g.player(slot) { p.fishing_bobber = Some(beid); }
            super::track::sound_near(g, "minecraft:entity.fishing_bobber.throw", SOUND_NEUTRAL, eye, 0.5, sp, None);
        }
        return;
    }

    // Spyglass & Goat Horn
    if ukind == Uk::Spyglass {
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Spyglass, inv_slot, item: stack.item, off_hand, start: now, ticks: 1200 });
        set_living_flags(g, slot, f);
        super::track::sound_near(g, "minecraft:item.spyglass.use", SOUND_PLAYERS, eye, 1.0, 1.0, None);
        return;
    }
    if ukind == Uk::GoatHorn {
        let (sound, vol, cd) = crate::item_use::goat_horn_spec(&stack);
        if let Some(p) = g.player(slot) {
            p.cooldowns.insert(stack.item, now.saturating_add(cd as u64));
            p.send(out::cooldown("minecraft:goat_horn", cd as i32));
        }
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::GoatHorn, inv_slot, item: stack.item, off_hand, start: now, ticks: cd });
        set_living_flags(g, slot, f);
        super::track::sound_near(g, sound, 2, eye, vol, 1.0, None);
        return;
    }

    // Glass Bottle water fill (`BottleItem.use`)
    if ukind == Uk::GlassBottle {
        if let Some((_, _, st)) = raycast_any(&g.world, eye, yaw, pitch, if creative { 5.0 } else { 4.5 }) {
            if rine_data::get().blocks.has(st, rine_data::blocks::flag::WATER) {
                g.give_or_drop_slot(slot, inv_slot, crate::item_use::water_potion_stack());
                super::track::sound_near(g, "minecraft:item.bottle.fill", SOUND_NEUTRAL, eye, 1.0, 1.0, None);
            }
        }
        return;
    }

    // Boat / Raft placement (`BoatItem.use`)
    if let Uk::Boat(boat_ty) = ukind {
        if let Some((bp, hit, _)) = raycast_any(&g.world, eye, yaw, pitch, 5.0) {
            let spawn_pos = [hit[0], hit[1].ceil().min(bp.y as f64 + 1.0), hit[2]];
            let new_eid = g.alloc_eid();
            let mut e = super::entity::Ent::new(new_eid, uuid::Uuid::new_v4(), boat_ty, super::entity_data::other_kind(boat_ty), spawn_pos, [0.0; 3]);
            e.rot = [yaw, 0.0];
            e.sent_pos = spawn_pos;
            g.entities.spawn(e);
            g.ent_meta.entry(new_eid).or_default();
            if !creative {
                if let Some(p) = g.player(slot) { shrink_slot(p, inv_slot); }
                super::track::equipment_changed(g, slot);
            }
        }
        return;
    }

    // Drinkable potions & ominous bottle (always drinkable, 32 ticks)
    if matches!(ukind, Uk::DrinkPotion | Uk::OminousBottle) {
        let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Consume, inv_slot, item: stack.item, off_hand, start: now, ticks: 32 });
        set_living_flags(g, slot, f);
        return;
    }

    // Equippable right-click swap (`Equippable.swapWithEquipmentSlot`: carved_pumpkin, armor, elytra, skulls)
    if let Uk::Equippable(eq) = ukind {
        let eq_slot = eq.slot as usize;
        let mut drop_old = Stack::EMPTY;
        let swapped = g.player(slot).is_some_and(|p| {
            let current = p.inv.slots[eq_slot].clone();
            if !(creative || !crate::item_use::has_binding_curse(&current)) || stack.same_kind(&current) { return false; }
            p.inv.slots[eq_slot] = stack.with_count(1);
            if stack.count <= 1 {
                p.inv.slots[inv_slot] = if current.is_empty() { if creative { stack.clone() } else { Stack::EMPTY } } else { current };
            } else {
                if !creative { p.inv.slots[inv_slot].count -= 1; }
                if !current.is_empty() && p.inv.add(current.clone()) > 0 { drop_old = current; }
            }
            let pkt = p.inventory_packet();
            p.send(pkt);
            true
        });
        if swapped {
            if !drop_old.is_empty() { super::entity::drop_from_player(g, slot, drop_old, false); }
            super::track::sound_near(g, eq.sound, SOUND_PLAYERS, eye, 1.0, 1.0, None);
            super::track::equipment_changed(g, slot);
        }
        return;
    }

    // Milk bucket, honey bottle, and food
    let consume_spec = crate::combat_data::consume(stack.item);
    if !consume_spec.is_some_and(|c| c.is_drink) {
        let Some(food) = food_of(stack.item) else { return };
        if !creative && p.food >= MAX_FOOD && !food.always { return; }
    }
    let ticks = consume_spec.map_or_else(|| eat_ticks(stack.item), |c| c.drink_ticks);
    let f = begin_use(slot, eid, ActiveUse { kind: UseKind::Consume, inv_slot, item: stack.item, off_hand, start: now, ticks });
    set_living_flags(g, slot, f);
}

/// player_action RELEASE_USE_ITEM (6): releases bow/trident/spyglass, cancels eating/drinking, or lowers shield.
pub fn release_use_item(g: &mut Game, slot: usize) {
    let now = g.tick;
    let Some(eid) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.eid) else { return };
    let mut st = take_state(slot, eid);
    let active = st.using.take();
    put_state(slot, st);
    let Some(u) = active else { return };
    set_living_flags(g, slot, 0);

    if u.kind == UseKind::Spyglass {
        if let Some(eye) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.eye()) {
            super::track::sound_near(g, "minecraft:item.spyglass.stop_using", SOUND_PLAYERS, eye, 1.0, 1.0, None);
        }
        return;
    }

    if u.kind == UseKind::Trident {
        if (now.saturating_sub(u.start) as u32) < 10 { return; }
        let Some((eye, yaw, pitch, creative, stack, pos)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            (!p.dead && p.gamemode != 3 && p.inv.slots[u.inv_slot].item == u.item)
                .then(|| (p.eye(), p.yaw, p.pitch, p.gamemode == 1, p.inv.slots[u.inv_slot].clone(), p.pos))
        }) else { return };
        if stack.damage + 1 >= 250 { return; }
        let riptide = crate::item_use::trident_riptide_strength(&stack);
        if riptide > 0.0 {
            let probe = Probe::at(g, pos, eye);
            if !(probe.feet_in_water || probe.eye_in_water || g.cs.world.weather.raining) { return; }
            let dir = crate::item_use::multishot_direction(yaw, pitch, 0.0);
            if let Some(p) = g.player(slot) {
                for i in 0..3 { p.vel[i] += dir[i] * riptide as f64; }
                p.spin_attack_ticks = 20;
                let (vx, vy, vz) = (p.vel[0], p.vel[1], p.vel[2]);
                p.send(out::entity_motion(eid, vx, vy, vz));
            }
            set_living_flags(g, slot, 0x04);
            super::track::flags_changed(g, slot);
            super::durability::wear(g, slot, u.inv_slot, 1);
            let snd = match crate::item_use::enchantment_level(&stack, "riptide").clamp(1, 3) {
                1 => "minecraft:item.trident.riptide_1",
                2 => "minecraft:item.trident.riptide_2",
                _ => "minecraft:item.trident.riptide_3",
            };
            super::track::sound_near(g, snd, SOUND_PLAYERS, eye, 1.0, 1.0, None);
            return;
        }
        let dir = crate::item_use::multishot_direction(yaw, pitch, 0.0);
        super::entity_data::spawn_directed_arrow(&mut g.entities, &mut g.next_eid, eid, [eye[0], eye[1] - 0.1, eye[2]], dir, 2.5, 8.0, if creative { 2 } else { 1 }, false, super::projectile::ArrowKind::Trident);
        if !creative {
            if let Some(p) = g.player(slot) { shrink_slot(p, u.inv_slot); }
            super::track::equipment_changed(g, slot);
        }
        super::track::sound_near(g, "minecraft:item.trident.throw", SOUND_PLAYERS, eye, 1.0, 1.0, None);
        return;
    }

    if u.kind == UseKind::Bow {
        let power = crate::combat_data::bow_power_for_time(now.saturating_sub(u.start) as u32);
        if power < 0.1 { return; }
        let Some((eye, yaw, pitch, vel, on_ground, creative, ammo_slot)) = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            if p.dead || p.gamemode == 3 || p.inv.slots[u.inv_slot].item != u.item { return None; }
            let creative = p.gamemode == 1;
            Some((p.eye(), p.yaw, p.pitch, p.vel, p.on_ground, creative, if creative { None } else { Some(find_arrow_slot(&p.inv)?) }))
        }) else { return };
        if let Some(aslot) = ammo_slot {
            if let Some(p) = g.player(slot) { shrink_slot(p, aslot); }
            super::track::equipment_changed(g, slot);
        }
        let seed = now.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
        g.entities.spawn_player_arrow(&mut g.next_eid, eid, eye, yaw, pitch, vel, on_ground, power, if creative { 2 } else { 1 }, power >= 1.0, seed);
        super::durability::wear(g, slot, u.inv_slot, 1);
        let snd_pitch = 1.0 / (super::entity::rand_f64(seed) as f32 * 0.4 + 1.2) + power * 0.5;
        super::track::sound_near(g, "minecraft:entity.arrow.shoot", SOUND_PLAYERS, eye, 1.0, snd_pitch, None);
    }
}

/// True when `slot` has held a shield up for at least `SHIELD_BLOCK_DELAY_TICKS` (5 ticks).
pub fn is_blocking(slot: usize, eid: i32, now: u64) -> Option<usize> {
    STATE.with(|m| {
        let v = m.borrow();
        let st = v.get(slot)?.as_ref()?;
        if st.eid != eid {
            return None;
        }
        let u = st.using?;
        if u.kind == UseKind::Shield && now >= u.start + SHIELD_BLOCK_DELAY_TICKS {
            Some(u.inv_slot)
        } else {
            None
        }
    })
}

/// Sets shield cooldown and stops active shield use (pure state update, no `Game`).
/// Returns `true` if the player was actively holding the shield.
pub fn disable_shield_state(slot: usize, eid: i32, now: u64, ticks: u32) -> bool {
    let mut st = take_state(slot, eid);
    st.shield_cooldown_until = now.saturating_add(ticks as u64);
    let was_using = st.using.take().is_some();
    put_state(slot, st);
    was_using
}

/// Exhaustion of the player in `slot` (0 when no state exists for `eid`).
pub fn exhaustion_of(slot: usize, eid: i32) -> f32 {
    STATE.with(|m| m.borrow().get(slot).and_then(|s| s.as_ref()).filter(|s| s.eid == eid).map_or(0.0, |s| s.exhaustion))
}

/// Restores saved exhaustion for a player who just joined.
pub fn set_exhaustion(slot: usize, eid: i32, value: f32) {
    let mut st = take_state(slot, eid);
    st.exhaustion = value.clamp(0.0, EXHAUSTION_CAP);
    put_state(slot, st);
}

/// Adds exhaustion for an action taken by `slot` (attack, mining, damage taken).
/// Ignored for creative, spectator and dead players, as in vanilla.
pub fn exhaust(g: &mut Game, slot: usize, amount: f32) {
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
    if p.dead || !(p.gamemode == 0 || p.gamemode == 2) {
        return;
    }
    let eid = p.eid;
    let mut st = take_state(slot, eid);
    st.exhaustion = (st.exhaustion + amount).min(EXHAUSTION_CAP);
    put_state(slot, st);
}

/// Called once per tick.
pub fn tick(g: &mut Game) {
    prune(&*g);
    for slot in 0..g.players.len() {
        let Some(eid) = g.players[slot].as_ref().map(|p| p.eid) else { continue };
        // Player.tick (attack strength recovers) and ServerPlayer.tick (the hit window counts down)
        if let Some(p) = g.players[slot].as_mut() {
            p.attack_ticks = p.attack_ticks.saturating_add(1);
            p.hurt_cooldown = (p.hurt_cooldown - 1).max(0);
        }
        let mut st = take_state(slot, eid);
        tick_player(g, slot, &mut st);
        put_state(slot, st);
    }
}

fn tick_player(g: &mut Game, slot: usize, st: &mut PlayerSurvival) {
    let now = g.tick;
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
    if p.dead {
        st.reset();
        return;
    }
    let eid = p.eid;
    let gm = p.gamemode;
    let pos = p.pos;
    let eye = p.eye();
    let on_ground = p.on_ground;
    let sprinting = p.sprinting;
    let held_slot = 36 + p.held as usize;
    let sneaking = p.sneaking;
    let mut cancel_use = false;
    let mut finish_consume = false;
    let mut finish_spyglass = false;
    let mut finish_horn = false;
    let mut xbow_sound: Option<&'static str> = None;
    let mut xbow_finish: Option<usize> = None;
    if let Some(u) = &mut st.using {
        let stack = &p.inv.slots[u.inv_slot];
        let slot_ok = u.off_hand || u.inv_slot == held_slot;
        if gm == 3 || !slot_ok || stack.is_empty() || stack.item != u.item {
            cancel_use = true;
        } else {
            match &mut u.kind {
                UseKind::Consume if now >= u.start + u.ticks as u64 => finish_consume = true,
                UseKind::Spyglass if now >= u.start + u.ticks as u64 => finish_spyglass = true,
                UseKind::GoatHorn if now >= u.start + u.ticks as u64 => finish_horn = true,
                UseKind::Crossbow { charge_ticks, played_start, played_mid } => {
                    let elapsed = now.saturating_sub(u.start) as f32;
                    let pct = elapsed / (*charge_ticks).max(1) as f32;
                    if pct >= 0.2 && !*played_start {
                        *played_start = true;
                        xbow_sound = Some("minecraft:item.crossbow.loading_start");
                    }
                    if pct >= 0.5 && !*played_mid {
                        *played_mid = true;
                        xbow_sound = Some("minecraft:item.crossbow.loading_middle");
                    }
                    if pct >= 1.0 && crate::item_use::crossbow_charged(stack).is_empty() {
                        xbow_finish = Some(u.inv_slot);
                    }
                }
                _ => {}
            }
        }
    }
    let probe = Probe::at(g, pos, eye);
    // Entity.updateFluidInteraction and baseTick, LivingEntity.handleOnClimbable,
    // HoneyBlock.entityInside and Player.tick: water, climbing, honey and flight
    // reset the fall, lava halves it
    let mut flags_dirty = false;
    let mut wear_elytra = false;
    if let Some(p) = g.player(slot) {
        if probe.feet_in_water || probe.eye_in_water || p.flying || p.fall_flying || probe.feet_climbable || probe.feet_honey {
            p.fall_distance = 0.0;
        } else if probe.feet_in_lava {
            p.fall_distance *= 0.5;
        }
        // Elytra glide tick (`LivingEntity.updateFallFlying`): 1 damage / 20 ticks, never breaks
        if p.fall_flying {
            if p.on_ground || p.flying || probe.feet_in_water || !crate::item_use::can_elytra_glide(&p.inv.slots[crate::item_use::SLOT_CHEST]) {
                p.fall_flying = false;
                p.fall_flying_ticks = 0;
                flags_dirty = true;
            } else {
                p.fall_flying_ticks = p.fall_flying_ticks.saturating_add(1);
                if p.fall_flying_ticks % 20 == 0 && p.gamemode != 1 {
                    wear_elytra = true;
                }
            }
        }
        // Riptide spin attack countdown
        if p.spin_attack_ticks > 0 {
            p.spin_attack_ticks -= 1;
            if p.spin_attack_ticks == 0 {
                flags_dirty = true;
            }
        }
    }
    if wear_elytra {
        if let Some(p) = g.player(slot) {
            let chest = &mut p.inv.slots[crate::item_use::SLOT_CHEST];
            if crate::item_use::can_elytra_glide(chest) {
                chest.damage = (chest.damage + 1).min(crate::item_use::ELYTRA_MAX_DAMAGE - 1);
                let sid = p.inv.state_id;
                let cur = chest.clone();
                p.send(out::container_slot(0, sid, crate::item_use::SLOT_CHEST as i16, &cur));
            }
        }
    }
    if flags_dirty {
        if g.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| p.spin_attack_ticks == 0 && st.using.is_none()) {
            set_living_flags(g, slot, 0);
        }
        super::track::flags_changed(g, slot);
    }

    if let Some(snd) = xbow_sound {
        super::track::sound_near(g, snd, SOUND_PLAYERS, pos, 0.5, 1.0, None);
    }
    if let Some(xslot) = xbow_finish {
        let ammo = g.players.get(slot).and_then(|o| o.as_ref()).and_then(|p| {
            let creative = p.gamemode == 1;
            if let Some(aslot) = find_crossbow_ammo(&p.inv) {
                Some((Some(aslot), p.inv.slots[aslot].with_count(1), creative))
            } else if creative {
                let arrow = rine_data::get().items.by_name("arrow").map_or(0, |i| i.id);
                (arrow != 0).then(|| (None, crate::stack::Stack::new(arrow, 1), true))
            } else {
                None
            }
        });
        if let Some((aslot, proj_stack, creative)) = ammo {
            if let Some(p) = g.player(slot) {
                if !creative {
                    if let Some(sidx) = aslot {
                        let s = &mut p.inv.slots[sidx];
                        s.count -= 1;
                        if s.count <= 0 {
                            *s = crate::stack::Stack::EMPTY;
                        }
                        let sid = p.inv.state_id;
                        let cur = p.inv.slots[sidx].clone();
                        p.send(out::container_slot(0, sid, sidx as i16, &cur));
                    }
                }
                let multishot = crate::item_use::enchantment_level(&p.inv.slots[xslot], "multishot") > 0;
                let projs = if multishot {
                    vec![proj_stack.clone(), proj_stack.clone(), proj_stack]
                } else {
                    vec![proj_stack]
                };
                crate::item_use::set_crossbow_charged(&mut p.inv.slots[xslot], &projs);
                let sid = p.inv.state_id;
                let cur = p.inv.slots[xslot].clone();
                p.send(out::container_slot(0, sid, xslot as i16, &cur));
            }
            let pitch_snd = 1.0 / (super::entity::rand_f64(now ^ (eid as u64)) as f32 * 0.5 + 1.0) + 0.2;
            super::track::sound_near(g, "minecraft:item.crossbow.loading_end", SOUND_PLAYERS, pos, 1.0, pitch_snd, None);
            super::track::equipment_changed(g, slot);
        }
        st.using = None;
        set_living_flags(g, slot, 0);
    }

    if cancel_use || finish_spyglass || finish_horn {
        st.using = None;
        set_living_flags(g, slot, 0);
        if finish_spyglass {
            super::track::sound_near(g, "minecraft:item.spyglass.stop_using", SOUND_PLAYERS, pos, 1.0, 1.0, None);
        }
    }
    if finish_consume {
        complete_meal(g, slot, st);
    }

    // survival and adventure have hunger, drowning and exposure damage
    let mortal = gm == 0 || gm == 2;
    let max_hp = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_MAX_HEALTH) as f32;
    let natural_regen = g.rules.bool("natural_health_regeneration");
    let fx_sum = g.cs.effect.summary(eid);

    let mut moved_dist = 0.0f64;
    let Some(p) = g.player(slot) else { return };
    let before = (p.health, p.food, p.saturation);
    let mut s = Stats { health: p.health, food: p.food, saturation: p.saturation, exhaustion: st.exhaustion, timer: st.timer };

    if let Some(prev) = st.last_pos {
        let (dx, dy, dz) = (pos[0] - prev[0], pos[1] - prev[1], pos[2] - prev[2]);
        let horiz = (dx * dx + dz * dz).sqrt();
        let dist = (horiz * horiz + dy * dy).sqrt();
        moved_dist = dist;
        if mortal && dist <= TELEPORT_DIST {
            add_exhaustion(&mut s, move_exhaustion(sprinting, probe.eye_in_water, probe.feet_in_water, horiz, dist));
            if st.prev_on_ground && !on_ground && dy > 0.0 {
                add_exhaustion(&mut s, jump_exhaustion(sprinting));
            }
        }
    }
    st.last_pos = Some(pos);
    st.prev_on_ground = on_ground;

    let mut starve = false;
    if mortal {
        starve = food_tick_with(&mut s, max_hp, natural_regen).starve;
    }
    st.exhaustion = s.exhaustion;
    st.timer = s.timer;

    let changed = (s.health, s.food, s.saturation) != before;
    p.health = s.health;
    p.food = s.food;
    p.saturation = s.saturation;
    if changed {
        p.send(out::set_health(s.health, s.food, s.saturation));
    }

    if starve {
        interact::damage(g, slot, 1.0, "starve");
    }

    // Fire ticks & extinguishment (`Entity.baseTick` + `BaseFireBlock` + `LavaFluid`)
    if mortal {
        let in_water_or_snow = probe.feet_in_water || probe.eye_in_water || probe.feet_powder_snow;
        let mut fire_burn_hit = false;
        let mut fire_flag_changed = false;
        if let Some(p) = g.player(slot) {
            let was_on_fire = p.fire_ticks > 0;
            if in_water_or_snow {
                p.fire_ticks = 0;
            } else {
                if probe.feet_in_lava {
                    p.fire_ticks = p.fire_ticks.max(300);
                } else if probe.feet_fire || probe.feet_soul_fire {
                    p.fire_ticks = p.fire_ticks.max(160);
                }
                if p.fire_ticks > 0 {
                    if p.fire_ticks % 20 == 0 && !probe.feet_in_lava {
                        fire_burn_hit = true;
                    }
                    p.fire_ticks -= 1;
                }
            }
            let now_on_fire = p.fire_ticks > 0;
            fire_flag_changed = was_on_fire != now_on_fire;
        }
        if fire_flag_changed {
            super::track::flags_changed(g, slot);
        }
        if fire_burn_hit {
            interact::damage(g, slot, 1.0, "on_fire");
        }

        let void = pos[1] < VOID_Y;
        if env_tick(&mut st.env_cooldown, void || probe.feet_in_lava) {
            let cause = if void { "void" } else { "lava" };
            interact::damage(g, slot, ENV_DAMAGE, cause);
        }

        // Contact block hazards: fire, campfire, magma, cactus, mature sweet berry bush
        let hazard: Option<(&'static str, f32)> = if probe.feet_soul_fire {
            Some(("in_fire", 2.0))
        } else if probe.feet_fire {
            Some(("in_fire", 1.0))
        } else if probe.feet_soul_campfire {
            Some(("campfire", 2.0))
        } else if probe.feet_campfire {
            Some(("campfire", 1.0))
        } else if on_ground && !sneaking && probe.below_magma {
            Some(("hot_floor", 1.0))
        } else if probe.feet_cactus {
            Some(("cactus", 1.0))
        } else if probe.feet_berry_bush && moved_dist > 0.003 && moved_dist <= TELEPORT_DIST {
            Some(("sweet_berry_bush", 1.0))
        } else {
            None
        };
        if let Some((cause, dmg)) = hazard {
            if env_tick(&mut st.hazard_cooldown, true) {
                interact::damage(g, slot, dmg, cause);
            }
        } else {
            st.hazard_cooldown = 0;
        }

        // Drowning (skipped under Water Breathing / Conduit Power / Breath of the Nautilus)
        let underwater_lose_air = probe.eye_in_water && !fx_sum.water_breathing();
        if air_tick(&mut st.air, underwater_lose_air) {
            interact::damage(g, slot, DROWN_DAMAGE, "drown");
        }

        // World border damage (`LivingEntity.baseTick`)
        if let Some(bdmg) = g.cs.world.border.damage_at(pos, now) {
            interact::damage(g, slot, bdmg, "outside_border");
        }
    }

    if st.air != st.air_sent {
        st.air_sent = st.air;
        let alive = g.player(slot).is_some_and(|p| !p.dead);
        if alive {
            let f = out::frame(out::Meta::new(eid).varint(AIR_INDEX, st.air).finish());
            send_meta(g, slot, f, false);
        }
    }
}

/// `FoodData.eat(nutrition, saturationModifier)` from a block (cake slice):
/// saturation gained is `nutrition * modifier * 2`.
pub fn eat_block(g: &mut Game, slot: usize, nutrition: i32, modifier: f32) {
    let Some(eid) = g.player(slot).map(|p| p.eid) else { return };
    let mut st = take_state(slot, eid);
    if let Some(p) = g.player(slot) {
        let mut s = Stats { health: p.health, food: p.food, saturation: p.saturation, exhaustion: st.exhaustion, timer: st.timer };
        apply_food(&mut s, nutrition, nutrition as f32 * modifier * 2.0);
        p.health = s.health;
        p.food = s.food;
        p.saturation = s.saturation;
        st.exhaustion = s.exhaustion;
        st.timer = s.timer;
        p.send(out::set_health(s.health, s.food, s.saturation));
    }
    put_state(slot, st);
}

/// `Player.canEat(false)`: hungry, or invulnerable (creative).
pub fn can_eat(p: &super::player::Player) -> bool {
    p.gamemode == 1 || p.food < MAX_FOOD
}

/// Finishes the eaten or drunk item: applies nutrition, status effects,
/// remainder container (`bowl`/`bucket`/`glass_bottle`), consumes one item
/// (not in creative), and plays vanilla sounds.
fn complete_meal(g: &mut Game, slot: usize, st: &mut PlayerSurvival) {
    let Some(e) = st.using.take() else { return };
    set_living_flags(g, slot, 0);
    let ukind = crate::item_use::kind(e.item);
    let is_potion_drink = matches!(ukind, crate::item_use::ItemUseKind::DrinkPotion | crate::item_use::ItemUseKind::OminousBottle);
    let consume_spec = crate::combat_data::consume(e.item);
    let food = food_of(e.item);
    if !is_potion_drink && food.is_none() && consume_spec.is_none() {
        return;
    }
    let Some(p) = g.player(slot) else { return };
    let eid = p.eid;
    let used_stack = p.inv.slots[e.inv_slot].clone();
    let mut s = Stats { health: p.health, food: p.food, saturation: p.saturation, exhaustion: st.exhaustion, timer: st.timer };
    if let Some(food) = food {
        apply_food(&mut s, food.nutrition, food.saturation);
        p.health = s.health;
        p.food = s.food;
        p.saturation = s.saturation;
        st.exhaustion = s.exhaustion;
        st.timer = s.timer;
    }

    let consumed = p.gamemode != 1;
    let remainder = if ukind == crate::item_use::ItemUseKind::DrinkPotion {
        let gb = crate::item_use::glass_bottle_id();
        (gb != 0).then_some(gb)
    } else {
        consume_spec.map(|c| c.remainder_item).filter(|&r| r != 0)
    };
    let mut drop_remainder = Stack::EMPTY;
    if consumed {
        let sl = &mut p.inv.slots[e.inv_slot];
        sl.count -= 1;
        if sl.count <= 0 {
            if let Some(rem) = remainder {
                *sl = Stack::new(rem, 1);
            } else {
                *sl = Stack::EMPTY;
            }
        } else if let Some(rem) = remainder {
            let rem_st = Stack::new(rem, 1);
            if p.inv.add(rem_st.clone()) == 0 {
                let inv_pkt = p.inventory_packet();
                p.send(inv_pkt);
            } else {
                drop_remainder = rem_st;
            }
        }
        let sid = p.inv.state_id;
        let it = p.inv.slots[e.inv_slot].clone();
        p.send(out::container_slot(0, sid, e.inv_slot as i16, &it));
    }
    p.send(out::set_health(s.health, s.food, s.saturation));
    // ServerPlayer.completeUsingItem: the use-complete event goes to the eater only
    p.out.push(out::frame(out::entity_event(eid, ENTITY_EVENT_USE_COMPLETE)));
    if !drop_remainder.is_empty() {
        super::entity::drop_from_player(g, slot, drop_remainder, false);
    }
    if consumed {
        super::track::equipment_changed(g, slot);
    }
    g.check_consume_advancements(slot, e.item);

    // Apply potion / ominous bottle effects (`PotionContents.applyToLivingEntity`)
    if is_potion_drink {
        for pe in crate::item_use::potion_effects(&used_stack) {
            if pe.id == "minecraft:instant_health" {
                let heal = (4 << pe.amplifier.min(4)) as f32;
                if let Some(p) = g.player(slot) {
                    p.health = (p.health + heal).min(20.0);
                    let (h, f, sat) = (p.health, p.food, p.saturation);
                    p.send(out::set_health(h, f, sat));
                }
            } else if pe.id == "minecraft:instant_damage" {
                let dmg = (6 << pe.amplifier.min(4)) as f32;
                super::interact::damage(g, slot, dmg, "magic");
            } else {
                let eff = super::cmd::commands::effect::Effect::new(pe.id, pe.duration, pe.amplifier as i32, false, true, true);
                super::cmd::commands::effect::add_effect(g, eid, eff);
            }
        }
    }

    // Apply consumable status effects (`Consumables.java`)
    let seed = g.tick ^ ((eid as u64) << 20);
    let rnd = |k: u64| super::entity::rand_f64(seed.wrapping_add(k));
    if let Some(spec) = consume_spec {
        if spec.clear_all {
            super::cmd::commands::effect::remove_all(g, eid);
        }
        if let Some(rem_eff) = spec.remove_effect {
            super::cmd::commands::effect::remove_one(g, eid, rem_eff);
        }
        for (i, fx) in spec.effects.iter().enumerate() {
            if fx.probability >= 1.0 || (rnd(10 + i as u64) as f32) < fx.probability {
                let eff = super::cmd::commands::effect::Effect::new(fx.effect_id, fx.duration, fx.amplifier, false, true, true);
                super::cmd::commands::effect::add_effect(g, eid, eff);
            }
        }
    }

    // Chorus fruit random teleport (`TeleportRandomlyConsumeEffect.apply`, 16 attempts within +-8 blocks, 20t cooldown)
    if crate::item_use::is_chorus_fruit(e.item) {
        let now = g.tick;
        if let Some((orig, yaw, pitch)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.pos, p.yaw, p.pitch)) {
            let b = &rine_data::get().blocks;
            let mut dest = None;
            for attempt in 0..16u64 {
                let tx = orig[0] + (rnd(100 + attempt * 3) - 0.5) * 16.0;
                let mut ty = (orig[1] + (rnd(101 + attempt * 3) - 0.5) * 16.0).clamp(rine_world::MIN_Y as f64 + 1.0, rine_world::MAX_Y as f64 - 2.0);
                let tz = orig[2] + (rnd(102 + attempt * 3) - 0.5) * 16.0;
                let (bx, bz) = (tx.floor() as i32, tz.floor() as i32);
                if !g.world.is_loaded(bx, bz) {
                    continue;
                }
                let mut by = ty.floor() as i32;
                while by > rine_world::MIN_Y && b.has(g.world.get_block(bx, by - 1, bz), rine_data::blocks::flag::NO_COLLISION) {
                    by -= 1;
                }
                let below = g.world.get_block(bx, by - 1, bz);
                let feet = g.world.get_block(bx, by, bz);
                let head = g.world.get_block(bx, by + 1, bz);
                if !b.has(below, rine_data::blocks::flag::NO_COLLISION)
                    && !b.has(below, rine_data::blocks::flag::WATER)
                    && !b.has(below, rine_data::blocks::flag::LAVA)
                    && b.has(feet, rine_data::blocks::flag::NO_COLLISION)
                    && b.has(head, rine_data::blocks::flag::NO_COLLISION)
                    && !b.has(feet, rine_data::blocks::flag::WATER)
                    && !b.has(feet, rine_data::blocks::flag::LAVA)
                {
                    ty = by as f64;
                    dest = Some([tx, ty, tz]);
                    break;
                }
            }
            if let Some(d) = dest {
                super::track::sound_near(g, "minecraft:item.chorus_fruit.teleport", SOUND_PLAYERS, orig, 1.0, 1.0, None);
                if let Some(p) = g.player(slot) {
                    p.fall_distance = 0.0;
                    p.teleport(d[0], d[1], d[2], yaw, pitch);
                }
                super::track::sound_near(g, "minecraft:item.chorus_fruit.teleport", SOUND_PLAYERS, d, 1.0, 1.0, None);
            }
            if let Some(p) = g.player(slot) {
                p.cooldowns.insert(e.item, now.saturating_add(20));
                p.send(out::cooldown("minecraft:chorus_fruit", 20));
            }
        }
    }

    let Some(at) = g.player(slot).map(|p| p.pos) else { return };
    if is_potion_drink || consume_spec.is_some_and(|c| c.is_drink) {
        let snd = consume_spec.filter(|c| c.is_drink).map_or("minecraft:entity.generic.drink", |c| c.drink_sound);
        super::track::sound_near(g, snd, SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
    } else {
        // Consumable.emitParticlesAndSounds: eat sound, volume 0.5 or 1.0, pitch 1 +- 0.2
        let vol = if rnd(1) < 0.5 { 0.5 } else { 1.0 };
        super::track::sound_near(g, EAT_SOUND, SOUND_NEUTRAL, at, vol, (1.0 + 0.2 * (rnd(2) - rnd(3))) as f32, None);
        // FoodProperties.onConsume: the consumable sound again (pitch 1 +- 0.4), then the burp
        super::track::sound_near(g, EAT_SOUND, SOUND_NEUTRAL, at, 1.0, (1.0 + 0.4 * (rnd(4) - rnd(5))) as f32, None);
        super::track::sound_near(g, BURP_SOUND, SOUND_PLAYERS, at, 0.5, (0.9 + 0.1 * rnd(6)) as f32, None);
    }
}

/// `LivingEntity.calculateFallDamage` (26.3): the fall beyond the safe distance,
/// times the damage modifier, rounded down. The 1e-6 keeps exact integers exact.
pub fn fall_damage(distance: f64, modifier: f32) -> i32 {
    ((distance + 1e-6 - SAFE_FALL_DISTANCE) * modifier as f64).floor() as i32
}

/// `BlockTags.CLIMBABLE` (the ones that matter for falls).
fn climbable(name: &str) -> bool {
    matches!(
        name,
        "minecraft:ladder" | "minecraft:vine" | "minecraft:scaffolding" | "minecraft:weeping_vines" | "minecraft:weeping_vines_plant" | "minecraft:twisting_vines" | "minecraft:twisting_vines_plant"
    )
}

/// `Player.canCriticalAttack` terrain part: not in water, not on a climbable block.
pub fn crit_terrain_ok(g: &Game, pos: [f64; 3], eye: [f64; 3]) -> bool {
    let probe = Probe::at(g, pos, eye);
    !(probe.feet_in_water || probe.eye_in_water || probe.feet_climbable)
}

/// `Entity.checkFallDamage` for one client move, as vanilla
/// `ServerGamePacketListenerImpl.handleMovePlayer` → `doCheckFallDamage`: `dy` is
/// the vertical move of this packet and `on_ground` the client's flag.
pub fn check_fall(g: &mut Game, slot: usize, dy: f64, on_ground: bool) {
    let Some(p) = g.player(slot) else { return };
    let (pos, eye, sneaking) = (p.pos, p.eye(), p.sneaking);
    let probe = Probe::at(g, pos, eye);
    let Some(p) = g.player(slot) else { return };
    if dy < 0.0 && !(probe.feet_in_water || probe.eye_in_water) {
        p.fall_distance -= dy;
    }
    if !on_ground {
        return;
    }
    let fall = std::mem::take(&mut p.fall_distance);
    if fall > 0.0 {
        land(g, slot, fall, pos, sneaking);
    }
}

/// `Block.fallOn` for the block under the feet (vanilla `getOnPosLegacy`, y - 0.2).
fn land(g: &mut Game, slot: usize, fall: f64, pos: [f64; 3], sneaking: bool) {
    let y = (pos[1] - 0.2).floor() as i32;
    let state = if (rine_world::MIN_Y..=rine_world::MAX_Y).contains(&y) {
        g.world.get_block(pos[0].floor() as i32, y, pos[2].floor() as i32)
    } else {
        0
    };
    let kind = survival_lut().land.get(state as usize).copied().unwrap_or(LandKind::Normal);
    match kind {
        LandKind::Hay => {
            cause_fall(g, slot, fall, 0.2);
        }
        // SlimeBlock.fallOn: sneaking skips the call, otherwise no damage
        LandKind::Slime => {
            if !sneaking {
                cause_fall(g, slot, fall, 0.0);
            }
        }
        LandKind::Honey => {
            super::track::sound_near(g, HONEY_SLIDE, SOUND_NEUTRAL, pos, 1.0, 1.0, None);
            cause_fall(g, slot, fall, 0.2);
        }
        // PowderSnowBlock.fallOn: sounds only, the snow takes no damage
        LandKind::PowderSnow => {
            if fall >= 4.0 {
                let sound = if fall < 7.0 { SMALL_FALL } else { BIG_FALL };
                super::track::sound_near(g, sound, SOUND_NEUTRAL, pos, 1.0, 1.0, None);
            }
        }
        // Block.fallOn: beds halve the distance (fallDistanceReduction 0.5), modifier 1
        LandKind::HalfFall => {
            cause_fall(g, slot, fall * 0.5, 1.0);
        }
        LandKind::Normal => {
            cause_fall(g, slot, fall, 1.0);
        }
    }
}

/// `LivingEntity.causeFallDamage`: respects `slow_falling`, `safe_fall_distance`,
/// and `fall_damage_multiplier` attributes, then plays the fall sound.
fn cause_fall(g: &mut Game, slot: usize, distance: f64, modifier: f32) -> bool {
    let Some(eid) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.eid) else { return false };
    if g.cs.effect.summary(eid).slow_falling() {
        return false;
    }
    let safe_dist = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_SAFE_FALL_DISTANCE);
    let attr_mult = g.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_FALL_DAMAGE_MULT) as f32;
    let dmg = ((distance + 1e-6 - safe_dist) * (modifier * attr_mult) as f64).floor() as i32;
    if dmg <= 0 || !interact::damage(g, slot, dmg as f32, "fall") {
        return false;
    }
    let Some(at) = g.player(slot).map(|p| p.pos) else { return true };
    let sound = if dmg > 4 { BIG_FALL } else { SMALL_FALL };
    super::track::sound_near(g, sound, SOUND_NEUTRAL, at, 1.0, 1.0, None);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init() {
        rine_data::init();
    }

    fn item(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap_or_else(|| panic!("no item {name}")).id
    }

    fn base(food: i32, sat: f32) -> Stats {
        Stats { health: 20.0, food, saturation: sat, exhaustion: 0.0, timer: 0 }
    }

    #[test]
    fn food_values_parse() {
        init();
        let b = food_of(item("minecraft:bread")).expect("bread is food");
        assert_eq!(b.nutrition, 5);
        assert!((b.saturation - 6.0).abs() < 1e-4);
        assert!(!b.always);
        let c = food_of(item("minecraft:cooked_beef")).expect("cooked beef is food");
        assert_eq!(c.nutrition, 8);
        assert!((c.saturation - 12.8).abs() < 1e-4);
        let a = food_of(item("minecraft:apple")).expect("apple is food");
        assert_eq!(a.nutrition, 4);
        assert!((a.saturation - 2.4).abs() < 1e-4);
        let g = food_of(item("minecraft:golden_apple")).expect("golden apple is food");
        assert!(g.always);
        assert!(food_of(item("minecraft:stone")).is_none());
        assert_eq!(eat_ticks(item("minecraft:bread")), 32);
        assert_eq!(eat_ticks(item("minecraft:dried_kelp")), 16);
    }

    #[test]
    fn exhaustion_spends_saturation_then_food() {
        let mut s = base(20, 5.0);
        add_exhaustion(&mut s, 4.5);
        food_tick(&mut s);
        assert!((s.exhaustion - 0.5).abs() < 1e-5);
        assert!((s.saturation - 4.0).abs() < 1e-5);
        assert_eq!(s.food, 20);

        let mut s = base(10, 0.0);
        add_exhaustion(&mut s, 4.5);
        food_tick(&mut s);
        assert_eq!(s.food, 9);
        assert!((s.exhaustion - 0.5).abs() < 1e-5);
    }

    #[test]
    fn exhaustion_is_capped() {
        let mut s = base(20, 5.0);
        add_exhaustion(&mut s, 100.0);
        assert_eq!(s.exhaustion, EXHAUSTION_CAP);
    }

    #[test]
    fn saturated_regen_every_ten_ticks() {
        let mut s = Stats { health: 10.0, food: 20, saturation: 5.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..9 {
            food_tick(&mut s);
        }
        assert_eq!(s.health, 10.0);
        food_tick(&mut s);
        // saturation 5 heals 5/6 HP and costs 5 exhaustion
        assert!((s.health - (10.0 + 5.0 / 6.0)).abs() < 1e-4);
        assert!((s.exhaustion - 5.0).abs() < 1e-4);
        assert_eq!(s.timer, 0);
    }

    #[test]
    fn unsaturated_regen_every_eighty_ticks_at_food_18() {
        let mut s = Stats { health: 10.0, food: 18, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..79 {
            food_tick(&mut s);
        }
        assert_eq!(s.health, 10.0);
        food_tick(&mut s);
        assert_eq!(s.health, 11.0);
        assert!((s.exhaustion - EXHAUSTION_HEAL).abs() < 1e-5);
    }

    #[test]
    fn no_regen_below_food_18() {
        let mut s = Stats { health: 10.0, food: 17, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..200 {
            food_tick(&mut s);
        }
        assert_eq!(s.health, 10.0);
    }

    #[test]
    fn starvation_stops_at_one_hp_on_normal() {
        let mut s = Stats { health: 3.0, food: 0, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        let mut hits = 0;
        for _ in 0..240 {
            if food_tick(&mut s).starve {
                hits += 1;
                s.health -= 1.0;
            }
        }
        // 3 HP: two hits leave 1 HP, and no third hit is allowed
        assert_eq!(hits, 2);
        assert_eq!(s.health, 1.0);
    }

    #[test]
    fn starvation_timer_is_eighty_ticks() {
        let mut s = Stats { health: 10.0, food: 0, saturation: 0.0, exhaustion: 0.0, timer: 0 };
        for _ in 0..79 {
            assert!(!food_tick(&mut s).starve);
        }
        assert!(food_tick(&mut s).starve);
    }

    #[test]
    fn eating_clamps_food_and_saturation() {
        let mut s = Stats { health: 20.0, food: 15, saturation: 2.0, exhaustion: 0.0, timer: 0 };
        apply_food(&mut s, 5, 6.0);
        assert_eq!(s.food, 20);
        assert!((s.saturation - 8.0).abs() < 1e-5);

        let mut s = Stats { health: 20.0, food: 19, saturation: 10.0, exhaustion: 0.0, timer: 0 };
        apply_food(&mut s, 8, 12.8);
        assert_eq!(s.food, 20);
        assert!((s.saturation - 20.0).abs() < 1e-5);
    }

    #[test]
    fn movement_and_jump_exhaustion_amounts() {
        assert!((move_exhaustion(true, false, false, 1.0, 1.0) - 0.1).abs() < 1e-6);
        assert_eq!(move_exhaustion(false, false, false, 1.0, 1.0), 0.0);
        assert!((move_exhaustion(false, false, true, 2.0, 2.0) - 0.02).abs() < 1e-6);
        assert!((move_exhaustion(false, true, true, 1.0, 3.0) - 0.03).abs() < 1e-6);
        assert!((jump_exhaustion(false) - 0.05).abs() < 1e-6);
        assert!((jump_exhaustion(true) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn drowning_cycle() {
        let mut air = MAX_AIR;
        // 300 ticks of air, then 20 ticks of drowning per 2 damage
        let mut hits = 0;
        for _ in 0..(MAX_AIR + 20 * 3) {
            if air_tick(&mut air, true) {
                hits += 1;
            }
        }
        assert_eq!(hits, 3);
        assert_eq!(air, 0);
    }

    #[test]
    fn air_recovers_out_of_water() {
        let mut air = 0;
        for _ in 0..100 {
            assert!(!air_tick(&mut air, false));
        }
        assert_eq!(air, MAX_AIR);
    }

    #[test]
    fn exposure_damage_every_ten_ticks() {
        let mut cd = 0;
        let mut times = Vec::new();
        for t in 0..25 {
            if env_tick(&mut cd, true) {
                times.push(t);
            }
        }
        assert_eq!(times, vec![0, 10, 20]);
        assert!(!env_tick(&mut cd, false));
        assert!(env_tick(&mut cd, true));
    }

    #[test]
    fn survival_lut_parity() {
        rine_data::init();
        let d = rine_data::get();
        let lut = survival_lut();
        let ladder = d.blocks.default_state("minecraft:ladder");
        assert_ne!(lut.flags[ladder as usize] & F_CLIMBABLE, 0);
        let honey = d.blocks.default_state("minecraft:honey_block");
        assert_ne!(lut.flags[honey as usize] & F_HONEY, 0);
        assert_eq!(lut.land[honey as usize], LandKind::Honey);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:hay_block") as usize], LandKind::Hay);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:slime_block") as usize], LandKind::Slime);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:powder_snow") as usize], LandKind::PowderSnow);
        assert_eq!(lut.land[d.blocks.default_state("minecraft:red_bed") as usize], LandKind::HalfFall);
        let kelp = d.items.by_name("dried_kelp").unwrap().id;
        assert_eq!(eat_ticks(kelp), 16);
        let apple = d.items.by_name("apple").unwrap().id;
        assert_eq!(eat_ticks(apple), 32);
        assert_eq!(food_of(apple).map(|f| f.nutrition), Some(4));
    }

    #[ignore]
    #[test]
    fn bench_survival_probe_1000() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-surv-bench-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let cp = rine_world::ChunkPos::new(0, 0);
        g.world.request(cp);
        while !g.world.chunks.contains_key(&cp) {
            let t = g.tick;
            g.world.collect_loaded(t);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let pos = [8.5, 65.0, 8.5];
        let eye = [8.5, 66.62, 8.5];
        let t0 = std::time::Instant::now();
        let mut hits = 0usize;
        for _ in 0..200 {
            for _ in 0..1000 {
                let pr = Probe::at(&g, pos, eye);
                if pr.feet_in_water || pr.feet_climbable {
                    hits += 1;
                }
            }
        }
        let dt = t0.elapsed();
        println!("survival Probe::at x1000 x200 ticks: {dt:?} (hits={hits})");
    }
}

#[cfg(test)]
mod fall_tests {
    use super::*;

    #[test]
    fn fall_damage_starts_past_three_blocks() {
        assert!(fall_damage(2.0, 1.0) <= 0);
        assert_eq!(fall_damage(3.0, 1.0), 0);
        assert_eq!(fall_damage(4.0, 1.0), 1);
        assert_eq!(fall_damage(5.5, 1.0), 2);
        // hay bale: 20% of the excess; slime: nothing
        assert_eq!(fall_damage(10.0, 0.2), 1);
        assert_eq!(fall_damage(20.0, 0.0), 0);
    }

    #[test]
    fn climbable_blocks_and_sound_names_resolve() {
        rine_data::init();
        assert!(climbable("minecraft:ladder"));
        assert!(!climbable("minecraft:stone"));
        let reg = &rine_data::get().registries;
        for name in [EAT_SOUND, BURP_SOUND, SMALL_FALL, BIG_FALL, HONEY_SLIDE] {
            assert!(reg.id("minecraft:sound_event", name).is_some(), "missing sound {name}");
        }
    }
}
