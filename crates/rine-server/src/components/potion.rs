//! Vanilla 26.3 `MobEffects`, `Potions`, `PotionContents`, `AreaEffectCloud`,
//! and splash/lingering/tipped-arrow status effect mechanics.
//!
//! Uses static LUTs indexed by registry ordinal (`0..40` effects, `0..46`
//! potions) and compact `Copy` `PotionRef` handles so standard potions incur
//! zero heap allocations and zero string comparisons on the tick hot path.

use rine_protocol::nbt::Tag;
use uuid::Uuid;

/// `PotionContents.BASE_POTION_COLOR` (`0xFF385DC6`).
pub const BASE_POTION_COLOR: i32 = -13_083_194;

// Canonical `minecraft:mob_effect` registry indices (`MobEffects.java` / `registries.json`).
#[allow(dead_code)]
pub const EFF_SPEED: u8 = 0;
pub const EFF_SLOWNESS: u8 = 1;
#[allow(dead_code)]
pub const EFF_HASTE: u8 = 2;
#[allow(dead_code)]
pub const EFF_MINING_FATIGUE: u8 = 3;
pub const EFF_STRENGTH: u8 = 4;
pub const EFF_INSTANT_HEALTH: u8 = 5;
pub const EFF_INSTANT_DAMAGE: u8 = 6;
pub const EFF_JUMP_BOOST: u8 = 7;
#[allow(dead_code)]
pub const EFF_NAUSEA: u8 = 8;
pub const EFF_REGENERATION: u8 = 9;
pub const EFF_RESISTANCE: u8 = 10;
pub const EFF_FIRE_RESISTANCE: u8 = 11;
pub const EFF_WATER_BREATHING: u8 = 12;
pub const EFF_INVISIBILITY: u8 = 13;
#[allow(dead_code)]
pub const EFF_BLINDNESS: u8 = 14;
pub const EFF_NIGHT_VISION: u8 = 15;
#[allow(dead_code)]
pub const EFF_HUNGER: u8 = 16;
pub const EFF_WEAKNESS: u8 = 17;
pub const EFF_POISON: u8 = 18;
pub const EFF_WITHER: u8 = 19;
pub const EFF_HEALTH_BOOST: u8 = 20;
#[allow(dead_code)]
pub const EFF_ABSORPTION: u8 = 21;
pub const EFF_SATURATION: u8 = 22;
pub const EFF_GLOWING: u8 = 23;
#[allow(dead_code)]
pub const EFF_LEVITATION: u8 = 24;
pub const EFF_LUCK: u8 = 25;
#[allow(dead_code)]
pub const EFF_UNLUCK: u8 = 26;
pub const EFF_SLOW_FALLING: u8 = 27;
pub const EFF_CONDUIT_POWER: u8 = 28;
#[allow(dead_code)]
pub const EFF_DOLPHINS_GRACE: u8 = 29;
#[allow(dead_code)]
pub const EFF_BAD_OMEN: u8 = 30;
#[allow(dead_code)]
pub const EFF_HERO_OF_THE_VILLAGE: u8 = 31;
#[allow(dead_code)]
pub const EFF_DARKNESS: u8 = 32;
#[allow(dead_code)]
pub const EFF_TRIAL_OMEN: u8 = 33;
#[allow(dead_code)]
pub const EFF_RAID_OMEN: u8 = 34;
pub const EFF_WIND_CHARGED: u8 = 35;
pub const EFF_WEAVING: u8 = 36;
pub const EFF_OOZING: u8 = 37;
pub const EFF_INFESTED: u8 = 38;
pub const EFF_BREATH_OF_THE_NAUTILUS: u8 = 39;

// Canonical `minecraft:potion` registry indices (`Potions.java` / `registries.json`).
pub const POTION_WATER: u16 = 0;
pub const POTION_SLOWNESS: u16 = 16;
pub const POTION_HARMING: u16 = 26;
pub const POTION_POISON: u16 = 28;

#[derive(Clone, Copy, Debug)]
pub struct MobEffectDef {
    pub id: &'static str,
    pub color: i32,
    #[allow(dead_code)]
    pub instant: bool,
}

/// Vanilla 26.3 `MobEffects.java` table in exact `minecraft:mob_effect` registry order.
pub const MOB_EFFECTS: [MobEffectDef; 40] = [
    MobEffectDef { id: "minecraft:speed", color: 3_402_751, instant: false },
    MobEffectDef { id: "minecraft:slowness", color: 9_154_528, instant: false },
    MobEffectDef { id: "minecraft:haste", color: 14_270_531, instant: false },
    MobEffectDef { id: "minecraft:mining_fatigue", color: 4_866_583, instant: false },
    MobEffectDef { id: "minecraft:strength", color: 16_762_624, instant: false },
    MobEffectDef { id: "minecraft:instant_health", color: 16_262_179, instant: true },
    MobEffectDef { id: "minecraft:instant_damage", color: 11_101_546, instant: true },
    MobEffectDef { id: "minecraft:jump_boost", color: 16_646_020, instant: false },
    MobEffectDef { id: "minecraft:nausea", color: 5_578_058, instant: false },
    MobEffectDef { id: "minecraft:regeneration", color: 13_458_603, instant: false },
    MobEffectDef { id: "minecraft:resistance", color: 9_520_880, instant: false },
    MobEffectDef { id: "minecraft:fire_resistance", color: 16_750_848, instant: false },
    MobEffectDef { id: "minecraft:water_breathing", color: 10_017_472, instant: false },
    MobEffectDef { id: "minecraft:invisibility", color: 16_185_078, instant: false },
    MobEffectDef { id: "minecraft:blindness", color: 2_039_587, instant: false },
    MobEffectDef { id: "minecraft:night_vision", color: 12_779_366, instant: false },
    MobEffectDef { id: "minecraft:hunger", color: 5_797_459, instant: false },
    MobEffectDef { id: "minecraft:weakness", color: 4_738_376, instant: false },
    MobEffectDef { id: "minecraft:poison", color: 8_889_187, instant: false },
    MobEffectDef { id: "minecraft:wither", color: 7_561_558, instant: false },
    MobEffectDef { id: "minecraft:health_boost", color: 16_284_963, instant: false },
    MobEffectDef { id: "minecraft:absorption", color: 2_445_989, instant: false },
    MobEffectDef { id: "minecraft:saturation", color: 16_262_179, instant: true },
    MobEffectDef { id: "minecraft:glowing", color: 9_740_385, instant: false },
    MobEffectDef { id: "minecraft:levitation", color: 13_565_951, instant: false },
    MobEffectDef { id: "minecraft:luck", color: 5_882_118, instant: false },
    MobEffectDef { id: "minecraft:unluck", color: 12_624_973, instant: false },
    MobEffectDef { id: "minecraft:slow_falling", color: 15_978_425, instant: false },
    MobEffectDef { id: "minecraft:conduit_power", color: 1_950_417, instant: false },
    MobEffectDef { id: "minecraft:dolphins_grace", color: 8_954_814, instant: false },
    MobEffectDef { id: "minecraft:bad_omen", color: 745_784, instant: false },
    MobEffectDef { id: "minecraft:hero_of_the_village", color: 4_521_796, instant: false },
    MobEffectDef { id: "minecraft:darkness", color: 2_696_993, instant: false },
    MobEffectDef { id: "minecraft:trial_omen", color: 1_484_454, instant: false },
    MobEffectDef { id: "minecraft:raid_omen", color: 14_565_464, instant: false },
    MobEffectDef { id: "minecraft:wind_charged", color: 12_438_015, instant: false },
    MobEffectDef { id: "minecraft:weaving", color: 7_891_290, instant: false },
    MobEffectDef { id: "minecraft:oozing", color: 10_092_451, instant: false },
    MobEffectDef { id: "minecraft:infested", color: 9_214_860, instant: false },
    MobEffectDef { id: "minecraft:breath_of_the_nautilus", color: 65_518, instant: false },
];

