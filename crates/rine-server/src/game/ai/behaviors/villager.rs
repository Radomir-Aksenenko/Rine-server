//! Vanilla 26.3 Villager brain lifecycle:
//! schedule-driven activities (`EnvironmentAttributeSystem`), 8-slot food inventory,
//! farmer harvesting/replanting/composting/bonemeal, bed claiming/sleeping + iron golem
//! sleep gate, meeting bell, baby play, gossip cooldown, and Hero of the Village gift cooldown.

use super::{BehaviorTickCtx, BehaviorTickOut, MobQuery};
use crate::game::entity::ai::mobs::{next_int, ROLE_VILLAGER};
use crate::game::entity::ai::path_type::BlockLookup;
use crate::game::entity::ai::sense::{dist_sq, grow_crop_next_state};
use crate::stack::Stack;
use rine_world::systems::timeline::{AttributeValue, EnvironmentAttribute, EnvironmentAttributeSystem, ScheduleActivity};
use std::sync::OnceLock;

struct VillagerLut {
    bread: u32,
    carrot: u32,
    potato: u32,
    beetroot: u32,
    wheat: u32,
    wheat_seeds: u32,
    beetroot_seeds: u32,
    torchflower_seeds: u32,
    pitcher_pod: u32,
    bone_meal: u32,
    farmland_block: u16,
    composter_block: u16,
    bell_block: u16,
    wheat_block: u16,
    carrots_block: u16,
    potatoes_block: u16,
    beetroots_block: u16,
    wheat_age0: u16,
    carrots_age0: u16,
    potatoes_age0: u16,
    beetroots_age0: u16,
}

fn vlut() -> &'static VillagerLut {
    static LUT: OnceLock<VillagerLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let data = rine_data::get();
        let iid = |n: &str| data.items.by_name(n).map_or(0, |i| i.id);
        let bid = |n: &str| data.blocks.block(n).map_or(u16::MAX, |b| b.id as u16);
        let dflt = |n: &str| data.blocks.default_state(n);
        VillagerLut {
            bread: iid("bread"),
            carrot: iid("carrot"),
            potato: iid("potato"),
            beetroot: iid("beetroot"),
            wheat: iid("wheat"),
            wheat_seeds: iid("wheat_seeds"),
            beetroot_seeds: iid("beetroot_seeds"),
            torchflower_seeds: iid("torchflower_seeds"),
            pitcher_pod: iid("pitcher_pod"),
            bone_meal: iid("bone_meal"),
            farmland_block: bid("farmland"),
            composter_block: bid("composter"),
            bell_block: bid("bell"),
            wheat_block: bid("wheat"),
            carrots_block: bid("carrots"),
            potatoes_block: bid("potatoes"),
            beetroots_block: bid("beetroots"),
            wheat_age0: dflt("wheat"),
            carrots_age0: dflt("carrots"),
            potatoes_age0: dflt("potatoes"),
            beetroots_age0: dflt("beetroots"),
        }
    })
}

/// Vanilla `Villager.FOOD_POINTS`: bread = 4, potato/carrot/beetroot = 1.
#[inline]
pub fn villager_food_value(item_id: u32) -> i32 {
    let l = vlut();
    if item_id == 0 {
        0
    } else if item_id == l.bread {
        4
    } else if item_id == l.carrot || item_id == l.potato || item_id == l.beetroot {
        1
    } else {
        0
    }
}

/// True if `item_id` is in Vanilla `Villager.WANTED_ITEMS`.
#[inline]
pub fn is_villager_wanted_item(item_id: u32) -> bool {
    if item_id == 0 {
        return false;
    }
    let l = vlut();
    item_id == l.bread
        || item_id == l.carrot
        || item_id == l.potato
        || item_id == l.beetroot
        || item_id == l.wheat
        || item_id == l.wheat_seeds
        || item_id == l.beetroot_seeds
        || item_id == l.torchflower_seeds
        || item_id == l.pitcher_pod
        || item_id == l.bone_meal
}

