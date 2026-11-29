//! Zero-allocation vanilla 26.3 `GoalSelector` and all farm, combat, and boss goals.

use super::control::{LookControl, MoveControl, PathNavigation};
use super::mobs::{
    next_f32, next_f64, next_int, MobArchetype, MobProfile, ROLE_AQUATIC_PREY, ROLE_BEE,
    ROLE_CAT_OCELOT, ROLE_CHICKEN, ROLE_CREEPER, ROLE_DROWNED_GUARDIAN, ROLE_ENDERMITE, ROLE_FOX,
    ROLE_HOGLIN, ROLE_ILLAGER, ROLE_IRON_GOLEM, ROLE_LIVING_ANY, ROLE_MONSTER, ROLE_NON_UNDEAD,
    ROLE_PIGLIN, ROLE_RABBIT, ROLE_SHEEP, ROLE_SILVERFISH, ROLE_SKELETON_GROUP, ROLE_SMALL_SLIME,
    ROLE_TURTLE, ROLE_VILLAGER, ROLE_WOLF, ROLE_ZOMBIE_GROUP, ROLE_ZOMBIFIED_PIGLIN,
};
use super::path_type::{get_path_type_static, BlockLookup};
pub use super::sense::{
    dist_sq, edible_grass_lut, has_line_of_sight, is_being_stared_at, land_random_pos,
    pos_away_from, tempt_food_mask, turtle_egg_block_id, MobTarget, PlayerIndex, ProjectileShot,
    SpecialRangedKind, TargetSnap,
};
use super::spatial::MobSpatialGrid;
use rine_world::{MAX_Y, MIN_Y};

pub const FLAG_MOVE: u8 = 1 << 0;
pub const FLAG_LOOK: u8 = 1 << 1;
pub const FLAG_JUMP: u8 = 1 << 2;
pub const FLAG_TARGET: u8 = 1 << 3;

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
    FlyRandom {
        target: [f64; 3],
        timer: i32,
        high_orbit: bool,
    },
    Tempt {
        speed_mod: f64,
        food_mask: u8,
        target_slot: Option<usize>,
        calm_down: i32,
    },
    WaterAvoidingRandomStroll {
        speed_mod: f64,
        interval: i32,
        wanted: [i32; 3],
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
        random_interval: i32,
        must_see: bool,
        unseen_ticks: i32,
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
            | GoalKind::TrampleTurtleEgg { .. }
            | GoalKind::WaterAvoidingRandomStroll { .. }
            | GoalKind::SwimRandom { .. }
            | GoalKind::FlyRandom { .. } => FLAG_MOVE,
            GoalKind::EatBlock { .. } => FLAG_MOVE | FLAG_LOOK | FLAG_JUMP,
            GoalKind::MeleeAttack { .. }
            | GoalKind::RangedBowAttack { .. }
            | GoalKind::RangedSpecialAttack { .. }
            | GoalKind::SlimeHop { .. }
            | GoalKind::Tempt { .. }
            | GoalKind::RandomLookAround { .. } => FLAG_MOVE | FLAG_LOOK,
            GoalKind::LeapAtTarget { .. } => FLAG_JUMP | FLAG_MOVE,
            GoalKind::LookAtPlayer { .. } => FLAG_LOOK,
            GoalKind::HurtByTarget { .. }
            | GoalKind::NearestAttackablePlayer { .. }
            | GoalKind::NearestAttackableMob { .. } => FLAG_TARGET,
        }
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
                | GoalKind::RangedSpecialAttack { .. }
                | GoalKind::SlimeHop { .. }
                | GoalKind::SwimRandom { .. }
                | GoalKind::FlyRandom { .. }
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
}

impl<const N: usize> Default for GoalSelector<N> {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
            len: 0,
            locked_flags: [u8::MAX; 4],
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

    #[inline]
    fn can_replace_all_flags(&self, slot_idx: usize, flags: u8, priority: u8) -> bool {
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
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub width: f32,
    pub on_ground: bool,
    pub in_water: bool,
    pub in_lava: bool,
    pub is_baby: bool,
    pub fire_ticks: i16,
    pub difficulty: u8,
    pub prof: &'static MobProfile,
    pub rng: &'a mut u64,
    pub vel: &'a mut [f64; 3],
    pub y_rot: &'a mut f32,
    pub jumping: &'a mut bool,
    pub target: &'a mut Option<MobTarget>,
    pub last_hurt_by: Option<MobTarget>,
    pub last_hurt_timestamp: i32,
    pub swell_dir: &'a mut i8,
    pub panic_ticks: &'a mut i32,
    pub shulker_peek: &'a mut u8,
    pub move_ctrl: &'a mut MoveControl,
    pub look_ctrl: &'a mut LookControl,
    pub nav: &'a mut PathNavigation,
    pub attack_player_out: &'a mut Option<(usize, f32)>,
    pub attack_mob_out: &'a mut Option<(i32, f32, f32)>,
    pub shot_out: &'a mut Option<ProjectileShot>,
    pub eat_block_out: &'a mut Option<([i32; 3], u8)>,
    pub trample_egg_out: &'a mut Option<[i32; 3]>,
    pub alert_others_out: &'a mut Option<(u64, MobTarget)>,
}

impl GoalMob<'_> {
    #[inline]
    fn resolve_target(&self, players: &PlayerIndex, mobs: &MobSpatialGrid) -> Option<TargetSnap> {
        match (*self.target)? {
            MobTarget::Player(slot) => {
                let p = players.by_slot(slot)?;
                if p.dead || p.gamemode == 1 || p.gamemode == 3 {
                    return None;
                }
                Some(TargetSnap {
                    pos: p.pos,
                    eye_y: p.eye_y,
                    width: p.width,
                })
            }
            MobTarget::Mob(eid) => {
                let s = mobs.by_eid(eid)?;
                Some(TargetSnap {
                    pos: s.pos,
                    eye_y: s.eye_y,
                    width: s.hw * 2.0,
                })
            }
        }
    }
}

