//! Vanilla 26.3 per-species state machines for Overworld hostile mobs and illagers:
//! `zombie`, `husk`, `drowned`, `skeleton`, `stray`, `bogged`, `parched`, `creeper`,
//! `spider`, `cave_spider`, `slime`, `witch`, `silverfish`, `phantom`, `pillager`,
//! `vindicator`, `evoker`, `illusioner`, `ravager`, `vex`.

use super::{BehaviorTickCtx, BehaviorTickOut, HurtBehaviorCtx, HurtBehaviorOut, MobQuery};
use crate::game::entity::ai::mobs::{next_f32, next_f64, next_int, ROLE_CAT_OCELOT, ROLE_SHEEP};
use crate::game::entity::ai::path_type::BlockLookup;
use crate::game::entity::ai::sense::{
    dist_sq, mob_block_flags, MobTarget, BLK_INFESTED, BLK_RAVAGER_BREAKABLE, BLK_SILVERFISH_HOST,
    BLK_WOODEN_DOOR,
};
use crate::out;

// ---- Zombie, Husk & Drowned (`Zombie.java`, `Husk.java`, `Drowned.java`) ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZombieKind {
    Zombie,
    Husk,
    Drowned,
}

#[derive(Clone, Debug)]
pub(super) struct ZombieBehavior {
    kind: ZombieKind,
    can_break_doors: bool,
    door_pos: Option<[i32; 3]>,
    door_break_ticks: i32,
    reinforcement_chance: f32,
    trident_cooldown: i32,
    has_trident: bool,
}

impl ZombieBehavior {
    pub(super) fn new(kind: ZombieKind, rng: &mut u64) -> Self {
        Self {
            kind,
            can_break_doors: kind != ZombieKind::Drowned && next_f32(rng) < 0.1,
            door_pos: None,
            door_break_ticks: 0,
            reinforcement_chance: next_f32(rng) * 0.1,
            trident_cooldown: 40,
            has_trident: false,
        }
    }

    #[inline]
    pub(super) fn set_can_break_doors(&mut self, v: bool) {
        self.can_break_doors = v;
    }

    #[inline]
    pub(super) fn can_break_doors(&self) -> bool {
        self.can_break_doors
    }

    #[inline]
    pub(super) fn set_has_trident(&mut self, v: bool) {
        self.has_trident = v;
    }

    /// Vanilla `Husk.doHurtTarget`: applies Hunger I for `7 * floor(regionalDifficulty)` seconds.
    #[inline]
    pub fn husk_hunger_ticks(regional_difficulty: f32) -> i32 {
        (regional_difficulty.floor().max(1.0) as i32) * 140
    }

    /// Vanilla `Drowned.okTarget`: during daytime, only targets entities in water.
    #[inline]
    pub fn drowned_ok_target(day_time: i64, target_in_water: bool) -> bool {
        let tod = day_time.rem_euclid(24000);
        let is_day = tod < 12000;
        !is_day || target_in_water
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        // Drowned daytime target gate & trident throw cadence.
        if self.kind == ZombieKind::Drowned {
            if let Some(MobTarget::Player(slot)) = *ctx.target {
                if let Some(p) = ctx.players.by_slot(slot) {
                    if !Self::drowned_ok_target(ctx.day_time, p.swimming) {
                        *ctx.target = None;
                    } else if self.has_trident {
                        self.trident_cooldown -= 1;
                        if self.trident_cooldown <= 0 && dist_sq(*ctx.pos, p.pos) <= 100.0 {
                            self.trident_cooldown = 40;
                            out.sound = Some(("minecraft:entity.drowned.shoot", 5, 1.0, 1.0));
                        }
                    }
                }
            }
            return out;
        }
        // BreakDoorGoal: on Hard difficulty (3) with mob_griefing, breaks adjacent wooden door in 240t.
        if self.can_break_doors && ctx.difficulty >= 3 && ctx.mob_griefing && ctx.target.is_some() {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            if self.door_pos.is_none() {
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let st = ctx.lookup.get_block(bx + dx, by, bz + dz);
                    if (mob_block_flags(st) & BLK_WOODEN_DOOR) != 0 {
                        self.door_pos = Some([bx + dx, by, bz + dz]);
                        self.door_break_ticks = 0;
                        break;
                    }
                }
            }
            if let Some(dp) = self.door_pos {
                let st = ctx.lookup.get_block(dp[0], dp[1], dp[2]);
                if (mob_block_flags(st) & BLK_WOODEN_DOOR) == 0
                    || dist_sq(*ctx.pos, [dp[0] as f64 + 0.5, dp[1] as f64, dp[2] as f64 + 0.5]) > 6.25
                {
                    self.door_pos = None;
                    self.door_break_ticks = 0;
                } else {
                    self.door_break_ticks += 1;
                    if self.door_break_ticks % 20 == 0 && self.door_break_ticks < 240 {
                        out.level_event = Some((1019, dp, 0)); // SOUND_ZOMBIE_WOODEN_DOOR
                    }
                    if self.door_break_ticks >= 240 {
                        out.set_block = Some((dp, 0));
                        out.level_event = Some((1021, dp, 0)); // SOUND_ZOMBIE_DOOR_CRASH
                        self.door_pos = None;
                        self.door_break_ticks = 0;
                    }
                }
            }
        }
        out
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        if ctx.has_living_attacker && self.reinforcement_chance > 0.0 && next_f32(ctx.rng) < self.reinforcement_chance {
            // Caller charge penalty (-0.05) per Vanilla `Zombie.hurtServer`.
            self.reinforcement_chance = (self.reinforcement_chance - 0.05).max(0.0);
        }
        HurtBehaviorOut::default()
    }
}

