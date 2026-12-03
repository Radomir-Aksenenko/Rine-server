//! Deep per-species vanilla 26.3 mob behavior state machines.
//!
//! Encapsulates species-specific AI, state machines, timers, genetics, and synched metadata
//! behind a narrow zero-allocation [`MobBehavior`] interface so `ai/mod.rs` stays clean and
//! regular mobs incur zero per-tick allocations.

pub mod aquatic;
mod boss_live;
pub mod bosses;
pub mod brain;
pub mod hostile;
pub mod mounts;
pub mod nbt;
pub mod nether_end;
pub mod passive;
pub mod tameable;

use super::control::{LookControl, MoveControl, PathNavigation};
use super::path_type::BlockLookup;
use super::sense::{MobTarget, PlayerIndex};
use crate::out;
use uuid::Uuid;

/// Lightweight read-only snapshot of a neighboring mob returned by [`MobQuery`].
#[derive(Copy, Clone, Debug)]
pub struct MobProbe {
    pub eid: i32,
    pub ty: u16,
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub role_mask: u64,
}

/// Zero-cost dependency-inversion trait for spatial mob queries inside [`MobBehavior`],
/// keeping `behaviors` decoupled from `entity::Kind` / `spatial::MobSpatialGrid`.
pub trait MobQuery {
    fn nearest_matching(
        &self,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(MobProbe, f64)>;

    fn nearest_matching_all(
        &self,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(MobProbe, f64)>;

    fn by_eid(&self, eid: i32) -> Option<MobProbe>;
}

/// Vanilla 26.3 `net.minecraft.world.entity.Pose` ordinals.
pub const POSE_STANDING: u8 = 0;
pub const POSE_FALL_FLYING: u8 = 1;
pub const POSE_SLEEPING: u8 = 2;
pub const POSE_SWIMMING: u8 = 3;
pub const POSE_SPIN_ATTACK: u8 = 4;
pub const POSE_CROUCHING: u8 = 5;
pub const POSE_LONG_JUMPING: u8 = 6;
pub const POSE_DYING: u8 = 7;
pub const POSE_CROAKING: u8 = 8;
pub const POSE_USING_TONGUE: u8 = 9;
pub const POSE_SITTING: u8 = 10;
pub const POSE_ROARING: u8 = 11;
pub const POSE_SNIFFING: u8 = 12;
pub const POSE_EMERGING: u8 = 13;
pub const POSE_DIGGING: u8 = 14;
pub const POSE_SLIDING: u8 = 15;
pub const POSE_SHOOTING: u8 = 16;
pub const POSE_INHALING: u8 = 17;

/// Per-tick immutable/mutable snapshot passed into [`MobBehavior::tick`].
pub struct BehaviorTickCtx<'a, L: BlockLookup, M: MobQuery> {
    pub lookup: &'a mut L,
    pub eid: i32,
    pub ty: u16,
    pub mob_name: &'static str,
    pub pos: &'a mut [f64; 3],
    pub vel: &'a mut [f64; 3],
    pub rot: &'a mut [f32; 2],
    pub y_head_rot: &'a mut f32,
    pub y_body_rot: &'a mut f32,
    pub on_ground: &'a mut bool,
    pub in_water: bool,
    pub in_lava: bool,
    pub is_baby: bool,
    pub no_ai: bool,
    pub persistence_required: bool,
    pub in_rain_or_snow: bool,
    pub has_rider: bool,
    pub player_standing_on_top: bool,
    pub health: &'a mut f32,
    pub max_health: f32,
    pub air_supply: &'a mut i16,
    pub variant: i32,
    pub sheared: bool,
    pub tamed: bool,
    pub sitting: bool,
    pub in_love: &'a mut i32,
    pub age_locked: bool,
    pub fire_ticks: i16,
    pub hurt_time: i32,
    pub last_hurt_by: Option<MobTarget>,
    pub target: &'a mut Option<MobTarget>,
    pub rng: &'a mut u64,
    pub nav: &'a mut PathNavigation,
    pub move_ctrl: &'a mut MoveControl,
    pub look_ctrl: &'a mut LookControl,
    pub players: &'a PlayerIndex,
    pub mobs: &'a M,
    pub tick: u64,
    pub day_time: i64,
    pub difficulty: u8,
    pub mob_griefing: bool,
    pub in_nether: bool,
    pub height: f64,
    pub width: f64,
}

/// Zero-allocation deterministic side effects emitted by [`MobBehavior::tick`].
#[derive(Default, Clone, Debug)]
pub struct BehaviorTickOut {
    pub skip_goals: bool,
    pub skip_physics: bool,
    pub sound: Option<(&'static str, i32, f32, f32)>,
    pub entity_event: Option<i8>,
    pub level_event: Option<(i32, [i32; 3], i32)>,
    pub set_block: Option<([i32; 3], u16)>,
    pub drop_item: Option<(&'static str, u8)>,
    pub attack_player: Option<(usize, f32)>,
    pub attack_mob: Option<(i32, f32, f32)>,
    pub grant_player_effect: Option<(usize, u8, i32, u8)>,
    pub grant_self_effect: Option<(u8, i32, u8)>,
    pub hurt_self: Option<(f32, &'static str)>,
    pub speed_mult: Option<f32>,
    pub convert_to: Option<(&'static str, &'static str)>,
    pub discard: bool,
    pub enter_hive: Option<[i32; 3]>,
    pub alert_others: Option<(u64, MobTarget)>,
    pub barter_complete: bool,
    pub explode_power: Option<f32>,
    pub dragon_breath_cloud: Option<[f64; 3]>,
    pub warden_darkness: bool,
    pub warden_sonic_boom: Option<Uuid>,
}

/// Input context for [`MobBehavior::on_hurt`].
pub struct HurtBehaviorCtx<'a> {
    pub damage: f32,
    pub cause: &'static str,
    pub health: f32,
    pub max_health: f32,
    pub in_water: bool,
    pub in_liquid: bool,
    pub has_living_attacker: bool,
    pub is_environmental_panic: bool,
    pub attacker_uuid: Option<Uuid>,
    pub rng: &'a mut u64,
}

/// Result returned by [`MobBehavior::on_hurt`].
#[derive(Clone, Copy, Debug)]
pub struct HurtBehaviorOut {
    pub cancel: bool,
    pub damage_sub: f32,
    pub damage_mult: f32,
    pub sound: Option<&'static str>,
    pub grant_self_effect: Option<(u8, i32, u8)>,
    pub wake_silverfish: bool,
}

impl Default for HurtBehaviorOut {
    fn default() -> Self {
        Self {
            cancel: false,
            damage_sub: 0.0,
            damage_mult: 1.0,
            sound: None,
            grant_self_effect: None,
            wake_silverfish: false,
        }
    }
}

#[derive(Clone, Debug)]
enum BehaviorState {
    // Wave 1: Passive, Ambient & Aquatic
    Allay(passive::AllayBehavior),
    Armadillo(passive::ArmadilloBehavior),
    Bat(passive::BatBehavior),
    Bee(passive::BeeBehavior),
    Chicken(passive::ChickenBehavior),
    Mooshroom(passive::MooshroomBehavior),
    Pig(passive::PigBehavior),
    Rabbit(passive::RabbitBehavior),
    Sniffer(passive::SnifferBehavior),
    Turtle(passive::TurtleBehavior),
    Axolotl(aquatic::AxolotlBehavior),
    Dolphin(aquatic::DolphinBehavior),
    Frog(aquatic::FrogBehavior),
    Pufferfish(aquatic::PufferfishBehavior),
    SchoolingFish(aquatic::SchoolingFishBehavior),
    Tadpole(aquatic::TadpoleBehavior),
    // Wave 2: Neutral, Tameable, Rideable, Trader & Golems
    Camel(mounts::CamelBehavior),
    Cat(tameable::CatBehavior),
    Ocelot(tameable::OcelotBehavior),
    Equine(mounts::EquineBehavior),
    Llama(mounts::LlamaBehavior),
    Fox(tameable::FoxBehavior),
    Goat(tameable::GoatBehavior),
    Panda(tameable::PandaBehavior),
    Parrot(tameable::ParrotBehavior),
    PolarBear(tameable::PolarBearBehavior),
    Strider(mounts::StriderBehavior),
    Wolf(tameable::WolfBehavior),
    WanderingTrader(tameable::WanderingTraderBehavior),
    IronGolem(tameable::IronGolemBehavior),
    SnowGolem(tameable::SnowGolemBehavior),
    // Wave 3: Overworld Hostile & Illagers
    Zombie(hostile::ZombieBehavior),
    Skeleton(hostile::SkeletonBehavior),
    Witch(hostile::WitchBehavior),
    Silverfish(hostile::SilverfishBehavior),
    Phantom(hostile::PhantomBehavior),
    Pillager(hostile::PillagerBehavior),
    Vindicator(hostile::VindicatorBehavior),
    Spellcaster(hostile::SpellcasterBehavior),
    Ravager(hostile::RavagerBehavior),
    Vex(hostile::VexBehavior),
    // Wave 4: Nether, End & Aquatic Guardians
    Blaze(nether_end::BlazeBehavior),
    Ghast(nether_end::GhastBehavior),
    Piglin(nether_end::PiglinBehavior),
    Hoglin(nether_end::HoglinBehavior),
    ZombifiedPiglin(nether_end::ZombifiedPiglinBehavior),
    Enderman(nether_end::EndermanBehavior),
    Endermite(nether_end::EndermiteBehavior),
    Guardian(nether_end::GuardianBehavior),
    // Wave 5: Live 26.3 & Boss State Machines
    CopperGolem(bosses::CopperGolemState),
    SulfurCube(bosses::SulfurCubeState),
    HappyGhast { state: bosses::HappyGhastState, harness_color: Option<u8> },
    Nautilus { state: bosses::NautilusState, saddled: bool },
    Creaking(bosses::CreakingState),
    Warden(bosses::WardenState),
    Breeze(bosses::BreezeState),
    Shulker(bosses::ShulkerState),
    ZombieVillager(bosses::ZombieVillagerCureState),
    EnderDragon(bosses::EnderDragonState),
}

/// Boxed optional species-specific state attached to `MobState` (8 bytes when absent).
#[derive(Clone, Debug, Default)]
pub struct MobBehavior {
    inner: Option<Box<BehaviorState>>,
}

impl MobBehavior {
    /// Creates the species-specific behavior state for entity type `ty`.
    pub fn for_mob(ty: u16, rng: &mut u64) -> Self {
        let name = rine_data::get()
            .entities
            .list
            .get(ty as usize)
            .map_or("", |e| e.name.as_str());
        Self::for_name(name, rng)
    }

    /// Creates the species-specific behavior state directly by vanilla entity short name.
    pub fn for_name(name: &str, rng: &mut u64) -> Self {
        let state = match name {
            "allay" => BehaviorState::Allay(passive::AllayBehavior::new()),
            "armadillo" => BehaviorState::Armadillo(passive::ArmadilloBehavior::new(rng)),
            "bat" => BehaviorState::Bat(passive::BatBehavior::new()),
            "bee" => BehaviorState::Bee(passive::BeeBehavior::new(rng)),
            "chicken" => BehaviorState::Chicken(passive::ChickenBehavior::new()),
            "mooshroom" => BehaviorState::Mooshroom(passive::MooshroomBehavior::new()),
            "pig" => BehaviorState::Pig(passive::PigBehavior::new()),
            "rabbit" => BehaviorState::Rabbit(passive::RabbitBehavior::new()),
            "sniffer" => BehaviorState::Sniffer(passive::SnifferBehavior::new(rng)),
            "turtle" => BehaviorState::Turtle(passive::TurtleBehavior::new()),
            "axolotl" => BehaviorState::Axolotl(aquatic::AxolotlBehavior::new()),
            "dolphin" => BehaviorState::Dolphin(aquatic::DolphinBehavior::new()),
            "frog" => BehaviorState::Frog(aquatic::FrogBehavior::new(rng)),
            "pufferfish" => BehaviorState::Pufferfish(aquatic::PufferfishBehavior::new()),
            "cod" | "salmon" | "tropical_fish" => BehaviorState::SchoolingFish(aquatic::SchoolingFishBehavior::new()),
            "tadpole" => BehaviorState::Tadpole(aquatic::TadpoleBehavior::new()),
            "camel" => BehaviorState::Camel(mounts::CamelBehavior::new(false, rng)),
            "camel_husk" => BehaviorState::Camel(mounts::CamelBehavior::new(true, rng)),
            "cat" => BehaviorState::Cat(tameable::CatBehavior::new()),
            "ocelot" => BehaviorState::Ocelot(tameable::OcelotBehavior::new()),
            "horse" => BehaviorState::Equine(mounts::EquineBehavior::new(mounts::EquineKind::Horse, rng)),
            "donkey" => BehaviorState::Equine(mounts::EquineBehavior::new(mounts::EquineKind::Donkey, rng)),
            "mule" => BehaviorState::Equine(mounts::EquineBehavior::new(mounts::EquineKind::Mule, rng)),
            "skeleton_horse" => BehaviorState::Equine(mounts::EquineBehavior::new(mounts::EquineKind::SkeletonHorse, rng)),
            "zombie_horse" => BehaviorState::Equine(mounts::EquineBehavior::new(mounts::EquineKind::ZombieHorse, rng)),
            "llama" => BehaviorState::Llama(mounts::LlamaBehavior::new(false, rng)),
            "trader_llama" => BehaviorState::Llama(mounts::LlamaBehavior::new(true, rng)),
            "fox" => BehaviorState::Fox(tameable::FoxBehavior::new()),
            "goat" => BehaviorState::Goat(tameable::GoatBehavior::new(rng)),
            "panda" => BehaviorState::Panda(tameable::PandaBehavior::new(rng)),
            "parrot" => BehaviorState::Parrot(tameable::ParrotBehavior::new()),
            "polar_bear" => BehaviorState::PolarBear(tameable::PolarBearBehavior::new()),
            "strider" => BehaviorState::Strider(mounts::StriderBehavior::new()),
            "wolf" => BehaviorState::Wolf(tameable::WolfBehavior::new()),
            "wandering_trader" => BehaviorState::WanderingTrader(tameable::WanderingTraderBehavior::new()),
            "iron_golem" => BehaviorState::IronGolem(tameable::IronGolemBehavior::new()),
            "snow_golem" => BehaviorState::SnowGolem(tameable::SnowGolemBehavior::new()),
            "zombie" => BehaviorState::Zombie(hostile::ZombieBehavior::new(hostile::ZombieKind::Zombie, rng)),
            "husk" => BehaviorState::Zombie(hostile::ZombieBehavior::new(hostile::ZombieKind::Husk, rng)),
            "drowned" => BehaviorState::Zombie(hostile::ZombieBehavior::new(hostile::ZombieKind::Drowned, rng)),
            "skeleton" => BehaviorState::Skeleton(hostile::SkeletonBehavior::new(hostile::SkeletonKind::Skeleton)),
            "stray" => BehaviorState::Skeleton(hostile::SkeletonBehavior::new(hostile::SkeletonKind::Stray)),
            "bogged" => BehaviorState::Skeleton(hostile::SkeletonBehavior::new(hostile::SkeletonKind::Bogged)),
            "parched" => BehaviorState::Skeleton(hostile::SkeletonBehavior::new(hostile::SkeletonKind::Parched)),
            "witch" => BehaviorState::Witch(hostile::WitchBehavior::new()),
            "silverfish" => BehaviorState::Silverfish(hostile::SilverfishBehavior::new()),
            "phantom" => BehaviorState::Phantom(hostile::PhantomBehavior::new(rng)),
            "pillager" => BehaviorState::Pillager(hostile::PillagerBehavior::new()),
            "vindicator" => BehaviorState::Vindicator(hostile::VindicatorBehavior::new()),
            "evoker" => BehaviorState::Spellcaster(hostile::SpellcasterBehavior::new(false)),
            "illusioner" => BehaviorState::Spellcaster(hostile::SpellcasterBehavior::new(true)),
            "ravager" => BehaviorState::Ravager(hostile::RavagerBehavior::new()),
            "vex" => BehaviorState::Vex(hostile::VexBehavior::new()),
            "blaze" => BehaviorState::Blaze(nether_end::BlazeBehavior::new()),
            "ghast" => BehaviorState::Ghast(nether_end::GhastBehavior::new()),
            "piglin" => BehaviorState::Piglin(nether_end::PiglinBehavior::new(false, rng)),
            "piglin_brute" => BehaviorState::Piglin(nether_end::PiglinBehavior::new(true, rng)),
            "hoglin" => BehaviorState::Hoglin(nether_end::HoglinBehavior::new(false)),
            "zoglin" => BehaviorState::Hoglin(nether_end::HoglinBehavior::new(true)),
            "zombified_piglin" => BehaviorState::ZombifiedPiglin(nether_end::ZombifiedPiglinBehavior::new()),
            "enderman" => BehaviorState::Enderman(nether_end::EndermanBehavior::new()),
            "endermite" => BehaviorState::Endermite(nether_end::EndermiteBehavior::new()),
            "guardian" => BehaviorState::Guardian(nether_end::GuardianBehavior::new(false)),
            "elder_guardian" => BehaviorState::Guardian(nether_end::GuardianBehavior::new(true)),
            "copper_golem" => BehaviorState::CopperGolem(bosses::CopperGolemState::default()),
            "sulfur_cube" => BehaviorState::SulfurCube(bosses::SulfurCubeState::default()),
            "happy_ghast" => BehaviorState::HappyGhast { state: bosses::HappyGhastState::default(), harness_color: None },
            "nautilus" => BehaviorState::Nautilus { state: bosses::NautilusState::default(), saddled: false },
            "zombie_nautilus" => BehaviorState::Nautilus { state: bosses::NautilusState { is_zombie: true, ..Default::default() }, saddled: false },
            "creaking" => BehaviorState::Creaking(bosses::CreakingState::default()),
            "warden" => BehaviorState::Warden(bosses::WardenState::default()),
            "breeze" => BehaviorState::Breeze(bosses::BreezeState::default()),
            "shulker" => BehaviorState::Shulker(bosses::ShulkerState::default()),
            "zombie_villager" => BehaviorState::ZombieVillager(bosses::ZombieVillagerCureState::default()),
            "ender_dragon" => BehaviorState::EnderDragon(bosses::EnderDragonState::default()),
            _ => return Self { inner: None },
        };
        Self { inner: Some(Box::new(state)) }
    }

    #[inline]
    pub fn is_present(&self) -> bool {
        self.inner.is_some()
    }

    /// Runs one tick of the species-specific behavior state machine.
    pub fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let Some(state) = self.inner.as_deref_mut() else {
            return BehaviorTickOut::default();
        };
        match state {
            BehaviorState::Allay(b) => b.tick(ctx),
            BehaviorState::Armadillo(b) => b.tick(ctx),
            BehaviorState::Bat(b) => b.tick(ctx),
            BehaviorState::Bee(b) => b.tick(ctx),
            BehaviorState::Chicken(_)
            | BehaviorState::Mooshroom(_)
            | BehaviorState::SchoolingFish(_)
            | BehaviorState::Ocelot(_) => BehaviorTickOut::default(),
            BehaviorState::Pig(b) => b.tick(),
            BehaviorState::Rabbit(b) => b.tick(ctx),
            BehaviorState::Sniffer(b) => b.tick(ctx),
            BehaviorState::Turtle(b) => b.tick(ctx),
            BehaviorState::Axolotl(b) => b.tick(ctx),
            BehaviorState::Dolphin(b) => b.tick(ctx),
            BehaviorState::Frog(b) => b.tick(ctx),
            BehaviorState::Pufferfish(b) => b.tick(ctx),
            BehaviorState::Tadpole(b) => b.tick(ctx),
            BehaviorState::Camel(b) => b.tick(ctx),
            BehaviorState::Cat(b) => b.tick(ctx),
            BehaviorState::Equine(b) => b.tick(ctx),
            BehaviorState::Llama(b) => b.tick(ctx),
            BehaviorState::Fox(b) => b.tick(ctx),
            BehaviorState::Goat(b) => b.tick(ctx),
            BehaviorState::Panda(b) => b.tick(ctx),
            BehaviorState::Parrot(b) => b.tick(ctx),
            BehaviorState::PolarBear(b) => b.tick(ctx),
            BehaviorState::Strider(b) => b.tick(ctx),
            BehaviorState::Wolf(b) => b.tick(ctx),
            BehaviorState::WanderingTrader(b) => b.tick(ctx),
            BehaviorState::IronGolem(b) => b.tick(ctx),
            BehaviorState::SnowGolem(b) => b.tick(ctx),
            BehaviorState::Zombie(b) => b.tick(ctx),
            BehaviorState::Skeleton(b) => b.tick(ctx),
            BehaviorState::Witch(b) => b.tick(ctx),
            BehaviorState::Silverfish(b) => b.tick(ctx),
            BehaviorState::Phantom(b) => b.tick(ctx),
            BehaviorState::Pillager(b) => b.tick(ctx),
            BehaviorState::Vindicator(b) => b.tick(ctx),
            BehaviorState::Spellcaster(b) => b.tick(ctx),
            BehaviorState::Ravager(b) => b.tick(ctx),
            BehaviorState::Vex(b) => b.tick(ctx),
            BehaviorState::Blaze(b) => b.tick(ctx),
            BehaviorState::Ghast(b) => b.tick(ctx),
            BehaviorState::Piglin(b) => b.tick(ctx),
            BehaviorState::Hoglin(b) => b.tick(ctx),
            BehaviorState::ZombifiedPiglin(b) => b.tick(ctx),
            BehaviorState::Enderman(b) => b.tick(ctx),
            BehaviorState::Endermite(b) => b.tick(ctx),
            BehaviorState::Guardian(b) => b.tick(ctx),
            BehaviorState::CopperGolem(b) => boss_live::tick_copper_golem(b, ctx),
            BehaviorState::SulfurCube(b) => boss_live::tick_sulfur_cube(b, ctx),
            BehaviorState::HappyGhast { state, .. } => boss_live::tick_happy_ghast(state, ctx),
            BehaviorState::Nautilus { state, .. } => boss_live::tick_nautilus(state, ctx),
            BehaviorState::Creaking(b) => boss_live::tick_creaking(b, ctx),
            BehaviorState::Warden(b) => boss_live::tick_warden(b, ctx),
            BehaviorState::Breeze(_) => BehaviorTickOut::default(),
            BehaviorState::Shulker(b) => boss_live::tick_shulker(b, ctx),
            BehaviorState::ZombieVillager(b) => boss_live::tick_zombie_villager(b, ctx),
            BehaviorState::EnderDragon(b) => boss_live::tick_ender_dragon(b, ctx),
        }
    }

    /// Handles species-specific reactions when the mob takes damage (`hurt_mob_with_breach`).
    pub fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        let Some(state) = self.inner.as_deref_mut() else {
            return HurtBehaviorOut::default();
        };
        match state {
            BehaviorState::Allay(b) => b.on_hurt(ctx),
            BehaviorState::Armadillo(b) => b.on_hurt(ctx),
            BehaviorState::Bat(b) => b.on_hurt(),
            BehaviorState::Bee(b) => b.on_hurt(ctx.rng),
            BehaviorState::Axolotl(b) => b.on_hurt(ctx),
            BehaviorState::Camel(b) => b.on_hurt(),
            BehaviorState::Equine(b) => b.on_hurt(ctx),
            BehaviorState::Fox(b) => b.on_hurt(),
            BehaviorState::Panda(b) => b.on_hurt(),
            BehaviorState::PolarBear(b) => b.on_hurt(ctx),
            BehaviorState::Wolf(b) => b.on_hurt(ctx),
            BehaviorState::IronGolem(b) => b.on_hurt(ctx),
            BehaviorState::Zombie(b) => b.on_hurt(ctx),
            BehaviorState::Silverfish(b) => b.on_hurt(ctx),
            BehaviorState::Phantom(b) => b.on_hurt(),
            BehaviorState::ZombifiedPiglin(b) => b.on_hurt(ctx),
            BehaviorState::Enderman(b) => b.on_hurt(ctx),
            BehaviorState::SulfurCube(b) => boss_live::on_hurt_sulfur_cube(b, ctx),
            BehaviorState::Warden(b) => boss_live::on_hurt_warden(b, ctx),
            BehaviorState::Breeze(b) => boss_live::on_hurt_breeze(b, ctx),
            _ => HurtBehaviorOut::default(),
        }
    }

