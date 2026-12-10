//! Vanilla 26.3 per-species state machines for tameable, neutral, trader, and golem mobs:
//! `cat`, `ocelot`, `fox`, `goat`, `panda`, `parrot`, `polar_bear`, `wolf`,
//! `wandering_trader`, `iron_golem`, `snow_golem`.

use super::{
    BehaviorTickCtx, BehaviorTickOut, HurtBehaviorCtx, HurtBehaviorOut, MobQuery, POSE_LONG_JUMPING,
    POSE_STANDING,
};
use crate::game::entity::ai::mobs::{
    next_f32, next_f64, next_int, FOOD_WOLF_BEG, ROLE_BABY, ROLE_MONSTER, ROLE_POLAR_BEAR, ROLE_VILLAGER,
};
use crate::game::entity::ai::path_type::{table, BlockLookup, PT_SOLID};
use crate::game::entity::ai::sense::{
    dist_sq, mob_block_flags, MobTarget, BLK_BED, BLK_CAT_SIT, BLK_JUKEBOX, BLK_SWEET_BERRY_RIPE,
};
use crate::out;
use uuid::Uuid;

// ---- Cat (`net.minecraft.world.entity.animal.feline.Cat`) ----

#[derive(Clone, Debug)]
pub(super) struct CatBehavior {
    is_lying: bool,
    relax_state_one: bool,
    target_block: Option<[i32; 3]>,
    scan_cooldown: i32,
    purr_timer: i32,
}

impl CatBehavior {
    pub(super) fn new() -> Self {
        Self {
            is_lying: false,
            relax_state_one: false,
            target_block: None,
            scan_cooldown: 40,
            purr_timer: 0,
        }
    }

    #[inline]
    pub(super) fn is_lying(&self) -> bool {
        self.is_lying
    }

