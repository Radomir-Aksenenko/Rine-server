//! Vanilla 26.3 Mount Taming, Body Armor / Saddle / Harness / Chests, Special Breeding,
//! Genetics Inheritance, and Piglin Bartering Loot Table (`gameplay/piglin_bartering`).
//!
//! Covers:
//! - Horse / Donkey / Mule / Llama / TraderLlama temper taming (`AbstractHorse.modifyTemper`)
//! - Nautilus & Fox taming / trust (`AbstractNautilus`, `Fox.TRUSTED_UUIDS`)
//! - Wolf Armor (`wolf_armor` damage absorption, crack levels, armadillo_scute repair, dyeing, shearing)
//! - Saddles, Horse Armor, Nautilus Armor, Llama Carpets & Chests (3..=15 slots), Donkey/Mule Chests (15 slots),
//!   Happy Ghast 16-color Harnesses (`harness`)
//! - Horse genetics (`MAX_HEALTH` 15..=30, `MOVEMENT_SPEED` 0.1125..=0.3375, `JUMP_STRENGTH` 0.4..=1.0)
//! - Panda genetics (`MainGene`/`HiddenGene` + 1/32 mutation), Goat screaming inheritance,
//!   Horse + Donkey -> Mule hybrid, Turtle egg laying, Frog frogspawn, Sniffer egg, Axolotl bucket breeding,
//!   AgeLocked (26.3 `golden_dandelion`), Brown Mooshroom suspicious stew effects
//! - Exact Vanilla 26.3 `gameplay/piglin_bartering` weighted loot table (18 entries, weight 459)

use super::super::super::mobs::{next_f32, next_int};
use crate::components;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use uuid::Uuid;

/// Vanilla `Panda.Gene` (`0..=6`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum PandaGene {
    #[default]
    Normal = 0,
    Lazy = 1,
    Worried = 2,
    Playful = 3,
    Brown = 4,
    Weak = 5,
    Aggressive = 6,
}

impl PandaGene {
    #[inline]
    pub const fn is_recessive(self) -> bool {
        matches!(self, Self::Brown | Self::Weak)
    }

    pub const fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Lazy,
            2 => Self::Worried,
            3 => Self::Playful,
            4 => Self::Brown,
            5 => Self::Weak,
            6 => Self::Aggressive,
            _ => Self::Normal,
        }
    }

    /// Vanilla `Panda.getVariantFromGenes`: if both genes are recessive, only matches when equal;
    /// otherwise the dominant gene wins (`main` if dominant, else `hidden`).
    #[inline]
    pub const fn displayed_gene(main: Self, hidden: Self) -> Self {
        if main.is_recessive() {
            if main as u8 == hidden as u8 {
                main
            } else {
                Self::Normal
            }
        } else {
            main
        }
    }

    /// Exact Vanilla `Panda.Gene.getRandom` (`Panda.java:755-770`):
    /// `0=>Lazy`, `1=>Worried`, `2=>Playful`, `4=>Aggressive`, `3|5..=8=>Weak` (5/16),
    /// `9..=10=>Brown` (2/16), `11..=15=>Normal` (5/16).
    pub fn random_gene(rng: &mut u64) -> Self {
        let r = next_int(rng, 16);
        match r {
            0 => Self::Lazy,
            1 => Self::Worried,
            2 => Self::Playful,
            4 => Self::Aggressive,
            3 | 5..=8 => Self::Weak,
            9..=10 => Self::Brown,
            _ => Self::Normal,
        }
    }

    /// Vanilla `Panda.setAttributes` / `getBreedOffspring` gene inheritance (1/32 mutation per gene).
    pub fn inherit(a_main: Self, a_hidden: Self, b_main: Self, b_hidden: Self, rng: &mut u64) -> (Self, Self) {
        let pick_a = if next_int(rng, 2) == 0 { a_main } else { a_hidden };
        let pick_b = if next_int(rng, 2) == 0 { b_main } else { b_hidden };
        let mut g1 = if next_int(rng, 32) == 0 { Self::random_gene(rng) } else { pick_a };
        let mut g2 = if next_int(rng, 32) == 0 { Self::random_gene(rng) } else { pick_b };
        if g1.is_recessive() && !g2.is_recessive() {
            std::mem::swap(&mut g1, &mut g2);
        }
        (g1, g2)
    }
}