// ---- Skeleton, Stray, Bogged & Parched (`AbstractSkeleton.java` subclasses) ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkeletonKind {
    Skeleton,
    Stray,
    Bogged,
    Parched,
}

#[derive(Clone, Debug)]
pub(super) struct SkeletonBehavior {
    kind: SkeletonKind,
    sheared: bool,
    powder_snow_ticks: i32,
    stray_conversion_ticks: i32,
    has_bow: bool,
}

impl SkeletonBehavior {
    pub(super) fn new(kind: SkeletonKind) -> Self {
        Self {
            kind,
            sheared: false,
            powder_snow_ticks: 0,
            stray_conversion_ticks: 0,
            has_bow: true,
        }
    }

    #[inline]
    pub(super) fn is_sheared(&self) -> bool {
        self.sheared
    }

    #[inline]
    pub(super) fn set_sheared(&mut self, v: bool) {
        self.sheared = v;
    }

    #[inline]
    pub(super) fn set_has_bow(&mut self, v: bool) {
        self.has_bow = v;
    }

    #[inline]
    pub(super) fn has_bow(&self) -> bool {
        self.has_bow
    }

    #[inline]
    pub(super) fn is_stray_converting(&self) -> bool {
        self.stray_conversion_ticks > 0
    }

    /// Exact Vanilla 26.3 bow attack interval (`AbstractSkeleton` / `Bogged` / `Parched`).
    #[inline]
    pub fn attack_interval(kind: SkeletonKind, difficulty: u8) -> i32 {
        match (kind, difficulty >= 3) {
            (SkeletonKind::Bogged | SkeletonKind::Parched, true) => 50,
            (SkeletonKind::Bogged | SkeletonKind::Parched, false) => 70,
            (_, true) => 20,
            (_, false) => 40,
        }
    }

    /// Exact Vanilla 26.3 tipped arrow effect `(effect_id, duration_ticks, amplifier)`.
    #[inline]
    pub fn arrow_effect(kind: SkeletonKind) -> Option<(u8, i32, u8)> {
        match kind {
            SkeletonKind::Stray => Some((2, 600, 0)),    // Slowness I 30s
            SkeletonKind::Bogged => Some((19, 100, 0)),  // Poison I 5s
            SkeletonKind::Parched => Some((18, 600, 0)), // Weakness I 30s
            SkeletonKind::Skeleton => None,
        }
    }

    /// Vanilla `Parched.canBeAffected`: immune to Weakness (effect id 18).
    #[inline]
    pub fn immune_to_effect(kind: SkeletonKind, effect_id: u8) -> bool {
        kind == SkeletonKind::Parched && effect_id == 18
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.kind == SkeletonKind::Bogged {
            self.sheared = ctx.sheared;
        }
        if ctx.no_ai || self.kind != SkeletonKind::Skeleton {
            return out;
        }
        // Vanilla `Skeleton.freezingTracker`: 140t in powder_snow -> 300t conversion -> Stray (LevelEvent 1048).
        let bx = ctx.pos[0].floor() as i32;
        let by = ctx.pos[1].floor() as i32;
        let bz = ctx.pos[2].floor() as i32;
        let st = ctx.lookup.get_block(bx, by, bz);
        let in_powder_snow = super::super::sense::is_powder_snow_state(st);
        if self.stray_conversion_ticks > 0 {
            self.stray_conversion_ticks -= 1;
            if self.stray_conversion_ticks == 0 {
                out.level_event = Some((1048, [bx, by, bz], 0));
                out.convert_to = Some(("stray", "minecraft:entity.skeleton.converted_to_stray"));
            }
        } else if in_powder_snow {
            self.powder_snow_ticks += 1;
            if self.powder_snow_ticks >= 140 {
                self.stray_conversion_ticks = 300;
            }
        } else {
            self.powder_snow_ticks = 0;
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        match self.kind {
            SkeletonKind::Bogged => self.sheared as u64,
            SkeletonKind::Skeleton => self.is_stray_converting() as u64,
            _ => 0,
        }
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        match self.kind {
            SkeletonKind::Bogged if !only_non_default || self.sheared => {
                b = b.boolean(16, self.sheared); // Bogged.DATA_SHEARED
                (b, true)
            }
            SkeletonKind::Skeleton if !only_non_default || self.is_stray_converting() => {
                b = b.boolean(16, self.is_stray_converting()); // Skeleton.DATA_STRAY_CONVERSION_ID
                (b, true)
            }
            _ => (b, false),
        }
    }
}

// ---- Creeper, Spider, CaveSpider & Slime helpers ----

/// Vanilla `Creeper.causeFallDamage` swell acceleration.
#[inline]
pub fn creeper_fall_swell_add(fall_distance: f64, current_swell: i32, max_swell: i32) -> i32 {
    let next = current_swell + (fall_distance * 1.5) as i32;
    next.min((max_swell - 5).max(0))
}

/// Vanilla `CHARGED_CREEPER` skull drop mapping.
#[inline]
pub fn charged_creeper_skull_drop(victim_name: &str) -> Option<&'static str> {
    Some(match victim_name {
        "skeleton" => "skeleton_skull",
        "wither_skeleton" => "wither_skeleton_skull",
        "zombie" => "zombie_head",
        "creeper" => "creeper_head",
        "piglin" => "piglin_head",
        _ => return None,
    })
}

