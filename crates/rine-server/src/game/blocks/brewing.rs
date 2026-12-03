//! Vanilla 26.3 `BrewingStandBlock`, `BrewingStandBlockEntity`, `BrewingStandMenu`,
//! `BrewingRecipe`, `PotionIngredient`, and `BrewingFuel` mechanics.
//!
//! All 279 vanilla 26.3 brewing recipes are compiled once into a flat O(1) LUT
//! (`[[u8; 21]; 46]` + `[bool; 46]`), and block state transitions (`has_bottle_0..2`)
//! use an 8-entry state-ID LUT so server ticking incurs zero allocations and zero
//! string comparisons.

use crate::components;
use crate::components::potion::{self, POTIONS};
use crate::game::blockent;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// Total inventory slots in a `BrewingStandBlockEntity` (0..3 bottles, 3 ingredient, 4 fuel).
pub const SLOTS: usize = 5;
pub const INGREDIENT_SLOT: usize = 3;
pub const FUEL_SLOT: usize = 4;
/// `LevelEvent.SOUND_BREWING_STAND_BREW`.
pub const EV_BREW_SOUND: i32 = 1035;
/// `BrewingStandBlockEntity.BREWING_TIME_SECONDS * 20`.
pub const DEFAULT_BREW_TIME_TICKS: i32 = 400;
/// `ContextIntProviders.BREWING_DEFAULT_USES`.
pub const DEFAULT_FUEL_USES: i32 = 20;
/// `ContextFloatProviders.BREWING_DEFAULT_SPEED_MULTIPLIER`.
pub const DEFAULT_SPEED_MULTIPLIER: f32 = 1.0;

/// `BrewingStandBlockEntity.SLOTS_FOR_UP` / `SLOTS_FOR_DOWN` / `SLOTS_FOR_SIDES`.
pub const SLOTS_FOR_UP: &[usize] = &[3];
pub const SLOTS_FOR_DOWN: &[usize] = &[0, 1, 2, 3];
pub const SLOTS_FOR_SIDES: &[usize] = &[0, 1, 2, 4];

const NUM_REAGENTS: usize = 21;
const NUM_POTIONS: usize = POTIONS.len();
const NO_POTION: u8 = u8::MAX;

/// Canonical 21 vanilla 26.3 brewing reagent items (`RecipePropertySet.BREWING_REAGENTS`).
const REAGENT_NAMES: [&str; NUM_REAGENTS] = crate::stonecutter::BREWING_REAGENT_NAMES;

/// All 63 vanilla 26.3 `(input_potion, reagent, output_potion)` mixes, each applied
/// identically to `potion`, `splash_potion`, and `lingering_potion` (189 recipes).
const POTION_MIXES: [(&str, &str, &str); 63] = [
    ("awkward", "blaze_powder", "strength"),
    ("awkward", "breeze_rod", "wind_charged"),
    ("awkward", "cobweb", "weaving"),
    ("awkward", "ghast_tear", "regeneration"),
    ("awkward", "glistering_melon_slice", "healing"),
    ("awkward", "golden_carrot", "night_vision"),
    ("awkward", "magma_cream", "fire_resistance"),
    ("awkward", "phantom_membrane", "slow_falling"),
    ("awkward", "pufferfish", "water_breathing"),
    ("awkward", "rabbit_foot", "leaping"),
    ("awkward", "slime_block", "oozing"),
    ("awkward", "spider_eye", "poison"),
    ("awkward", "stone", "infested"),
    ("awkward", "sugar", "swiftness"),
    ("awkward", "turtle_helmet", "turtle_master"),
    ("fire_resistance", "redstone", "long_fire_resistance"),
    ("harming", "glowstone_dust", "strong_harming"),
    ("healing", "fermented_spider_eye", "harming"),
    ("healing", "glowstone_dust", "strong_healing"),
    ("invisibility", "redstone", "long_invisibility"),
    ("leaping", "fermented_spider_eye", "slowness"),
    ("leaping", "glowstone_dust", "strong_leaping"),
    ("leaping", "redstone", "long_leaping"),
    ("long_leaping", "fermented_spider_eye", "long_slowness"),
    ("long_night_vision", "fermented_spider_eye", "long_invisibility"),
    ("long_poison", "fermented_spider_eye", "harming"),
    ("long_swiftness", "fermented_spider_eye", "long_slowness"),
    ("night_vision", "fermented_spider_eye", "invisibility"),
    ("night_vision", "redstone", "long_night_vision"),
    ("poison", "fermented_spider_eye", "harming"),
    ("poison", "glowstone_dust", "strong_poison"),
    ("poison", "redstone", "long_poison"),
    ("regeneration", "glowstone_dust", "strong_regeneration"),
    ("regeneration", "redstone", "long_regeneration"),
    ("slow_falling", "redstone", "long_slow_falling"),
    ("slowness", "glowstone_dust", "strong_slowness"),
    ("slowness", "redstone", "long_slowness"),
    ("strength", "glowstone_dust", "strong_strength"),
    ("strength", "redstone", "long_strength"),
    ("strong_healing", "fermented_spider_eye", "strong_harming"),
    ("strong_poison", "fermented_spider_eye", "strong_harming"),
    ("swiftness", "fermented_spider_eye", "slowness"),
    ("swiftness", "glowstone_dust", "strong_swiftness"),
    ("swiftness", "redstone", "long_swiftness"),
    ("turtle_master", "glowstone_dust", "strong_turtle_master"),
    ("turtle_master", "redstone", "long_turtle_master"),
    ("water", "blaze_powder", "mundane"),
    ("water", "breeze_rod", "mundane"),
    ("water", "cobweb", "mundane"),
    ("water", "fermented_spider_eye", "weakness"),
    ("water", "ghast_tear", "mundane"),
    ("water", "glistering_melon_slice", "mundane"),
    ("water", "glowstone_dust", "thick"),
    ("water", "magma_cream", "mundane"),
    ("water", "nether_wart", "awkward"),
    ("water", "rabbit_foot", "mundane"),
    ("water", "redstone", "mundane"),
    ("water", "slime_block", "mundane"),
    ("water", "spider_eye", "mundane"),
    ("water", "stone", "mundane"),
    ("water", "sugar", "mundane"),
    ("water_breathing", "redstone", "long_water_breathing"),
    ("weakness", "redstone", "long_weakness"),
];