/// Equine & mount attributes inherited via Vanilla `AbstractHorse.setOffspringAttributes`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HorseGenetics {
    pub max_health: f32,     // 15.0..=30.0
    pub movement_speed: f64, // 0.1125..=0.3375
    pub jump_strength: f64,  // 0.4..=1.0
}

impl HorseGenetics {
    /// Vanilla `AbstractHorse.randomizeAttributes`.
    pub fn random(rng: &mut u64) -> Self {
        let hp = 15.0 + next_int(rng, 8) as f32 + next_int(rng, 9) as f32;
        let speed = (0.45 + next_f32(rng) as f64 * 0.3 + next_f32(rng) as f64 * 0.3 + next_f32(rng) as f64 * 0.3) * 0.25;
        let jump = 0.4 + next_f32(rng) as f64 * 0.2 + next_f32(rng) as f64 * 0.2 + next_f32(rng) as f64 * 0.2;
        Self {
            max_health: hp.clamp(15.0, 30.0),
            movement_speed: speed.clamp(0.1125, 0.3375),
            jump_strength: jump.clamp(0.4, 1.0),
        }
    }

    /// Vanilla `AbstractHorse.createOffspringAttribute` (biased Gaussian/triangular blend of parents + random).
    pub fn breed(a: Self, b: Self, rng: &mut u64) -> Self {
        let r = Self::random(rng);
        Self {
            max_health: ((a.max_health + b.max_health + r.max_health) / 3.0).clamp(15.0, 30.0),
            movement_speed: ((a.movement_speed + b.movement_speed + r.movement_speed) / 3.0).clamp(0.1125, 0.3375),
            jump_strength: ((a.jump_strength + b.jump_strength + r.jump_strength) / 3.0).clamp(0.4, 1.0),
        }
    }
}

/// Vanilla `WolfArmor` crack stages (`Crackiness.Level`: None, Low, Medium, High).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmorCrackLevel {
    None,
    Low,
    Medium,
    High,
}

/// Extended mount, armor, chest, genetics, and special-breeding state for a mob entity.
#[derive(Clone, Debug)]
pub struct MountAndBreedState {
    pub saddle: Stack,
    pub body_armor: Stack,
    pub has_chest: bool,
    pub chest_slots: Vec<Stack>,
    pub temper: i32,
    pub max_temper: i32,
    pub llama_strength: u8,
    pub llama_carpet_color: Option<u8>,
    pub harness_color: Option<u8>,
    pub genetics: Option<HorseGenetics>,
    pub panda_genes: Option<(PandaGene, PandaGene)>,
    pub goat_screaming: bool,
    pub trusted_uuids: Vec<Uuid>,
    pub age_locked: bool,
    pub home_pos: Option<BlockPos>,
    pub has_egg: bool,
    pub is_pregnant: bool,
    pub mooshroom_stew_effect: Option<(&'static str, i32)>,
    pub piglin_admire_ticks: i32,
    pub piglin_admire_gold: bool,
}

impl Default for MountAndBreedState {
    fn default() -> Self {
        Self {
            saddle: Stack::EMPTY,
            body_armor: Stack::EMPTY,
            has_chest: false,
            chest_slots: Vec::new(),
            temper: 0,
            max_temper: 100,
            llama_strength: 3,
            llama_carpet_color: None,
            harness_color: None,
            genetics: None,
            panda_genes: None,
            goat_screaming: false,
            trusted_uuids: Vec::new(),
            age_locked: false,
            home_pos: None,
            has_egg: false,
            is_pregnant: false,
            mooshroom_stew_effect: None,
            piglin_admire_ticks: 0,
            piglin_admire_gold: false,
        }
    }
}

impl MountAndBreedState {
    /// Vanilla `AbstractHorse.modifyTemper` + taming roll (`RunAroundLikeCrazyGoal`).
    /// Returns `true` when the mount becomes tamed!
    pub fn attempt_ride_tame(&mut self, temper_add: i32, rng: &mut u64) -> bool {
        let roll = next_int(rng, self.max_temper.max(1));
        if roll < self.temper {
            return true;
        }
        self.temper = (self.temper + temper_add).clamp(0, self.max_temper);
        false
    }