/// Vanilla `Spider.SpiderEffectsGroupData.setRandomEffect`: Hard difficulty spawn potion effect ID.
#[inline]
pub fn roll_spider_hard_effect(difficulty: u8, special_mult: f32, rng: &mut u64) -> Option<u8> {
    if difficulty < 3 || next_f32(rng) >= 0.1 * special_mult {
        return None;
    }
    Some(match next_int(rng, 5) {
        0 | 1 => 1,  // Speed
        2 => 5,      // Strength
        3 => 10,     // Regeneration
        _ => 14,     // Invisibility
    })
}

/// Vanilla `CaveSpider.doHurtTarget` Poison duration in ticks by difficulty.
#[inline]
pub fn cave_spider_poison_ticks(difficulty: u8) -> i32 {
    match difficulty {
        2 => 140, // 7s Normal
        3 => 300, // 15s Hard
        _ => 0,
    }
}

/// Vanilla `Slime.setSize` attribute formulas.
#[inline]
pub fn slime_stats_for_size(size: u8) -> (f32, f32, f32) {
    let s = size.clamp(1, 127) as f32;
    let max_hp = s * s;
    let speed = 0.2 + 0.1 * s;
    let damage = if size > 1 { s } else { 0.0 };
    (max_hp, speed, damage)
}

// ---- Witch (`net.minecraft.world.entity.monster.Witch`) ----

#[derive(Clone, Debug)]
pub(super) struct WitchBehavior {
    using_item: bool,
    using_time: i32,
    potion_kind: u8, // 1=WaterBreathing, 2=FireResistance, 3=Healing, 4=Swiftness
}

impl WitchBehavior {
    pub(super) fn new() -> Self {
        Self {
            using_item: false,
            using_time: 0,
            potion_kind: 0,
        }
    }

    #[inline]
    pub(super) fn is_drinking(&self) -> bool {
        self.using_item
    }