    /// Compact O(1) hash of behavior-owned synched metadata fields for zero-alloc change detection.
    #[inline]
    pub fn meta_hash(&self) -> u64 {
        let Some(state) = self.inner.as_deref() else {
            return 0;
        };
        match state {
            BehaviorState::Allay(b) => b.meta_hash(),
            BehaviorState::Armadillo(b) => u64::from(b.state()),
            BehaviorState::Bat(b) => b.meta_hash(),
            BehaviorState::Bee(b) => u64::from(b.has_nectar()),
            BehaviorState::Pig(b) => b.meta_hash(),
            BehaviorState::Sniffer(b) => b.meta_hash(),
            BehaviorState::Turtle(b) => b.meta_hash(),
            BehaviorState::Axolotl(b) => b.meta_hash(),
            BehaviorState::Dolphin(b) => b.meta_hash(),
            BehaviorState::Frog(b) => b.meta_hash(),
            BehaviorState::Pufferfish(b) => b.meta_hash(),
            BehaviorState::SchoolingFish(b) => b.meta_hash(),
            BehaviorState::Tadpole(b) => b.meta_hash(),
            BehaviorState::Camel(b) => b.meta_hash(),
            BehaviorState::Cat(b) => b.meta_hash(),
            BehaviorState::Ocelot(b) => b.meta_hash(),
            BehaviorState::Equine(b) => b.meta_hash(),
            BehaviorState::Llama(b) => b.meta_hash(),
            BehaviorState::Fox(b) => b.meta_hash(),
            BehaviorState::Goat(b) => b.meta_hash(),
            BehaviorState::Panda(b) => b.meta_hash(),
            BehaviorState::PolarBear(b) => b.meta_hash(),
            BehaviorState::Strider(b) => b.meta_hash(),
            BehaviorState::Wolf(b) => b.meta_hash(),
            BehaviorState::IronGolem(b) => b.meta_hash(),
            BehaviorState::Skeleton(b) => b.meta_hash(),
            BehaviorState::Witch(b) => b.meta_hash(),
            BehaviorState::Phantom(b) => b.meta_hash(),
            BehaviorState::Pillager(b) => b.meta_hash(),
            BehaviorState::Spellcaster(b) => b.meta_hash(),
            BehaviorState::Vex(b) => b.meta_hash(),
            BehaviorState::Blaze(b) => b.meta_hash(),
            BehaviorState::Ghast(b) => b.meta_hash(),
            BehaviorState::Piglin(b) => b.meta_hash(),
            BehaviorState::Hoglin(b) => b.meta_hash(),
            BehaviorState::Enderman(b) => b.meta_hash(),
            BehaviorState::CopperGolem(b) => boss_live::meta_hash_copper_golem(b),
            BehaviorState::SulfurCube(b) => boss_live::meta_hash_sulfur_cube(b),
            BehaviorState::Creaking(b) => boss_live::meta_hash_creaking(b),
            BehaviorState::Shulker(b) => boss_live::meta_hash_shulker(b),
            BehaviorState::ZombieVillager(b) => u64::from(b.converting),
            BehaviorState::EnderDragon(b) => (b.phase() as i32) as u64,
            _ => 0,
        }
    }

