//! Zero-allocation vanilla 26.3 `GoalKind`, `GoalSelector`, `GoalMob`, and per-archetype registration.

use super::super::control::{LookControl, MoveControl, PathNavigation};
use super::super::mobs::{
    MobArchetype, MobProfile, ROLE_AQUATIC_PREY, ROLE_ARMADILLO, ROLE_BEE, ROLE_CAT_OCELOT, ROLE_CHICKEN,
    ROLE_CREEPER, ROLE_DOLPHIN, ROLE_DROWNED_GUARDIAN, ROLE_ENDERMITE, ROLE_FOX, ROLE_GUARDIAN, ROLE_GUARDIAN_PREY,
    ROLE_HOGLIN, ROLE_ILLAGER, ROLE_IRON_GOLEM, ROLE_LIVING_ANY, ROLE_LLAMA, ROLE_MONSTER, ROLE_NON_UNDEAD,
    ROLE_PIGLIN, ROLE_POLAR_BEAR, ROLE_RABBIT, ROLE_RAIDER, ROLE_SHEEP, ROLE_SILVERFISH, ROLE_SKELETON_GROUP,
    ROLE_PANDA, ROLE_TAMED, ROLE_TURTLE, ROLE_VILLAGER, ROLE_WOLF, ROLE_ZOGLIN, ROLE_ZOMBIE_GROUP,
    ROLE_ZOMBIFIED_PIGLIN,
};
use super::super::sense::{MobTarget, ProjectileShot, SpecialRangedKind};
use rine_world::DimensionId;
use uuid::Uuid;

pub const FLAG_MOVE: u8 = 1 << 0;
pub const FLAG_LOOK: u8 = 1 << 1;
pub const FLAG_JUMP: u8 = 1 << 2;
pub const FLAG_TARGET: u8 = 1 << 3;

/// Vanilla `RangedCrossbowAttackGoal.CrossbowState`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CrossbowState {
    Uncharged,
    Charging,
    Charged,
    ReadyToAttack,
}

#[derive(Clone, Debug)]
pub enum GoalKind {
    Float,
    Panic {
        speed_mod: f64,
        pos: [i32; 3],
        active: bool,
    },
    AvoidEntity {
        req_mask: u64,
        avoid_players: bool,
        require_untamed: bool,
        max_dist: f32,
        walk_speed: f64,
        sprint_speed: f64,
        threat_pos: [f64; 3],
        dest: [i32; 3],
        active: bool,
    },
    Swell,
    FleeSun {
        speed_mod: f64,
        pos: [i32; 3],
    },
    EatBlock {
        eat_ticks: i32,
    },
    TrampleTurtleEgg {
        cooldown: i32,
        target: Option<[i32; 3]>,
        trample_ticks: i32,
    },
    MeleeAttack {
        speed_mod: f64,
        following_even_if_not_seen: bool,
        pathed_pos: [f64; 3],
        ticks_until_repath: i32,
        ticks_until_attack: i32,
    },
    RangedBowAttack {
        speed_mod: f64,
        attack_radius_sq: f64,
        attack_time: i32,
        see_time: i32,
        strafing_cw: bool,
        strafing_back: bool,
        strafing_time: i32,
        pull_ticks: i32,
    },
    RangedSpecialAttack {
        kind: SpecialRangedKind,
        cooldown: i32,
        step: u8,
        charge: i32,
    },
    LeapAtTarget {
        yd: f64,
    },
    SlimeHop {
        jump_delay: i32,
        target_yaw: f32,
        direction_timer: i32,
    },
    SwimRandom {
        dir: [f64; 3],
        timer: i32,
    },
    SquidRandom,
    SquidFlee {
        flee_ticks: i32,
    },
    FlyRandom {
        target: [f64; 3],
        timer: i32,
        high_orbit: bool,
    },
    Breed {
        speed_mod: f64,
        partner_eid: Option<i32>,
        love_time: i32,
    },
    FollowParent {
        speed_mod: f64,
        parent_eid: Option<i32>,
        recalc_ticks: i32,
    },
    FollowOwner {
        speed_mod: f64,
        start_dist_sq: f64,
        stop_dist_sq: f64,
        recalc_ticks: i32,
    },
    Tempt {
        speed_mod: f64,
        food_mask: u32,
        target_slot: Option<usize>,
        calm_down: i32,
    },
    FollowFlockLeader {
        leader_eid: Option<i32>,
        next_start_tick: i32,
        time_to_recalc: i32,
    },
    RaidGarden {
        cooldown: i32,
        target: Option<[i32; 3]>,
    },
    DolphinSwimWithPlayer {
        target_slot: Option<usize>,
    },
    BreathAir,
    WaterAvoidingRandomStroll {
        speed_mod: f64,
        interval: i32,
        wanted: [i32; 3],
    },
    WaterStroll {
        speed_mod: f64,
        interval: i32,
        wanted: [i32; 3],
        force_trigger: bool,
    },
    LookAtPlayer {
        look_distance: f32,
        probability: f32,
        target_slot: Option<usize>,
        look_time: i32,
    },
    RandomLookAround {
        rel_x: f64,
        rel_z: f64,
        look_time: i32,
    },
    OwnerHurtByTarget {
        timestamp: i32,
    },
    OwnerHurtTarget {
        timestamp: i32,
    },
    HurtByTarget {
        last_timestamp: i32,
        alert_mask: u64,
    },
    NearestAttackablePlayer {
        random_interval: i32,
        must_see: bool,
        unseen_ticks: i32,
        spider_day_check: bool,
        stare_only: bool,
    },
    NearestAttackableMob {
        req_mask: u64,
        forbid_mask: u64,
        require_untamed: bool,
        random_interval: i32,
        must_see: bool,
        unseen_ticks: i32,
    },
    /// Vanilla `BreakDoorGoal`: breaks closed wooden doors blocking the path (Hard for zombies, Normal/Hard for vindicators).
    BreakDoor {
        break_time: i32,
        max_break_time: i32,
        door_pos: Option<[i32; 3]>,
        min_difficulty: u8,
    },
    /// Vanilla `OpenDoorGoal`: opens wooden doors along path and optionally closes them after `forget_time` ticks.
    OpenDoor {
        close_door: bool,
        forget_time: i32,
        door_pos: Option<[i32; 3]>,
    },
    /// Vanilla `RestrictSunGoal`: enables `nav.avoid_sun` during daylight when mob is vulnerable to sunlight.
    RestrictSun,
    /// Vanilla `SitWhenOrderedToGoal`: keeps tamed pets seated until ordered up or immersed.
    SitWhenOrderedTo,
    /// Vanilla `CatLieOnBedGoal`: tamed non-sitting cat seeks and lies on nearby bed.
    CatLieOnBed {
        speed_mod: f64,
        bed_pos: Option<[i32; 3]>,
        cooldown: i32,
    },
    /// Vanilla `CatSitOnBlockGoal`: tamed non-sitting cat seeks and sits on chest/lit furnace/bed.
    CatSitOnBlock {
        speed_mod: f64,
        target_pos: Option<[i32; 3]>,
        cooldown: i32,
    },
    /// Vanilla `BegGoal`: wolf tilts head and looks at nearby player holding bone or meat.
    Beg {
        look_dist: f32,
        look_time: i32,
        target_slot: Option<usize>,
    },
    /// Vanilla `OfferFlowerGoal`: iron golem offers poppy to nearby villager during daytime (400 ticks).
    OfferFlower {
        tick: i32,
        target_eid: Option<i32>,
    },
    /// Vanilla `LlamaFollowCaravanGoal`: forms up to an 8-llama caravan behind a leading llama.
    FollowCaravan {
        speed_mod: f64,
        caravan_head: Option<i32>,
        dist_check_counter: i32,
    },
    /// Vanilla `RangedCrossbowAttackGoal`: charges crossbow (`25t`), holds delay (`20..40t`), then fires.
    RangedCrossbowAttack {
        speed_mod: f64,
        attack_radius_sq: f64,
        state: CrossbowState,
        charge_ticks: i32,
        attack_delay: i32,
        see_time: i32,
    },
    /// Vanilla 26.3 `SpearUseGoal`: kinetic-weapon charge, strike, reposition (6..7 blk), and cooldown flee (9..11 blk).
    SpearUse {
        charge_speed: f64,
        reposition_speed: f64,
        approach_dist_sq: f32,
        in_range_radius_sq: f32,
        engage_time: i32,
        fleeing_time: i32,
        away_pos: Option<[i32; 3]>,
        done: bool,
    },
}