struct BrewingLut {
    is_stand_state: Vec<bool>,
    bottle_states: [u16; 8],
    potion_id: u32,
    splash_potion_id: u32,
    lingering_potion_id: u32,
    glass_bottle_id: u32,
    blaze_powder_id: u32,
    gunpowder_id: u32,
    dragon_breath_id: u32,
    bucket_id: u32,
    water_bucket_id: u32,
    lava_bucket_id: u32,
    milk_bucket_id: u32,
    honey_bottle_id: u32,
    is_reagent: Vec<bool>,
    reagent_idx: Vec<u8>,
    is_potion_input: Vec<bool>,
    potion_mix: [[u8; NUM_REAGENTS]; NUM_POTIONS],
    container_mixable: [bool; NUM_POTIONS],
}

static LUT: OnceLock<BrewingLut> = OnceLock::new();

fn lut() -> &'static BrewingLut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let item_id = |short: &str| crate::game::items::id(short).unwrap_or(u32::MAX);

        let mut is_stand_state = vec![false; b.states.len()];
        let mut bottle_states = [0u16; 8];
        if let Some(bi) = b.block("minecraft:brewing_stand") {
            let def = bi.default_state as u16;
            let stand_id = bi.id as u16;
            bottle_states.fill(def);
            for s in 0..b.states.len() {
                let st = s as u16;
                if b.state(st).block != stand_id {
                    continue;
                }
                is_stand_state[s] = true;
                let b0 = usize::from(b.get_prop(st, "has_bottle_0") == Some("true"));
                let b1 = usize::from(b.get_prop(st, "has_bottle_1") == Some("true"));
                let b2 = usize::from(b.get_prop(st, "has_bottle_2") == Some("true"));
                bottle_states[b0 | (b1 << 1) | (b2 << 2)] = st;
            }
        }

        let n_items = d.items.items.len();
        let mut is_reagent = vec![false; n_items];
        let mut reagent_idx = vec![u8::MAX; n_items];
        for (idx, name) in REAGENT_NAMES.iter().enumerate() {
            let id = item_id(name);
            if (id as usize) < n_items {
                is_reagent[id as usize] = true;
                reagent_idx[id as usize] = idx as u8;
            }
        }

        let potion_id = item_id("potion");
        let splash_potion_id = item_id("splash_potion");
        let lingering_potion_id = item_id("lingering_potion");
        let glass_bottle_id = item_id("glass_bottle");

        let mut is_potion_input = vec![false; n_items];
        for id in [potion_id, splash_potion_id, lingering_potion_id, glass_bottle_id] {
            if (id as usize) < n_items {
                is_potion_input[id as usize] = true;
            }
        }

        let mut potion_mix = [[NO_POTION; NUM_REAGENTS]; NUM_POTIONS];
        let mut container_mixable = [false; NUM_POTIONS];

        // Load all vanilla 26.3 `minecraft:brewing` recipes directly from `rine_data::raw::RECIPES`.
        let mut loaded_from_json = 0usize;
        if let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(rine_data::raw::RECIPES) {
            for (_key, val) in map {
                if val.get("type").and_then(|v| v.as_str()) != Some("minecraft:brewing") {
                    continue;
                }
                let Some(in_item) = val.pointer("/input/item").and_then(|v| v.as_str()) else { continue };
                let Some(in_pot) = val.pointer("/input/potion_contents/potions").and_then(|v| v.as_str()) else { continue };
                let Some(reag_item) = val.pointer("/reagent/item").and_then(|v| v.as_str()) else { continue };
                let Some(out_item) = val.pointer("/output/id").and_then(|v| v.as_str()) else { continue };
                let Some(out_pot) = val.pointer("/output/components/minecraft:potion_contents/potion").and_then(|v| v.as_str()) else { continue };
                let in_short = in_pot.strip_prefix("minecraft:").unwrap_or(in_pot);
                let out_short = out_pot.strip_prefix("minecraft:").unwrap_or(out_pot);
                let reag_short = reag_item.strip_prefix("minecraft:").unwrap_or(reag_item);
                let (Some(in_id), Some(out_id)) = (potion::potion_id_from_str(in_short), potion::potion_id_from_str(out_short)) else {
                    continue;
                };
                loaded_from_json += 1;
                if in_item != out_item {
                    container_mixable[in_id as usize] = true;
                } else if let Some(r_idx) = REAGENT_NAMES.iter().position(|&n| n == reag_short) {
                    potion_mix[in_id as usize][r_idx] = out_id as u8;
                }
            }
        }
        if loaded_from_json == 0 {
            for (in_p, reag, out_p) in POTION_MIXES {
                if let (Some(in_id), Some(out_id), Some(r_idx)) = (
                    potion::potion_id_from_str(in_p),
                    potion::potion_id_from_str(out_p),
                    REAGENT_NAMES.iter().position(|&n| n == reag),
                ) {
                    potion_mix[in_id as usize][r_idx] = out_id as u8;
                }
            }
            container_mixable.fill(true);
            if let Some(luck_id) = potion::potion_id_from_str("luck") {
                container_mixable[luck_id as usize] = false;
            }
        }

        BrewingLut {
            is_stand_state,
            bottle_states,
            potion_id,
            splash_potion_id,
            lingering_potion_id,
            glass_bottle_id,
            blaze_powder_id: item_id("blaze_powder"),
            gunpowder_id: item_id("gunpowder"),
            dragon_breath_id: item_id("dragon_breath"),
            bucket_id: item_id("bucket"),
            water_bucket_id: item_id("water_bucket"),
            lava_bucket_id: item_id("lava_bucket"),
            milk_bucket_id: item_id("milk_bucket"),
            honey_bottle_id: item_id("honey_bottle"),
            is_reagent,
            reagent_idx,
            is_potion_input,
            potion_mix,
            container_mixable,
        }
    })
}