    /// Exact Vanilla 26.3 `gameplay/cat_morning_gift` loot table (total weight 62).
    pub fn roll_morning_gift(rng: &mut u64) -> &'static str {
        let r = next_int(rng, 62);
        if r < 10 {
            "rabbit_hide"
        } else if r < 20 {
            "rabbit_foot"
        } else if r < 30 {
            "chicken"
        } else if r < 40 {
            "feather"
        } else if r < 50 {
            "rotten_flesh"
        } else if r < 60 {
            "string"
        } else {
            "phantom_membrane"
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai || !ctx.tamed {
            self.is_lying = false;
            self.relax_state_one = false;
            return out;
        }
        if ctx.sitting {
            self.is_lying = false;
            self.target_block = None;
            return out;
        }
        let bx = ctx.pos[0].floor() as i32;
        let by = ctx.pos[1].floor() as i32;
        let bz = ctx.pos[2].floor() as i32;
        let under_flags = mob_block_flags(ctx.lookup.get_block(bx, by, bz))
            | mob_block_flags(ctx.lookup.get_block(bx, by - 1, bz));
        let on_bed = (under_flags & BLK_BED) != 0;
        let on_sit_block = (under_flags & BLK_CAT_SIT) != 0;

        if on_bed || on_sit_block {
            self.is_lying = on_bed;
            self.relax_state_one = on_bed;
            self.purr_timer += 1;
            if self.purr_timer >= 60 {
                self.purr_timer = 0;
                if next_int(ctx.rng, 3) == 0 {
                    out.sound = Some(("minecraft:entity.cat.purr", 6, 0.6, 1.0));
                }
            }
            return out;
        }

        self.is_lying = false;
        self.relax_state_one = false;
        self.scan_cooldown -= 1;
        if self.scan_cooldown <= 0 {
            self.scan_cooldown = 80;
            self.target_block = find_nearby_flagged_block(ctx.lookup, bx, by, bz, 6, 2, BLK_BED | BLK_CAT_SIT);
        }
        if let Some(tp) = self.target_block {
            let d2 = dist_sq(*ctx.pos, [tp[0] as f64 + 0.5, tp[1] as f64 + 0.5, tp[2] as f64 + 0.5]);
            if d2 > 1.2 && d2 < 64.0 {
                ctx.move_ctrl
                    .set_wanted_pos(tp[0] as f64 + 0.5, tp[1] as f64 + 1.0, tp[2] as f64 + 0.5, 0.8);
            } else if d2 >= 64.0 {
                self.target_block = None;
            }
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.is_lying as u64) | ((self.relax_state_one as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.is_lying {
            b = b.boolean(21, self.is_lying); // Cat.IS_LYING
            wrote = true;
        }
        if !only_non_default || self.relax_state_one {
            b = b.boolean(22, self.relax_state_one); // Cat.RELAX_STATE_ONE
            wrote = true;
        }
        (b, wrote)
    }
}

// ---- Ocelot (`net.minecraft.world.entity.animal.feline.Ocelot`) ----

#[derive(Clone, Debug)]
pub(super) struct OcelotBehavior {
    trusting: bool,
}

impl OcelotBehavior {
    pub(super) fn new() -> Self {
        Self { trusting: false }
    }

    #[inline]
    pub(super) fn is_trusting(&self) -> bool {
        self.trusting
    }

    pub(super) fn try_trust(&mut self, rng: &mut u64) -> (bool, i8) {
        if self.trusting {
            return (true, 41);
        }
        if next_int(rng, 3) == 0 {
            self.trusting = true;
            (true, 41)
        } else {
            (false, 40)
        }
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.trusting as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.trusting {
            b = b.boolean(18, self.trusting); // Ocelot.DATA_TRUSTING
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Fox (`net.minecraft.world.entity.animal.fox.Fox`) ----

pub const FOX_FLAG_SITTING: u8 = 0x01;
pub const FOX_FLAG_CROUCHING: u8 = 0x04;
pub const FOX_FLAG_POUNCING: u8 = 0x10;
pub const FOX_FLAG_SLEEPING: u8 = 0x20;
pub const FOX_FLAG_FACEPLANTED: u8 = 0x40;

#[derive(Clone, Debug)]
pub(super) struct FoxBehavior {
    flags: u8,
    trusted: [Option<Uuid>; 2],
    held_food_ticks: i32,
    has_held_food: bool,
    berry_cooldown: i32,
    pounce_cooldown: i32,
}

impl FoxBehavior {
    pub(super) fn new() -> Self {
        Self {
            flags: 0,
            trusted: [None, None],
            held_food_ticks: 0,
            has_held_food: false,
            berry_cooldown: 40,
            pounce_cooldown: 0,
        }
    }

    #[inline]
    pub(super) fn is_sleeping(&self) -> bool {
        (self.flags & FOX_FLAG_SLEEPING) != 0
    }

    pub(super) fn add_trusted(&mut self, uuid: Uuid) {
        if self.trusted[0] == Some(uuid) || self.trusted[1] == Some(uuid) {
            return;
        }
        if self.trusted[0].is_none() {
            self.trusted[0] = Some(uuid);
        } else {
            self.trusted[1] = Some(uuid);
        }
    }

    #[inline]
    pub(super) fn trusts(&self, uuid: Uuid) -> bool {
        self.trusted[0] == Some(uuid) || self.trusted[1] == Some(uuid)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai {
            return out;
        }
        if self.pounce_cooldown > 0 {
            self.pounce_cooldown -= 1;
        }
        if self.has_held_food && !self.is_sleeping() {
            self.held_food_ticks += 1;
            if self.held_food_ticks > 600 {
                self.has_held_food = false;
                self.held_food_ticks = 0;
                out.entity_event = Some(45);
                out.sound = Some(("minecraft:entity.fox.eat", 6, 1.0, 1.0));
                *ctx.health = (*ctx.health + 2.0).min(ctx.max_health);
            }
        }
        let tod = ctx.day_time.rem_euclid(24000);
        let is_day = tod < 12000;
        let threat_near = ctx
            .players
            .nearest(ctx.dim, *ctx.pos, 12.0)
            .is_some_and(|(p, _)| !self.trusts(p.uuid) && !p.sneaking);
        if self.is_sleeping() {
            if !is_day || threat_near || ctx.hurt_time > 0 || ctx.in_water || ctx.target.is_some() {
                self.flags &= !FOX_FLAG_SLEEPING;
            } else {
                ctx.nav.stop();
                ctx.vel[0] *= 0.2;
                ctx.vel[2] *= 0.2;
                out.skip_goals = true;
                return out;
            }
        } else if is_day
            && *ctx.on_ground
            && !ctx.in_water
            && !threat_near
            && ctx.target.is_none()
            && next_int(ctx.rng, 140) == 0
        {
            let bx = ctx.pos[0].floor() as i32;
            let by = ctx.pos[1].floor() as i32;
            let bz = ctx.pos[2].floor() as i32;
            let shaded = (1..=12).any(|dy| (table().flags(ctx.lookup.get_block(bx, by + dy, bz)) & PT_SOLID) != 0);
            if shaded {
                self.flags |= FOX_FLAG_SLEEPING;
                ctx.nav.stop();
                out.skip_goals = true;
                return out;
            }
        }
        if (self.flags & FOX_FLAG_POUNCING) != 0 && *ctx.on_ground {
            self.flags &= !(FOX_FLAG_POUNCING | FOX_FLAG_CROUCHING);
        }
        if self.pounce_cooldown == 0 && *ctx.on_ground {
            if let Some(MobTarget::Mob(teid)) = *ctx.target {
                if let Some(prey) = ctx.mobs.by_eid(teid) {
                    let d2 = dist_sq(*ctx.pos, prey.pos);
                    if (4.0..=36.0).contains(&d2) {
                        let dx = prey.pos[0] - ctx.pos[0];
                        let dz = prey.pos[2] - ctx.pos[2];
                        let len = (dx * dx + dz * dz).sqrt().max(1e-4);
                        ctx.vel[0] = (dx / len) * 0.45;
                        ctx.vel[1] = 0.65;
                        ctx.vel[2] = (dz / len) * 0.45;
                        *ctx.on_ground = false;
                        self.flags |= FOX_FLAG_POUNCING;
                        self.pounce_cooldown = 80;
                    }
                }
            }
        }
        if ctx.mob_griefing && ctx.target.is_none() {
            self.berry_cooldown -= 1;
            if self.berry_cooldown <= 0 {
                self.berry_cooldown = 100;
                let bx = ctx.pos[0].floor() as i32;
                let by = ctx.pos[1].floor() as i32;
                let bz = ctx.pos[2].floor() as i32;
                if let Some(bp) = find_nearby_flagged_block(ctx.lookup, bx, by, bz, 2, 1, BLK_SWEET_BERRY_RIPE) {
                    if let Some(binfo) = rine_data::get().blocks.block("sweet_berry_bush") {
                        out.set_block = Some((bp, binfo.default_state as u16 + 1));
                        out.drop_item = Some(("sweet_berries", 1 + next_int(ctx.rng, 2) as u8));
                        out.sound = Some(("minecraft:block.sweet_berry_bush.pick_berries", 6, 1.0, 1.0));
                    }
                }
            }
        }
        out
    }

    pub(super) fn on_hurt(&mut self) -> HurtBehaviorOut {
        self.flags &= !(FOX_FLAG_SLEEPING | FOX_FLAG_SITTING | FOX_FLAG_FACEPLANTED);
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        let mut h = u64::from(self.flags);
        if let Some(u) = self.trusted[0] {
            h ^= u.as_u128() as u64;
        }
        if let Some(u) = self.trusted[1] {
            h ^= (u.as_u128() >> 64) as u64;
        }
        h
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.flags != 0 {
            b = b.byte(19, self.flags);
            wrote = true;
        }
        if !only_non_default || self.trusted[0].is_some() {
            b = b.optional_uuid(20, self.trusted[0]);
            wrote = true;
        }
        if !only_non_default || self.trusted[1].is_some() {
            b = b.optional_uuid(21, self.trusted[1]);
            wrote = true;
        }
        (b, wrote)
    }
}

// ---- Goat (`net.minecraft.world.entity.animal.goat.Goat`) ----

#[derive(Clone, Debug)]
pub(super) struct GoatBehavior {
    screaming: bool,
    has_left_horn: bool,
    has_right_horn: bool,
    ram_cooldown: i32,
    ram_prep_ticks: i32,
    ram_charging: bool,
    ram_target: Option<[f64; 3]>,
    long_jump_cooldown: i32,
    pose: u8,
}

impl GoatBehavior {
    pub(super) fn new(rng: &mut u64) -> Self {
        let screaming = next_f64(rng) < 0.02;
        Self {
            screaming,
            has_left_horn: true,
            has_right_horn: true,
            ram_cooldown: if screaming { 100 + next_int(rng, 200) } else { 600 + next_int(rng, 1800) },
            ram_prep_ticks: 0,
            ram_charging: false,
            ram_target: None,
            long_jump_cooldown: 200 + next_int(rng, 400),
            pose: POSE_STANDING,
        }
    }

    #[inline]
    pub(super) fn is_screaming(&self) -> bool {
        self.screaming
    }

    #[inline]
    pub(super) fn set_screaming(&mut self, v: bool) {
        self.screaming = v;
    }

    #[inline]
    pub(super) fn horns(&self) -> (bool, bool) {
        (self.has_left_horn, self.has_right_horn)
    }

    #[inline]
    pub(super) fn set_horns(&mut self, left: bool, right: bool) {
        self.has_left_horn = left;
        self.has_right_horn = right;
    }

    pub(super) fn drop_horn(&mut self, rng: &mut u64) -> bool {
        match (self.has_left_horn, self.has_right_horn) {
            (false, false) => false,
            (true, false) => { self.has_left_horn = false; true }
            (false, true) => { self.has_right_horn = false; true }
            (true, true) => {
                if next_int(rng, 2) == 0 { self.has_left_horn = false; } else { self.has_right_horn = false; }
                true
            }
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai || ctx.is_baby {
            return out;
        }
        if self.pose == POSE_LONG_JUMPING && *ctx.on_ground {
            self.pose = POSE_STANDING;
        }
        if self.ram_prep_ticks > 0 {
            self.ram_prep_ticks -= 1;
            ctx.nav.stop();
            out.skip_goals = true;
            if self.ram_prep_ticks == 0 {
                self.ram_charging = true;
            }
            return out;
        }
        if self.ram_charging {
            if let Some(tp) = self.ram_target {
                let dx = tp[0] - ctx.pos[0];
                let dz = tp[2] - ctx.pos[2];
                let dist = (dx * dx + dz * dz).sqrt();
                if dist < 1.25 {
                    self.ram_charging = false;
                    self.ram_target = None;
                    out.entity_event = Some(59);
                    if let Some((p, d2)) = ctx.players.nearest(ctx.dim, *ctx.pos, 2.2) {
                        if d2 <= 4.84 {
                            out.attack_player = Some((p.slot, 2.0));
                            let s = if self.screaming {
                                "minecraft:entity.goat.screaming.ram_impact"
                            } else {
                                "minecraft:entity.goat.ram_impact"
                            };
                            out.sound = Some((s, 6, 1.0, 1.0));
                        }
                    } else if self.drop_horn(ctx.rng) {
                        out.drop_item = Some(("goat_horn", 1));
                        out.sound = Some(("minecraft:entity.goat.horn_break", 6, 1.0, 1.0));
                    }
                    self.ram_cooldown = if self.screaming { 100 + next_int(ctx.rng, 200) } else { 600 + next_int(ctx.rng, 1800) };
                } else {
                    let (nx, nz) = (dx / dist, dz / dist);
                    let ax = (ctx.pos[0] + nx * 0.9).floor() as i32;
                    let ay = (ctx.pos[1] + 0.5).floor() as i32;
                    let az = (ctx.pos[2] + nz * 0.9).floor() as i32;
                    if (table().flags(ctx.lookup.get_block(ax, ay, az)) & PT_SOLID) != 0 {
                        self.ram_charging = false;
                        self.ram_target = None;
                        out.entity_event = Some(59);
                        if self.drop_horn(ctx.rng) {
                            out.drop_item = Some(("goat_horn", 1));
                            out.sound = Some(("minecraft:entity.goat.horn_break", 6, 1.0, 1.0));
                        }
                        self.ram_cooldown = 600;
                    } else {
                        ctx.vel[0] = nx * 0.55;
                        ctx.vel[2] = nz * 0.55;
                        out.skip_goals = true;
                    }
                }
                return out;
            }
            self.ram_charging = false;
        }
        self.ram_cooldown -= 1;
        if self.ram_cooldown <= 0 && *ctx.on_ground && !ctx.in_water {
            if let Some((p, d2)) = ctx.players.nearest(ctx.dim, *ctx.pos, 16.0) {
                if d2 >= 16.0 {
                    self.ram_target = Some(p.pos);
                    self.ram_prep_ticks = 20;
                    out.entity_event = Some(58);
                    let s = if self.screaming {
                        "minecraft:entity.goat.screaming.prepare_ram"
                    } else {
                        "minecraft:entity.goat.prepare_ram"
                    };
                    out.sound = Some((s, 6, 1.0, 1.0));
                    out.skip_goals = true;
                    return out;
                }
            }
            self.ram_cooldown = 100;
        }
        self.long_jump_cooldown -= 1;
        if self.long_jump_cooldown <= 0 && *ctx.on_ground && !ctx.in_water {
            let angle = next_f64(ctx.rng) * std::f64::consts::TAU;
            ctx.vel[0] = angle.cos() * 0.42;
            ctx.vel[1] = 0.72;
            ctx.vel[2] = angle.sin() * 0.42;
            *ctx.on_ground = false;
            self.pose = POSE_LONG_JUMPING;
            self.long_jump_cooldown = 400 + next_int(ctx.rng, 400);
            let s = if self.screaming {
                "minecraft:entity.goat.screaming.long_jump"
            } else {
                "minecraft:entity.goat.long_jump"
            };
            out.sound = Some((s, 6, 1.0, 1.0));
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.screaming as u64)
            | ((self.has_left_horn as u64) << 1)
            | ((self.has_right_horn as u64) << 2)
            | ((self.pose as u64) << 3)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.pose != POSE_STANDING {
            b = b.pose(6, i32::from(self.pose));
            wrote = true;
        }
        if !only_non_default || self.screaming {
            b = b.boolean(18, self.screaming);
            wrote = true;
        }
        if !only_non_default || !self.has_left_horn {
            b = b.boolean(19, self.has_left_horn);
            wrote = true;
        }
        if !only_non_default || !self.has_right_horn {
            b = b.boolean(20, self.has_right_horn);
            wrote = true;
        }
        (b, wrote)
    }
}

// ---- Panda (`net.minecraft.world.entity.animal.panda.Panda`) ----

pub const PANDA_GENE_NORMAL: u8 = 0;
pub const PANDA_GENE_LAZY: u8 = 1;
pub const PANDA_GENE_WORRIED: u8 = 2;
pub const PANDA_GENE_PLAYFUL: u8 = 3;
pub const PANDA_GENE_BROWN: u8 = 4;
pub const PANDA_GENE_WEAK: u8 = 5;
pub const PANDA_GENE_AGGRESSIVE: u8 = 6;

const PANDA_FLAG_SNEEZE: u8 = 0x02;
const PANDA_FLAG_ROLL: u8 = 0x04;
const PANDA_FLAG_SIT: u8 = 0x08;
const PANDA_FLAG_ON_BACK: u8 = 0x10;

#[inline]
pub fn panda_gene_is_recessive(gene: u8) -> bool {
    gene == PANDA_GENE_BROWN || gene == PANDA_GENE_WEAK
}

pub fn random_panda_gene(rng: &mut u64) -> u8 {
    match next_int(rng, 16) {
        0 => PANDA_GENE_LAZY,
        1 => PANDA_GENE_WORRIED,
        2 => PANDA_GENE_PLAYFUL,
        4 => PANDA_GENE_AGGRESSIVE,
        3 | 5..=8 => PANDA_GENE_WEAK,
        9..=10 => PANDA_GENE_BROWN,
        _ => PANDA_GENE_NORMAL,
    }
}

#[inline]
pub fn panda_variant_from_genes(main: u8, hidden: u8) -> u8 {
    if panda_gene_is_recessive(main) {
        if main == hidden { main } else { PANDA_GENE_NORMAL }
    } else {
        main
    }
}

pub fn breed_panda_genes(a_main: u8, a_hid: u8, b_main: u8, b_hid: u8, rng: &mut u64) -> (u8, u8) {
    let g1 = if next_int(rng, 32) == 0 {
        random_panda_gene(rng)
    } else if next_int(rng, 2) == 0 {
        a_main
    } else {
        a_hid
    };
    let g2 = if next_int(rng, 32) == 0 {
        random_panda_gene(rng)
    } else if next_int(rng, 2) == 0 {
        b_main
    } else {
        b_hid
    };
    if next_int(rng, 2) == 0 { (g1, g2) } else { (g2, g1) }
}

#[derive(Clone, Debug)]
pub(super) struct PandaBehavior {
    main_gene: u8,
    hidden_gene: u8,
    unhappy_counter: i32,
    sneeze_counter: i32,
    eat_counter: i32,
    flags: u8,
    roll_ticks: i32,
    action_cooldown: i32,
}

impl PandaBehavior {
    pub(super) fn new(rng: &mut u64) -> Self {
        Self {
            main_gene: random_panda_gene(rng),
            hidden_gene: random_panda_gene(rng),
            unhappy_counter: 0,
            sneeze_counter: 0,
            eat_counter: 0,
            flags: 0,
            roll_ticks: 0,
            action_cooldown: 80 + next_int(rng, 160),
        }
    }

    #[inline]
    pub(super) fn genes(&self) -> (u8, u8) {
        (self.main_gene, self.hidden_gene)
    }

    #[inline]
    pub(super) fn set_genes(&mut self, main: u8, hidden: u8) {
        self.main_gene = main.min(PANDA_GENE_AGGRESSIVE);
        self.hidden_gene = hidden.min(PANDA_GENE_AGGRESSIVE);
    }

    #[inline]
    pub(super) fn expressed_gene(&self) -> u8 {
        panda_variant_from_genes(self.main_gene, self.hidden_gene)
    }

    #[inline]
    pub(super) fn stand_up_from_back(&mut self) -> bool {
        if (self.flags & PANDA_FLAG_ON_BACK) != 0 {
            self.flags &= !PANDA_FLAG_ON_BACK;
            true
        } else {
            false
        }
    }

    #[inline]
    pub(super) fn start_eating(&mut self) {
        self.flags |= PANDA_FLAG_SIT;
        self.flags &= !PANDA_FLAG_ON_BACK;
        self.eat_counter = 1;
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.unhappy_counter > 0 {
            self.unhappy_counter -= 1;
        }
        if self.eat_counter > 0 {
            self.eat_counter += 1;
            if self.eat_counter % 4 == 0 {
                out.sound = Some(("minecraft:entity.panda.eat", 6, 0.5, 1.0));
            }
            if self.eat_counter > 80 {
                self.eat_counter = 0;
                self.flags &= !PANDA_FLAG_SIT;
            }
        }
        if ctx.no_ai {
            return out;
        }
        let gene = self.expressed_gene();
        if (self.flags & PANDA_FLAG_SNEEZE) != 0 {
            self.sneeze_counter += 1;
            if self.sneeze_counter > 20 {
                self.flags &= !PANDA_FLAG_SNEEZE;
                self.sneeze_counter = 0;
                out.sound = Some(("minecraft:entity.panda.sneeze", 6, 1.0, 1.0));
                if next_int(ctx.rng, 700) == 0 && ctx.mob_griefing {
                    let rolled = crate::components::loot_catalog::roll_panda_sneeze(ctx.rng);
                    let item_name = rolled
                        .first()
                        .and_then(|t| rine_data::get().items.get(t.item))
                        .map(|i| i.name.strip_prefix("minecraft:").unwrap_or(&i.name))
                        .unwrap_or("slime_ball");
                    out.drop_item = Some((item_name, 1));
                }
            }
            return out;
        }
        if ctx.is_baby && *ctx.on_ground {
            let chance = if gene == PANDA_GENE_WEAK { 500 } else { 6000 };
            if next_int(ctx.rng, chance) == 0 {
                self.flags |= PANDA_FLAG_SNEEZE;
                self.sneeze_counter = 1;
                out.sound = Some(("minecraft:entity.panda.pre_sneeze", 6, 1.0, 1.0));
                return out;
            }
        }
        if (self.flags & PANDA_FLAG_ROLL) != 0 {
            self.roll_ticks += 1;
            // Exact vanilla `Panda.handleRoll`: forward velocity along yaw + hops at ticks 1, 7, 15, 23.
            let yaw_rad = (ctx.rot[0] as f64).to_radians();
            let fx = -yaw_rad.sin() * 0.25;
            let fz = yaw_rad.cos() * 0.25;
            ctx.vel[0] = fx;
            ctx.vel[2] = fz;
            if matches!(self.roll_ticks, 1 | 7 | 15 | 23) && *ctx.on_ground {
                ctx.vel[1] = 0.27;
                *ctx.on_ground = false;
            }
            if self.roll_ticks > 32 {
                self.flags &= !PANDA_FLAG_ROLL;
                self.roll_ticks = 0;
            }
            out.skip_goals = true;
            return out;
        }
        // Vanilla `Panda`: `Worried` pandas shiver/sit during thunderstorms and avoid players/monsters.
        if gene == PANDA_GENE_WORRIED {
            if ctx.is_thundering {
                self.flags |= PANDA_FLAG_SIT;
                self.unhappy_counter = self.unhappy_counter.max(20);
                ctx.nav.stop();
                out.skip_goals = true;
                return out;
            }
            if let Some((p, _)) = ctx.players.nearest_player(ctx.dim, *ctx.pos, 8.0, true) {
                let dx = ctx.pos[0] - p.pos[0];
                let dz = ctx.pos[2] - p.pos[2];
                let len = (dx * dx + dz * dz).sqrt().max(1e-3);
                ctx.nav.move_to(
                    [(ctx.pos[0] + dx / len * 6.0).floor() as i32, ctx.pos[1].floor() as i32, (ctx.pos[2] + dz / len * 6.0).floor() as i32],
                    0,
                    1.3,
                );
                out.skip_goals = true;
                return out;
            }
        }
        // Normal (non-aggressive) panda: clear target after single retaliatory hit once hurt_time cools.
        if gene != PANDA_GENE_AGGRESSIVE && ctx.target.is_some() && ctx.hurt_time == 0 && ctx.tick % 40 == 0 {
            *ctx.target = None;
        }
        self.action_cooldown -= 1;
        if self.action_cooldown <= 0 && *ctx.on_ground && !ctx.in_water {
            if gene == PANDA_GENE_PLAYFUL && next_int(ctx.rng, 4) == 0 {
                self.flags |= PANDA_FLAG_ROLL;
                self.roll_ticks = 1;
                self.action_cooldown = 160;
            } else if gene == PANDA_GENE_LAZY {
                self.flags ^= PANDA_FLAG_ON_BACK;
                self.action_cooldown = 200;
            } else {
                self.flags &= !(PANDA_FLAG_ON_BACK | PANDA_FLAG_SIT);
                self.action_cooldown = 140;
            }
        }
        if (self.flags & (PANDA_FLAG_SIT | PANDA_FLAG_ON_BACK)) != 0 {
            ctx.nav.stop();
            out.skip_goals = true;
        }
        out
    }

    pub(super) fn on_hurt(&mut self) -> HurtBehaviorOut {
        self.flags &= !(PANDA_FLAG_SIT | PANDA_FLAG_ON_BACK | PANDA_FLAG_ROLL);
        self.unhappy_counter = 40;
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.unhappy_counter as u64)
            ^ ((self.sneeze_counter as u64) << 8)
            ^ ((self.eat_counter as u64) << 16)
            ^ ((self.main_gene as u64) << 24)
            ^ ((self.hidden_gene as u64) << 28)
            ^ ((self.flags as u64) << 32)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let mut wrote = false;
        if !only_non_default || self.unhappy_counter != 0 { b = b.varint(18, self.unhappy_counter); wrote = true; }
        if !only_non_default || self.sneeze_counter != 0 { b = b.varint(19, self.sneeze_counter); wrote = true; }
        if !only_non_default || self.eat_counter != 0 { b = b.varint(20, self.eat_counter); wrote = true; }
        if !only_non_default || self.main_gene != 0 { b = b.byte(21, self.main_gene); wrote = true; }
        if !only_non_default || self.hidden_gene != 0 { b = b.byte(22, self.hidden_gene); wrote = true; }
        if !only_non_default || self.flags != 0 { b = b.byte(23, self.flags); wrote = true; }
        (b, wrote)
    }
}

// ---- Parrot (`net.minecraft.world.entity.animal.parrot.Parrot`) ----

#[inline]
fn parrot_imitate_sound_by_ty(ty: u16) -> Option<&'static str> {
    static LUT: std::sync::OnceLock<Vec<Option<&'static str>>> = std::sync::OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        rine_data::get()
            .entities
            .list
            .iter()
            .map(|e| parrot_imitate_sound(&e.name))
            .collect()
    });
    tbl.get(ty as usize).copied().flatten()
}

pub fn parrot_imitate_sound(mob_name: &str) -> Option<&'static str> {
    Some(match mob_name {
        "blaze" => "minecraft:entity.parrot.imitate.blaze",
        "bogged" => "minecraft:entity.parrot.imitate.bogged",
        "breeze" => "minecraft:entity.parrot.imitate.breeze",
        "camel_husk" => "minecraft:entity.parrot.imitate.camel_husk",
        "cave_spider" | "spider" => "minecraft:entity.parrot.imitate.spider",
        "creaking" => "minecraft:entity.parrot.imitate.creaking",
        "creeper" => "minecraft:entity.parrot.imitate.creeper",
        "drowned" => "minecraft:entity.parrot.imitate.drowned",
        "elder_guardian" => "minecraft:entity.parrot.imitate.elder_guardian",
        "ender_dragon" => "minecraft:entity.parrot.imitate.ender_dragon",
        "endermite" => "minecraft:entity.parrot.imitate.endermite",
        "evoker" => "minecraft:entity.parrot.imitate.evoker",
        "ghast" => "minecraft:entity.parrot.imitate.ghast",
        "guardian" => "minecraft:entity.parrot.imitate.guardian",
        "hoglin" => "minecraft:entity.parrot.imitate.hoglin",
        "husk" => "minecraft:entity.parrot.imitate.husk",
        "illusioner" => "minecraft:entity.parrot.imitate.illusioner",
        "magma_cube" => "minecraft:entity.parrot.imitate.magma_cube",
        "parched" => "minecraft:entity.parrot.imitate.parched",
        "phantom" => "minecraft:entity.parrot.imitate.phantom",
        "piglin" => "minecraft:entity.parrot.imitate.piglin",
        "piglin_brute" => "minecraft:entity.parrot.imitate.piglin_brute",
        "pillager" => "minecraft:entity.parrot.imitate.pillager",
        "ravager" => "minecraft:entity.parrot.imitate.ravager",
        "shulker" => "minecraft:entity.parrot.imitate.shulker",
        "silverfish" => "minecraft:entity.parrot.imitate.silverfish",
        "skeleton" => "minecraft:entity.parrot.imitate.skeleton",
        "slime" => "minecraft:entity.parrot.imitate.slime",
        "stray" => "minecraft:entity.parrot.imitate.stray",
        "vex" => "minecraft:entity.parrot.imitate.vex",
        "vindicator" => "minecraft:entity.parrot.imitate.vindicator",
        "warden" => "minecraft:entity.parrot.imitate.warden",
        "witch" => "minecraft:entity.parrot.imitate.witch",
        "wither" => "minecraft:entity.parrot.imitate.wither",
        "wither_skeleton" => "minecraft:entity.parrot.imitate.wither_skeleton",
        "zoglin" => "minecraft:entity.parrot.imitate.zoglin",
        "zombie" => "minecraft:entity.parrot.imitate.zombie",
        "zombie_villager" => "minecraft:entity.parrot.imitate.zombie_villager",
        _ => return None,
    })
}

#[derive(Clone, Debug)]
pub(super) struct ParrotBehavior {
    party_parrot: bool,
    jukebox_pos: Option<[i32; 3]>,
    imitate_cooldown: i32,
    shoulder_cooldown: i32,
}

impl ParrotBehavior {
    pub(super) fn new() -> Self {
        Self {
            party_parrot: false,
            jukebox_pos: None,
            imitate_cooldown: 200,
            shoulder_cooldown: 0,
        }
    }