impl GoalKind {
    #[inline]
    pub const fn flags(&self) -> u8 {
        match self {
            GoalKind::Float => FLAG_JUMP,
            GoalKind::Panic { .. }
            | GoalKind::AvoidEntity { .. }
            | GoalKind::Swell
            | GoalKind::FleeSun { .. }
            | GoalKind::FollowParent { .. }
            | GoalKind::FollowFlockLeader { .. }
            | GoalKind::FollowCaravan { .. }
            | GoalKind::BreathAir
            | GoalKind::TrampleTurtleEgg { .. }
            | GoalKind::CatLieOnBed { .. }
            | GoalKind::CatSitOnBlock { .. }
            | GoalKind::WaterAvoidingRandomStroll { .. }
            | GoalKind::SwimRandom { .. }
            | GoalKind::FlyRandom { .. } => FLAG_MOVE,
            GoalKind::EatBlock { .. } => FLAG_MOVE | FLAG_LOOK | FLAG_JUMP,
            GoalKind::SitWhenOrderedTo => FLAG_MOVE | FLAG_JUMP,
            GoalKind::MeleeAttack { .. }
            | GoalKind::RangedBowAttack { .. }
            | GoalKind::RangedCrossbowAttack { .. }
            | GoalKind::SpearUse { .. }
            | GoalKind::RangedSpecialAttack { .. }
            | GoalKind::SlimeHop { .. }
            | GoalKind::Breed { .. }
            | GoalKind::FollowOwner { .. }
            | GoalKind::Tempt { .. }
            | GoalKind::RaidGarden { .. }
            | GoalKind::DolphinSwimWithPlayer { .. }
            | GoalKind::WaterStroll { .. }
            | GoalKind::OfferFlower { .. }
            | GoalKind::RandomLookAround { .. } => FLAG_MOVE | FLAG_LOOK,
            GoalKind::LeapAtTarget { .. } => FLAG_JUMP | FLAG_MOVE,
            GoalKind::LookAtPlayer { .. } | GoalKind::Beg { .. } => FLAG_LOOK,
            GoalKind::OwnerHurtByTarget { .. }
            | GoalKind::OwnerHurtTarget { .. }
            | GoalKind::HurtByTarget { .. }
            | GoalKind::NearestAttackablePlayer { .. }
            | GoalKind::NearestAttackableMob { .. } => FLAG_TARGET,
            // Vanilla concurrent goals without movement/look locks: Squid, BreakDoor, OpenDoor, RestrictSun.
            GoalKind::SquidRandom
            | GoalKind::SquidFlee { .. }
            | GoalKind::BreakDoor { .. }
            | GoalKind::OpenDoor { .. }
            | GoalKind::RestrictSun => 0,
        }
    }