    /// Exact Vanilla `Witch.performRangedAttack` potion selection.
    pub fn select_throw_potion(
        target_is_raider: bool,
        dist: f64,
        target_hp: f32,
        has_slowness: bool,
        has_poison: bool,
        has_weakness: bool,
        rng: &mut u64,
    ) -> &'static str {
        if target_is_raider {
            if target_hp <= 4.0 {
                "healing"
            } else {
                "regeneration"
            }
        } else if dist >= 8.0 && !has_slowness {
            "slowness"
        } else if target_hp >= 8.0 && !has_poison {
            "poison"
        } else if dist <= 3.0 && !has_weakness && next_f32(rng) < 0.25 {
            "weakness"
        } else {
            "harming"
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        if self.using_item {
            out.speed_mult = Some(0.5);
            self.using_time -= 1;
            if self.using_time <= 0 {
                self.using_item = false;
                match self.potion_kind {
                    1 => out.grant_self_effect = Some((13, 3600, 0)), // Water Breathing
                    2 => out.grant_self_effect = Some((12, 3600, 0)), // Fire Resistance
                    3 => *ctx.health = (*ctx.health + 4.0).min(ctx.max_health), // Instant Health I
                    4 => out.grant_self_effect = Some((1, 3600, 0)),  // Speed
                    _ => {}
                }
                self.potion_kind = 0;
            }
        } else {
            let mut chosen = 0u8;
            if next_f32(ctx.rng) < 0.15 && ctx.in_water {
                chosen = 1;
            } else if next_f32(ctx.rng) < 0.15 && ctx.fire_ticks > 0 {
                chosen = 2;
            } else if next_f32(ctx.rng) < 0.05 && *ctx.health < ctx.max_health {
                chosen = 3;
            } else if next_f32(ctx.rng) < 0.5 {
                if let Some(MobTarget::Player(slot)) = *ctx.target {
                    if let Some(p) = ctx.players.by_slot(slot) {
                        if dist_sq(*ctx.pos, p.pos) > 121.0 {
                            chosen = 4;
                        }
                    }
                }
            }
            if chosen != 0 {
                self.potion_kind = chosen;
                self.using_item = true;
                self.using_time = 32;
                out.sound = Some(("minecraft:entity.witch.drink", 5, 1.0, 0.8 + next_f32(ctx.rng) * 0.4));
            }
        }
        if next_f32(ctx.rng) < 7.5E-4 {
            out.entity_event = Some(15); // EntityEvent.WITCH_HAT_MAGIC
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.using_item as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.using_item {
            b = b.boolean(17, self.using_item); // Witch.DATA_USING_ITEM (16=Raider.IS_CELEBRATING)
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Silverfish (`net.minecraft.world.entity.monster.Silverfish`) ----

#[derive(Clone, Debug)]
pub(super) struct SilverfishBehavior {
    wake_friends_ticks: i32,
    merge_cooldown: i32,
}

impl SilverfishBehavior {
    pub(super) fn new() -> Self {
        Self {
            wake_friends_ticks: 0,
            merge_cooldown: 40,
        }
    }

    #[inline]
    pub(super) fn is_waking_friends(&self) -> bool {
        self.wake_friends_ticks > 0
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        let mut out = HurtBehaviorOut::default();
        if ctx.has_living_attacker && self.wake_friends_ticks == 0 {
            self.wake_friends_ticks = 20;
            out.wake_silverfish = true;
        }
        out
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        // `SilverfishWakeUpFriendsGoal`: breaks a nearby infested block 20 ticks after hurt.
        if self.wake_friends_ticks > 0 {
            self.wake_friends_ticks -= 1;
            if self.wake_friends_ticks == 0 {
                let bx = ctx.pos[0].floor() as i32;
                let by = ctx.pos[1].floor() as i32;
                let bz = ctx.pos[2].floor() as i32;
                'scan: for dy in -5..=5 {
                    for dx in -10..=10 {
                        for dz in -10..=10 {
                            let st = ctx.lookup.get_block(bx + dx, by + dy, bz + dz);
                            if (mob_block_flags(st) & BLK_INFESTED) != 0 {
                                let new_st = if ctx.mob_griefing { 0 } else { host_for_infested(st) };
                                out.set_block = Some(([bx + dx, by + dy, bz + dz], new_st));
                                break 'scan;
                            }
                        }
                    }
                }
            }
            return out;
        }
        // `SilverfishMergeWithStoneGoal`: when idle and mob_griefing, merges into adjacent stone host.
        if ctx.target.is_none() && ctx.mob_griefing && ctx.nav.is_done() {
            self.merge_cooldown -= 1;
            if self.merge_cooldown <= 0 {
                self.merge_cooldown = 20;
                if next_int(ctx.rng, 10) == 0 {
                    let dirs = [(1, 0, 0), (-1, 0, 0), (0, 1, 0), (0, -1, 0), (0, 0, 1), (0, 0, -1)];
                    let (dx, dy, dz) = dirs[next_int(ctx.rng, 6) as usize];
                    let tx = ctx.pos[0].floor() as i32 + dx;
                    let ty = (ctx.pos[1] + 0.5).floor() as i32 + dy;
                    let tz = ctx.pos[2].floor() as i32 + dz;
                    let st = ctx.lookup.get_block(tx, ty, tz);
                    if (mob_block_flags(st) & BLK_SILVERFISH_HOST) != 0 {
                        if let Some(inf) = infested_for_host(st) {
                            out.set_block = Some(([tx, ty, tz], inf));
                            out.discard = true;
                        }
                    }
                }
            }
        }
        out
    }
}

fn silverfish_block_pairs() -> &'static [(u16, u16, u16, u16)] {
    static LUT: std::sync::OnceLock<Vec<(u16, u16, u16, u16)>> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        const PAIRS: [(&str, &str); 7] = [
            ("stone", "infested_stone"),
            ("cobblestone", "infested_cobblestone"),
            ("stone_bricks", "infested_stone_bricks"),
            ("mossy_stone_bricks", "infested_mossy_stone_bricks"),
            ("cracked_stone_bricks", "infested_cracked_stone_bricks"),
            ("chiseled_stone_bricks", "infested_chiseled_stone_bricks"),
            ("deepslate", "infested_deepslate"),
        ];
        let blocks = &rine_data::get().blocks;
        PAIRS
            .iter()
            .filter_map(|&(host, inf)| {
                let hb = blocks.block(host)?;
                let ib = blocks.block(inf)?;
                Some((hb.id as u16, hb.default_state as u16, ib.id as u16, ib.default_state as u16))
            })
            .collect()
    })
}

fn infested_for_host(st: u16) -> Option<u16> {
    let bid = rine_data::get().blocks.block_of(st).id as u16;
    silverfish_block_pairs()
        .iter()
        .find_map(|&(hid, _, _, ist)| (hid == bid).then_some(ist))
}

fn host_for_infested(st: u16) -> u16 {
    let bid = rine_data::get().blocks.block_of(st).id as u16;
    silverfish_block_pairs()
        .iter()
        .find_map(|&(_, hst, iid, _)| (iid == bid).then_some(hst))
        .unwrap_or(0)
}

// ---- Phantom (`net.minecraft.world.entity.monster.Phantom`) ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhantomPhase {
    Circle,
    Swoop,
}

#[derive(Clone, Debug)]
pub(super) struct PhantomBehavior {
    size: i32,
    phase: PhantomPhase,
    anchor: [f64; 3],
    anchor_init: bool,
    next_sweep_ticks: i32,
    circle_angle: f32,
    circle_dist: f32,
    circle_height: f32,
    clockwise: f32,
}

impl PhantomBehavior {
    pub(super) fn new(rng: &mut u64) -> Self {
        Self {
            size: 0,
            phase: PhantomPhase::Circle,
            anchor: [0.0; 3],
            anchor_init: false,
            next_sweep_ticks: 20,
            circle_angle: next_f32(rng) * std::f32::consts::TAU,
            circle_dist: 5.0 + next_f32(rng) * 10.0,
            circle_height: -4.0 + next_f32(rng) * 9.0,
            clockwise: if next_int(rng, 2) == 0 { 1.0 } else { -1.0 },
        }
    }

