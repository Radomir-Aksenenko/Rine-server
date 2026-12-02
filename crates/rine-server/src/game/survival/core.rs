//! Pure survival math, lookup tables, pose-collision queries, and block/item
//! property tables (`FoodData`, `LivingEntity` air/freeze/fall, `BlockBehaviour`).

use crate::game::player::{pose_height, Inventory, POSE_CROUCHING, POSE_SLEEPING, POSE_SWIMMING};
use crate::game::world::World;
use std::sync::OnceLock;

pub const MAX_FOOD: i32 = 20;
pub(super) const MAX_HEALTH: f32 = 20.0;
/// `FoodConstants.EXHAUSTION_DROP`: exhaustion spent per saturation/food point.
pub(super) const EXHAUSTION_DROP: f32 = 4.0;
/// `FoodData.addExhaustion` cap.
pub(super) const EXHAUSTION_CAP: f32 = 40.0;
/// `FoodConstants.EXHAUSTION_HEAL`: exhaustion caused by an unsaturated regen tick.
pub(super) const EXHAUSTION_HEAL: f32 = 6.0;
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

pub(super) const MAX_AIR: i32 = 300;
const AIR_RECOVER: i32 = 4;
pub(super) const DROWN_AT: i32 = -20;
pub(super) const DROWN_DAMAGE: f32 = 2.0;
pub(super) const TICKS_REQUIRED_TO_FREEZE: i32 = 140;
pub(super) const FREEZE_DAMAGE_PERIOD: u64 = 40;
pub(super) const FREEZE_DAMAGE: f32 = 1.0;
pub(super) const FREEZE_INDEX: u8 = 7;
pub(super) const SPEED_MODIFIER_POWDER_SNOW_ID: &str = "minecraft:powder_snow";
pub(super) const ENV_DAMAGE: f32 = 4.0;
/// Environmental damage repeats every 10 ticks while the player stays exposed.
const ENV_PERIOD: u32 = 10;
/// Position jumps larger than this are teleports, not movement.
pub(super) const TELEPORT_DIST: f64 = 8.0;

pub(super) const LIVING_FLAGS_INDEX: u8 = 8;
pub(super) const AIR_INDEX: u8 = 1;
pub(super) const LIVING_FLAG_HAND_ACTIVE: u8 = 0x01;
pub(super) const LIVING_FLAG_OFF_HAND: u8 = 0x02;
pub(super) const ENTITY_EVENT_USE_COMPLETE: i8 = 9;

/// Sound categories (`SoundSource` ordinals).
pub const SOUND_NEUTRAL: i32 = 6;
pub const SOUND_PLAYERS: i32 = 7;
pub(super) const EAT_SOUND: &str = "minecraft:entity.generic.eat";
pub(super) const BURP_SOUND: &str = "minecraft:entity.player.burp";
pub(super) const SMALL_FALL: &str = "minecraft:entity.player.small_fall";
pub(super) const BIG_FALL: &str = "minecraft:entity.player.big_fall";
pub(super) const HONEY_SLIDE: &str = "minecraft:block.honey_block.slide";
/// `Attributes.SAFE_FALL_DISTANCE` default for players.
pub(super) const SAFE_FALL_DISTANCE: f64 = 3.0;

pub(super) const SHIELD_BLOCK_DELAY_TICKS: u64 = 5;
pub const SHIELD_DISABLE_SOUND: &str = "minecraft:item.shield.break";

pub(super) const F_WATER: u32 = 1 << 0;
pub(super) const F_LAVA: u32 = 1 << 1;
pub(super) const F_CLIMBABLE: u32 = 1 << 2;
pub(super) const F_HONEY: u32 = 1 << 3;
pub(super) const F_FIRE: u32 = 1 << 4;
pub(super) const F_SOUL_FIRE: u32 = 1 << 5;
pub(super) const F_CAMPFIRE_LIT: u32 = 1 << 6;
pub(super) const F_SOUL_CAMPFIRE_LIT: u32 = 1 << 7;
pub(super) const F_MAGMA: u32 = 1 << 8;
pub(super) const F_CACTUS: u32 = 1 << 9;
pub(super) const F_BERRY_BUSH: u32 = 1 << 10;
pub(super) const F_POWDER_SNOW: u32 = 1 << 11;
pub(super) const F_SUFFOCATING: u32 = 1 << 12;
pub(super) const F_WITHER_ROSE: u32 = 1 << 13;
pub(super) const F_BUBBLE_COLUMN: u32 = 1 << 14;
pub(super) const F_AIR: u32 = 1 << 15;
pub(super) const F_COBWEB: u32 = 1 << 16;
pub(super) const F_BERRY_BUSH_ANY: u32 = 1 << 17;