    /// Vanilla `Wolf.actuallyHurt` with `wolf_armor`:
    /// absorbs all non-bypass damage into armor durability (`64` max damage).
    /// Returns `(damage_to_wolf, armor_broke, crack_level)`.
    pub fn absorb_wolf_armor_damage(&mut self, dmg: f32, bypasses_wolf_armor: bool) -> (f32, bool, ArmorCrackLevel) {
        if self.body_armor.is_empty() || bypasses_wolf_armor {
            return (dmg, false, ArmorCrackLevel::None);
        }
        let max_d = rine_data::get()
            .items
            .get(self.body_armor.item)
            .map_or(64, |i| i.max_damage.max(1)) as u16;
        let wear = dmg.ceil().max(1.0) as u16;
        let next = self.body_armor.damage.saturating_add(wear);
        if next >= max_d {
            self.body_armor = Stack::EMPTY;
            return (0.0, true, ArmorCrackLevel::High);
        }
        self.body_armor.damage = next;
        let rem_frac = f32::from(max_d - next) / f32::from(max_d);
        let crack = if rem_frac < 0.25 {
            ArmorCrackLevel::High
        } else if rem_frac < 0.5 {
            ArmorCrackLevel::Medium
        } else if rem_frac < 0.75 {
            ArmorCrackLevel::Low
        } else {
            ArmorCrackLevel::None
        };
        (0.0, false, crack)
    }

    /// Vanilla `Wolf.mobInteract` repair with `armadillo_scute` (`-8` damage).
    pub fn repair_wolf_armor(&mut self) -> bool {
        if self.body_armor.is_empty() || self.body_armor.damage == 0 {
            return false;
        }
        self.body_armor.damage = self.body_armor.damage.saturating_sub(8);
        true
    }

    /// Attaches a chest to a Donkey/Mule (15 slots) or Llama (`strength * 3` slots).
    pub fn equip_chest(&mut self, is_llama: bool) -> bool {
        if self.has_chest {
            return false;
        }
        let slots = if is_llama {
            usize::from(self.llama_strength.clamp(1, 5)) * 3
        } else {
            15
        };
        self.has_chest = true;
        self.chest_slots = vec![Stack::EMPTY; slots];
        true
    }

    /// Equips a 16-color `*_harness` onto a `happy_ghast`.
    pub fn equip_harness(&mut self, stack: &Stack) -> bool {
        let Some(color) = harness_color_of_item(stack.item) else {
            return false;
        };
        if !self.body_armor.is_empty() {
            return false;
        }
        self.body_armor = stack.with_count(1);
        self.harness_color = Some(color);
        true
    }

    /// Equips a 16-color `*_carpet` onto a `llama`/`trader_llama`.
    pub fn equip_carpet(&mut self, stack: &Stack) -> bool {
        let Some(color) = carpet_color_of_item(stack.item) else {
            return false;
        };
        if !self.body_armor.is_empty() {
            return false;
        }
        self.body_armor = stack.with_count(1);
        self.llama_carpet_color = Some(color);
        true
    }

    /// Equips a saddle onto a rideable mob (`pig`, `strider`, `horse`, `donkey`, `mule`, `camel`, `nautilus`).
    pub fn equip_saddle(&mut self, stack: &Stack) -> bool {
        if !self.saddle.is_empty() || stack.is_empty() {
            return false;
        }
        self.saddle = stack.with_count(1);
        true
    }

    /// Vanilla 26.3 shearing equipment (`Mob.attemptToShearEquipment`):
    /// removes `body_armor` (`wolf_armor` / `harness` / `carpet`) or `saddle`, returning the sheared stack.
    pub fn shear_equipment(&mut self) -> Option<Stack> {
        if !self.body_armor.is_empty() {
            self.harness_color = None;
            self.llama_carpet_color = None;
            return Some(std::mem::replace(&mut self.body_armor, Stack::EMPTY));
        }
        if !self.saddle.is_empty() {
            return Some(std::mem::replace(&mut self.saddle, Stack::EMPTY));
        }
        None
    }

    /// Adds a trusted player UUID (`Fox` keeps up to 2 trusted UUIDs).
    pub fn add_trusted(&mut self, uuid: Uuid) {
        if !self.trusted_uuids.contains(&uuid) {
            if self.trusted_uuids.len() >= 2 {
                self.trusted_uuids.remove(0);
            }
            self.trusted_uuids.push(uuid);
        }
    }

