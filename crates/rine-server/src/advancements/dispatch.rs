//! Gameplay trigger dispatch for all 58 Vanilla 26.3 `CriteriaTriggers` on `PlayerAdvancements`.

use super::predicates::{KillCtx, PlayerLocationCtx};
use super::triggers::{self, RecipeEntry, SimpleEntry, UseOnBlockEntry};
use super::{registry, Completed, PlayerAdvancements};
use crate::stack::Stack;

impl PlayerAdvancements {
    pub fn on_inventory_changed(&mut self, slots: &[Stack]) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.inv {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && triggers::inventory_matches(e, slots) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_kill_entity(&mut self, entity_type: u16) -> Vec<Completed> {
        self.on_kill_entity_ctx(&KillCtx { entity_ty: entity_type, ..Default::default() })
    }

    pub fn on_kill_entity_ctx(&mut self, ctx: &KillCtx) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.kill {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_ctx(ctx) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_kill_mob_near_sculk_catalyst(&mut self, ctx: &KillCtx) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.kill_mob_near_sculk_catalyst {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_ctx(ctx) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_placed_block(&mut self, block_state: u16) -> Vec<Completed> {
        self.on_placed_block_with_lookup(block_state, |_, _, _| block_state)
    }

    pub fn on_placed_block_with_lookup(&mut self, block_state: u16, mut block_at_offset: impl FnMut(i32, i32, i32) -> u16) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.placed {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            let st = if e.offset == [0, 0, 0] {
                block_state
            } else {
                block_at_offset(e.offset[0], e.offset[1], e.offset[2])
            };
            if e.matches_state(st) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_consume_item(&mut self, item: u32) -> Vec<Completed> {
        self.on_consume_item_stack(&Stack::new(item, 1))
    }

    pub fn on_consume_item_stack(&mut self, stack: &Stack) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.consume {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.item.as_ref().is_none_or(|c| c.matches_stack(stack))
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_filled_bucket(&mut self, item: u32) -> Vec<Completed> {
        self.on_filled_bucket_stack(&Stack::new(item, 1))
    }

    pub fn on_filled_bucket_stack(&mut self, stack: &Stack) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.bucket {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.item.as_ref().is_none_or(|c| c.matches_stack(stack))
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    fn trigger_use_on_block_list(
        &mut self,
        list: &[UseOnBlockEntry],
        block_state: u16,
        stack: &Stack,
        smokey: bool,
        biome_id: u16,
    ) -> Vec<Completed> {
        let mut done = Vec::new();
        for e in list {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.states.as_ref().is_some_and(|s| !s.matches(block_state)) {
                continue;
            }
            if e.item.as_ref().is_some_and(|ic| !ic.matches_stack(stack)) {
                continue;
            }
            if e.smokey.is_some_and(|want| want != smokey) {
                continue;
            }
            if e.biomes.as_ref().is_some_and(|b| !b.matches(biome_id)) {
                continue;
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }

    /// `ItemUsedOnLocationTrigger.trigger` (`minecraft:item_used_on_block`).
    pub fn on_item_used_on_block(&mut self, block_state: u16, item: u32) -> Vec<Completed> {
        self.on_item_used_on_block_ctx(block_state, &Stack::new(item, 1), false, 0)
    }

    pub fn on_item_used_on_block_ctx(&mut self, block_state: u16, stack: &Stack, smokey: bool, biome_id: u16) -> Vec<Completed> {
        self.trigger_use_on_block_list(&registry().triggers.use_on_block, block_state, stack, smokey, biome_id)
    }

    pub fn on_default_block_use(&mut self, block_state: u16, stack: &Stack, smokey: bool, biome_id: u16) -> Vec<Completed> {
        self.trigger_use_on_block_list(&registry().triggers.default_block_use, block_state, stack, smokey, biome_id)
    }

    pub fn on_any_block_use(&mut self, block_state: u16, stack: &Stack, smokey: bool, biome_id: u16) -> Vec<Completed> {
        self.trigger_use_on_block_list(&registry().triggers.any_block_use, block_state, stack, smokey, biome_id)
    }

    pub fn on_allay_drop_item_on_block(&mut self, block_state: u16, stack: &Stack, smokey: bool, biome_id: u16) -> Vec<Completed> {
        self.trigger_use_on_block_list(&registry().triggers.allay_drop_item_on_block, block_state, stack, smokey, biome_id)
    }

    pub fn on_slept_in_bed(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.slept)
    }

    pub fn on_used_totem(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.totem)
    }

    pub fn on_enchanted_item(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.enchanted_item)
    }

    pub fn on_brewed_potion(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.brewed_potion)
    }

    pub fn on_hero_of_the_village(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.hero_of_the_village)
    }

    pub fn on_voluntary_exile(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.voluntary_exile)
    }

    pub fn on_avoid_vibration(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.avoid_vibration)
    }

    /// `ConstructBeaconTrigger.trigger` (`minecraft:construct_beacon`).
    pub fn on_construct_beacon(&mut self, levels: i32) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.construct_beacon {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.min_level.is_none_or(|m| levels >= m)
                && e.max_level.is_none_or(|m| levels <= m)
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_enter_block(&mut self, block_state: u16) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.enter_block {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_state(block_state) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_slide_down_block(&mut self, block_state: u16) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.slide_down_block {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_state(block_state) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_location(&mut self, biome_id: u16, dim: u8) -> Vec<Completed> {
        self.on_location_ctx(&PlayerLocationCtx { dim, biome_id, ..Default::default() })
    }

    pub fn on_location_ctx(&mut self, ctx: &PlayerLocationCtx<'_>) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.location {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_ctx(ctx) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_tick(&mut self) -> Vec<Completed> {
        self.trigger_simple(&registry().triggers.tick)
    }

    pub fn on_tick_ctx(&mut self, ctx: &PlayerLocationCtx<'_>) -> Vec<Completed> {
        let mut done = self.trigger_simple(&registry().triggers.tick);
        let reg = registry();
        for e in &reg.triggers.tick_pred {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_ctx(ctx) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_started_riding(&mut self, ctx: &PlayerLocationCtx<'_>) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.started_riding {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_ctx(ctx) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    /// `EffectsChangedTrigger.trigger` (`minecraft:effects_changed`), O(1) bitmask fast-path.
    pub fn on_effects_changed(&mut self, active_mask: u64) -> Vec<Completed> {
        self.on_effects_changed_ctx(active_mask, &[], None)
    }

    pub fn on_effects_changed_ctx(
        &mut self,
        active_mask: u64,
        active_effects: &[(u16, i32, i32)],
        source_entity_ty: Option<u16>,
    ) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.effects {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if (active_mask & e.required_mask) != e.required_mask {
                continue;
            }
            if let Some(src) = &e.source {
                if !source_entity_ty.is_some_and(|t| src.matches(t)) {
                    continue;
                }
            }
            if !active_effects.is_empty() && e.reqs.iter().any(|r| !r.amplifier.is_any() || !r.duration.is_any()) {
                let reqs_ok = e.reqs.iter().all(|req| {
                    active_effects
                        .iter()
                        .any(|&(id, amp, dur)| id == req.effect_id && req.amplifier.matches(amp) && req.duration.matches(dur))
                });
                if !reqs_ok {
                    continue;
                }
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }

    /// `ChangeDimensionTrigger.trigger` (`minecraft:changed_dimension`).
    pub fn on_changed_dimension(&mut self, from: u8, to: u8) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.changed_dim {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.from.is_none_or(|f| f == from)
                && e.to.is_none_or(|t| t == to)
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    /// `BredAnimalsTrigger.trigger` (`minecraft:bred_animals`).
    pub fn on_bred_animals(&mut self, parent_ty: u16, partner_ty: u16, child_ty: u16) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.bred {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            let child_ok = e.child.as_ref().is_none_or(|m| m.matches(child_ty));
            let parents_ok = (e.parent.as_ref().is_none_or(|m| m.matches(parent_ty))
                && e.partner.as_ref().is_none_or(|m| m.matches(partner_ty)))
                || (e.parent.as_ref().is_none_or(|m| m.matches(partner_ty))
                    && e.partner.as_ref().is_none_or(|m| m.matches(parent_ty)));
            if child_ok && parents_ok {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    /// `TameAnimalTrigger.trigger` (`minecraft:tame_animal`).
    pub fn on_tame_animal(&mut self, entity_ty: u16, variant: i32) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.tame {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.entity.as_ref().is_some_and(|m| !m.matches(entity_ty)) {
                continue;
            }
            if e.cat_variant.is_some_and(|cv| entity_ty != reg.triggers.cat_entity_ty || variant != cv) {
                continue;
            }
            if e.wolf_variant.is_some_and(|wv| entity_ty != reg.triggers.wolf_entity_ty || variant != wv) {
                continue;
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }

    /// `FishingRodHookedTrigger.trigger` (`minecraft:fishing_rod_hooked`).
    pub fn on_fishing_rod_hooked(&mut self, rod_item: u32, caught_item: u32) -> Vec<Completed> {
        self.on_fishing_rod_hooked_ctx(&Stack::new(rod_item, 1), &Stack::new(caught_item, 1), None)
    }

    pub fn on_fishing_rod_hooked_ctx(&mut self, rod: &Stack, item: &Stack, hooked_entity_ty: Option<u16>) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.fishing {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.rod.as_ref().is_some_and(|c| !c.matches_stack(rod)) {
                continue;
            }
            if e.item.as_ref().is_some_and(|c| !c.matches_stack(item)) {
                continue;
            }
            if let Some(ent) = &e.entity {
                if !hooked_entity_ty.is_some_and(|t| ent.matches(t)) {
                    continue;
                }
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }

    /// `TradeTrigger.trigger` (`minecraft:villager_trade`).
    pub fn on_villager_trade(&mut self, player_y: f64) -> Vec<Completed> {
        self.on_villager_trade_ctx(player_y, None, None)
    }

    pub fn on_villager_trade_ctx(&mut self, player_y: f64, villager_ty: Option<u16>, item: Option<&Stack>) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.trade {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.min_y.is_some_and(|min_y| player_y < min_y) {
                continue;
            }
            if let Some(vt) = &e.villager {
                if !villager_ty.is_some_and(|t| vt.matches(t)) {
                    continue;
                }
            }
            if let Some(ic) = &e.item {
                if !item.is_some_and(|s| ic.matches_stack(s)) {
                    continue;
                }
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }

    /// `KilledTrigger.trigger` (`minecraft:entity_killed_player`).
    pub fn on_entity_killed_player(&mut self, attacker_ty: u16) -> Vec<Completed> {
        let ctx = KillCtx { entity_ty: attacker_ty, ..Default::default() };
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.entity_killed_player {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.matches_ctx(&ctx) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    /// `EntityHurtPlayerTrigger.trigger` (`minecraft:entity_hurt_player`).
    pub fn on_entity_hurt_player(&mut self, blocked: bool, is_projectile: bool) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.entity_hurt_player {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.blocked.is_none_or(|b| b == blocked)
                && e.is_projectile.is_none_or(|p| p == is_projectile)
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    /// `PlayerHurtEntityTrigger.trigger` (`minecraft:player_hurt_entity`).
    pub fn on_player_hurt_entity(&mut self, direct_entity_ty: u16, is_projectile: bool, dealt: f32, is_mace_smash: bool) -> Vec<Completed> {
        self.on_player_hurt_entity_ctx(None, direct_entity_ty, is_projectile, dealt, is_mace_smash)
    }

    pub fn on_player_hurt_entity_ctx(
        &mut self,
        target_entity_ty: Option<u16>,
        direct_entity_ty: u16,
        is_projectile: bool,
        dealt: f32,
        is_mace_smash: bool,
    ) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.player_hurt_entity {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if let Some(ent) = &e.entity {
                if !target_entity_ty.is_some_and(|t| ent.matches(t)) {
                    continue;
                }
            }
            if e.direct_entity.as_ref().is_some_and(|m| !m.matches(direct_entity_ty)) {
                continue;
            }
            if e.is_projectile.is_some_and(|p| p != is_projectile) {
                continue;
            }
            if e.requires_mace_smash && !is_mace_smash {
                continue;
            }
            if e.min_dealt.is_some_and(|min| dealt < min) {
                continue;
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }

    /// `SummonedEntityTrigger.trigger` (`minecraft:summoned_entity`).
    pub fn on_summoned_entity(&mut self, entity_ty: u16) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.summoned {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.entity.as_ref().is_none_or(|m| m.matches(entity_ty))
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_crafter_recipe_crafted(&mut self, result_item: u32, ingredients: &[u32]) -> Vec<Completed> {
        self.trigger_recipes(&registry().triggers.crafter_recipe, result_item, ingredients)
    }

    pub fn on_recipe_crafted(&mut self, result_item: u32, ingredients: &[u32]) -> Vec<Completed> {
        self.trigger_recipes(&registry().triggers.recipe_crafted, result_item, ingredients)
    }

    fn trigger_recipes(&mut self, list: &[RecipeEntry], result_item: u32, ingredients: &[u32]) -> Vec<Completed> {
        let mut done = Vec::new();
        for e in list {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && triggers::recipe_matches(e, result_item, ingredients) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_spear_mobs(&mut self, count: i32) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.spear_mobs {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.min_count.is_none_or(|min| count >= min) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    // ----------------------------------------- Remaining 31 Vanilla 26.3 CriteriaTriggers

    pub fn on_recipe_unlocked(&mut self, recipe_id: &str) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.recipe_unlocked {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && triggers::recipe_id_matches(e, recipe_id) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_used_ender_eye(&mut self, distance_sq: f64) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.used_ender_eye {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.distance.matches_sq(distance_sq) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_cured_zombie_villager(&mut self, zombie_ty: u16, villager_ty: u16) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.cured_zombie_villager {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.first.as_ref().is_none_or(|m| m.matches(zombie_ty))
                && e.second.as_ref().is_none_or(|m| m.matches(villager_ty))
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_item_durability_changed(&mut self, stack: &Stack, new_damage: i32, delta: i32) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        let max_d = super::predicates::stack_max_damage(stack);
        let remaining = max_d - new_damage;
        for e in &reg.triggers.item_durability_changed {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.item.as_ref().is_none_or(|c| c.matches_stack(stack))
                && e.durability.matches(remaining)
                && e.delta.matches(delta)
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_levitation(&mut self, start_pos: [f64; 3], cur_pos: [f64; 3], duration_ticks: i32) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.levitation {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.distance.is_none_or(|d| d.matches(start_pos, cur_pos))
                && e.duration.matches(duration_ticks)
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    fn trigger_distance_list(
        &mut self,
        list: &[triggers::DistanceEntry],
        start_dim: u8,
        start_pos: [f64; 3],
        end_pos: [f64; 3],
        cause_ty: Option<u16>,
    ) -> Vec<Completed> {
        let mut done = Vec::new();
        for e in list {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if e.start_dim.is_some_and(|d| d != start_dim) {
                continue;
            }
            if e.start_pos.is_some_and(|p| !p.matches(start_pos)) {
                continue;
            }
            if e.distance.is_some_and(|d| !d.matches(start_pos, end_pos)) {
                continue;
            }
            if let Some(c) = &e.cause {
                if !cause_ty.is_some_and(|t| c.matches(t)) {
                    continue;
                }
            }
            if let (_, Some(comp)) = self.award(e.adv, e.crit) {
                done.push(comp);
            }
        }
        done
    }

    pub fn on_nether_travel(&mut self, entered_pos: [f64; 3], exit_pos: [f64; 3]) -> Vec<Completed> {
        self.trigger_distance_list(&registry().triggers.nether_travel, 1, entered_pos, exit_pos, None)
    }

    pub fn on_fall_from_height(&mut self, dim: u8, start_pos: [f64; 3], end_pos: [f64; 3]) -> Vec<Completed> {
        self.trigger_distance_list(&registry().triggers.fall_from_height, dim, start_pos, end_pos, None)
    }

    pub fn on_ride_entity_in_lava(&mut self, dim: u8, start_pos: [f64; 3], end_pos: [f64; 3]) -> Vec<Completed> {
        self.trigger_distance_list(&registry().triggers.ride_entity_in_lava, dim, start_pos, end_pos, None)
    }

    pub fn on_fall_after_explosion(&mut self, dim: u8, start_pos: [f64; 3], end_pos: [f64; 3], cause_ty: Option<u16>) -> Vec<Completed> {
        self.trigger_distance_list(&registry().triggers.fall_after_explosion, dim, start_pos, end_pos, cause_ty)
    }

    pub fn on_channeled_lightning(&mut self, victim_types: &[u16]) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.channeled_lightning {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && triggers::victims_match(e, victim_types, None) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_shot_crossbow(&mut self, stack: &Stack) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.shot_crossbow {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.item.as_ref().is_none_or(|c| c.matches_stack(stack)) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_using_item(&mut self, stack: &Stack) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.using_item {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && e.item.as_ref().is_none_or(|c| c.matches_stack(stack)) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_killed_by_arrow(&mut self, victim_types: &[u16], fired_from_weapon: Option<&Stack>) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.killed_by_arrow {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && triggers::victims_match(e, victim_types, fired_from_weapon) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_bee_nest_destroyed(&mut self, block_state: u16, tool: &Stack, bees_inside: i32) -> Vec<Completed> {
        let reg = registry();
        let block_id = rine_data::get().blocks.state(block_state).block;
        let mut done = Vec::new();
        for e in &reg.triggers.bee_nest_destroyed {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.block.as_ref().is_none_or(|m| m.matches(block_id))
                && e.item.as_ref().is_none_or(|c| c.matches_stack(tool))
                && e.num_bees_inside.matches(bees_inside)
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_target_hit(&mut self, signal_strength: i32, projectile_ty: u16, player_pos: [f64; 3], target_pos: [f64; 3]) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.target_hit {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.signal_strength.matches(signal_strength)
                && e.projectile.as_ref().is_none_or(|m| m.matches(projectile_ty))
                && e.distance.is_none_or(|d| d.matches(player_pos, target_pos))
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_player_generates_container_loot(&mut self, loot_table: &str) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.player_generates_container_loot {
            if !self.is_done(e.adv) && !self.has_criterion(e.adv, e.crit) && triggers::loot_table_matches(e, loot_table) {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    fn trigger_item_entity_list(&mut self, list: &[triggers::ItemEntityEntry], stack: &Stack, entity_ty: u16) -> Vec<Completed> {
        let mut done = Vec::new();
        for e in list {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.item.as_ref().is_none_or(|c| c.matches_stack(stack))
                && e.entity.as_ref().is_none_or(|m| m.matches(entity_ty))
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    pub fn on_thrown_item_picked_up_by_entity(&mut self, stack: &Stack, entity_ty: u16) -> Vec<Completed> {
        self.trigger_item_entity_list(&registry().triggers.thrown_item_picked_up_by_entity, stack, entity_ty)
    }

    pub fn on_thrown_item_picked_up_by_player(&mut self, stack: &Stack, entity_ty: u16) -> Vec<Completed> {
        self.trigger_item_entity_list(&registry().triggers.thrown_item_picked_up_by_player, stack, entity_ty)
    }

    pub fn on_player_interacted_with_entity(&mut self, stack: &Stack, entity_ty: u16) -> Vec<Completed> {
        self.trigger_item_entity_list(&registry().triggers.player_interacted_with_entity, stack, entity_ty)
    }

    pub fn on_player_sheared_equipment(&mut self, stack: &Stack, entity_ty: u16) -> Vec<Completed> {
        self.trigger_item_entity_list(&registry().triggers.player_sheared_equipment, stack, entity_ty)
    }

    pub fn on_lightning_strike(&mut self, lightning_ty: u16, bystander_ty: u16) -> Vec<Completed> {
        self.on_lightning_strike_bystanders(lightning_ty, &[bystander_ty])
    }

    pub fn on_lightning_strike_bystanders(&mut self, lightning_ty: u16, bystander_tys: &[u16]) -> Vec<Completed> {
        let reg = registry();
        let mut done = Vec::new();
        for e in &reg.triggers.lightning_strike {
            if !self.is_done(e.adv)
                && !self.has_criterion(e.adv, e.crit)
                && e.first.as_ref().is_none_or(|m| m.matches(lightning_ty))
                && e.second.as_ref().is_none_or(|m| bystander_tys.iter().any(|&bt| m.matches(bt)))
            {
                if let (_, Some(c)) = self.award(e.adv, e.crit) {
                    done.push(c);
                }
            }
        }
        done
    }

    fn trigger_simple(&mut self, list: &[SimpleEntry]) -> Vec<Completed> {
        let mut done = Vec::new();
        for e in list {
            if self.is_done(e.adv) || self.has_criterion(e.adv, e.crit) {
                continue;
            }
            if let (_, Some(c)) = self.award(e.adv, e.crit) {
                done.push(c);
            }
        }
        done
    }
}

#[cfg(test)]
mod batch3_adv_tests {
    use super::*;
    use crate::advancements::predicates::ALL_CRITERIA_TRIGGERS;

    #[test]
    fn all_58_vanilla_criteria_triggers_are_recognized_and_indexed() {
        rine_data::init();
        let mut ti = triggers::TriggerIndex::default();
        for (i, &trig) in ALL_CRITERIA_TRIGGERS.iter().enumerate() {
            assert!(
                ti.register_criterion(i as u16, 0, trig, None),
                "trigger {trig} must be recognized by TriggerIndex::register_criterion"
            );
        }
        assert_eq!(ALL_CRITERIA_TRIGGERS.len(), 58);
    }

    #[test]
    fn levitation_nether_travel_bullseye_honey_slide_crossbow_and_structures() {
        rine_data::init();
        let data = rine_data::get();
        let reg = registry();
        let mut pa = PlayerAdvancements::new();

        // 1. Levitation: minecraft:end/levitate (50 blocks vertically)
        let lev = reg.by_id("minecraft:end/levitate").unwrap();
        assert!(pa.on_levitation([0.0, 64.0, 0.0], [0.0, 90.0, 0.0], 100).is_empty());
        assert!(!pa.is_done(lev));
        assert!(!pa.on_levitation([0.0, 64.0, 0.0], [0.0, 115.0, 0.0], 120).is_empty());
        assert!(pa.is_done(lev));

        // 2. Nether travel: minecraft:nether/fast_travel (7000 blocks horizontally in Overworld)
        let fast = reg.by_id("minecraft:nether/fast_travel").unwrap();
        assert!(pa.on_nether_travel([0.0, 64.0, 0.0], [500.0, 64.0, 0.0]).is_empty());
        assert!(!pa.is_done(fast));
        assert!(!pa.on_nether_travel([0.0, 64.0, 0.0], [7001.0, 64.0, 0.0]).is_empty());
        assert!(pa.is_done(fast));

        // 3. Target hit: minecraft:adventure/bullseye (signal 15 from >= 30 blocks)
        let bullseye = reg.by_id("minecraft:adventure/bullseye").unwrap();
        let arrow_ty = data.entities.id("arrow").unwrap() as u16;
        assert!(pa.on_target_hit(14, arrow_ty, [0.0, 64.0, 0.0], [35.0, 64.0, 0.0]).is_empty());
        assert!(pa.on_target_hit(15, arrow_ty, [0.0, 64.0, 0.0], [10.0, 64.0, 0.0]).is_empty());
        assert!(!pa.is_done(bullseye));
        assert!(!pa.on_target_hit(15, arrow_ty, [0.0, 64.0, 0.0], [35.0, 64.0, 0.0]).is_empty());
        assert!(pa.is_done(bullseye));

        // 4. Slide down honey block: minecraft:adventure/honey_block_slide
        let honey = reg.by_id("minecraft:adventure/honey_block_slide").unwrap();
        let honey_st = data.blocks.default_state("minecraft:honey_block");
        assert!(!pa.on_slide_down_block(honey_st).is_empty());
        assert!(pa.is_done(honey));

        // 5. Shot crossbow: minecraft:adventure/ol_betsy
        let betsy = reg.by_id("minecraft:adventure/ol_betsy").unwrap();
        let xbow = Stack::new(data.items.by_name("crossbow").unwrap().id, 1);
        assert!(!pa.on_shot_crossbow(&xbow).is_empty());
        assert!(pa.is_done(betsy));

        // 6. Structure predicate in location: minecraft:nether/find_fortress ("A Terrible Fortress")
        let fort = reg.by_id("minecraft:nether/find_fortress").unwrap();
        assert!(pa.on_location_ctx(&PlayerLocationCtx { dim: 1, structures: &[], ..Default::default() }).is_empty());
        assert!(!pa.is_done(fort));
        assert!(!pa.on_location_ctx(&PlayerLocationCtx {
            dim: 1,
            structures: &["minecraft:fortress"],
            ..Default::default()
        }).is_empty());
        assert!(pa.is_done(fort));

        // 7. Killed by arrow (Two Birds, One Arrow / Arbalistic)
        let arbalistic = reg.by_id("minecraft:adventure/arbalistic").unwrap();
        let types = [
            data.entities.id("zombie").unwrap() as u16,
            data.entities.id("skeleton").unwrap() as u16,
            data.entities.id("creeper").unwrap() as u16,
            data.entities.id("spider").unwrap() as u16,
            data.entities.id("pig").unwrap() as u16,
        ];
        assert!(!pa.on_killed_by_arrow(&types, Some(&xbow)).is_empty());
        assert!(pa.is_done(arbalistic));
    }
}