#[inline]
pub fn effect_def(id: u8) -> Option<&'static MobEffectDef> {
    MOB_EFFECTS.get(id as usize)
}

pub fn effect_id_from_str(name: &str) -> Option<u8> {
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    MOB_EFFECTS
        .iter()
        .position(|e| e.id.strip_prefix("minecraft:") == Some(short))
        .map(|i| i as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PotionEffectEntry {
    pub effect: u8,
    pub duration: i32,
    pub amplifier: u8,
}

#[derive(Clone, Copy, Debug)]
pub struct PotionDef {
    pub id: &'static str,
    pub effects: &'static [PotionEffectEntry],
    pub has_instant: bool,
}

const fn pe(effect: u8, duration: i32, amplifier: u8) -> PotionEffectEntry {
    PotionEffectEntry { effect, duration, amplifier }
}

/// Vanilla 26.3 `Potions.java` table in exact `minecraft:potion` registry order.
pub const POTIONS: [PotionDef; 46] = [
    PotionDef { id: "minecraft:water", effects: &[], has_instant: false },
    PotionDef { id: "minecraft:mundane", effects: &[], has_instant: false },
    PotionDef { id: "minecraft:thick", effects: &[], has_instant: false },
    PotionDef { id: "minecraft:awkward", effects: &[], has_instant: false },
    PotionDef { id: "minecraft:night_vision", effects: &[pe(EFF_NIGHT_VISION, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_night_vision", effects: &[pe(EFF_NIGHT_VISION, 9600, 0)], has_instant: false },
    PotionDef { id: "minecraft:invisibility", effects: &[pe(EFF_INVISIBILITY, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_invisibility", effects: &[pe(EFF_INVISIBILITY, 9600, 0)], has_instant: false },
    PotionDef { id: "minecraft:leaping", effects: &[pe(EFF_JUMP_BOOST, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_leaping", effects: &[pe(EFF_JUMP_BOOST, 9600, 0)], has_instant: false },
    PotionDef { id: "minecraft:strong_leaping", effects: &[pe(EFF_JUMP_BOOST, 1800, 1)], has_instant: false },
    PotionDef { id: "minecraft:fire_resistance", effects: &[pe(EFF_FIRE_RESISTANCE, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_fire_resistance", effects: &[pe(EFF_FIRE_RESISTANCE, 9600, 0)], has_instant: false },
    PotionDef { id: "minecraft:swiftness", effects: &[pe(EFF_SPEED, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_swiftness", effects: &[pe(EFF_SPEED, 9600, 0)], has_instant: false },
    PotionDef { id: "minecraft:strong_swiftness", effects: &[pe(EFF_SPEED, 1800, 1)], has_instant: false },
    PotionDef { id: "minecraft:slowness", effects: &[pe(EFF_SLOWNESS, 1800, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_slowness", effects: &[pe(EFF_SLOWNESS, 4800, 0)], has_instant: false },
    PotionDef { id: "minecraft:strong_slowness", effects: &[pe(EFF_SLOWNESS, 400, 3)], has_instant: false },
    PotionDef { id: "minecraft:turtle_master", effects: &[pe(EFF_SLOWNESS, 400, 3), pe(EFF_RESISTANCE, 400, 2)], has_instant: false },
    PotionDef { id: "minecraft:long_turtle_master", effects: &[pe(EFF_SLOWNESS, 800, 3), pe(EFF_RESISTANCE, 800, 2)], has_instant: false },
    PotionDef { id: "minecraft:strong_turtle_master", effects: &[pe(EFF_SLOWNESS, 400, 5), pe(EFF_RESISTANCE, 400, 3)], has_instant: false },
    PotionDef { id: "minecraft:water_breathing", effects: &[pe(EFF_WATER_BREATHING, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_water_breathing", effects: &[pe(EFF_WATER_BREATHING, 9600, 0)], has_instant: false },
    PotionDef { id: "minecraft:healing", effects: &[pe(EFF_INSTANT_HEALTH, 1, 0)], has_instant: true },
    PotionDef { id: "minecraft:strong_healing", effects: &[pe(EFF_INSTANT_HEALTH, 1, 1)], has_instant: true },
    PotionDef { id: "minecraft:harming", effects: &[pe(EFF_INSTANT_DAMAGE, 1, 0)], has_instant: true },
    PotionDef { id: "minecraft:strong_harming", effects: &[pe(EFF_INSTANT_DAMAGE, 1, 1)], has_instant: true },
    PotionDef { id: "minecraft:poison", effects: &[pe(EFF_POISON, 900, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_poison", effects: &[pe(EFF_POISON, 1800, 0)], has_instant: false },
    PotionDef { id: "minecraft:strong_poison", effects: &[pe(EFF_POISON, 432, 1)], has_instant: false },
    PotionDef { id: "minecraft:regeneration", effects: &[pe(EFF_REGENERATION, 900, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_regeneration", effects: &[pe(EFF_REGENERATION, 1800, 0)], has_instant: false },
    PotionDef { id: "minecraft:strong_regeneration", effects: &[pe(EFF_REGENERATION, 450, 1)], has_instant: false },
    PotionDef { id: "minecraft:strength", effects: &[pe(EFF_STRENGTH, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_strength", effects: &[pe(EFF_STRENGTH, 9600, 0)], has_instant: false },
    PotionDef { id: "minecraft:strong_strength", effects: &[pe(EFF_STRENGTH, 1800, 1)], has_instant: false },
    PotionDef { id: "minecraft:weakness", effects: &[pe(EFF_WEAKNESS, 1800, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_weakness", effects: &[pe(EFF_WEAKNESS, 4800, 0)], has_instant: false },
    PotionDef { id: "minecraft:luck", effects: &[pe(EFF_LUCK, 6000, 0)], has_instant: false },
    PotionDef { id: "minecraft:slow_falling", effects: &[pe(EFF_SLOW_FALLING, 1800, 0)], has_instant: false },
    PotionDef { id: "minecraft:long_slow_falling", effects: &[pe(EFF_SLOW_FALLING, 4800, 0)], has_instant: false },
    PotionDef { id: "minecraft:wind_charged", effects: &[pe(EFF_WIND_CHARGED, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:weaving", effects: &[pe(EFF_WEAVING, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:oozing", effects: &[pe(EFF_OOZING, 3600, 0)], has_instant: false },
    PotionDef { id: "minecraft:infested", effects: &[pe(EFF_INFESTED, 3600, 0)], has_instant: false },
];

#[inline]
pub fn potion_def(id: u16) -> Option<&'static PotionDef> {
    POTIONS.get(id as usize)
}

pub fn potion_id_from_str(name: &str) -> Option<u16> {
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    POTIONS
        .iter()
        .position(|p| p.id.strip_prefix("minecraft:") == Some(short))
        .map(|i| i as u16)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CustomEffectEntry {
    pub effect: u8,
    pub duration: i32,
    pub amplifier: u8,
    pub ambient: bool,
    pub show_particles: bool,
    pub show_icon: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedEffect {
    pub effect: u8,
    pub duration: i32,
    pub amplifier: u8,
    pub ambient: bool,
    pub visible: bool,
    pub show_icon: bool,
}

/// Vanilla `MobEffectInstance.withScaledDuration`: preserves `-1` and `0`,
/// otherwise `max(floor(duration * scale), 1)`.
#[inline]
pub fn scale_duration(duration: i32, scale: f32) -> i32 {
    if duration == -1 || duration == 0 {
        duration
    } else {
        ((duration as f32 * scale).floor() as i32).max(1)
    }
}

/// Vanilla `PotionContents` component value.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PotionContentsData {
    pub potion: Option<u16>,
    pub custom_color: Option<i32>,
    pub custom_effects: Vec<CustomEffectEntry>,
    pub custom_name: Option<String>,
}

impl PotionContentsData {
    #[allow(dead_code)]
    pub fn from_potion(potion_id: u16) -> Self {
        Self {
            potion: Some(potion_id),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        }
    }

    pub fn from_nbt_and_scale(item_id: u32, contents_tag: Option<&Tag>, scale_tag: Option<&Tag>) -> (Self, f32) {
        let default_scale = default_duration_scale(item_id);
        let scale = scale_tag.and_then(|t| t.as_float()).unwrap_or(default_scale);
        let contents = contents_tag.map(Self::from_nbt).unwrap_or_default();
        (contents, scale)
    }

    pub fn from_nbt(tag: &Tag) -> Self {
        match tag {
            Tag::String(s) => Self {
                potion: potion_id_from_str(s),
                ..Self::default()
            },
            Tag::Compound(_) => {
                let potion = tag.get_str("potion").and_then(potion_id_from_str);
                let custom_color = tag.get("custom_color").and_then(Tag::as_int);
                let custom_name = tag.get_str("custom_name").map(str::to_string);
                let mut custom_effects = Vec::new();
                if let Some(Tag::List(list)) = tag.get("custom_effects") {
                    for e in list {
                        let Some(eid) = e.get_str("id").and_then(effect_id_from_str) else { continue };
                        let duration = e.get_int_or("duration", 0);
                        let amplifier = e.get_int_or("amplifier", 0).clamp(0, 255) as u8;
                        let ambient = e.get_bool_or("ambient", false);
                        let show_particles = e.get_bool_or("show_particles", true);
                        let show_icon = e.get_bool_or("show_icon", show_particles);
                        custom_effects.push(CustomEffectEntry {
                            effect: eid,
                            duration,
                            amplifier,
                            ambient,
                            show_particles,
                            show_icon,
                        });
                    }
                }
                Self {
                    potion,
                    custom_color,
                    custom_effects,
                    custom_name,
                }
            }
            _ => Self::default(),
        }
    }

    pub fn to_nbt(&self) -> Tag {
        let mut fields = Vec::new();
        if let Some(pid) = self.potion {
            if let Some(def) = potion_def(pid) {
                fields.push(("potion".to_string(), Tag::String(def.id.to_string())));
            }
        }
        if let Some(col) = self.custom_color {
            fields.push(("custom_color".to_string(), Tag::Int(col)));
        }
        if !self.custom_effects.is_empty() {
            let mut list = Vec::with_capacity(self.custom_effects.len());
            for e in &self.custom_effects {
                if let Some(edef) = effect_def(e.effect) {
                    let mut ef = Tag::compound()
                        .with("id", Tag::String(edef.id.to_string()))
                        .with("duration", Tag::Int(e.duration));
                    if e.amplifier != 0 {
                        ef.put("amplifier", Tag::Byte(e.amplifier as i8));
                    }
                    if e.ambient {
                        ef.put("ambient", Tag::bool(true));
                    }
                    if !e.show_particles {
                        ef.put("show_particles", Tag::bool(false));
                    }
                    if e.show_icon != e.show_particles {
                        ef.put("show_icon", Tag::bool(e.show_icon));
                    }
                    list.push(ef);
                }
            }
            fields.push(("custom_effects".to_string(), Tag::List(list)));
        }
        if let Some(name) = &self.custom_name {
            fields.push(("custom_name".to_string(), Tag::String(name.clone())));
        }
        Tag::Compound(fields)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.potion.is_none()
            && self.custom_color.is_none()
            && self.custom_effects.is_empty()
            && self.custom_name.is_none()
    }

    /// `PotionContents.is(PotionTags.DOUSES_FIRE / HURTS_WATER_SENSITIVE_ENTITIES / ...)`
    /// (`isPotionWithoutCustomEffects` and `potion == minecraft:water`).
    #[inline]
    pub fn is_water_tag(&self) -> bool {
        self.potion == Some(POTION_WATER) && self.custom_effects.is_empty()
    }

    #[inline]
    pub fn has_effects(&self) -> bool {
        !self.custom_effects.is_empty()
            || self.potion.and_then(potion_def).is_some_and(|p| !p.effects.is_empty())
    }

    /// `potion.potion().isPresent() && potion.potion().get().value().hasInstantEffects()`.
    #[inline]
    pub fn has_instant_effects(&self) -> bool {
        self.potion.and_then(potion_def).is_some_and(|p| p.has_instant)
    }

    /// `PotionContents.getColor()`: `custom_color` or weighted average of visible
    /// effect colors by `amplifier + 1`, defaulting to `BASE_POTION_COLOR`.
    pub fn color(&self) -> i32 {
        if let Some(c) = self.custom_color {
            return c;
        }
        let mut red: i64 = 0;
        let mut green: i64 = 0;
        let mut blue: i64 = 0;
        let mut total_weight: i64 = 0;
        if let Some(def) = self.potion.and_then(potion_def) {
            for e in def.effects {
                if let Some(ed) = effect_def(e.effect) {
                    let w = (e.amplifier as i64) + 1;
                    red += w * ((ed.color >> 16) & 0xFF) as i64;
                    green += w * ((ed.color >> 8) & 0xFF) as i64;
                    blue += w * (ed.color & 0xFF) as i64;
                    total_weight += w;
                }
            }
        }
        for e in &self.custom_effects {
            if e.show_particles {
                if let Some(ed) = effect_def(e.effect) {
                    let w = (e.amplifier as i64) + 1;
                    red += w * ((ed.color >> 16) & 0xFF) as i64;
                    green += w * ((ed.color >> 8) & 0xFF) as i64;
                    blue += w * (ed.color & 0xFF) as i64;
                    total_weight += w;
                }
            }
        }
        if total_weight == 0 {
            BASE_POTION_COLOR
        } else {
            let r = ((red / total_weight) & 0xFF) as i32;
            let g = ((green / total_weight) & 0xFF) as i32;
            let b = ((blue / total_weight) & 0xFF) as i32;
            (0xFF << 24) | (r << 16) | (g << 8) | b
        }
    }

    #[inline]
    pub fn opaque_color(&self) -> i32 {
        self.color() | (0xFF_u32 << 24) as i32
    }

    pub fn for_each_scaled(&self, duration_scale: f32, mut f: impl FnMut(ResolvedEffect)) {
        if let Some(def) = self.potion.and_then(potion_def) {
            for e in def.effects {
                f(ResolvedEffect {
                    effect: e.effect,
                    duration: scale_duration(e.duration, duration_scale),
                    amplifier: e.amplifier,
                    ambient: false,
                    visible: true,
                    show_icon: true,
                });
            }
        }
        for e in &self.custom_effects {
            f(ResolvedEffect {
                effect: e.effect,
                duration: scale_duration(e.duration, duration_scale),
                amplifier: e.amplifier,
                ambient: e.ambient,
                visible: e.show_particles,
                show_icon: e.show_icon,
            });
        }
    }

    pub fn collect_scaled(&self, duration_scale: f32, out: &mut Vec<ResolvedEffect>) {
        out.clear();
        self.for_each_scaled(duration_scale, |e| out.push(e));
    }
}

/// Vanilla default `DataComponents.POTION_DURATION_SCALE` per item (`Items.java`).
#[inline]
pub fn default_duration_scale(item_id: u32) -> f32 {
    let items = &rine_data::get().items;
    if let Some(it) = items.get(item_id) {
        match it.name.as_str() {
            "minecraft:lingering_potion" => 0.25,
            "minecraft:tipped_arrow" => 0.125,
            _ => 1.0,
        }
    } else {
        1.0
    }
}

/// Compact `Copy` handle for potions carried on projectiles (`SplashPotion`,
/// `LingeringPotion`, `TippedArrow`). Zero allocation for standard potions;
/// custom components live in `Entities::custom_potions` keyed by entity id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PotionRef {
    pub potion_id: u16,
    pub has_custom: bool,
    pub duration_scale_bits: u32,
}

impl Default for PotionRef {
    fn default() -> Self {
        Self {
            potion_id: u16::MAX,
            has_custom: false,
            duration_scale_bits: 1.0_f32.to_bits(),
        }
    }
}

impl PotionRef {
    #[inline]
    pub fn from_potion(potion_id: u16, duration_scale: f32) -> Self {
        Self {
            potion_id,
            has_custom: false,
            duration_scale_bits: duration_scale.to_bits(),
        }
    }

    pub fn from_contents(contents: &PotionContentsData, duration_scale: f32) -> (Self, Option<PotionContentsData>) {
        let has_custom = contents.custom_color.is_some()
            || !contents.custom_effects.is_empty()
            || contents.custom_name.is_some();
        let pref = Self {
            potion_id: contents.potion.unwrap_or(u16::MAX),
            has_custom,
            duration_scale_bits: duration_scale.to_bits(),
        };
        (pref, has_custom.then(|| contents.clone()))
    }

    #[inline]
    pub fn duration_scale(self) -> f32 {
        f32::from_bits(self.duration_scale_bits)
    }

    #[inline]
    pub fn simple_contents(self) -> PotionContentsData {
        PotionContentsData {
            potion: (self.potion_id != u16::MAX).then_some(self.potion_id),
            ..PotionContentsData::default()
        }
    }

    #[inline]
    pub fn resolve<'a>(&self, custom: Option<&'a PotionContentsData>) -> PotionContentsData {
        if self.has_custom {
            if let Some(c) = custom {
                return c.clone();
            }
        }
        self.simple_contents()
    }
}

/// Particle option stored on an `AreaEffectCloud` (`DATA_PARTICLE`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CloudParticle {
    DragonBreath(f32),
    EntityEffect(i32),
}

impl CloudParticle {
    pub fn from_nbt(tag: &Tag) -> Option<Self> {
        let ty = tag.get_str("type")?;
        let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
        match short {
            "dragon_breath" => Some(Self::DragonBreath(tag.get("power").and_then(Tag::as_float).unwrap_or(1.0))),
            "entity_effect" => Some(Self::EntityEffect(tag.get("color").and_then(Tag::as_int).unwrap_or(-1))),
            _ => None,
        }
    }

    pub fn to_nbt(self) -> Tag {
        match self {
            Self::DragonBreath(p) => Tag::compound()
                .with("type", Tag::String("minecraft:dragon_breath".into()))
                .with("power", Tag::Float(p)),
            Self::EntityEffect(c) => Tag::compound()
                .with("type", Tag::String("minecraft:entity_effect".into()))
                .with("color", Tag::Int(c)),
        }
    }
}

/// Pulse emitted every 5 ticks by an active non-waiting `AreaEffectCloud`.
#[derive(Clone, Copy, Debug)]
pub struct AreaCloudPulse {
    pub eid: i32,
    pub pos: [f64; 3],
    pub radius: f32,
}

/// Full vanilla `AreaEffectCloud` entity state.
#[derive(Clone, Debug)]
pub struct AreaEffectCloudState {
    pub radius: f32,
    pub radius_per_tick: f32,
    pub radius_on_use: f32,
    pub duration: i32,
    pub duration_on_use: i32,
    pub wait_time: i32,
    pub reapplication_delay: i32,
    pub duration_scale: f32,
    pub potion: PotionContentsData,
    pub custom_particle: Option<CloudParticle>,
    pub owner_eid: i32,
    pub owner_uuid: Option<Uuid>,
    /// `(victim_eid, ready_at_age)` for `reapplicationDelay` tracking.
    pub victims: Vec<(i32, i32)>,
    pub sent_radius: f32,
    pub sent_waiting: bool,
}

impl Default for AreaEffectCloudState {
    fn default() -> Self {
        Self {
            radius: 3.0,
            radius_per_tick: 0.0,
            radius_on_use: 0.0,
            duration: -1,
            duration_on_use: 0,
            wait_time: 20,
            reapplication_delay: 20,
            duration_scale: 1.0,
            potion: PotionContentsData::default(),
            custom_particle: None,
            owner_eid: 0,
            owner_uuid: None,
            victims: Vec::new(),
            sent_radius: 3.0,
            sent_waiting: false,
        }
    }
}

impl AreaEffectCloudState {
    /// Vanilla `ThrownLingeringPotion.onHitAsPotion` cloud defaults.
    pub fn lingering(potion: PotionContentsData, duration_scale: f32, owner_eid: i32, owner_uuid: Option<Uuid>) -> Self {
        let mut s = Self {
            radius: 3.0,
            radius_on_use: -0.5,
            duration: 600,
            wait_time: 10,
            radius_per_tick: -3.0 / 600.0,
            duration_scale,
            potion,
            owner_eid,
            owner_uuid,
            ..Self::default()
        };
        s.sent_radius = s.radius;
        s
    }

    /// Vanilla `DragonFireball.onHit` cloud defaults.
    pub fn dragon_breath(owner_eid: i32, owner_uuid: Option<Uuid>) -> Self {
        let mut s = Self {
            radius: 3.0,
            duration: 600,
            wait_time: 20,
            radius_per_tick: (7.0 - 3.0) / 600.0,
            duration_scale: 0.25,
            custom_particle: Some(CloudParticle::DragonBreath(1.0)),
            potion: PotionContentsData {
                custom_effects: vec![CustomEffectEntry {
                    effect: EFF_INSTANT_DAMAGE,
                    duration: 1,
                    amplifier: 1,
                    ambient: false,
                    show_particles: true,
                    show_icon: true,
                }],
                ..PotionContentsData::default()
            },
            owner_eid,
            owner_uuid,
            ..Self::default()
        };
        s.sent_radius = s.radius;
        s
    }

    #[inline]
    pub fn effective_particle(&self) -> CloudParticle {
        self.custom_particle
            .unwrap_or_else(|| CloudParticle::EntityEffect(self.potion.opaque_color()))
    }

    /// Parallel tick matching `AreaEffectCloud.serverTick`.
    /// Returns `(pulse, dirty_radius, dirty_wait)`.
    pub fn step(
        &mut self,
        eid: i32,
        age: i32,
        pos: [f64; 3],
        removed: &mut bool,
    ) -> (Option<AreaCloudPulse>, Option<f32>, Option<bool>) {
        if self.duration != -1 && age - self.wait_time >= self.duration {
            *removed = true;
            return (None, None, None);
        }
        let should_wait = age < self.wait_time;
        let mut dirty_wait = None;
        if should_wait != self.sent_waiting {
            self.sent_waiting = should_wait;
            dirty_wait = Some(should_wait);
        }
        let mut dirty_radius = None;
        let mut pulse = None;
        if !should_wait {
            if self.radius_per_tick != 0.0 {
                let next = self.radius + self.radius_per_tick;
                if next < 0.5 {
                    *removed = true;
                    return (None, None, None);
                }
                self.radius = next.clamp(0.0, 32.0);
                if (self.radius - self.sent_radius).abs() > 1e-6 {
                    self.sent_radius = self.radius;
                    dirty_radius = Some(self.radius);
                }
            }
            if age % 5 == 0 {
                self.victims.retain(|&(_, until)| age < until);
                if !self.potion.has_effects() {
                    self.victims.clear();
                } else {
                    pulse = Some(AreaCloudPulse {
                        eid,
                        pos,
                        radius: self.radius,
                    });
                }
            }
        }
        (pulse, dirty_radius, dirty_wait)
    }

    #[inline]
    pub fn is_victim(&self, target_eid: i32) -> bool {
        self.victims.iter().any(|&(id, _)| id == target_eid)
    }

    /// Records victim cooldown and applies `radiusOnUse` / `durationOnUse`.
    /// Returns `(still_alive, dirty_radius)`.
    pub fn on_apply_victim(&mut self, age: i32, target_eid: i32) -> (bool, Option<f32>) {
        self.victims.push((target_eid, age.saturating_add(self.reapplication_delay)));
        let mut dirty_radius = None;
        if self.radius_on_use != 0.0 {
            let next = self.radius + self.radius_on_use;
            if next < 0.5 {
                return (false, None);
            }
            self.radius = next.clamp(0.0, 32.0);
            if (self.radius - self.sent_radius).abs() > 1e-6 {
                self.sent_radius = self.radius;
                dirty_radius = Some(self.radius);
            }
        }
        if self.duration_on_use != 0 && self.duration != -1 {
            self.duration += self.duration_on_use;
            if self.duration <= 0 {
                return (false, dirty_radius);
            }
        }
        (true, dirty_radius)
    }

    pub fn load_nbt(&mut self, t: &Tag, age: &mut i32) {
        *age = t.get_int_or("Age", 0);
        self.duration = t.get_int_or("Duration", -1);
        self.wait_time = t.get_int_or("WaitTime", 20);
        self.reapplication_delay = t.get_int_or("ReapplicationDelay", 20);
        self.duration_on_use = t.get_int_or("DurationOnUse", 0);
        self.radius_on_use = t.get("RadiusOnUse").and_then(Tag::as_float).unwrap_or(0.0);
        self.radius_per_tick = t.get("RadiusPerTick").and_then(Tag::as_float).unwrap_or(0.0);
        self.radius = t.get("Radius").and_then(Tag::as_float).unwrap_or(3.0).clamp(0.0, 32.0);
        self.owner_uuid = t.get_uuid("Owner");
        self.custom_particle = t.get("custom_particle").and_then(CloudParticle::from_nbt);
        self.potion = t.get("potion_contents").map(PotionContentsData::from_nbt).unwrap_or_default();
        self.duration_scale = t.get("potion_duration_scale").and_then(Tag::as_float).unwrap_or(1.0);
        self.sent_radius = self.radius;
        self.sent_waiting = *age < self.wait_time;
    }

    pub fn save_nbt(&self, c: &mut Vec<(String, Tag)>, age: i32) {
        c.push(("Age".to_string(), Tag::Int(age)));
        c.push(("Duration".to_string(), Tag::Int(self.duration)));
        c.push(("WaitTime".to_string(), Tag::Int(self.wait_time)));
        c.push(("ReapplicationDelay".to_string(), Tag::Int(self.reapplication_delay)));
        c.push(("DurationOnUse".to_string(), Tag::Int(self.duration_on_use)));
        c.push(("RadiusOnUse".to_string(), Tag::Float(self.radius_on_use)));
        c.push(("RadiusPerTick".to_string(), Tag::Float(self.radius_per_tick)));
        c.push(("Radius".to_string(), Tag::Float(self.radius)));
        if let Some(cp) = self.custom_particle {
            c.push(("custom_particle".to_string(), cp.to_nbt()));
        }
        if let Some(u) = self.owner_uuid {
            let b = u.as_bytes();
            c.push((
                "Owner".to_string(),
                Tag::IntArray(vec![
                    i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
                    i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
                    i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
                    i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
                ]),
            ));
        }
        if !self.potion.is_empty() {
            c.push(("potion_contents".to_string(), self.potion.to_nbt()));
        }
        if (self.duration_scale - 1.0).abs() > 1e-6 {
            c.push(("potion_duration_scale".to_string(), Tag::Float(self.duration_scale)));
        }
    }
}

/// Vanilla `LivingEntity.canBeAffected` + subclass overrides.
#[inline]
pub fn can_mob_be_affected(mob_name: &str, is_undead: bool, effect: u8) -> bool {
    if mob_name == "silverfish" && effect == EFF_INFESTED {
        return false;
    }
    if mob_name == "slime" && effect == EFF_OOZING {
        return false;
    }
    if is_undead && mob_name != "giant" && (effect == EFF_POISON || effect == EFF_REGENERATION) {
        return false;
    }
    if (mob_name == "spider" || mob_name == "cave_spider") && effect == EFF_POISON {
        return false;
    }
    // Vanilla `WitherBoss.addEffect`: Wither is immune to all status effects.
    if mob_name == "wither" {
        return false;
    }
    if mob_name == "wither_skeleton" && effect == EFF_WITHER {
        return false;
    }
    if mob_name == "parched" && effect == EFF_WEAKNESS {
        return false;
    }
    if (mob_name == "nautilus" || mob_name == "zombie_nautilus") && effect == EFF_POISON {
        return false;
    }
    true
}

/// Result of `HealOrHarmMobEffect.applyInstantaneousEffect` / `applyEffectTick`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HealOrHarm {
    Heal(f32),
    Hurt(f32),
}

/// Vanilla `HealOrHarmMobEffect.applyInstantaneousEffect`:
/// `(int)(scale * (4 << amp) + 0.5)` heal when `is_harm == is_undead`,
/// else `(int)(scale * (6 << amp) + 0.5)` magic damage.
#[inline]
pub fn heal_or_harm(is_harm: bool, is_undead: bool, amplifier: u8, scale: f64) -> HealOrHarm {
    let shift = amplifier.min(27) as u32;
    if is_harm == is_undead {
        let amt = ((scale * ((4i32 << shift) as f64) + 0.5) as i32).max(0) as f32;
        HealOrHarm::Heal(amt)
    } else {
        let amt = ((scale * ((6i32 << shift) as f64) + 0.5) as i32).max(0) as f32;
        HealOrHarm::Hurt(amt)
    }
}

/// Vanilla `ThrownSplashPotion.onHitAsPotion` duration scaling (`endsWithin(20)` filter).
#[inline]
pub fn scale_splash_duration(duration: i32, dist_scale: f64, duration_scale: f32) -> Option<i32> {
    if duration == -1 {
        return Some(-1);
    }
    let scaled = if duration == 0 {
        0
    } else {
        (dist_scale * duration as f64 * duration_scale as f64 + 0.5) as i32
    };
    if scaled <= 20 { None } else { Some(scaled) }
}

/// Vanilla `AABB.distanceToSqr(AABB)` (squared distance from closest point on `a` to `b`).
#[inline]
pub fn aabb_distance_sq(a: [f64; 6], b: [f64; 6]) -> f64 {
    let axis = |amin: f64, amax: f64, bmin: f64, bmax: f64| -> f64 {
        if bmax < amin {
            amin - bmax
        } else if bmin > amax {
            bmin - amax
        } else {
            0.0
        }
    };
    let dx = axis(a[0], a[3], b[0], b[3]);
    let dy = axis(a[1], a[4], b[1], b[4]);
    let dz = axis(a[2], a[5], b[2], b[5]);
    dx * dx + dy * dy + dz * dz
}

#[inline]
pub fn aabb_intersects(a: [f64; 6], b: [f64; 6]) -> bool {
    a[0] < b[3] && a[3] > b[0] && a[1] < b[4] && a[4] > b[1] && a[2] < b[5] && a[5] > b[2]
}

#[derive(Clone, Copy, Debug)]
pub struct ActiveMobEffect {
    pub effect: u8,
    pub dur: i32,
    pub amp: u8,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct MobEffectTickOut {
    pub heal: f32,
    pub poison: bool,
    pub wither: bool,
}

/// Compact per-mob status effect container (`Option<Box<MobActiveEffects>>` on `MobState`).
#[derive(Clone, Debug, Default)]
pub struct MobActiveEffects {
    pub list: Vec<ActiveMobEffect>,
}

impl MobActiveEffects {
    pub fn add(&mut self, effect: u8, dur: i32, amp: u8) -> bool {
        if let Some(cur) = self.list.iter_mut().find(|e| e.effect == effect) {
            if amp > cur.amp {
                cur.amp = amp;
                cur.dur = dur;
                true
            } else if amp == cur.amp && cur.dur != -1 && (cur.dur < dur || dur == -1) {
                cur.dur = dur;
                true
            } else {
                false
            }
        } else {
            self.list.push(ActiveMobEffect { effect, dur, amp });
            true
        }
    }

    #[inline]
    pub fn amp_of(&self, effect: u8) -> Option<u8> {
        self.list.iter().find(|e| e.effect == effect).map(|e| e.amp)
    }

    #[inline]
    pub fn speed_multiplier(&self) -> f32 {
        let mut m = 1.0_f32;
        for e in &self.list {
            if e.effect == EFF_SPEED {
                m *= 1.0 + 0.2 * (e.amp as f32 + 1.0);
            } else if e.effect == EFF_SLOWNESS {
                m *= (1.0 - 0.15 * (e.amp as f32 + 1.0)).max(0.0);
            }
        }
        m
    }

    #[inline]
    pub fn attack_damage_delta(&self) -> f32 {
        let mut d = 0.0_f32;
        for e in &self.list {
            if e.effect == EFF_STRENGTH {
                d += 3.0 * (e.amp as f32 + 1.0);
            } else if e.effect == EFF_WEAKNESS {
                d -= 4.0 * (e.amp as f32 + 1.0);
            }
        }
        d
    }

    #[inline]
    pub fn resistance_multiplier(&self) -> f32 {
        if let Some(amp) = self.amp_of(EFF_RESISTANCE) {
            let level = (amp as i32 + 1) * 5;
            ((25 - level).max(0) as f32) / 25.0
        } else {
            1.0
        }
    }

    #[inline]
    pub fn fire_resistance(&self) -> bool {
        self.amp_of(EFF_FIRE_RESISTANCE).is_some()
    }

    #[inline]
    pub fn water_breathing(&self) -> bool {
        self.amp_of(EFF_WATER_BREATHING).is_some()
            || self.amp_of(EFF_CONDUIT_POWER).is_some()
            || self.amp_of(EFF_BREATH_OF_THE_NAUTILUS).is_some()
    }

    #[inline]
    pub fn slow_falling(&self) -> bool {
        self.amp_of(EFF_SLOW_FALLING).is_some()
    }

    #[inline]
    pub fn invisible(&self) -> bool {
        self.amp_of(EFF_INVISIBILITY).is_some()
    }

    #[inline]
    pub fn glowing(&self) -> bool {
        self.amp_of(EFF_GLOWING).is_some()
    }

    pub fn tick(&mut self, tick_num: i32) -> MobEffectTickOut {
        let mut out = MobEffectTickOut::default();
        self.list.retain_mut(|e| {
            let tc = if e.dur < 0 { tick_num } else { e.dur };
            let amp = (e.amp as u32).min(31);
            match e.effect {
                EFF_REGENERATION => {
                    let iv = 50i32 >> amp;
                    if iv <= 0 || tc % iv == 0 {
                        out.heal += 1.0;
                    }
                }
                EFF_POISON => {
                    let iv = 25i32 >> amp;
                    if iv <= 0 || tc % iv == 0 {
                        out.poison = true;
                    }
                }
                EFF_WITHER => {
                    let iv = 40i32 >> amp;
                    if iv <= 0 || tc % iv == 0 {
                        out.wither = true;
                    }
                }
                _ => {}
            }
            if e.dur < 0 {
                return true;
            }
            e.dur -= 1;
            e.dur > 0
        });
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_indices_and_colors_match_vanilla() {
        rine_data::init();
        let regs = &rine_data::get().registries;
        let me = regs.find("minecraft:mob_effect").unwrap();
        assert_eq!(me.entries.len(), MOB_EFFECTS.len());
        for (idx, def) in MOB_EFFECTS.iter().enumerate() {
            assert_eq!(me.id(def.id), Some(idx as u32), "mob_effect mismatch for {}", def.id);
        }
        let pr = regs.find("minecraft:potion").unwrap();
        assert_eq!(pr.entries.len(), POTIONS.len());
        for (idx, def) in POTIONS.iter().enumerate() {
            assert_eq!(pr.id(def.id), Some(idx as u32), "potion mismatch for {}", def.id);
        }

        // Water has no visible effects -> BASE_POTION_COLOR (-13083194)
        let water = PotionContentsData::from_potion(POTION_WATER);
        assert_eq!(water.color(), BASE_POTION_COLOR);
        assert!(water.is_water_tag());
        assert!(!water.has_effects());

        // Turtle master: slowness amp=3 (weight 4) + resistance amp=2 (weight 3)
        let tm_id = potion_id_from_str("turtle_master").unwrap();
        let tm = PotionContentsData::from_potion(tm_id);
        assert!(tm.has_effects());
        assert!(!tm.is_water_tag());
        let expected_r = (4 * ((9_154_528 >> 16) & 0xFF) + 3 * ((9_520_880 >> 16) & 0xFF)) / 7;
        let expected_g = (4 * ((9_154_528 >> 8) & 0xFF) + 3 * ((9_520_880 >> 8) & 0xFF)) / 7;
        let expected_b = (4 * (9_154_528 & 0xFF) + 3 * (9_520_880 & 0xFF)) / 7;
        let expected = (0xFF << 24) | (expected_r << 16) | (expected_g << 8) | expected_b;
        assert_eq!(tm.color(), expected);

        // Hidden custom effect does not change color; custom_color overrides everything
        let mut custom = PotionContentsData {
            custom_effects: vec![CustomEffectEntry {
                effect: EFF_POISON,
                duration: 200,
                amplifier: 0,
                ambient: false,
                show_particles: false,
                show_icon: true,
            }],
            ..PotionContentsData::default()
        };
        assert_eq!(custom.color(), BASE_POTION_COLOR);
        custom.custom_color = Some(0x112233);
        assert_eq!(custom.color(), 0x112233);
    }

    #[test]
    fn duration_scaling_and_splash_cutoff() {
        assert_eq!(scale_duration(-1, 0.25), -1);
        assert_eq!(scale_duration(0, 0.25), 0);
        assert_eq!(scale_duration(1, 0.125), 1);
        assert_eq!(scale_duration(3600, 0.25), 900);
        assert_eq!(scale_duration(3600, 0.125), 450);

        // Vanilla endsWithin(20): scaled <= 20 is discarded
        assert_eq!(scale_splash_duration(900, 0.02, 1.0), None);
        assert_eq!(scale_splash_duration(900, 0.022, 1.0), None);
        assert_eq!(scale_splash_duration(900, 0.05, 1.0), Some(45));
        assert_eq!(scale_splash_duration(-1, 0.01, 1.0), Some(-1));
    }

    #[test]
    fn heal_or_harm_undead_inversion_and_can_be_affected() {
        assert_eq!(heal_or_harm(false, false, 0, 1.0), HealOrHarm::Heal(4.0));
        assert_eq!(heal_or_harm(false, true, 0, 1.0), HealOrHarm::Hurt(6.0));
        assert_eq!(heal_or_harm(true, false, 1, 0.5), HealOrHarm::Hurt(6.0));
        assert_eq!(heal_or_harm(true, true, 1, 0.5), HealOrHarm::Heal(4.0));

        assert!(!can_mob_be_affected("zombie", true, EFF_POISON));
        assert!(!can_mob_be_affected("zombie", true, EFF_REGENERATION));
        assert!(can_mob_be_affected("zombie", true, EFF_WEAKNESS));
        assert!(!can_mob_be_affected("spider", false, EFF_POISON));
        assert!(!can_mob_be_affected("wither_skeleton", true, EFF_WITHER));
        assert!(!can_mob_be_affected("parched", true, EFF_WEAKNESS));
        assert!(!can_mob_be_affected("silverfish", false, EFF_INFESTED));
        assert!(!can_mob_be_affected("slime", false, EFF_OOZING));
    }

    #[test]
    fn area_effect_cloud_step_metadata_and_nbt_roundtrip() {
        rine_data::init();
        let poison_id = potion_id_from_str("poison").unwrap();
        let mut cloud = AreaEffectCloudState::lingering(PotionContentsData::from_potion(poison_id), 0.25, 42, None);
        assert!(matches!(cloud.effective_particle(), CloudParticle::EntityEffect(_)));

        let mut removed = false;
        let (p1, dr1, dw1) = cloud.step(100, 1, [0.0, 64.0, 0.0], &mut removed);
        assert!(p1.is_none() && dr1.is_none());
        assert_eq!(dw1, Some(true));
        assert!(!removed);

        let (p2, dr2, dw2) = cloud.step(100, 10, [0.0, 64.0, 0.0], &mut removed);
        assert!(p2.is_some());
        assert!((cloud.radius - 2.995).abs() < 1e-5);
        assert!(dr2.is_some() && dw2 == Some(false));

        let (alive, rad_dirty) = cloud.on_apply_victim(10, 777);
        assert!(alive);
        assert!(rad_dirty.is_some());
        assert!(cloud.is_victim(777));
        assert!((cloud.radius - 2.495).abs() < 1e-5);

        let mut saved = Vec::new();
        cloud.save_nbt(&mut saved, 10);
        let tag = Tag::Compound(saved);
        let mut loaded = AreaEffectCloudState::default();
        let mut age = 0;
        loaded.load_nbt(&tag, &mut age);
        assert_eq!(age, 10);
        assert_eq!(loaded.duration, 600);
        assert_eq!(loaded.wait_time, 10);
        assert!((loaded.duration_scale - 0.25).abs() < 1e-6);
        assert_eq!(loaded.potion, cloud.potion);
    }
}