    /// Toggles Vanilla 26.3 `AgeLocked` via `golden_dandelion` on a baby mob.
    #[inline]
    pub fn toggle_age_locked(&mut self) -> bool {
        self.age_locked = !self.age_locked;
        self.age_locked
    }

    /// Feeds a flower to a brown `mooshroom`, storing its suspicious stew effect.
    pub fn feed_mooshroom_flower(&mut self, item_id: u32) -> bool {
        if self.mooshroom_stew_effect.is_some() {
            return false;
        }
        let Some(info) = rine_data::get().items.get(item_id) else {
            return false;
        };
        let short = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
        let eff = match short {
            "dandelion" | "blue_orchid" => Some(("minecraft:saturation", 7)),
            "poppy" | "torchflower" => Some(("minecraft:night_vision", 100)),
            "allium" => Some(("minecraft:fire_resistance", 80)),
            "azure_bluet" => Some(("minecraft:blindness", 160)),
            "red_tulip" | "orange_tulip" | "white_tulip" | "pink_tulip" => Some(("minecraft:weakness", 180)),
            "oxeye_daisy" => Some(("minecraft:regeneration", 160)),
            "cornflower" => Some(("minecraft:jump_boost", 120)),
            "lily_of_the_valley" => Some(("minecraft:poison", 240)),
            "wither_rose" => Some(("minecraft:wither", 160)),
            "open_eyeblossom" => Some(("minecraft:blindness", 220)),
            "closed_eyeblossom" => Some(("minecraft:nausea", 140)),
            _ => None,
        };
        if let Some(e) = eff {
            self.mooshroom_stew_effect = Some(e);
            true
        } else {
            false
        }
    }

    /// Milks a brown `mooshroom` with a bowl: returns `suspicious_stew` carrying the flower's effect if fed.
    pub fn take_mooshroom_stew(&mut self) -> Option<Stack> {
        let (eff_id, dur) = self.mooshroom_stew_effect.take()?;
        let item_id = rine_data::get().items.by_name("suspicious_stew")?.id;
        let mut st = Stack::new(item_id, 1);
        if let Some(cid) = rine_data::get()
            .registries
            .reg("minecraft:data_component_type")
            .id("minecraft:suspicious_stew_effects")
        {
            let mut entry = Tag::compound();
            entry.put("id", Tag::String(eff_id.to_string()));
            entry.put("duration", Tag::Int(dur));
            st.set_component_nbt(cid, Tag::List(vec![entry]));
        }
        Some(st)
    }

    /// Starts the Vanilla 6-second (120-tick) Piglin gold admiring cycle.
    pub fn start_piglin_admire(&mut self) -> bool {
        if self.piglin_admire_ticks > 0 {
            return false;
        }
        self.piglin_admire_ticks = 120;
        self.piglin_admire_gold = true;
        true
    }