/// True when `state` is any state of `minecraft:brewing_stand`.
#[inline]
pub fn is_brewing_stand_state(state: u16) -> bool {
    lut().is_stand_state.get(state as usize).copied().unwrap_or(false)
}

/// Exact `minecraft:brewing_stand` block state for the 3-bit `has_bottle_0..2` mask.
#[inline]
pub fn state_for_bottle_mask(mask: u8) -> u16 {
    lut().bottle_states[(mask & 7) as usize]
}

/// `PotionIngredient.isPotionInput`: `potion`, `splash_potion`, `lingering_potion`, `glass_bottle`.
#[inline]
pub fn is_potion_input(item: u32) -> bool {
    lut().is_potion_input.get(item as usize).copied().unwrap_or(false)
}

/// `RecipePropertySet.BREWING_REAGENTS`: true for the 21 vanilla brewing reagent items.
#[inline]
pub fn is_reagent(item: u32) -> bool {
    lut().is_reagent.get(item as usize).copied().unwrap_or(false)
}

/// True when `item` is `minecraft:glass_bottle` (`canTakeItemThroughFace` slot 3 check).
#[inline]
pub fn is_glass_bottle(item: u32) -> bool {
    item == lut().glass_bottle_id
}

/// True when `item` has default `DataComponents.BREWING_FUEL` (`minecraft:blaze_powder`).
#[inline]
pub fn is_fuel_item(item: u32) -> bool {
    item == lut().blaze_powder_id
}

fn resolve_int_provider(tag: &Tag, depth: u8) -> Option<i32> {
    if depth >= 16 {
        return None;
    }
    if let Some(v) = tag.as_int() {
        return Some(v);
    }
    match tag {
        Tag::Float(f) => Some(f.floor() as i32),
        Tag::Double(d) => Some(d.floor() as i32),
        Tag::String(s) => {
            let short = s.strip_prefix("minecraft:").unwrap_or(s.as_str());
            match short {
                "brewing/uses_default" => Some(DEFAULT_FUEL_USES),
                "cooking/normal_burn_time_reduction_factor" => Some(1),
                "cooking/fast_burn_time_reduction_factor" => Some(2),
                "cooking/time_bamboo" | "cooking/time_wool_slabs" => Some(50),
                "cooking/time_wool_carpets" => Some(67),
                "cooking/time_dry_plants"
                | "cooking/time_wood_items_extra_small"
                | "cooking/time_wool" => Some(100),
                "cooking/time_wood_slabs" => Some(150),
                "cooking/time_wood_items_large" => Some(200),
                "cooking/time_roots" | "cooking/time_wood_blocks" | "cooking/time_wood_items_small" => Some(300),
                "cooking/time_hanging_signs" => Some(800),
                "cooking/time_boats" => Some(1200),
                "cooking/time_coal" => Some(1600),
                "cooking/time_blaze_rod" => Some(2400),
                "cooking/time_dried_kelp_block" => Some(4001),
                "cooking/time_coal_block" => Some(16000),
                "cooking/time_lava_bucket" => Some(20000),
                _ => None,
            }
        }
        Tag::Compound(_) => {
            let ty = tag.get_str("type").map(|s| s.strip_prefix("minecraft:").unwrap_or(s));
            match ty {
                Some("constant") | None => tag.get("value").and_then(|v| resolve_int_provider(v, depth + 1)),
                Some("uniform") => {
                    let lo = tag.get("min").or_else(|| tag.get("min_inclusive")).and_then(|v| resolve_int_provider(v, depth + 1))?;
                    let hi = tag.get("max").or_else(|| tag.get("max_inclusive")).and_then(|v| resolve_int_provider(v, depth + 1)).unwrap_or(lo);
                    Some(lo + (hi.saturating_sub(lo)) / 2)
                }
                Some("clamped") => {
                    let src = tag.get("source").and_then(|v| resolve_int_provider(v, depth + 1))?;
                    let lo = tag.get("min_inclusive").or_else(|| tag.get("min")).and_then(|v| resolve_int_provider(v, depth + 1)).unwrap_or(i32::MIN);
                    let hi = tag.get("max_inclusive").or_else(|| tag.get("max")).and_then(|v| resolve_int_provider(v, depth + 1)).unwrap_or(i32::MAX);
                    Some(src.clamp(lo, hi))
                }
                Some("sum") => {
                    let Tag::List(items) = tag.get("summands")? else { return None };
                    let mut sum = 0i32;
                    for it in items {
                        sum = sum.saturating_add(resolve_int_provider(it, depth + 1)?);
                    }
                    Some(sum)
                }
                Some("binomial") => {
                    let n = tag.get("n").and_then(|v| resolve_int_provider(v, depth + 1)).unwrap_or(0);
                    let p = tag.get("p").and_then(|v| resolve_float_provider(v, depth + 1)).unwrap_or(0.0);
                    Some((n as f32 * p).round() as i32)
                }
                _ => tag.get("value").and_then(|v| resolve_int_provider(v, depth + 1)),
            }
        }
        _ => None,
    }
}

