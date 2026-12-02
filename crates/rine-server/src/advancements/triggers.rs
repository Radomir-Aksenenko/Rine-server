//! Precompiled vanilla 26.3 advancement criteria trigger indices and zero-allocation matchers.
//!
//! Covers all 58 Vanilla 26.3 `CriteriaTriggers` (`CriteriaTriggers.java`) with full
//! predicate support (`slots`, `components`, `predicates`, `killing_blow`, `distance`,
//! `state`, `offset`, `smokey`, `biomes`, `structures`, `equipment`, `stepping_on`,
//! `vehicle`, `position`, `block`, `fluid`, `source`, `amplifier`, `duration`, `villager`,
//! `entity`, and non-empty `tick`).

use super::predicates::{
    norm_eq, norm_ns, parse_item_sub_preds, parse_state_props, parse_structures, state_props_match,
    structures_match, DistancePred, EffectReq, ItemSubPred, KillCtx, MinMaxF64, MinMaxI32,
    PlayerLocationCtx, PosPred, SlotsPred,
};
use crate::stack::Stack;
use serde_json::Value;

#[derive(Clone, Debug)]
pub(super) struct ItemCond {
    pub(super) items: Vec<u32>,
    pub(super) min_count: i32,
    pub(super) max_count: Option<i32>,
    pub(super) sub_preds: Vec<ItemSubPred>,
}

impl ItemCond {
    #[inline]
    pub(super) fn matches_item(&self, item: u32) -> bool {
        self.items.is_empty() || self.items.contains(&item)
    }

    #[inline]
    pub(super) fn matches_stack(&self, stack: &Stack) -> bool {
        if stack.is_empty() || !self.matches_item(stack.item) {
            return false;
        }
        if stack.count < self.min_count {
            return false;
        }
        if let Some(hi) = self.max_count {
            if stack.count > hi {
                return false;
            }
        }
        self.sub_preds.iter().all(|p| p.matches(stack))
    }

    #[inline]
    pub(super) fn has_sub_preds(&self) -> bool {
        !self.sub_preds.is_empty()
    }
}

#[derive(Clone, Debug)]
pub(super) struct IdSet16 {
    ids: Vec<u16>,
}

impl IdSet16 {
    pub(super) fn from_vec(mut ids: Vec<u16>) -> Self {
        ids.sort_unstable();
        ids.dedup();
        Self { ids }
    }

    #[inline]
    pub(super) fn is_empty(&self) -> bool {
        self.ids.is_empty()
    }

    #[inline]
    pub(super) fn matches(&self, id: u16) -> bool {
        self.ids.is_empty() || self.ids.binary_search(&id).is_ok()
    }
}

#[derive(Clone, Debug)]
pub(super) struct InvEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) conds: Vec<ItemCond>,
    pub(super) slots: Option<SlotsPred>,
}

#[derive(Clone, Debug)]
pub(super) struct KillEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) entity: Option<IdSet16>,
    pub(super) is_projectile: Option<bool>,
    pub(super) is_fire: Option<bool>,
    pub(super) is_explosion: Option<bool>,
    pub(super) direct_entity: Option<IdSet16>,
    pub(super) distance: Option<DistancePred>,
}

impl KillEntry {
    #[inline]
    pub(super) fn matches_ctx(&self, ctx: &KillCtx) -> bool {
        if self.entity.as_ref().is_some_and(|m| !m.matches(ctx.entity_ty)) {
            return false;
        }
        if self.is_projectile.is_some_and(|want| want != ctx.is_projectile) {
            return false;
        }
        if self.is_fire.is_some_and(|want| want != ctx.is_fire) {
            return false;
        }
        if self.is_explosion.is_some_and(|want| want != ctx.is_explosion) {
            return false;
        }
        if let Some(de) = &self.direct_entity {
            if !ctx.direct_entity_ty.is_some_and(|t| de.matches(t)) {
                return false;
            }
        }
        if let Some(dist) = self.distance {
            if !dist.matches(ctx.attacker_pos, ctx.target_pos) {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug)]
pub(super) struct BlockEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) block: Option<IdSet16>,
    pub(super) state_props: Vec<(String, String)>,
    pub(super) offset: [i32; 3],
}

impl BlockEntry {
    #[inline]
    pub(super) fn matches_state(&self, block_state: u16) -> bool {
        let block_id = rine_data::get().blocks.state(block_state).block;
        self.block.as_ref().is_none_or(|m| m.matches(block_id))
            && state_props_match(block_state, &self.state_props)
    }
}

#[derive(Clone, Debug)]
pub(super) struct ItemEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) item: Option<ItemCond>,
}

#[derive(Clone, Debug)]
pub(super) struct UseOnBlockEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) states: Option<IdSet16>,
    pub(super) item: Option<ItemCond>,
    pub(super) smokey: Option<bool>,
    pub(super) biomes: Option<IdSet16>,
}

/// Rich player/location matcher used by `minecraft:location` and non-empty `minecraft:tick`.
#[derive(Clone, Debug)]
pub(super) struct LocationEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) biome: Option<IdSet16>,
    pub(super) dimension: Option<u8>,
    pub(super) structures: Vec<String>,
    pub(super) position: Option<PosPred>,
    pub(super) smokey: Option<bool>,
    pub(super) block: Option<IdSet16>,
    pub(super) block_props: Vec<(String, String)>,
    pub(super) fluid: Option<IdSet16>,
    pub(super) stepping_on: Option<IdSet16>,
    pub(super) vehicle: Option<IdSet16>,
    /// Optional equipment checks: `[head, chest, legs, feet, mainhand, offhand]`.
    pub(super) equipment: [Option<ItemCond>; 6],
    pub(super) effects: Vec<EffectReq>,
}

impl LocationEntry {
    #[inline]
    pub(super) fn matches_ctx(&self, ctx: &PlayerLocationCtx<'_>) -> bool {
        if self.dimension.is_some_and(|d| d != ctx.dim) {
            return false;
        }
        if self.biome.as_ref().is_some_and(|m| !m.matches(ctx.biome_id)) {
            return false;
        }
        if !structures_match(&self.structures, ctx.structures) {
            return false;
        }
        if self.position.is_some_and(|p| !p.matches(ctx.pos)) {
            return false;
        }
        if self.smokey.is_some_and(|s| s != ctx.smokey) {
            return false;
        }
        if let Some(blk) = &self.block {
            let bid = rine_data::get().blocks.state(ctx.feet_state).block;
            if !blk.matches(bid) || !state_props_match(ctx.feet_state, &self.block_props) {
                return false;
            }
        }
        if let Some(fl) = &self.fluid {
            let fid = rine_data::get().blocks.state(ctx.fluid_state).block;
            if !fl.matches(fid) {
                return false;
            }
        }
        if let Some(step) = &self.stepping_on {
            let sid = rine_data::get().blocks.state(ctx.stepping_on_state).block;
            if !step.matches(sid) {
                return false;
            }
        }
        if let Some(veh) = &self.vehicle {
            if !ctx.vehicle_ty.is_some_and(|vt| veh.matches(vt)) {
                return false;
            }
        }
        for (want, got) in self.equipment.iter().zip(ctx.equipment.iter()) {
            if let Some(ic) = want {
                if !got.is_some_and(|s| ic.matches_stack(s)) {
                    return false;
                }
            }
        }
        for req in &self.effects {
            let ok = ctx
                .effects
                .iter()
                .any(|&(id, amp, dur)| id == req.effect_id && req.amplifier.matches(amp) && req.duration.matches(dur));
            if !ok {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug)]
pub(super) struct SimpleEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
}

#[derive(Clone, Debug)]
pub(super) struct EffectsEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) required_mask: u64,
    pub(super) reqs: Vec<EffectReq>,
    pub(super) source: Option<IdSet16>,
}