    #[inline]
    pub(super) fn is_party_parrot(&self) -> bool {
        self.party_parrot
    }

    pub(super) fn set_jukebox(&mut self, pos: [i32; 3], playing: bool) {
        if playing {
            self.jukebox_pos = Some(pos);
            self.party_parrot = true;
        } else if self.jukebox_pos == Some(pos) || self.jukebox_pos.is_none() {
            self.jukebox_pos = None;
            self.party_parrot = false;
        }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.shoulder_cooldown < 120 {
            self.shoulder_cooldown += 1;
        }
        if !*ctx.on_ground && ctx.vel[1] < 0.0 {
            ctx.vel[1] *= 0.6;
        }
        if ctx.no_ai {
            return out;
        }
        if let Some(jp) = self.jukebox_pos {
            let d2 = dist_sq(*ctx.pos, [jp[0] as f64 + 0.5, jp[1] as f64 + 0.5, jp[2] as f64 + 0.5]);
            let is_jb = (mob_block_flags(ctx.lookup.get_block(jp[0], jp[1], jp[2])) & BLK_JUKEBOX) != 0;
            if d2 > 12.0 || !is_jb {
                self.party_parrot = false;
                self.jukebox_pos = None;
            }
        }
        self.imitate_cooldown -= 1;
        if self.imitate_cooldown <= 0 {
            self.imitate_cooldown = 400;
            if next_int(ctx.rng, 2) == 0 {
                if let Some((m, _)) = ctx.mobs.nearest_matching(ctx.dim, *ctx.pos, 20.0, ROLE_MONSTER, 0, ctx.eid, None) {
                    if let Some(snd) = parrot_imitate_sound_by_ty(m.ty) {
                        let pitch = 1.0 + (next_f32(ctx.rng) - next_f32(ctx.rng)) * 0.2;
                        out.sound = Some((snd, 6, 0.7, pitch));
                    }
                }
            }
        }
        out
    }
}

// ---- PolarBear (`net.minecraft.world.entity.animal.polarbear.PolarBear`) ----

#[derive(Clone, Debug)]
pub(super) struct PolarBearBehavior {
    standing: bool,
    standing_ticks: i32,
    warning_sound_ticks: i32,
    anger_ticks: i32,
}

impl PolarBearBehavior {
    pub(super) fn new() -> Self {
        Self {
            standing: false,
            standing_ticks: 0,
            warning_sound_ticks: 0,
            anger_ticks: 0,
        }
    }