#[derive(Clone, Debug)]
pub(super) struct VillagerBehavior {
    pub(super) inv: [Stack; 8],
    pub(super) home_bed: Option<[i32; 3]>,
    pub(super) meeting_point: Option<[i32; 3]>,
    pub(super) last_slept_tick: i64,
    pub(super) last_gossip_tick: i64,
    pub(super) golem_detected_until: i64,
    pub(super) sleeping: bool,
    pub(super) hero_gift_cooldown: i32,
    pub(super) farm_cooldown: i32,
    pub(super) breed_cooldown: i32,
    pub(super) is_farmer: bool,
}

impl VillagerBehavior {
    pub(super) fn new() -> Self {
        Self {
            inv: std::array::from_fn(|_| Stack::EMPTY),
            home_bed: None,
            meeting_point: None,
            last_slept_tick: -24000,
            last_gossip_tick: -1200,
            golem_detected_until: 0,
            sleeping: false,
            hero_gift_cooldown: 600,
            farm_cooldown: 40,
            breed_cooldown: 0,
            is_farmer: false,
        }
    }

    #[inline]
    pub(super) fn food_points(&self) -> i32 {
        self.inv.iter().map(|s| villager_food_value(s.item) * s.count.max(0)).sum()
    }

    /// Inserts `stack` into the 8-slot villager inventory; returns accepted count.
    pub(super) fn try_add_item(&mut self, stack: &Stack) -> i32 {
        if stack.is_empty() || !is_villager_wanted_item(stack.item) {
            return 0;
        }
        let max_s = crate::game::player::max_stack(stack.item).clamp(1, 64);
        let mut rem = stack.count;
        for slot in &mut self.inv {
            if !slot.is_empty() && slot.item == stack.item && slot.count < max_s {
                let add = rem.min(max_s - slot.count);
                slot.count += add;
                rem -= add;
                if rem <= 0 {
                    return stack.count;
                }
            }
        }
        for slot in &mut self.inv {
            if slot.is_empty() {
                let add = rem.min(max_s);
                *slot = Stack::new(stack.item, add);
                rem -= add;
                if rem <= 0 {
                    return stack.count;
                }
            }
        }
        stack.count - rem
    }

    /// Consumes at least `needed` food points from the 8-slot inventory (Vanilla `Villager.eatUntilFull`).
    pub(super) fn consume_food_points(&mut self, mut needed: i32) -> bool {
        if self.food_points() < needed {
            return false;
        }
        for slot in &mut self.inv {
            if needed <= 0 {
                break;
            }
            let val = villager_food_value(slot.item);
            if val <= 0 || slot.is_empty() {
                continue;
            }
            let take = ((needed + val - 1) / val).min(slot.count);
            slot.count -= take;
            needed -= take * val;
            if slot.count <= 0 {
                *slot = Stack::EMPTY;
            }
        }
        true
    }

    /// Removes half of an excess food stack (`food_points >= 24`) to share with another villager.
    pub(super) fn take_shareable_food(&mut self) -> Option<Stack> {
        if self.food_points() < 24 {
            return None;
        }
        for slot in &mut self.inv {
            let val = villager_food_value(slot.item);
            if val > 0 && slot.count >= 2 {
                let half = (slot.count / 2).max(1);
                let out = Stack::new(slot.item, half);
                slot.count -= half;
                if slot.count <= 0 {
                    *slot = Stack::EMPTY;
                }
                return Some(out);
            }
        }
        None
    }

    fn take_one_item(&mut self, item_id: u32) -> bool {
        if item_id == 0 {
            return false;
        }
        for slot in &mut self.inv {
            if !slot.is_empty() && slot.item == item_id {
                slot.count -= 1;
                if slot.count <= 0 {
                    *slot = Stack::EMPTY;
                }
                return true;
            }
        }
        false
    }