#[derive(Clone, Debug)]
pub(super) struct ChangedDimEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) from: Option<u8>,
    pub(super) to: Option<u8>,
}

#[derive(Clone, Debug)]
pub(super) struct BredEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) parent: Option<IdSet16>,
    pub(super) partner: Option<IdSet16>,
    pub(super) child: Option<IdSet16>,
}

#[derive(Clone, Debug)]
pub(super) struct TameEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) entity: Option<IdSet16>,
    pub(super) cat_variant: Option<i32>,
    pub(super) wolf_variant: Option<i32>,
}

#[derive(Clone, Debug)]
pub(super) struct FishingEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) rod: Option<ItemCond>,
    pub(super) item: Option<ItemCond>,
    pub(super) entity: Option<IdSet16>,
}

#[derive(Clone, Debug)]
pub(super) struct TradeEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) min_y: Option<f64>,
    pub(super) villager: Option<IdSet16>,
    pub(super) item: Option<ItemCond>,
}

#[derive(Clone, Debug)]
pub(super) struct EntityHurtPlayerEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) blocked: Option<bool>,
    pub(super) is_projectile: Option<bool>,
}

#[derive(Clone, Debug)]
pub(super) struct PlayerHurtEntityEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) entity: Option<IdSet16>,
    pub(super) direct_entity: Option<IdSet16>,
    pub(super) is_projectile: Option<bool>,
    pub(super) min_dealt: Option<f32>,
    pub(super) requires_mace_smash: bool,
}

#[derive(Clone, Debug)]
pub(super) struct RecipeEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) result_item: u32,
    pub(super) ingredients: Vec<ItemCond>,
}

#[derive(Clone, Debug)]
pub(super) struct ConstructBeaconEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) min_level: Option<i32>,
    pub(super) max_level: Option<i32>,
}

#[derive(Clone, Debug)]
pub(super) struct SpearMobsEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) min_count: Option<i32>,
}

#[derive(Clone, Debug)]
pub(super) struct RecipeUnlockedEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) recipe: String,
}

#[derive(Clone, Debug)]
pub(super) struct UsedEnderEyeEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) distance: MinMaxF64,
}

#[derive(Clone, Debug)]
pub(super) struct DurabilityEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) item: Option<ItemCond>,
    pub(super) durability: MinMaxI32,
    pub(super) delta: MinMaxI32,
}

#[derive(Clone, Debug)]
pub(super) struct LevitationEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) distance: Option<DistancePred>,
    pub(super) duration: MinMaxI32,
}

#[derive(Clone, Debug)]
pub(super) struct DistanceEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) distance: Option<DistancePred>,
    pub(super) start_pos: Option<PosPred>,
    pub(super) start_dim: Option<u8>,
    pub(super) cause: Option<IdSet16>,
}

#[derive(Clone, Debug)]
pub(super) struct VictimsEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) victims: Vec<IdSet16>,
    pub(super) unique_entity_types: MinMaxI32,
    pub(super) fired_from_weapon: Option<ItemCond>,
}

#[derive(Clone, Debug)]
pub(super) struct BeeNestEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) block: Option<IdSet16>,
    pub(super) item: Option<ItemCond>,
    pub(super) num_bees_inside: MinMaxI32,
}

#[derive(Clone, Debug)]
pub(super) struct TargetHitEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) signal_strength: MinMaxI32,
    pub(super) projectile: Option<IdSet16>,
    pub(super) distance: Option<DistancePred>,
}

#[derive(Clone, Debug)]
pub(super) struct LootTableEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) loot_table: String,
}

#[derive(Clone, Debug)]
pub(super) struct ItemEntityEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) item: Option<ItemCond>,
    pub(super) entity: Option<IdSet16>,
}

#[derive(Clone, Debug)]
pub(super) struct EntityPairEntry {
    pub(super) adv: u16,
    pub(super) crit: u16,
    pub(super) first: Option<IdSet16>,
    pub(super) second: Option<IdSet16>,
}