    #[inline]
    pub(super) fn is_standing(&self) -> bool {
        self.standing
    }

    pub(super) fn start_anger(&mut self, rng: &mut u64) {
        self.anger_ticks = 400 + next_int(rng, 381);
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.warning_sound_ticks > 0 { self.warning_sound_ticks -= 1; }
        if self.standing_ticks > 0 {
            self.standing_ticks -= 1;
            if self.standing_ticks == 0 { self.standing = false; }
        }
        if self.anger_ticks > 0 {
            self.anger_ticks -= 1;
            if self.anger_ticks == 0 { *ctx.target = None; }
        }
        if ctx.no_ai || ctx.is_baby {
            return out;
        }
        if ctx.target.is_none() && (ctx.tick & 7) == 0 {
            let has_cub = ctx
                .mobs
                .nearest_matching_all(ctx.dim, *ctx.pos, 8.0, ROLE_POLAR_BEAR | ROLE_BABY, 0, ctx.eid, None)
                .is_some();
            if has_cub {
                if let Some((p, _)) = ctx.players.nearest(ctx.dim, *ctx.pos, 8.0) {
                    *ctx.target = Some(MobTarget::Player(p.slot));
                    self.start_anger(ctx.rng);
                    self.standing = true;
                    self.standing_ticks = 20;
                    if self.warning_sound_ticks == 0 {
                        self.warning_sound_ticks = 40;
                        out.sound = Some(("minecraft:entity.polar_bear.warning", 6, 1.0, 1.0));
                    }
                }
            }
        } else if let Some(MobTarget::Player(slot)) = *ctx.target {
            if let Some(p) = ctx.players.by_slot(slot) {
                if dist_sq(*ctx.pos, p.pos) <= 9.0 && !self.standing {
                    self.standing = true;
                    self.standing_ticks = 16;
                    if self.warning_sound_ticks == 0 {
                        self.warning_sound_ticks = 40;
                        out.sound = Some(("minecraft:entity.polar_bear.warning", 6, 1.0, 1.0));
                    }
                }
            }
        }
        out
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        if ctx.has_living_attacker { self.start_anger(ctx.rng); }
        HurtBehaviorOut::default()
    }