fn resolve_float_provider(tag: &Tag, depth: u8) -> Option<f32> {
    if depth >= 16 {
        return None;
    }
    match tag {
        Tag::Float(f) => Some(*f),
        Tag::Double(d) => Some(*d as f32),
        Tag::Int(i) => Some(*i as f32),
        Tag::Byte(b) => Some(*b as f32),
        Tag::Short(s) => Some(*s as f32),
        Tag::Long(l) => Some(*l as f32),
        Tag::String(s) => {
            let short = s.strip_prefix("minecraft:").unwrap_or(s.as_str());
            match short {
                "brewing/speed_default" | "cooking/normal_speed_multiplier" | "cooking/speed_default" => Some(1.0),
                "cooking/fast_speed_multiplier" => Some(2.0),
                _ => None,
            }
        }
        Tag::Compound(_) => {
            let ty = tag.get_str("type").map(|s| s.strip_prefix("minecraft:").unwrap_or(s));
            match ty {
                Some("constant") | None => tag.get("value").and_then(|v| resolve_float_provider(v, depth + 1)),
                Some("uniform") => {
                    let lo = tag.get("min").or_else(|| tag.get("min_inclusive")).and_then(|v| resolve_float_provider(v, depth + 1))?;
                    let hi = tag.get("max").or_else(|| tag.get("max_inclusive")).and_then(|v| resolve_float_provider(v, depth + 1)).unwrap_or(lo);
                    Some((lo + hi) * 0.5)
                }
                Some("clamped") => {
                    let src = tag.get("source").and_then(|v| resolve_float_provider(v, depth + 1))?;
                    let lo = tag.get("min_inclusive").or_else(|| tag.get("min")).and_then(|v| resolve_float_provider(v, depth + 1)).unwrap_or(f32::NEG_INFINITY);
                    let hi = tag.get("max_inclusive").or_else(|| tag.get("max")).and_then(|v| resolve_float_provider(v, depth + 1)).unwrap_or(f32::INFINITY);
                    Some(src.clamp(lo, hi))
                }
                Some("sum") => {
                    let Tag::List(items) = tag.get("summands")? else { return None };
                    let mut sum = 0.0f32;
                    for it in items {
                        sum += resolve_float_provider(it, depth + 1)?;
                    }
                    Some(sum)
                }
                _ => tag.get("value").and_then(|v| resolve_float_provider(v, depth + 1)),
            }
        }
        _ => None,
    }
}

/// Resolves `DataComponents.BREWING_FUEL` on `stack` as `(uses, speed_multiplier)`.
/// Supports custom `minecraft:brewing_fuel` component patches (constants, `ResolvableInt`/`ResolvableFloat`
/// provider keys, and inline provider objects) as well as default `blaze_powder`.
pub fn fuel_spec(stack: &Stack) -> Option<(i32, f32)> {
    if stack.is_empty() {
        return None;
    }
    let cid = components::ids().brewing_fuel;
    if let Some(patch) = &stack.patch {
        if patch.is_removed(cid) {
            return None;
        }
        if let Some(tag) = patch.get_nbt(cid) {
            let uses = tag
                .get("uses")
                .and_then(|v| resolve_int_provider(v, 0))
                .or_else(|| blockent::int_of(tag, "uses"))
                .unwrap_or(DEFAULT_FUEL_USES);
            let speed = tag
                .get("speed_multiplier")
                .and_then(|v| resolve_float_provider(v, 0))
                .unwrap_or(DEFAULT_SPEED_MULTIPLIER);
            return Some((uses, speed));
        }
    }
    if stack.item == lut().blaze_powder_id {
        Some((DEFAULT_FUEL_USES, DEFAULT_SPEED_MULTIPLIER))
    } else {
        None
    }
}

/// `BrewingStandMenu.FuelSlot.mayPlaceItem(ItemStack)`.
#[inline]
pub fn is_fuel_stack(stack: &Stack) -> bool {
    fuel_spec(stack).is_some()
}

/// `Item.getCraftingRemainder()` for brewing reagents and fuels (`dragon_breath` -> `glass_bottle`, etc.).
#[inline]
fn crafting_remainder(item: u32) -> Option<u32> {
    let l = lut();
    if item == l.dragon_breath_id || item == l.honey_bottle_id {
        Some(l.glass_bottle_id)
    } else if item == l.water_bucket_id || item == l.lava_bucket_id || item == l.milk_bucket_id {
        Some(l.bucket_id)
    } else {
        None
    }
}

/// Extracts the canonical `minecraft:potion` ordinal from `stack`'s `minecraft:potion_contents`.
#[inline]
fn stack_potion_id(stack: &Stack) -> Option<u16> {
    let tag = stack.patch.as_ref()?.get_nbt(components::ids().potion_contents)?;
    let name = tag.get_str("potion")?;
    potion::potion_id_from_str(name)
}

/// True when `stack` has `DataComponents.POTION_CONTENTS` (`BrewingStandMenu.PotionSlot.onTake`).
#[inline]
pub fn has_potion_contents(stack: &Stack) -> bool {
    !stack.is_empty() && stack.patch.as_ref().and_then(|p| p.get_nbt(components::ids().potion_contents)).is_some()
}

/// Creates a fresh brewed potion stack (`BrewingRecipe.assemble` -> `output.create()`).
pub fn make_potion_stack(item: u32, potion_id: u16) -> Stack {
    let mut stack = Stack::new(item, 1);
    if let Some(def) = potion::potion_def(potion_id) {
        stack.set_component_nbt(
            components::ids().potion_contents,
            Tag::compound().with("potion", Tag::String(def.id.to_string())),
        );
    }
    stack
}