/// Precompiled trigger buckets built once at startup for all 58 Vanilla 26.3 triggers.
#[derive(Default)]
pub(super) struct TriggerIndex {
    pub(super) inv: Vec<InvEntry>,
    pub(super) kill: Vec<KillEntry>,
    pub(super) placed: Vec<BlockEntry>,
    pub(super) enter_block: Vec<BlockEntry>,
    pub(super) consume: Vec<ItemEntry>,
    pub(super) bucket: Vec<ItemEntry>,
    pub(super) use_on_block: Vec<UseOnBlockEntry>,
    pub(super) default_block_use: Vec<UseOnBlockEntry>,
    pub(super) any_block_use: Vec<UseOnBlockEntry>,
    pub(super) allay_drop_item_on_block: Vec<UseOnBlockEntry>,
    pub(super) location: Vec<LocationEntry>,
    pub(super) tick_pred: Vec<LocationEntry>,
    pub(super) slept: Vec<SimpleEntry>,
    pub(super) totem: Vec<SimpleEntry>,
    pub(super) enchanted_item: Vec<SimpleEntry>,
    pub(super) brewed_potion: Vec<SimpleEntry>,
    pub(super) construct_beacon: Vec<ConstructBeaconEntry>,
    pub(super) tick: Vec<SimpleEntry>,
    pub(super) effects: Vec<EffectsEntry>,
    pub(super) changed_dim: Vec<ChangedDimEntry>,
    pub(super) bred: Vec<BredEntry>,
    pub(super) tame: Vec<TameEntry>,
    pub(super) fishing: Vec<FishingEntry>,
    pub(super) trade: Vec<TradeEntry>,
    pub(super) entity_killed_player: Vec<KillEntry>,
    pub(super) entity_hurt_player: Vec<EntityHurtPlayerEntry>,
    pub(super) player_hurt_entity: Vec<PlayerHurtEntityEntry>,
    pub(super) summoned: Vec<KillEntry>,
    pub(super) crafter_recipe: Vec<RecipeEntry>,
    pub(super) recipe_crafted: Vec<RecipeEntry>,
    pub(super) spear_mobs: Vec<SpearMobsEntry>,
    // Additional 31 Vanilla 26.3 CriteriaTriggers (total 58/58):
    pub(super) impossible_count: usize,
    pub(super) recipe_unlocked: Vec<RecipeUnlockedEntry>,
    pub(super) used_ender_eye: Vec<UsedEnderEyeEntry>,
    pub(super) cured_zombie_villager: Vec<EntityPairEntry>,
    pub(super) item_durability_changed: Vec<DurabilityEntry>,
    pub(super) levitation: Vec<LevitationEntry>,
    pub(super) nether_travel: Vec<DistanceEntry>,
    pub(super) channeled_lightning: Vec<VictimsEntry>,
    pub(super) shot_crossbow: Vec<ItemEntry>,
    pub(super) killed_by_arrow: Vec<VictimsEntry>,
    pub(super) hero_of_the_village: Vec<SimpleEntry>,
    pub(super) voluntary_exile: Vec<SimpleEntry>,
    pub(super) slide_down_block: Vec<BlockEntry>,
    pub(super) bee_nest_destroyed: Vec<BeeNestEntry>,
    pub(super) target_hit: Vec<TargetHitEntry>,
    pub(super) player_generates_container_loot: Vec<LootTableEntry>,
    pub(super) thrown_item_picked_up_by_entity: Vec<ItemEntityEntry>,
    pub(super) thrown_item_picked_up_by_player: Vec<ItemEntityEntry>,
    pub(super) player_interacted_with_entity: Vec<ItemEntityEntry>,
    pub(super) player_sheared_equipment: Vec<ItemEntityEntry>,
    pub(super) started_riding: Vec<LocationEntry>,
    pub(super) lightning_strike: Vec<EntityPairEntry>,
    pub(super) using_item: Vec<ItemEntry>,
    pub(super) fall_from_height: Vec<DistanceEntry>,
    pub(super) ride_entity_in_lava: Vec<DistanceEntry>,
    pub(super) kill_mob_near_sculk_catalyst: Vec<KillEntry>,
    pub(super) avoid_vibration: Vec<SimpleEntry>,
    pub(super) fall_after_explosion: Vec<DistanceEntry>,
    pub(super) cat_entity_ty: u16,
    pub(super) wolf_entity_ty: u16,
}

impl TriggerIndex {
    pub(super) fn finalize_ids(&mut self) {
        let ents = &rine_data::get().entities;
        self.cat_entity_ty = ents.id("cat").map_or(u16::MAX, |v| v as u16);
        self.wolf_entity_ty = ents.id("wolf").map_or(u16::MAX, |v| v as u16);
    }