    pub(super) fn meta_hash(&self) -> u64 {
        self.standing as u64
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.standing {
            b = b.boolean(18, self.standing);
            (b, true)
        } else {
            (b, false)
        }
    }
}

// ---- Wolf (`net.minecraft.world.entity.animal.wolf.Wolf`) ----

pub const WOLF_ARMOR_MAX_DAMAGE: i32 = 64;

#[derive(Clone, Debug)]
pub(super) struct WolfBehavior {
    interested: bool,
    is_wet: bool,
    is_shaking: bool,
    shake_ticks: i32,
    anger_ticks: i32,
    armor_durability: i32,
}

impl WolfBehavior {
    pub(super) fn new() -> Self {
        Self {
            interested: false,
            is_wet: false,
            is_shaking: false,
            shake_ticks: 0,
            anger_ticks: 0,
            armor_durability: 0,
        }
    }

    #[inline]
    pub(super) fn is_interested(&self) -> bool {
        self.interested
    }

    #[inline]
    pub(super) fn armor_durability(&self) -> i32 {
        self.armor_durability
    }

    pub(super) fn equip_armor(&mut self, durability: i32) {
        self.armor_durability = durability.clamp(0, WOLF_ARMOR_MAX_DAMAGE);
    }

    pub(super) fn repair_armor_scute(&mut self) -> bool {
        if self.armor_durability <= 0 || self.armor_durability >= WOLF_ARMOR_MAX_DAMAGE {
            return false;
        }
        self.armor_durability = (self.armor_durability + 8).min(WOLF_ARMOR_MAX_DAMAGE);
        true
    }