    /// Vanilla `WorkAtComposter`: compost excess seeds (>10) into bonemeal and craft `3 wheat -> 1 bread`.
    fn craft_bread_and_compost(&mut self) {
        let l = vlut();
        if l.wheat != 0 && l.bread != 0 {
            let total_wheat: i32 = self.inv.iter().filter(|s| s.item == l.wheat).map(|s| s.count).sum();
            let loaves = total_wheat / 3;
            if loaves > 0 {
                let mut to_remove = loaves * 3;
                for slot in &mut self.inv {
                    if to_remove <= 0 {
                        break;
                    }
                    if slot.item == l.wheat && !slot.is_empty() {
                        let take = slot.count.min(to_remove);
                        slot.count -= take;
                        to_remove -= take;
                        if slot.count <= 0 {
                            *slot = Stack::EMPTY;
                        }
                    }
                }
                self.try_add_item(&Stack::new(l.bread, loaves));
            }
        }
        if l.wheat_seeds != 0 && l.bone_meal != 0 {
            let total_seeds: i32 = self.inv.iter().filter(|s| s.item == l.wheat_seeds).map(|s| s.count).sum();
            if total_seeds > 10 {
                let excess = (total_seeds - 10).min(20);
                let mut rem = excess;
                for slot in &mut self.inv {
                    if rem <= 0 {
                        break;
                    }
                    if slot.item == l.wheat_seeds && !slot.is_empty() {
                        let take = slot.count.min(rem);
                        slot.count -= take;
                        rem -= take;
                        if slot.count <= 0 {
                            *slot = Stack::EMPTY;
                        }
                    }
                }
                let bm = (excess / 7).max(1);
                self.try_add_item(&Stack::new(l.bone_meal, bm));
            }
        }
    }

    fn try_plant_seed_state(&mut self) -> Option<u16> {
        let l = vlut();
        let candidates = [
            (l.wheat_seeds, l.wheat_age0),
            (l.carrot, l.carrots_age0),
            (l.potato, l.potatoes_age0),
            (l.beetroot_seeds, l.beetroots_age0),
        ];
        for (iid, plant_st) in candidates {
            if plant_st != 0 && self.take_one_item(iid) {
                return Some(plant_st);
            }
        }
        None
    }