    /// Writes behavior-owned vanilla 26.3 synched metadata entries (without duplicating indices
    /// already written by `MobState::write_variant_metadata`).
    pub fn write_metadata(&self, b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let Some(state) = self.inner.as_deref() else {
            return (b, false);
        };
        match state {
            BehaviorState::Allay(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Bat(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Pig(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Sniffer(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Turtle(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Axolotl(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Dolphin(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Frog(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Pufferfish(s) => s.write_metadata(b, only_non_default),
            BehaviorState::SchoolingFish(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Tadpole(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Camel(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Cat(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Ocelot(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Equine(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Llama(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Fox(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Goat(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Panda(s) => s.write_metadata(b, only_non_default),
            BehaviorState::PolarBear(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Strider(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Wolf(s) => s.write_metadata(b, only_non_default),
            BehaviorState::IronGolem(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Skeleton(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Witch(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Phantom(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Pillager(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Spellcaster(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Vex(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Blaze(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Ghast(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Piglin(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Hoglin(s) => s.write_metadata(b, only_non_default),
            BehaviorState::Enderman(s) => s.write_metadata(b, only_non_default),
            BehaviorState::CopperGolem(s) => boss_live::write_meta_copper_golem(s, b, only_non_default),
            BehaviorState::SulfurCube(s) => boss_live::write_meta_sulfur_cube(s, b, only_non_default),
            BehaviorState::Creaking(s) => boss_live::write_meta_creaking(s, b, only_non_default),
            BehaviorState::Shulker(s) => boss_live::write_meta_shulker(s, b, only_non_default),
            BehaviorState::ZombieVillager(s) => boss_live::write_meta_zombie_villager(s, b, only_non_default),
            BehaviorState::EnderDragon(s) => boss_live::write_meta_ender_dragon(s, b, only_non_default),
            _ => (b, false),
        }
    }

    // ---- Narrow domain query/command methods ----

    #[inline]
    pub fn armadillo_state(&self) -> Option<u8> {
        match self.inner.as_deref() {
            Some(BehaviorState::Armadillo(b)) => Some(b.state()),
            _ => None,
        }
    }

    #[inline]
    pub fn pufferfish_state(&self) -> Option<u8> {
        match self.inner.as_deref() {
            Some(BehaviorState::Pufferfish(b)) => Some(b.puff_state()),
            _ => None,
        }
    }

    #[inline]
    pub fn bee_has_nectar(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Bee(b)) if b.has_nectar())
    }

    #[inline]
    pub fn is_bat_resting(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Bat(b)) if b.is_resting())
    }

    #[inline]
    pub fn is_chicken_jockey(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Chicken(b)) if b.is_jockey())
    }

    pub fn set_chicken_jockey(&mut self, v: bool) {
        if let Some(BehaviorState::Chicken(b)) = self.inner.as_deref_mut() {
            b.set_jockey(v);
        }
    }

    #[inline]
    pub fn is_playing_dead(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Axolotl(b)) if b.is_playing_dead())
    }

    #[inline]
    pub fn is_from_bucket(&self) -> bool {
        match self.inner.as_deref() {
            Some(BehaviorState::Axolotl(b)) => b.from_bucket(),
            _ => false,
        }
    }

    pub fn set_from_bucket(&mut self, v: bool) {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Axolotl(b)) => b.set_from_bucket(v),
            Some(BehaviorState::Pufferfish(b)) => b.set_from_bucket(v),
            Some(BehaviorState::SchoolingFish(b)) => b.set_from_bucket(v),
            _ => {}
        }
    }

    pub fn set_turtle_has_egg(&mut self, v: bool) {
        if let Some(BehaviorState::Turtle(b)) = self.inner.as_deref_mut() {
            b.set_has_egg(v);
        }
    }

    pub fn turtle_has_egg(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Turtle(b)) if b.has_egg())
    }

    pub fn set_turtle_home_pos(&mut self, pos: [i32; 3]) {
        if let Some(BehaviorState::Turtle(b)) = self.inner.as_deref_mut() {
            b.set_home_pos(pos);
        }
    }

    pub fn set_frog_pregnant(&mut self, v: bool) {
        if let Some(BehaviorState::Frog(b)) = self.inner.as_deref_mut() {
            b.set_pregnant(v);
        }
    }

    pub fn frog_is_pregnant(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Frog(b)) if b.is_pregnant())
    }

    pub fn frog_pose(&self) -> Option<u8> {
        match self.inner.as_deref() {
            Some(BehaviorState::Frog(b)) => Some(b.pose()),
            _ => None,
        }
    }

    pub fn sniffer_state(&self) -> Option<u8> {
        match self.inner.as_deref() {
            Some(BehaviorState::Sniffer(b)) => Some(b.state()),
            _ => None,
        }
    }

    pub fn feed_tadpole(&mut self) -> bool {
        if let Some(BehaviorState::Tadpole(b)) = self.inner.as_deref_mut() { b.feed_slime_ball() } else { false }
    }

    pub fn tadpole_age(&self) -> Option<i32> {
        match self.inner.as_deref() {
            Some(BehaviorState::Tadpole(b)) => Some(b.age()),
            _ => None,
        }
    }

    pub fn set_tadpole_age_locked(&mut self, v: bool) {
        if let Some(BehaviorState::Tadpole(b)) = self.inner.as_deref_mut() {
            b.set_age_locked(v);
        }
    }

    pub fn feed_mooshroom_flower(&mut self, item_short: &str) -> bool {
        if let Some(BehaviorState::Mooshroom(b)) = self.inner.as_deref_mut() { b.feed_flower(item_short) } else { false }
    }

    pub fn take_mooshroom_stew_effect(&mut self) -> Option<(u8, i32)> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Mooshroom(b)) => b.take_stew_effect(),
            _ => None,
        }
    }

    pub fn feed_dolphin_fish(&mut self, treasure_pos: Option<[i32; 3]>) {
        if let Some(BehaviorState::Dolphin(b)) = self.inner.as_deref_mut() {
            b.feed_fish(treasure_pos);
        }
    }

    pub fn pig_boost(&mut self, rng: &mut u64) -> bool {
        if let Some(BehaviorState::Pig(b)) = self.inner.as_deref_mut() { b.boost(rng) } else { false }
    }

    pub fn pig_set_saddled(&mut self, v: bool) {
        if let Some(BehaviorState::Pig(b)) = self.inner.as_deref_mut() {
            b.set_saddled(v);
        }
    }

    pub fn pig_is_saddled(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Pig(b)) if b.is_saddled())
    }

    pub fn allay_set_jukebox(&mut self, pos: [i32; 3], playing: bool) {
        if let Some(BehaviorState::Allay(b)) = self.inner.as_deref_mut() {
            b.set_jukebox(pos, playing);
        }
    }

    pub fn allay_set_noteblock(&mut self, pos: [i32; 3]) {
        if let Some(BehaviorState::Allay(b)) = self.inner.as_deref_mut() {
            b.set_liked_noteblock(pos);
        }
    }

    pub fn allay_give_item(&mut self, item_id: u32, player_uuid: Uuid) -> bool {
        if let Some(BehaviorState::Allay(b)) = self.inner.as_deref_mut() { b.give_item(item_id, player_uuid) } else { false }
    }

    pub fn allay_take_item(&mut self) -> Option<(u32, u32, u8)> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Allay(b)) => Some(b.take_item()),
            _ => None,
        }
    }

    pub fn allay_try_duplicate(&mut self) -> bool {
        if let Some(BehaviorState::Allay(b)) = self.inner.as_deref_mut() { b.try_duplicate() } else { false }
    }

    pub fn allay_is_dancing(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Allay(b)) if b.is_dancing())
    }

    pub fn rabbit_wants_more_food(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Rabbit(b)) if b.wants_more_food())
    }

    pub fn rabbit_on_ate_carrot(&mut self) {
        if let Some(BehaviorState::Rabbit(b)) = self.inner.as_deref_mut() {
            b.on_ate_carrot();
        }
    }

    // ---- Wave 2 narrow domain query/command methods ----

    #[inline]
    pub fn camel_is_sitting(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Camel(b)) if b.is_sitting())
    }

    pub fn camel_sit_down(&mut self, tick: u64) -> Option<&'static str> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Camel(b)) => Some(b.sit_down(tick)),
            _ => None,
        }
    }