    /// Registers a criterion for any of the 58 Vanilla 26.3 `CriteriaTriggers`.
    /// Returns `true` if the trigger id is recognized.
    pub(super) fn register_criterion(&mut self, adv: u16, crit: u16, trig: &str, cond: Option<&Value>) -> bool {
        let norm_trig = if trig.contains(':') { trig.to_string() } else { format!("minecraft:{trig}") };
        match norm_trig.as_str() {
            "minecraft:impossible" => {
                // Explicitly recognized; only grantable via `/advancement grant`.
                self.impossible_count += 1;
            }
            "minecraft:inventory_changed" => {
                let slots = cond.and_then(|c| c.get("slots")).and_then(SlotsPred::parse);
                let conds: Vec<ItemCond> = cond
                    .and_then(|c| c.get("items"))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().map(parse_item_cond).collect())
                    .unwrap_or_default();
                if slots.is_some() || !conds.is_empty() {
                    self.inv.push(InvEntry { adv, crit, conds, slots });
                }
            }
            "minecraft:player_killed_entity" => {
                self.kill.push(parse_kill_entry(adv, crit, cond));
            }
            "minecraft:entity_killed_player" => {
                self.entity_killed_player.push(parse_kill_entry(adv, crit, cond));
            }
            "minecraft:kill_mob_near_sculk_catalyst" => {
                self.kill_mob_near_sculk_catalyst.push(parse_kill_entry(adv, crit, cond));
            }
            "minecraft:placed_block" => {
                let loc = cond.and_then(|c| c.get("location"));
                let (names, props, offset) = loc.map(extract_location_block_full).unwrap_or_default();
                let block = {
                    let ids = names_to_block_ids(&names);
                    (!ids.is_empty()).then_some(ids)
                };
                self.placed.push(BlockEntry { adv, crit, block, state_props: props, offset });
            }
            "minecraft:enter_block" => {
                let block = cond
                    .and_then(|c| c.get("blocks").or_else(|| c.get("block")))
                    .map(|b| names_to_block_ids(&expand_names(b, "minecraft:block")))
                    .filter(|m| !m.is_empty());
                let state_props = cond.and_then(|c| c.get("state")).map(parse_state_props).unwrap_or_default();
                if block.is_some() || !state_props.is_empty() {
                    self.enter_block.push(BlockEntry { adv, crit, block, state_props, offset: [0; 3] });
                }
            }
            "minecraft:slide_down_block" => {
                let block = cond
                    .and_then(|c| c.get("blocks").or_else(|| c.get("block")))
                    .map(|b| names_to_block_ids(&expand_names(b, "minecraft:block")))
                    .filter(|m| !m.is_empty());
                let state_props = cond.and_then(|c| c.get("state")).map(parse_state_props).unwrap_or_default();
                self.slide_down_block.push(BlockEntry { adv, crit, block, state_props, offset: [0; 3] });
            }
            "minecraft:consume_item" => {
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                self.consume.push(ItemEntry { adv, crit, item });
            }
            "minecraft:filled_bucket" => {
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                self.bucket.push(ItemEntry { adv, crit, item });
            }
            "minecraft:shot_crossbow" => {
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                self.shot_crossbow.push(ItemEntry { adv, crit, item });
            }
            "minecraft:using_item" => {
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                self.using_item.push(ItemEntry { adv, crit, item });
            }
            "minecraft:item_used_on_block" => {
                self.use_on_block.push(parse_use_on_block_entry(adv, crit, cond));
            }
            "minecraft:default_block_use" => {
                self.default_block_use.push(parse_use_on_block_entry(adv, crit, cond));
            }
            "minecraft:any_block_use" => {
                self.any_block_use.push(parse_use_on_block_entry(adv, crit, cond));
            }
            "minecraft:allay_drop_item_on_block" => {
                self.allay_drop_item_on_block.push(parse_use_on_block_entry(adv, crit, cond));
            }
            "minecraft:location" => {
                if let Some(le) = parse_location_entry(adv, crit, cond.and_then(|c| c.get("player"))) {
                    self.location.push(le);
                }
            }
            "minecraft:tick" => {
                let is_empty = cond.is_none_or(|c| c.as_object().is_some_and(|m| m.is_empty()));
                if is_empty {
                    self.tick.push(SimpleEntry { adv, crit });
                } else if let Some(le) = parse_location_entry(adv, crit, cond.and_then(|c| c.get("player"))) {
                    self.tick_pred.push(le);
                }
            }
            "minecraft:started_riding" => {
                let le = parse_location_entry(adv, crit, cond.and_then(|c| c.get("player")))
                    .unwrap_or_else(|| empty_location_entry(adv, crit));
                self.started_riding.push(le);
            }
            "minecraft:slept_in_bed" => self.slept.push(SimpleEntry { adv, crit }),
            "minecraft:used_totem" => self.totem.push(SimpleEntry { adv, crit }),
            "minecraft:enchanted_item" => self.enchanted_item.push(SimpleEntry { adv, crit }),
            "minecraft:brewed_potion" => self.brewed_potion.push(SimpleEntry { adv, crit }),
            "minecraft:hero_of_the_village" => self.hero_of_the_village.push(SimpleEntry { adv, crit }),
            "minecraft:voluntary_exile" => self.voluntary_exile.push(SimpleEntry { adv, crit }),
            "minecraft:avoid_vibration" => self.avoid_vibration.push(SimpleEntry { adv, crit }),
            "minecraft:construct_beacon" => {
                let mm = cond.and_then(|c| c.get("level")).map(MinMaxI32::parse).unwrap_or_default();
                self.construct_beacon.push(ConstructBeaconEntry { adv, crit, min_level: mm.min, max_level: mm.max });
            }
            "minecraft:effects_changed" => {
                let source = cond.and_then(|c| c.get("source")).and_then(extract_entity_matcher);
                let mut mask = 0u64;
                let mut reqs = Vec::new();
                if let Some(m) = cond.and_then(|c| c.get("effects")).and_then(Value::as_object) {
                    for (k, v) in m {
                        if let Some((id, bit)) = effect_name_to_id_bit(k) {
                            mask |= bit;
                            let amplifier = v.get("amplifier").map(MinMaxI32::parse).unwrap_or_default();
                            let duration = v.get("duration").map(MinMaxI32::parse).unwrap_or_default();
                            reqs.push(EffectReq { effect_id: id, amplifier, duration });
                        }
                    }
                }
                if mask != 0 || source.is_some() {
                    self.effects.push(EffectsEntry { adv, crit, required_mask: mask, reqs, source });
                }
            }
            "minecraft:changed_dimension" => {
                let from = cond.and_then(|c| c.get("from")).and_then(Value::as_str).and_then(dim_str_to_id);
                let to = cond.and_then(|c| c.get("to")).and_then(Value::as_str).and_then(dim_str_to_id);
                self.changed_dim.push(ChangedDimEntry { adv, crit, from, to });
            }
            "minecraft:bred_animals" => {
                let parent = cond.and_then(|c| c.get("parent")).and_then(extract_entity_matcher);
                let partner = cond.and_then(|c| c.get("partner")).and_then(extract_entity_matcher);
                let child = cond.and_then(|c| c.get("child")).and_then(extract_entity_matcher);
                self.bred.push(BredEntry { adv, crit, parent, partner, child });
            }
            "minecraft:tame_animal" => {
                let ent_val = cond.and_then(|c| c.get("entity"));
                let entity = ent_val.and_then(extract_entity_matcher);
                let cat_variant = ent_val.and_then(|e| extract_variant_component(e, "minecraft:cat/variant", "minecraft:cat_variant"));
                let wolf_variant = ent_val.and_then(|e| extract_variant_component(e, "minecraft:wolf/variant", "minecraft:wolf_variant"));
                self.tame.push(TameEntry { adv, crit, entity, cat_variant, wolf_variant });
            }
            "minecraft:fishing_rod_hooked" => {
                let rod = cond.and_then(|c| c.get("rod")).map(parse_item_cond);
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                let entity = cond.and_then(|c| c.get("entity")).and_then(extract_entity_matcher);
                self.fishing.push(FishingEntry { adv, crit, rod, item, entity });
            }
            "minecraft:villager_trade" => {
                let min_y = cond.and_then(|c| c.get("player")).and_then(extract_player_min_y);
                let villager = cond.and_then(|c| c.get("villager")).and_then(extract_entity_matcher);
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                self.trade.push(TradeEntry { adv, crit, min_y, villager, item });
            }
            "minecraft:entity_hurt_player" => {
                let dmg = cond.and_then(|c| c.get("damage"));
                let blocked = dmg.and_then(|d| d.get("blocked")).and_then(Value::as_bool);
                let is_projectile = dmg.and_then(|d| d.get("type")).and_then(|t| parse_damage_tag(t, "#minecraft:is_projectile"));
                self.entity_hurt_player.push(EntityHurtPlayerEntry { adv, crit, blocked, is_projectile });
            }
            "minecraft:player_hurt_entity" => {
                let entity = cond.and_then(|c| c.get("entity")).and_then(extract_entity_matcher);
                let dmg = cond.and_then(|c| c.get("damage"));
                let dmg_type = dmg.and_then(|d| d.get("type"));
                let direct_entity = dmg_type.and_then(|t| t.get("direct_entity")).and_then(extract_entity_matcher);
                let is_projectile = dmg_type.and_then(|t| parse_damage_tag(t, "#minecraft:is_projectile"));
                let requires_mace_smash = dmg_type.and_then(|t| parse_damage_tag(t, "#minecraft:mace_smash")).unwrap_or(false);
                let min_dealt = dmg
                    .and_then(|d| d.get("dealt"))
                    .and_then(|v| v.as_f64().or_else(|| v.get("min").and_then(Value::as_f64)))
                    .map(|v| v as f32);
                self.player_hurt_entity.push(PlayerHurtEntityEntry {
                    adv,
                    crit,
                    entity,
                    direct_entity,
                    is_projectile,
                    min_dealt,
                    requires_mace_smash,
                });
            }
            "minecraft:summoned_entity" => {
                let entity = cond.and_then(|c| c.get("entity")).and_then(extract_entity_matcher);
                self.summoned.push(KillEntry {
                    adv,
                    crit,
                    entity,
                    is_projectile: None,
                    is_fire: None,
                    is_explosion: None,
                    direct_entity: None,
                    distance: None,
                });
            }
            "minecraft:crafter_recipe_crafted" | "minecraft:recipe_crafted" => {
                if let Some(rec_str) = cond.and_then(|c| c.get("recipes").or_else(|| c.get("recipe_id"))).and_then(Value::as_str) {
                    let item_reg = rine_data::get().registries.reg("minecraft:item");
                    if let Some(result_item) = item_reg.id_with_default_ns(rec_str) {
                        let ingredients: Vec<ItemCond> = cond
                            .and_then(|c| c.get("ingredients"))
                            .and_then(Value::as_array)
                            .map(|arr| arr.iter().map(parse_item_cond).collect())
                            .unwrap_or_default();
                        let entry = RecipeEntry { adv, crit, result_item, ingredients };
                        if norm_trig == "minecraft:crafter_recipe_crafted" {
                            self.crafter_recipe.push(entry);
                        } else {
                            self.recipe_crafted.push(entry);
                        }
                    }
                }
            }
            "minecraft:spear_mobs" => {
                let min_count = cond.and_then(|c| c.get("count")).and_then(Value::as_i64).map(|v| v as i32);
                self.spear_mobs.push(SpearMobsEntry { adv, crit, min_count });
            }
            "minecraft:recipe_unlocked" => {
                if let Some(r) = cond.and_then(|c| c.get("recipe")).and_then(Value::as_str) {
                    self.recipe_unlocked.push(RecipeUnlockedEntry { adv, crit, recipe: norm_ns(r) });
                }
            }
            "minecraft:used_ender_eye" => {
                let distance = cond.and_then(|c| c.get("distance")).map(MinMaxF64::parse).unwrap_or_default();
                self.used_ender_eye.push(UsedEnderEyeEntry { adv, crit, distance });
            }
            "minecraft:cured_zombie_villager" => {
                let first = cond.and_then(|c| c.get("zombie")).and_then(extract_entity_matcher);
                let second = cond.and_then(|c| c.get("villager")).and_then(extract_entity_matcher);
                self.cured_zombie_villager.push(EntityPairEntry { adv, crit, first, second });
            }
            "minecraft:item_durability_changed" => {
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                let durability = cond.and_then(|c| c.get("durability")).map(MinMaxI32::parse).unwrap_or_default();
                let delta = cond.and_then(|c| c.get("delta")).map(MinMaxI32::parse).unwrap_or_default();
                self.item_durability_changed.push(DurabilityEntry { adv, crit, item, durability, delta });
            }
            "minecraft:levitation" => {
                let distance = cond.and_then(|c| c.get("distance")).and_then(DistancePred::parse);
                let duration = cond.and_then(|c| c.get("duration")).map(MinMaxI32::parse).unwrap_or_default();
                self.levitation.push(LevitationEntry { adv, crit, distance, duration });
            }
            "minecraft:nether_travel" => {
                self.nether_travel.push(parse_distance_entry(adv, crit, cond));
            }
            "minecraft:fall_from_height" => {
                self.fall_from_height.push(parse_distance_entry(adv, crit, cond));
            }
            "minecraft:ride_entity_in_lava" => {
                self.ride_entity_in_lava.push(parse_distance_entry(adv, crit, cond));
            }
            "minecraft:fall_after_explosion" => {
                self.fall_after_explosion.push(parse_distance_entry(adv, crit, cond));
            }
            "minecraft:channeled_lightning" => {
                let victims = cond
                    .and_then(|c| c.get("victims"))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(extract_entity_matcher).collect())
                    .unwrap_or_default();
                self.channeled_lightning.push(VictimsEntry {
                    adv,
                    crit,
                    victims,
                    unique_entity_types: MinMaxI32::default(),
                    fired_from_weapon: None,
                });
            }
            "minecraft:killed_by_arrow" => {
                let victims = cond
                    .and_then(|c| c.get("victims"))
                    .and_then(Value::as_array)
                    .map(|arr| arr.iter().filter_map(extract_entity_matcher).collect())
                    .unwrap_or_default();
                let unique_entity_types = cond
                    .and_then(|c| c.get("unique_entity_types"))
                    .map(MinMaxI32::parse)
                    .unwrap_or_default();
                let fired_from_weapon = cond.and_then(|c| c.get("fired_from_weapon")).map(parse_item_cond);
                self.killed_by_arrow.push(VictimsEntry { adv, crit, victims, unique_entity_types, fired_from_weapon });
            }
            "minecraft:bee_nest_destroyed" => {
                let block = cond
                    .and_then(|c| c.get("block"))
                    .map(|b| names_to_block_ids(&expand_names(b, "minecraft:block")))
                    .filter(|m| !m.is_empty());
                let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
                let num_bees_inside = cond.and_then(|c| c.get("num_bees_inside")).map(MinMaxI32::parse).unwrap_or_default();
                self.bee_nest_destroyed.push(BeeNestEntry { adv, crit, block, item, num_bees_inside });
            }
            "minecraft:target_hit" => {
                let signal_strength = cond.and_then(|c| c.get("signal_strength")).map(MinMaxI32::parse).unwrap_or_default();
                let projectile = cond.and_then(|c| c.get("projectile")).and_then(extract_entity_matcher);
                let distance = cond.and_then(|c| {
                    c.get("player")
                        .and_then(extract_entity_distance)
                        .or_else(|| c.get("projectile").and_then(extract_entity_distance))
                });
                self.target_hit.push(TargetHitEntry { adv, crit, signal_strength, projectile, distance });
            }
            "minecraft:player_generates_container_loot" => {
                if let Some(lt) = cond.and_then(|c| c.get("loot_table")).and_then(Value::as_str) {
                    self.player_generates_container_loot.push(LootTableEntry { adv, crit, loot_table: norm_ns(lt) });
                }
            }
            "minecraft:thrown_item_picked_up_by_entity" => {
                self.thrown_item_picked_up_by_entity.push(parse_item_entity_entry(adv, crit, cond));
            }
            "minecraft:thrown_item_picked_up_by_player" => {
                self.thrown_item_picked_up_by_player.push(parse_item_entity_entry(adv, crit, cond));
            }
            "minecraft:player_interacted_with_entity" => {
                self.player_interacted_with_entity.push(parse_item_entity_entry(adv, crit, cond));
            }
            "minecraft:player_sheared_equipment" => {
                self.player_sheared_equipment.push(parse_item_entity_entry(adv, crit, cond));
            }
            "minecraft:lightning_strike" => {
                let first = cond.and_then(|c| c.get("lightning")).and_then(extract_entity_matcher);
                let second = cond.and_then(|c| c.get("bystander")).and_then(extract_entity_matcher);
                self.lightning_strike.push(EntityPairEntry { adv, crit, first, second });
            }
            _ => return false,
        }
        true
    }
}