/// O(1) vanilla 26.3 `BrewingRecipe` lookup for `(container, reagent)`.
/// Returns `(output_item_id, output_potion_id)` when a recipe matches.
#[inline]
pub fn brew_result(container: &Stack, reagent_item: u32) -> Option<(u32, u16)> {
    if container.is_empty() {
        return None;
    }
    let l = lut();
    let item = container.item;
    if item != l.potion_id && item != l.splash_potion_id && item != l.lingering_potion_id {
        return None;
    }
    let p_id = stack_potion_id(container)? as usize;
    if p_id >= NUM_POTIONS {
        return None;
    }
    if reagent_item == l.gunpowder_id {
        return (item == l.potion_id && l.container_mixable[p_id]).then_some((l.splash_potion_id, p_id as u16));
    }
    if reagent_item == l.dragon_breath_id {
        return (item == l.splash_potion_id && l.container_mixable[p_id]).then_some((l.lingering_potion_id, p_id as u16));
    }
    let r_idx = l.reagent_idx.get(reagent_item as usize).copied().unwrap_or(u8::MAX);
    if r_idx == u8::MAX {
        return None;
    }
    let out_p = l.potion_mix[p_id][r_idx as usize];
    (out_p != NO_POTION).then_some((item, out_p as u16))
}

/// `BrewingStandBlockEntity.canPlaceItem` / `canPlaceItemThroughFace`.
#[inline]
pub fn can_place_in_slots(items: &[Stack], slot: usize, stack: &Stack) -> bool {
    match slot {
        FUEL_SLOT => is_fuel_stack(stack),
        INGREDIENT_SLOT => is_reagent(stack.item),
        0..=2 => is_potion_input(stack.item) && items.get(slot).is_some_and(Stack::is_empty),
        _ => false,
    }
}

/// `BrewingStandBlockEntity.canTakeItemThroughFace`.
#[inline]
pub fn can_take_from_slot(slot: usize, item: u32) -> bool {
    slot != INGREDIENT_SLOT || is_glass_bottle(item)
}

/// Output of one `BrewingStand::server_tick` call (stack-allocated, zero heap allocations).
pub struct TickOut {
    pub new_state: Option<u16>,
    pub brewed: bool,
    pub drops: [Stack; 2],
    pub drops_len: u8,
    pub changed: bool,
}

impl TickOut {
    #[inline]
    fn push_drop(&mut self, stack: Stack) {
        if (self.drops_len as usize) < self.drops.len() {
            self.drops[self.drops_len as usize] = stack;
            self.drops_len += 1;
        }
    }
}

/// Diff of changed slots and `ContainerData` values for open viewers.
pub struct ViewerDiff {
    pub items: [(usize, Stack); SLOTS],
    pub items_len: u8,
    pub data: [(i32, i32); 4],
    pub data_len: u8,
}

/// Live `BrewingStandBlockEntity` state (`BrewingStandBlockEntity.java`).
#[derive(Clone, Debug)]
pub struct BrewingStand {
    slots: [Stack; SLOTS],
    brew_time: i32,
    total_brew_time: i32,
    fuel: i32,
    total_fuel: i32,
    speed_multiplier: f32,
    ingredient: u32,
    /// Cached 3-bit bottle mask (`u8::MAX` = uninitialized, mirrors `lastPotionCount == null`).
    last_bottle_mask: u8,
    sent_items: [Stack; SLOTS],
    sent_data: [i32; 4],
}

impl Default for BrewingStand {
    fn default() -> Self {
        Self::new()
    }
}