pub fn register_default_goals(_ty: u16, p: &MobProfile) -> (GoalSelector<10>, GoalSelector<4>) {
    let mut g: GoalSelector<10> = GoalSelector::default();
    let mut t: GoalSelector<4> = GoalSelector::default();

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
    let avoid = |req_mask: u64, avoid_players: bool, max_dist: f32, ws: f64, ss: f64| GoalKind::AvoidEntity {
        req_mask,
        avoid_players,
        max_dist,
        walk_speed: ws,
        sprint_speed: ss,
        threat_pos: [0.0; 3],
        dest: [0; 3],
        active: false,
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
        random_interval: 10,
        must_see,
        unseen_ticks: 0,
    };

    match p.archetype {
        MobArchetype::PassiveAnimal | MobArchetype::Chicken | MobArchetype::CopperGolem => {
            g.add(0, GoalKind::Float);
            g.add(1, GoalKind::Panic { speed_mod: 1.25, pos: [0; 3], active: false });
            if p.tempt_food_mask != 0 {
                g.add(3, GoalKind::Tempt { speed_mod: 1.25, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
            }
            g.add(6, stroll(p.stroll_speed_mod as f64));
            g.add(7, look_p(6.0));
            g.add(8, look_r());
        }
        MobArchetype::Sheep => {
            g.add(0, GoalKind::Float);
            g.add(1, GoalKind::Panic { speed_mod: 1.25, pos: [0; 3], active: false });
            g.add(3, GoalKind::Tempt { speed_mod: 1.1, food_mask: p.tempt_food_mask, target_slot: None, calm_down: 0 });
            g.add(5, GoalKind::EatBlock { eat_ticks: 0 });
            g.add(6, stroll(1.0));
            g.add(7, look_p(6.0));
            g.add(8, look_r());
        }
        MobArchetype::Villager => {
            g.add(0, GoalKind::Float);
            g.add(1, avoid(ROLE_ZOMBIE_GROUP | ROLE_ILLAGER, false, 8.0, 0.5, 0.7));
            g.add(2, GoalKind::Panic { speed_mod: 0.7, pos: [0; 3], active: false });
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            g.add(8, look_r());
        }
        MobArchetype::IronGolem => {
            g.add(1, melee(1.0, true));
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
            g.add(4, GoalKind::LeapAtTarget { yd: 0.4 });
            g.add(5, melee(1.0, true));
            g.add(8, stroll(1.0));
            g.add(9, look_p(8.0));
            g.add(9, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_WOLF });
            t.add(2, nearest_m(ROLE_SHEEP | ROLE_RABBIT | ROLE_SKELETON_GROUP, 0, false));
        }
        MobArchetype::CatOcelot => {
            g.add(1, GoalKind::Float);
            g.add(2, avoid(0, true, 16.0, 0.8, 1.33));
            g.add(4, GoalKind::LeapAtTarget { yd: 0.3 });
            g.add(5, melee(1.0, true));
            g.add(8, stroll(0.8));
            g.add(9, look_p(10.0));
            t.add(1, nearest_m(ROLE_RABBIT | ROLE_CHICKEN, 0, false));
        }
        MobArchetype::Fox => {
            g.add(0, GoalKind::Float);
            g.add(1, avoid(0, true, 16.0, 1.6, 1.4));
            g.add(3, GoalKind::LeapAtTarget { yd: 0.4 });
            g.add(4, melee(1.2, true));
            g.add(6, stroll(1.0));
            g.add(7, look_p(8.0));
            t.add(1, nearest_m(ROLE_CHICKEN | ROLE_RABBIT, 0, false));
        }
        MobArchetype::PolarBear => {
            g.add(0, GoalKind::Float);
            g.add(1, melee(1.25, true));
            g.add(5, stroll(1.0));
            g.add(6, look_p(6.0));
            g.add(7, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_m(ROLE_FOX, 0, false));
        }
        MobArchetype::Llama => {
            g.add(0, GoalKind::Float);
            g.add(2, special(SpecialRangedKind::Llama));
            g.add(3, GoalKind::Panic { speed_mod: 1.2, pos: [0; 3], active: false });
            g.add(6, stroll(0.7));
            g.add(7, look_p(6.0));
            g.add(8, look_r());
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_m(ROLE_WOLF, 0, true));
        }
        MobArchetype::Frog => {
            g.add(1, melee(1.2, true));
            g.add(5, stroll(1.0));
            g.add(7, look_p(8.0));
            g.add(8, look_r());
            t.add(1, nearest_m(ROLE_SMALL_SLIME, 0, true));
        }
        MobArchetype::Zombie => {
            g.add(2, melee(1.0, false));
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
            // Neutral by default! Alerts all nearby zombified piglins when hurt.
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_ZOMBIFIED_PIGLIN });
        }
        MobArchetype::Piglin => {
            g.add(0, GoalKind::Float);
            g.add(1, avoid(ROLE_ZOMBIFIED_PIGLIN, false, 6.0, 1.0, 1.2));
            g.add(3, melee(1.0, false));
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_PIGLIN });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_SKELETON_GROUP | ROLE_HOGLIN, 0, true));
        }
        MobArchetype::PiglinBrute | MobArchetype::Vindicator | MobArchetype::Ravager => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_ILLAGER });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_VILLAGER | ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Hoglin => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_HOGLIN });
            t.add(2, nearest_p(true, false, false));
        }
        MobArchetype::Zoglin => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(6, stroll(0.6));
            t.add(1, nearest_p(true, false, false));
            t.add(2, nearest_m(ROLE_LIVING_ANY, ROLE_CREEPER, true));
        }
        MobArchetype::Skeleton => {
            g.add(2, avoid(ROLE_WOLF, false, 6.0, 1.0, 1.2));
            g.add(3, GoalKind::FleeSun { speed_mod: 1.0, pos: [0; 3] });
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
            g.add(2, avoid(ROLE_WOLF, false, 6.0, 1.0, 1.2));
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
            g.add(3, avoid(ROLE_CAT_OCELOT, false, 6.0, 1.0, 1.2));
            g.add(4, melee(1.0, false));
            g.add(5, stroll(0.8));
            g.add(6, look_p(8.0));
            g.add(6, look_r());
            t.add(1, nearest_p(true, false, false));
            t.add(2, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
        }
        MobArchetype::Spider => {
            g.add(1, GoalKind::Float);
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
            t.add(2, nearest_p(true, false, true)); // Stare aggro!
            t.add(3, nearest_m(ROLE_ENDERMITE, 0, true)); // Enderman farm core!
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
            g.add(6, stroll(0.6));
            g.add(7, look_p(8.0));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_ILLAGER });
            t.add(2, nearest_p(true, false, false));
            t.add(3, nearest_m(ROLE_VILLAGER | ROLE_IRON_GOLEM, 0, true));
        }
        MobArchetype::Evoker => {
            g.add(0, GoalKind::Float);
            g.add(2, avoid(0, true, 8.0, 0.6, 1.0));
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
            g.add(1, avoid(ROLE_CAT_OCELOT, false, 16.0, 1.0, 1.2));
            g.add(2, melee(1.2, true));
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: true });
            t.add(1, nearest_p(false, false, false));
        }
        MobArchetype::Breeze => {
            g.add(0, GoalKind::Float);
            g.add(2, special(SpecialRangedKind::Breeze));
            g.add(5, stroll(1.0));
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
            g.add(2, special(SpecialRangedKind::Guardian));
            g.add(5, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
            t.add(1, nearest_p(true, false, false));
            t.add(2, nearest_m(ROLE_AQUATIC_PREY, 0, true));
        }
        MobArchetype::AquaticFish | MobArchetype::AquaticSquid => {
            g.add(2, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
        }
        MobArchetype::AquaticSmart => {
            g.add(2, melee(1.2, true));
            g.add(5, GoalKind::SwimRandom { dir: [0.0; 3], timer: 0 });
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_m(ROLE_AQUATIC_PREY | ROLE_DROWNED_GUARDIAN, 0, true));
        }
        MobArchetype::FlyingPassive => {
            if p.attack_damage > 0.0 && (p.role_mask & ROLE_BEE) != 0 {
                g.add(2, melee(1.2, true));
                t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: ROLE_BEE });
            }
            g.add(5, GoalKind::FlyRandom { target: [0.0; 3], timer: 0, high_orbit: false });
        }
        MobArchetype::Warden => {
            g.add(0, GoalKind::Float);
            g.add(2, special(SpecialRangedKind::Warden));
            g.add(3, melee(1.2, true));
            g.add(6, stroll(0.6));
            t.add(1, GoalKind::HurtByTarget { last_timestamp: 0, alert_mask: 0 });
            t.add(2, nearest_p(false, false, false));
            t.add(3, nearest_m(ROLE_LIVING_ANY, ROLE_MONSTER, false));
        }
        MobArchetype::Creaking => {
            g.add(0, GoalKind::Float);
            g.add(2, melee(1.0, false));
            g.add(6, stroll(0.8));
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
        MobArchetype::Giant => {
            // Vanilla Giant has no goals by default.
        }
    }

    (g, t)
}