#[inline]
pub(super) fn inventory_matches(entry: &InvEntry, slots: &[Stack]) -> bool {
    if let Some(sp) = entry.slots {
        if !sp.matches(slots) {
            return false;
        }
    }
    entry.conds.iter().all(|cond| {
        let mut total = 0i32;
        for s in slots {
            if !s.is_empty() && cond.matches_item(s.item) && (!cond.has_sub_preds() || cond.sub_preds.iter().all(|p| p.matches(s))) {
                total += s.count;
                if total >= cond.min_count && cond.max_count.is_none_or(|hi| total <= hi) {
                    return true;
                }
            }
        }
        false
    })
}

#[inline]
pub(super) fn recipe_matches(entry: &RecipeEntry, result_item: u32, ingredients: &[u32]) -> bool {
    if entry.result_item != result_item {
        return false;
    }
    let mut used_mask = 0u16;
    for pred in &entry.ingredients {
        let mut found = false;
        for (i, &ing) in ingredients.iter().take(16).enumerate() {
            if (used_mask & (1u16 << i)) == 0 && pred.matches_item(ing) {
                used_mask |= 1u16 << i;
                found = true;
                break;
            }
        }
        if !found {
            return false;
        }
    }
    true
}

#[inline]
pub(super) fn victims_match(entry: &VictimsEntry, victim_types: &[u16], weapon: Option<&Stack>) -> bool {
    if let Some(wp) = &entry.fired_from_weapon {
        if !weapon.is_some_and(|w| wp.matches_stack(w)) {
            return false;
        }
    }
    if !entry.unique_entity_types.is_any() {
        let mut uniq = [0u16; 16];
        let mut n = 0usize;
        for &vt in victim_types {
            if !uniq[..n].contains(&vt) && n < uniq.len() {
                uniq[n] = vt;
                n += 1;
            }
        }
        if !entry.unique_entity_types.matches(n as i32) {
            return false;
        }
    }
    if entry.victims.is_empty() {
        return true;
    }
    let mut used = 0u32;
    for req in &entry.victims {
        let mut found = false;
        for (i, &vt) in victim_types.iter().take(32).enumerate() {
            if (used & (1u32 << i)) == 0 && req.matches(vt) {
                used |= 1u32 << i;
                found = true;
                break;
            }
        }
        if !found {
            return false;
        }
    }
    true
}