    pub(super) fn shear_armor(&mut self) -> Option<i32> {
        if self.armor_durability <= 0 {
            return None;
        }
        let d = self.armor_durability;
        self.armor_durability = 0;
        Some(d)
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.anger_ticks > 0 {
            self.anger_ticks -= 1;
            if self.anger_ticks == 0 { *ctx.target = None; }
        }
        if ctx.in_water {
            self.is_wet = true;
            self.is_shaking = false;
            self.shake_ticks = 0;
        } else if self.is_wet && !self.is_shaking && *ctx.on_ground && ctx.nav.is_done() {
            self.is_shaking = true;
            self.shake_ticks = 0;
            out.entity_event = Some(8);
            out.sound = Some(("minecraft:entity.wolf.shake", 6, 0.4, 1.0));
        } else if self.is_shaking {
            self.shake_ticks += 1;
            if self.shake_ticks >= 40 {
                self.is_wet = false;
                self.is_shaking = false;
                self.shake_ticks = 0;
            }
        }
        if !ctx.no_ai {
            self.interested = ctx.players.nearest_tempting(ctx.dim, *ctx.pos, FOOD_WOLF_BEG, 64.0).is_some();
        }
        out
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        let mut out = HurtBehaviorOut::default();
        if self.armor_durability > 0 && !ctx.is_environmental_panic && ctx.damage > 0.0 {
            let prev = wolf_armor_crack_stage(self.armor_durability);
            self.armor_durability = (self.armor_durability - ctx.damage.ceil().max(1.0) as i32).max(0);
            out.sound = Some(if self.armor_durability == 0 {
                "minecraft:item.wolf_armor.break"
            } else if wolf_armor_crack_stage(self.armor_durability) > prev {
                "minecraft:item.wolf_armor.crack"
            } else {
                "minecraft:item.wolf_armor.damage"
            });
            out.damage_mult = 0.0;
            return out;
        }
        if ctx.has_living_attacker {
            self.anger_ticks = 400 + next_int(ctx.rng, 381);
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 {
        (self.interested as u64) | ((self.armor_durability as u64) << 1)
    }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        if !only_non_default || self.interested {
            b = b.boolean(20, self.interested);
            (b, true)
        } else {
            (b, false)
        }
    }
}

#[inline]
fn wolf_armor_crack_stage(d: i32) -> u8 {
    if d > 60 { 0 } else if d > 44 { 1 } else if d > 20 { 2 } else { 3 }
}

// ---- WanderingTrader (`WanderingTrader.java`) ----

#[derive(Clone, Debug)]
pub(super) struct WanderingTraderBehavior {
    invisible_night: bool,
    wander_target: Option<[i32; 3]>,
}

impl WanderingTraderBehavior {
    pub(super) fn new() -> Self {
        Self { invisible_night: false, wander_target: None }
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.no_ai { return out; }
        let tod = ctx.day_time.rem_euclid(24000);
        let is_night = (12000..23460).contains(&tod);
        if is_night && !self.invisible_night {
            self.invisible_night = true;
            out.grant_self_effect = Some((14, 12000, 0));
            out.sound = Some(("minecraft:entity.wandering_trader.disappeared", 6, 1.0, 1.0));
        } else if !is_night && self.invisible_night {
            self.invisible_night = false;
            out.grant_self_effect = Some((14, 0, 0));
            out.sound = Some(("minecraft:entity.wandering_trader.reappeared", 6, 1.0, 1.0));
        }
        if let Some(wt) = self.wander_target {
            if dist_sq(*ctx.pos, [wt[0] as f64 + 0.5, wt[1] as f64, wt[2] as f64 + 0.5]) <= 4.0 {
                self.wander_target = None;
            } else if ctx.nav.is_done() {
                ctx.move_ctrl.set_wanted_pos(wt[0] as f64 + 0.5, wt[1] as f64, wt[2] as f64 + 0.5, 0.35);
            }
        }
        out
    }
}

// ---- IronGolem (`IronGolem.java`) & SnowGolem (`SnowGolem.java`) ----

#[derive(Clone, Debug)]
pub(super) struct IronGolemBehavior {
    player_created: bool,
    offer_flower_ticks: i32,
    anger_ticks: i32,
    crack_stage: u8,
}

impl IronGolemBehavior {
    pub(super) fn new() -> Self {
        Self { player_created: false, offer_flower_ticks: 0, anger_ticks: 0, crack_stage: 0 }
    }

