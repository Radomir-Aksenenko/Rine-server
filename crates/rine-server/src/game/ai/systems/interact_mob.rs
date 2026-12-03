//! Vanilla 26.3 `Mob.mobInteract` interactions and `BreedGoal` pairing.
//!
//! Pure domain module (zero dependency on `Game`) returning an explicit
//! `MobInteractOutcome` for the caller to apply inventory/packet side effects.
//! All item/food/dye/wool/bucket lookups use flat `OnceLock` tables for O(1) speed.

use super::super::mobs::{next_int, profile};
use super::super::MobState;
use crate::game::entity::{Ent, Entities, Kind};
use crate::out;
use crate::stack::Stack;
use std::sync::OnceLock;
use uuid::Uuid;

/// Outcome of a player right-clicking a mob with an item stack.
#[derive(Default)]
pub struct MobInteractOutcome {
    pub handled: bool,
    pub consume_one: bool,
    pub wear_tool: bool,
    /// Custom tool durability wear amount (e.g. 16 for brushing an armadillo); 0 defaults to 1 when `wear_tool` is set.
    pub wear_amount: i32,
    pub give_item: Option<Stack>,
    pub drop_items: Vec<Stack>,
    pub sound: Option<&'static str>,
    pub entity_event: Option<i8>,
    pub particle: Option<(&'static str, i32)>,
    pub remove_mob: bool,
    pub convert_to_ty: Option<u16>,
    pub force_meta_sync: bool,
    pub open_merchant: bool,
    pub mount_mob: bool,
    pub leash_toggle: bool,
    pub duplicate_mob: bool,
    /// Equipment stack sheared off the mob (`CriteriaTriggers.PLAYER_SHEARED_EQUIPMENT`).
    pub sheared_equipment: Option<Stack>,
}

struct InteractLut {
    wool_by_color: [u32; 16],
    dye_color_of_item: Vec<i8>, // -1 if not a dye, else 0..15 DyeColor id
    breed_food_mask: Vec<u16>,  // bitmask of animal food categories per item id
    shears: u32,
    brush: u32,
    armadillo_scute: u32,
    bucket: u32,
    water_bucket: u32,
    milk_bucket: u32,
    bowl: u32,
    mushroom_stew: u32,
    flint_and_steel: u32,
    fire_charge: u32,
    bone: u32,
    cookie: u32,
    iron_ingot: u32,
    gold_ingot: u32,
    carved_pumpkin: u32,
    red_mushroom: u32,
    brown_mushroom: u32,
    cod_bucket: u32,
    salmon_bucket: u32,
    pufferfish_bucket: u32,
    tropical_fish_bucket: u32,
    axolotl_bucket: u32,
    tadpole_bucket: u32,
    barter_items: [u32; 14],
    cow_ty: u16,
}

const FOOD_WHEAT: u16 = 1 << 0;
const FOOD_PIG: u16 = 1 << 1;
const FOOD_SEEDS: u16 = 1 << 2;
const FOOD_RABBIT: u16 = 1 << 3;
const FOOD_HORSE: u16 = 1 << 4;
const FOOD_MEAT: u16 = 1 << 5;
const FOOD_FISH: u16 = 1 << 6;
const FOOD_BERRIES: u16 = 1 << 7;
const FOOD_FLOWER: u16 = 1 << 8;
const FOOD_SEAGRASS: u16 = 1 << 9;
const FOOD_SLIME: u16 = 1 << 10;
const FOOD_BAMBOO: u16 = 1 << 11;
const FOOD_CACTUS: u16 = 1 << 12;
const FOOD_SPIDER_EYE: u16 = 1 << 13;
const FOOD_WARPED_FUNGUS: u16 = 1 << 14;
const FOOD_CRIMSON_FUNGUS: u16 = 1 << 15;

static ILUT: OnceLock<InteractLut> = OnceLock::new();

fn ilut() -> &'static InteractLut {
    ILUT.get_or_init(build_ilut)
}

fn id_of(name: &str) -> u32 {
    rine_data::get().items.by_name(name).map_or(0, |i| i.id)
}

fn build_ilut() -> InteractLut {
    let data = rine_data::get();
    let colors = [
        "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
        "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
    ];
    let mut wool_by_color = [0u32; 16];
    for (i, c) in colors.iter().enumerate() {
        wool_by_color[i] = id_of(&format!("{c}_wool"));
    }

    let n = data.items.items.len();
    let mut dye_color_of_item = vec![-1i8; n];
    let mut breed_food_mask = vec![0u16; n];
    for (idx, info) in data.items.items.iter().enumerate() {
        let short = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
        if let Some(prefix) = short.strip_suffix("_dye") {
            if let Some(ci) = colors.iter().position(|&c| c == prefix) {
                dye_color_of_item[idx] = ci as i8;
            }
        }
        let mut m = 0u16;
        if short == "wheat" || short == "hay_block" {
            m |= FOOD_WHEAT;
        }
        if matches!(short, "carrot" | "potato" | "beetroot") {
            m |= FOOD_PIG;
        }
        if matches!(short, "wheat_seeds" | "melon_seeds" | "pumpkin_seeds" | "beetroot_seeds" | "torchflower_seeds" | "pitcher_pod") {
            m |= FOOD_SEEDS;
        }
        if matches!(short, "carrot" | "golden_carrot" | "dandelion") {
            m |= FOOD_RABBIT;
        }
        if matches!(short, "golden_apple" | "enchanted_golden_apple" | "golden_carrot") {
            m |= FOOD_HORSE;
        }
        if matches!(
            short,
            "beef" | "cooked_beef" | "porkchop" | "cooked_porkchop" | "mutton" | "cooked_mutton"
                | "chicken" | "cooked_chicken" | "rabbit" | "cooked_rabbit" | "rotten_flesh"
        ) {
            m |= FOOD_MEAT;
        }
        if matches!(short, "cod" | "salmon") {
            m |= FOOD_FISH;
        }
        if matches!(short, "sweet_berries" | "glow_berries") {
            m |= FOOD_BERRIES;
        }
        if matches!(
            short,
            "dandelion" | "poppy" | "blue_orchid" | "allium" | "azure_bluet" | "red_tulip"
                | "orange_tulip" | "white_tulip" | "pink_tulip" | "oxeye_daisy" | "cornflower"
                | "lily_of_the_valley" | "sunflower" | "lilac" | "rose_bush" | "peony" | "pink_petals"
        ) {
            m |= FOOD_FLOWER;
        }
        if short == "seagrass" {
            m |= FOOD_SEAGRASS;
        }
        if short == "slime_ball" {
            m |= FOOD_SLIME;
        }
        if short == "bamboo" {
            m |= FOOD_BAMBOO;
        }
        if short == "cactus" {
            m |= FOOD_CACTUS;
        }
        if short == "spider_eye" {
            m |= FOOD_SPIDER_EYE;
        }
        if short == "warped_fungus" {
            m |= FOOD_WARPED_FUNGUS;
        }
        if short == "crimson_fungus" {
            m |= FOOD_CRIMSON_FUNGUS;
        }
        breed_food_mask[idx] = m;
    }

    InteractLut {
        wool_by_color,
        dye_color_of_item,
        breed_food_mask,
        shears: id_of("shears"),
        brush: id_of("brush"),
        armadillo_scute: id_of("armadillo_scute"),
        bucket: id_of("bucket"),
        water_bucket: id_of("water_bucket"),
        milk_bucket: id_of("milk_bucket"),
        bowl: id_of("bowl"),
        mushroom_stew: id_of("mushroom_stew"),
        flint_and_steel: id_of("flint_and_steel"),
        fire_charge: id_of("fire_charge"),
        bone: id_of("bone"),
        cookie: id_of("cookie"),
        iron_ingot: id_of("iron_ingot"),
        gold_ingot: id_of("gold_ingot"),
        carved_pumpkin: id_of("carved_pumpkin"),
        red_mushroom: id_of("red_mushroom"),
        brown_mushroom: id_of("brown_mushroom"),
        cod_bucket: id_of("cod_bucket"),
        salmon_bucket: id_of("salmon_bucket"),
        pufferfish_bucket: id_of("pufferfish_bucket"),
        tropical_fish_bucket: id_of("tropical_fish_bucket"),
        axolotl_bucket: id_of("axolotl_bucket"),
        tadpole_bucket: id_of("tadpole_bucket"),
        barter_items: [
            id_of("ender_pearl"),
            id_of("obsidian"),
            id_of("crying_obsidian"),
            id_of("fire_charge"),
            id_of("leather"),
            id_of("soul_sand"),
            id_of("nether_brick"),
            id_of("spectral_arrow"),
            id_of("gravel"),
            id_of("blackstone"),
            id_of("iron_nugget"),
            id_of("quartz"),
            id_of("string"),
            id_of("glowstone_dust"),
        ],
        cow_ty: data.entities.id("cow").unwrap_or(0) as u16,
    }
}