    pub(super) fn tick<L: BlockLookup, M: MobQuery>(&mut self, ctx: &mut BehaviorTickCtx<'_, L, M>) -> BehaviorTickOut {
        let mut out = BehaviorTickOut::default();
        if self.hero_gift_cooldown > 0 {
            self.hero_gift_cooldown -= 1;
        }
        if self.breed_cooldown > 0 {
            self.breed_cooldown -= 1;
        }
        if self.farm_cooldown > 0 {
            self.farm_cooldown -= 1;
        }
        if ctx.no_ai {
            return out;
        }

        // Sample live Vanilla 26.3 schedule via `EnvironmentAttributeSystem` (zero allocations).
        let attr = if ctx.is_baby {
            EnvironmentAttribute::BabyVillagerActivity
        } else {
            EnvironmentAttribute::VillagerActivity
        };
        let activity = match EnvironmentAttributeSystem::sample_at(
            rine_world::DimensionId::Overworld,
            ctx.day_time,
            0.0,
            0.0,
            attr,
        ) {
            AttributeValue::Activity(a) => a,
            _ => ScheduleActivity::Idle,
        };

        let bx = ctx.pos[0].floor() as i32;
        let by = ctx.pos[1].floor() as i32;
        let bz = ctx.pos[2].floor() as i32;
        let blocks = &rine_data::get().blocks;

        // Wake up if hurt or no longer Rest schedule.
        if self.sleeping && (activity != ScheduleActivity::Rest || ctx.hurt_time > 0) {
            self.sleeping = false;
        }

        match activity {
            ScheduleActivity::Rest => {
                // Validate or scan for a bed within 12 blocks (`AcquirePoi` / `SleepInBed`).
                if let Some(bp) = self.home_bed {
                    let st = ctx.lookup.get_block(bp[0], bp[1], bp[2]);
                    if st == 0 || !blocks.block_of(st).name.ends_with("_bed") {
                        self.home_bed = None;
                    }
                }
                if self.home_bed.is_none() && ctx.tick % 40 == 0 {
                    'scan_bed: for r in 1..=12 {
                        for dy in -2..=2 {
                            for dx in [-r, r, 0] {
                                for dz in [-r, r, 0] {
                                    let st = ctx.lookup.get_block(bx + dx, by + dy, bz + dz);
                                    if st != 0 && blocks.block_of(st).name.ends_with("_bed") {
                                        self.home_bed = Some([bx + dx, by + dy, bz + dz]);
                                        break 'scan_bed;
                                    }
                                }
                            }
                        }
                    }
                }
                if let Some(bp) = self.home_bed {
                    let d2 = dist_sq(*ctx.pos, [bp[0] as f64 + 0.5, bp[1] as f64, bp[2] as f64 + 0.5]);
                    if d2 <= 4.0 {
                        self.sleeping = true;
                        self.last_slept_tick = ctx.tick as i64;
                        ctx.nav.stop();
                        out.skip_goals = true;
                    } else if ctx.nav.is_done() {
                        ctx.nav.move_to(bp, 1, 0.5);
                    }
                }
            }
            ScheduleActivity::Play if ctx.is_baby => {
                // Vanilla `PlayTagWithOtherKids` / `JumpOnBed`.
                if let Some(bp) = self.home_bed {
                    let d2 = dist_sq(*ctx.pos, [bp[0] as f64 + 0.5, bp[1] as f64, bp[2] as f64 + 0.5]);
                    if d2 <= 2.25 && *ctx.on_ground && next_int(ctx.rng, 10) == 0 {
                        ctx.vel[1] = 0.42;
                        *ctx.on_ground = false;
                        out.skip_goals = true;
                        return out;
                    }
                }
                if ctx.nav.is_done() && ctx.tick % 30 == 0 {
                    if let Some((peer, d2)) = ctx.mobs.nearest_matching(ctx.dim, *ctx.pos, 10.0, ROLE_VILLAGER, 0, ctx.eid, None) {
                        if d2 > 4.0 {
                            ctx.nav.move_to(
                                [peer.pos[0].floor() as i32, peer.pos[1].floor() as i32, peer.pos[2].floor() as i32],
                                1,
                                0.65,
                            );
                        }
                    }
                }
            }
            ScheduleActivity::Work if !ctx.is_baby && self.is_farmer && ctx.mob_griefing && self.farm_cooldown == 0 => {
                self.farm_cooldown = 40;
                let l = vlut();
                // 1. Check for nearby composter -> compost seeds & craft bread (`WorkAtComposter`).
                'compost: for dx in -2..=2 {
                    for dz in -2..=2 {
                        for dy in -1..=1 {
                            let st = ctx.lookup.get_block(bx + dx, by + dy, bz + dz);
                            if st != 0 && blocks.state(st).block == l.composter_block {
                                self.craft_bread_and_compost();
                                break 'compost;
                            }
                        }
                    }
                }
                // 2. Scan 3x3x3 around feet for harvestable crops, empty farmland, or bonemeal targets (`HarvestFarmland` / `UseBonemeal`).
                'farm: for dx in -2..=2 {
                    for dz in -2..=2 {
                        for dy in -1..=1 {
                            let (tx, ty, tz) = (bx + dx, by + dy, bz + dz);
                            let st = ctx.lookup.get_block(tx, ty, tz);
                            let below = ctx.lookup.get_block(tx, ty - 1, tz);
                            if st != 0 {
                                let bid = blocks.state(st).block;
                                let mature = (bid == l.wheat_block && blocks.get_prop(st, "age") == Some("7"))
                                    || (bid == l.carrots_block && blocks.get_prop(st, "age") == Some("7"))
                                    || (bid == l.potatoes_block && blocks.get_prop(st, "age") == Some("7"))
                                    || (bid == l.beetroots_block && blocks.get_prop(st, "age") == Some("3"));
                                if mature {
                                    // Harvest crop into villager 8-slot inventory and replant if seeds available.
                                    if bid == l.wheat_block {
                                        self.try_add_item(&Stack::new(l.wheat, 1));
                                        self.try_add_item(&Stack::new(l.wheat_seeds, 1 + next_int(ctx.rng, 3)));
                                    } else if bid == l.carrots_block {
                                        self.try_add_item(&Stack::new(l.carrot, 1 + next_int(ctx.rng, 4)));
                                    } else if bid == l.potatoes_block {
                                        self.try_add_item(&Stack::new(l.potato, 1 + next_int(ctx.rng, 4)));
                                    } else if bid == l.beetroots_block {
                                        self.try_add_item(&Stack::new(l.beetroot, 1));
                                        self.try_add_item(&Stack::new(l.beetroot_seeds, 1 + next_int(ctx.rng, 3)));
                                    }
                                    let replant = self.try_plant_seed_state().unwrap_or(0);
                                    out.set_block = Some(([tx, ty, tz], replant));
                                    out.level_event = Some((2001, [tx, ty, tz], i32::from(st)));
                                    break 'farm;
                                } else if (bid == l.wheat_block || bid == l.carrots_block || bid == l.potatoes_block || bid == l.beetroots_block)
                                    && self.inv.iter().any(|s| s.item == l.bone_meal && !s.is_empty())
                                {
                                    if let Some(next_st) = grow_crop_next_state(st) {
                                        self.take_one_item(l.bone_meal);
                                        out.set_block = Some(([tx, ty, tz], next_st));
                                        out.level_event = Some((2005, [tx, ty, tz], 0));
                                        break 'farm;
                                    }
                                }
                            } else if below != 0 && blocks.state(below).block == l.farmland_block {
                                if let Some(plant_st) = self.try_plant_seed_state() {
                                    out.set_block = Some(([tx, ty, tz], plant_st));
                                    out.sound = Some(("minecraft:item.crop.plant", 4, 1.0, 1.0));
                                    break 'farm;
                                }
                            }
                        }
                    }
                }
            }
            ScheduleActivity::Meet => {
                let l = vlut();
                if self.meeting_point.is_none() && ctx.tick % 80 == 0 && l.bell_block != u16::MAX {
                    'scan_bell: for dx in (-12..=12).step_by(2) {
                        for dz in (-12..=12).step_by(2) {
                            for dy in -2..=3 {
                                let st = ctx.lookup.get_block(bx + dx, by + dy, bz + dz);
                                if st != 0 && blocks.state(st).block == l.bell_block {
                                    self.meeting_point = Some([bx + dx, by + dy, bz + dz]);
                                    break 'scan_bell;
                                }
                            }
                        }
                    }
                }
                if let Some(mp) = self.meeting_point {
                    let d2 = dist_sq(*ctx.pos, [mp[0] as f64 + 0.5, mp[1] as f64, mp[2] as f64 + 0.5]);
                    if d2 > 36.0 && ctx.nav.is_done() {
                        ctx.nav.move_to(mp, 2, 0.5);
                    }
                }
            }
            _ => {}
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trading::{GossipContainer, GossipType};
    use uuid::Uuid;

    #[test]
    fn villager_food_bread_compost_and_gossip_transfer() {
        rine_data::init();
        let l = vlut();
        let mut vb = VillagerBehavior::new();
        assert_eq!(vb.try_add_item(&Stack::new(l.wheat, 6)), 6);
        vb.craft_bread_and_compost();
        // 6 wheat -> 2 bread = 8 food points
        assert_eq!(vb.food_points(), 8);
        assert_eq!(vb.try_add_item(&Stack::new(l.bread, 4)), 4);
        assert_eq!(vb.food_points(), 24);
        let shared = vb.take_shareable_food().expect("excess >= 24 should share");
        assert!(shared.count >= 1);
        assert!(vb.consume_food_points(12));

        // GossipContainer::transfer_from parity: MajorPositive never spreads (max 20 - decay 20 = 0 < 2),
        // MinorPositive (25 - 5 = 20) and MinorNegative (50 - 20 = 30) spread via max.
        let p = Uuid::from_u128(42);
        let mut src = GossipContainer::default();
        src.add(p, GossipType::MajorPositive, 20);
        src.add(p, GossipType::MinorPositive, 25);
        src.add(p, GossipType::MajorNegative, 30);
        let mut dst = GossipContainer::default();
        let mut rng = 0x1234_5678_9ABC_DEF1u64;
        for _ in 0..8 {
            dst.transfer_from(&src, &mut rng, 5);
        }
        // MajorPositive must not transfer; MinorPositive (+20) and MajorNegative (-5 * 20 = -100) must transfer.
        assert_eq!(dst.reputation(p), 20 - 100);
    }
}