pub fn tick_selector<const N: usize, L: BlockLookup>(
    sel: &mut GoalSelector<N>,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    tick: u64,
    is_day: bool,
) {
    let full_eval = ((tick as i64 + mob.eid as i64) & 1) == 0;

    if full_eval {
        for i in 0..sel.len {
            let Some(slot) = sel.slots[i].as_mut() else { continue };
            if !slot.running {
                continue;
            }
            let flags = slot.kind.flags();
            let flag_locked_elsewhere = (0..4).any(|b| (flags & (1 << b)) != 0 && sel.locked_flags[b] != i as u8);
            if flag_locked_elsewhere || !can_continue(&mut slot.kind, mob, lookup, players, mobs, tick, is_day) {
                stop_goal(&mut slot.kind, mob);
                slot.running = false;
                for b in 0..4 {
                    if sel.locked_flags[b] == i as u8 {
                        sel.locked_flags[b] = u8::MAX;
                    }
                }
            }
        }

        for i in 0..sel.len {
            let (flags, prio, already) = match &sel.slots[i] {
                Some(s) => (s.kind.flags(), s.priority, s.running),
                None => continue,
            };
            if already || !sel.can_replace_all_flags(i, flags, prio) {
                continue;
            }
            let can = match sel.slots[i].as_mut() {
                Some(s) => can_use(&mut s.kind, mob, lookup, players, mobs, tick, is_day),
                None => false,
            };
            if !can {
                continue;
            }
            for b in 0..4 {
                if (flags & (1 << b)) != 0 {
                    let prev = sel.locked_flags[b];
                    if prev != u8::MAX && (prev as usize) != i {
                        let pi = prev as usize;
                        if let Some(ps) = sel.slots[pi].as_mut() {
                            if ps.running {
                                stop_goal(&mut ps.kind, mob);
                                ps.running = false;
                            }
                        }
                        for lb in &mut sel.locked_flags {
                            if *lb == prev {
                                *lb = u8::MAX;
                            }
                        }
                    }
                    sel.locked_flags[b] = i as u8;
                }
            }
            if let Some(s) = sel.slots[i].as_mut() {
                start_goal(&mut s.kind, mob, players, mobs);
                s.running = true;
            }
        }

        for i in 0..sel.len {
            if let Some(s) = sel.slots[i].as_mut() {
                if s.running {
                    tick_goal(&mut s.kind, mob, lookup, players, mobs, tick);
                }
            }
        }
    } else {
        for i in 0..sel.len {
            if let Some(s) = sel.slots[i].as_mut() {
                if s.running && s.kind.requires_update_every_tick() {
                    tick_goal(&mut s.kind, mob, lookup, players, mobs, tick);
                }
            }
        }
    }
}

fn is_day_dark_enough<L: BlockLookup>(lookup: &mut L, pos: [f64; 3], is_day: bool) -> bool {
    if !is_day {
        return true;
    }
    let bx = pos[0].floor() as i32;
    let by = pos[1].floor() as i32;
    let bz = pos[2].floor() as i32;
    !lookup.can_see_sky(bx, by, bz)
}