#[inline]
pub(super) fn loot_table_matches(entry: &LootTableEntry, loot_table: &str) -> bool {
    norm_eq(&entry.loot_table, loot_table)
}

#[inline]
pub(super) fn recipe_id_matches(entry: &RecipeUnlockedEntry, recipe: &str) -> bool {
    norm_eq(&entry.recipe, recipe)
}

// ---------------------------------------------------------------- JSON parsing helpers

fn empty_location_entry(adv: u16, crit: u16) -> LocationEntry {
    LocationEntry {
        adv,
        crit,
        biome: None,
        dimension: None,
        structures: Vec::new(),
        position: None,
        smokey: None,
        block: None,
        block_props: Vec::new(),
        fluid: None,
        stepping_on: None,
        vehicle: None,
        equipment: [None, None, None, None, None, None],
        effects: Vec::new(),
    }
}

fn parse_kill_entry(adv: u16, crit: u16, cond: Option<&Value>) -> KillEntry {
    let entity = cond.and_then(|c| c.get("entity")).and_then(extract_entity_matcher);
    let distance = cond.and_then(|c| c.get("entity")).and_then(extract_entity_distance);
    let kb = cond.and_then(|c| c.get("killing_blow"));
    let is_projectile = kb.and_then(|k| parse_damage_tag(k, "#minecraft:is_projectile"));
    let is_fire = kb.and_then(|k| parse_damage_tag(k, "#minecraft:is_fire"));
    let is_explosion = kb.and_then(|k| parse_damage_tag(k, "#minecraft:is_explosion"));
    let direct_entity = kb.and_then(|k| k.get("direct_entity")).and_then(extract_entity_matcher);
    KillEntry { adv, crit, entity, is_projectile, is_fire, is_explosion, direct_entity, distance }
}

fn parse_use_on_block_entry(adv: u16, crit: u16, cond: Option<&Value>) -> UseOnBlockEntry {
    let loc = cond.and_then(|c| c.get("location"));
    let states = loc.and_then(extract_location_states);
    let item = loc.and_then(extract_location_item);
    let smokey = loc.and_then(extract_location_smokey);
    let biomes = loc.and_then(extract_location_biomes);
    UseOnBlockEntry { adv, crit, states, item, smokey, biomes }
}

fn parse_distance_entry(adv: u16, crit: u16, cond: Option<&Value>) -> DistanceEntry {
    let distance = cond.and_then(|c| c.get("distance")).and_then(DistancePred::parse);
    let sp = cond.and_then(|c| c.get("start_position"));
    let start_pos = sp.and_then(|s| s.get("position")).and_then(PosPred::parse);
    let start_dim = sp.and_then(|s| s.get("dimension")).and_then(Value::as_str).and_then(dim_str_to_id);
    let cause = cond.and_then(|c| c.get("cause")).and_then(extract_entity_matcher);
    DistanceEntry { adv, crit, distance, start_pos, start_dim, cause }
}

fn parse_item_entity_entry(adv: u16, crit: u16, cond: Option<&Value>) -> ItemEntityEntry {
    let item = cond.and_then(|c| c.get("item")).map(parse_item_cond);
    let entity = cond.and_then(|c| c.get("entity")).and_then(extract_entity_matcher);
    ItemEntityEntry { adv, crit, item, entity }
}

fn parse_location_entry(adv: u16, crit: u16, player_v: Option<&Value>) -> Option<LocationEntry> {
    let mut out = empty_location_entry(adv, crit);
    let Some(v) = player_v else {
        return None;
    };
    let mut any = false;
    populate_location_entry(v, &mut out, &mut any);
    any.then_some(out)
}