#[inline]
fn animal_food_mask(ent_name: &str) -> u16 {
    match ent_name {
        "cow" | "mooshroom" | "sheep" | "goat" | "llama" | "trader_llama" => FOOD_WHEAT,
        "pig" => FOOD_PIG,
        "chicken" | "sniffer" => FOOD_SEEDS,
        "rabbit" => FOOD_RABBIT,
        "horse" | "donkey" => FOOD_HORSE,
        "wolf" => FOOD_MEAT,
        "cat" | "ocelot" => FOOD_FISH,
        "fox" => FOOD_BERRIES,
        "bee" => FOOD_FLOWER,
        "turtle" => FOOD_SEAGRASS,
        "frog" => FOOD_SLIME,
        "panda" => FOOD_BAMBOO,
        "camel" => FOOD_CACTUS,
        "armadillo" => FOOD_SPIDER_EYE,
        "strider" => FOOD_WARPED_FUNGUS,
        "hoglin" => FOOD_CRIMSON_FUNGUS,
        _ => 0,
    }
}

/// Evaluates vanilla 26.3 `Mob.mobInteract` on `mob` for a player holding `stack`.
pub fn interact_mob(mob: &mut MobState, ent_name: &str, player_uuid: Uuid, stack: &Stack) -> MobInteractOutcome {
    let l = ilut();
    let item = stack.item;
    let mut out = MobInteractOutcome::default();

    // 1. Shears (`Sheep`, `Mooshroom`, `SnowGolem`, `Bogged`)
    if item != 0 && item == l.shears {
        match ent_name {
            "sheep" if !mob.sheared && !mob.is_baby => {
                mob.sheared = true;
                let color = (mob.variant & 0x0F) as usize;
                let count = 1 + next_int(&mut mob.rng, 3);
                if l.wool_by_color[color] != 0 {
                    out.drop_items.push(Stack::new(l.wool_by_color[color], count));
                }
                out.sound = Some("minecraft:entity.sheep.shear");
                out.wear_tool = true;
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
            "mooshroom" if !mob.is_baby => {
                let mush = if mob.variant == 1 { l.brown_mushroom } else { l.red_mushroom };
                if mush != 0 {
                    out.drop_items.push(Stack::new(mush, 5));
                }
                out.convert_to_ty = (l.cow_ty != 0).then_some(l.cow_ty);
                out.sound = Some("minecraft:entity.mooshroom.shear");
                out.wear_tool = true;
                out.handled = true;
                return out;
            }
            "snow_golem" if mob.snow_pumpkin => {
                mob.snow_pumpkin = false;
                if l.carved_pumpkin != 0 {
                    out.drop_items.push(Stack::new(l.carved_pumpkin, 1));
                }
                out.sound = Some("minecraft:entity.snow_golem.shear");
                out.wear_tool = true;
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
            "bogged" if !mob.sheared => {
                mob.sheared = true;
                let m1 = if next_int(&mut mob.rng, 2) == 0 { l.red_mushroom } else { l.brown_mushroom };
                let m2 = if next_int(&mut mob.rng, 2) == 0 { l.red_mushroom } else { l.brown_mushroom };
                if m1 != 0 {
                    out.drop_items.push(Stack::new(m1, 1));
                }
                if m2 != 0 {
                    out.drop_items.push(Stack::new(m2, 1));
                }
                out.sound = Some("minecraft:entity.bogged.shear");
                out.wear_tool = true;
                out.handled = true;
                return out;
            }
            _ => {}
        }
    }

    // 1b. Brush (`Armadillo.mobInteract` + `Armadillo.brushOffScute`, 16 durability wear)
    if ent_name == "armadillo" && !mob.is_baby && item != 0 && item == l.brush {
        if l.armadillo_scute != 0 {
            out.drop_items.push(Stack::new(l.armadillo_scute, 1));
        }
        out.sound = Some("minecraft:entity.armadillo.brush");
        out.wear_tool = true;
        out.wear_amount = 16;
        out.handled = true;
        return out;
    }

    // 2. Milking (`Cow`, `Mooshroom`, `Goat` — adults only!) & Bowl (`Mooshroom`)
    if item != 0 && item == l.bucket && !mob.is_baby && matches!(ent_name, "cow" | "mooshroom" | "goat") {
        if l.milk_bucket != 0 {
            out.give_item = Some(Stack::new(l.milk_bucket, 1));
            out.sound = Some(if ent_name == "goat" { "minecraft:entity.goat.milk" } else { "minecraft:entity.cow.milk" });
            out.handled = true;
            return out;
        }
    }
    if item != 0 && item == l.bowl && !mob.is_baby && ent_name == "mooshroom" {
        if let Some((eff_id, dur)) = mob.mooshroom_stew.take() {
            let stew_id = crate::game::items::id("suspicious_stew").unwrap_or(0);
            if stew_id != 0 {
                let mut st = Stack::new(stew_id, 1);
                if let Some(eff_name) = rine_data::get().registries.reg("minecraft:mob_effect").name(eff_id as u32) {
                    st.set_component_nbt(
                        crate::components::ids().suspicious_stew_effects,
                        rine_protocol::nbt::Tag::List(vec![rine_protocol::nbt::Tag::compound()
                            .with("id", rine_protocol::nbt::Tag::String(eff_name.to_string()))
                            .with("duration", rine_protocol::nbt::Tag::Int(dur))]),
                    );
                }
                out.give_item = Some(st);
                out.sound = Some("minecraft:entity.mooshroom.suspicious_milk");
                out.handled = true;
                return out;
            }
        }
        if l.mushroom_stew != 0 {
            out.give_item = Some(Stack::new(l.mushroom_stew, 1));
            out.sound = Some("minecraft:entity.mooshroom.milk");
            out.handled = true;
            return out;
        }
    }
    // Brown mooshroom small-flower feeding (`MushroomCow.mobInteract`): stores stew effect for next bowl milk.
    if item != 0 && !mob.is_baby && ent_name == "mooshroom" && mob.variant == 1 && mob.mooshroom_stew.is_none() {
        if let Some(item_name) = rine_data::get().items.get(item).map(|it| it.name.as_str()) {
            let short = item_name.strip_prefix("minecraft:").unwrap_or(item_name);
            let flower_eff: Option<(&str, i32)> = match short {
                "dandelion" | "blue_orchid" => Some(("saturation", 7)),
                "poppy" | "torchflower" => Some(("night_vision", 100)),
                "allium" => Some(("fire_resistance", 80)),
                "azure_bluet" => Some(("blindness", 160)),
                "red_tulip" | "orange_tulip" | "white_tulip" | "pink_tulip" => Some(("weakness", 180)),
                "oxeye_daisy" => Some(("regeneration", 160)),
                "cornflower" => Some(("jump_boost", 120)),
                "lily_of_the_valley" => Some(("poison", 240)),
                "wither_rose" => Some(("wither", 160)),
                "open_eyeblossom" => Some(("blindness", 220)),
                "closed_eyeblossom" => Some(("nausea", 140)),
                _ => None,
            };
            if let Some((ename, dur)) = flower_eff {
                if let Some(eid) = rine_data::get().registries.reg("minecraft:mob_effect").id_with_default_ns(ename) {
                    mob.mooshroom_stew = Some((eid as u8, dur));
                    out.consume_one = true;
                    out.sound = Some("minecraft:entity.mooshroom.eat");
                    out.handled = true;
                    return out;
                }
            }
        }
    }

    // 3. Water Bucket Mob Pickup (`Bucketable`: fish, axolotl, tadpole)
    if item != 0 && item == l.water_bucket {
        let (bucket_id, snd) = match ent_name {
            "cod" => (l.cod_bucket, "minecraft:item.bucket.fill_fish"),
            "salmon" => (l.salmon_bucket, "minecraft:item.bucket.fill_fish"),
            "pufferfish" => (l.pufferfish_bucket, "minecraft:item.bucket.fill_fish"),
            "tropical_fish" => (l.tropical_fish_bucket, "minecraft:item.bucket.fill_fish"),
            "axolotl" => (l.axolotl_bucket, "minecraft:item.bucket.fill_axolotl"),
            "tadpole" => (l.tadpole_bucket, "minecraft:item.bucket.fill_tadpole"),
            _ => (0, ""),
        };
        if bucket_id != 0 {
            let mut bstack = Stack::new(bucket_id, 1);
            bstack.populate_mob_bucket(&crate::components::variants::BucketMobSnapshot {
                entity_name: ent_name,
                variant: mob.variant,
                baby_age: mob.baby_age,
                health: mob.health,
                no_ai: mob.no_ai,
                silent: false,
                no_gravity: false,
                glowing: false,
                invulnerable: false,
                custom_name: None,
            });
            out.give_item = Some(bstack);
            out.sound = Some(snd);
            out.remove_mob = true;
            out.handled = true;
            return out;
        }
    }

    // 4. Creeper ignition (`Flint and Steel` / `Fire Charge`)
    if ent_name == "creeper" && !mob.ignited && item != 0 && (item == l.flint_and_steel || item == l.fire_charge) {
        mob.ignited = true;
        out.sound = Some("minecraft:item.flintandsteel.use");
        if item == l.flint_and_steel {
            out.wear_tool = true;
        } else {
            out.consume_one = true;
        }
        out.handled = true;
        return out;
    }

    // 5. Iron Golem repair (`Iron Ingot`, +25 HP)
    if ent_name == "iron_golem" && item != 0 && item == l.iron_ingot && mob.health < mob.max_health {
        mob.health = (mob.health + 25.0).min(mob.max_health);
        out.sound = Some("minecraft:entity.iron_golem.repair");
        out.consume_one = true;
        out.force_meta_sync = true;
        out.handled = true;
        return out;
    }

    // 6. Piglin bartering (`Gold Ingot` on adult Piglin -> starts Vanilla 120t admire cycle via `PiglinBehavior`)
    if ent_name == "piglin" && !mob.is_baby && item != 0 && item == l.gold_ingot {
        if mob.behavior.piglin_start_admiring_gold() {
            let eq = mob.equip.get_or_insert_with(|| Box::new(super::equip::MobEquip::default()));
            eq.set_slot(super::equip::SLOT_OFFHAND, Stack::new(l.gold_ingot, 1));
            out.sound = Some("minecraft:entity.piglin.admiring_item");
            out.consume_one = true;
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
        return out;
    }

    // 6b. Copper Golem (`CopperGolem.java:206-268`): empty-hand item retrieval, honeycomb waxing, axe scraping, antenna shearing
    if ent_name == "copper_golem" {
        if item == 0 {
            if let Some(eq) = mob.equip.as_deref_mut() {
                if !eq.slots[super::equip::SLOT_MAINHAND].is_empty() {
                    let taken = std::mem::replace(&mut eq.slots[super::equip::SLOT_MAINHAND], Stack::EMPTY);
                    eq.dirty_mask |= 1 << super::equip::SLOT_MAINHAND;
                    out.give_item = Some(taken);
                    out.sound = Some("minecraft:entity.copper_golem.item_get");
                    out.handled = true;
                    return out;
                }
            }
        } else {
            let iname = rine_data::get().items.get(item).map_or("", |it| it.name.as_str());
            let short = iname.strip_prefix("minecraft:").unwrap_or(iname);
            if short == "honeycomb" && mob.behavior.copper_golem_wax() {
                out.consume_one = true;
                out.sound = Some("minecraft:item.honeycomb.wax_on");
                out.particle = Some(("minecraft:wax_on", 6));
                out.handled = true;
                return out;
            }
            if short.ends_with("_axe") && mob.behavior.copper_golem_scrape() {
                if let Some(w) = mob.behavior.copper_golem_weather_state() { mob.variant = i32::from(w); }
                out.wear_tool = true;
                out.sound = Some("minecraft:item.axe.scrape");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
            if item == l.shears {
                if let Some(dropped) = mob.behavior.copper_golem_shear_antenna() {
                    out.sheared_equipment = Some(dropped.clone());
                    out.drop_items.push(dropped);
                    out.wear_tool = true;
                    out.sound = Some("minecraft:entity.copper_golem.shear");
                    out.handled = true;
                    return out;
                }
            }
        }
    }

    // 6c. Sulfur Cube (`SulfurCube`): shearing embedded item, flint_and_steel / fire_charge ignition
    if ent_name == "sulfur_cube" {
        if item == l.shears {
            if let Some(dropped) = mob.behavior.sulfur_cube_shear() {
                out.sheared_equipment = Some(dropped.clone());
                out.drop_items.push(dropped);
                out.wear_tool = true;
                out.sound = Some("minecraft:entity.sheep.shear");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
        } else if item != 0 && (item == l.flint_and_steel || item == l.fire_charge) && mob.behavior.sulfur_cube_prime() {
            if item == l.flint_and_steel { out.wear_tool = true; } else { out.consume_one = true; }
            out.sound = Some("minecraft:entity.tnt.primed");
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
    }

    // 6d. Lead interaction (`Leashable`)
    if item != 0 {
        let iname = rine_data::get().items.get(item).map_or("", |it| it.name.as_str());
        let short = iname.strip_prefix("minecraft:").unwrap_or(iname);
        if short == "lead" && super::riding::leash::can_be_leashed(ent_name) {
            out.leash_toggle = true;
            out.handled = true;
            return out;
        }
    }

    // 6e. Zombie Villager curing (`ZombieVillager.mobInteract`: Weakness + golden_apple -> 3600..6000t cure)
    if ent_name == "zombie_villager" && item != 0 {
        let iname = rine_data::get().items.get(item).map_or("", |it| it.name.as_str());
        let short = iname.strip_prefix("minecraft:").unwrap_or(iname);
        if short == "golden_apple" && mob.has_effect(crate::potion::EFF_WEAKNESS) && !mob.behavior.zombie_villager_is_converting() {
            if mob.behavior.zombie_villager_start_converting(Some(player_uuid), &mut mob.rng) {
                if let Some(fx) = mob.active_effects.as_deref_mut() { fx.list.retain(|e| e.effect != crate::potion::EFF_WEAKNESS); }
                mob.add_effect(5, 6000, 0);
                mob.persistence_required = true;
                out.consume_one = true;
                out.entity_event = Some(16);
                out.sound = Some("minecraft:entity.zombie_villager.cure");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
        }
    }

    // 6f. Allay item give / take / amethyst duplication (`Allay.mobInteract`)
    if ent_name == "allay" {
        let iname = if item != 0 { rine_data::get().items.get(item).map_or("", |it| it.name.as_str()) } else { "" };
        let short = iname.strip_prefix("minecraft:").unwrap_or(iname);
        if short == "amethyst_shard" && mob.behavior.allay_is_dancing() && mob.behavior.allay_try_duplicate() {
            out.consume_one = true;
            out.duplicate_mob = true;
            out.sound = Some("minecraft:block.amethyst_block.chime");
            out.entity_event = Some(18);
            out.handled = true;
            return out;
        }
        if item != 0 && mob.behavior.allay_held_item().is_none() {
            if mob.behavior.allay_give_item(item, player_uuid) {
                let eq = mob.equip.get_or_insert_with(|| Box::new(super::equip::MobEquip::default()));
                eq.set_slot(super::equip::SLOT_MAINHAND, stack.with_count(1));
                out.consume_one = true;
                out.sound = Some("minecraft:entity.allay.item_given");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
        } else if item == 0 && mob.behavior.allay_held_item().is_some() {
            if let Some((held_id, inv_id, inv_cnt)) = mob.behavior.allay_take_item() {
                if let Some(eq) = mob.equip.as_deref_mut() { eq.set_slot(super::equip::SLOT_MAINHAND, Stack::EMPTY); }
                if held_id != 0 { out.give_item = Some(Stack::new(held_id, 1)); }
                if inv_id != 0 && inv_cnt > 0 { out.drop_items.push(Stack::new(inv_id, i32::from(inv_cnt))); }
                out.sound = Some("minecraft:entity.allay.item_taken");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
        }
    }

    // 6g. Dolphin fish feeding (`Dolphin.mobInteract`)
    if ent_name == "dolphin" && (l.breed_food_mask.get(item as usize).copied().unwrap_or(0) & FOOD_FISH) != 0 {
        mob.behavior.feed_dolphin_fish(None);
        out.consume_one = true;
        out.sound = Some("minecraft:entity.dolphin.eat");
        out.particle = Some(("minecraft:happy_villager", 6));
        out.handled = true;
        return out;
    }

    // 6h. Ocelot trusting (`Ocelot.mobInteract`)
    if ent_name == "ocelot" && !mob.behavior.ocelot_is_trusting() && (l.breed_food_mask.get(item as usize).copied().unwrap_or(0) & FOOD_FISH) != 0 {
        if let Some((trusted, ev)) = mob.behavior.ocelot_try_trust(&mut mob.rng) {
            if trusted { mob.persistence_required = true; }
            out.consume_one = true;
            out.entity_event = Some(ev);
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
    }

    // 6i. Mountable mobs: saddling, armor/chest/carpet/harness, food-on-a-stick boost, ride-taming & mounting
    if matches!(
        ent_name,
        "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" | "camel" | "camel_husk"
            | "llama" | "trader_llama" | "pig" | "strider" | "happy_ghast" | "nautilus" | "zombie_nautilus"
    ) {
        let iname = if item != 0 { rine_data::get().items.get(item).map_or("", |it| it.name.as_str()) } else { "" };
        let short = iname.strip_prefix("minecraft:").unwrap_or(iname);
        if short == "saddle" && !mob.is_baby {
            let saddled_now = match ent_name {
                "pig" if !mob.behavior.pig_is_saddled() => { mob.behavior.pig_set_saddled(true); true }
                "strider" if !mob.behavior.strider_is_saddled() => { mob.behavior.strider_set_saddled(true); true }
                "camel" | "camel_husk" if !mob.behavior.camel_is_saddled() => { mob.behavior.camel_set_saddled(true); true }
                "horse" | "donkey" | "mule" | "skeleton_horse" | "zombie_horse" if mob.tamed && !mob.behavior.equine_is_saddled() => {
                    mob.behavior.equine_set_saddled(true); true
                }
                "nautilus" | "zombie_nautilus" if !mob.behavior.nautilus_is_saddled() => { mob.behavior.nautilus_set_saddled(true); true }
                _ => false,
            };
            if saddled_now {
                out.consume_one = true;
                out.sound = Some("minecraft:entity.horse.saddle");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
        }
        if matches!(ent_name, "horse" | "zombie_horse") && mob.tamed && short.ends_with("_horse_armor") && !mob.behavior.equine_has_body_armor() {
            mob.behavior.equine_set_body_armor(true);
            let eq = mob.equip.get_or_insert_with(|| Box::new(super::equip::MobEquip::default()));
            eq.set_slot(super::equip::SLOT_CHEST, stack.with_count(1));
            out.consume_one = true;
            out.sound = Some("minecraft:entity.horse.armor");
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
        if matches!(ent_name, "donkey" | "mule" | "llama" | "trader_llama") && mob.tamed && short == "chest" && !mob.behavior.equine_has_chest() {
            mob.behavior.equine_set_chest(true);
            out.consume_one = true;
            out.sound = Some("minecraft:entity.donkey.chest");
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
        if matches!(ent_name, "llama" | "trader_llama") && short.ends_with("_carpet") {
            let color_idx = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black"]
                .iter().position(|c| short.strip_suffix("_carpet") == Some(*c));
            if let Some(ci) = color_idx {
                mob.behavior.llama_set_carpet(Some(ci as u8));
                out.consume_one = true;
                out.sound = Some("minecraft:entity.llama.swag");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
        }
        if ent_name == "happy_ghast" && !mob.is_baby {
            if short.ends_with("_harness") && mob.behavior.happy_ghast_harness().is_none() {
                let ci = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black"]
                    .iter().position(|c| short.strip_suffix("_harness") == Some(*c)).unwrap_or(0) as u8;
                mob.behavior.happy_ghast_set_harness(Some(ci));
                out.consume_one = true;
                out.sound = Some("minecraft:entity.horse.saddle");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
            if item == l.shears {
                if let Some(ci) = mob.behavior.happy_ghast_harness() {
                    mob.behavior.happy_ghast_set_harness(None);
                    const COLORS: [&str; 16] = ["white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray", "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black"];
                    let hname = format!("{}_harness", COLORS.get(ci as usize).copied().unwrap_or("white"));
                    if let Some(hid) = rine_data::get().items.by_name(&hname).map(|i| i.id) {
                        let st = Stack::new(hid, 1);
                        out.sheared_equipment = Some(st.clone());
                        out.drop_items.push(st);
                    }
                    out.wear_tool = true;
                    out.sound = Some("minecraft:entity.sheep.shear");
                    out.force_meta_sync = true;
                    out.handled = true;
                    return out;
                }
            }
        }
        if ent_name == "pig" && short == "carrot_on_a_stick" && mob.behavior.pig_is_saddled() && mob.behavior.pig_boost(&mut mob.rng) {
            out.wear_tool = true;
            out.wear_amount = 7;
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
        if ent_name == "strider" && short == "warped_fungus_on_a_stick" && mob.behavior.strider_is_saddled() && mob.behavior.strider_boost(&mut mob.rng) {
            out.wear_tool = true;
            out.wear_amount = 1;
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
        let food_hit = (l.breed_food_mask.get(item as usize).copied().unwrap_or(0) & animal_food_mask(ent_name)) != 0;
        if !mob.is_baby && !food_hit && item != l.shears && short != "name_tag" && !short.ends_with("_spawn_egg") {
            let can_mount = match ent_name {
                "pig" => mob.behavior.pig_is_saddled(),
                "strider" => mob.behavior.strider_is_saddled(),
                "happy_ghast" => mob.behavior.happy_ghast_harness().is_some(),
                "nautilus" | "zombie_nautilus" => mob.behavior.nautilus_is_saddled(),
                _ => true,
            };
            if can_mount {
                if matches!(ent_name, "horse" | "donkey" | "mule" | "llama" | "trader_llama") && !mob.tamed {
                    if mob.behavior.equine_try_tame_ride(&mut mob.rng) == Some(true) {
                        mob.tamed = true;
                        mob.owner_uuid = Some(player_uuid);
                        mob.persistence_required = true;
                        out.entity_event = Some(7);
                        out.force_meta_sync = true;
                    }
                }
                out.mount_mob = true;
                out.handled = true;
                return out;
            }
        }
    }

    // 7. Dyeing (`Sheep` wool color; tamed `Wolf` / `Cat` collar color)
    let dye = l.dye_color_of_item.get(item as usize).copied().unwrap_or(-1);
    if dye >= 0 {
        if ent_name == "sheep" && !mob.sheared && (mob.variant & 0x0F) != i32::from(dye) {
            mob.variant = i32::from(dye);
            out.consume_one = true;
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
        if matches!(ent_name, "wolf" | "cat") && mob.tamed && mob.owner_uuid == Some(player_uuid) && mob.collar_color != dye as u8 {
            mob.collar_color = dye as u8;
            out.consume_one = true;
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
    }

    // 8. Taming (`Wolf` with bone, `Cat` with fish, `Parrot` with seeds/cookie)
    let fmask = l.breed_food_mask.get(item as usize).copied().unwrap_or(0);
    if ent_name == "wolf" {
        if !mob.tamed && item != 0 && item == l.bone {
            out.consume_one = true;
            out.handled = true;
            if next_int(&mut mob.rng, 3) == 0 {
                mob.tamed = true;
                mob.sitting = true;
                mob.owner_uuid = Some(player_uuid);
                mob.persistence_required = true;
                mob.max_health = 40.0;
                mob.health = 40.0;
                mob.target = None;
                out.entity_event = Some(7); // TAMING_SUCCEEDED hearts
                out.force_meta_sync = true;
            } else {
                out.entity_event = Some(6); // TAMING_FAILED smoke
            }
            return out;
        }
        if mob.tamed && mob.owner_uuid == Some(player_uuid) {
            let iname = if item != 0 { rine_data::get().items.get(item).map_or("", |it| it.name.as_str()) } else { "" };
            let short = iname.strip_prefix("minecraft:").unwrap_or(iname);
            if short == "wolf_armor" && mob.behavior.wolf_armor_durability() <= 0 {
                let max_d = rine_data::get().items.get(item).map_or(64, |it| it.max_damage.max(64));
                let rem = (max_d - i32::from(stack.damage)).max(1);
                mob.behavior.wolf_equip_armor(rem);
                let eq = mob.equip.get_or_insert_with(|| Box::new(super::equip::MobEquip::default()));
                eq.set_slot(super::equip::SLOT_CHEST, stack.with_count(1));
                out.consume_one = true;
                out.sound = Some("minecraft:item.armor.equip_wolf");
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
            if item == l.armadillo_scute && mob.behavior.wolf_repair_armor_scute() {
                out.consume_one = true;
                out.sound = Some("minecraft:item.wolf_armor.repair");
                out.handled = true;
                return out;
            }
            if item == l.shears && mob.behavior.wolf_armor_durability() > 0 {
                if let Some(rem) = mob.behavior.wolf_shear_armor() {
                    if let Some(eq) = mob.equip.as_deref_mut() { eq.set_slot(super::equip::SLOT_CHEST, Stack::EMPTY); }
                    if let Some(wa) = rine_data::get().items.by_name("wolf_armor") {
                        let max_d = wa.max_damage.max(64);
                        let mut st = Stack::new(wa.id, 1);
                        st.damage = (max_d - rem).max(0) as u16;
                        out.sheared_equipment = Some(st.clone());
                        out.drop_items.push(st);
                    }
                    out.wear_tool = true;
                    out.sound = Some("minecraft:item.armor.unequip_wolf");
                    out.force_meta_sync = true;
                    out.handled = true;
                    return out;
                }
            }
            if (fmask & FOOD_MEAT) != 0 && mob.health < mob.max_health {
                mob.health = (mob.health + 6.0).min(mob.max_health);
                out.consume_one = true;
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
            if (fmask & FOOD_MEAT) == 0 {
                mob.sitting = !mob.sitting;
                mob.nav.stop();
                if mob.sitting {
                    mob.target = None;
                }
                out.force_meta_sync = true;
                out.handled = true;
                return out;
            }
        }
    } else if ent_name == "cat" {
        if !mob.tamed && (fmask & FOOD_FISH) != 0 {
            out.consume_one = true;
            out.handled = true;
            if next_int(&mut mob.rng, 3) == 0 {
                mob.tamed = true;
                mob.sitting = true;
                mob.owner_uuid = Some(player_uuid);
                mob.persistence_required = true;
                out.entity_event = Some(7);
                out.force_meta_sync = true;
            } else {
                out.entity_event = Some(6);
            }
            return out;
        }
        if mob.tamed && mob.owner_uuid == Some(player_uuid) && (fmask & FOOD_FISH) == 0 {
            mob.sitting = !mob.sitting;
            mob.nav.stop();
            if mob.sitting {
                mob.target = None;
            }
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
    } else if ent_name == "parrot" {
        if item != 0 && item == l.cookie {
            // Exact vanilla easter egg: cookies kill parrots immediately!
            mob.health = 0.0;
            mob.dead = true;
            out.consume_one = true;
            out.entity_event = Some(3);
            out.handled = true;
            return out;
        }
        if !mob.tamed && (fmask & FOOD_SEEDS) != 0 {
            out.consume_one = true;
            out.handled = true;
            if next_int(&mut mob.rng, 3) == 0 {
                mob.tamed = true;
                mob.sitting = true;
                mob.owner_uuid = Some(player_uuid);
                mob.persistence_required = true;
                out.entity_event = Some(7);
                out.force_meta_sync = true;
            } else {
                out.entity_event = Some(6);
            }
            return out;
        }
        if mob.tamed && mob.owner_uuid == Some(player_uuid) {
            mob.sitting = !mob.sitting;
            mob.nav.stop();
            if mob.sitting {
                mob.target = None;
            }
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
    }

    // 8b. Villager & WanderingTrader trading (`Villager.mobInteract` / `WanderingTrader.mobInteract`)
    if matches!(ent_name, "villager" | "wandering_trader") {
        if item != 0 {
            let iname = rine_data::get().items.get(item).map_or("", |it| it.name.as_str());
            let short = iname.strip_prefix("minecraft:").unwrap_or(iname);
            if short == "name_tag" || short.ends_with("_spawn_egg") {
                return out;
            }
        }
        if !mob.is_baby {
            if let Some(m) = mob.merchant.as_deref_mut() {
                if m.is_wandering_trader {
                    if m.trading_player.is_none() && m.offers.as_ref().is_none_or(|os| !os.is_empty()) {
                        out.open_merchant = true;
                        out.handled = true;
                    }
                } else {
                    let has_prof = m.data.prof != crate::trading::PROF_NONE && m.data.prof != crate::trading::PROF_NITWIT;
                    let can_trade = has_prof && m.offers.as_ref().is_none_or(|os| !os.is_empty());
                    if !can_trade {
                        m.unhappy_counter = 40;
                        out.sound = Some("minecraft:entity.villager.no");
                        out.force_meta_sync = true;
                        out.handled = true;
                    } else if m.trading_player.is_none() {
                        out.open_merchant = true;
                        out.handled = true;
                    }
                }
            }
        }
        return out;
    }

    // 8c. Panda lying on back (`Panda.mobInteract`): right-click stands panda up.
    if ent_name == "panda" && mob.behavior.panda_stand_up_from_back() {
        out.force_meta_sync = true;
        out.handled = true;
        return out;
    }

    // 9. Breeding & Baby Growth Acceleration (`Animal.mobInteract`)
    // Block feeding/breeding Armadillo while scared (`Armadillo.mobInteract`), and restrict Sniffer food to `torchflower_seeds` only.
    if ent_name == "armadillo" && mob.armadillo_state != 0 {
        return out;
    }
    let want_food = animal_food_mask(ent_name);
    let food_ok = if ent_name == "sniffer" {
        item != 0 && rine_data::get().items.get(item).is_some_and(|i| {
            let s = i.name.strip_prefix("minecraft:").unwrap_or(&i.name);
            s == "torchflower_seeds"
        })
    } else {
        want_food != 0 && (fmask & want_food) != 0
    };
    if food_ok {
        let can_breed_tame = !matches!(ent_name, "wolf" | "cat") || mob.tamed;
        if mob.is_baby && mob.baby_age < 0 {
            // Exact `AgeableMob.getSpeedUpSecondsWhenFeeding`: speed up remaining growth by 10%
            let boost = ((-mob.baby_age) / 10).max(20);
            mob.baby_age = (mob.baby_age + boost).min(0);
            if mob.baby_age >= 0 {
                mob.is_baby = false;
            }
            out.consume_one = true;
            out.particle = Some(("minecraft:happy_villager", 6));
            out.force_meta_sync = true;
            out.handled = true;
            return out;
        }
        if !mob.is_baby && can_breed_tame && mob.breed_cooldown <= 0 && mob.in_love <= 0 {
            mob.in_love = 600;
            mob.love_cause = Some(player_uuid);
            out.consume_one = true;
            out.entity_event = Some(18); // IN_LOVE_HEARTS
            out.handled = true;
            return out;
        }
    }

    out
}

/// Vanilla 26.3 `DyeColor.getMixedColor` via crafting dye recipes (`CraftingInput.of(2, 1)`).
/// DyeColor IDs: 0=white, 1=orange, 2=magenta, 3=light_blue, 4=yellow, 5=lime, 6=pink, 7=gray,
/// 8=light_gray, 9=cyan, 10=purple, 11=blue, 12=brown, 13=green, 14=red, 15=black.
#[inline]
pub fn mix_dye_color(c1: u8, c2: u8, rng: &mut u64) -> u8 {
    let (a, b) = if c1 <= c2 { (c1, c2) } else { (c2, c1) };
    match (a, b) {
        (0, 11) => 3,  // white + blue -> light_blue
        (0, 13) => 5,  // white + green -> lime
        (0, 14) => 6,  // white + red -> pink
        (0, 15) => 7,  // white + black -> gray
        (0, 7) => 8,   // white + gray -> light_gray
        (4, 14) => 1,  // yellow + red -> orange
        (6, 10) => 2,  // pink + purple -> magenta
        (11, 13) => 9, // blue + green -> cyan
        (11, 14) => 10,// blue + red -> purple
        _ => if next_int(rng, 2) == 0 { c1 } else { c2 },
    }
}

/// Vanilla `BreedGoal` pairing pass: pairs any two in-love adults of the same species
/// within 3.0 blocks, spawns their baby (`Age = -24000`, inherited variant/color/tame),
/// sets 6000-tick breed cooldown on both parents, and spawns 1..=7 XP orbs.
/// Fast-paths with zero allocations when no mob is currently `in_love`.
pub fn tick_mob_breeding(
    entities: &mut Entities,
    next_eid: &mut i32,
    ent_meta: &mut ahash::AHashMap<i32, crate::game::cmd::EntMeta>,
) -> Vec<(Uuid, u16, u16, u16)> {
    let mut lovers: [usize; 32] = [0; 32];
    let mut n_lovers = 0usize;
    for (i, e) in entities.list.iter().enumerate() {
        if e.removed {
            continue;
        }
        if let Kind::Mob(m) = &e.kind {
            if !m.dead && !m.is_baby && m.in_love > 0 && m.panic_ticks <= 0 && m.fire_ticks <= 0 && n_lovers < 32 {
                lovers[n_lovers] = i;
                n_lovers += 1;
            }
        }
    }
    if n_lovers < 2 {
        return Vec::new();
    }

    struct BabySpawn {
        ty: u16,
        partner_ty: u16,
        dim: rine_world::DimensionId,
        pos: [f64; 3],
        variant: i32,
        tamed: bool,
        owner: Option<Uuid>,
        breeder: Option<Uuid>,
        collar: u8,
        seed: u64,
        panda_genes: Option<(u8, u8)>,
        equine_attrs: Option<(f32, f64, f64)>,
        llama_strength: Option<u8>,
    }

    let ents = &rine_data::get().entities.list;
    let mut used = [false; 32];
    let mut babies: Vec<BabySpawn> = Vec::new();
    for a in 0..n_lovers {
        if used[a] {
            continue;
        }
        let ia = lovers[a];
        let (ty_a, dim_a, pos_a, var_a, tamed_a, sit_a, owner_a, collar_a) = {
            let ea = &entities.list[ia];
            let Kind::Mob(ma) = &ea.kind else { continue };
            (ea.ty, ea.dim, ea.pos, ma.variant, ma.tamed, ma.sitting, ma.owner_uuid, ma.collar_color)
        };
        let name_a = ents.get(ty_a as usize).map_or("", |e| e.name.as_str());
        if name_a == "wolf" && (!tamed_a || sit_a) {
            continue;
        }
        if name_a == "cat" && !tamed_a {
            continue;
        }
        for b in (a + 1)..n_lovers {
            if used[b] {
                continue;
            }
            let ib = lovers[b];
            let (ty_b, dim_b, pos_b, var_b, tamed_b, sit_b, collar_b) = {
                let eb = &entities.list[ib];
                let Kind::Mob(mb) = &eb.kind else { continue };
                (eb.ty, eb.dim, eb.pos, mb.variant, mb.tamed, mb.sitting, mb.collar_color)
            };
            let name_b = ents.get(ty_b as usize).map_or("", |e| e.name.as_str());
            let Some(pair_outcome) = super::riding::taming::resolve_breed_pair(name_a, name_b) else {
                continue;
            };
            if dim_a != dim_b {
                continue;
            }
            if name_a == "wolf" && (!tamed_b || sit_b) {
                continue;
            }
            if name_a == "cat" && !tamed_b {
                continue;
            }
            let d2 = (pos_a[0] - pos_b[0]).powi(2) + (pos_a[1] - pos_b[1]).powi(2) + (pos_a[2] - pos_b[2]).powi(2);
            if d2 > 9.0 {
                continue;
            }
            used[a] = true;
            used[b] = true;
            let mut seed = 1u64;
            let mut breeder: Option<Uuid> = None;
            let mid_pos = [(pos_a[0] + pos_b[0]) * 0.5, (pos_a[1] + pos_b[1]) * 0.5, (pos_a[2] + pos_b[2]) * 0.5];
            let (eid_a, eid_b) = (entities.list[ia].eid, entities.list[ib].eid);
            if let Kind::Mob(ma) = &mut entities.list[ia].kind {
                ma.in_love = 0;
                ma.breed_cooldown = 6000;
                breeder = ma.love_cause.take();
                seed = ma.rng;
            }
            if let Kind::Mob(mb) = &mut entities.list[ib].kind {
                mb.in_love = 0;
                mb.breed_cooldown = 6000;
                let b_cause = mb.love_cause.take();
                if breeder.is_none() {
                    breeder = b_cause;
                }
            }
            entities.extra.push((eid_a, out::frame(out::entity_event(eid_a, 18))));
            entities.extra.push((eid_b, out::frame(out::entity_event(eid_b, 18))));
            let child_ty = match pair_outcome {
                super::riding::taming::SpecialBreedOutcome::TurtleGravid => {
                    if let Kind::Mob(ma) = &mut entities.list[ia].kind {
                        ma.behavior.set_turtle_has_egg(true);
                    }
                    let xp = 1 + next_int(&mut seed, 7);
                    entities.spawn_xp_orbs_in(next_eid, dim_a, mid_pos, xp, seed);
                    break;
                }
                super::riding::taming::SpecialBreedOutcome::FrogPregnant => {
                    if let Kind::Mob(ma) = &mut entities.list[ia].kind {
                        ma.behavior.set_frog_pregnant(true);
                    }
                    let xp = 1 + next_int(&mut seed, 7);
                    entities.spawn_xp_orbs_in(next_eid, dim_a, mid_pos, xp, seed);
                    break;
                }
                super::riding::taming::SpecialBreedOutcome::SnifferEgg => {
                    if let Some(egg_it) = rine_data::get().items.by_name("sniffer_egg") {
                        let ieid = *next_eid;
                        *next_eid += 1;
                        let mut ie = Ent::new(
                            ieid,
                            Uuid::new_v4(),
                            crate::game::entity_data::ids().item,
                            Kind::Item { stack: Stack::new(egg_it.id, 1), pickup_delay: 10, health: 5 },
                            mid_pos,
                            [0.0, 0.15, 0.0],
                        );
                        ie.dim = dim_a;
                        entities.spawn(ie);
                    }
                    let xp = 1 + next_int(&mut seed, 7);
                    entities.spawn_xp_orbs_in(next_eid, dim_a, mid_pos, xp, seed);
                    break;
                }
                super::riding::taming::SpecialBreedOutcome::Baby(child_name) if !child_name.is_empty() => {
                    rine_data::get().entities.id(child_name).map_or(ty_a, |id| id as u16)
                }
                _ => ty_a,
            };
            let child_var = match name_a {
                "sheep" => i32::from(mix_dye_color((var_a & 0x0F) as u8, (var_b & 0x0F) as u8, &mut seed)),
                "mooshroom" if var_a == var_b && next_int(&mut seed, 1024) == 0 => 1 - var_a,
                "axolotl" if next_int(&mut seed, 1200) == 0 => 4,
                _ => if next_int(&mut seed, 2) == 0 { var_a } else { var_b },
            };
            let inherit_tame = matches!(name_a, "wolf" | "cat") && tamed_a;
            let child_collar = if inherit_tame { mix_dye_color(collar_a, collar_b, &mut seed) } else { 14 };
            // Vanilla genetics: Panda Mendelian genes, Equine averaged attributes, Llama inherited strength.
            let panda_genes = if name_a == "panda" {
                let ga = match &entities.list[ia].kind { Kind::Mob(m) => m.behavior.panda_genes(), _ => None };
                let gb = match &entities.list[ib].kind { Kind::Mob(m) => m.behavior.panda_genes(), _ => None };
                ga.zip(gb).map(|((am, ah), (bm, bh))| super::super::behaviors::tameable::breed_panda_genes(am, ah, bm, bh, &mut seed))
            } else {
                None
            };
            let equine_attrs = if matches!(name_a, "horse" | "donkey" | "mule") {
                let aa = match &entities.list[ia].kind { Kind::Mob(m) => m.behavior.equine_attributes(), _ => None };
                let ab = match &entities.list[ib].kind { Kind::Mob(m) => m.behavior.equine_attributes(), _ => None };
                aa.zip(ab).map(|((ah, aspd, aj), (bh, bspd, bj))| (
                    super::super::behaviors::mounts::create_offspring_attribute(f64::from(ah), f64::from(bh), 15.0, 30.0, &mut seed) as f32,
                    super::super::behaviors::mounts::create_offspring_attribute(aspd, bspd, 0.1125, 0.3375, &mut seed),
                    super::super::behaviors::mounts::create_offspring_attribute(aj, bj, 0.4, 1.0, &mut seed),
                ))
            } else {
                None
            };
            let llama_strength = if matches!(name_a, "llama" | "trader_llama") {
                let sa = match &entities.list[ia].kind { Kind::Mob(m) => m.behavior.llama_strength(), _ => None };
                let sb = match &entities.list[ib].kind { Kind::Mob(m) => m.behavior.llama_strength(), _ => None };
                sa.zip(sb).map(|(a, b)| super::super::behaviors::mounts::LlamaBehavior::inherit_strength(a, b, &mut seed))
            } else {
                None
            };
            babies.push(BabySpawn {
                ty: child_ty,
                partner_ty: ty_b,
                dim: dim_a,
                pos: mid_pos,
                variant: child_var,
                tamed: inherit_tame,
                owner: if inherit_tame { owner_a } else { None },
                breeder,
                collar: child_collar,
                seed,
                panda_genes,
                equine_attrs,
                llama_strength,
            });
            break;
        }
    }

    let mut bred_events = Vec::new();
    for mut b in babies {
        let prof = profile(b.ty);
        if prof.baby_meta_idx == 0 {
            continue;
        }
        let eid = *next_eid;
        *next_eid += 1;
        let kind = crate::game::entity_data::other_kind(b.ty);
        let mut child = Ent::new(eid, Uuid::new_v4(), b.ty, kind, b.pos, [0.0; 3]);
        child.dim = b.dim;
        child.sent_pos = b.pos;
        if let Kind::Mob(m) = &mut child.kind {
            m.is_baby = true;
            m.baby_age = -24_000;
            m.sent_is_baby = true;
            m.variant = b.variant;
            if b.tamed {
                m.tamed = true;
                m.owner_uuid = b.owner;
                m.persistence_required = true;
                m.collar_color = b.collar;
                if ents.get(b.ty as usize).is_some_and(|e| e.name == "wolf") {
                    m.max_health = 40.0;
                    m.health = 40.0;
                    m.sent_health = 40.0;
                }
            }
            if let Some((gm, gh)) = b.panda_genes {
                m.behavior.panda_set_genes(gm, gh);
            }
            if let Some((hp, spd, jmp)) = b.equine_attrs {
                m.behavior.equine_set_attributes(hp, spd, jmp);
                m.max_health = hp;
                m.health = hp;
                m.sent_health = hp;
            }
            if let Some(ls) = b.llama_strength {
                m.behavior.llama_set_strength(ls);
            }
            m.sent_variant_hash = m.variant_meta_hash();
        }
        entities.spawn(child);
        ent_meta.entry(eid).or_default();
        let xp = 1 + next_int(&mut b.seed, 7);
        entities.spawn_xp_orbs_in(next_eid, b.dim, b.pos, xp, b.seed);
        if let Some(puuid) = b.breeder {
            bred_events.push((puuid, b.ty, b.partner_ty, b.ty));
        }
    }
    bred_events
}

/// Applies entity-list side effects of `interact_mob` (removal, conversion, metadata sync,
/// entity events, item drops) and returns `(tracker_packets, optional_particle_packet)`.
pub fn apply_interact_to_entities(
    entities: &mut Entities,
    next_eid: &mut i32,
    ent_meta: &mut ahash::AHashMap<i32, crate::game::cmd::EntMeta>,
    eid: i32,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    res: &MobInteractOutcome,
) -> (Vec<bytes::Bytes>, Option<bytes::Bytes>) {
    let mut tracker_pkts = Vec::new();
    if res.remove_mob {
        if let Some(i) = entities.slot_of(eid) {
            entities.list[i].removed = true;
        }
    } else if let Some(new_ty) = res.convert_to_ty {
        if let Some(i) = entities.slot_of(eid) {
            let (rot, hp, is_baby, baby_age) = match &entities.list[i].kind {
                Kind::Mob(m) => (entities.list[i].rot, m.health, m.is_baby, m.baby_age),
                _ => ([0.0; 2], 10.0, false, 0),
            };
            entities.list[i].removed = true;
            let new_eid = *next_eid;
            *next_eid += 1;
            let kind = crate::game::entity_data::other_kind(new_ty);
            let mut ne = Ent::new(new_eid, Uuid::new_v4(), new_ty, kind, pos, [0.0; 3]);
            ne.dim = dim;
            ne.sent_pos = pos;
            ne.rot = rot;
            if let Kind::Mob(nm) = &mut ne.kind {
                nm.health = hp.min(nm.max_health);
                nm.is_baby = is_baby;
                nm.baby_age = baby_age;
                nm.sent_is_baby = is_baby;
                nm.sent_health = nm.health;
            }
            entities.spawn(ne);
            ent_meta.entry(new_eid).or_default();
        }
    } else if res.force_meta_sync {
        if let Some(i) = entities.slot_of(eid) {
            if let Kind::Mob(mob) = &mut entities.list[i].kind {
                let b = out::Meta::new(eid).float(9, mob.health.max(0.0));
                let (b, _) = mob.write_variant_metadata(b, false);
                mob.sent_health = mob.health.max(0.0);
                mob.sent_variant_hash = mob.variant_meta_hash();
                tracker_pkts.push(out::frame(b.finish()));
            }
        }
    }
    if res.duplicate_mob {
        if let Some(i) = entities.slot_of(eid) {
            let (ty, rot) = (entities.list[i].ty, entities.list[i].rot);
            let new_eid = *next_eid;
            *next_eid += 1;
            let kind = crate::game::entity_data::other_kind(ty);
            let mut ne = Ent::new(new_eid, Uuid::new_v4(), ty, kind, [pos[0] + 0.5, pos[1], pos[2]], [0.0; 3]);
            ne.dim = dim;
            ne.sent_pos = ne.pos;
            ne.rot = rot;
            entities.spawn(ne);
            ent_meta.entry(new_eid).or_default();
        }
    }
    if let Some(ev) = res.entity_event {
        tracker_pkts.push(out::frame(out::entity_event(eid, ev)));
    }
    let item_ty = crate::game::entity_data::ids().item;
    for drop in &res.drop_items {
        if drop.is_empty() {
            continue;
        }
        let ieid = *next_eid;
        *next_eid += 1;
        let mut ie = Ent::new(
            ieid,
            Uuid::new_v4(),
            item_ty,
            Kind::Item { stack: drop.clone(), pickup_delay: 10, health: 5 },
            [pos[0], pos[1] + 0.8, pos[2]],
            [0.0, 0.15, 0.0],
        );
        ie.dim = dim;
        entities.spawn(ie);
    }
    let particle_pkt = res.particle.and_then(|(pname, count)| {
        rine_data::get().registries.id("minecraft:particle_type", pname).map(|pid| {
            out::frame(out::level_particles(pid, false, [pos[0], pos[1] + 0.6, pos[2]], [0.3, 0.3, 0.3], 0.05, count))
        })
    });
    (tracker_pkts, particle_pkt)
}

/// Mounts `player_eid` onto a mountable mob `mob_eid` (`MobInteractOutcome.mount_mob == true`).
pub fn interact_mob_mount(entities: &mut Entities, player_eid: i32, mob_eid: i32) -> bool {
    super::effects::mount_entity(entities, |id| id == player_eid, player_eid, mob_eid)
}

/// Attaches or detaches a `lead` between `player_eid` and `mob_eid` (`MobInteractOutcome.leash_toggle == true`).
/// Returns `Some(true)` if leashed (consume 1 lead), `Some(false)` if unleashed (drop 1 lead), or `None` if ineligible.
pub fn apply_leash_interact(entities: &mut Entities, player_eid: i32, player_uuid: Uuid, mob_eid: i32) -> Option<bool> {
    let (dim, name) = {
        let mob_ent = entities.get(mob_eid)?;
        let n = rine_data::get().entities.list.get(mob_ent.ty as usize).map_or("", |e| e.name.as_str());
        (mob_ent.dim, n)
    };
    if !super::riding::leash::can_be_leashed(name) {
        return None;
    }
    if entities.leashes.holder_of(mob_eid) == Some(player_eid) {
        let (_, pkt, empty_knot) = entities.leashes.detach(mob_eid);
        if let Some(f) = pkt {
            entities.extra.push((mob_eid, f));
        }
        if let Some(keid) = empty_knot {
            if let Some(ki) = entities.slot_of(keid) {
                entities.list[ki].removed = true;
            }
        }
        Some(false)
    } else {
        if let Some(f) = entities.leashes.attach_to_entity(mob_eid, dim, player_eid, Some(player_uuid), false) {
            entities.extra.push((mob_eid, f));
        }
        Some(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::entity_data;

    #[test]
    fn mountables_wolf_armor_allay_ocelot_dolphin_zombie_villager_and_lead_interactions() {
        rine_data::init();
        let items = &rine_data::get().items;
        let ents = &rine_data::get().entities;
        let puuid = Uuid::from_u128(10);
        let mk_stack = |name: &str| Stack::new(items.by_name(name).expect(name).id, 1);

        // 1. Horse: saddle + horse armor + mount
        let hty = ents.id("horse").unwrap() as u16;
        let mut hmob = MobState::new(hty);
        hmob.tamed = true;
        hmob.owner_uuid = Some(puuid);
        let r_sad = interact_mob(&mut hmob, "horse", puuid, &mk_stack("saddle"));
        assert!(r_sad.handled && r_sad.consume_one && hmob.behavior.equine_is_saddled());
        let r_arm = interact_mob(&mut hmob, "horse", puuid, &mk_stack("diamond_horse_armor"));
        assert!(r_arm.handled && hmob.behavior.equine_has_body_armor());
        let r_mnt = interact_mob(&mut hmob, "horse", puuid, &Stack::EMPTY);
        assert!(r_mnt.handled && r_mnt.mount_mob);

        // 2. Happy Ghast harness equip/mount/shear & Nautilus saddle/mount
        let hgty = ents.id("happy_ghast").unwrap() as u16;
        let mut hgmob = MobState::new(hgty);
        assert!(!interact_mob(&mut hgmob, "happy_ghast", puuid, &Stack::EMPTY).mount_mob);
        let r_har = interact_mob(&mut hgmob, "happy_ghast", puuid, &mk_stack("red_harness"));
        assert!(r_har.handled && hgmob.behavior.happy_ghast_harness().is_some());
        assert!(interact_mob(&mut hgmob, "happy_ghast", puuid, &Stack::EMPTY).mount_mob);

        let nty = ents.id("nautilus").unwrap() as u16;
        let mut nmob = MobState::new(nty);
        assert!(interact_mob(&mut nmob, "nautilus", puuid, &mk_stack("saddle")).handled);
        assert!(interact_mob(&mut nmob, "nautilus", puuid, &Stack::EMPTY).mount_mob);

        // 3. Wolf armor equip, scute repair, shear
        let wty = ents.id("wolf").unwrap() as u16;
        let mut wmob = MobState::new(wty);
        wmob.tamed = true;
        wmob.owner_uuid = Some(puuid);
        assert!(interact_mob(&mut wmob, "wolf", puuid, &mk_stack("wolf_armor")).handled);
        assert!(wmob.behavior.wolf_armor_durability() > 0);
        let r_sh = interact_mob(&mut wmob, "wolf", puuid, &mk_stack("shears"));
        assert!(r_sh.handled && !r_sh.drop_items.is_empty() && wmob.behavior.wolf_armor_durability() == 0);

        // 4. Zombie Villager curing (Weakness + golden_apple)
        let zvty = ents.id("zombie_villager").unwrap() as u16;
        let mut zvmob = MobState::new(zvty);
        assert!(!interact_mob(&mut zvmob, "zombie_villager", puuid, &mk_stack("golden_apple")).handled);
        zvmob.add_effect(crate::potion::EFF_WEAKNESS, 400, 0);
        let r_cure = interact_mob(&mut zvmob, "zombie_villager", puuid, &mk_stack("golden_apple"));
        assert!(r_cure.handled && r_cure.consume_one && zvmob.behavior.zombie_villager_is_converting());

        // 5. Allay give/take & Lead toggle + leash manager attach/detach
        let aty = ents.id("allay").unwrap() as u16;
        let mut amob = MobState::new(aty);
        let dia = mk_stack("diamond");
        assert!(interact_mob(&mut amob, "allay", puuid, &dia).handled);
        assert_eq!(amob.behavior.allay_held_item(), Some(dia.item));
        let r_take = interact_mob(&mut amob, "allay", puuid, &Stack::EMPTY);
        assert!(r_take.handled && r_take.give_item.as_ref().is_some_and(|s| s.item == dia.item));

        let cow_ty = ents.id("cow").unwrap() as u16;
        let mut cmob = MobState::new(cow_ty);
        assert!(interact_mob(&mut cmob, "cow", puuid, &mk_stack("lead")).leash_toggle);
        let mut entities = Entities::default();
        entities.spawn(Ent::new(77, Uuid::from_u128(77), cow_ty, entity_data::other_kind(cow_ty), [0.0; 3], [0.0; 3]));
        assert_eq!(apply_leash_interact(&mut entities, 1, puuid, 77), Some(true));
        assert_eq!(entities.leashes.holder_of(77), Some(1));
        assert_eq!(apply_leash_interact(&mut entities, 1, puuid, 77), Some(false));
        assert_eq!(entities.leashes.holder_of(77), None);
    }
}
