//! Vanilla 26.3 Custom Spawners:
//! - `PhantomSpawner` (`net.minecraft.world.level.levelgen.PhantomSpawner`)
//! - `PatrolSpawner` (`net.minecraft.world.level.levelgen.PatrolSpawner`)
//! - `WanderingTraderSpawner` (`net.minecraft.world.entity.npc.wanderingtrader.WanderingTraderSpawner`)
//! - `CatSpawner` (`net.minecraft.world.entity.npc.CatSpawner`)
//! - `can_despawn_far_away` (`Mob.removeWhenFarAway` / `requiresCustomPersistence`)
//! - `ominous_banner_stack` / `ominous_bottle_stack` (`Raid.getOminousBannerInstance`)

use super::super::super::mobs::{next_f32, next_int};
use super::super::super::behaviors::brain::{Occupancy, PoiManager, PoiType};
use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::sync::OnceLock;
use uuid::Uuid;

/// Player snapshot used by custom spawners without coupling to `Game` or `Player`.
#[derive(Clone, Copy, Debug)]
pub struct SpawnerPlayer {
    pub eid: i32,
    pub uuid: Uuid,
    pub pos: [f64; 3],
    pub is_spectator: bool,
    pub is_creative: bool,
    pub time_since_rest: i32,
}

/// Spawn directive emitted by a custom spawner and executed deterministically by the host.
#[derive(Clone, Debug)]
pub struct CustomSpawnCmd {
    pub dim: DimensionId,
    pub entity_name: &'static str,
    pub pos: [f64; 3],
    pub patrol_leader: bool,
    pub persistence_required: bool,
    pub despawn_delay: Option<i32>,
    pub force_cat_black: bool,
    pub leash_to_prev_trader: bool,
    pub wander_target: Option<BlockPos>,
}

/// Narrow read-only world view for custom spawners (avoids coupling to `Game`).
pub trait CustomSpawnerView {
    fn rule_bool(&self, name: &str) -> bool;
    fn difficulty(&self) -> u8;
    fn day_time(&self) -> i64;
    fn sky_darken(&self) -> u8;
    fn sea_level(&self) -> i32;
    fn can_see_sky(&self, pos: BlockPos) -> bool;
    fn height_motion_blocking_no_leaves(&self, x: i32, z: i32) -> i32;
    fn has_chunks_around(&self, x: i32, z: i32, radius_blocks: i32) -> bool;
    fn is_valid_empty_spawn_block(&self, pos: BlockPos) -> bool;
    fn is_solid_ground_spawn(&self, pos: BlockPos) -> bool;
    fn is_mushroom_or_no_patrol_biome(&self, pos: BlockPos) -> bool;
    fn is_without_wandering_trader_biome(&self, pos: BlockPos) -> bool;
    fn is_in_swamp_hut(&self, pos: BlockPos) -> bool;
    fn count_cats_in_box(&self, center: BlockPos, horiz: f64, vert: f64) -> usize;
    fn effective_difficulty_at(&self, pos: BlockPos) -> f32;
    fn players(&self) -> &[SpawnerPlayer];
}

// ---------------------------------------------------------------------------
// PhantomSpawner (`net.minecraft.world.level.levelgen.PhantomSpawner`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct PhantomSpawner {
    next_tick: i32,
}

impl PhantomSpawner {
    pub const INSOMNIA_START_TICKS: i32 = 72_000; // 3 in-game days

    pub fn new() -> Self {
        Self { next_tick: 0 }
    }

    pub fn set_next_tick(&mut self, ticks: i32) {
        self.next_tick = ticks;
    }