    /// Advances Piglin admiring timer by 1 tick; returns `Some(barter_drop)` when the 120 ticks complete!
    pub fn tick_piglin_admire(&mut self, rng: &mut u64) -> Option<Stack> {
        if self.piglin_admire_ticks <= 0 {
            return None;
        }
        self.piglin_admire_ticks -= 1;
        if self.piglin_admire_ticks == 0 && self.piglin_admire_gold {
            self.piglin_admire_gold = false;
            return Some(roll_piglin_barter(rng));
        }
        None
    }
}

/// Vanilla 26.3 special breeding outcome between two parents `(name_a, name_b)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialBreedOutcome {
    /// Standard baby of the given entity name (including `horse` + `donkey` -> `"mule"`).
    Baby(&'static str),
    /// Turtle enters `has_egg = true` instead of immediately spawning a baby.
    TurtleGravid,
    /// Frog enters `is_pregnant = true` to lay `frogspawn` on water.
    FrogPregnant,
    /// Sniffer drops a `sniffer_egg` item/block.
    SnifferEgg,
}

/// Resolves special breeding compatibility and outcome for two parent species.
#[inline]
pub fn resolve_breed_pair(name_a: &str, name_b: &str) -> Option<SpecialBreedOutcome> {
    if (name_a == "horse" && name_b == "donkey") || (name_a == "donkey" && name_b == "horse") {
        return Some(SpecialBreedOutcome::Baby("mule"));
    }
    if name_a != name_b {
        return None;
    }
    match name_a {
        "turtle" => Some(SpecialBreedOutcome::TurtleGravid),
        "frog" => Some(SpecialBreedOutcome::FrogPregnant),
        "sniffer" => Some(SpecialBreedOutcome::SnifferEgg),
        "mule" => None, // Mules are sterile in Vanilla!
        _ => Some(SpecialBreedOutcome::Baby(match name_a {
            "horse" => "horse",
            "donkey" => "donkey",
            "llama" => "llama",
            "trader_llama" => "trader_llama",
            "camel" => "camel",
            "nautilus" => "nautilus",
            _ => "",
        })),
    }
}

/// Exact Vanilla 26.3 `gameplay/piglin_bartering` loot table (18 entries, total weight = 459).
pub fn roll_piglin_barter(rng: &mut u64) -> Stack {
    // (item_name, weight, min_count, max_count, special_kind)
    // special_kind: 0=plain, 1=soul_speed_book, 2=soul_speed_boots, 3=fire_res_potion, 4=water_bottle
    const TABLE: [(&str, i32, i32, i32, u8); 18] = [
        ("enchanted_book", 5, 1, 1, 1),
        ("iron_boots", 8, 1, 1, 2),
        ("splash_potion", 8, 1, 1, 3),
        ("potion", 8, 1, 1, 3),
        ("potion", 10, 1, 1, 4),
        ("iron_nugget", 10, 10, 36, 0),
        ("ender_pearl", 10, 2, 4, 0),
        ("string", 20, 3, 9, 0),
        ("quartz", 20, 5, 12, 0),
        ("obsidian", 40, 1, 1, 0),
        ("crying_obsidian", 40, 1, 3, 0),
        ("fire_charge", 40, 1, 1, 0),
        ("leather", 40, 2, 4, 0),
        ("soul_sand", 40, 2, 8, 0),
        ("nether_brick", 40, 2, 8, 0),
        ("spectral_arrow", 40, 6, 12, 0),
        ("gravel", 40, 8, 16, 0),
        ("blackstone", 40, 8, 16, 0),
    ];
    let mut pick = next_int(rng, 459);
    let mut chosen = TABLE[TABLE.len() - 1];
    for entry in TABLE {
        pick -= entry.1;
        if pick < 0 {
            chosen = entry;
            break;
        }
    }
    let items = &rine_data::get().items;
    let Some(info) = items.by_name(chosen.0) else {
        return Stack::EMPTY;
    };
    let count = if chosen.3 > chosen.2 {
        chosen.2 + next_int(rng, chosen.3 - chosen.2 + 1)
    } else {
        chosen.2
    };
    let mut st = Stack::new(info.id, count);
    let c = components::ids();
    match chosen.4 {
        1 => {
            let lvl = 1 + next_int(rng, 3);
            let mut ench = Tag::compound();
            ench.put("minecraft:soul_speed", Tag::Int(lvl));
            st.set_component_nbt(c.stored_enchantments, ench);
        }
        2 => {
            let lvl = 1 + next_int(rng, 3);
            let mut ench = Tag::compound();
            ench.put("minecraft:soul_speed", Tag::Int(lvl));
            st.set_component_nbt(c.enchantments, ench);
        }
        3 => {
            let mut p = Tag::compound();
            p.put("potion", Tag::String("minecraft:fire_resistance".to_string()));
            st.set_component_nbt(c.potion_contents, p);
        }
        4 => {
            let mut p = Tag::compound();
            p.put("potion", Tag::String("minecraft:water".to_string()));
            st.set_component_nbt(c.potion_contents, p);
        }
        _ => {}
    }
    st
}

const DYE_COLORS: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
    "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];

#[inline]
pub fn harness_color_of_item(item_id: u32) -> Option<u8> {
    let info = rine_data::get().items.get(item_id)?;
    let short = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
    let prefix = short.strip_suffix("_harness")?;
    DYE_COLORS.iter().position(|&c| c == prefix).map(|i| i as u8)
}

#[inline]
pub fn carpet_color_of_item(item_id: u32) -> Option<u8> {
    let info = rine_data::get().items.get(item_id)?;
    let short = info.name.strip_prefix("minecraft:").unwrap_or(&info.name);
    let prefix = short.strip_suffix("_carpet")?;
    DYE_COLORS.iter().position(|&c| c == prefix).map(|i| i as u8)
}