    pub fn plugin_key(&self) -> &'static str {
        match self {
            GoalKind::Float => "float",
            GoalKind::MeleeAttack { .. } => "melee_attack",
            GoalKind::Panic { .. } => "panic",
            GoalKind::WaterAvoidingRandomStroll { .. } => "water_avoiding_random_stroll",
            GoalKind::SwimRandom { .. } => "swim_random",
            GoalKind::FlyRandom { .. } => "fly_random",
            GoalKind::LookAtPlayer { .. } => "look_at_player",
            GoalKind::RandomLookAround { .. } => "random_look_around",
            GoalKind::Tempt { .. } => "tempt",
            GoalKind::Breed { .. } => "breed",
            GoalKind::FollowParent { .. } => "follow_parent",
            GoalKind::AvoidEntity { .. } => "avoid_entity",
            GoalKind::LeapAtTarget { .. } => "leap_at_target",
            GoalKind::Swell => "swell",
            GoalKind::RangedBowAttack { .. } => "ranged_bow_attack",
            GoalKind::RangedCrossbowAttack { .. } => "ranged_crossbow_attack",
            GoalKind::SpearUse { .. } => "spear_use",
            GoalKind::RangedSpecialAttack { .. } => "ranged_attack",
            GoalKind::SitWhenOrderedTo => "sit_when_ordered_to",
            GoalKind::FollowOwner { .. } => "follow_owner",
            GoalKind::EatBlock { .. } => "eat_block",
            GoalKind::BreakDoor { .. } => "break_door",
            GoalKind::OpenDoor { .. } => "open_door",
            GoalKind::FleeSun { .. } => "flee_sun",
            GoalKind::RestrictSun => "restrict_sun",
            GoalKind::OfferFlower { .. } => "offer_flower",
            GoalKind::HurtByTarget { .. } => "hurt_by_target",
            GoalKind::NearestAttackablePlayer { .. } | GoalKind::NearestAttackableMob { .. } => "nearest_attackable_target",
            GoalKind::OwnerHurtByTarget { .. } => "owner_hurt_by_target",
            GoalKind::OwnerHurtTarget { .. } => "owner_hurt_target",
            GoalKind::SlimeHop { .. } => "slime_hop",
            GoalKind::SquidRandom => "squid_random",
            GoalKind::SquidFlee { .. } => "squid_flee",
            GoalKind::FollowFlockLeader { .. } => "follow_flock_leader",
            GoalKind::FollowCaravan { .. } => "follow_caravan",
            GoalKind::BreathAir => "breath_air",
            GoalKind::TrampleTurtleEgg { .. } => "trample_turtle_egg",
            GoalKind::RaidGarden { .. } => "raid_garden",
            GoalKind::Beg { .. } => "beg",
            GoalKind::CatLieOnBed { .. } => "cat_lie_on_bed",
            GoalKind::CatSitOnBlock { .. } => "cat_sit_on_block",
            GoalKind::DolphinSwimWithPlayer { .. } => "dolphin_swim_with_player",
            GoalKind::WaterStroll { .. } => "water_stroll",
        }
    }

    pub fn from_plugin_key(key: &str, speed: Option<f64>) -> Option<Self> {
        let spd = speed.unwrap_or(1.0);
        Some(match key {
            "float" => GoalKind::Float,
            "melee_attack" => GoalKind::MeleeAttack {
                speed_mod: spd,
                following_even_if_not_seen: true,
                pathed_pos: [0.0; 3],
                ticks_until_repath: 0,
                ticks_until_attack: 0,
            },
            "panic" => GoalKind::Panic { speed_mod: speed.unwrap_or(1.25), pos: [0; 3], active: false },
            "avoid_entity" => GoalKind::AvoidEntity {
                req_mask: 0,
                avoid_players: true,
                require_untamed: false,
                max_dist: 6.0,
                walk_speed: spd,
                sprint_speed: spd * 1.2,
                threat_pos: [0.0; 3],
                dest: [0; 3],
                active: false,
            },
            "tempt" => GoalKind::Tempt { speed_mod: spd, food_mask: u32::MAX, target_slot: None, calm_down: 0 },
            "random_stroll" | "water_avoiding_random_stroll" => GoalKind::WaterAvoidingRandomStroll {
                speed_mod: spd,
                interval: 120,
                wanted: [0; 3],
            },
            "look_at_player" => GoalKind::LookAtPlayer {
                look_distance: 8.0,
                probability: 0.02,
                target_slot: None,
                look_time: 0,
            },
            "random_look_around" => GoalKind::RandomLookAround { rel_x: 0.0, rel_z: 0.0, look_time: 0 },
            "breed" => GoalKind::Breed { speed_mod: spd, partner_eid: None, love_time: 0 },
            "follow_parent" => GoalKind::FollowParent { speed_mod: speed.unwrap_or(1.1), parent_eid: None, recalc_ticks: 0 },
            "leap_at_target" => GoalKind::LeapAtTarget { yd: 0.4 },
            "swell" => GoalKind::Swell,
            "ranged_attack" => GoalKind::RangedSpecialAttack { kind: SpecialRangedKind::SnowGolem, cooldown: 20, step: 0, charge: 0 },
            "ranged_bow_attack" => GoalKind::RangedBowAttack {
                speed_mod: spd,
                attack_radius_sq: 225.0,
                attack_time: -1,
                see_time: 0,
                strafing_cw: false,
                strafing_back: false,
                strafing_time: -1,
                pull_ticks: 0,
            },
            "ranged_crossbow_attack" => GoalKind::RangedCrossbowAttack {
                speed_mod: spd,
                attack_radius_sq: 256.0,
                state: CrossbowState::Uncharged,
                charge_ticks: 0,
                attack_delay: 0,
                see_time: 0,
            },
            "sit_when_ordered_to" => GoalKind::SitWhenOrderedTo,
            "follow_owner" => GoalKind::FollowOwner { speed_mod: spd, start_dist_sq: 100.0, stop_dist_sq: 4.0, recalc_ticks: 0 },
            "eat_block" => GoalKind::EatBlock { eat_ticks: 0 },
            "break_door" => GoalKind::BreakDoor { break_time: 0, max_break_time: 240, door_pos: None, min_difficulty: 3 },
            "open_door" => GoalKind::OpenDoor { close_door: true, forget_time: 0, door_pos: None },
            "flee_sun" => GoalKind::FleeSun { speed_mod: spd, pos: [0; 3] },
            "restrict_sun" => GoalKind::RestrictSun,
            "offer_flower" => GoalKind::OfferFlower { tick: 0, target_eid: None },
            "hurt_by_target" => GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 },
            "nearest_attackable_target" => GoalKind::NearestAttackablePlayer {
                random_interval: 10,
                must_see: true,
                unseen_ticks: 0,
                spider_day_check: false,
                stare_only: false,
            },
            "owner_hurt_by_target" => GoalKind::OwnerHurtByTarget { timestamp: 0 },
            "owner_hurt_target" => GoalKind::OwnerHurtTarget { timestamp: 0 },
            _ => return None,
        })
    }

    #[inline]
    pub const fn requires_update_every_tick(&self) -> bool {
        matches!(
            self,
            GoalKind::Float
                | GoalKind::Swell
                | GoalKind::EatBlock { .. }
                | GoalKind::MeleeAttack { .. }
                | GoalKind::RangedBowAttack { .. }
                | GoalKind::RangedCrossbowAttack { .. }
                | GoalKind::SpearUse { .. }
                | GoalKind::RangedSpecialAttack { .. }
                | GoalKind::SlimeHop { .. }
                | GoalKind::SwimRandom { .. }
                | GoalKind::SquidFlee { .. }
                | GoalKind::FlyRandom { .. }
                | GoalKind::BreakDoor { .. }
                | GoalKind::OpenDoor { .. }
                | GoalKind::OfferFlower { .. }
        )
    }
}