    /// Runs one tick of Vanilla 26.3 `PhantomSpawner.tick`.
    pub fn tick<V: CustomSpawnerView>(
        &mut self,
        view: &V,
        spawn_enemies: bool,
        rng: &mut u64,
        out: &mut Vec<CustomSpawnCmd>,
    ) {
        if !spawn_enemies || view.difficulty() == 0 {
            return;
        }
        if !view.rule_bool("spawn_phantoms") {
            return;
        }
        self.next_tick -= 1;
        if self.next_tick > 0 {
            return;
        }
        // Vanilla: (60 + random.nextInt(60)) * 20 = 1200..2380 ticks
        self.next_tick += (60 + next_int(rng, 60)) * 20;
        if view.sky_darken() < 5 {
            return;
        }
        let sea = view.sea_level();
        let diff_id = i32::from(view.difficulty());
        for p in view.players() {
            if p.is_spectator {
                continue;
            }
            let ppos = BlockPos::new(
                p.pos[0].floor() as i32,
                p.pos[1].floor() as i32,
                p.pos[2].floor() as i32,
            );
            if ppos.y < sea || !view.can_see_sky(ppos) {
                continue;
            }
            let eff_diff = view.effective_difficulty_at(ppos);
            if eff_diff <= next_f32(rng) * 3.0 {
                continue;
            }
            let insomnia = p.time_since_rest.max(1);
            if next_int(rng, insomnia) < Self::INSOMNIA_START_TICKS {
                continue;
            }
            let spawn_pos = BlockPos::new(
                ppos.x - 10 + next_int(rng, 21),
                ppos.y + 20 + next_int(rng, 15),
                ppos.z - 10 + next_int(rng, 21),
            );
            if !view.is_valid_empty_spawn_block(spawn_pos) {
                continue;
            }
            let group_size = 1 + next_int(rng, diff_id + 1);
            for _ in 0..group_size {
                out.push(CustomSpawnCmd {
                    dim: DimensionId::Overworld,
                    entity_name: "phantom",
                    pos: [spawn_pos.x as f64 + 0.5, spawn_pos.y as f64, spawn_pos.z as f64 + 0.5],
                    patrol_leader: false,
                    persistence_required: false,
                    despawn_delay: None,
                    force_cat_black: false,
                    leash_to_prev_trader: false,
                    wander_target: None,
                });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// PatrolSpawner (`net.minecraft.world.level.levelgen.PatrolSpawner`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct PatrolSpawner {
    next_tick: i32,
}

impl PatrolSpawner {
    /// Vanilla 5 days = 120,000 ticks before patrols begin.
    pub const START_DAY_COUNT: i64 = 5;

    pub fn new() -> Self {
        Self { next_tick: 12_000 }
    }

    pub fn set_next_tick(&mut self, ticks: i32) {
        self.next_tick = ticks;
    }

    /// Runs one tick of Vanilla 26.3 `PatrolSpawner.tick`.
    pub fn tick<V: CustomSpawnerView>(
        &mut self,
        view: &V,
        poi: &PoiManager,
        spawn_enemies: bool,
        rng: &mut u64,
        out: &mut Vec<CustomSpawnCmd>,
    ) {
        if !spawn_enemies || view.difficulty() == 0 {
            return;
        }
        if !view.rule_bool("spawn_patrols") {
            return;
        }
        self.next_tick -= 1;
        if self.next_tick > 0 {
            return;
        }
        self.next_tick += 12_000 + next_int(rng, 1200);
        let day_count = view.day_time() / 24_000;
        if day_count < Self::START_DAY_COUNT || view.sky_darken() >= 4 {
            return;
        }
        // Vanilla: random.nextInt(5) != 0 -> 20% chance
        if next_int(rng, 5) != 0 {
            return;
        }
        let players = view.players();
        if players.is_empty() {
            return;
        }
        let player = players[next_int(rng, players.len() as i32) as usize];
        if player.is_spectator {
            return;
        }
        let ppos = BlockPos::new(
            player.pos[0].floor() as i32,
            player.pos[1].floor() as i32,
            player.pos[2].floor() as i32,
        );
        if poi.is_close_to_village(DimensionId::Overworld, ppos, 2) {
            return;
        }
        let dx = (24 + next_int(rng, 24)) * if next_int(rng, 2) == 0 { -1 } else { 1 };
        let dz = (24 + next_int(rng, 24)) * if next_int(rng, 2) == 0 { -1 } else { 1 };
        let mut sx = ppos.x + dx;
        let mut sz = ppos.z + dz;
        if !view.has_chunks_around(sx, sz, 10) {
            return;
        }
        let check_pos = BlockPos::new(sx, ppos.y, sz);
        if view.is_mushroom_or_no_patrol_biome(check_pos) {
            return;
        }
        let group_size = (view.effective_difficulty_at(check_pos).ceil() as i32) + 1;
        for i in 0..group_size {
            let sy = view.height_motion_blocking_no_leaves(sx, sz);
            let pos = BlockPos::new(sx, sy, sz);
            if !view.is_valid_empty_spawn_block(pos) || !view.is_solid_ground_spawn(pos) {
                if i == 0 {
                    break;
                }
            } else {
                out.push(CustomSpawnCmd {
                    dim: DimensionId::Overworld,
                    entity_name: "pillager",
                    pos: [sx as f64 + 0.5, sy as f64, sz as f64 + 0.5],
                    patrol_leader: i == 0,
                    persistence_required: false,
                    despawn_delay: None,
                    force_cat_black: false,
                    leash_to_prev_trader: false,
                    wander_target: None,
                });
            }
            sx += next_int(rng, 5) - next_int(rng, 5);
            sz += next_int(rng, 5) - next_int(rng, 5);
        }
    }
}

// ---------------------------------------------------------------------------
// WanderingTraderSpawner (`WanderingTraderSpawner.java`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct WanderingTraderSpawner {
    tick_delay: i32,
    spawn_delay: i32,
    spawn_chance: i32,
}

impl Default for WanderingTraderSpawner {
    fn default() -> Self {
        Self::new()
    }
}

impl WanderingTraderSpawner {
    pub const DEFAULT_TICK_DELAY: i32 = 1200;
    pub const DEFAULT_SPAWN_DELAY: i32 = 24_000;
    pub const MIN_SPAWN_CHANCE: i32 = 25;
    pub const MAX_SPAWN_CHANCE: i32 = 75;
    pub const TRADER_DESPAWN_DELAY: i32 = 48_000;

    pub fn new() -> Self {
        Self {
            tick_delay: Self::DEFAULT_TICK_DELAY,
            spawn_delay: Self::DEFAULT_SPAWN_DELAY,
            spawn_chance: Self::MIN_SPAWN_CHANCE,
        }
    }

    pub fn spawn_delay(&self) -> i32 {
        self.spawn_delay
    }

    pub fn spawn_chance(&self) -> i32 {
        self.spawn_chance
    }

    pub fn configure(&mut self, tick_delay: i32, spawn_delay: i32, spawn_chance: i32) {
        self.tick_delay = tick_delay;
        self.spawn_delay = spawn_delay;
        self.spawn_chance = spawn_chance;
    }

    /// Runs one tick of Vanilla 26.3 `WanderingTraderSpawner.tick`.
    pub fn tick<V: CustomSpawnerView>(
        &mut self,
        view: &V,
        poi: &PoiManager,
        rng: &mut u64,
        out: &mut Vec<CustomSpawnCmd>,
    ) {
        if !view.rule_bool("spawn_wandering_traders") {
            return;
        }
        self.tick_delay -= 1;
        if self.tick_delay > 0 {
            return;
        }
        self.tick_delay = Self::DEFAULT_TICK_DELAY;
        self.spawn_delay -= Self::DEFAULT_TICK_DELAY;
        if self.spawn_delay > 0 {
            return;
        }
        self.spawn_delay = Self::DEFAULT_SPAWN_DELAY;
        let chance_to_spawn = self.spawn_chance;
        self.spawn_chance = (self.spawn_chance + 25).clamp(Self::MIN_SPAWN_CHANCE, Self::MAX_SPAWN_CHANCE);
        if next_int(rng, 100) <= chance_to_spawn && self.try_spawn(view, poi, rng, out) {
            self.spawn_chance = Self::MIN_SPAWN_CHANCE;
        }
    }

    fn try_spawn<V: CustomSpawnerView>(
        &self,
        view: &V,
        poi: &PoiManager,
        rng: &mut u64,
        out: &mut Vec<CustomSpawnCmd>,
    ) -> bool {
        let players = view.players();
        if players.is_empty() {
            return true;
        }
        // Vanilla: 1-in-10 roll (gives 2.5% -> 5.0% -> 7.5% effective chance)
        if next_int(rng, 10) != 0 {
            return false;
        }
        let player = players[next_int(rng, players.len() as i32) as usize];
        let ppos = BlockPos::new(
            player.pos[0].floor() as i32,
            player.pos[1].floor() as i32,
            player.pos[2].floor() as i32,
        );
        let reference = poi
            .find_closest(DimensionId::Overworld, ppos, 48, |k| k == PoiType::Meeting, Occupancy::Any)
            .map_or(ppos, |r| r.pos);
        let Some(spawn_pos) = find_spawn_near(view, reference, 48, rng) else {
            return false;
        };
        if view.is_without_wandering_trader_biome(spawn_pos) {
            return false;
        }
        out.push(CustomSpawnCmd {
            dim: DimensionId::Overworld,
            entity_name: "wandering_trader",
            pos: [spawn_pos.x as f64 + 0.5, spawn_pos.y as f64, spawn_pos.z as f64 + 0.5],
            patrol_leader: false,
            persistence_required: false,
            despawn_delay: Some(Self::TRADER_DESPAWN_DELAY),
            force_cat_black: false,
            leash_to_prev_trader: false,
            wander_target: Some(reference),
        });
        for _ in 0..2 {
            if let Some(lpos) = find_spawn_near(view, spawn_pos, 4, rng) {
                out.push(CustomSpawnCmd {
                    dim: DimensionId::Overworld,
                    entity_name: "trader_llama",
                    pos: [lpos.x as f64 + 0.5, lpos.y as f64, lpos.z as f64 + 0.5],
                    patrol_leader: false,
                    persistence_required: false,
                    despawn_delay: Some(47_999),
                    force_cat_black: false,
                    leash_to_prev_trader: true,
                    wander_target: None,
                });
            }
        }
        true
    }
}

fn find_spawn_near<V: CustomSpawnerView>(
    view: &V,
    reference: BlockPos,
    radius: i32,
    rng: &mut u64,
) -> Option<BlockPos> {
    let span = (radius * 2).max(1);
    for _ in 0..10 {
        let x = reference.x + next_int(rng, span) - radius;
        let z = reference.z + next_int(rng, span) - radius;
        let y = view.height_motion_blocking_no_leaves(x, z);
        let pos = BlockPos::new(x, y, z);
        if view.is_solid_ground_spawn(pos) && view.is_valid_empty_spawn_block(pos) {
            return Some(pos);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// CatSpawner (`net.minecraft.world.entity.npc.CatSpawner`)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
pub struct CatSpawner {
    next_tick: i32,
}

impl CatSpawner {
    pub const TICK_DELAY: i32 = 1200;

    pub fn new() -> Self {
        Self { next_tick: Self::TICK_DELAY }
    }

    pub fn set_next_tick(&mut self, ticks: i32) {
        self.next_tick = ticks;
    }

    /// Runs one tick of Vanilla 26.3 `CatSpawner.tick`.
    pub fn tick<V: CustomSpawnerView>(
        &mut self,
        view: &V,
        poi: &PoiManager,
        rng: &mut u64,
        out: &mut Vec<CustomSpawnCmd>,
    ) {
        self.next_tick -= 1;
        if self.next_tick > 0 {
            return;
        }
        self.next_tick = Self::TICK_DELAY;
        let players = view.players();
        if players.is_empty() {
            return;
        }
        let player = players[next_int(rng, players.len() as i32) as usize];
        let dx = (8 + next_int(rng, 24)) * if next_int(rng, 2) == 0 { -1 } else { 1 };
        let dz = (8 + next_int(rng, 24)) * if next_int(rng, 2) == 0 { -1 } else { 1 };
        let spawn_pos = BlockPos::new(
            player.pos[0].floor() as i32 + dx,
            player.pos[1].floor() as i32,
            player.pos[2].floor() as i32 + dz,
        );
        if !view.has_chunks_around(spawn_pos.x, spawn_pos.z, 10) {
            return;
        }
        if !view.is_solid_ground_spawn(spawn_pos) || !view.is_valid_empty_spawn_block(spawn_pos) {
            return;
        }
        if poi.is_close_to_village(DimensionId::Overworld, spawn_pos, 2) {
            // Vanilla: > 4 occupied HOME POIs within 48 blocks AND < 5 cats within 48x8x48 box
            let beds = poi.count_in_range(DimensionId::Overworld, spawn_pos, 48, |k| k == PoiType::Home, Occupancy::IsOccupied);
            if beds > 4 && view.count_cats_in_box(spawn_pos, 48.0, 8.0) < 5 {
                out.push(CustomSpawnCmd {
                    dim: DimensionId::Overworld,
                    entity_name: "cat",
                    pos: [spawn_pos.x as f64 + 0.5, spawn_pos.y as f64, spawn_pos.z as f64 + 0.5],
                    patrol_leader: false,
                    persistence_required: false,
                    despawn_delay: None,
                    force_cat_black: false,
                    leash_to_prev_trader: false,
                    wander_target: None,
                });
            }
        } else if view.is_in_swamp_hut(spawn_pos) && view.count_cats_in_box(spawn_pos, 16.0, 8.0) == 0 {
            out.push(CustomSpawnCmd {
                dim: DimensionId::Overworld,
                entity_name: "cat",
                pos: [spawn_pos.x as f64 + 0.5, spawn_pos.y as f64, spawn_pos.z as f64 + 0.5],
                patrol_leader: false,
                persistence_required: true,
                despawn_delay: None,
                force_cat_black: true,
                leash_to_prev_trader: false,
                wander_target: None,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Ominous Banner & Ominous Bottle builders (`Raid.getOminousBannerInstance`)
// ---------------------------------------------------------------------------

/// Builds the exact Vanilla 26.3 Ominous Banner (`white_banner` with 8 patterns,
/// hidden banner tooltip, `block.minecraft.ominous_banner` item_name, uncommon rarity).
pub fn ominous_banner_stack() -> Stack {
    let items = &rine_data::get().items;
    let Some(item_id) = items.by_name("white_banner").map(|i| i.id) else {
        return Stack::EMPTY;
    };
    let mut stack = Stack::new(item_id, 1);
    let c = components::ids();
    let patterns = [
        ("minecraft:rhombus", "cyan"),
        ("minecraft:stripe_bottom", "light_gray"),
        ("minecraft:stripe_center", "gray"),
        ("minecraft:border", "light_gray"),
        ("minecraft:stripe_middle", "black"),
        ("minecraft:half_horizontal", "light_gray"),
        ("minecraft:circle", "light_gray"),
        ("minecraft:border", "black"),
    ];
    let list: Vec<Tag> = patterns
        .into_iter()
        .map(|(pat, col)| {
            let mut m = Tag::compound();
            m.put("pattern", Tag::String(pat.to_string()));
            m.put("color", Tag::String(col.to_string()));
            m
        })
        .collect();
    stack.set_component_nbt(c.banner_patterns, Tag::List(list));
    let mut name = Tag::compound();
    name.put("translate", Tag::String("block.minecraft.ominous_banner".to_string()));
    stack.set_component_nbt(c.item_name, name);
    stack.set_component_nbt(c.rarity, Tag::String("uncommon".to_string()));
    stack
}

/// Builds a Vanilla 26.3 `ominous_bottle` with `ominous_bottle_amplifier` (`0..=4`).
pub fn ominous_bottle_stack(amplifier: i32) -> Stack {
    let items = &rine_data::get().items;
    let Some(item_id) = items.by_name("ominous_bottle").map(|i| i.id) else {
        return Stack::EMPTY;
    };
    let mut stack = Stack::new(item_id, 1);
    let amp = amplifier.clamp(0, 4);
    if let Some(cid) = rine_data::get().registries.reg("minecraft:data_component_type").id("minecraft:ominous_bottle_amplifier") {
        stack.set_component_nbt(cid, Tag::Int(amp));
    }
    stack
}

// ---------------------------------------------------------------------------
// Despawn filter (`Mob.removeWhenFarAway` / `requiresCustomPersistence`)
// ---------------------------------------------------------------------------

struct NeverDespawnLut {
    never_despawn: Vec<bool>,
}

static NEVER_DESPAWN_LUT: OnceLock<NeverDespawnLut> = OnceLock::new();

fn never_despawn_lut() -> &'static NeverDespawnLut {
    NEVER_DESPAWN_LUT.get_or_init(|| {
        let ents = &rine_data::get().entities.list;
        let never_despawn = ents
            .iter()
            .map(|e| {
                matches!(
                    e.name.as_str(),
                    "wither"
                        | "ender_dragon"
                        | "iron_golem"
                        | "snow_golem"
                        | "villager"
                        | "wandering_trader"
                        | "shulker"
                        | "warden"
                        | "copper_golem"
                        | "allay"
                        | "elder_guardian"
                        | "creaking"
                        | "happy_ghast"
                        | "sniffer"
                        | "camel"
                        | "camel_husk"
                        | "horse"
                        | "donkey"
                        | "mule"
                        | "skeleton_horse"
                        | "zombie_horse"
                        | "llama"
                        | "cow"
                        | "pig"
                        | "sheep"
                        | "chicken"
                        | "mooshroom"
                        | "rabbit"
                        | "fox"
                        | "panda"
                        | "polar_bear"
                        | "goat"
                        | "frog"
                        | "turtle"
                        | "armadillo"
                        | "bee"
                        | "axolotl"
                        | "strider"
                        | "ocelot"
                        | "wolf"
                        | "cat"
                        | "parrot"
                        | "nautilus"
                        | "piglin_brute"
                )
            })
            .collect();
        NeverDespawnLut { never_despawn }
    })
}

/// Exact Vanilla 26.3 `Mob.removeWhenFarAway` + `Mob.requiresCustomPersistence`:
/// returns `true` only if the mob may despawn when far from players (>32 soft / >128 hard).
#[inline]
pub fn can_despawn_far_away(
    ty: u16,
    persistence_required: bool,
    tamed: bool,
    from_bucket: bool,
    is_passenger_or_leashed: bool,
) -> bool {
    if persistence_required || tamed || from_bucket || is_passenger_or_leashed {
        return false;
    }
    !never_despawn_lut()
        .never_despawn
        .get(ty as usize)
        .copied()
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// NaturalSpawner helpers: Moon brightness, PotentialCalculator, StructureBox
// ---------------------------------------------------------------------------

/// Vanilla `DimensionType.MOON_BRIGHTNESS_PER_PHASE` indexed by `(day_time / 24000).rem_euclid(8)`.
pub const MOON_BRIGHTNESS_PER_PHASE: [f32; 8] = [1.0, 0.75, 0.5, 0.25, 0.0, 0.25, 0.5, 0.75];

/// Exact Vanilla 26.3 moon phase brightness (`0.0` new moon .. `1.0` full moon).
#[inline]
pub fn moon_brightness(day_time: i64) -> f32 {
    let phase = (day_time.div_euclid(24_000)).rem_euclid(8) as usize;
    MOON_BRIGHTNESS_PER_PHASE[phase]
}

/// Exact Vanilla `MobSpawnSettings.MobSpawnCost` (`charge`, `energy_budget`).
#[derive(Clone, Copy, Debug)]
pub struct MobSpawnCost {
    pub charge: f64,
    pub energy_budget: f64,
}

/// Exact Vanilla 26.3 `net.minecraft.world.level.PotentialCalculator`.
#[derive(Clone, Debug, Default)]
pub struct PotentialCalculator {
    charges: Vec<([i32; 3], f64)>,
}

impl PotentialCalculator {
    #[inline]
    pub fn clear(&mut self) {
        self.charges.clear();
    }

    #[inline]
    pub fn add_charge(&mut self, pos: [i32; 3], charge: f64) {
        if charge != 0.0 {
            self.charges.push((pos, charge));
        }
    }

    #[inline]
    pub fn get_potential_energy_change(&self, pos: [i32; 3], charge: f64) -> f64 {
        if charge == 0.0 || self.charges.is_empty() {
            return 0.0;
        }
        let mut potential_change = 0.0_f64;
        for &(p, c) in &self.charges {
            let dx = f64::from(p[0] - pos[0]);
            let dy = f64::from(p[1] - pos[1]);
            let dz = f64::from(p[2] - pos[2]);
            let d2 = dx * dx + dy * dy + dz * dz;
            potential_change += if d2 == 0.0 { f64::INFINITY } else { c / d2.sqrt() };
        }
        potential_change * charge
    }
}

/// Vanilla 26.3 `StructureSpawnOverride` kind extracted from `Structures.java`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureOverrideKind {
    Fortress,
    OceanMonument,
    PillagerOutpost,
    SwampHut,
    AncientCity,
    TrialChambers,
}

impl StructureOverrideKind {
    pub fn from_structure_id(id: &str) -> Option<Self> {
        let short = id.strip_prefix("minecraft:").unwrap_or(id);
        match short {
            "fortress" => Some(Self::Fortress),
            "monument" => Some(Self::OceanMonument),
            "pillager_outpost" => Some(Self::PillagerOutpost),
            "swamp_hut" => Some(Self::SwampHut),
            "ancient_city" => Some(Self::AncientCity),
            "trial_chambers" => Some(Self::TrialChambers),
            _ => None,
        }
    }
}

/// Parsed structure bounding box (`[min_x, min_y, min_z, max_x, max_y, max_z]`).
#[derive(Clone, Copy, Debug)]
pub struct StructureBox {
    pub kind: StructureOverrideKind,
    pub bb: [i32; 6],
    pub is_piece: bool,
}

impl StructureBox {
    #[inline]
    pub fn contains(&self, x: i32, y: i32, z: i32) -> bool {
        x >= self.bb[0]
            && x <= self.bb[3]
            && y >= self.bb[1]
            && y <= self.bb[4]
            && z >= self.bb[2]
            && z <= self.bb[5]
    }
}

/// Extracts structure spawn-override bounding boxes from a chunk's `structures.starts` NBT.
pub fn collect_chunk_structure_boxes(chunk: &rine_world::Chunk, out: &mut Vec<StructureBox>) {
    for (name, start_tag) in &chunk.structures.starts {
        let Some(kind) = StructureOverrideKind::from_structure_id(name) else {
            continue;
        };
        let mut union = [i32::MAX, i32::MAX, i32::MAX, i32::MIN, i32::MIN, i32::MIN];
        let mut any_piece = false;
        if let Some(Tag::List(children)) = start_tag.get("Children") {
            for child in children {
                if let Some(Tag::IntArray(arr)) = child.get("BB") {
                    if arr.len() == 6 {
                        let bb = [arr[0], arr[1], arr[2], arr[3], arr[4], arr[5]];
                        for i in 0..3 {
                            union[i] = union[i].min(bb[i]);
                            union[i + 3] = union[i + 3].max(bb[i + 3]);
                        }
                        any_piece = true;
                        if matches!(
                            kind,
                            StructureOverrideKind::Fortress
                                | StructureOverrideKind::SwampHut
                                | StructureOverrideKind::TrialChambers
                        ) {
                            out.push(StructureBox { kind, bb, is_piece: true });
                        }
                    }
                }
            }
        }
        if any_piece {
            out.push(StructureBox { kind, bb: union, is_piece: false });
        }
    }
}