impl BrewingStand {
    pub fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| Stack::EMPTY),
            brew_time: 0,
            total_brew_time: 0,
            fuel: 0,
            total_fuel: 0,
            speed_multiplier: DEFAULT_SPEED_MULTIPLIER,
            ingredient: 0,
            last_bottle_mask: u8::MAX,
            sent_items: std::array::from_fn(|_| Stack::EMPTY),
            sent_data: [0; 4],
        }
    }

    /// `BrewingStandBlockEntity.loadAdditional`.
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let mut bs = Self::new();
        let Some(t) = nbt else { return bs };
        if let Some(items) = t.get("Items") {
            let v = blockent::items_from_tag(items, SLOTS);
            bs.slots.clone_from_slice(&v);
        }
        bs.brew_time = blockent::int_of(t, "BrewTime").unwrap_or(0);
        bs.total_brew_time = blockent::int_of(t, "total_brew_time").unwrap_or(DEFAULT_BREW_TIME_TICKS);
        if bs.brew_time > 0 && !bs.slots[INGREDIENT_SLOT].is_empty() {
            bs.ingredient = bs.slots[INGREDIENT_SLOT].item;
        }
        bs.fuel = blockent::int_of(t, "Fuel").unwrap_or(0);
        bs.total_fuel = blockent::int_of(t, "total_fuel").unwrap_or(DEFAULT_FUEL_USES);
        bs.speed_multiplier = match t.get("speed_multiplier") {
            Some(Tag::Float(f)) => *f,
            Some(Tag::Double(d)) => *d as f32,
            _ => DEFAULT_SPEED_MULTIPLIER,
        };
        bs.sent_items = bs.slots.clone();
        bs.sent_data = bs.data_values();
        bs
    }

    /// `BrewingStandBlockEntity.saveAdditional`.
    pub fn write_nbt(&self, t: &mut Tag) {
        blockent::put(t, "BrewTime", Tag::Int(self.brew_time));
        blockent::put(t, "total_brew_time", Tag::Int(self.total_brew_time));
        blockent::put(t, "Items", blockent::items_tag(&self.slots));
        blockent::put(t, "Fuel", Tag::Int(self.fuel));
        blockent::put(t, "total_fuel", Tag::Int(self.total_fuel));
        blockent::put(t, "speed_multiplier", Tag::Float(self.speed_multiplier));
    }

    #[inline]
    pub fn is_default(&self) -> bool {
        self.brew_time == 0
            && self.fuel == 0
            && self.last_bottle_mask == 0
            && self.slots.iter().all(Stack::is_empty)
    }

    #[inline]
    pub fn copy_slots_into(&self, dst: &mut [Stack]) {
        let len = dst.len().min(SLOTS);
        dst[..len].clone_from_slice(&self.slots[..len]);
    }

    #[inline]
    pub fn to_slot_vec(&self) -> Vec<Stack> {
        self.slots.to_vec()
    }

    #[inline]
    pub fn into_drops(self) -> [Stack; SLOTS] {
        self.slots
    }

    /// `BrewingStandBlock.getAnalogOutputSignal` (`AbstractContainerMenu.getRedstoneSignalFromContainer`).
    #[inline]
    pub fn analog_signal(&self) -> u8 {
        crate::game::containers::signal_of(&self.slots)
    }

    #[inline]
    pub fn slot(&self, idx: usize) -> Option<&Stack> {
        self.slots.get(idx)
    }

    #[inline]
    pub fn set_slot(&mut self, slot: usize, stack: Stack) {
        if slot < SLOTS {
            self.slots[slot] = stack;
        }
    }

    /// Replaces all 5 slots from a menu click and updates `sent_items`.
    pub fn replace_items(&mut self, next: &[Stack]) {
        let len = next.len().min(SLOTS);
        self.slots[..len].clone_from_slice(&next[..len]);
        self.sent_items[..len].clone_from_slice(&self.slots[..len]);
    }

    /// `BrewingStandBlockEntity.dataAccess` (`DATA_BREW_TIME`, `DATA_FUEL_USES`,
    /// `DATA_TOTAL_BREW_TIME`, `DATA_TOTAL_FUEL_USES`).
    #[inline]
    pub fn data_values(&self) -> [i32; 4] {
        [self.brew_time, self.fuel, self.total_brew_time, self.total_fuel]
    }

    #[inline]
    pub fn bottle_mask(&self) -> u8 {
        u8::from(!self.slots[0].is_empty())
            | (u8::from(!self.slots[1].is_empty()) << 1)
            | (u8::from(!self.slots[2].is_empty()) << 2)
    }

    /// `BrewingStandBlockEntity.isBrewable`.
    pub fn is_brewable(&self) -> bool {
        let ing = &self.slots[INGREDIENT_SLOT];
        if ing.is_empty() || !is_reagent(ing.item) {
            return false;
        }
        let ing_item = ing.item;
        for dest in 0..3 {
            if brew_result(&self.slots[dest], ing_item).is_some() {
                return true;
            }
        }
        false
    }

    /// `BrewingStandBlockEntity.serverTick`.
    pub fn server_tick(&mut self) -> TickOut {
        let mut out = TickOut {
            new_state: None,
            brewed: false,
            drops: [Stack::EMPTY, Stack::EMPTY],
            drops_len: 0,
            changed: false,
        };

        // 1. Refuel when empty (`BrewingStandBlockEntity.serverTick` lines 168-199).
        if self.fuel <= 0 {
            if let Some((uses, speed)) = fuel_spec(&self.slots[FUEL_SLOT]) {
                let fuel_item = self.slots[FUEL_SLOT].item;
                self.fuel = uses;
                self.total_fuel = uses;
                self.speed_multiplier = speed;
                if self.fuel > 0 {
                    self.slots[FUEL_SLOT].count -= 1;
                    if self.slots[FUEL_SLOT].count <= 0 {
                        self.slots[FUEL_SLOT] = Stack::EMPTY;
                    }
                    if let Some(rem) = crafting_remainder(fuel_item) {
                        if self.slots[FUEL_SLOT].is_empty() {
                            self.slots[FUEL_SLOT] = Stack::new(rem, 1);
                        } else {
                            out.push_drop(Stack::new(rem, 1));
                        }
                    }
                }
                out.changed = true;
            }
        }

        // 2. Advance or start brewing (`BrewingStandBlockEntity.serverTick` lines 201-229).
        let brewable = self.is_brewable();
        let is_brewing = self.brew_time > 0;
        let ing_item = if self.slots[INGREDIENT_SLOT].is_empty() { 0 } else { self.slots[INGREDIENT_SLOT].item };
        if is_brewing {
            self.brew_time -= 1;
            let is_done = self.brew_time == 0;
            if is_done && brewable {
                self.do_brew(&mut out);
            } else if !brewable || self.slots[INGREDIENT_SLOT].is_empty() || ing_item != self.ingredient {
                self.brew_time = 0;
            }
            out.changed = true;
        } else if brewable && self.fuel > 0 {
            let speed = if self.speed_multiplier > 0.0 { self.speed_multiplier } else { DEFAULT_SPEED_MULTIPLIER };
            self.fuel -= 1;
            let ticks = (400.0_f32 / speed).ceil() as i32;
            self.brew_time = ticks;
            self.total_brew_time = ticks;
            self.ingredient = ing_item;
            out.changed = true;
        }

        // 3. Sync `has_bottle_0..2` block state (`BrewingStandBlockEntity.serverTick` lines 231-244).
        let mask = self.bottle_mask();
        if mask != self.last_bottle_mask {
            self.last_bottle_mask = mask;
            out.new_state = Some(state_for_bottle_mask(mask));
        }

        out
    }

    /// `BrewingStandBlockEntity.doBrew`.
    fn do_brew(&mut self, out: &mut TickOut) {
        let ing_item = self.slots[INGREDIENT_SLOT].item;
        for dest in 0..3 {
            if let Some((out_item, out_potion)) = brew_result(&self.slots[dest], ing_item) {
                self.slots[dest] = make_potion_stack(out_item, out_potion);
            }
        }
        self.slots[INGREDIENT_SLOT].count -= 1;
        if self.slots[INGREDIENT_SLOT].count <= 0 {
            self.slots[INGREDIENT_SLOT] = Stack::EMPTY;
        }
        if let Some(rem) = crafting_remainder(ing_item) {
            if self.slots[INGREDIENT_SLOT].is_empty() {
                self.slots[INGREDIENT_SLOT] = Stack::new(rem, 1);
            } else {
                out.push_drop(Stack::new(rem, 1));
            }
        }
        out.brewed = true;
    }

    /// Computes minimal slot/data diffs for open viewers and updates the sent snapshot.
    pub fn take_viewer_diff(&mut self) -> Option<ViewerDiff> {
        let mut items: [(usize, Stack); SLOTS] = std::array::from_fn(|_| (0, Stack::EMPTY));
        let mut items_len = 0u8;
        for i in 0..SLOTS {
            if self.slots[i] != self.sent_items[i] {
                items[items_len as usize] = (i, self.slots[i].clone());
                items_len += 1;
            }
        }
        let data = self.data_values();
        let mut data_changed = [(0i32, 0i32); 4];
        let mut data_len = 0u8;
        for i in 0..4 {
            if data[i] != self.sent_data[i] {
                data_changed[data_len as usize] = (i as i32, data[i]);
                data_len += 1;
            }
        }
        if items_len == 0 && data_len == 0 {
            return None;
        }
        self.sent_items = self.slots.clone();
        self.sent_data = data;
        Some(ViewerDiff { items, items_len, data: data_changed, data_len })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(short: &str) -> u32 {
        rine_data::init();
        crate::game::items::id(short).unwrap()
    }

    fn potion_stack(container: &str, pot: &str) -> Stack {
        let p_id = potion::potion_id_from_str(pot).unwrap();
        make_potion_stack(item(container), p_id)
    }

    #[test]
    fn recipe_table_matches_all_279_vanilla_recipes() {
        rine_data::init();
        let l = lut();
        let mut count = 0usize;
        let containers = [l.potion_id, l.splash_potion_id, l.lingering_potion_id];
        for &c in &containers {
            for p_id in 0..NUM_POTIONS {
                let st = make_potion_stack(c, p_id as u16);
                for &r_name in &REAGENT_NAMES {
                    if brew_result(&st, item(r_name)).is_some() {
                        count += 1;
                    }
                }
            }
        }
        assert_eq!(count, 279, "vanilla 26.3 defines exactly 279 brewing recipes");
        // Spot-check key chains: water -> awkward -> swiftness -> strong_swiftness -> splash -> lingering.
        let water = potion_stack("potion", "water");
        let (it, p) = brew_result(&water, item("nether_wart")).unwrap();
        assert_eq!((it, potion::potion_def(p).unwrap().id), (l.potion_id, "minecraft:awkward"));

        let awkward = make_potion_stack(it, p);
        let (it, p) = brew_result(&awkward, item("sugar")).unwrap();
        assert_eq!((it, potion::potion_def(p).unwrap().id), (l.potion_id, "minecraft:swiftness"));

        let swift = make_potion_stack(it, p);
        let (it, p) = brew_result(&swift, item("glowstone_dust")).unwrap();
        assert_eq!((it, potion::potion_def(p).unwrap().id), (l.potion_id, "minecraft:strong_swiftness"));

        let strong = make_potion_stack(it, p);
        let (it, p) = brew_result(&strong, item("gunpowder")).unwrap();
        assert_eq!((it, potion::potion_def(p).unwrap().id), (l.splash_potion_id, "minecraft:strong_swiftness"));

        let splash = make_potion_stack(it, p);
        let (it, p) = brew_result(&splash, item("dragon_breath")).unwrap();
        assert_eq!((it, potion::potion_def(p).unwrap().id), (l.lingering_potion_id, "minecraft:strong_swiftness"));

        // Luck cannot be converted to splash/lingering in vanilla 26.3.
        let luck = potion_stack("potion", "luck");
        assert!(brew_result(&luck, item("gunpowder")).is_none());
    }

    #[test]
    fn full_400_tick_brew_cycle_fuel_and_bottle_state_lut() {
        let mut bs = BrewingStand::new();
        bs.set_slot(0, potion_stack("potion", "water"));
        bs.set_slot(2, potion_stack("potion", "water"));
        bs.set_slot(INGREDIENT_SLOT, Stack::new(item("nether_wart"), 2));
        bs.set_slot(FUEL_SLOT, Stack::new(item("blaze_powder"), 1));

        // Tick 1: consumes 1 blaze powder -> fuel becomes 20, then starts brewing -> fuel=19, brew_time=400.
        let out = bs.server_tick();
        assert!(!out.brewed);
        assert_eq!(bs.data_values(), [400, 19, 400, 20]);
        assert!(bs.slot(FUEL_SLOT).unwrap().is_empty());
        assert_eq!(out.new_state, Some(state_for_bottle_mask(0b101)));

        // Verify has_bottle_0..2 properties on the returned state.
        let blocks = &rine_data::get().blocks;
        let st = out.new_state.unwrap();
        assert_eq!(blocks.get_prop(st, "has_bottle_0"), Some("true"));
        assert_eq!(blocks.get_prop(st, "has_bottle_1"), Some("false"));
        assert_eq!(blocks.get_prop(st, "has_bottle_2"), Some("true"));

        // Ticks 2..=400: 399 more ticks (brew_time 400 -> 1); tick 401 finishes (brew_time 1 -> 0).
        for _ in 0..399 {
            let o = bs.server_tick();
            assert!(!o.brewed);
        }
        assert_eq!(bs.data_values()[0], 1);
        let done = bs.server_tick();
        assert!(done.brewed);
        assert_eq!(bs.data_values()[0], 0);
        assert_eq!(bs.slot(INGREDIENT_SLOT).unwrap().count, 1);
        assert_eq!(stack_potion_id(bs.slot(0).unwrap()), potion::potion_id_from_str("awkward"));
        assert!(bs.slot(1).unwrap().is_empty());
        assert_eq!(stack_potion_id(bs.slot(2).unwrap()), potion::potion_id_from_str("awkward"));
    }

    #[test]
    fn dragon_breath_remainder_and_mid_brew_cancellation() {
        let mut bs = BrewingStand::new();
        bs.set_slot(0, potion_stack("splash_potion", "swiftness"));
        bs.set_slot(INGREDIENT_SLOT, Stack::new(item("dragon_breath"), 2));
        bs.set_slot(FUEL_SLOT, Stack::new(item("blaze_powder"), 1));

        // Start brewing.
        bs.server_tick();
        assert_eq!(bs.data_values()[0], 400);

        // Removing ingredient mid-brew resets brewTime to 0 on next tick without refunding fuel.
        bs.set_slot(INGREDIENT_SLOT, Stack::EMPTY);
        bs.server_tick();
        assert_eq!(bs.data_values()[0], 0);
        assert_eq!(bs.data_values()[1], 19);

        // Re-insert 2 dragon_breath and complete brew -> drops 1 glass_bottle while keeping 1 dragon_breath.
        bs.set_slot(INGREDIENT_SLOT, Stack::new(item("dragon_breath"), 2));
        bs.server_tick();
        assert_eq!(bs.data_values()[1], 18);
        let mut done = None;
        for _ in 0..400 {
            let o = bs.server_tick();
            if o.brewed {
                done = Some(o);
            }
        }
        let done = done.expect("brew finished");
        assert_eq!(bs.slot(0).unwrap().item, item("lingering_potion"));
        assert_eq!(bs.slot(INGREDIENT_SLOT).unwrap().item, item("dragon_breath"));
        assert_eq!(bs.slot(INGREDIENT_SLOT).unwrap().count, 1);
        assert_eq!(done.drops_len, 1);
        assert_eq!(done.drops[0].item, item("glass_bottle"));

        // With 1 dragon_breath left, finishing replaces slot 3 with glass_bottle (no drop).
        bs.set_slot(0, potion_stack("splash_potion", "water"));
        bs.server_tick();
        let mut done2 = None;
        for _ in 0..400 {
            let o = bs.server_tick();
            if o.brewed {
                done2 = Some(o);
            }
        }
        let done2 = done2.expect("second brew finished");
        assert_eq!(done2.drops_len, 0);
        assert_eq!(bs.slot(INGREDIENT_SLOT).unwrap().item, item("glass_bottle"));
        assert_eq!(bs.slot(INGREDIENT_SLOT).unwrap().count, 1);
        assert!(can_take_from_slot(INGREDIENT_SLOT, item("glass_bottle")));
        assert!(!can_take_from_slot(INGREDIENT_SLOT, item("dragon_breath")));
    }

    #[test]
    fn custom_brewing_fuel_speed_multiplier_and_nbt_roundtrip() {
        let mut fuel = Stack::new(item("coal"), 1);
        fuel.set_component_nbt(
            components::ids().brewing_fuel,
            Tag::compound()
                .with("uses", Tag::Int(5))
                .with("speed_multiplier", Tag::Float(2.0)),
        );
        let mut bs = BrewingStand::new();
        bs.set_slot(0, potion_stack("potion", "water"));
        bs.set_slot(INGREDIENT_SLOT, Stack::new(item("nether_wart"), 1));
        bs.set_slot(FUEL_SLOT, fuel);
        bs.server_tick();
        assert_eq!(bs.data_values(), [200, 4, 200, 5]);

        let mut tag = Tag::compound();
        bs.write_nbt(&mut tag);
        let restored = BrewingStand::from_nbt(Some(&tag));
        assert_eq!(restored.data_values(), [200, 4, 200, 5]);
        assert_eq!(restored.slot(INGREDIENT_SLOT).unwrap().item, item("nether_wart"));
    }

    #[test]
    fn brewing_fuel_resolves_provider_keys_and_objects() {
        let mut fuel_keys = Stack::new(item("coal"), 1);
        fuel_keys.set_component_nbt(
            components::ids().brewing_fuel,
            Tag::compound()
                .with("uses", Tag::String("minecraft:brewing/uses_default".into()))
                .with("speed_multiplier", Tag::String("minecraft:cooking/fast_speed_multiplier".into())),
        );
        assert_eq!(fuel_spec(&fuel_keys), Some((20, 2.0)));

        let mut fuel_obj = Stack::new(item("coal"), 1);
        fuel_obj.set_component_nbt(
            components::ids().brewing_fuel,
            Tag::compound()
                .with(
                    "uses",
                    Tag::compound()
                        .with("type", Tag::String("minecraft:constant".into()))
                        .with("value", Tag::Int(12)),
                )
                .with(
                    "speed_multiplier",
                    Tag::compound()
                        .with("type", Tag::String("minecraft:clamped".into()))
                        .with("source", Tag::Float(5.0))
                        .with("min", Tag::Float(0.5))
                        .with("max", Tag::Float(3.0)),
                ),
        );
        assert_eq!(fuel_spec(&fuel_obj), Some((12, 3.0)));
    }
}