#[derive(Clone, Debug)]
pub struct GoalSlot {
    pub priority: u8,
    pub running: bool,
    pub kind: GoalKind,
}

#[derive(Clone, Debug)]
pub struct GoalSelector<const N: usize> {
    pub slots: [Option<GoalSlot>; N],
    pub len: usize,
    pub locked_flags: [u8; 4],
    pub disabled_flags: u8,
}

impl<const N: usize> Default for GoalSelector<N> {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            len: 0,
            locked_flags: [u8::MAX; 4],
            disabled_flags: 0,
        }
    }
}

impl<const N: usize> GoalSelector<N> {
    pub fn add(&mut self, priority: u8, kind: GoalKind) {
        if self.len < N {
            self.slots[self.len] = Some(GoalSlot { priority, running: false, kind });
            self.len += 1;
        }
    }

    pub fn clear(&mut self) {
        for s in &mut self.slots {
            *s = None;
        }
        self.len = 0;
        self.locked_flags = [u8::MAX; 4];
    }

    pub fn remove_by_key(&mut self, key: &str) {
        let mut write = 0usize;
        let mut remap = [u8::MAX; N];
        for read in 0..self.len {
            let matches = self.slots[read].as_ref().is_some_and(|s| s.kind.plugin_key() == key);
            if matches {
                self.slots[read] = None;
            } else {
                if write != read {
                    self.slots[write] = self.slots[read].take();
                }
                remap[read] = write as u8;
                write += 1;
            }
        }
        self.len = write;
        for owner in &mut self.locked_flags {
            if *owner != u8::MAX && (*owner as usize) < N {
                *owner = remap[*owner as usize];
            }
        }
    }

    pub fn add_from_key(&mut self, priority: u8, key: &str, speed: Option<f64>) -> bool {
        if let Some(kind) = GoalKind::from_plugin_key(key, speed) {
            self.add(priority, kind);
            true
        } else {
            false
        }
    }

    #[inline]
    pub(super) fn can_replace_all_flags(&self, slot_idx: usize, flags: u8, priority: u8) -> bool {
        for bit in 0..4 {
            if (flags & (1 << bit)) != 0 {
                let owner = self.locked_flags[bit];
                if owner != u8::MAX && owner as usize != slot_idx {
                    if let Some(other) = &self.slots[owner as usize] {
                        if priority >= other.priority {
                            return false;
                        }
                    }
                }
            }
        }
        true
    }
}

/// Mutable mob snapshot passed cleanly into goal evaluation.
pub struct GoalMob<'a> {
    pub eid: i32,
    pub ty: u16,
    pub dim: DimensionId,
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub width: f32,
    pub on_ground: bool,
    pub in_water: bool,
    pub in_lava: bool,
    pub is_baby: bool,
    pub in_love: i32,
    pub tamed: bool,
    pub sitting: bool,
    pub owner_uuid: Option<Uuid>,
    pub fire_ticks: i16,
    pub difficulty: u8,
    pub sky_darken: u8,
    pub no_action_time: i32,
    pub mob_name: &'static str,
    pub slime_size: u8,
    pub weapon_dmg_bonus: f32,
    pub bow_power_bonus: f32,
    pub has_bow: bool,
    pub has_crossbow: bool,
    pub has_trident: bool,
    pub prof: &'static MobProfile,
    pub rng: &'a mut u64,
    pub vel: &'a mut [f64; 3],
    pub y_rot: &'a mut f32,
    pub jumping: &'a mut bool,
    pub squid_swim_vec: &'a mut [f32; 3],
    pub target: &'a mut Option<MobTarget>,
    pub last_hurt_by: Option<MobTarget>,
    pub last_hurt_timestamp: i32,
    pub swell_dir: &'a mut i8,
    pub panic_ticks: &'a mut i32,
    pub shulker_peek: &'a mut u8,
    pub guardian_attack_target: &'a mut i32,
    pub guardian_stroll_trigger: &'a mut bool,
    pub entity_event_out: &'a mut Option<i8>,
    pub move_ctrl: &'a mut MoveControl,
    pub look_ctrl: &'a mut LookControl,
    pub nav: &'a mut PathNavigation,
    pub attack_player_out: &'a mut Option<(usize, f32)>,
    pub attack_mob_out: &'a mut Option<(i32, f32, f32)>,
    pub shot_out: &'a mut Option<ProjectileShot>,
    pub eat_block_out: &'a mut Option<([i32; 3], u8)>,
    pub eat_start_out: &'a mut bool,
    pub teleport_out: &'a mut Option<[f64; 3]>,
    pub trample_egg_out: &'a mut Option<[i32; 3]>,
    pub alert_others_out: &'a mut Option<(u64, MobTarget)>,
    pub ghast_explosion_power: u8,
    pub blaze_height_offset: f32,
    pub blaze_charged_out: &'a mut Option<bool>,
    pub ghast_charging_out: &'a mut Option<bool>,
    pub crossbow_charging_out: &'a mut Option<bool>,
    pub level_event_out: &'a mut Option<(i32, [i32; 3], i32)>,
}