/// Vanilla `Entity.checkBelowWorld`: `level.getMinY() - 64`
/// (`-128.0` Overworld, `-64.0` Nether and End).
#[inline]
pub fn void_y(dim: rine_world::DimensionId) -> f64 {
    (dim.min_y() - 64) as f64
}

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
    food_tick_difficulty(s, MAX_HEALTH, true, 2)
}

/// Vanilla `FoodData.tick` parameterized by player `max_health` and the
/// `natural_health_regeneration` gamerule (NORMAL difficulty).
pub fn food_tick_with(s: &mut Stats, max_health: f32, natural_regen: bool) -> HungerOut {
    food_tick_difficulty(s, max_health, natural_regen, 2)
}

/// Vanilla `ServerPlayer.tickRegeneration`: on Peaceful (`difficulty == 0`) with
/// `natural_health_regeneration`, restores 1 HP & 1 saturation every 20 ticks
/// and 1 food every 10 ticks.
pub fn peaceful_regen_tick(s: &mut Stats, max_health: f32, natural_regen: bool, difficulty: u8, tick: u64) {
    if difficulty == 0 && natural_regen {
        if tick % 20 == 0 {
            if s.health < max_health {
                s.health = (s.health + 1.0).min(max_health);
            }
            if s.saturation < 20.0 {
                s.saturation = (s.saturation + 1.0).min(20.0);
            }
        }
        if tick % 10 == 0 && s.food < MAX_FOOD {
            s.food += 1;
        }
    }
}