fn can_use<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    tick: u64,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::Float => mob.in_water || mob.in_lava,
        GoalKind::Panic { pos, active, .. } => {
            let hurt_recently = mob.last_hurt_by.is_some() && (tick as i32 - mob.last_hurt_timestamp) < 100;
            if !hurt_recently && mob.fire_ticks <= 0 {
                return false;
            }
            if let Some(p) = land_random_pos(lookup, mob.rng, mob.pos, 5, 4, false) {
                *pos = p;
                *active = true;
                true
            } else {
                false
            }
        }
        GoalKind::AvoidEntity { req_mask, avoid_players, max_dist, threat_pos, dest, active, .. } => {
            let found = if *avoid_players {
                players.nearest_player(mob.pos, *max_dist as f64, true).map(|(p, _)| p.pos)
            } else {
                mobs.nearest_matching(mob.pos, *max_dist as f64, *req_mask, 0, mob.eid, None)
                    .map(|(s, _)| s.pos)
            };
            let Some(tp) = found else { return false };
            if let Some(dp) = pos_away_from(lookup, mob.rng, mob.pos, tp, 16, 7) {
                *threat_pos = tp;
                *dest = dp;
                *active = true;
                if mob.prof.archetype == MobArchetype::Villager {
                    *mob.panic_ticks = 100;
                }
                true
            } else {
                false
            }
        }
        GoalKind::Swell => {
            if *mob.swell_dir > 0 {
                return true;
            }
            if let Some(t) = mob.resolve_target(players, mobs) {
                return dist_sq(mob.pos, t.pos) < 9.0;
            }
            false
        }
        GoalKind::FleeSun { pos, .. } => {
            if mob.target.is_some() || !is_day || mob.fire_ticks <= 0 {
                return false;
            }
            let bx = mob.pos[0].floor() as i32;
            let by = mob.pos[1].floor() as i32;
            let bz = mob.pos[2].floor() as i32;
            if !lookup.can_see_sky(bx, by, bz) {
                return false;
            }
            for _ in 0..10 {
                let rx = bx + next_int(mob.rng, 20) - 10;
                let ry = (by + next_int(mob.rng, 6) - 3).clamp(MIN_Y + 1, MAX_Y - 1);
                let rz = bz + next_int(mob.rng, 20) - 10;
                if !lookup.can_see_sky(rx, ry, rz) && get_path_type_static(lookup, rx, ry, rz).default_malus() == 0.0 {
                    *pos = [rx, ry, rz];
                    return true;
                }
            }
            false
        }
        GoalKind::EatBlock { .. } => {
            let bound = if mob.is_baby { 25 } else { 500 }; // adjustedTickDelay on 2-tick cadence
            if next_int(mob.rng, bound) != 0 {
                return false;
            }
            let bx = mob.pos[0].floor() as i32;
            let by = mob.pos[1].floor() as i32;
            let bz = mob.pos[2].floor() as i32;
            edible_grass_lut(lookup.get_block(bx, by, bz)) == 1 || edible_grass_lut(lookup.get_block(bx, by - 1, bz)) == 2
        }
        GoalKind::TrampleTurtleEgg { cooldown, target, .. } => {
            if *cooldown > 0 {
                *cooldown -= 2;
                return false;
            }
            *cooldown = 200 + next_int(mob.rng, 200);
            let egg_bid = turtle_egg_block_id();
            if egg_bid == u16::MAX {
                return false;
            }
            let blocks = &rine_data::get().blocks;
            let ox = mob.pos[0].floor() as i32;
            let oy = mob.pos[1].floor() as i32;
            let oz = mob.pos[2].floor() as i32;
            // Spiral search within 24x3x24 matching vanilla `RemoveBlockGoal` (bounded fast scan)
            let mut best: Option<([i32; 3], i32)> = None;
            for r in 0..=12 {
                for dy in -1..=1 {
                    let y = oy + dy;
                    for d in -r..=r {
                        let pts = [
                            (ox + r, oz + d),
                            (ox - r, oz + d),
                            (ox + d, oz + r),
                            (ox + d, oz - r),
                        ];
                        for (x, z) in pts {
                            let st = lookup.get_block(x, y, z);
                            if st != 0 && blocks.state(st).block == egg_bid {
                                let d2 = (x - ox) * (x - ox) + (z - oz) * (z - oz);
                                if best.is_none_or(|(_, bd)| d2 < bd) {
                                    best = Some(([x, y, z], d2));
                                }
                            }
                        }
                    }
                }
                if best.is_some() {
                    break;
                }
            }
            if let Some((bp, _)) = best {
                *target = Some(bp);
                true
            } else {
                false
            }
        }
        GoalKind::MeleeAttack { .. }
        | GoalKind::RangedBowAttack { .. }
        | GoalKind::RangedSpecialAttack { .. } => mob.resolve_target(players, mobs).is_some(),
        GoalKind::LeapAtTarget { .. } => {
            if !mob.on_ground {
                return false;
            }
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            let d2 = dist_sq(mob.pos, t.pos);
            (4.0..=16.0).contains(&d2) && next_int(mob.rng, 3) == 0
        }
        GoalKind::SlimeHop { .. } => true,
        GoalKind::SwimRandom { .. } => mob.in_water,
        GoalKind::FlyRandom { .. } => true,
        GoalKind::Tempt { food_mask, target_slot, calm_down, .. } => {
            if *calm_down > 0 {
                *calm_down = (*calm_down - 2).max(0);
                return false;
            }
            if let Some(slot) = players.nearest_tempting(mob.pos, *food_mask, 100.0) {
                *target_slot = Some(slot);
                true
            } else {
                false
            }
        }
        GoalKind::WaterAvoidingRandomStroll { interval, wanted, .. } => {
            let chance = (*interval / 2).max(1);
            if next_int(mob.rng, chance) != 0 {
                return false;
            }
            if let Some(p) = land_random_pos(lookup, mob.rng, mob.pos, 10, 7, true) {
                *wanted = p;
                true
            } else {
                false
            }
        }
        GoalKind::LookAtPlayer { look_distance, probability, target_slot, .. } => {
            if next_f32(mob.rng) >= *probability * 2.0 {
                return false;
            }
            if let Some((p, _)) = players.nearest_player(mob.pos, *look_distance as f64, false) {
                *target_slot = Some(p.slot);
                true
            } else {
                false
            }
        }
        GoalKind::RandomLookAround { .. } => next_f32(mob.rng) < 0.04,
        GoalKind::HurtByTarget { last_timestamp, .. } => {
            if mob.last_hurt_timestamp == *last_timestamp {
                return false;
            }
            match mob.last_hurt_by {
                Some(MobTarget::Player(slot)) => players.by_slot(slot).is_some_and(|p| !p.dead && p.gamemode != 1 && p.gamemode != 3),
                Some(MobTarget::Mob(eid)) => mobs.by_eid(eid).is_some(),
                None => false,
            }
        }
        GoalKind::NearestAttackablePlayer { random_interval, must_see, spider_day_check, stare_only, .. } => {
            if *spider_day_check && !is_day_dark_enough(lookup, mob.pos, is_day) {
                return false;
            }
            let chance = (*random_interval / 2).max(1);
            if !*stare_only && next_int(mob.rng, chance) != 0 {
                return false;
            }
            let Some((p, _)) = players.nearest_player(mob.pos, mob.prof.follow_range as f64, true) else {
                return false;
            };
            if *stare_only && !is_being_stared_at(mob.pos, mob.eye_y, p) {
                return false;
            }
            if *must_see && !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                return false;
            }
            *mob.target = Some(MobTarget::Player(p.slot));
            true
        }
        GoalKind::NearestAttackableMob { req_mask, forbid_mask, random_interval, must_see, .. } => {
            let chance = (*random_interval / 2).max(1);
            if next_int(mob.rng, chance) != 0 {
                return false;
            }
            let Some((s, _)) = mobs.nearest_matching(mob.pos, mob.prof.follow_range as f64, *req_mask, *forbid_mask, mob.eid, None) else {
                return false;
            };
            if *must_see && !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [s.pos[0], s.eye_y, s.pos[2]]) {
                return false;
            }
            *mob.target = Some(MobTarget::Mob(s.eid));
            true
        }
    }
}

fn can_continue<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    _tick: u64,
    is_day: bool,
) -> bool {
    match kind {
        GoalKind::Float => mob.in_water || mob.in_lava,
        GoalKind::Panic { active, .. } | GoalKind::AvoidEntity { active, .. } => *active && !mob.nav.is_done(),
        GoalKind::Swell => *mob.swell_dir > 0,
        GoalKind::FleeSun { .. } | GoalKind::WaterAvoidingRandomStroll { .. } => !mob.nav.is_done(),
        GoalKind::EatBlock { eat_ticks } => *eat_ticks > 0,
        GoalKind::TrampleTurtleEgg { target, .. } => {
            let Some(bp) = *target else { return false };
            let egg_bid = turtle_egg_block_id();
            let st = lookup.get_block(bp[0], bp[1], bp[2]);
            st != 0 && rine_data::get().blocks.state(st).block == egg_bid
        }
        GoalKind::MeleeAttack { following_even_if_not_seen, .. } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            if !*following_even_if_not_seen && mob.nav.is_done() {
                return true;
            }
            dist_sq(mob.pos, t.pos) <= (mob.prof.follow_range as f64).powi(2) + 16.0
        }
        GoalKind::RangedBowAttack { .. } => mob.resolve_target(players, mobs).is_some() || !mob.nav.is_done(),
        GoalKind::RangedSpecialAttack { .. } => mob.resolve_target(players, mobs).is_some(),
        GoalKind::LeapAtTarget { .. } => !mob.on_ground,
        GoalKind::SlimeHop { .. } => true,
        GoalKind::SwimRandom { .. } => mob.in_water,
        GoalKind::FlyRandom { .. } => true,
        GoalKind::Tempt { food_mask, target_slot, .. } => {
            let Some(slot) = *target_slot else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            !p.dead
                && p.gamemode != 3
                && ((tempt_food_mask(p.held_main) | tempt_food_mask(p.held_off)) & *food_mask) != 0
                && dist_sq(mob.pos, p.pos) <= 100.0
        }
        GoalKind::LookAtPlayer { look_distance, target_slot, look_time, .. } => {
            if *look_time <= 0 {
                return false;
            }
            let Some(slot) = *target_slot else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            !p.dead && p.gamemode != 3 && dist_sq(mob.pos, p.pos) <= (*look_distance as f64).powi(2)
        }
        GoalKind::RandomLookAround { look_time, .. } => *look_time >= 0,
        GoalKind::HurtByTarget { .. } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return false };
            dist_sq(mob.pos, t.pos) <= (mob.prof.follow_range as f64).powi(2)
        }
        GoalKind::NearestAttackablePlayer { must_see, unseen_ticks, spider_day_check, .. } => {
            let Some(MobTarget::Player(slot)) = *mob.target else { return false };
            let Some(p) = players.by_slot(slot) else { return false };
            if p.dead || p.gamemode == 1 || p.gamemode == 3 {
                return false;
            }
            if *spider_day_check && !is_day_dark_enough(lookup, mob.pos, is_day) && next_int(mob.rng, 50) == 0 {
                return false;
            }
            if dist_sq(mob.pos, p.pos) > (mob.prof.follow_range as f64).powi(2) {
                return false;
            }
            if *must_see {
                if has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [p.pos[0], p.eye_y, p.pos[2]]) {
                    *unseen_ticks = 0;
                } else {
                    *unseen_ticks += 2;
                    if *unseen_ticks > 60 {
                        return false;
                    }
                }
            }
            true
        }
        GoalKind::NearestAttackableMob { must_see, unseen_ticks, .. } => {
            let Some(MobTarget::Mob(eid)) = *mob.target else { return false };
            let Some(s) = mobs.by_eid(eid) else { return false };
            if dist_sq(mob.pos, s.pos) > (mob.prof.follow_range as f64).powi(2) {
                return false;
            }
            if *must_see {
                if has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [s.pos[0], s.eye_y, s.pos[2]]) {
                    *unseen_ticks = 0;
                } else {
                    *unseen_ticks += 2;
                    if *unseen_ticks > 60 {
                        return false;
                    }
                }
            }
            true
        }
    }
}