pub fn register_default_goals(ty: u16, p: &MobProfile) -> (GoalSelector<10>, GoalSelector<4>) {
    let mut g: GoalSelector<10> = GoalSelector::default();
    let mut t: GoalSelector<4> = GoalSelector::default();
    let mob_name = rine_data::get().entities.list.get(ty as usize).map_or("", |e| e.name.as_str());

    let melee = |speed: f64, unseen: bool| GoalKind::MeleeAttack {
        speed_mod: speed,
        following_even_if_not_seen: unseen,
        pathed_pos: [0.0; 3],
        ticks_until_repath: 0,
        ticks_until_attack: 0,
    };
    let stroll = |speed: f64| GoalKind::WaterAvoidingRandomStroll {
        speed_mod: speed,
        interval: 120,
        wanted: [0; 3],
    };
    let look_p = |d: f32| GoalKind::LookAtPlayer {
        look_distance: d,
        probability: 0.02,
        target_slot: None,
        look_time: 0,
    };
    let look_r = || GoalKind::RandomLookAround {
        rel_x: 0.0,
        rel_z: 0.0,
        look_time: 0,
    };
    let avoid = |req_mask: u64, avoid_players: bool, require_untamed: bool, max_dist: f32, ws: f64, ss: f64| GoalKind::AvoidEntity {
        req_mask,
        avoid_players,
        require_untamed,
        max_dist,
        walk_speed: ws,
        sprint_speed: ss,
        threat_pos: [0.0; 3],
        dest: [0; 3],
        active: false,
    };
    let breed = |speed: f64| GoalKind::Breed { speed_mod: speed, partner_eid: None, love_time: 0 };
    let follow_parent = |speed: f64| GoalKind::FollowParent { speed_mod: speed, parent_eid: None, recalc_ticks: 0 };
    let follow_owner = |speed: f64, start_d: f64, stop_d: f64| GoalKind::FollowOwner {
        speed_mod: speed,
        start_dist_sq: start_d * start_d,
        stop_dist_sq: stop_d * stop_d,
        recalc_ticks: 0,
    };
    let special = |kind: SpecialRangedKind| GoalKind::RangedSpecialAttack {
        kind,
        cooldown: 20,
        step: 0,
        charge: 0,
    };
    let nearest_p = |must_see: bool, spider_day: bool, stare_only: bool| GoalKind::NearestAttackablePlayer {
        random_interval: 10,
        must_see,
        unseen_ticks: 0,
        spider_day_check: spider_day,
        stare_only,
    };
    let nearest_m = |req_mask: u64, forbid_mask: u64, must_see: bool| GoalKind::NearestAttackableMob {
        req_mask,
        forbid_mask,
        require_untamed: false,
        random_interval: 10,
        must_see,
        unseen_ticks: 0,
    };
    let nearest_m_untamed = |req_mask: u64, forbid_mask: u64, must_see: bool| GoalKind::NearestAttackableMob {
        req_mask,
        forbid_mask,
        require_untamed: true,
        random_interval: 10,
        must_see,
        unseen_ticks: 0,
    };

    match p.archetype {
        MobArchetype::PassiveAnimal | MobArchetype::Chicken | MobArchetype::CopperGolem => {
            if mob_name == "rabbit" {
                g.add(1, GoalKind::Float);
                g.add(1, GoalKind::Panic { speed_mod: 2.2, pos: [0; 3], active: false });
                g.add(2, breed(0.8));
                g.add(3, GoalKind::Tempt { speed_mod: 1.0, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
                g.add(4, avoid(0, true, false, 8.0, 2.2, 2.2));
                g.add(4, avoid(ROLE_WOLF, false, false, 10.0, 2.2, 2.2));
                g.add(4, avoid(ROLE_MONSTER, false, false, 4.0, 2.2, 2.2));
                g.add(5, GoalKind::RaidGarden { cooldown: 0, target: None });
                g.add(6, stroll(0.6));
                g.add(11, look_p(10.0));
            } else {
                g.add(0, GoalKind::Float);
                if mob_name == "panda" {
                    g.add(1, melee(1.2, true));
                    t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_PANDA });
                } else {
                    g.add(1, GoalKind::Panic { speed_mod: if mob_name == "chicken" { 1.4 } else if mob_name == "armadillo" { 2.0 } else { 1.25 }, pos: [0; 3], active: false });
                }
                let can_breed = p.archetype != MobArchetype::CopperGolem
                    && !matches!(mob_name, "mule" | "skeleton_horse" | "zombie_horse" | "camel_husk");
                if can_breed {
                    g.add(2, breed(1.0));
                }
                if p.tempt_food_mask != 0 {
                    let tspd = match mob_name {
                        "chicken" | "panda" => 1.0,
                        "turtle" => 1.1,
                        "pig" => 1.2,
                        "strider" => 1.4,
                        _ => 1.25,
                    };
                    g.add(3, GoalKind::Tempt { speed_mod: tspd, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
                }
                if can_breed && mob_name != "turtle" {
                    let fspd = match mob_name {
                        "horse" | "donkey" | "strider" | "camel" => 1.0,
                        "pig" | "chicken" => 1.1,
                        _ => 1.25,
                    };
                    g.add(4, follow_parent(fspd));
                }
                if p.archetype == MobArchetype::CopperGolem {
                    g.add(1, GoalKind::OpenDoor { close_door: true, forget_time: 0, door_pos: None });
                }
                g.add(6, stroll(p.stroll_speed_mod as f64));
                g.add(7, look_p(6.0));
                g.add(8, look_r());
            }
        }
        MobArchetype::Sheep => {
            g.add(0, GoalKind::Float);
            g.add(1, GoalKind::Panic { speed_mod: 1.25, pos: [0; 3], active: false });
            g.add(2, breed(1.0));
            g.add(3, GoalKind::Tempt { speed_mod: 1.1, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
            g.add(4, follow_parent(1.1));
            g.add(5, GoalKind::EatBlock { eat_ticks: 0 });
            g.add(6, stroll(1.0));
            g.add(7, look_p(6.0));
            g.add(8, look_r());
        }
        MobArchetype::Villager => {
            g.add(0, GoalKind::Float);
            if mob_name == "wandering_trader" {
                g.add(1, avoid(ROLE_ZOMBIE_GROUP | ROLE_RAIDER, false, false, 12.0, 0.5, 0.5));
                g.add(1, avoid(ROLE_ZOGLIN, false, false, 10.0, 0.5, 0.5));
            } else {
                g.add(1, GoalKind::OpenDoor { close_door: true, forget_time: 0, door_pos: None });
                g.add(1, avoid(ROLE_ZOMBIE_GROUP | ROLE_ILLAGER, false, false, 8.0, 0.5, 0.7));
            }
            g.add(2, GoalKind::Panic { speed_mod: 0.5, pos: [0; 3], active: false });
            g.add(6, stroll(p.stroll_speed_mod as f64));
            g.add(7, look_p(8.0));
            g.add(8, look_r());
        }
        MobArchetype::IronGolem => {
            g.add(1, melee(1.0, true));
            g.add(5, GoalKind::OfferFlower { tick: 0, target_eid: None });
            g.add(6, stroll(0.6));
            g.add(7, look_p(6.0));
            g.add(8, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_IRON_GOLEM });
            t.add(2, nearest_m(ROLE_MONSTER, ROLE_CREEPER, false));
        }
        MobArchetype::SnowGolem => {
            g.add(1, special(SpecialRangedKind::SnowGolem));
            g.add(2, stroll(1.0));
            g.add(3, look_p(6.0));
            g.add(4, look_r());
            t.add(1, nearest_m(ROLE_MONSTER, 0, true));
        }
        MobArchetype::Wolf => {
            g.add(1, GoalKind::Float);
            g.add(2, GoalKind::SitWhenOrderedTo);
            g.add(3, avoid(ROLE_LLAMA, false, false, 24.0, 1.5, 1.5));
            g.add(4, GoalKind::LeapAtTarget { yd: 0.4 });
            g.add(5, melee(1.0, true));
            g.add(6, follow_owner(1.0, 10.0, 2.0));
            g.add(7, breed(1.0));
            g.add(8, stroll(1.0));
            g.add(9, GoalKind::Beg { look_dist: 8.0, look_time: 0, target_slot: None });
            g.add(10, look_p(8.0));
            t.add(1, GoalKind::OwnerHurtByTarget { timestamp: 0 });
            t.add(2, GoalKind::OwnerHurtTarget { timestamp: 0 });
            t.add(3, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_WOLF });
            t.add(5, nearest_m_untamed(ROLE_SHEEP | ROLE_RABBIT | ROLE_FOX, ROLE_TAMED, false));
            t.add(7, nearest_m(ROLE_SKELETON_GROUP, 0, false));
        }
        MobArchetype::CatOcelot => {
            g.add(1, GoalKind::Float);
            if mob_name == "cat" {
                g.add(2, GoalKind::SitWhenOrderedTo);
            }
            g.add(3, avoid(0, true, mob_name == "cat", 16.0, 0.8, 1.33));
            if p.tempt_food_mask != 0 {
                g.add(4, GoalKind::Tempt { speed_mod: 0.6, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
            }
            if mob_name == "cat" {
                g.add(5, GoalKind::CatLieOnBed { speed_mod: 1.1, bed_pos: None, cooldown: 0 });
                g.add(6, follow_owner(1.0, 10.0, 5.0));
                g.add(7, GoalKind::CatSitOnBlock { speed_mod: 0.8, target_pos: None, cooldown: 0 });
            } else {
                g.add(7, GoalKind::LeapAtTarget { yd: 0.3 });
            }
            g.add(8, melee(1.0, true));
            g.add(9, breed(0.8));
            g.add(10, stroll(0.8));
            if mob_name == "cat" {
                t.add(1, nearest_m_untamed(ROLE_RABBIT, 0, false));
            } else {
                t.add(1, nearest_m(ROLE_CHICKEN, 0, false));
            }
        }
        MobArchetype::Fox => {
            g.add(0, GoalKind::Float);
            g.add(1, avoid(0, true, false, 16.0, 1.6, 1.4));
            g.add(2, avoid(ROLE_POLAR_BEAR, false, false, 16.0, 1.6, 1.4));
            g.add(2, avoid(ROLE_WOLF, false, false, 8.0, 1.6, 1.4));
            g.add(3, breed(1.0));
            g.add(4, GoalKind::LeapAtTarget { yd: 0.4 });
            g.add(5, melee(1.2, true));
            g.add(6, follow_parent(1.25));
            g.add(7, stroll(1.0));
            g.add(8, look_p(8.0));
            t.add(1, nearest_m(ROLE_CHICKEN | ROLE_RABBIT | ROLE_TURTLE, 0, false));
        }
        MobArchetype::PolarBear => {
            g.add(0, GoalKind::Float);
            g.add(1, melee(1.25, true));
            g.add(4, follow_parent(1.25));
            g.add(5, stroll(1.0));
            g.add(6, look_p(6.0));
            g.add(7, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_POLAR_BEAR });
            t.add(2, nearest_m(ROLE_FOX, 0, false));
        }
        MobArchetype::Llama => {
            g.add(0, GoalKind::Float);
            g.add(2, GoalKind::FollowCaravan { speed_mod: 2.1, caravan_head: None, dist_check_counter: 0 });
            g.add(3, special(SpecialRangedKind::Llama));
            g.add(3, GoalKind::Panic { speed_mod: 1.2, pos: [0; 3], active: false });
            g.add(4, breed(1.0));
            if p.tempt_food_mask != 0 {
                g.add(5, GoalKind::Tempt { speed_mod: 1.25, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
            }
            g.add(6, follow_parent(1.0));
            g.add(7, stroll(0.7));
            g.add(8, look_p(6.0));
            g.add(9, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            if mob_name == "trader_llama" {
                t.add(2, nearest_m(ROLE_ZOMBIE_GROUP | ROLE_RAIDER, ROLE_ZOMBIFIED_PIGLIN, true));
            } else {
                t.add(2, nearest_m(ROLE_WOLF, 0, true));
            }
        }
        MobArchetype::Frog => {
            g.add(1, GoalKind::Panic { speed_mod: 2.0, pos: [0; 3], active: false });
            g.add(2, breed(1.0));
            if p.tempt_food_mask != 0 {
                g.add(3, GoalKind::Tempt { speed_mod: 1.25, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
            }
            g.add(4, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
            g.add(5, stroll(1.0));
            g.add(7, look_p(8.0));
            g.add(8, look_r());
        }
        MobArchetype::Zombie => {
            g.add(1, GoalKind::BreakDoor { break_time: 0, max_break_time: 240, door_pos: None, min_difficulty: 3 });
            g.add(2, GoalKind::SpearUse {
                charge_speed: 1.0,
                reposition_speed: 1.0,
                approach_dist_sq: 100.0,
                in_range_radius_sq: 4.0,
                engage_time: -1,
                fleeing_time: -1,
                away_pos: None,
                done: false,
            });
            g.add(3, melee(1.0, false));
            g.add(4, GoalKind::TrampleTurtleEgg { cooldown: 0, target: None, trample_ticks: 0 });
            g.add(7, stroll(1.0));
            g.add(8, look_p(8.0));
            g.add(8, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_ZOMBIE_GROUP });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_VILLAGER | ROLE_IRON_GOLEM | ROLE_TURTLE, 0, true));
        }
        MobArchetype::ZombifiedPiglin => {
            g.add(2, melee(1.0, false));
            g.add(4, GoalKind::TrampleTurtleEgg { cooldown: 0, target: None, trample_ticks: 0 });
            g.add(7, stroll(1.0));
            g.add(8, look_p(8.0));
            g.add(8, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_ZOMBIFIED_PIGLIN });
        }
        MobArchetype::Piglin => {
            g.add(0, GoalKind::Float);
            g.add(1, GoalKind::OpenDoor { close_door: false, forget_time: 0, door_pos: None });
            g.add(1, avoid(ROLE_ZOMBIFIED_PIGLIN, false, false, 6.0, 1.0, 1.2));
            g.add(2, GoalKind::RangedCrossbowAttack {
                speed_mod: 1.0,
                attack_radius_sq: 64.0,
                state: CrossbowState::Uncharged,
                charge_ticks: 0,
                attack_delay: 0,
                see_time: 0,
            });
            g.add(3, melee(1.0, false));
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_PIGLIN });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_SKELETON_GROUP | ROLE_HOGLIN, 0, true));
        }
        MobArchetype::PiglinBrute => {
            g.add(0, GoalKind::Float);
            g.add(1, GoalKind::OpenDoor { close_door: false, forget_time: 0, door_pos: None });
            g.add(2, melee(1.0, false));
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_PIGLIN });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_SKELETON_GROUP, 0, true));
        }
        MobArchetype::Vindicator | MobArchetype::Ravager => {
            g.add(0, GoalKind::Float);
            if p.archetype == MobArchetype::Vindicator {
                g.add(1, GoalKind::BreakDoor { break_time: 0, max_break_time: 240, door_pos: None, min_difficulty: 2 });
                g.add(1, GoalKind::OpenDoor { close_door: false, forget_time: 0, door_pos: None });
            }
            g.add(2, melee(1.0, false));
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_RAIDER });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_VILLAGER | ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Hoglin => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(3, breed(1.0));
            g.add(4, follow_parent(1.0));
            g.add(6, stroll(p.stroll_speed_mod as f64));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_HOGLIN });
            t.add(2, nearest_p(true, false, false));
        }
        MobArchetype::Zoglin => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(6, stroll(p.stroll_speed_mod as f64));
            t.add(1, nearest_p(true, false, false));
            // Vanilla `Zoglin`: attacks all living entities EXCEPT creepers and other zoglins.
            t.add(2, nearest_m(ROLE_LIVING_ANY, ROLE_CREEPER | ROLE_ZOGLIN, true));
        }
        MobArchetype::Skeleton => {
            if mob_name != "parched" {
                g.add(2, GoalKind::RestrictSun);
                g.add(3, GoalKind::FleeSun { speed_mod: 1.0, pos: [0; 3] });
            }
            g.add(3, avoid(ROLE_WOLF, false, false, 6.0, 1.0, 1.2));
            g.add(4, GoalKind::RangedBowAttack {
                speed_mod: 1.0,
                attack_radius_sq: 225.0,
                attack_time: -1,
                see_time: 0,
                strafing_cw: false,
                strafing_back: false,
                strafing_time: -1,
                pull_ticks: -1,
            });
            g.add(5, stroll(1.0));
            g.add(6, look_p(8.0));
            g.add(6, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_IRON_GOLEM | ROLE_TURTLE, 0, true));
        }
        MobArchetype::WitherSkeleton => {
            g.add(2, avoid(ROLE_WOLF, false, false, 6.0, 1.0, 1.2));
            g.add(3, melee(1.2, false));
            g.add(5, stroll(1.0));
            g.add(6, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_PIGLIN | ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Creeper => {
            g.add(1, GoalKind::Float);
            g.add(2, GoalKind::Swell);
            g.add(3, avoid(ROLE_CAT_OCELOT, false, false, 6.0, 1.0, 1.2));
            g.add(4, melee(1.0, false));
            g.add(5, stroll(0.8));
            g.add(6, look_p(8.0));
            g.add(6, look_r());
            t.add(1, nearest_p(true, false, false));
            t.add(2, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
        }
        MobArchetype::Spider => {
            g.add(1, GoalKind::Float);
            // Vanilla 26.3: spiders and cave spiders flee from armadillos!
            g.add(2, avoid(ROLE_ARMADILLO, false, false, 6.0, 1.0, 1.2));
            g.add(3, GoalKind::LeapAtTarget { yd: 0.4 });
            g.add(4, melee(1.0, true));
            g.add(5, stroll(0.8));
            g.add(6, look_p(8.0));
            g.add(6, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, true, false));
            t.add(3, nearest_m(ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Enderman => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(7, stroll(1.0));
            g.add(8, look_p(8.0));
            g.add(8, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, false, true));
            t.add(3, nearest_m(ROLE_ENDERMITE, 0, true));
        }
        MobArchetype::Slime => {
            g.add(1, GoalKind::Float);
            g.add(2, GoalKind::SlimeHop { jump_delay: 10, target_yaw: 0.0, direction_timer: 0 });
            t.add(1, nearest_p(true, false, false));
            t.add(2, nearest_m(ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Witch => {
            g.add(1, GoalKind::Float);
            g.add(2, special(SpecialRangedKind::Witch));
            g.add(3, stroll(1.0));
            g.add(4, look_p(8.0));
            g.add(4, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, false, false));
        }
        MobArchetype::Pillager | MobArchetype::Illusioner => {
            g.add(0, GoalKind::Float);
            g.add(1, GoalKind::OpenDoor { close_door: false, forget_time: 0, door_pos: None });
            if p.archetype == MobArchetype::Pillager {
                g.add(3, GoalKind::RangedCrossbowAttack {
                    speed_mod: 1.0,
                    attack_radius_sq: 64.0,
                    state: CrossbowState::Uncharged,
                    charge_ticks: 0,
                    attack_delay: 0,
                    see_time: 0,
                });
            } else {
                g.add(3, GoalKind::RangedBowAttack {
                    speed_mod: 1.0,
                    attack_radius_sq: 225.0,
                    attack_time: -1,
                    see_time: 0,
                    strafing_cw: false,
                    strafing_back: false,
                    strafing_time: -1,
                    pull_ticks: -1,
                });
            }
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_ILLAGER });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_VILLAGER | ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Evoker => {
            g.add(0, GoalKind::Float);
            g.add(2, avoid(0, true, false, 8.0, 0.6, 1.0));
            g.add(3, special(SpecialRangedKind::Evoker));
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_ILLAGER });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_VILLAGER | ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Blaze => {
            g.add(2, special(SpecialRangedKind::Blaze));
            g.add(5, stroll(1.0));
            g.add(6, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, false, false));
        }
        MobArchetype::Ghast => {
            g.add(2, special(SpecialRangedKind::Ghast));
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: false });
            t.add(1, nearest_p(false, false, false));
        }
        MobArchetype::Phantom => {
            g.add(1, avoid(ROLE_CAT_OCELOT, false, false, 16.0, 1.0, 1.2));
            g.add(2, melee(1.2, true));
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: true });
            t.add(1, nearest_p(false, false, false));
        }
        MobArchetype::Breeze => {
            g.add(0, GoalKind::Float);
            g.add(2, special(SpecialRangedKind::Breeze));
            g.add(5, stroll(p.stroll_speed_mod as f64));
            g.add(6, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Vex => {
            g.add(2, melee(1.2, true));
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: false });
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(false, false, false));
        }
        MobArchetype::Shulker => {
            g.add(1, special(SpecialRangedKind::Shulker));
            g.add(2, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(true, false, false));
        }
        MobArchetype::Silverfish => {
            g.add(1, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(5, stroll(1.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_SILVERFISH });
            t.add(2, nearest_p(true, false, false));
        }
        MobArchetype::Guardian => {
            g.add(4, special(SpecialRangedKind::Guardian));
            g.add(7, GoalKind::WaterStroll {
                speed_mod: 1.0,
                interval: if mob_name == "elder_guardian" { 400 } else { 80 },
                wanted: [0; 3],
                force_trigger: false,
            });
            g.add(8, look_p(8.0));
            g.add(9, look_r());
            t.add(1, nearest_p(true, false, false));
            t.add(2, nearest_m(ROLE_GUARDIAN_PREY, 0, true));
        }
        MobArchetype::AquaticFish => {
            if matches!(mob_name, "cod" | "salmon" | "tropical_fish") {
                g.add(1, GoalKind::FollowFlockLeader { leader_eid: None, next_start_tick: 0, time_to_recalc: 0 });
            } else if mob_name == "tadpole" && p.tempt_food_mask != 0 {
                g.add(1, GoalKind::Tempt { speed_mod: 1.25, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
            }
            g.add(2, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
        }
        MobArchetype::AquaticSquid => {
            g.add(0, GoalKind::SquidRandom);
            g.add(1, GoalKind::SquidFlee { flee_ticks: 0 });
        }
        MobArchetype::AquaticSmart => {
            if mob_name == "dolphin" {
                g.add(0, GoalKind::BreathAir);
                g.add(2, GoalKind::DolphinSwimWithPlayer { target_slot: None });
                g.add(4, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
                g.add(5, look_p(6.0));
                g.add(5, look_r());
                g.add(6, melee(1.2, true));
                g.add(9, avoid(ROLE_GUARDIAN, false, false, 8.0, 1.0, 1.0));
                t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_DOLPHIN });
            } else if matches!(mob_name, "nautilus" | "zombie_nautilus") {
                if p.tempt_food_mask != 0 {
                    g.add(1, GoalKind::Tempt { speed_mod: 1.2, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
                }
                g.add(2, melee(1.2, true));
                g.add(5, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
                t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            } else {
                if mob_name == "axolotl" {
                    g.add(1, breed(1.0));
                    if p.tempt_food_mask != 0 {
                        g.add(2, GoalKind::Tempt { speed_mod: 1.25, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
                    }
                    g.add(4, follow_parent(1.25));
                }
                g.add(3, melee(1.2, true));
                g.add(5, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
                if mob_name == "axolotl" {
                    g.add(6, stroll(1.0));
                }
                t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
                t.add(2, nearest_m(ROLE_AQUATIC_PREY | ROLE_DROWNED_GUARDIAN, 0, true));
            }
        }
        MobArchetype::FlyingPassive => {
            if p.attack_damage > 0.0 && (p.role_mask & ROLE_BEE) != 0 {
                g.add(2, melee(1.2, true));
                g.add(2, breed(1.0));
                g.add(3, GoalKind::Tempt { speed_mod: 1.25, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
                g.add(5, follow_parent(1.25));
                t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_BEE });
            } else if mob_name == "parrot" {
                g.add(1, GoalKind::SitWhenOrderedTo);
                g.add(2, follow_owner(1.0, 5.0, 1.0));
                g.add(3, look_p(8.0));
            } else if mob_name == "happy_ghast" {
                if p.tempt_food_mask != 0 {
                    g.add(2, GoalKind::Tempt { speed_mod: 1.25, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
                }
                g.add(4, look_p(12.0));
            }
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: false });
        }
        MobArchetype::Warden => {
            g.add(0, GoalKind::Float);
            g.add(2, special(SpecialRangedKind::Warden));
            g.add(3, melee(1.2, true));
            g.add(6, stroll(p.stroll_speed_mod as f64));
            // Vanilla `Warden`: blind — targets are driven strictly by `WardenState` anger/vibration sensing, not sight.
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
        }
        MobArchetype::Creaking => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(6, stroll(p.stroll_speed_mod as f64));
            t.add(1, nearest_p(true, false, false));
        }
        MobArchetype::WitherBoss => {
            g.add(2, special(SpecialRangedKind::Wither));
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: true });
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(false, false, false));
            t.add(3, nearest_m(ROLE_NON_UNDEAD, 0, false));
        }
        MobArchetype::EnderDragon => {
            g.add(2, special(SpecialRangedKind::EnderDragon));
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: true });
            t.add(1, nearest_p(false, false, false));
        }
        MobArchetype::Giant => {}
    }

    (g, t)
}