    #[inline]
    pub(super) fn is_player_created(&self) -> bool { self.player_created }

    #[inline]
    pub(super) fn set_player_created(&mut self, v: bool) { self.player_created = v; }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        self.crack_stage = iron_golem_crack_stage(*ctx.health, ctx.max_health);
        if self.anger_ticks > 0 {
            self.anger_ticks -= 1;
            if self.anger_ticks == 0 { *ctx.target = None; }
        }
        if self.player_created && matches!(*ctx.target, Some(MobTarget::Player(_))) {
            *ctx.target = None;
        }
        if ctx.no_ai { return out; }
        if self.offer_flower_ticks > 0 {
            self.offer_flower_ticks -= 1;
            if self.offer_flower_ticks == 0 { out.entity_event = Some(34); }
        } else if ctx.day_time.rem_euclid(24000) < 12000
            && next_int(ctx.rng, 8000) == 0
            && ctx.mobs.nearest_matching(ctx.dim, *ctx.pos, 6.0, ROLE_VILLAGER, 0, ctx.eid, None).is_some()
        {
            self.offer_flower_ticks = 400;
            out.entity_event = Some(11);
        }
        out
    }

    pub(super) fn on_hurt(&mut self, ctx: HurtBehaviorCtx<'_>) -> HurtBehaviorOut {
        let mut out = HurtBehaviorOut::default();
        let before = iron_golem_crack_stage(ctx.health, ctx.max_health);
        let after = iron_golem_crack_stage((ctx.health - ctx.damage).max(0.0), ctx.max_health);
        self.crack_stage = after;
        if after > before {
            out.sound = Some("minecraft:entity.iron_golem.damage");
        }
        if !self.player_created && ctx.has_living_attacker {
            self.anger_ticks = 400 + next_int(ctx.rng, 381);
        }
        out
    }