    #[inline]
    pub(super) fn size(&self) -> i32 {
        self.size
    }

    #[inline]
    pub(super) fn set_size(&mut self, s: i32) {
        self.size = s.clamp(0, 64);
    }

    #[inline]
    pub(super) fn attack_damage(&self) -> f32 {
        (6 + self.size) as f32
    }

    #[inline]
    pub(super) fn phase(&self) -> PhantomPhase {
        self.phase
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if !self.anchor_init {
            self.anchor = [ctx.pos[0], ctx.pos[1] + 5.0, ctx.pos[2]];
            self.anchor_init = true;
        }
        if ctx.no_ai {
            return out;
        }
        // Abort swoop if a cat is within 16 blocks (`PhantomSweepAttackGoal`).
        if self.phase == PhantomPhase::Swoop
            && ctx
                .mobs
                .nearest_matching(*ctx.pos, 16.0, ROLE_CAT_OCELOT, 0, ctx.eid, None)
                .is_some()
        {
            self.phase = PhantomPhase::Circle;
            self.next_sweep_ticks = (8 + next_int(ctx.rng, 4)) * 20;
            out.sound = Some(("minecraft:entity.cat.hiss", 6, 1.0, 1.0));
        }

        // Acquire nearest player within 64 blocks if none targeted.
        let target_snap = match *ctx.target {
            Some(MobTarget::Player(slot)) => ctx.players.by_slot(slot),
            _ => {
                if let Some((p, _)) = ctx.players.nearest_visible_player(*ctx.pos, 64.0, ctx.mob_name) {
                    *ctx.target = Some(MobTarget::Player(p.slot));
                    Some(p)
                } else {
                    None
                }
            }
        };

        if let Some(p) = target_snap {
            match self.phase {
                PhantomPhase::Circle => {
                    self.next_sweep_ticks -= 1;
                    if self.next_sweep_ticks <= 0 {
                        self.phase = PhantomPhase::Swoop;
                        self.anchor = [p.pos[0], (p.pos[1] + 20.0 + next_int(ctx.rng, 20) as f64).max(65.0), p.pos[2]];
                        self.next_sweep_ticks = (8 + next_int(ctx.rng, 4)) * 20;
                        out.sound = Some(("minecraft:entity.phantom.swoop", 5, 10.0, 0.95 + next_f32(ctx.rng) * 0.1));
                    } else {
                        self.circle_angle += self.clockwise * 0.08;
                        let tx = self.anchor[0] + (self.circle_angle.cos() * self.circle_dist) as f64;
                        let ty = self.anchor[1] + self.circle_height as f64;
                        let tz = self.anchor[2] + (self.circle_angle.sin() * self.circle_dist) as f64;
                        steer_flying(ctx.pos, ctx.vel, ctx.rot, [tx, ty, tz], 0.35);
                    }
                }
                PhantomPhase::Swoop => {
                    let goal = [p.pos[0], p.pos[1] + 0.9, p.pos[2]];
                    steer_flying(ctx.pos, ctx.vel, ctx.rot, goal, 0.55);
                    if dist_sq(*ctx.pos, goal) <= 2.25 {
                        out.attack_player = Some((p.slot, self.attack_damage()));
                        out.sound = Some(("minecraft:entity.phantom.bite", 5, 1.0, 1.0));
                        self.phase = PhantomPhase::Circle;
                    }
                }
            }
        } else {
            self.circle_angle += self.clockwise * 0.06;
            let tx = self.anchor[0] + (self.circle_angle.cos() * self.circle_dist) as f64;
            let ty = self.anchor[1] + self.circle_height as f64;
            let tz = self.anchor[2] + (self.circle_angle.sin() * self.circle_dist) as f64;
            steer_flying(ctx.pos, ctx.vel, ctx.rot, [tx, ty, tz], 0.25);
        }
        out.skip_goals = true;
        out
    }