fn populate_location_entry(v: &Value, out: &mut LocationEntry, any: &mut bool) {
    match v {
        Value::Array(arr) => {
            for e in arr {
                populate_location_entry(e, out, any);
            }
        }
        Value::Object(map) => {
            if let Some(terms) = map.get("terms").and_then(Value::as_array) {
                for t in terms {
                    populate_location_entry(t, out, any);
                }
            }
            if let Some(pred) = map.get("predicate") {
                populate_location_entry(pred, out, any);
            }
            if let Some(loc) = map.get("minecraft:location").or_else(|| map.get("location")) {
                populate_location_entry(loc, out, any);
            }
            if let Some(b) = map.get("biomes") {
                let ids = names_to_biome_ids(&expand_names(b, "minecraft:worldgen/biome"));
                if !ids.is_empty() {
                    out.biome = Some(ids);
                    *any = true;
                }
            }
            if let Some(d) = map.get("dimension").and_then(Value::as_str).and_then(dim_str_to_id) {
                out.dimension = Some(d);
                *any = true;
            }
            if let Some(st) = map.get("structures") {
                let s = parse_structures(st);
                if !s.is_empty() {
                    out.structures = s;
                    *any = true;
                }
            }
            if let Some(pos) = map.get("position").and_then(PosPred::parse) {
                out.position = Some(pos);
                *any = true;
            }
            if let Some(sm) = map.get("smokey").and_then(Value::as_bool) {
                out.smokey = Some(sm);
                *any = true;
            }
            if let Some(blk) = map.get("block") {
                let (names, props, _) = extract_location_block_full(blk);
                let ids = names_to_block_ids(&names);
                if !ids.is_empty() {
                    out.block = Some(ids);
                    out.block_props = props;
                    *any = true;
                }
            }
            if let Some(fl) = map.get("fluid") {
                let names = fl
                    .get("fluids")
                    .or_else(|| fl.get("fluid"))
                    .map(|x| expand_names(x, "minecraft:fluid"))
                    .unwrap_or_default();
                let ids = names_to_block_ids(&names);
                if !ids.is_empty() {
                    out.fluid = Some(ids);
                    *any = true;
                }
            }
            if let Some(step) = map.get("minecraft:stepping_on").or_else(|| map.get("stepping_on")) {
                let (names, _, _) = extract_location_block_full(step);
                let ids = names_to_block_ids(&names);
                if !ids.is_empty() {
                    out.stepping_on = Some(ids);
                    *any = true;
                }
            }
            if let Some(veh) = map.get("vehicle") {
                if let Some(ids) = extract_entity_matcher(veh) {
                    out.vehicle = Some(ids);
                    *any = true;
                }
            }
            if let Some(eq) = map.get("minecraft:equipment").or_else(|| map.get("equipment")).and_then(Value::as_object) {
                for (slot_idx, key) in ["head", "chest", "legs", "feet", "mainhand", "offhand"].iter().enumerate() {
                    if let Some(iv) = eq.get(*key) {
                        out.equipment[slot_idx] = Some(parse_item_cond(iv));
                        *any = true;
                    }
                }
            }
            if let Some(effs) = map.get("effects").and_then(Value::as_object) {
                for (ek, ev) in effs {
                    if let Some((id, _)) = effect_name_to_id_bit(ek) {
                        let amplifier = ev.get("amplifier").map(MinMaxI32::parse).unwrap_or_default();
                        let duration = ev.get("duration").map(MinMaxI32::parse).unwrap_or_default();
                        out.effects.push(EffectReq { effect_id: id, amplifier, duration });
                        *any = true;
                    }
                }
            }
        }
        _ => {}
    }
}