fn start_goal(kind: &mut GoalKind, mob: &mut GoalMob<'_>, players: &PlayerIndex, mobs: &MobSpatialGrid) {
    match kind {
        GoalKind::Float | GoalKind::Tempt { .. } | GoalKind::SlimeHop { .. } | GoalKind::SwimRandom { .. } | GoalKind::FlyRandom { .. } => {}
        GoalKind::Panic { speed_mod, pos, .. } => {
            mob.nav.move_to(*pos, 1, *speed_mod);
        }
        GoalKind::AvoidEntity { walk_speed, dest, .. } => {
            mob.nav.move_to(*dest, 1, *walk_speed);
        }
        GoalKind::Swell => {
            mob.nav.stop();
        }
        GoalKind::FleeSun { speed_mod, pos } => {
            mob.nav.move_to(*pos, 1, *speed_mod);
        }
        GoalKind::EatBlock { eat_ticks } => {
            *eat_ticks = 40;
            mob.nav.stop();
        }
        GoalKind::TrampleTurtleEgg { target, trample_ticks, .. } => {
            *trample_ticks = 0;
            if let Some(bp) = *target {
                mob.nav.move_to(bp, 1, 1.0);
            }
        }
        GoalKind::MeleeAttack { ticks_until_repath, .. } => {
            *ticks_until_repath = 0;
        }
        GoalKind::RangedBowAttack { attack_time, see_time, strafing_time, pull_ticks, .. } => {
            *attack_time = -1;
            *see_time = 0;
            *strafing_time = -1;
            *pull_ticks = -1;
        }
        GoalKind::RangedSpecialAttack { cooldown, step, charge, .. } => {
            *cooldown = 20;
            *step = 0;
            *charge = 0;
        }
        GoalKind::LeapAtTarget { yd } => {
            if let Some(t) = mob.resolve_target(players, mobs) {
                let dx = t.pos[0] - mob.pos[0];
                let dz = t.pos[2] - mob.pos[2];
                let len = (dx * dx + dz * dz).sqrt();
                if len > 1e-4 {
                    mob.vel[0] = (dx / len) * 0.4 + mob.vel[0] * 0.2;
                    mob.vel[2] = (dz / len) * 0.4 + mob.vel[2] * 0.2;
                }
                mob.vel[1] = *yd;
            }
        }
        GoalKind::WaterAvoidingRandomStroll { speed_mod, wanted, .. } => {
            mob.nav.move_to(*wanted, 1, *speed_mod);
        }
        GoalKind::LookAtPlayer { look_time, .. } => {
            *look_time = 40 + next_int(mob.rng, 40);
        }
        GoalKind::RandomLookAround { rel_x, rel_z, look_time } => {
            let angle = std::f64::consts::TAU * next_f64(mob.rng);
            *rel_x = angle.cos();
            *rel_z = angle.sin();
            *look_time = 20 + next_int(mob.rng, 20);
        }
        GoalKind::HurtByTarget { last_timestamp, alert_mask } => {
            *mob.target = mob.last_hurt_by;
            *last_timestamp = mob.last_hurt_timestamp;
            if *alert_mask != 0 {
                if let Some(tgt) = mob.last_hurt_by {
                    *mob.alert_others_out = Some((*alert_mask, tgt));
                }
            }
        }
        GoalKind::NearestAttackablePlayer { unseen_ticks, .. } | GoalKind::NearestAttackableMob { unseen_ticks, .. } => {
            *unseen_ticks = 0;
        }
    }
}

fn stop_goal(kind: &mut GoalKind, mob: &mut GoalMob<'_>) {
    match kind {
        GoalKind::Panic { active, .. } | GoalKind::AvoidEntity { active, .. } => {
            *active = false;
            mob.nav.stop();
        }
        GoalKind::EatBlock { eat_ticks } => *eat_ticks = 0,
        GoalKind::TrampleTurtleEgg { target, .. } => {
            *target = None;
            mob.nav.stop();
        }
        GoalKind::MeleeAttack { .. } => mob.nav.stop(),
        GoalKind::RangedBowAttack { see_time, attack_time, strafing_time, pull_ticks, .. } => {
            *see_time = 0;
            *attack_time = -1;
            *strafing_time = -1;
            *pull_ticks = -1;
            mob.nav.stop();
        }
        GoalKind::RangedSpecialAttack { kind, .. } => {
            if *kind == SpecialRangedKind::Shulker {
                *mob.shulker_peek = 0;
            }
            mob.nav.stop();
        }
        GoalKind::Tempt { target_slot, calm_down, .. } => {
            *target_slot = None;
            *calm_down = 100;
            mob.nav.stop();
        }
        GoalKind::LookAtPlayer { target_slot, .. } => *target_slot = None,
        GoalKind::NearestAttackablePlayer { unseen_ticks, .. }
        | GoalKind::NearestAttackableMob { unseen_ticks, .. }
        | GoalKind::HurtByTarget { last_timestamp: unseen_ticks, .. } => {
            *unseen_ticks = 0;
            *mob.target = None;
        }
        _ => {}
    }
}

fn emit_melee_attack(mob: &mut GoalMob<'_>, base_dmg: f32) {
    let up_launch = if mob.prof.archetype == MobArchetype::IronGolem { 0.4 } else { 0.0 };
    let dmg = if mob.prof.archetype == MobArchetype::IronGolem && base_dmg as i32 > 0 {
        base_dmg * 0.5 + next_int(mob.rng, base_dmg as i32) as f32
    } else {
        base_dmg
    };
    match *mob.target {
        Some(MobTarget::Player(slot)) => *mob.attack_player_out = Some((slot, dmg)),
        Some(MobTarget::Mob(eid)) => *mob.attack_mob_out = Some((eid, dmg, up_launch)),
        None => {}
    }
}