    pub(super) fn on_hurt(&mut self) -> HurtBehaviorOut {
        if self.phase == PhantomPhase::Swoop {
            self.phase = PhantomPhase::Circle;
        }
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.size as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.size != 0 {
            b = b.varint(16, self.size); // Phantom.ID_SIZE
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Pillager (`net.minecraft.world.entity.monster.illager.Pillager`) ----

#[derive(Clone, Debug)]
pub(super) struct PillagerBehavior {
    charging: bool,
    charge_ticks: i32,
    attack_delay: i32,
    crossbow_broken: bool,
    patrol_captain: bool,
}

impl PillagerBehavior {
    pub(super) fn new() -> Self {
        Self {
            charging: false,
            charge_ticks: 0,
            attack_delay: 0,
            crossbow_broken: false,
            patrol_captain: false,
        }
    }

    #[inline]
    pub(super) fn is_charging_crossbow(&self) -> bool {
        self.charging
    }

    #[inline]
    pub(super) fn set_patrol_captain(&mut self, v: bool) {
        self.patrol_captain = v;
    }

    #[inline]
    pub(super) fn is_patrol_captain(&self) -> bool {
        self.patrol_captain
    }

    #[inline]
    pub(super) fn set_crossbow_broken(&mut self, v: bool) {
        self.crossbow_broken = v;
        if v {
            self.charging = false;
            self.charge_ticks = 0;
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai || self.crossbow_broken {
            self.charging = false;
            return out;
        }
        if ctx.target.is_none() {
            self.charging = false;
            self.charge_ticks = 0;
            return out;
        }
        if self.attack_delay > 0 {
            self.attack_delay -= 1;
            self.charging = false;
        } else if !self.charging {
            self.charging = true;
            self.charge_ticks = 0;
        } else {
            self.charge_ticks += 1;
            if self.charge_ticks >= 25 {
                self.charging = false;
                self.charge_ticks = 0;
                self.attack_delay = 20 + next_int(ctx.rng, 21);
                out.sound = Some(("minecraft:item.crossbow.shoot", 5, 1.0, 1.0));
            }
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.charging as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.charging {
            b = b.boolean(17, self.charging); // Pillager.IS_CHARGING_CROSSBOW (16=Raider.IS_CELEBRATING)
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Vindicator (`net.minecraft.world.entity.monster.illager.Vindicator`) ----

#[derive(Clone, Debug)]
pub(super) struct VindicatorBehavior {
    is_johnny: bool,
    door_pos: Option<[i32; 3]>,
    door_break_ticks: i32,
}

impl VindicatorBehavior {
    pub(super) fn new() -> Self {
        Self {
            is_johnny: false,
            door_pos: None,
            door_break_ticks: 0,
        }
    }

    #[inline]
    pub(super) fn is_johnny(&self) -> bool {
        self.is_johnny
    }

    #[inline]
    pub(super) fn set_johnny(&mut self, v: bool) {
        self.is_johnny = v;
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        // Johnny Easter Egg: attacks any nearby non-illager living entity (`VindicatorJohnnyAttackGoal`).
        if self.is_johnny && ctx.target.is_none() && (ctx.tick & 7) == 0 {
            use crate::game::entity::ai::mobs::{ROLE_ILLAGER, ROLE_LIVING_ANY};
            if let Some((m, _)) = ctx
                .mobs
                .nearest_matching(*ctx.pos, 16.0, ROLE_LIVING_ANY, ROLE_ILLAGER, ctx.eid, None)
            {
                *ctx.target = Some(MobTarget::Mob(m.eid));
            }
        }
        // VindicatorBreakDoorGoal on Normal/Hard (difficulty >= 2).
        if ctx.difficulty >= 2 && ctx.mob_griefing && ctx.target.is_some() {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            if self.door_pos.is_none() {
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    if (mob_block_flags(ctx.lookup.get_block(bx + dx, by, bz + dz)) & BLK_WOODEN_DOOR) != 0 {
                        self.door_pos = Some([bx + dx, by, bz + dz]);
                        self.door_break_ticks = 0;
                        break;
                    }
                }
            }
            if let Some(dp) = self.door_pos {
                if (mob_block_flags(ctx.lookup.get_block(dp[0], dp[1], dp[2])) & BLK_WOODEN_DOOR) == 0 {
                    self.door_pos = None;
                    self.door_break_ticks = 0;
                } else {
                    self.door_break_ticks += 1;
                    if self.door_break_ticks >= 240 {
                        out.set_block = Some((dp, 0));
                        out.level_event = Some((1021, dp, 0));
                        self.door_pos = None;
                        self.door_break_ticks = 0;
                    }
                }
            }
        }
        out
    }
}

// ---- Evoker & Illusioner (`SpellcasterIllager.java`, `Evoker.java`, `Illusioner.java`) ----

pub const SPELL_NONE: u8 = 0;
pub const SPELL_SUMMON_VEX: u8 = 1;
pub const SPELL_FANGS: u8 = 2;
pub const SPELL_WOLOLO: u8 = 3;
pub const SPELL_DISAPPEAR: u8 = 4;
pub const SPELL_BLINDNESS: u8 = 5;

#[derive(Clone, Debug)]
pub(super) struct SpellcasterBehavior {
    is_illusioner: bool,
    current_spell: u8,
    spell_ticks: i32,
    primary_cd: i32,
    secondary_cd: i32,
    wololo_cd: i32,
    last_blind_slot: Option<usize>,
}

impl SpellcasterBehavior {
    pub(super) fn new(is_illusioner: bool) -> Self {
        Self {
            is_illusioner,
            current_spell: SPELL_NONE,
            spell_ticks: 0,
            primary_cd: 40,
            secondary_cd: 100,
            wololo_cd: 100,
            last_blind_slot: None,
        }
    }

    #[inline]
    pub(super) fn current_spell(&self) -> u8 {
        self.current_spell
    }

    /// Computes Vanilla `Evoker.EvokerAttackSpellGoal` fang spawn offsets:
    /// close (<3 blocks): inner ring (5 @ r=1.5, delay 0) + outer ring (8 @ r=2.5, delay 3);
    /// far (>=3 blocks): 16 fangs in a line (`1.25*(i+1)`, delay `i`).
    pub fn evoker_fang_pattern(
        evoker_pos: [f64; 3],
        target_pos: [f64; 3],
        out_buf: &mut [([f64; 2], f32, i32); 16],
    ) -> usize {
        let dx = target_pos[0] - evoker_pos[0];
        let dz = target_pos[2] - evoker_pos[2];
        let angle_to = dz.atan2(dx) as f32;
        let d2 = dx * dx + dz * dz;
        if d2 < 9.0 {
            let mut n = 0;
            for i in 0..5 {
                let a = angle_to + (i as f32) * std::f32::consts::PI * 0.4;
                out_buf[n] = (
                    [evoker_pos[0] + (a.cos() as f64) * 1.5, evoker_pos[2] + (a.sin() as f64) * 1.5],
                    a,
                    0,
                );
                n += 1;
            }
            for i in 0..8 {
                let a = angle_to
                    + (i as f32) * std::f32::consts::TAU / 8.0
                    + (std::f32::consts::TAU / 5.0);
                out_buf[n] = (
                    [evoker_pos[0] + (a.cos() as f64) * 2.5, evoker_pos[2] + (a.sin() as f64) * 2.5],
                    a,
                    3,
                );
                n += 1;
            }
            n
        } else {
            for (i, slot) in out_buf.iter_mut().enumerate() {
                let reach = 1.25 * (i as f64 + 1.0);
                *slot = (
                    [
                        evoker_pos[0] + (angle_to.cos() as f64) * reach,
                        evoker_pos[2] + (angle_to.sin() as f64) * reach,
                    ],
                    angle_to,
                    i as i32,
                );
            }
            16
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.primary_cd > 0 {
            self.primary_cd -= 1;
        }
        if self.secondary_cd > 0 {
            self.secondary_cd -= 1;
        }
        if self.wololo_cd > 0 {
            self.wololo_cd -= 1;
        }
        if ctx.no_ai {
            return out;
        }
        if self.spell_ticks > 0 {
            self.spell_ticks -= 1;
            if self.spell_ticks == 0 {
                match self.current_spell {
                    SPELL_DISAPPEAR => {
                        out.grant_self_effect = Some((14, 1200, 0)); // Invisibility 60s
                        out.sound = Some(("minecraft:entity.illusioner.cast_spell", 5, 1.0, 1.0));
                    }
                    SPELL_BLINDNESS => {
                        if let Some(MobTarget::Player(slot)) = *ctx.target {
                            out.grant_player_effect = Some((slot, 15, 400, 0)); // Blindness 20s
                            self.last_blind_slot = Some(slot);
                        }
                        out.sound = Some(("minecraft:entity.illusioner.cast_spell", 5, 1.0, 1.0));
                    }
                    SPELL_FANGS | SPELL_SUMMON_VEX | SPELL_WOLOLO => {
                        out.sound = Some(("minecraft:entity.evoker.cast_spell", 5, 1.0, 1.0));
                    }
                    _ => {}
                }
                self.current_spell = SPELL_NONE;
            }
            return out;
        }

        if self.is_illusioner {
            if let Some(MobTarget::Player(slot)) = *ctx.target {
                if self.primary_cd == 0 {
                    self.current_spell = SPELL_DISAPPEAR;
                    self.spell_ticks = 20;
                    self.primary_cd = 340;
                    out.sound = Some(("minecraft:entity.illusioner.prepare_mirror", 5, 1.0, 1.0));
                } else if self.secondary_cd == 0 && ctx.difficulty >= 3 && self.last_blind_slot != Some(slot) {
                    self.current_spell = SPELL_BLINDNESS;
                    self.spell_ticks = 20;
                    self.secondary_cd = 180;
                    out.sound = Some(("minecraft:entity.illusioner.prepare_blindness", 5, 1.0, 1.0));
                }
            }
        } else if ctx.target.is_some() {
            if self.secondary_cd == 0 {
                self.current_spell = SPELL_SUMMON_VEX;
                self.spell_ticks = 100;
                self.secondary_cd = 340;
                out.sound = Some(("minecraft:entity.evoker.prepare_summon", 5, 1.0, 1.0));
            } else if self.primary_cd == 0 {
                self.current_spell = SPELL_FANGS;
                self.spell_ticks = 40;
                self.primary_cd = 100;
                out.sound = Some(("minecraft:entity.evoker.prepare_attack", 5, 1.0, 1.0));
            }
        } else if self.wololo_cd == 0
            && ctx.mob_griefing
            && ctx
                .mobs
                .nearest_matching(*ctx.pos, 16.0, ROLE_SHEEP, 0, ctx.eid, None)
                .is_some()
        {
            self.current_spell = SPELL_WOLOLO;
            self.spell_ticks = 60;
            self.wololo_cd = 140;
            out.sound = Some(("minecraft:entity.evoker.prepare_wololo", 5, 1.0, 1.0));
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        u64::from(self.current_spell)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.current_spell != SPELL_NONE {
            b = b.byte(17, self.current_spell); // SpellcasterIllager.DATA_SPELL_CASTING_ID
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Ravager (`net.minecraft.world.entity.monster.Ravager`) ----

#[derive(Clone, Debug)]
pub(super) struct RavagerBehavior {
    attack_tick: i32,
    stunned_tick: i32,
    roar_tick: i32,
}

impl RavagerBehavior {
    pub(super) fn new() -> Self {
        Self {
            attack_tick: 0,
            stunned_tick: 0,
            roar_tick: 0,
        }
    }

    #[inline]
    pub(super) fn is_stunned(&self) -> bool {
        self.stunned_tick > 0
    }

    #[inline]
    pub(super) fn is_roaring(&self) -> bool {
        self.roar_tick > 0
    }

    /// Vanilla `Ravager.blockedByItem`: 50% chance to become stunned for 40 ticks -> roar!
    pub(super) fn on_blocked_by_shield(&mut self, rng: &mut u64) -> (bool, Option<i8>) {
        if self.roar_tick == 0 && next_f64(rng) < 0.5 {
            self.stunned_tick = 40;
            (true, Some(39)) // EntityEvent.RAVAGER_STUNNED
        } else {
            (false, None)
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.attack_tick > 0 {
            self.attack_tick -= 1;
        }
        if self.roar_tick > 0 {
            self.roar_tick -= 1;
            if self.roar_tick == 10 {
                out.entity_event = Some(69); // EntityEvent.RAVAGER_ROARED
                if let Some((p, d2)) = ctx.players.nearest(*ctx.pos, 4.5) {
                    if d2 <= 20.25 {
                        out.attack_player = Some((p.slot, 6.0));
                    }
                }
            }
            ctx.nav.stop();
            out.skip_goals = true;
            return out;
        }
        if self.stunned_tick > 0 {
            self.stunned_tick -= 1;
            ctx.nav.stop();
            out.skip_goals = true;
            if self.stunned_tick == 0 {
                self.roar_tick = 20;
                out.sound = Some(("minecraft:entity.ravager.roar", 5, 1.0, 1.0));
            }
            return out;
        }
        // Destroy leaves around hitbox when moving & mob_griefing enabled.
        if ctx.mob_griefing && (ctx.vel[0].abs() > 0.02 || ctx.vel[2].abs() > 0.02) {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            'leaves: for dy in 0..=2 {
                for dx in -1..=1 {
                    for dz in -1..=1 {
                        let st = ctx.lookup.get_block(bx + dx, by + dy, bz + dz);
                        if (mob_block_flags(st) & BLK_RAVAGER_BREAKABLE) != 0 {
                            out.set_block = Some(([bx + dx, by + dy, bz + dz], 0));
                            break 'leaves;
                        }
                    }
                }
            }
        }
        out
    }
}

// ---- Vex (`net.minecraft.world.entity.monster.Vex`) ----

#[derive(Clone, Debug)]
pub(super) struct VexBehavior {
    charging: bool,
    has_limited_life: bool,
    limited_life_ticks: i32,
    bound_origin: Option<[i32; 3]>,
}

impl VexBehavior {
    pub(super) fn new() -> Self {
        Self {
            charging: false,
            has_limited_life: false,
            limited_life_ticks: 0,
            bound_origin: None,
        }
    }

    #[inline]
    pub(super) fn set_limited_life(&mut self, ticks: i32) {
        self.has_limited_life = true;
        self.limited_life_ticks = ticks;
    }

    #[inline]
    pub(super) fn set_bound_origin(&mut self, pos: [i32; 3]) {
        self.bound_origin = Some(pos);
    }

    #[inline]
    pub(super) fn is_charging(&self) -> bool {
        self.charging
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.has_limited_life {
            self.limited_life_ticks -= 1;
            if self.limited_life_ticks <= 0 {
                self.limited_life_ticks = 20;
                out.hurt_self = Some((1.0, "starve"));
            }
        }
        if ctx.no_ai {
            return out;
        }
        // Charge target (`VexChargeAttackGoal`) -> sets DATA_FLAGS_ID bit 0 (red charging texture).
        if let Some(MobTarget::Player(slot)) = *ctx.target {
            if let Some(p) = ctx.players.by_slot(slot) {
                let d2 = dist_sq(*ctx.pos, p.pos);
                if d2 > 4.0 && d2 < 256.0 {
                    if !self.charging {
                        self.charging = true;
                        out.sound = Some(("minecraft:entity.vex.charge", 5, 1.0, 1.0));
                    }
                    steer_flying(ctx.pos, ctx.vel, ctx.rot, [p.pos[0], p.eye_y, p.pos[2]], 0.35);
                } else {
                    self.charging = false;
                }
            } else {
                self.charging = false;
            }
        } else {
            self.charging = false;
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.charging as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let flags = u8::from(self.charging);
        if !only_non_default || flags != 0 {
            b = b.byte(16, flags); // Vex.DATA_FLAGS_ID
            (b, true)
        } else {
            (b, false)
        }
    }
}

#[inline]
fn steer_flying(pos: &[f64; 3], vel: &mut [f64; 3], rot: &mut [f32; 2], goal: [f64; 3], speed: f64) {
    let dx = goal[0] - pos[0];
    let dy = goal[1] - pos[1];
    let dz = goal[2] - pos[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-3);
    vel[0] += (dx / len * speed - vel[0]) * 0.2;
    vel[1] += (dy / len * speed - vel[1]) * 0.2;
    vel[2] += (dz / len * speed - vel[2]) * 0.2;
    rot[0] = (dz.atan2(dx).to_degrees() as f32) - 90.0;
}