/// Vanilla `FoodData.tick` parameterized by `max_health`, `natural_regen`, and
/// `difficulty` (`0 = Peaceful, 1 = Easy, 2 = Normal, 3 = Hard`).
pub fn food_tick_difficulty(s: &mut Stats, max_health: f32, natural_regen: bool, difficulty: u8) -> HungerOut {
    let mut out = HungerOut::default();
    if s.exhaustion > EXHAUSTION_DROP {
        s.exhaustion -= EXHAUSTION_DROP;
        if s.saturation > 0.0 {
            s.saturation = (s.saturation - 1.0).max(0.0);
        } else if difficulty != 0 {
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
            out.starve = s.health > 10.0 || difficulty == 3 || (s.health > 1.0 && difficulty == 2);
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
    if sprinting { EXHAUSTION_SPRINT_JUMP } else { EXHAUSTION_JUMP }
}

/// Air supply step without respiration (`LivingEntity.baseTick`).
pub fn air_tick(air: &mut i32, eye_in_water: bool) -> bool {
    air_tick_with(air, eye_in_water, 0.0, 0.0)
}

/// Vanilla `LivingEntity.decreaseAirSupply` / `increaseAirSupply` with `Attributes.OXYGEN_BONUS`.
/// Returns true when the player takes drowning damage (`air <= -20`).
pub fn air_tick_with(air: &mut i32, eye_in_water: bool, oxygen_bonus: f64, rand01: f64) -> bool {
    if eye_in_water {
        if !(oxygen_bonus > 0.0 && rand01 >= 1.0 / (oxygen_bonus + 1.0)) {
            *air -= 1;
        }
        if *air <= DROWN_AT {
            *air = 0;
            return true;
        }
    } else if *air < MAX_AIR {
        *air = (*air + AIR_RECOVER).min(MAX_AIR);
    }
    false
}

/// Vanilla `PowderSnowBlock.entityInside` + `LivingEntity.aiStep` freezing tick.
/// Returns true when `ticks_frozen` changed.
pub fn freeze_tick(ticks_frozen: &mut i32, in_powder_snow: bool, can_freeze: bool, on_fire: bool) -> bool {
    let before = *ticks_frozen;
    if on_fire {
        *ticks_frozen = 0;
    } else if in_powder_snow && can_freeze {
        *ticks_frozen = (*ticks_frozen + 1).min(TICKS_REQUIRED_TO_FREEZE);
    } else {
        *ticks_frozen = (*ticks_frozen - 2).max(0);
    }
    *ticks_frozen != before
}

/// Exposure damage (void, lava). Hits on the first exposed tick, then every
/// `ENV_PERIOD` ticks, and the cooldown resets once the player is out.
pub(super) fn env_tick(cooldown: &mut u32, exposed: bool) -> bool {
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

/// Vanilla 26.3 `LivingEntity.calculateFallDamage`: `Mth.floor((fallDistance + 1e-6 - safe) * modifier)`.
pub fn fall_damage(distance: f64, modifier: f32) -> i32 {
    ((distance + 1.0e-6 - SAFE_FALL_DISTANCE) * modifier as f64).floor() as i32
}

/// `BlockTags.CLIMBABLE` (vanilla 26.3 `tags/block/climbable.json`, all 9 blocks).
pub(super) fn climbable(name: &str) -> bool {
    matches!(
        name,
        "minecraft:ladder"
            | "minecraft:vine"
            | "minecraft:scaffolding"
            | "minecraft:weeping_vines"
            | "minecraft:weeping_vines_plant"
            | "minecraft:twisting_vines"
            | "minecraft:twisting_vines_plant"
            | "minecraft:cave_vines"
            | "minecraft:cave_vines_plant"
    )
}

#[derive(Clone, Copy, Debug)]
pub(super) struct FoodProps {
    pub nutrition: i32,
    pub saturation: f32,
    pub always: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub(super) enum LandKind {
    Normal = 0,
    Hay = 1,
    Slime = 2,
    Honey = 3,
    PowderSnow = 4,
    HalfFall = 5,
    Stalagmite = 6,
    Farmland = 7,
}

pub(super) struct SurvivalLut {
    pub flags: Vec<u32>,
    pub land: Vec<LandKind>,
    pub food: Vec<Option<FoodProps>>,
    pub eat_ticks: Vec<u32>,
    pub freeze_immune_item: Vec<bool>,
    pub turtle_helmet_item: u32,
}

static SURVIVAL_LUT: OnceLock<SurvivalLut> = OnceLock::new();

pub(super) fn survival_lut() -> &'static SurvivalLut {
    SURVIVAL_LUT.get_or_init(|| {
        let d = rine_data::get();
        let n_blocks = d.blocks.states.len();
        let mut flags = vec![0u32; n_blocks];
        let mut land = vec![LandKind::Normal; n_blocks];
        for s in 0..n_blocks {
            let st = s as u16;
            let mut fl = 0u32;
            if d.blocks.has(st, rine_data::blocks::flag::WATER) {
                fl |= F_WATER;
            }
            if d.blocks.has(st, rine_data::blocks::flag::LAVA) {
                fl |= F_LAVA;
            }
            if d.blocks.has(st, rine_data::blocks::flag::AIR) {
                fl |= F_AIR;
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
                "minecraft:sweet_berry_bush" => {
                    fl |= F_BERRY_BUSH_ANY;
                    if d.blocks.get_prop(st, "age") != Some("0") {
                        fl |= F_BERRY_BUSH;
                    }
                }
                "minecraft:cobweb" => fl |= F_COBWEB,
                "minecraft:powder_snow" => fl |= F_POWDER_SNOW,
                "minecraft:wither_rose" => fl |= F_WITHER_ROSE,
                "minecraft:bubble_column" => fl |= F_BUBBLE_COLUMN | F_WATER,
                _ => {}
            }
            // Vanilla 26.3 `BlockBehaviour.isSuffocating` + `Blocks.java` overrides.
            let suffocating = match name {
                "minecraft:farmland" | "minecraft:soul_sand" | "minecraft:dirt_path" | "minecraft:mud" => true,
                "minecraft:piston" | "minecraft:sticky_piston" => d.blocks.get_prop(st, "extended") == Some("false"),
                _ => {
                    d.blocks.has(st, rine_data::blocks::flag::SOLID)
                        && d.blocks.has(st, rine_data::blocks::flag::FULL_CUBE)
                        && d.blocks.has(st, rine_data::blocks::flag::OPAQUE)
                }
            };
            if suffocating {
                fl |= F_SUFFOCATING;
            }
            flags[s] = fl;
            land[s] = match name {
                "minecraft:hay_block" => LandKind::Hay,
                "minecraft:slime_block" => LandKind::Slime,
                "minecraft:honey_block" => LandKind::Honey,
                "minecraft:powder_snow" => LandKind::PowderSnow,
                "minecraft:pointed_dripstone"
                    if d.blocks.get_prop(st, "vertical_direction") == Some("up")
                        && d.blocks.get_prop(st, "thickness") == Some("tip") =>
                {
                    LandKind::Stalagmite
                }
                "minecraft:farmland" => LandKind::Farmland,
                n if (n.ends_with("_bed") && n != "minecraft:straw_bed") || n.contains("shelf_mushroom") => LandKind::HalfFall,
                _ => LandKind::Normal,
            };
        }
        let n_items = d.items.items.len();
        let mut food = Vec::with_capacity(n_items);
        let mut eat_ticks = Vec::with_capacity(n_items);
        let mut freeze_immune_item = Vec::with_capacity(n_items);
        let mut turtle_helmet_item = 0u32;
        for it in &d.items.items {
            if it.name == "minecraft:turtle_helmet" {
                turtle_helmet_item = it.id;
            }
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
            // Vanilla `ItemTags.FREEZE_IMMUNE_WEARABLES`.
            let immune = matches!(
                it.name.as_str(),
                "minecraft:leather_helmet"
                    | "minecraft:leather_chestplate"
                    | "minecraft:leather_leggings"
                    | "minecraft:leather_boots"
                    | "minecraft:leather_horse_armor"
            );
            freeze_immune_item.push(immune);
        }
        SurvivalLut { flags, land, food, eat_ticks, freeze_immune_item, turtle_helmet_item }
    })
}

/// Vanilla 26.3 `BlockBehaviour.isSuffocating` (precomputed in `SurvivalLut`).
#[inline]
pub fn is_suffocating(state: u16) -> bool {
    survival_lut().flags.get(state as usize).copied().unwrap_or(0) & F_SUFFOCATING != 0
}

/// Food data from the generated items table. `None` for non-food items.
pub(super) fn food_of(item: u32) -> Option<FoodProps> {
    survival_lut().food.get(item as usize).copied().flatten()
}

pub(super) fn eat_ticks(item: u32) -> u32 {
    survival_lut().eat_ticks.get(item as usize).copied().unwrap_or(32)
}

#[inline]
fn aabbs_overlap(a: [f64; 6], b: [f64; 6]) -> bool {
    a[0] < b[3] && a[3] > b[0] && a[1] < b[4] && a[4] > b[1] && a[2] < b[5] && a[5] > b[2]
}

#[inline]
fn any_shape_overlaps<F: Fn(u16) -> u8>(w: &World, bb: [f64; 6], classify: F) -> bool {
    let (min_x, max_x) = (bb[0].floor() as i32, bb[3].floor() as i32);
    let (min_y, max_y) = ((bb[1].floor() as i32).max(rine_world::MIN_Y), (bb[4].floor() as i32).min(rine_world::MAX_Y));
    let (min_z, max_z) = (bb[2].floor() as i32, bb[5].floor() as i32);
    if min_y > max_y {
        return false;
    }
    let blocks = &rine_data::get().blocks;
    for bz in min_z..=max_z {
        for bx in min_x..=max_x {
            let Some(cslot) = w.chunks.get(&rine_world::ChunkPos::new(bx >> 4, bz >> 4)) else { continue };
            let (lx, lz) = (bx & 15, bz & 15);
            for by in min_y..=max_y {
                let st = cslot.chunk.get(lx, by, lz);
                match classify(st) {
                    0 => continue,
                    2 => return true,
                    _ => {}
                }
                let shape_id = blocks.states[st as usize].shape as usize;
                let (ox, oy, oz) = (bx as f64, by as f64, bz as f64);
                for sh in &blocks.shapes[shape_id] {
                    let sbb = [ox + sh[0] as f64, oy + sh[1] as f64, oz + sh[2] as f64, ox + sh[3] as f64, oy + sh[4] as f64, oz + sh[5] as f64];
                    if aabbs_overlap(bb, sbb) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Vanilla `Player.canPlayerFitWithinBlocksAndEntitiesWhen(Pose)`: checks the
/// deflated pose AABB (scaled by `Attributes.SCALE`) against exact block collision shapes.
pub fn can_player_fit_scaled(w: &World, pos: [f64; 3], pose: u8, scale: f64) -> bool {
    use rine_data::blocks::flag;
    const EPS: f64 = 1.0e-7;
    let s = scale.max(0.0625);
    let hw = (if pose == POSE_SLEEPING { 0.1 } else { 0.3 }) * s;
    let h = pose_height(pose) * s;
    let bb = [pos[0] - hw + EPS, pos[1] + EPS, pos[2] - hw + EPS, pos[0] + hw - EPS, pos[1] + h - EPS, pos[2] + hw - EPS];
    let blocks = &rine_data::get().blocks;
    !any_shape_overlaps(w, bb, |st| {
        if blocks.has(st, flag::AIR | flag::NO_COLLISION) { 0 } else if blocks.has(st, flag::FULL_CUBE) { 2 } else { 1 }
    })
}

/// Vanilla `Player.canPlayerFitWithinBlocksAndEntitiesWhen(Pose)` at default scale `1.0`.
pub fn can_player_fit(w: &World, pos: [f64; 3], pose: u8) -> bool {
    can_player_fit_scaled(w, pos, pose, 1.0)
}

/// Vanilla `Player.updatePlayerPose` scaled by `Attributes.SCALE`: falls back to
/// `CROUCHING` then `SWIMMING` when a low ceiling blocks `desired`.
pub fn compute_player_pose_scaled(w: &World, pos: [f64; 3], current: u8, desired: u8, spectator: bool, scale: f64) -> u8 {
    if spectator {
        return desired;
    }
    if !can_player_fit_scaled(w, pos, POSE_SWIMMING, scale) {
        return current;
    }
    if desired == POSE_SLEEPING || can_player_fit_scaled(w, pos, desired, scale) {
        desired
    } else if can_player_fit_scaled(w, pos, POSE_CROUCHING, scale) {
        POSE_CROUCHING
    } else {
        POSE_SWIMMING
    }
}

/// Vanilla `Player.updatePlayerPose` at default scale `1.0`.
pub fn compute_player_pose(w: &World, pos: [f64; 3], current: u8, desired: u8, spectator: bool) -> u8 {
    compute_player_pose_scaled(w, pos, current, desired, spectator, 1.0)
}

/// Vanilla `Entity.isInWall`: tests the `(0.6 * scale * 0.8) x 1e-6 x (0.6 * scale * 0.8)`
/// eye AABB against suffocating block collision shapes.
pub fn is_in_wall_scaled(w: &World, eye: [f64; 3], scale: f64) -> bool {
    const HH: f64 = 5.0e-7;
    let hw = 0.6 * scale.max(0.0625) * 0.8 * 0.5;
    let bb = [eye[0] - hw, eye[1] - HH, eye[2] - hw, eye[0] + hw, eye[1] + HH, eye[2] + hw];
    let lut = survival_lut();
    any_shape_overlaps(w, bb, |st| if lut.flags.get(st as usize).copied().unwrap_or(0) & F_SUFFOCATING != 0 { 1 } else { 0 })
}

/// Vanilla `Entity.isInWall` at default scale `1.0`.
pub fn is_in_wall(w: &World, eye: [f64; 3]) -> bool {
    is_in_wall_scaled(w, eye, 1.0)
}

/// Vanilla `LivingEntity.handleFallFlyingCollisions`: `(prevHorizSpeed - newHorizSpeed) * 10 - 3`.
#[inline]
pub fn elytra_wall_damage(prev_horiz: f64, cur_horiz: f64) -> f32 {
    ((prev_horiz - cur_horiz) * 10.0 - 3.0) as f32
}

/// Checks whether a player's horizontal flight bounding box is colliding with a solid wall block.
pub fn has_horizontal_wall_collision(w: &World, pos: [f64; 3], scale: f64) -> bool {
    use rine_data::blocks::flag;
    let s = scale.max(0.0625);
    let hw = 0.3 * s + 0.08;
    let h = (0.6 * s).max(0.2);
    let bb = [pos[0] - hw, pos[1] + 0.05, pos[2] - hw, pos[0] + hw, pos[1] + h - 0.05, pos[2] + hw];
    let blocks = &rine_data::get().blocks;
    any_shape_overlaps(w, bb, |st| {
        if blocks.has(st, flag::AIR | flag::NO_COLLISION) { 0 } else if blocks.has(st, flag::FULL_CUBE) { 2 } else { 1 }
    })
}

/// Block facts around the player, read before any mutable borrow of `Game`.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Probe {
    pub eye_in_water: bool,
    pub eye_bubble_column: bool,
    pub eye_powder_snow: bool,
    pub feet_in_water: bool,
    pub feet_in_lava: bool,
    pub feet_climbable: bool,
    pub feet_honey: bool,
    pub feet_fire: bool,
    pub feet_soul_fire: bool,
    pub feet_campfire: bool,
    pub feet_soul_campfire: bool,
    pub feet_cactus: bool,
    pub feet_berry_bush: bool,
    pub feet_powder_snow: bool,
    pub feet_wither_rose: bool,
    pub in_cobweb: bool,
    pub in_berry_bush_any: bool,
    pub below_magma: bool,
    pub below_air: bool,
}

impl Probe {
    pub(super) fn at(g: &crate::game::Game, dim: rine_world::DimensionId, pos: [f64; 3], eye: [f64; 3]) -> Self {
        Self::at_world(g.dim_world(dim), dim, pos, eye)
    }

    pub(super) fn at_world(w: &World, dim: rine_world::DimensionId, pos: [f64; 3], eye: [f64; 3]) -> Self {
        let lut = survival_lut();
        let (fx, fy, fz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
        let (ex, ey, ez) = (eye[0].floor() as i32, eye[1].floor() as i32, eye[2].floor() as i32);
        let by = (pos[1] - 0.2).floor() as i32;
        let min_y = dim.min_y();
        let max_y = dim.max_y();
        let f_valid = (min_y..=max_y).contains(&fy);
        let e_valid = (min_y..=max_y).contains(&ey);
        let b_valid = (min_y..=max_y).contains(&by);
        let fcp = rine_world::ChunkPos::new(fx >> 4, fz >> 4);
        let ecp = rine_world::ChunkPos::new(ex >> 4, ez >> 4);
        let mut feet_fl = 0u32;
        let mut eye_fl = 0u32;
        let mut below_fl = F_AIR;
        if let Some(fslot) = w.chunks.get(&fcp) {
            if f_valid {
                let fst = fslot.chunk.get(fx & 15, fy, fz & 15);
                feet_fl = lut.flags.get(fst as usize).copied().unwrap_or(0);
            }
            if b_valid {
                let bst = fslot.chunk.get(fx & 15, by, fz & 15);
                below_fl = lut.flags.get(bst as usize).copied().unwrap_or(F_AIR);
            }
            if e_valid && ecp == fcp {
                let est = fslot.chunk.get(ex & 15, ey, ez & 15);
                eye_fl = lut.flags.get(est as usize).copied().unwrap_or(0);
            }
        }
        if e_valid && ecp != fcp {
            if let Some(eslot) = w.chunks.get(&ecp) {
                let est = eslot.chunk.get(ex & 15, ey, ez & 15);
                eye_fl = lut.flags.get(est as usize).copied().unwrap_or(0);
            }
        }
        let body_fl = feet_fl | eye_fl;
        Self {
            eye_in_water: eye_fl & F_WATER != 0,
            eye_bubble_column: eye_fl & F_BUBBLE_COLUMN != 0,
            eye_powder_snow: eye_fl & F_POWDER_SNOW != 0,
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
            feet_wither_rose: feet_fl & F_WITHER_ROSE != 0,
            in_cobweb: body_fl & F_COBWEB != 0,
            in_berry_bush_any: body_fl & F_BERRY_BUSH_ANY != 0,
            below_magma: below_fl & F_MAGMA != 0,
            below_air: below_fl & F_AIR != 0,
        }
    }
}

/// Vanilla `Player.getProjectile` search order for arrows: offhand -> hotbar -> main inventory.
pub(super) fn find_arrow_slot(inv: &Inventory) -> Option<usize> {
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
pub(super) fn find_crossbow_ammo(inv: &Inventory) -> Option<usize> {
    if !inv.slots[45].is_empty() && crate::item_use::is_firework(inv.slots[45].item) {
        return Some(45);
    }
    find_arrow_slot(inv)
}

/// Simple stepped raycast along player look direction for bottle/boat use.
pub(super) fn raycast_any(world: &World, eye: [f64; 3], yaw: f32, pitch: f32, reach: f64) -> Option<(rine_protocol::BlockPos, [f64; 3], u16)> {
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

/// Vanilla `LivingEntity.canFreeze`: spectator or any `FREEZE_IMMUNE_WEARABLES` armor piece is immune.
#[inline]
pub(super) fn can_player_freeze(gm: u8, inv: &Inventory) -> bool {
    if gm == 3 {
        return false;
    }
    let lut = survival_lut();
    for s in 5..=8 {
        let st = &inv.slots[s];
        if !st.is_empty() && lut.freeze_immune_item.get(st.item as usize).copied().unwrap_or(false) {
            return false;
        }
    }
    true
}