    pub(super) fn meta_hash(&self) -> u64 { self.player_created as u64 }

    pub(super) fn write_metadata(&self, mut b: out::Meta, only_non_default: bool) -> (out::Meta, bool) {
        let flags = u8::from(self.player_created);
        if !only_non_default || flags != 0 {
            b = b.byte(16, flags);
            (b, true)
        } else {
            (b, false)
        }
    }
}

#[inline]
fn iron_golem_crack_stage(health: f32, max_health: f32) -> u8 {
    let f = health / max_health.max(1.0);
    if f >= 0.75 { 0 } else if f >= 0.50 { 1 } else if f >= 0.25 { 2 } else { 3 }
}

#[inline]
pub fn is_snow_golem_melt_biome(biome_name: &str) -> bool {
    let short = biome_name.strip_prefix("minecraft:").unwrap_or(biome_name);
    matches!(
        short,
        "badlands" | "eroded_badlands" | "wooded_badlands" | "desert"
            | "savanna" | "savanna_plateau" | "windswept_savanna"
            | "nether_wastes" | "soul_sand_valley" | "crimson_forest"
            | "warped_forest" | "basalt_deltas"
    )
}

#[derive(Clone, Debug)]
pub(super) struct SnowGolemBehavior {
    hot_biome: bool,
    heat_cooldown: i32,
}

impl SnowGolemBehavior {
    pub(super) fn new() -> Self {
        Self { hot_biome: false, heat_cooldown: 0 }
    }

    #[inline]
    pub(super) fn set_hot_biome(&mut self, hot: bool) { self.hot_biome = hot; }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(
        &mut self,
        ctx: &mut BehaviorTickCtx<'_, L, M>,
    ) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if ctx.in_nether || self.hot_biome {
            self.heat_cooldown -= 1;
            if self.heat_cooldown <= 0 {
                self.heat_cooldown = 20;
                out.hurt_self = Some((1.0, "on_fire"));
            }
        } else {
            self.heat_cooldown = 0;
        }
        out
    }
}

fn find_nearby_flagged_block<L: BlockLookup>(
    lookup: &mut L,
    bx: i32,
    by: i32,
    bz: i32,
    hr: i32,
    vr: i32,
    mask: u16,
) -> Option<[i32; 3]> {
    let mut best: Option<([i32; 3], i32)> = None;
    for dy in -vr..=vr {
        for dx in -hr..=hr {
            for dz in -hr..=hr {
                if (mob_block_flags(lookup.get_block(bx + dx, by + dy, bz + dz)) & mask) != 0 {
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if best.is_none_or(|(_, bd)| d2 < bd) {
                        best = Some(([bx + dx, by + dy, bz + dz], d2));
                    }
                }
            }
        }
    }
    best.map(|(p, _)| p)
}