    pub fn camel_stand_up(&mut self, tick: u64) -> Option<&'static str> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Camel(b)) => Some(b.stand_up(tick)),
            _ => None,
        }
    }

    pub fn camel_trigger_dash(
        &mut self,
        power: f32,
        yaw_deg: f32,
        move_speed: f64,
        on_ground: bool,
        vel: &mut [f64; 3],
    ) -> Option<&'static str> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Camel(b)) => b.trigger_dash(power, yaw_deg, move_speed, on_ground, vel),
            _ => None,
        }
    }

    #[inline]
    pub fn cat_is_lying(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Cat(b)) if b.is_lying())
    }

    #[inline]
    pub fn ocelot_is_trusting(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Ocelot(b)) if b.is_trusting())
    }

    pub fn ocelot_try_trust(&mut self, rng: &mut u64) -> Option<(bool, i8)> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Ocelot(b)) => Some(b.try_trust(rng)),
            _ => None,
        }
    }

    pub fn equine_try_tame_ride(&mut self, rng: &mut u64) -> Option<bool> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Equine(b)) => Some(b.try_tame_ride(rng)),
            Some(BehaviorState::Llama(b)) => Some(b.try_tame_ride(rng)),
            _ => None,
        }
    }

    pub fn equine_modify_temper(&mut self, delta: i32) -> Option<i32> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Equine(b)) => Some(b.modify_temper(delta)),
            _ => None,
        }
    }

    pub fn equine_set_chest(&mut self, v: bool) {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Equine(b)) => b.set_chest(v),
            Some(BehaviorState::Llama(b)) => b.set_chest(v),
            _ => {}
        }
    }

    pub fn equine_attributes(&self) -> Option<(f32, f64, f64)> {
        match self.inner.as_deref() {
            Some(BehaviorState::Equine(b)) => Some(b.attributes()),
            _ => None,
        }
    }

    pub fn llama_strength(&self) -> Option<u8> {
        match self.inner.as_deref() {
            Some(BehaviorState::Llama(b)) => Some(b.strength()),
            _ => None,
        }
    }

    pub fn llama_inventory_slots(&self) -> usize {
        match self.inner.as_deref() {
            Some(BehaviorState::Llama(b)) => b.inventory_slots(),
            Some(BehaviorState::Equine(b)) if b.has_chest() => 15,
            _ => 0,
        }
    }

    pub fn llama_set_carpet(&mut self, color: Option<u8>) {
        if let Some(BehaviorState::Llama(b)) = self.inner.as_deref_mut() {
            b.set_carpet(color);
        }
    }

    pub fn fox_add_trusted(&mut self, uuid: Uuid) {
        if let Some(BehaviorState::Fox(b)) = self.inner.as_deref_mut() {
            b.add_trusted(uuid);
        }
    }

    pub fn fox_trusts(&self, uuid: Uuid) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Fox(b)) if b.trusts(uuid))
    }

    pub fn fox_is_sleeping(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Fox(b)) if b.is_sleeping())
    }

    pub fn goat_is_screaming(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Goat(b)) if b.is_screaming())
    }

    pub fn goat_horns(&self) -> Option<(bool, bool)> {
        match self.inner.as_deref() {
            Some(BehaviorState::Goat(b)) => Some(b.horns()),
            _ => None,
        }
    }

    pub fn panda_genes(&self) -> Option<(u8, u8)> {
        match self.inner.as_deref() {
            Some(BehaviorState::Panda(b)) => Some(b.genes()),
            _ => None,
        }
    }

    pub fn panda_set_genes(&mut self, main: u8, hidden: u8) {
        if let Some(BehaviorState::Panda(b)) = self.inner.as_deref_mut() {
            b.set_genes(main, hidden);
        }
    }

    pub fn panda_expressed_gene(&self) -> Option<u8> {
        match self.inner.as_deref() {
            Some(BehaviorState::Panda(b)) => Some(b.expressed_gene()),
            _ => None,
        }
    }

    pub fn parrot_set_jukebox(&mut self, pos: [i32; 3], playing: bool) {
        if let Some(BehaviorState::Parrot(b)) = self.inner.as_deref_mut() {
            b.set_jukebox(pos, playing);
        }
    }

    pub fn parrot_is_party(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Parrot(b)) if b.is_party_parrot())
    }

    pub fn polar_bear_is_standing(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::PolarBear(b)) if b.is_standing())
    }

    pub fn strider_is_cold(&self) -> Option<bool> {
        match self.inner.as_deref() {
            Some(BehaviorState::Strider(b)) => Some(b.is_cold()),
            _ => None,
        }
    }

    pub fn strider_boost(&mut self, rng: &mut u64) -> bool {
        if let Some(BehaviorState::Strider(b)) = self.inner.as_deref_mut() { b.boost(rng) } else { false }
    }

    pub fn wolf_equip_armor(&mut self, durability: i32) {
        if let Some(BehaviorState::Wolf(b)) = self.inner.as_deref_mut() {
            b.equip_armor(durability);
        }
    }

    pub fn wolf_repair_armor_scute(&mut self) -> bool {
        if let Some(BehaviorState::Wolf(b)) = self.inner.as_deref_mut() { b.repair_armor_scute() } else { false }
    }

    pub fn wolf_shear_armor(&mut self) -> Option<i32> {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Wolf(b)) => b.shear_armor(),
            _ => None,
        }
    }

    pub fn wolf_armor_durability(&self) -> i32 {
        match self.inner.as_deref() {
            Some(BehaviorState::Wolf(b)) => b.armor_durability(),
            _ => 0,
        }
    }

    pub fn wolf_is_interested(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Wolf(b)) if b.is_interested())
    }

    pub fn iron_golem_set_player_created(&mut self, v: bool) {
        if let Some(BehaviorState::IronGolem(b)) = self.inner.as_deref_mut() {
            b.set_player_created(v);
        }
    }

    pub fn iron_golem_is_player_created(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::IronGolem(b)) if b.is_player_created())
    }

    pub fn snow_golem_set_hot_biome(&mut self, hot: bool) {
        if let Some(BehaviorState::SnowGolem(b)) = self.inner.as_deref_mut() {
            b.set_hot_biome(hot);
        }
    }

    // ---- Wave 3 & 4 narrow domain query/command methods ----

    pub fn zombie_set_can_break_doors(&mut self, v: bool) {
        if let Some(BehaviorState::Zombie(b)) = self.inner.as_deref_mut() {
            b.set_can_break_doors(v);
        }
    }

    pub fn vindicator_set_johnny(&mut self, v: bool) {
        if let Some(BehaviorState::Vindicator(b)) = self.inner.as_deref_mut() {
            b.set_johnny(v);
        }
    }

    pub fn vindicator_is_johnny(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Vindicator(b)) if b.is_johnny())
    }

    pub fn phantom_set_size(&mut self, s: i32) {
        if let Some(BehaviorState::Phantom(b)) = self.inner.as_deref_mut() {
            b.set_size(s);
        }
    }

    pub fn phantom_attack_damage(&self) -> Option<f32> {
        match self.inner.as_deref() {
            Some(BehaviorState::Phantom(b)) => Some(b.attack_damage()),
            _ => None,
        }
    }

    pub fn ravager_on_blocked_by_shield(&mut self, rng: &mut u64) -> (bool, Option<i8>) {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Ravager(b)) => b.on_blocked_by_shield(rng),
            _ => (false, None),
        }
    }

    pub fn ravager_is_stunned(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Ravager(b)) if b.is_stunned())
    }

    pub fn vex_set_limited_life(&mut self, ticks: i32) {
        if let Some(BehaviorState::Vex(b)) = self.inner.as_deref_mut() {
            b.set_limited_life(ticks);
        }
    }

    pub fn spellcaster_spell(&self) -> Option<u8> {
        match self.inner.as_deref() {
            Some(BehaviorState::Spellcaster(b)) => Some(b.current_spell()),
            _ => None,
        }
    }

    pub fn set_immune_to_zombification(&mut self, v: bool) {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Piglin(b)) => b.set_immune_to_zombification(v),
            Some(BehaviorState::Hoglin(b)) => b.set_immune_to_zombification(v),
            _ => {}
        }
    }

    pub fn is_immune_to_zombification(&self) -> bool {
        match self.inner.as_deref() {
            Some(BehaviorState::Piglin(b)) => b.is_immune_to_zombification(),
            Some(BehaviorState::Hoglin(b)) => b.is_immune_to_zombification(),
            _ => false,
        }
    }

    pub fn piglin_start_admiring_gold(&mut self) -> bool {
        if let Some(BehaviorState::Piglin(b)) = self.inner.as_deref_mut() { b.start_admiring_gold() } else { false }
    }

    pub fn piglin_start_dancing(&mut self) {
        if let Some(BehaviorState::Piglin(b)) = self.inner.as_deref_mut() {
            b.start_dancing();
        }
    }

    pub fn enderman_carried_block(&self) -> Option<u16> {
        match self.inner.as_deref() {
            Some(BehaviorState::Enderman(b)) => b.carried_block(),
            _ => None,
        }
    }

    pub fn enderman_set_carried_block(&mut self, st: Option<u16>) {
        if let Some(BehaviorState::Enderman(b)) = self.inner.as_deref_mut() {
            b.set_carried_block(st);
        }
    }

    pub fn endermite_lifetime(&self) -> Option<i32> {
        match self.inner.as_deref() {
            Some(BehaviorState::Endermite(b)) => Some(b.lifetime()),
            _ => None,
        }
    }

    pub fn endermite_set_lifetime(&mut self, t: i32) {
        if let Some(BehaviorState::Endermite(b)) = self.inner.as_deref_mut() {
            b.set_lifetime(t);
        }
    }

    pub fn blaze_is_charged(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Blaze(b)) if b.is_charged())
    }
    pub fn blaze_set_charged(&mut self, v: bool) {
        if let Some(BehaviorState::Blaze(b)) = self.inner.as_deref_mut() { b.set_charged(v); }
    }
    pub fn blaze_allowed_height_offset(&self) -> f32 {
        match self.inner.as_deref() { Some(BehaviorState::Blaze(b)) => b.allowed_height_offset(), _ => 0.5 }
    }
    pub fn ghast_is_charging(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Ghast(b)) if b.is_charging())
    }
    pub fn ghast_set_charging(&mut self, v: bool) {
        if let Some(BehaviorState::Ghast(b)) = self.inner.as_deref_mut() { b.set_charging(v); }
    }
    pub fn ghast_explosion_power(&self) -> u8 {
        match self.inner.as_deref() { Some(BehaviorState::Ghast(b)) => b.explosion_power(), _ => 1 }
    }
    pub fn ghast_set_explosion_power(&mut self, p: u8) {
        if let Some(BehaviorState::Ghast(b)) = self.inner.as_deref_mut() { b.set_explosion_power(p); }
    }
    pub fn set_charging_crossbow(&mut self, v: bool) {
        match self.inner.as_deref_mut() {
            Some(BehaviorState::Pillager(b)) => b.set_charging_crossbow(v),
            Some(BehaviorState::Piglin(b)) => b.set_charging_crossbow(v),
            _ => {}
        }
    }
    pub fn equine_is_saddled(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Equine(b)) if b.is_saddled())
    }
    pub fn equine_set_saddled(&mut self, v: bool) {
        if let Some(BehaviorState::Equine(b)) = self.inner.as_deref_mut() { b.set_saddled(v); }
    }
    pub fn equine_has_body_armor(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Equine(b)) if b.has_body_armor())
    }
    pub fn equine_set_body_armor(&mut self, v: bool) {
        if let Some(BehaviorState::Equine(b)) = self.inner.as_deref_mut() { b.set_body_armor(v); }
    }
    pub fn equine_has_chest(&self) -> bool {
        match self.inner.as_deref() {
            Some(BehaviorState::Equine(b)) => b.has_chest(),
            Some(BehaviorState::Llama(b)) => b.has_chest(),
            _ => false,
        }
    }
    pub fn equine_set_attributes(&mut self, hp: f32, spd: f64, jmp: f64) {
        if let Some(BehaviorState::Equine(b)) = self.inner.as_deref_mut() { b.set_attributes(hp, spd, jmp); }
    }
    pub fn llama_set_strength(&mut self, s: u8) {
        if let Some(BehaviorState::Llama(b)) = self.inner.as_deref_mut() { b.set_strength(s); }
    }
    pub fn camel_is_saddled(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Camel(b)) if b.is_saddled())
    }
    pub fn camel_set_saddled(&mut self, v: bool) {
        if let Some(BehaviorState::Camel(b)) = self.inner.as_deref_mut() { b.set_saddled(v); }
    }
    pub fn strider_is_saddled(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Strider(b)) if b.is_saddled())
    }
    pub fn strider_set_saddled(&mut self, v: bool) {
        if let Some(BehaviorState::Strider(b)) = self.inner.as_deref_mut() { b.set_saddled(v); }
    }
    pub fn allay_held_item(&self) -> Option<u32> {
        match self.inner.as_deref() { Some(BehaviorState::Allay(b)) => { let id = b.held_item(); (id != 0).then_some(id) } _ => None }
    }
    pub fn allay_try_pickup_item(&mut self, item_id: u32, avail: u8) -> u8 {
        match self.inner.as_deref_mut() { Some(BehaviorState::Allay(b)) => b.try_pickup_item(item_id, avail), _ => 0 }
    }
    pub fn copper_golem_weather_state(&self) -> Option<u8> { match self.inner.as_deref() { Some(BehaviorState::CopperGolem(b)) => Some(b.weather_state as u8), _ => None } }
    pub fn copper_golem_set_weather_state(&mut self, state: u8) {
        if let Some(BehaviorState::CopperGolem(b)) = self.inner.as_deref_mut() {
            b.weather_state = match state { 1 => bosses::CopperWeatherState::Exposed, 2 => bosses::CopperWeatherState::Weathered, 3 => bosses::CopperWeatherState::Oxidized, _ => bosses::CopperWeatherState::Unaffected };
        }
    }
    pub fn copper_golem_wax(&mut self) -> bool { match self.inner.as_deref_mut() { Some(BehaviorState::CopperGolem(b)) => b.apply_wax(), _ => false } }
    pub fn copper_golem_scrape(&mut self) -> bool { match self.inner.as_deref_mut() { Some(BehaviorState::CopperGolem(b)) => b.scrape_with_axe(), _ => false } }
    pub fn copper_golem_shear_antenna(&mut self) -> Option<crate::stack::Stack> { match self.inner.as_deref_mut() { Some(BehaviorState::CopperGolem(b)) => b.shear_antenna(), _ => None } }
    pub fn sulfur_cube_swallow_item(&mut self, stack: &crate::stack::Stack) -> bool { match self.inner.as_deref_mut() { Some(BehaviorState::SulfurCube(b)) => b.swallow_item(stack), _ => false } }
    pub fn sulfur_cube_shear(&mut self) -> Option<crate::stack::Stack> { match self.inner.as_deref_mut() { Some(BehaviorState::SulfurCube(b)) => b.shear(), _ => None } }
    pub fn sulfur_cube_prime(&mut self) -> bool { match self.inner.as_deref_mut() { Some(BehaviorState::SulfurCube(b)) => b.prime_on_ignition(), _ => false } }
    pub fn happy_ghast_harness(&self) -> Option<u8> { match self.inner.as_deref() { Some(BehaviorState::HappyGhast { harness_color, .. }) => *harness_color, _ => None } }
    pub fn happy_ghast_set_harness(&mut self, color: Option<u8>) { if let Some(BehaviorState::HappyGhast { harness_color, .. }) = self.inner.as_deref_mut() { *harness_color = color; } }
    pub fn nautilus_is_saddled(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Nautilus { saddled: true, .. }))
    }
    pub fn nautilus_set_saddled(&mut self, v: bool) {
        if let Some(BehaviorState::Nautilus { saddled, .. }) = self.inner.as_deref_mut() { *saddled = v; }
    }
    pub fn nautilus_burns_in_sun(&self, has_armor: bool, has_rider: bool) -> bool {
        match self.inner.as_deref() { Some(BehaviorState::Nautilus { state, .. }) => state.burns_in_sun(has_armor, has_rider), _ => false }
    }
    pub fn creaking_home_pos(&self) -> Option<rine_protocol::BlockPos> {
        match self.inner.as_deref() { Some(BehaviorState::Creaking(b)) => b.home_pos, _ => None }
    }
    pub fn creaking_set_home_pos(&mut self, pos: Option<rine_protocol::BlockPos>) {
        if let Some(BehaviorState::Creaking(b)) = self.inner.as_deref_mut() { b.home_pos = pos; }
    }
    pub fn creaking_begin_tear_down(&mut self) {
        if let Some(BehaviorState::Creaking(b)) = self.inner.as_deref_mut() { b.begin_tear_down(); }
    }
    pub fn warden_on_vibration(&mut self, info: &brain::VibrationInfo) {
        if let Some(BehaviorState::Warden(b)) = self.inner.as_deref_mut() { b.on_vibration(info); }
    }
    pub fn warden_increase_anger(&mut self, uuid: Uuid, amount: i32) {
        if let Some(BehaviorState::Warden(b)) = self.inner.as_deref_mut() { b.increase_anger(uuid, amount); }
    }
    pub fn shulker_set_peek(&mut self, p: u8) {
        if let Some(BehaviorState::Shulker(b)) = self.inner.as_deref_mut() { b.peek = p; }
    }
    pub fn shulker_is_closed(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::Shulker(b)) if b.is_closed())
    }
    pub fn zombie_villager_start_converting(&mut self, starter: Option<Uuid>, rng: &mut u64) -> bool {
        if let Some(BehaviorState::ZombieVillager(b)) = self.inner.as_deref_mut() {
            if !b.converting { b.start_converting(starter, rng); return true; }
        }
        false
    }
    pub fn zombie_villager_is_converting(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::ZombieVillager(b)) if b.converting)
    }
    pub fn zombie_villager_starter(&self) -> Option<Uuid> {
        match self.inner.as_deref() { Some(BehaviorState::ZombieVillager(b)) => b.conversion_starter, _ => None }
    }
    pub fn ender_dragon_part_damage(&mut self, is_head: bool, dmg: f32, is_arrow: bool, max_hp: f32) -> Option<f32> {
        let part = if is_head { bosses::DragonPartKind::Head } else { bosses::DragonPartKind::Body };
        match self.inner.as_deref_mut() {
            Some(BehaviorState::EnderDragon(b)) => Some(b.compute_part_damage(part, dmg, is_arrow, max_hp)),
            _ => None,
        }
    }
    pub fn ender_dragon_start_dying(&mut self) -> bool {
        if let Some(BehaviorState::EnderDragon(b)) = self.inner.as_deref_mut() {
            if b.phase() != bosses::DragonPhase::Dying { b.start_dying(); return true; }
        }
        false
    }
    pub fn ender_dragon_is_dying(&self) -> bool {
        matches!(self.inner.as_deref(), Some(BehaviorState::EnderDragon(b)) if b.phase() == bosses::DragonPhase::Dying)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity::ai::path_type::tests::TestGrid;
    use crate::game::entity::ai::sense::PlayerSnap;

    #[derive(Default)]
    struct TestMobs {
        probes: Vec<MobProbe>,
    }

    impl MobQuery for TestMobs {
        fn nearest_matching(
            &self,
            pos: [f64; 3],
            max_dist: f64,
            req_mask: u64,
            forbid_mask: u64,
            exclude_eid: i32,
            same_ty: Option<u16>,
        ) -> Option<(MobProbe, f64)> {
            let max_sq = max_dist * max_dist;
            let mut best: Option<(MobProbe, f64)> = None;
            for &p in &self.probes {
                if p.eid == exclude_eid || (p.role_mask & req_mask) == 0 || (p.role_mask & forbid_mask) != 0 {
                    continue;
                }
                if let Some(ty) = same_ty {
                    if p.ty != ty {
                        continue;
                    }
                }
                let dx = p.pos[0] - pos[0];
                let dy = p.pos[1] - pos[1];
                let dz = p.pos[2] - pos[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((p, d2));
                }
            }
            best
        }

        fn nearest_matching_all(
            &self,
            pos: [f64; 3],
            max_dist: f64,
            req_mask: u64,
            forbid_mask: u64,
            exclude_eid: i32,
            same_ty: Option<u16>,
        ) -> Option<(MobProbe, f64)> {
            let max_sq = max_dist * max_dist;
            let mut best: Option<(MobProbe, f64)> = None;
            for &p in &self.probes {
                if p.eid == exclude_eid || (p.role_mask & req_mask) != req_mask || (p.role_mask & forbid_mask) != 0 {
                    continue;
                }
                if let Some(ty) = same_ty {
                    if p.ty != ty {
                        continue;
                    }
                }
                let dx = p.pos[0] - pos[0];
                let dy = p.pos[1] - pos[1];
                let dz = p.pos[2] - pos[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((p, d2));
                }
            }
            best
        }

        fn by_eid(&self, eid: i32) -> Option<MobProbe> {
            self.probes.iter().copied().find(|p| p.eid == eid)
        }
    }

    fn make_player(pos: [f64; 3], sprinting: bool, swimming: bool) -> PlayerSnap {
        PlayerSnap {
            slot: 0,
            eid: 100,
            uuid: Uuid::from_u128(1),
            pos,
            eye_y: pos[1] + 1.62,
            look_dir: [0.0, 0.0, 1.0],
            width: 0.6,
            gamemode: 0,
            dead: false,
            held_main: 0,
            held_off: 0,
            dim: rine_world::DimensionId::Overworld,
            wearing_gold: false,
            wearing_pumpkin: false,
            invisible: false,
            armor_cover: 0.0,
            head_stack: crate::stack::Stack::EMPTY,
            sprinting,
            sneaking: false,
            swimming,
            sleeping: false,
            last_hurt_by_eid: None,
            last_hurt_by_ts: 0,
            last_hurt_by_no_retaliate: false,
            last_hurt_target_eid: None,
            last_hurt_target_ts: 0,
        }
    }

    fn run_tick(
        beh: &mut MobBehavior,
        name: &'static str,
        grid: &mut TestGrid,
        pos: &mut [f64; 3],
        vel: &mut [f64; 3],
        on_ground: &mut bool,
        in_water: bool,
        health: &mut f32,
        max_health: f32,
        air: &mut i16,
        variant: i32,
        players: &PlayerIndex,
        mobs: &TestMobs,
        tick: u64,
    ) -> BehaviorTickOut {
        let mut rot = [0.0f32; 2];
        let mut head = 0.0f32;
        let mut body = 0.0f32;
        let mut in_love = 0i32;
        let mut target = None;
        let mut rng = 42u64 + tick;
        let mut nav = PathNavigation::default();
        let mut move_ctrl = MoveControl::default();
        let mut look_ctrl = LookControl::default();
        let mut ctx = BehaviorTickCtx {
            lookup: grid,
            eid: 1,
            ty: 0,
            mob_name: name,
            pos,
            vel,
            rot: &mut rot,
            y_head_rot: &mut head,
            y_body_rot: &mut body,
            on_ground,
            in_water,
            in_lava: false,
            is_baby: false,
            no_ai: false,
            health,
            max_health,
            air_supply: air,
            variant,
            sheared: false,
            tamed: false,
            sitting: false,
            in_love: &mut in_love,
            age_locked: false,
            fire_ticks: 0,
            hurt_time: 0,
            last_hurt_by: None,
            target: &mut target,
            rng: &mut rng,
            nav: &mut nav,
            move_ctrl: &mut move_ctrl,
            look_ctrl: &mut look_ctrl,
            players,
            mobs,
            tick,
            day_time: 6000,
            difficulty: 2,
            mob_griefing: true,
            in_nether: false,
            height: 0.9,
            width: 0.6,
            persistence_required: false,
            in_rain_or_snow: false,
            has_rider: false,
            player_standing_on_top: false,
        };
        beh.tick(&mut ctx)
    }

    #[test]
    fn bat_rests_on_ceiling_and_wakes_on_player() {
        rine_data::init();
        let mut grid = TestGrid::new();
        grid.set(0, 66, 0, "stone"); // solid ceiling above y=65
        let mut rng = 1u64;
        let mut bat = MobBehavior::for_name("bat", &mut rng);
        assert!(bat.is_bat_resting());

        let empty_players = PlayerIndex::from_snaps(vec![]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 65.0, 0.5];
        let mut vel = [0.1, 0.1, 0.0];
        let mut og = false;
        let mut hp = 6.0;
        let mut air = 300;
        let out = run_tick(&mut bat, "bat", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 6.0, &mut air, 0, &empty_players, &mobs, 1);
        assert!(bat.is_bat_resting());
        assert_eq!(vel, [0.0; 3]);
        assert!(out.skip_physics);

        // Player walks within 4 blocks -> bat wakes and emits SOUND_BAT_LIFTOFF (1025)
        let near = PlayerIndex::from_snaps(vec![make_player([2.0, 64.0, 0.5], false, false)]);
        let out2 = run_tick(&mut bat, "bat", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 6.0, &mut air, 0, &near, &mobs, 2);
        assert!(!bat.is_bat_resting());
        assert_eq!(out2.level_event.map(|(e, _, _)| e), Some(1025));
    }

    #[test]
    fn armadillo_rolls_on_sprint_and_reduces_damage() {
        rine_data::init();
        let mut grid = TestGrid::new();
        let mut rng = 7u64;
        let mut arm = MobBehavior::for_name("armadillo", &mut rng);
        assert_eq!(arm.armadillo_state(), Some(passive::ARMADILLO_IDLE));

        let sprinter = PlayerIndex::from_snaps(vec![make_player([3.0, 64.0, 0.5], true, false)]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0; 3];
        let mut og = true;
        let mut hp = 12.0;
        let mut air = 300;
        let out = run_tick(&mut arm, "armadillo", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 12.0, &mut air, 0, &sprinter, &mobs, 1);
        assert_eq!(arm.armadillo_state(), Some(passive::ARMADILLO_ROLLING));
        assert_eq!(out.sound.map(|s| s.0), Some("minecraft:entity.armadillo.roll"));

        // After > 10 ticks transitions to SCARED (2)
        for t in 2..=13 {
            run_tick(&mut arm, "armadillo", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 12.0, &mut air, 0, &sprinter, &mobs, t);
        }
        assert_eq!(arm.armadillo_state(), Some(passive::ARMADILLO_SCARED));

        // Damage reduction while scared: (dmg - 1) * 0.5
        let hurt = arm.on_hurt(HurtBehaviorCtx {
            damage: 5.0,
            health: 12.0,
            max_health: 12.0,
            in_water: false,
            in_liquid: false,
            has_living_attacker: true,
            is_environmental_panic: false,
            attacker_uuid: None,
            cause: "mob_attack",
            rng: &mut rng,
        });
        assert_eq!(hurt.damage_sub, 1.0);
        assert_eq!(hurt.damage_mult, 0.5);
    }

    #[test]
    fn axolotl_air_supply_6000_and_play_dead() {
        rine_data::init();
        let mut grid = TestGrid::new();
        let mut rng = 11u64;
        let mut ax = MobBehavior::for_name("axolotl", &mut rng);
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0; 3];
        let mut og = true;
        let mut hp = 14.0;
        let mut air = 300;
        run_tick(&mut ax, "axolotl", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 14.0, &mut air, 0, &players, &mobs, 1);
        assert_eq!(air, aquatic::AXOLOTL_MAX_AIR - 1);

        // Trigger play dead on hurt in water (try up to 20 seeds to hit the 1/3 chance)
        let mut triggered = false;
        for s in 1..40u64 {
            let mut r = s;
            let res = ax.on_hurt(HurtBehaviorCtx {
                damage: 4.0,
                health: 10.0,
                max_health: 14.0,
                in_water: true,
                in_liquid: true,
                has_living_attacker: true,
                is_environmental_panic: false,
                attacker_uuid: None,
                cause: "mob_attack",
                rng: &mut r,
            });
            if res.grant_self_effect.is_some() {
                triggered = true;
                break;
            }
        }
        assert!(triggered && ax.is_playing_dead());
    }

    #[test]
    fn dolphin_grants_grace_and_moistness_dries_out() {
        rine_data::init();
        let mut grid = TestGrid::new();
        let mut rng = 5u64;
        let mut dol = MobBehavior::for_name("dolphin", &mut rng);
        let swimmer = PlayerIndex::from_snaps(vec![make_player([2.0, 64.0, 0.5], false, true)]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0; 3];
        let mut og = false;
        let mut hp = 10.0;
        let mut air = 300;
        let out = run_tick(&mut dol, "dolphin", &mut grid, &mut pos, &mut vel, &mut og, true, &mut hp, 10.0, &mut air, 0, &swimmer, &mobs, 1);
        assert_eq!(out.grant_player_effect, Some((0, 30, 100, 0)));
        assert_eq!(air, aquatic::DOLPHIN_MAX_AIR);
    }

    #[test]
    fn pufferfish_inflates_and_stings_with_poison() {
        rine_data::init();
        let mut grid = TestGrid::new();
        let mut rng = 9u64;
        let mut pf = MobBehavior::for_name("pufferfish", &mut rng);
        let near = PlayerIndex::from_snaps(vec![make_player([1.0, 64.0, 0.5], false, false)]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0; 3];
        let mut og = false;
        let mut hp = 3.0;
        let mut air = 300;
        let out = run_tick(&mut pf, "pufferfish", &mut grid, &mut pos, &mut vel, &mut og, true, &mut hp, 3.0, &mut air, 0, &near, &mobs, 20);
        assert_eq!(pf.pufferfish_state(), Some(1));
        assert_eq!(out.attack_player, Some((0, 2.0)));
        assert_eq!(out.grant_player_effect, Some((0, 19, 60, 0))); // Poison 60t for mid state
    }

    #[test]
    fn sniffer_digs_seeds_and_turtle_lays_eggs() {
        rine_data::init();
        let mut grid = TestGrid::new();
        grid.floor(-10, -10, 10, 10, 63, "grass_block");
        let mut rng = 13u64;
        let mut sn = MobBehavior::for_name("sniffer", &mut rng);
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0; 3];
        let mut og = true;
        let mut hp = 14.0;
        let mut air = 300;
        let mut saw_scent = false;
        let mut saw_sniff = false;
        for t in 1..=500 {
            run_tick(&mut sn, "sniffer", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 14.0, &mut air, 0, &players, &mobs, t);
            if sn.sniffer_state() == Some(passive::SNIFFER_SCENTING) { saw_scent = true; }
            if sn.sniffer_state() == Some(passive::SNIFFER_SNIFFING) { saw_sniff = true; }
        }
        assert!(saw_scent && saw_sniff);

        // Turtle lays 1-4 turtle_egg on sand after 200 digging ticks
        let mut sgrid = TestGrid::new();
        sgrid.floor(-5, -5, 5, 5, 63, "sand");
        let mut turt = MobBehavior::for_name("turtle", &mut rng);
        turt.set_turtle_home_pos([0, 64, 0]);
        turt.set_turtle_has_egg(true);
        let mut laid = false;
        for t in 1..=210 {
            let o = run_tick(&mut turt, "turtle", &mut sgrid, &mut pos, &mut vel, &mut og, false, &mut hp, 30.0, &mut air, 0, &players, &mobs, t);
            if o.set_block.is_some() {
                laid = true;
                break;
            }
        }
        assert!(laid && !turt.turtle_has_egg());
    }

    #[test]
    fn chicken_variants_mooshroom_stew_tadpole_and_salmon_scale() {
        rine_data::init();
        assert_eq!(passive::ChickenBehavior::egg_item_for_variant(0), "egg");
        assert_eq!(passive::ChickenBehavior::egg_item_for_variant(1), "brown_egg");
        assert_eq!(passive::ChickenBehavior::egg_item_for_variant(2), "blue_egg");

        let mut rng = 3u64;
        let mut mc = MobBehavior::for_name("mooshroom", &mut rng);
        assert!(mc.feed_mooshroom_flower("dandelion"));
        assert_eq!(mc.take_mooshroom_stew_effect(), Some((23, 7))); // Saturation 7t
        assert_eq!(mc.take_mooshroom_stew_effect(), None);

        let mut tad = MobBehavior::for_name("tadpole", &mut rng);
        assert!(tad.feed_tadpole());
        assert_eq!(tad.tadpole_age(), Some(2400)); // 10% of 24000
        assert_eq!(aquatic::TadpoleBehavior::frog_variant_for_biome("desert"), 1);
        assert_eq!(aquatic::TadpoleBehavior::frog_variant_for_biome("snowy_plains"), 2);
        assert_eq!(aquatic::TadpoleBehavior::frog_variant_for_biome("plains"), 0);

        assert_eq!(aquatic::SchoolingFishBehavior::salmon_scale(0), 0.5);
        assert_eq!(aquatic::SchoolingFishBehavior::salmon_scale(1), 1.0);
        assert_eq!(aquatic::SchoolingFishBehavior::salmon_scale(2), 1.5);

        let mut allay = MobBehavior::for_name("allay", &mut rng);
        allay.allay_set_jukebox([0, 64, 0], true);
        assert!(allay.allay_is_dancing());
        assert!(allay.allay_try_duplicate());
        assert!(!allay.allay_try_duplicate()); // on 6000t cooldown
    }

    #[test]
    fn bee_pollinates_flower_and_grows_crops() {
        rine_data::init();
        let mut grid = TestGrid::new();
        grid.set(0, 64, 0, "poppy");
        let mut rng = 19u64;
        let mut bee = MobBehavior::for_name("bee", &mut rng);
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.6, 0.5];
        let mut vel = [0.0; 3];
        let mut og = false;
        let mut hp = 10.0;
        let mut air = 300;
        for t in 1..=500 {
            run_tick(&mut bee, "bee", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 10.0, &mut air, 0, &players, &mobs, t);
        }
        assert!(bee.bee_has_nectar());
    }

    #[test]
    fn camel_dash_sit_and_camel_husk_passive() {
        rine_data::init();
        let mut rng = 21u64;
        let mut camel = MobBehavior::for_name("camel", &mut rng);
        assert!(!camel.camel_is_sitting());
        let h0 = camel.meta_hash();
        assert_eq!(camel.camel_sit_down(10), Some("minecraft:entity.camel.sit"));
        assert!(camel.camel_is_sitting());
        assert_ne!(camel.meta_hash(), h0);
        let (mb, wrote) = camel.write_metadata(out::Meta::new(1), false);
        assert!(wrote && !mb.finish().is_empty());
        let mut vel = [0.0; 3];
        // Cannot dash while sitting
        assert!(camel.camel_trigger_dash(1.0, 0.0, 0.09, true, &mut vel).is_none());
        assert_eq!(camel.camel_stand_up(60), Some("minecraft:entity.camel.stand"));
        assert_eq!(camel.camel_trigger_dash(1.0, 0.0, 0.09, true, &mut vel), Some("minecraft:entity.camel.dash"));
        assert!(vel[2] > 1.5 && vel[1] > 0.3);
        // On 55-tick cooldown immediately after dash
        assert!(camel.camel_trigger_dash(1.0, 0.0, 0.09, true, &mut vel).is_none());

        let mut ch = MobBehavior::for_name("camel_husk", &mut rng);
        assert_eq!(ch.camel_sit_down(5), Some("minecraft:entity.camel_husk.sit"));
        // Verify camel_husk profile is PassiveAnimal (not Zombie)
        if let Some(ty) = rine_data::get().entities.by_name("camel_husk").map(|e| e.id as u16) {
            let p = crate::game::entity::ai::mobs::profile(ty);
            assert_eq!(p.archetype, crate::game::entity::ai::mobs::MobArchetype::PassiveAnimal);
            assert_eq!(p.attack_damage, 0.0);
        }
    }

    #[test]
    fn equine_attributes_breeding_and_llama_strength() {
        rine_data::init();
        let mut rng = 33u64;
        let horse = MobBehavior::for_name("horse", &mut rng);
        let (hp, spd, jmp) = horse.equine_attributes().unwrap();
        assert!((15.0..=30.0).contains(&hp));
        assert!((0.1125..=0.3375).contains(&spd));
        assert!((0.4..=1.0).contains(&jmp));
        // Breeding horse + donkey -> mule
        assert_eq!(
            mounts::EquineBehavior::breed_offspring_name(mounts::EquineKind::Horse, mounts::EquineKind::Donkey),
            Some("mule")
        );
        assert_eq!(
            mounts::EquineBehavior::breed_offspring_name(mounts::EquineKind::Mule, mounts::EquineKind::Mule),
            None
        );
        let avg = mounts::create_offspring_attribute(20.0, 26.0, 15.0, 30.0, &mut rng);
        assert!((15.0..=30.0).contains(&avg));

        let mut donkey = MobBehavior::for_name("donkey", &mut rng);
        donkey.equine_set_chest(true);
        assert_eq!(donkey.llama_inventory_slots(), 15);

        let mut llama = MobBehavior::for_name("llama", &mut rng);
        let s = llama.llama_strength().unwrap();
        assert!((1..=5).contains(&s));
        llama.equine_set_chest(true);
        assert_eq!(llama.llama_inventory_slots(), usize::from(s) * 3);
    }

    #[test]
    fn panda_genetics_wolf_armor_strider_lava_and_golems() {
        rine_data::init();
        let mut rng = 47u64;
        // Heterozygous brown panda expresses Normal; homozygous brown expresses Brown
        assert_eq!(
            tameable::panda_variant_from_genes(tameable::PANDA_GENE_BROWN, tameable::PANDA_GENE_NORMAL),
            tameable::PANDA_GENE_NORMAL
        );
        assert_eq!(
            tameable::panda_variant_from_genes(tameable::PANDA_GENE_BROWN, tameable::PANDA_GENE_BROWN),
            tameable::PANDA_GENE_BROWN
        );
        // Verify Vanilla Panda.Gene.getRandom distribution (Weak 5/16, Brown 2/16, Normal 5/16, 4x 1/16)
        let mut counts = [0u32; 7];
        let mut prng = 1234567u64;
        for _ in 0..16000 {
            counts[tameable::random_panda_gene(&mut prng) as usize] += 1;
        }
        assert!(counts[tameable::PANDA_GENE_WEAK as usize] > 4200 && counts[tameable::PANDA_GENE_WEAK as usize] < 5800);
        assert!(counts[tameable::PANDA_GENE_BROWN as usize] > 1500 && counts[tameable::PANDA_GENE_BROWN as usize] < 2500);
        assert!(counts[tameable::PANDA_GENE_NORMAL as usize] > 4200 && counts[tameable::PANDA_GENE_NORMAL as usize] < 5800);
        // Verify every Piglin barter roll resolves to a valid Vanilla 26.3 item ID
        let items = &rine_data::get().items;
        for _ in 0..2000 {
            let (iname, cnt) = nether_end::roll_piglin_barter(&mut prng);
            assert!(cnt >= 1 && items.by_name(iname).is_some(), "invalid barter item: {iname}");
        }

        // Wolf armor absorbs damage, repairs by +8 with scute, shears cleanly
        let mut wolf = MobBehavior::for_name("wolf", &mut rng);
        wolf.wolf_equip_armor(64);
        let hurt = wolf.on_hurt(HurtBehaviorCtx {
            damage: 10.0,
            health: 20.0,
            max_health: 20.0,
            in_water: false,
            in_liquid: false,
            has_living_attacker: true,
            is_environmental_panic: false,
            attacker_uuid: None,
            cause: "mob_attack",
            rng: &mut rng,
        });
        assert_eq!(hurt.damage_mult, 0.0);
        assert_eq!(wolf.wolf_armor_durability(), 54);
        assert!(wolf.wolf_repair_armor_scute());
        assert_eq!(wolf.wolf_armor_durability(), 62);
        assert_eq!(wolf.wolf_shear_armor(), Some(62));
        assert_eq!(wolf.wolf_armor_durability(), 0);

        // Strider walks on lava without being cold
        let mut lgrid = TestGrid::new();
        lgrid.set(0, 63, 0, "lava");
        let mut strider = MobBehavior::for_name("strider", &mut rng);
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0, -0.2, 0.0];
        let mut og = false;
        let mut hp = 20.0;
        let mut air = 300;
        run_tick(&mut strider, "strider", &mut lgrid, &mut pos, &mut vel, &mut og, false, &mut hp, 20.0, &mut air, 0, &players, &mobs, 1);
        assert_eq!(strider.strider_is_cold(), Some(false));
        assert!(og && vel[1] >= 0.0);

        // IronGolem crack stage sound & PlayerCreated; SnowGolem melts in hot biome
        let mut golem = MobBehavior::for_name("iron_golem", &mut rng);
        golem.iron_golem_set_player_created(true);
        assert!(golem.iron_golem_is_player_created());
        let gh = golem.on_hurt(HurtBehaviorCtx {
            damage: 30.0,
            health: 100.0,
            max_health: 100.0,
            in_water: false,
            in_liquid: false,
            has_living_attacker: true,
            is_environmental_panic: false,
            attacker_uuid: None,
            cause: "mob_attack",
            rng: &mut rng,
        });
        assert_eq!(gh.sound, Some("minecraft:entity.iron_golem.damage"));

        let mut sg = MobBehavior::for_name("snow_golem", &mut rng);
        sg.snow_golem_set_hot_biome(true);
        assert!(tameable::is_snow_golem_melt_biome("minecraft:desert"));
        let sgo = run_tick(&mut sg, "snow_golem", &mut lgrid, &mut pos, &mut vel, &mut og, false, &mut hp, 4.0, &mut air, 0, &players, &mobs, 1);
        assert_eq!(sgo.hurt_self, Some((1.0, "on_fire")));

        // Wandering trader drinks invisibility at night, milk at dawn; Cat morning gift; Parrot imitate
        let mut wt = MobBehavior::for_name("wandering_trader", &mut rng);
        let mut rot = [0.0f32; 2];
        let mut head = 0.0f32;
        let mut body = 0.0f32;
        let mut in_love = 0i32;
        let mut target = None;
        let mut nav = PathNavigation::default();
        let mut move_ctrl = MoveControl::default();
        let mut look_ctrl = LookControl::default();
        let mut wctx = BehaviorTickCtx {
            lookup: &mut lgrid, eid: 1, ty: 0, mob_name: "wandering_trader",
            pos: &mut pos, vel: &mut vel, rot: &mut rot, y_head_rot: &mut head, y_body_rot: &mut body,
            on_ground: &mut og, in_water: false, in_lava: false, is_baby: false, no_ai: false,
            health: &mut hp, max_health: 20.0, air_supply: &mut air, variant: 0, sheared: false,
            tamed: false, sitting: false, in_love: &mut in_love, age_locked: false, fire_ticks: 0,
            hurt_time: 0, last_hurt_by: None, target: &mut target, rng: &mut rng, nav: &mut nav,
            move_ctrl: &mut move_ctrl, look_ctrl: &mut look_ctrl, players: &players, mobs: &mobs,
            tick: 1, day_time: 13000, difficulty: 2, mob_griefing: true, in_nether: false, height: 1.95, width: 0.6,
            persistence_required: false, in_rain_or_snow: false, has_rider: false, player_standing_on_top: false,
        };
        let night_out = wt.tick(&mut wctx);
        assert_eq!(night_out.grant_self_effect, Some((14, 12000, 0)));
        wctx.day_time = 1000;
        let day_out = wt.tick(&mut wctx);
        assert_eq!(day_out.sound.map(|s| s.0), Some("minecraft:entity.wandering_trader.reappeared"));

        assert_eq!(tameable::parrot_imitate_sound("creeper"), Some("minecraft:entity.parrot.imitate.creeper"));
        assert!(!tameable::CatBehavior::roll_morning_gift(&mut rng).is_empty());

        // Polar bear cub protection
        let mut pb = MobBehavior::for_name("polar_bear", &mut rng);
        let cub_mobs = TestMobs {
            probes: vec![MobProbe {
                eid: 2,
                ty: 0,
                pos: [1.5, 64.0, 0.5],
                eye_y: 64.5,
                role_mask: crate::game::entity::ai::mobs::ROLE_POLAR_BEAR | crate::game::entity::ai::mobs::ROLE_BABY,
            }],
        };
        let near_p = PlayerIndex::from_snaps(vec![make_player([3.0, 64.0, 0.5], false, false)]);
        let mut pb_ctx = BehaviorTickCtx {
            lookup: &mut lgrid, eid: 1, ty: 0, mob_name: "polar_bear",
            pos: &mut pos, vel: &mut vel, rot: &mut rot, y_head_rot: &mut head, y_body_rot: &mut body,
            on_ground: &mut og, in_water: false, in_lava: false, is_baby: false, no_ai: false,
            health: &mut hp, max_health: 30.0, air_supply: &mut air, variant: 0, sheared: false,
            tamed: false, sitting: false, in_love: &mut in_love, age_locked: false, fire_ticks: 0,
            hurt_time: 0, last_hurt_by: None, target: &mut target, rng: &mut rng, nav: &mut nav,
            move_ctrl: &mut move_ctrl, look_ctrl: &mut look_ctrl, players: &near_p, mobs: &cub_mobs,
            tick: 8, day_time: 6000, difficulty: 2, mob_griefing: true, in_nether: false, height: 1.4, width: 1.4,
            persistence_required: false, in_rain_or_snow: false, has_rider: false, player_standing_on_top: false,
        };
        let pbo = pb.tick(&mut pb_ctx);
        assert!(pb.polar_bear_is_standing());
        assert_eq!(pbo.sound.map(|s| s.0), Some("minecraft:entity.polar_bear.warning"));
    }

    #[test]
    fn wave3_hostile_illager_skeleton_phantom_ravager_vex() {
        rine_data::init();
        let mut rng = 77u64;
        // Skeleton powder snow -> stray conversion (140t freeze + 300t convert)
        let mut grid = TestGrid::new();
        grid.set(0, 64, 0, "powder_snow");
        let mut skel = MobBehavior::for_name("skeleton", &mut rng);
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0; 3];
        let mut og = true;
        let mut hp = 20.0;
        let mut air = 300;
        let mut converted = false;
        for t in 1..=450 {
            let o = run_tick(&mut skel, "skeleton", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 20.0, &mut air, 0, &players, &mobs, t);
            if o.convert_to.is_some_and(|(to, _)| to == "stray") {
                converted = true;
                break;
            }
        }
        assert!(converted);

        // Parched/Bogged intervals & arrow effects
        assert_eq!(hostile::SkeletonBehavior::attack_interval(hostile::SkeletonKind::Parched, 3), 50);
        assert_eq!(hostile::SkeletonBehavior::attack_interval(hostile::SkeletonKind::Bogged, 2), 70);
        assert_eq!(hostile::SkeletonBehavior::arrow_effect(hostile::SkeletonKind::Parched), Some((18, 600, 0)));
        assert_eq!(hostile::SkeletonBehavior::arrow_effect(hostile::SkeletonKind::Stray), Some((2, 600, 0)));
        assert!(hostile::SkeletonBehavior::immune_to_effect(hostile::SkeletonKind::Parched, 18));

        // Evoker fang pattern: close (5+8=13) vs far (16)
        let mut buf = [([0.0; 2], 0.0f32, 0i32); 16];
        assert_eq!(hostile::SpellcasterBehavior::evoker_fang_pattern([0.0, 64.0, 0.0], [2.0, 64.0, 0.0], &mut buf), 13);
        assert_eq!(hostile::SpellcasterBehavior::evoker_fang_pattern([0.0, 64.0, 0.0], [10.0, 64.0, 0.0], &mut buf), 16);

        // Phantom size scaling + swoop damage; Ravager stun -> roar; Vex limited life
        let mut ph = MobBehavior::for_name("phantom", &mut rng);
        ph.phantom_set_size(4);
        assert_eq!(ph.phantom_attack_damage(), Some(10.0));

        let mut rav = MobBehavior::for_name("ravager", &mut rng);
        let mut stunned = false;
        for s in 1..20u64 {
            let mut r = s;
            if rav.ravager_on_blocked_by_shield(&mut r).0 {
                stunned = true;
                break;
            }
        }
        assert!(stunned && rav.ravager_is_stunned());

        let mut vex = MobBehavior::for_name("vex", &mut rng);
        vex.vex_set_limited_life(1);
        let vo = run_tick(&mut vex, "vex", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 14.0, &mut air, 0, &players, &mobs, 1);
        assert_eq!(vo.hurt_self, Some((1.0, "starve")));

        // Cave spider poison, Slime stats, Creeper skull drop
        assert_eq!(hostile::cave_spider_poison_ticks(3), 300);
        assert_eq!(hostile::slime_stats_for_size(4), (16.0, 0.6, 4.0));
        assert_eq!(hostile::charged_creeper_skull_drop("creeper"), Some("creeper_head"));
    }

    #[test]
    fn wave4_nether_end_guardians_parity() {
        rine_data::init();
        let mut rng = 91u64;
        let mut grid = TestGrid::new();
        grid.floor(-5, -5, 5, 5, 63, "stone");
        let players = PlayerIndex::from_snaps(vec![]);
        let mobs = TestMobs::default();
        let mut pos = [0.5, 64.0, 0.5];
        let mut vel = [0.0; 3];
        let mut og = true;
        let mut hp = 16.0;
        let mut air = 300;

        // Piglin gold admiration -> barter drop after 120 ticks, and immune_to_zombification blocks overworld conversion
        let mut piglin = MobBehavior::for_name("piglin", &mut rng);
        piglin.set_immune_to_zombification(true);
        assert!(piglin.is_immune_to_zombification());
        assert!(piglin.piglin_start_admiring_gold());
        let mut bartered = false;
        for t in 1..=125 {
            let o = run_tick(&mut piglin, "piglin", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 16.0, &mut air, 0, &players, &mobs, t);
            if o.barter_complete {
                bartered = true;
                break;
            }
        }
        assert!(bartered);

        // Hoglin zombifies after >300 ticks in overworld unless immune
        let mut hog = MobBehavior::for_name("hoglin", &mut rng);
        let mut zombified = false;
        for t in 1..=310 {
            let o = run_tick(&mut hog, "hoglin", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 40.0, &mut air, 0, &players, &mobs, t);
            if o.convert_to.is_some_and(|(to, _)| to == "zoglin") {
                zombified = true;
                break;
            }
        }
        assert!(zombified);

        // MagmaCube armor/damage scaling, WitherSkeleton skull chance, Guardian thorns rule, Endermite 2400t lifetime
        assert_eq!(nether_end::magma_cube_stats_for_size(2), (4.0, 6.0, 4.0, 0.62));
        assert!((nether_end::wither_skeleton_skull_chance(3) - 0.055).abs() < 1e-5);
        assert!(nether_end::GuardianBehavior::should_trigger_thorns(false, false));
        assert!(!nether_end::GuardianBehavior::should_trigger_thorns(false, true)); // projectiles don't trigger thorns!

        let mut mite = MobBehavior::for_name("endermite", &mut rng);
        mite.endermite_set_lifetime(nether_end::ENDERMITE_MAX_LIFE - 1);
        let mo = run_tick(&mut mite, "endermite", &mut grid, &mut pos, &mut vel, &mut og, false, &mut hp, 8.0, &mut air, 0, &players, &mobs, 1);
        assert!(mo.discard);

        // Enderman random teleport finds valid dry landing spot
        let mut tp_grid = TestGrid::new();
        tp_grid.floor(-32, -32, 32, 32, 63, "stone");
        let tp = nether_end::EndermanBehavior::try_random_teleport(&mut tp_grid, [0.5, 64.0, 0.5], &mut rng);
        assert!(tp.is_some());
    }
}