fn expand_item_ids(v: &Value) -> Vec<u32> {
    let data = rine_data::get();
    let reg = data.registries.reg("minecraft:item");
    let mut out = Vec::new();
    let mut add_one = |s: &str| {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(reg_tags) = data.registries.tags.get("minecraft:item") {
                let key = norm_ns(tag);
                if let Some(entries) = reg_tags.get(&key).or_else(|| reg_tags.get(tag)) {
                    for e in entries {
                        if let Some(id) = reg.id_with_default_ns(e) {
                            out.push(id);
                        }
                    }
                }
            }
        } else if let Some(id) = reg.id_with_default_ns(s) {
            out.push(id);
        }
    };
    match v {
        Value::String(s) => add_one(s),
        Value::Array(arr) => {
            for e in arr {
                if let Some(s) = e.as_str() {
                    add_one(s);
                }
            }
        }
        _ => {}
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn expand_names(v: &Value, registry_name: &str) -> Vec<String> {
    let data = rine_data::get();
    let mut out = Vec::new();
    let mut add_one = |s: &str| {
        if let Some(tag) = s.strip_prefix('#') {
            if let Some(reg_tags) = data.registries.tags.get(registry_name) {
                let key = norm_ns(tag);
                if let Some(entries) = reg_tags.get(&key).or_else(|| reg_tags.get(tag)) {
                    for e in entries {
                        out.push(norm_ns(e));
                    }
                }
            }
        } else {
            out.push(norm_ns(s));
        }
    };
    match v {
        Value::String(s) => add_one(s),
        Value::Array(arr) => {
            for e in arr {
                if let Some(s) = e.as_str() {
                    add_one(s);
                }
            }
        }
        _ => {}
    }
    out.sort();
    out.dedup();
    out
}

fn dim_str_to_id(s: &str) -> Option<u8> {
    match s.strip_prefix("minecraft:").unwrap_or(s) {
        "overworld" => Some(0),
        "the_nether" => Some(1),
        "the_end" => Some(2),
        _ => None,
    }
}

fn names_to_entity_ids(names: &[String]) -> IdSet16 {
    let ents = &rine_data::get().entities;
    IdSet16::from_vec(names.iter().filter_map(|n| ents.id(n).map(|id| id as u16)).collect())
}

fn names_to_block_ids(names: &[String]) -> IdSet16 {
    let blocks = &rine_data::get().blocks;
    IdSet16::from_vec(names.iter().filter_map(|n| blocks.block(n).map(|bi| bi.id as u16)).collect())
}

fn names_to_block_states(names: &[String], state_props: &[(String, String)]) -> IdSet16 {
    let blocks = &rine_data::get().blocks;
    let mut ids = Vec::new();
    for n in names {
        if let Some(bi) = blocks.block(n) {
            for s in bi.min_state..(bi.min_state + bi.state_count) {
                let st = s as u16;
                if state_props.iter().all(|(k, v)| blocks.get_prop(st, k) == Some(v.as_str())) {
                    ids.push(st);
                }
            }
        }
    }
    IdSet16::from_vec(ids)
}

fn names_to_biome_ids(names: &[String]) -> IdSet16 {
    let Some(reg) = rine_data::get().registries.find("minecraft:worldgen/biome") else {
        return IdSet16::from_vec(Vec::new());
    };
    IdSet16::from_vec(names.iter().filter_map(|n| reg.id_with_default_ns(n).map(|id| id as u16)).collect())
}

fn effect_name_to_id_bit(name: &str) -> Option<(u16, u64)> {
    let reg = rine_data::get().registries.find("minecraft:mob_effect")?;
    let id = reg.id_with_default_ns(name)?;
    let bit = if id < 64 { 1u64 << id } else { 0 };
    Some((id as u16, bit))
}

fn parse_item_cond(obj: &Value) -> ItemCond {
    let items = obj.get("items").map(expand_item_ids).unwrap_or_default();
    let (min_count, max_count) = match obj.get("count") {
        Some(Value::Number(n)) => {
            let v = n.as_i64().unwrap_or(1) as i32;
            (v, Some(v))
        }
        Some(Value::Object(m)) => (
            m.get("min").and_then(Value::as_i64).unwrap_or(1) as i32,
            m.get("max").and_then(Value::as_i64).map(|x| x as i32),
        ),
        _ => (1, None),
    };
    let sub_preds = parse_item_sub_preds(obj);
    ItemCond { items, min_count, max_count, sub_preds }
}

fn extract_entity_matcher(v: &Value) -> Option<IdSet16> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_entity_matcher),
        Value::Object(map) => {
            if let Some(pred) = map.get("predicate") {
                if let Some(et) = pred.get("minecraft:entity_type").or_else(|| pred.get("type")) {
                    let ids = names_to_entity_ids(&expand_names(et, "minecraft:entity_type"));
                    if !ids.is_empty() {
                        return Some(ids);
                    }
                }
            }
            if let Some(et) = map.get("minecraft:entity_type").or_else(|| map.get("type")) {
                if et.as_str() != Some("minecraft:entity_properties") {
                    let ids = names_to_entity_ids(&expand_names(et, "minecraft:entity_type"));
                    if !ids.is_empty() {
                        return Some(ids);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_entity_distance(v: &Value) -> Option<DistancePred> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_entity_distance),
        Value::Object(map) => {
            if let Some(d) = map.get("distance").or_else(|| map.get("minecraft:distance")) {
                if let Some(dp) = DistancePred::parse(d) {
                    return Some(dp);
                }
            }
            if let Some(pred) = map.get("predicate") {
                return extract_entity_distance(pred);
            }
            None
        }
        _ => None,
    }
}

fn extract_variant_component(v: &Value, key: &str, reg_name: &str) -> Option<i32> {
    match v {
        Value::Array(arr) => arr.iter().find_map(|e| extract_variant_component(e, key, reg_name)),
        Value::Object(map) => {
            if let Some(pred) = map.get("predicate") {
                return extract_variant_component(pred, key, reg_name);
            }
            if let Some(comps) = map.get("minecraft:components").and_then(Value::as_object) {
                if let Some(val) = comps.get(key).and_then(Value::as_str) {
                    let full = norm_ns(val);
                    let synced = rine_data::get().registries.synced(reg_name);
                    return synced.entries.iter().position(|e| *e == full).map(|i| i as i32);
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_player_min_y(v: &Value) -> Option<f64> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_player_min_y),
        Value::Object(map) => {
            if let Some(pred) = map.get("predicate") {
                return extract_player_min_y(pred);
            }
            if let Some(loc) = map.get("minecraft:location").or_else(|| map.get("location")) {
                return extract_player_min_y(loc);
            }
            if let Some(pos) = map.get("position").and_then(Value::as_object) {
                if let Some(y) = pos.get("y") {
                    if let Some(n) = y.as_f64() {
                        return Some(n);
                    }
                    if let Some(min) = y.get("min").and_then(Value::as_f64) {
                        return Some(min);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn extract_location_block_full(v: &Value) -> (Vec<String>, Vec<(String, String)>, [i32; 3]) {
    match v {
        Value::Array(arr) => {
            for e in arr {
                let r = extract_location_block_full(e);
                if !r.0.is_empty() {
                    return r;
                }
            }
            (Vec::new(), Vec::new(), [0; 3])
        }
        Value::Object(map) => {
            let offset = [
                map.get("offsetX").and_then(Value::as_i64).unwrap_or(0) as i32,
                map.get("offsetY").and_then(Value::as_i64).unwrap_or(0) as i32,
                map.get("offsetZ").and_then(Value::as_i64).unwrap_or(0) as i32,
            ];
            if let Some(terms) = map.get("terms").and_then(Value::as_array) {
                for t in terms {
                    let r = extract_location_block_full(t);
                    if !r.0.is_empty() {
                        return r;
                    }
                }
                return (Vec::new(), Vec::new(), offset);
            }
            let props = map.get("state").map(parse_state_props).unwrap_or_default();
            if let Some(b) = map.get("blocks") {
                let vals = expand_names(b, "minecraft:block");
                if !vals.is_empty() {
                    return (vals, props, offset);
                }
            }
            if let Some(blk) = map.get("block") {
                if let Some(s) = blk.as_str() {
                    return (vec![norm_ns(s)], props, offset);
                }
                if let Some(bm) = blk.as_object() {
                    let bprops = bm.get("state").map(parse_state_props).unwrap_or(props);
                    if let Some(b) = bm.get("blocks") {
                        let vals = expand_names(b, "minecraft:block");
                        if !vals.is_empty() {
                            return (vals, bprops, offset);
                        }
                    }
                }
            }
            if let Some(pred) = map.get("predicate") {
                let (names, pprops, _) = extract_location_block_full(pred);
                if !names.is_empty() {
                    return (names, pprops, offset);
                }
            }
            (Vec::new(), Vec::new(), offset)
        }
        _ => (Vec::new(), Vec::new(), [0; 3]),
    }
}

fn extract_location_states(v: &Value) -> Option<IdSet16> {
    let (names, props, _) = extract_location_block_full(v);
    let ids = names_to_block_states(&names, &props);
    (!ids.is_empty()).then_some(ids)
}

fn extract_location_item(v: &Value) -> Option<ItemCond> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_location_item),
        Value::Object(map) => {
            if let Some(terms) = map.get("terms").and_then(Value::as_array) {
                return terms.iter().find_map(extract_location_item);
            }
            let kind = map.get("type").or_else(|| map.get("condition")).and_then(Value::as_str);
            if kind == Some("minecraft:match_tool") {
                let pred = map.get("predicate")?;
                let ic = parse_item_cond(pred);
                return (!ic.items.is_empty() || ic.has_sub_preds()).then_some(ic);
            }
            None
        }
        _ => None,
    }
}

fn extract_location_smokey(v: &Value) -> Option<bool> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_location_smokey),
        Value::Object(map) => {
            if let Some(s) = map.get("smokey").and_then(Value::as_bool) {
                return Some(s);
            }
            if let Some(pred) = map.get("predicate") {
                if let Some(s) = extract_location_smokey(pred) {
                    return Some(s);
                }
            }
            if let Some(terms) = map.get("terms").and_then(Value::as_array) {
                return terms.iter().find_map(extract_location_smokey);
            }
            None
        }
        _ => None,
    }
}

fn extract_location_biomes(v: &Value) -> Option<IdSet16> {
    match v {
        Value::Array(arr) => arr.iter().find_map(extract_location_biomes),
        Value::Object(map) => {
            if let Some(b) = map.get("biomes") {
                let ids = names_to_biome_ids(&expand_names(b, "minecraft:worldgen/biome"));
                if !ids.is_empty() {
                    return Some(ids);
                }
            }
            if let Some(pred) = map.get("predicate") {
                if let Some(ids) = extract_location_biomes(pred) {
                    return Some(ids);
                }
            }
            if let Some(terms) = map.get("terms").and_then(Value::as_array) {
                return terms.iter().find_map(extract_location_biomes);
            }
            None
        }
        _ => None,
    }
}

fn parse_damage_tag(dmg_type: &Value, tag_id: &str) -> Option<bool> {
    let tags = dmg_type.get("tags").and_then(Value::as_array)?;
    for t in tags {
        let id = t.get("id").and_then(Value::as_str).unwrap_or("");
        if id == tag_id || id.strip_prefix('#') == tag_id.strip_prefix('#') {
            return t.get("expected").and_then(Value::as_bool);
        }
    }
    None
}