fn tick_goal<L: BlockLookup>(
    kind: &mut GoalKind,
    mob: &mut GoalMob<'_>,
    lookup: &mut L,
    players: &PlayerIndex,
    mobs: &MobSpatialGrid,
    _tick: u64,
) {
    match kind {
        GoalKind::Float => {
            if next_f32(mob.rng) < 0.8 {
                *mob.jumping = true;
            }
        }
        GoalKind::AvoidEntity { walk_speed, sprint_speed, threat_pos, .. } => {
            let speed = if dist_sq(mob.pos, *threat_pos) < 49.0 { *sprint_speed } else { *walk_speed };
            mob.nav.speed_modifier = speed;
        }
        GoalKind::Swell => {
            let Some(t) = mob.resolve_target(players, mobs) else {
                *mob.swell_dir = -1;
                return;
            };
            if dist_sq(mob.pos, t.pos) > 49.0 {
                *mob.swell_dir = -1;
            } else if !has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [t.pos[0], t.eye_y, t.pos[2]]) {
                *mob.swell_dir = -1;
            } else {
                *mob.swell_dir = 1;
            }
        }
        GoalKind::EatBlock { eat_ticks } => {
            *eat_ticks = (*eat_ticks - 1).max(0);
            if *eat_ticks == 4 {
                let bx = mob.pos[0].floor() as i32;
                let by = mob.pos[1].floor() as i32;
                let bz = mob.pos[2].floor() as i32;
                if edible_grass_lut(lookup.get_block(bx, by, bz)) == 1 {
                    *mob.eat_block_out = Some(([bx, by, bz], 1));
                } else if edible_grass_lut(lookup.get_block(bx, by - 1, bz)) == 2 {
                    *mob.eat_block_out = Some(([bx, by - 1, bz], 2));
                }
            }
        }
        GoalKind::TrampleTurtleEgg { target, trample_ticks, .. } => {
            let Some(bp) = *target else { return };
            let tpos = [bp[0] as f64 + 0.5, bp[1] as f64, bp[2] as f64 + 0.5];
            let d2 = dist_sq(mob.pos, tpos);
            if d2 > 2.25 {
                if mob.nav.is_done() {
                    mob.nav.move_to(bp, 0, 1.0);
                }
            } else {
                *trample_ticks += 2;
                if *trample_ticks % 10 == 0 {
                    *mob.jumping = true;
                }
                if *trample_ticks >= 60 {
                    *mob.trample_egg_out = Some(bp);
                    *trample_ticks = 0;
                }
            }
        }
        GoalKind::MeleeAttack {
            speed_mod,
            pathed_pos,
            ticks_until_repath,
            ticks_until_attack,
            ..
        } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);

            // Vanilla Creaking freezes completely when stared at by its player target!
            if mob.prof.archetype == MobArchetype::Creaking {
                if let Some(MobTarget::Player(slot)) = *mob.target {
                    if let Some(p) = players.by_slot(slot) {
                        if is_being_stared_at(mob.pos, mob.eye_y, p) {
                            mob.nav.stop();
                            return;
                        }
                    }
                }
            }

            *ticks_until_attack = (*ticks_until_attack - 1).max(0);
            *ticks_until_repath -= 1;

            let d2 = dist_sq(mob.pos, t.pos);
            let moved_sq = dist_sq(*pathed_pos, t.pos);
            if mob.prof.no_gravity_travel {
                // Flying melee (Phantom / Vex / Bee): steer directly in 3D toward target
                let dx = t.pos[0] - mob.pos[0];
                let dy = (t.pos[1] + 0.4) - mob.pos[1];
                let dz = t.pos[2] - mob.pos[2];
                let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
                let spd = (mob.prof.flying_speed as f64 * *speed_mod).clamp(0.15, 0.55);
                mob.vel[0] += (dx / len * spd - mob.vel[0]) * 0.25;
                mob.vel[1] += (dy / len * spd - mob.vel[1]) * 0.25;
                mob.vel[2] += (dz / len * spd - mob.vel[2]) * 0.25;
                *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
            } else if *ticks_until_repath <= 0 && (moved_sq >= 1.0 || mob.nav.is_done() || next_f32(mob.rng) < 0.05) {
                *pathed_pos = t.pos;
                *ticks_until_repath = 4 + next_int(mob.rng, 7);
                if d2 > 1024.0 {
                    *ticks_until_repath += 10;
                } else if d2 > 256.0 {
                    *ticks_until_repath += 5;
                }
                let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                mob.nav.move_to(bp, 0, *speed_mod);
            }

            let reach = (mob.width * 2.0).max(1.2) as f64;
            let reach_sq = reach * reach + t.width as f64;
            let vertical_ok = (t.pos[1] - mob.pos[1]).abs() < 2.5;
            if d2 <= reach_sq && vertical_ok && *ticks_until_attack <= 0 && mob.prof.attack_damage > 0.0 {
                if mob.prof.no_gravity_travel || has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [t.pos[0], t.eye_y, t.pos[2]]) {
                    *ticks_until_attack = 20;
                    emit_melee_attack(mob, mob.prof.attack_damage);
                }
            }
        }
        GoalKind::RangedBowAttack {
            speed_mod,
            attack_radius_sq,
            attack_time,
            see_time,
            strafing_cw,
            strafing_back,
            strafing_time,
            pull_ticks,
        } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            let d2 = dist_sq(mob.pos, t.pos);
            let has_los = has_line_of_sight(lookup, [mob.pos[0], mob.eye_y, mob.pos[2]], [t.pos[0], t.eye_y, t.pos[2]]);
            let had_los = *see_time > 0;
            if has_los != had_los {
                *see_time = 0;
            }
            if has_los {
                *see_time += 1;
            } else {
                *see_time -= 1;
            }

            if d2 <= *attack_radius_sq && *see_time >= 20 {
                mob.nav.stop();
                *strafing_time += 1;
            } else {
                let bp = [t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32];
                mob.nav.move_to(bp, 0, *speed_mod);
                *strafing_time = -1;
            }

            if *strafing_time >= 20 {
                if next_f32(mob.rng) < 0.3 {
                    *strafing_cw = !*strafing_cw;
                }
                if next_f32(mob.rng) < 0.3 {
                    *strafing_back = !*strafing_back;
                }
                *strafing_time = 0;
            }

            if *strafing_time > -1 {
                if d2 > *attack_radius_sq * 0.75 {
                    *strafing_back = false;
                } else if d2 < *attack_radius_sq * 0.25 {
                    *strafing_back = true;
                }
                mob.move_ctrl.strafe(if *strafing_back { -0.5 } else { 0.5 }, if *strafing_cw { 0.5 } else { -0.5 });
            }
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);

            if *pull_ticks >= 0 {
                if !has_los && *see_time < -60 {
                    *pull_ticks = -1;
                } else if has_los {
                    *pull_ticks += 1;
                    if *pull_ticks >= 20 {
                        let start = [mob.pos[0], mob.eye_y - 0.1, mob.pos[2]];
                        let dx = t.pos[0] - start[0];
                        let dz = t.pos[2] - start[2];
                        let horiz = (dx * dx + dz * dz).sqrt();
                        let dy = (t.pos[1] + 0.6) - start[1] + horiz * 0.2;
                        let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
                        let inaccuracy = (14 - (mob.difficulty as i32) * 4).max(2) as f64 * 0.0075;
                        let vx = (dx / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6;
                        let vy = (dy / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6;
                        let vz = (dz / len + (next_f64(mob.rng) - 0.5) * inaccuracy) * 1.6;
                        *mob.shot_out = Some(ProjectileShot::Arrow {
                            start,
                            vel: [vx, vy, vz],
                            damage: 2.0,
                        });
                        *pull_ticks = -1;
                        *attack_time = if mob.difficulty >= 3 { 20 } else { 40 };
                    }
                }
            } else {
                *attack_time -= 1;
                if *attack_time <= 0 && *see_time >= -60 {
                    *pull_ticks = 0;
                }
            }
        }
        GoalKind::RangedSpecialAttack { kind, cooldown, step, charge } => {
            let Some(t) = mob.resolve_target(players, mobs) else { return };
            mob.look_ctrl.set_look_at(t.pos[0], t.eye_y, t.pos[2], 30.0, 30.0);
            let d2 = dist_sq(mob.pos, t.pos);
            let start = [mob.pos[0], mob.eye_y - 0.1, mob.pos[2]];
            let dx = t.pos[0] - start[0];
            let dy = (t.pos[1] + 0.6) - start[1];
            let dz = t.pos[2] - start[2];
            let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-4);
            let has_los = has_line_of_sight(lookup, start, [t.pos[0], t.eye_y, t.pos[2]]);
            let (tp, tm) = match *mob.target {
                Some(MobTarget::Player(s)) => (Some(s), None),
                Some(MobTarget::Mob(e)) => (None, Some(e)),
                None => (None, None),
            };

            *cooldown -= 1;
            match *kind {
                SpecialRangedKind::Blaze => {
                    // Hover above target slightly like vanilla `Blaze.aiStep`
                    if t.eye_y > mob.eye_y && mob.vel[1] < 0.25 {
                        mob.vel[1] += (0.3 - mob.vel[1]) * 0.3;
                    }
                    if d2 < 4.0 {
                        if *cooldown <= 0 {
                            *cooldown = 20;
                            emit_melee_attack(mob, mob.prof.attack_damage);
                        }
                    } else if has_los && *cooldown <= 0 {
                        *step += 1;
                        if *step == 1 {
                            *cooldown = 60;
                        } else if *step <= 4 {
                            *cooldown = 6;
                            let spread = d2.sqrt().sqrt() * 0.5 * 0.15;
                            let dir = [
                                dx / len + (next_f64(mob.rng) - 0.5) * spread,
                                dy / len,
                                dz / len + (next_f64(mob.rng) - 0.5) * spread,
                            ];
                            *mob.shot_out = Some(ProjectileShot::SmallFireball {
                                start: [mob.pos[0], mob.pos[1] + 1.0, mob.pos[2]],
                                vel: [dir[0] * 0.9, dir[1] * 0.9, dir[2] * 0.9],
                            });
                        } else {
                            *cooldown = 100;
                            *step = 0;
                        }
                    }
                }
                SpecialRangedKind::Ghast => {
                    if has_los && d2 < 64.0 * 64.0 {
                        *charge += 1;
                        if *charge >= 20 {
                            *mob.shot_out = Some(ProjectileShot::LargeFireball {
                                start: [mob.pos[0] + dx / len * 2.0, mob.pos[1] + 2.0, mob.pos[2] + dz / len * 2.0],
                                vel: [dx / len * 1.0, dy / len * 1.0, dz / len * 1.0],
                                power: 1,
                            });
                            *charge = -40;
                        }
                    } else if *charge > 0 {
                        *charge -= 1;
                    }
                }
                SpecialRangedKind::Witch => {
                    if d2 > 64.0 {
                        mob.nav.move_to([t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32], 0, 1.0);
                    } else {
                        mob.nav.stop();
                    }
                    if has_los && d2 <= 100.0 && *cooldown <= 0 {
                        *cooldown = 60;
                        let horiz = (dx * dx + dz * dz).sqrt();
                        let eff = if d2 > 64.0 { 2 } else if next_int(mob.rng, 3) == 0 { 19 } else { 7 }; // slowness / poison / harming
                        *mob.shot_out = Some(ProjectileShot::SplashPotion {
                            start,
                            vel: [dx / len * 0.75, (dy + horiz * 0.2) / len * 0.75, dz / len * 0.75],
                            effect: eff,
                        });
                    }
                }
                SpecialRangedKind::SnowGolem => {
                    if d2 > 100.0 {
                        mob.nav.move_to([t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32], 0, 1.25);
                    }
                    if has_los && d2 <= 100.0 && *cooldown <= 0 {
                        *cooldown = 20;
                        let horiz = (dx * dx + dz * dz).sqrt();
                        *mob.shot_out = Some(ProjectileShot::Snowball {
                            start,
                            vel: [dx / len * 1.6, (dy + horiz * 0.2) / len * 1.6, dz / len * 1.6],
                        });
                    }
                }
                SpecialRangedKind::Llama => {
                    if has_los && d2 <= 400.0 && *cooldown <= 0 {
                        *cooldown = 40;
                        *mob.shot_out = Some(ProjectileShot::LlamaSpit {
                            start,
                            vel: [dx / len * 1.5, dy / len * 1.5 + 0.1, dz / len * 1.5],
                        });
                    }
                }
                SpecialRangedKind::Breeze => {
                    if mob.on_ground && next_int(mob.rng, 25) == 0 {
                        *mob.jumping = true;
                        mob.vel[1] = 0.6;
                    }
                    if d2 > 256.0 {
                        mob.nav.move_to([t.pos[0].floor() as i32, t.pos[1].floor() as i32, t.pos[2].floor() as i32], 0, 1.0);
                    }
                    if has_los && d2 <= 256.0 && *cooldown <= 0 {
                        *cooldown = 40;
                        *mob.shot_out = Some(ProjectileShot::BreezeWindCharge {
                            start,
                            vel: [dx / len * 0.7, dy / len * 0.7, dz / len * 0.7],
                        });
                    }
                }
                SpecialRangedKind::Shulker => {
                    *mob.shulker_peek = 30;
                    if has_los && d2 <= 400.0 && *cooldown <= 0 {
                        *cooldown = 20 + next_int(mob.rng, 10) * 10;
                        *mob.shot_out = Some(ProjectileShot::ShulkerBullet {
                            start: [mob.pos[0], mob.pos[1] + 0.5, mob.pos[2]],
                            target_player: tp,
                            target_mob: tm,
                        });
                    }
                }
                SpecialRangedKind::Guardian => {
                    if has_los && d2 <= 256.0 {
                        *charge += 1;
                        if *charge >= 80 {
                            *charge = 0;
                            let dmg = if mob.difficulty >= 3 { 9.0 } else { 6.0 };
                            *mob.shot_out = Some(ProjectileShot::GuardianLaser {
                                target_player: tp,
                                target_mob: tm,
                                damage: dmg,
                            });
                        }
                    } else {
                        *charge = 0;
                    }
                }
                SpecialRangedKind::Evoker => {
                    if has_los && d2 <= 256.0 && *cooldown <= 0 {
                        *cooldown = 100;
                        if next_int(mob.rng, 3) == 0 {
                            *mob.shot_out = Some(ProjectileShot::SummonVex {
                                pos: [mob.pos[0], mob.pos[1] + 1.0, mob.pos[2]],
                            });
                        } else {
                            *mob.shot_out = Some(ProjectileShot::EvokerFangs { pos: t.pos });
                        }
                    }
                }
                SpecialRangedKind::Warden => {
                    if d2 <= 225.0 && *cooldown <= 0 {
                        *cooldown = 60;
                        *mob.shot_out = Some(ProjectileShot::SonicBoom {
                            target_player: tp,
                            target_mob: tm,
                            damage: 10.0,
                        });
                    }
                }
                SpecialRangedKind::Wither => {
                    // Hover 5 blocks above target
                    let desired_y = t.pos[1] + 5.0;
                    mob.vel[1] += ((desired_y - mob.pos[1]).clamp(-0.3, 0.3) - mob.vel[1]) * 0.2;
                    if d2 > 64.0 {
                        mob.vel[0] += (dx / len * 0.3 - mob.vel[0]) * 0.2;
                        mob.vel[2] += (dz / len * 0.3 - mob.vel[2]) * 0.2;
                    }
                    if *cooldown <= 0 {
                        *cooldown = 40;
                        *mob.shot_out = Some(ProjectileShot::WitherSkull {
                            start: [mob.pos[0], mob.pos[1] + 3.0, mob.pos[2]],
                            vel: [dx / len * 1.1, dy / len * 1.1, dz / len * 1.1],
                            dangerous: next_int(mob.rng, 10) == 0,
                        });
                    }
                }
                SpecialRangedKind::EnderDragon => {
                    let desired_y = t.pos[1] + 10.0;
                    mob.vel[1] += ((desired_y - mob.pos[1]).clamp(-0.4, 0.4) - mob.vel[1]) * 0.15;
                    mob.vel[0] += (dx / len * 0.45 - mob.vel[0]) * 0.12;
                    mob.vel[2] += (dz / len * 0.45 - mob.vel[2]) * 0.12;
                    *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                    if *cooldown <= 0 && d2 < 4096.0 {
                        *cooldown = 80;
                        *mob.shot_out = Some(ProjectileShot::DragonFireball {
                            start: [mob.pos[0], mob.pos[1] + 2.0, mob.pos[2]],
                            vel: [dx / len * 1.0, dy / len * 1.0, dz / len * 1.0],
                        });
                    }
                }
            }
        }
        GoalKind::SlimeHop { jump_delay, target_yaw, direction_timer } => {
            if let Some(t) = mob.resolve_target(players, mobs) {
                let dx = t.pos[0] - mob.pos[0];
                let dz = t.pos[2] - mob.pos[2];
                *target_yaw = (dz.atan2(dx).to_degrees() as f32) - 90.0;
                *mob.y_rot = *target_yaw;
                let d2 = dist_sq(mob.pos, t.pos);
                let reach = (mob.width as f64 * 0.8 + 0.5).powi(2);
                if d2 <= reach && mob.prof.attack_damage > 0.0 && (*jump_delay % 10) == 0 {
                    emit_melee_attack(mob, mob.prof.attack_damage);
                }
            } else {
                *direction_timer -= 1;
                if *direction_timer <= 0 {
                    *direction_timer = 40 + next_int(mob.rng, 60);
                    *target_yaw = next_f32(mob.rng) * 360.0 - 180.0;
                }
                *mob.y_rot = *target_yaw;
            }
            if mob.on_ground || mob.in_water {
                *jump_delay -= 1;
                if *jump_delay <= 0 {
                    *jump_delay = if mob.target.is_some() { 5 + next_int(mob.rng, 10) } else { 15 + next_int(mob.rng, 25) };
                    *mob.jumping = true;
                    let rad = (*mob.y_rot as f64).to_radians();
                    let spd = mob.prof.movement_speed as f64 * 1.1;
                    mob.vel[0] += -rad.sin() * spd;
                    mob.vel[2] += rad.cos() * spd;
                }
            }
        }
        GoalKind::SwimRandom { dir, timer } => {
            *timer -= 1;
            if *timer <= 0 {
                *timer = 20 + next_int(mob.rng, 40);
                let ang = next_f64(mob.rng) * std::f64::consts::TAU;
                let vy = (next_f64(mob.rng) - 0.5) * 0.3;
                *dir = [ang.cos(), vy, ang.sin()];
            }
            let spd = (mob.prof.movement_speed as f64 * 0.12).clamp(0.04, 0.18);
            mob.vel[0] += (dir[0] * spd - mob.vel[0]) * 0.15;
            mob.vel[1] += (dir[1] * spd - mob.vel[1]) * 0.15;
            mob.vel[2] += (dir[2] * spd - mob.vel[2]) * 0.15;
            *mob.y_rot = (dir[2].atan2(dir[0]).to_degrees() as f32) - 90.0;
        }
        GoalKind::FlyRandom { target, timer, high_orbit } => {
            *timer -= 1;
            if *timer <= 0 || dist_sq(mob.pos, *target) < 4.0 {
                *timer = 40 + next_int(mob.rng, 60);
                let r = if *high_orbit { 20.0 } else { 10.0 };
                let dy_bias = if *high_orbit { 4.0 } else { 0.0 };
                *target = [
                    mob.pos[0] + (next_f64(mob.rng) - 0.5) * r * 2.0,
                    (mob.pos[1] + (next_f64(mob.rng) - 0.5) * 8.0 + dy_bias).clamp((MIN_Y + 4) as f64, (MAX_Y - 8) as f64),
                    mob.pos[2] + (next_f64(mob.rng) - 0.5) * r * 2.0,
                ];
            }
            let dx = target[0] - mob.pos[0];
            let dy = target[1] - mob.pos[1];
            let dz = target[2] - mob.pos[2];
            let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
            let spd = (mob.prof.flying_speed as f64 * 0.5).clamp(0.05, 0.35);
            mob.vel[0] += (dx / len * spd - mob.vel[0]) * 0.12;
            mob.vel[1] += (dy / len * spd - mob.vel[1]) * 0.12;
            mob.vel[2] += (dz / len * spd - mob.vel[2]) * 0.12;
            *mob.y_rot = (dz.atan2(dx).to_degrees() as f32) - 90.0;
        }
        GoalKind::Tempt { speed_mod, target_slot, .. } => {
            if let Some(slot) = *target_slot {
                if let Some(p) = players.by_slot(slot) {
                    mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 30.0, 30.0);
                    if dist_sq(mob.pos, p.pos) < 6.25 {
                        mob.nav.stop();
                    } else {
                        let bp = [p.pos[0].floor() as i32, p.pos[1].floor() as i32, p.pos[2].floor() as i32];
                        mob.nav.move_to(bp, 1, *speed_mod);
                    }
                }
            }
        }
        GoalKind::LookAtPlayer { target_slot, look_time, .. } => {
            if let Some(slot) = *target_slot {
                if let Some(p) = players.by_slot(slot) {
                    mob.look_ctrl.set_look_at(p.pos[0], p.eye_y, p.pos[2], 10.0, 40.0);
                }
            }
            *look_time -= 2;
        }
        GoalKind::RandomLookAround { rel_x, rel_z, look_time } => {
            *look_time -= 2;
            mob.look_ctrl.set_look_at(mob.pos[0] + *rel_x, mob.eye_y, mob.pos[2] + *rel_z, 10.0, 40.0);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::path_type::tests::TestGrid;

    #[test]
    fn line_of_sight_dda_detects_walls() {
        rine_data::init();
        let mut g = TestGrid::new();
        g.floor(-2, -2, 10, 2, 63, "stone");
        assert!(has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [8.5, 65.5, 0.5]));
        g.set(4, 65, 0, "stone");
        assert!(!has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [8.5, 65.5, 0.5]));
        g.set(4, 65, 0, "glass");
        assert!(has_line_of_sight(&mut g, [0.5, 65.5, 0.5], [8.5, 65.5, 0.5]));
    }
}
