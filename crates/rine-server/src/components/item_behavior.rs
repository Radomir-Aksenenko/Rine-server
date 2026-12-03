//! Vanilla 26.3 item behavior data components: `Consumable`, `FoodProperties`,
//! `UseRemainder`, `UseCooldown`, `DeathProtection`, `BlocksAttacks`, `Equippable`,
//! `Weapon` (shield disable), and `ConsumeEffect` (runtime resolvers + wire codecs).

use super::{ids, ComponentPatch, ItemTemplate, DEFAULT_NBT_BUDGET, MAX_DEPTH};
use bytes::BytesMut;
use rine_protocol::nbt::Tag;
use rine_protocol::{ProtoError, Reader, Writer};

/// Three-state result of inspecting a stack's component patch for a component.
#[derive(Clone, Debug, PartialEq)]
pub enum ComponentOverride<T> {
    /// Component was explicitly removed via `!component`.
    Removed,
    /// Component was overridden with a custom value.
    Custom(T),
    /// Component was not patched; use item's default vanilla LUT behavior.
    Default,
}

/// `FoodProperties` (`minecraft:food`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FoodSpec {
    pub nutrition: i32,
    pub saturation: f32,
    pub can_always_eat: bool,
}

/// `ItemUseAnimation` enum order (vanilla 26.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ConsumeAnim {
    None = 0,
    Eat = 1,
    Drink = 2,
    Block = 3,
    Bow = 4,
    Trident = 5,
    Crossbow = 6,
    Spyglass = 7,
    TootHorn = 8,
    Brush = 9,
    Bundle = 10,
    Spear = 11,
}

const ANIM_NAMES: [&str; 12] = [
    "none", "eat", "drink", "block", "bow", "trident",
    "crossbow", "spyglass", "toot_horn", "brush", "bundle", "spear",
];

impl ConsumeAnim {
    #[inline]
    pub fn from_id(id: i32) -> Self {
        match id {
            1 => Self::Eat,
            2 => Self::Drink,
            3 => Self::Block,
            4 => Self::Bow,
            5 => Self::Trident,
            6 => Self::Crossbow,
            7 => Self::Spyglass,
            8 => Self::TootHorn,
            9 => Self::Brush,
            10 => Self::Bundle,
            11 => Self::Spear,
            _ => Self::None,
        }
    }

    #[inline]
    pub fn from_name(s: &str) -> Self {
        let short = s.strip_prefix("minecraft:").unwrap_or(s);
        ANIM_NAMES
            .iter()
            .position(|&n| n == short)
            .map_or(Self::Eat, |i| Self::from_id(i as i32))
    }

    #[inline]
    pub const fn as_name(self) -> &'static str {
        ANIM_NAMES[self as usize]
    }
}

/// Single `MobEffectInstance` inside `ApplyStatusEffectsConsumeEffect`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MobEffectSpec {
    pub effect_id: u8,
    pub duration: i32,
    pub amplifier: i32,
    pub ambient: bool,
    pub show_particles: bool,
    pub show_icon: bool,
}

/// `ConsumeEffect` (`net.minecraft.world.item.consume_effects.*`).
#[derive(Clone, Debug, PartialEq)]
pub enum ConsumeEffectSpec {
    ApplyEffects {
        effects: Vec<MobEffectSpec>,
        probability: f32,
    },
    RemoveEffects(Vec<u8>),
    ClearAllEffects,
    TeleportRandomly {
        diameter: f32,
        directional_particles: bool,
    },
    PlaySound(String),
}

/// `Consumable` (`minecraft:consumable`).
#[derive(Clone, Debug, PartialEq)]
pub struct ConsumableSpec {
    pub consume_seconds: f32,
    pub animation: ConsumeAnim,
    pub sound: String,
    pub has_consume_particles: bool,
    pub on_consume_effects: Vec<ConsumeEffectSpec>,
}

impl ConsumableSpec {
    /// `Consumable.consumeTicks()`: `(int)(this.consumeSeconds * 20.0F)`.
    #[inline]
    pub fn consume_ticks(&self) -> u32 {
        (self.consume_seconds.max(0.0) * 20.0) as u32
    }
}

/// `UseCooldown` (`minecraft:use_cooldown`).
#[derive(Clone, Debug, PartialEq)]
pub struct UseCooldownSpec {
    pub seconds: f32,
    pub cooldown_group: Option<String>,
}

impl UseCooldownSpec {
    /// `UseCooldown.ticks()`: `(int)(this.seconds * 20.0F)`.
    #[inline]
    pub fn ticks(&self) -> u32 {
        (self.seconds.max(0.0) * 20.0) as u32
    }
}

/// Damage type matcher for `BlocksAttacks.bypassedBy` and `DamageReduction.type`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DamageTypeMatcher {
    Tag(String),
    Types(Vec<String>),
}

impl DamageTypeMatcher {
    /// Returns `true` if `cause` (short or `minecraft:`-prefixed damage type) matches.
    pub fn matches(&self, cause: &str) -> bool {
        let canon = canonical_damage_type(cause);
        match self {
            Self::Tag(tag) => damage_type_in_tag(tag, canon),
            Self::Types(list) => list.iter().any(|t| {
                let ts = t.strip_prefix("minecraft:").unwrap_or(t);
                ts == canon || ts == cause
            }),
        }
    }
}

/// `BlocksAttacks.DamageReduction`.
#[derive(Clone, Debug, PartialEq)]
pub struct DamageReductionSpec {
    pub horizontal_blocking_angle: f32,
    pub damage_types: Option<DamageTypeMatcher>,
    pub base: f32,
    pub factor: f32,
}

impl DamageReductionSpec {
    /// `DamageReduction.resolve(source, dealtDamage, angle)`.
    #[inline]
    pub fn resolve(&self, cause: &str, dealt_damage: f32, angle_rad: f64) -> f32 {
        if angle_rad > (self.horizontal_blocking_angle as f64).to_radians() {
            return 0.0;
        }
        if let Some(ref matcher) = self.damage_types {
            if !matcher.matches(cause) {
                return 0.0;
            }
        }
        (self.base + self.factor * dealt_damage).clamp(0.0, dealt_damage)
    }
}

/// `BlocksAttacks.ItemDamageFunction`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ItemDamageFn {
    pub threshold: f32,
    pub base: f32,
    pub factor: f32,
}

impl ItemDamageFn {
    pub const DEFAULT: Self = Self { threshold: 1.0, base: 0.0, factor: 1.0 };

    /// `ItemDamageFunction.apply(dealtDamage)`.
    #[inline]
    pub fn apply(self, dealt_damage: f32) -> i32 {
        if dealt_damage < self.threshold {
            0
        } else {
            (self.base + self.factor * dealt_damage).floor() as i32
        }
    }
}

/// `BlocksAttacks` (`minecraft:blocks_attacks`).
#[derive(Clone, Debug, PartialEq)]
pub struct BlocksAttacksSpec {
    pub block_delay_seconds: f32,
    pub disable_cooldown_scale: f32,
    pub damage_reductions: Vec<DamageReductionSpec>,
    pub item_damage: ItemDamageFn,
    pub bypassed_by: Option<DamageTypeMatcher>,
    pub block_sound: Option<String>,
    pub disable_sound: Option<String>,
}

impl BlocksAttacksSpec {
    /// `BlocksAttacks.blockDelayTicks()`: `Math.round(this.blockDelaySeconds * 20.0F)`.
    #[inline]
    pub fn block_delay_ticks(&self) -> u32 {
        (self.block_delay_seconds.max(0.0) * 20.0).round() as u32
    }

    /// `BlocksAttacks.disableBlockingForTicks(baseSeconds)`.
    #[inline]
    pub fn disable_blocking_for_ticks(&self, base_seconds: f32) -> u32 {
        let secs = base_seconds * self.disable_cooldown_scale;
        if secs > 0.0 {
            (secs * 20.0).round() as u32
        } else {
            0
        }
    }

    #[inline]
    pub fn is_bypassed_by(&self, cause: &str) -> bool {
        self.bypassed_by.as_ref().is_some_and(|m| m.matches(cause))
    }

    /// `BlocksAttacks.resolveBlockedDamage(source, dealtDamage, angle)`.
    pub fn resolve_blocked_damage(&self, cause: &str, dealt_damage: f32, angle_rad: f64) -> f32 {
        let mut blocked = 0.0f32;
        for r in &self.damage_reductions {
            blocked += r.resolve(cause, dealt_damage, angle_rad);
        }
        blocked.clamp(0.0, dealt_damage)
    }
}

/// Full `Equippable` (`minecraft:equippable`, Vanilla 26.3 `Equippable.java`).
#[derive(Clone, Debug, PartialEq)]
pub struct EquippableSpec {
    /// Vanilla `EquipmentSlot` serialized name (`"head"`, `"chest"`, `"legs"`, `"feet"`, `"body"`, `"saddle"`, `"offhand"`, `"mainhand"`).
    pub slot: String,
    /// Player inventory slot index (5=head, 6=chest, 7=legs, 8=feet, 45=offhand), or `None` if not swappable on a player.
    pub player_slot: Option<usize>,
    pub sound: String,
    pub swappable: bool,
    pub allows_player: bool,
    pub dispensable: bool,
    pub damage_on_hurt: bool,
    pub equip_on_interact: bool,
    pub can_be_sheared: bool,
    pub shearing_sound: String,
    /// Optional `HolderSet<EntityType<?>>` NBT tag (`#tag`, single id, or list of ids).
    pub allowed_entities: Option<Tag>,
}

impl EquippableSpec {
    /// Vanilla `Equippable.canBeEquippedBy(EntityType)` (handles single ids, lists, and `#entity_type` tags).
    pub fn allows_entity(&self, entity_name: &str) -> bool {
        let Some(ref allowed) = self.allowed_entities else {
            return true;
        };
        entity_matches_holder_set(allowed, entity_name)
    }
}

fn entity_matches_holder_set(tag: &Tag, entity_name: &str) -> bool {
    let short = entity_name.strip_prefix("minecraft:").unwrap_or(entity_name);
    let full = ensure_ns(entity_name);
    let regs = &rine_data::get().registries;
    match tag {
        Tag::String(s) => {
            if let Some(tag_id) = s.strip_prefix('#') {
                regs.tag("minecraft:entity_type", tag_id)
                    .is_some_and(|list| list.iter().any(|n| n == &full || n == short))
            } else {
                let ss = s.strip_prefix("minecraft:").unwrap_or(s);
                ss == short
            }
        }
        Tag::List(l) => l.iter().any(|t| {
            matches!(t, Tag::String(s) if s.strip_prefix("minecraft:").unwrap_or(s) == short)
        }),
        _ => false,
    }
}

// ---------------------------------------------------------------- fast-path resolvers

#[inline]
pub(super) fn tag_f32(t: &Tag) -> Option<f32> {
    match t {
        Tag::Float(f) => Some(*f),
        Tag::Double(d) => Some(*d as f32),
        Tag::Int(i) => Some(*i as f32),
        Tag::Short(s) => Some(*s as f32),
        Tag::Byte(b) => Some(*b as f32),
        Tag::Long(l) => Some(*l as f32),
        _ => None,
    }
}

#[inline]
pub(super) fn get_f32(t: &Tag, k: &str, default: f32) -> f32 {
    t.get(k).and_then(tag_f32).unwrap_or(default)
}

#[inline]
fn sound_id_from_tag(t: &Tag) -> Option<String> {
    match t {
        Tag::String(s) => Some(ensure_ns(s)),
        Tag::Compound(_) => t.get_str("sound_id").map(ensure_ns),
        _ => None,
    }
}

#[inline]
pub(super) fn ensure_ns(s: &str) -> String {
    if s.contains(':') {
        s.to_string()
    } else {
        format!("minecraft:{s}")
    }
}

fn canonical_damage_type(cause: &str) -> &str {
    let s = cause.strip_prefix("minecraft:").unwrap_or(cause);
    match s {
        "player" => "player_attack",
        "void" => "out_of_world",
        other => other,
    }
}

fn damage_type_in_tag(tag: &str, canon: &str) -> bool {
    let short = tag.strip_prefix('#').unwrap_or(tag);
    let short = short.strip_prefix("minecraft:").unwrap_or(short);
    let regs = &rine_data::get().registries;
    if regs.tag("minecraft:damage_type", short).is_some() {
        return regs.tag_contains("minecraft:damage_type", short, canon);
    }
    match short {
        "bypasses_shield" => matches!(
            canon,
            "in_fire"
                | "campfire"
                | "lightning_bolt"
                | "on_fire"
                | "lava"
                | "hot_floor"
                | "in_wall"
                | "cramming"
                | "drown"
                | "starve"
                | "fall"
                | "ender_pearl"
                | "fly_into_wall"
                | "out_of_world"
                | "generic"
                | "magic"
                | "wither"
                | "dragon_breath"
                | "dry_out"
                | "freeze"
                | "stalagmite"
                | "outside_border"
                | "generic_kill"
                | "sonic_boom"
                | "falling_anvil"
                | "falling_stalactite"
        ),
        "is_projectile" => matches!(
            canon,
            "arrow"
                | "trident"
                | "mob_projectile"
                | "spit"
                | "wind_charge"
                | "fireball"
                | "unattributed_fireball"
                | "wither_skull"
                | "thrown"
        ),
        "bypasses_invulnerability" => matches!(canon, "out_of_world" | "generic_kill"),
        "is_fire" => matches!(
            canon,
            "in_fire" | "on_fire" | "lava" | "hot_floor" | "unattributed_fireball" | "fireball" | "campfire"
        ),
        "is_explosion" => matches!(canon, "explosion" | "player_explosion" | "bad_respawn_point"),
        "is_fall" => matches!(canon, "fall" | "stalagmite" | "ender_pearl"),
        "is_drowning" => canon == "drown",
        "is_freezing" => canon == "freeze",
        "is_lightning" => canon == "lightning_bolt",
        "witch_resistant_to" => matches!(canon, "magic" | "indirect_magic" | "sonic_boom" | "thorns"),
        _ => false,
    }
}

fn parse_damage_type_matcher(tag: &Tag) -> Option<DamageTypeMatcher> {
    match tag {
        Tag::String(s) => {
            if let Some(rest) = s.strip_prefix('#') {
                Some(DamageTypeMatcher::Tag(ensure_ns(rest)))
            } else {
                Some(DamageTypeMatcher::Types(vec![ensure_ns(s)]))
            }
        }
        Tag::List(items) => {
            let mut out = Vec::with_capacity(items.len());
            for it in items {
                if let Tag::String(s) = it {
                    out.push(ensure_ns(s));
                }
            }
            Some(DamageTypeMatcher::Types(out))
        }
        _ => None,
    }
}

fn parse_consume_effects(tag: Option<&Tag>) -> Vec<ConsumeEffectSpec> {
    let Some(Tag::List(entries)) = tag else { return Vec::new() };
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries.iter().take(64) {
        let Some(ty) = entry.get_str("type") else { continue };
        let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
        match short {
            "apply_effects" => {
                let prob = get_f32(entry, "probability", 1.0).clamp(0.0, 1.0);
                let mut effects = Vec::new();
                if let Some(Tag::List(elist)) = entry.get("effects") {
                    for e in elist.iter().take(64) {
                        if let Some(eid) = e.get_str("id").and_then(super::potion::effect_id_from_str) {
                            let show_particles = e.get_bool_or("show_particles", true);
                            effects.push(MobEffectSpec {
                                effect_id: eid,
                                duration: e.get_int_or("duration", 0),
                                amplifier: e.get_int_or("amplifier", 0).clamp(0, 255),
                                ambient: e.get_bool_or("ambient", false),
                                show_particles,
                                show_icon: e.get_bool_or("show_icon", show_particles),
                            });
                        }
                    }
                }
                out.push(ConsumeEffectSpec::ApplyEffects { effects, probability: prob });
            }
            "remove_effects" => {
                let mut ids_vec = Vec::new();
                match entry.get("effects") {
                    Some(Tag::String(s)) => {
                        if let Some(id) = super::potion::effect_id_from_str(s) {
                            ids_vec.push(id);
                        }
                    }
                    Some(Tag::List(l)) => {
                        for it in l.iter().take(64) {
                            if let Tag::String(s) = it {
                                if let Some(id) = super::potion::effect_id_from_str(s) {
                                    ids_vec.push(id);
                                }
                            }
                        }
                    }
                    _ => {}
                }
                out.push(ConsumeEffectSpec::RemoveEffects(ids_vec));
            }
            "clear_all_effects" => {
                out.push(ConsumeEffectSpec::ClearAllEffects);
            }
            "teleport_randomly" => {
                let diameter = get_f32(entry, "diameter", 16.0).max(0.001);
                let directional_particles = entry.get_bool_or("directional_particles", true);
                out.push(ConsumeEffectSpec::TeleportRandomly { diameter, directional_particles });
            }
            "play_sound" => {
                if let Some(snd) = entry.get("sound").and_then(sound_id_from_tag) {
                    out.push(ConsumeEffectSpec::PlaySound(snd));
                }
            }
            _ => {}
        }
    }
    out
}

/// Fast-path resolver for `minecraft:food`.
#[inline]
pub fn food_override(patch: Option<&ComponentPatch>) -> ComponentOverride<FoodSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().food;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    ComponentOverride::Custom(FoodSpec {
        nutrition: tag.get_int_or("nutrition", 0).max(0),
        saturation: get_f32(tag, "saturation", 0.0),
        can_always_eat: tag.get_bool_or("can_always_eat", false),
    })
}

/// Fast-path resolver for `minecraft:consumable`.
#[inline]
pub fn consumable_override(patch: Option<&ComponentPatch>) -> ComponentOverride<ConsumableSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().consumable;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let consume_seconds = get_f32(tag, "consume_seconds", 1.6).max(0.0);
    let animation = tag.get_str("animation").map_or(ConsumeAnim::Eat, ConsumeAnim::from_name);
    let sound = tag
        .get("sound")
        .and_then(sound_id_from_tag)
        .unwrap_or_else(|| "minecraft:entity.generic.eat".to_string());
    let has_consume_particles = tag.get_bool_or("has_consume_particles", true);
    let on_consume_effects = parse_consume_effects(tag.get("on_consume_effects"));
    ComponentOverride::Custom(ConsumableSpec {
        consume_seconds,
        animation,
        sound,
        has_consume_particles,
        on_consume_effects,
    })
}

/// Fast-path resolver for `minecraft:use_remainder`.
#[inline]
pub fn use_remainder_override(patch: Option<&ComponentPatch>) -> ComponentOverride<ItemTemplate> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().use_remainder;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    match ComponentPatch::item_from_nbt(tag, 1) {
        Some(tpl) => ComponentOverride::Custom(tpl),
        None => ComponentOverride::Default,
    }
}

/// Fast-path resolver for `minecraft:use_cooldown`.
#[inline]
pub fn use_cooldown_override(patch: Option<&ComponentPatch>) -> ComponentOverride<UseCooldownSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().use_cooldown;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let seconds = get_f32(tag, "seconds", 0.0);
    if seconds <= 0.0 {
        return ComponentOverride::Default;
    }
    let cooldown_group = tag.get_str("cooldown_group").map(ensure_ns);
    ComponentOverride::Custom(UseCooldownSpec { seconds, cooldown_group })
}

/// Fast-path resolver for `minecraft:death_protection`.
#[inline]
pub fn death_protection_override(patch: Option<&ComponentPatch>) -> ComponentOverride<Vec<ConsumeEffectSpec>> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().death_protection;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    ComponentOverride::Custom(parse_consume_effects(tag.get("death_effects")))
}

/// Fast-path resolver for `minecraft:blocks_attacks`.
#[inline]
pub fn blocks_attacks_override(patch: Option<&ComponentPatch>) -> ComponentOverride<BlocksAttacksSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().blocks_attacks;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let block_delay_seconds = get_f32(tag, "block_delay_seconds", 0.0).max(0.0);
    let disable_cooldown_scale = get_f32(tag, "disable_cooldown_scale", 1.0).max(0.0);
    let damage_reductions = match tag.get("damage_reductions") {
        Some(Tag::List(l)) => l
            .iter()
            .take(64)
            .map(|e| DamageReductionSpec {
                horizontal_blocking_angle: get_f32(e, "horizontal_blocking_angle", 90.0).max(0.0),
                damage_types: e.get("type").and_then(parse_damage_type_matcher),
                base: get_f32(e, "base", 0.0),
                factor: get_f32(e, "factor", 1.0),
            })
            .collect(),
        _ => vec![DamageReductionSpec {
            horizontal_blocking_angle: 90.0,
            damage_types: None,
            base: 0.0,
            factor: 1.0,
        }],
    };
    let item_damage = match tag.get("item_damage") {
        Some(d @ Tag::Compound(_)) => ItemDamageFn {
            threshold: get_f32(d, "threshold", 1.0).max(0.0),
            base: get_f32(d, "base", 0.0),
            factor: get_f32(d, "factor", 1.0),
        },
        _ => ItemDamageFn::DEFAULT,
    };
    let bypassed_by = tag.get("bypassed_by").and_then(parse_damage_type_matcher);
    let block_sound = tag.get("block_sound").and_then(sound_id_from_tag);
    let disable_sound = tag.get("disabled_sound").and_then(sound_id_from_tag);
    ComponentOverride::Custom(BlocksAttacksSpec {
        block_delay_seconds,
        disable_cooldown_scale,
        damage_reductions,
        item_damage,
        bypassed_by,
        block_sound,
        disable_sound,
    })
}

/// Fast-path resolver for `minecraft:equippable`.
#[inline]
pub fn equippable_override(patch: Option<&ComponentPatch>) -> ComponentOverride<EquippableSpec> {
    let Some(p) = patch else { return ComponentOverride::Default };
    let cid = ids().equippable;
    if p.is_removed(cid) {
        return ComponentOverride::Removed;
    }
    let Some(tag) = p.get_nbt(cid) else { return ComponentOverride::Default };
    let slot_name = tag.get_str("slot").unwrap_or("mainhand").to_string();
    let player_slot = match slot_name.as_str() {
        "head" => Some(5),
        "chest" => Some(6),
        "legs" => Some(7),
        "feet" => Some(8),
        "offhand" => Some(45),
        _ => None,
    };
    let sound = tag
        .get("equip_sound")
        .and_then(sound_id_from_tag)
        .unwrap_or_else(|| "minecraft:item.armor.equip_generic".to_string());
    let swappable = tag.get_bool_or("swappable", true);
    let dispensable = tag.get_bool_or("dispensable", true);
    let damage_on_hurt = tag.get_bool_or("damage_on_hurt", true);
    let equip_on_interact = tag.get_bool_or("equip_on_interact", false);
    let can_be_sheared = tag.get_bool_or("can_be_sheared", false);
    let shearing_sound = tag
        .get("shearing_sound")
        .and_then(sound_id_from_tag)
        .unwrap_or_else(|| "minecraft:item.shears.snip".to_string());
    let allowed_entities = tag.get("allowed_entities").cloned();
    let allows_player = match allowed_entities.as_ref() {
        None => true,
        Some(t) => entity_matches_holder_set(t, "player"),
    };
    ComponentOverride::Custom(EquippableSpec {
        slot: slot_name,
        player_slot,
        sound,
        swappable,
        allows_player,
        dispensable,
        damage_on_hurt,
        equip_on_interact,
        can_be_sheared,
        shearing_sound,
        allowed_entities,
    })
}

/// Fast-path resolver for `Weapon.disableBlockingForSeconds()` (`minecraft:weapon`).
#[inline]
pub fn weapon_disable_blocking_seconds(patch: Option<&ComponentPatch>) -> Option<f32> {
    let p = patch?;
    let cid = ids().weapon;
    if p.is_removed(cid) {
        return Some(0.0);
    }
    let tag = p.get_nbt(cid)?;
    Some(get_f32(tag, "disable_blocking_for_seconds", 0.0).max(0.0))
}

// ---------------------------------------------------------------- wire codecs

const EQUIP_SLOT_BY_ID: [&str; 8] = [
    "mainhand", "feet", "legs", "chest", "head", "offhand", "body", "saddle",
];

fn equip_slot_id(name: &str) -> i32 {
    EQUIP_SLOT_BY_ID.iter().position(|&s| s == name).unwrap_or(0) as i32
}

pub(super) fn encode_sound_holder(b: &mut BytesMut, tag: Option<&Tag>, default_sound: &str) {
    let reg = rine_data::get().registries.find("minecraft:sound_event");
    match tag {
        Some(t @ Tag::Compound(_)) => {
            let id_str = t.get_str("sound_id").unwrap_or(default_sound);
            let range = t.get("range").and_then(tag_f32);
            if range.is_none() {
                if let Some(id) = reg.and_then(|r| r.id_with_default_ns(id_str)) {
                    b.w_varint(id as i32 + 1);
                    return;
                }
            }
            b.w_varint(0);
            b.w_str(&ensure_ns(id_str));
            match range {
                Some(r) => {
                    b.w_bool(true);
                    b.w_f32(r);
                }
                None => b.w_bool(false),
            }
        }
        Some(Tag::String(s)) => {
            if let Some(id) = reg.and_then(|r| r.id_with_default_ns(s)) {
                b.w_varint(id as i32 + 1);
            } else {
                b.w_varint(0);
                b.w_str(&ensure_ns(s));
                b.w_bool(false);
            }
        }
        _ => {
            if let Some(id) = reg.and_then(|r| r.id_with_default_ns(default_sound)) {
                b.w_varint(id as i32 + 1);
            } else {
                b.w_varint(0);
                b.w_str(default_sound);
                b.w_bool(false);
            }
        }
    }
}

pub(super) fn decode_sound_holder(r: &mut Reader) -> Result<Tag, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let loc = r.string(32767)?.to_string();
        if r.bool()? {
            let range = r.f32()?;
            Ok(Tag::compound().with("sound_id", Tag::String(loc)).with("range", Tag::Float(range)))
        } else {
            Ok(Tag::String(loc))
        }
    } else {
        let id = (raw - 1) as u32;
        let name = rine_data::get()
            .registries
            .find("minecraft:sound_event")
            .and_then(|reg| reg.name(id))
            .unwrap_or("minecraft:entity.generic.eat");
        Ok(Tag::String(name.to_string()))
    }
}

fn lookup_reg_id(registry: &str, name: &str, synced: bool) -> Option<u32> {
    let regs = &rine_data::get().registries;
    if synced {
        regs.synced(registry).id(&ensure_ns(name))
    } else {
        regs.find(registry)?.id_with_default_ns(name)
    }
}

fn lookup_reg_name(registry: &str, id: u32, synced: bool) -> Option<&'static str> {
    let regs = &rine_data::get().registries;
    if synced {
        regs.synced(registry).name(id)
    } else {
        regs.find(registry)?.name(id)
    }
}

pub(super) fn encode_holder_set(b: &mut BytesMut, tag: &Tag, registry: &str, synced: bool) {
    match tag {
        Tag::String(s) => {
            if let Some(rest) = s.strip_prefix('#') {
                b.w_varint(0);
                b.w_str(&ensure_ns(rest));
            } else if let Some(id) = lookup_reg_id(registry, s, synced) {
                b.w_varint(2);
                b.w_varint(id as i32);
            } else {
                b.w_varint(1);
            }
        }
        Tag::List(items) => {
            let mut ids_vec = Vec::with_capacity(items.len().min(4096));
            for it in items.iter().take(4096) {
                if let Tag::String(s) = it {
                    if let Some(id) = lookup_reg_id(registry, s, synced) {
                        ids_vec.push(id);
                    }
                }
            }
            b.w_varint(ids_vec.len() as i32 + 1);
            for id in ids_vec {
                b.w_varint(id as i32);
            }
        }
        _ => b.w_varint(1),
    }
}

pub(super) fn decode_holder_set(r: &mut Reader, registry: &str, synced: bool) -> Result<Tag, ProtoError> {
    let raw = r.varint()?;
    if raw == 0 {
        let tag_id = r.string(32767)?;
        Ok(Tag::String(format!("#{tag_id}")))
    } else {
        let count = raw - 1;
        if !(0..=4096).contains(&count) {
            return Err(ProtoError::Invalid("holder_set count"));
        }
        let mut out = Vec::with_capacity(count as usize);
        for _ in 0..count {
            let id = r.varint()? as u32;
            if let Some(name) = lookup_reg_name(registry, id, synced) {
                out.push(Tag::String(name.to_string()));
            }
        }
        Ok(Tag::List(out))
    }
}

fn encode_effect_details(b: &mut BytesMut, e: &Tag, depth: u16) {
    let amp = e.get_int_or("amplifier", 0).clamp(0, 255);
    let dur = e.get_int_or("duration", 0);
    let ambient = e.get_bool_or("ambient", false);
    let show_particles = e.get_bool_or("show_particles", true);
    let show_icon = e.get_bool_or("show_icon", show_particles);
    b.w_varint(amp);
    b.w_varint(dur);
    b.w_bool(ambient);
    b.w_bool(show_particles);
    b.w_bool(show_icon);
    if depth < MAX_DEPTH {
        if let Some(hidden) = e.get("hidden_effect") {
            b.w_bool(true);
            encode_effect_details(b, hidden, depth + 1);
            return;
        }
    }
    b.w_bool(false);
}

fn decode_effect_details(r: &mut Reader, depth: u16) -> Result<Tag, ProtoError> {
    if depth > MAX_DEPTH {
        return Err(ProtoError::Invalid("mob effect depth exceeded"));
    }
    let amp = r.varint()?;
    let dur = r.varint()?;
    let ambient = r.bool()?;
    let show_particles = r.bool()?;
    let show_icon = r.bool()?;
    let hidden = if r.bool()? { Some(decode_effect_details(r, depth + 1)?) } else { None };
    let mut t = Tag::compound()
        .with("amplifier", Tag::Int(amp))
        .with("duration", Tag::Int(dur))
        .with("ambient", Tag::bool(ambient))
        .with("show_particles", Tag::bool(show_particles))
        .with("show_icon", Tag::bool(show_icon));
    if let Some(h) = hidden {
        t.put("hidden_effect", h);
    }
    Ok(t)
}

fn encode_consume_effect_list(b: &mut BytesMut, tag: Option<&Tag>) {
    let entries = match tag {
        Some(Tag::List(l)) => l.as_slice(),
        _ => &[],
    };
    let effect_reg = rine_data::get().registries.find("minecraft:mob_effect");
    let mut valid = Vec::with_capacity(entries.len().min(64));
    for e in entries.iter().take(64) {
        let Some(ty) = e.get_str("type") else { continue };
        let short = ty.strip_prefix("minecraft:").unwrap_or(ty);
        let tid = match short {
            "apply_effects" => 0,
            "remove_effects" => 1,
            "clear_all_effects" => 2,
            "teleport_randomly" => 3,
            "play_sound" => 4,
            _ => continue,
        };
        valid.push((tid, e));
    }
    b.w_varint(valid.len() as i32);
    for (tid, e) in valid {
        b.w_varint(tid);
        match tid {
            0 => {
                let mut fx = Vec::new();
                if let (Some(Tag::List(l)), Some(reg)) = (e.get("effects"), effect_reg) {
                    for m in l.iter().take(64) {
                        if let Some(id) = m.get_str("id").and_then(|s| reg.id_with_default_ns(s)) {
                            fx.push((id, m));
                        }
                    }
                }
                b.w_varint(fx.len() as i32);
                for (id, m) in fx {
                    b.w_varint(id as i32);
                    encode_effect_details(b, m, 0);
                }
                b.w_f32(get_f32(e, "probability", 1.0));
            }
            1 => {
                if let Some(effs) = e.get("effects") {
                    encode_holder_set(b, effs, "minecraft:mob_effect", false);
                } else {
                    b.w_varint(1);
                }
            }
            2 => {}
            3 => {
                b.w_f32(get_f32(e, "diameter", 16.0));
                b.w_bool(e.get_bool_or("directional_particles", true));
            }
            4 => {
                encode_sound_holder(b, e.get("sound"), "minecraft:entity.generic.eat");
            }
            _ => {}
        }
    }
}

fn decode_consume_effect_list(r: &mut Reader, depth: u16) -> Result<Tag, ProtoError> {
    let n = r.varint()?;
    if !(0..=64).contains(&n) {
        return Err(ProtoError::Invalid("consume_effects count"));
    }
    let effect_reg = rine_data::get().registries.find("minecraft:mob_effect");
    let mut out = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let tid = r.varint()?;
        let entry = match tid {
            0 => {
                let en = r.varint()?;
                if !(0..=64).contains(&en) {
                    return Err(ProtoError::Invalid("apply_effects count"));
                }
                let mut elist = Vec::with_capacity(en as usize);
                for _ in 0..en {
                    let eid = r.varint()? as u32;
                    let mut det = decode_effect_details(r, depth)?;
                    if let Some(name) = effect_reg.and_then(|reg| reg.name(eid)) {
                        det.put("id", Tag::String(name.to_string()));
                        elist.push(det);
                    }
                }
                let prob = r.f32()?;
                Tag::compound()
                    .with("type", Tag::String("minecraft:apply_effects".into()))
                    .with("effects", Tag::List(elist))
                    .with("probability", Tag::Float(prob))
            }
            1 => {
                let effs = decode_holder_set(r, "minecraft:mob_effect", false)?;
                Tag::compound()
                    .with("type", Tag::String("minecraft:remove_effects".into()))
                    .with("effects", effs)
            }
            2 => Tag::compound().with("type", Tag::String("minecraft:clear_all_effects".into())),
            3 => {
                let diameter = r.f32()?;
                let directional = r.bool()?;
                Tag::compound()
                    .with("type", Tag::String("minecraft:teleport_randomly".into()))
                    .with("diameter", Tag::Float(diameter))
                    .with("directional_particles", Tag::bool(directional))
            }
            4 => {
                let sound = decode_sound_holder(r)?;
                Tag::compound()
                    .with("type", Tag::String("minecraft:play_sound".into()))
                    .with("sound", sound)
            }
            _ => return Err(ProtoError::Invalid("unknown consume_effect type")),
        };
        out.push(entry);
    }
    Ok(Tag::List(out))
}

/// Encodes the 8 item-behavior data components (`DataComponentPatch.STREAM_CODEC`).
/// Returns `Some(true)` if encoded, `Some(false)` if invalid, `None` if `ty` is not handled here.
pub(super) fn encode_behavior_component(
    b: &mut BytesMut,
    ty: u32,
    tag: &Tag,
    depth: u16,
    budget: u32,
    write_tpl: fn(&mut BytesMut, &ItemTemplate, u16, u32),
) -> Option<bool> {
    let c = ids();
    if ty == c.food {
        b.w_varint(tag.get_int_or("nutrition", 0).max(0));
        b.w_f32(get_f32(tag, "saturation", 0.0));
        b.w_bool(tag.get_bool_or("can_always_eat", false));
        return Some(true);
    }
    if ty == c.consumable {
        b.w_f32(get_f32(tag, "consume_seconds", 1.6).max(0.0));
        let anim = tag.get_str("animation").map_or(ConsumeAnim::Eat, ConsumeAnim::from_name);
        b.w_varint(anim as i32);
        encode_sound_holder(b, tag.get("sound"), "minecraft:entity.generic.eat");
        b.w_bool(tag.get_bool_or("has_consume_particles", true));
        encode_consume_effect_list(b, tag.get("on_consume_effects"));
        return Some(true);
    }
    if ty == c.use_remainder {
        if depth >= MAX_DEPTH {
            return Some(false);
        }
        let Some(tpl) = ComponentPatch::item_from_nbt(tag, depth.saturating_add(1)) else {
            return Some(false);
        };
        if tpl.wire_size() > budget {
            return Some(false);
        }
        write_tpl(b, &tpl, depth + 1, budget);
        return Some(true);
    }
    if ty == c.use_cooldown {
        b.w_f32(get_f32(tag, "seconds", 0.0));
        match tag.get_str("cooldown_group") {
            Some(g) => {
                b.w_bool(true);
                b.w_str(&ensure_ns(g));
            }
            None => b.w_bool(false),
        }
        return Some(true);
    }
    if ty == c.weapon {
        b.w_varint(tag.get_int_or("item_damage_per_attack", 1).max(0));
        b.w_f32(get_f32(tag, "disable_blocking_for_seconds", 0.0).max(0.0));
        return Some(true);
    }
    if ty == c.equippable {
        let slot_id = equip_slot_id(tag.get_str("slot").unwrap_or("mainhand"));
        b.w_varint(slot_id);
        encode_sound_holder(b, tag.get("equip_sound"), "minecraft:item.armor.equip_generic");
        match tag.get_str("asset_id") {
            Some(a) => {
                b.w_bool(true);
                b.w_str(&ensure_ns(a));
            }
            None => b.w_bool(false),
        }
        match tag.get_str("camera_overlay") {
            Some(o) => {
                b.w_bool(true);
                b.w_str(&ensure_ns(o));
            }
            None => b.w_bool(false),
        }
        match tag.get("allowed_entities") {
            Some(ae) => {
                b.w_bool(true);
                encode_holder_set(b, ae, "minecraft:entity_type", false);
            }
            None => b.w_bool(false),
        }
        b.w_bool(tag.get_bool_or("dispensable", true));
        b.w_bool(tag.get_bool_or("swappable", true));
        b.w_bool(tag.get_bool_or("damage_on_hurt", true));
        b.w_bool(tag.get_bool_or("equip_on_interact", false));
        b.w_bool(tag.get_bool_or("can_be_sheared", false));
        encode_sound_holder(b, tag.get("shearing_sound"), "minecraft:item.shears.snip");
        return Some(true);
    }
    if ty == c.death_protection {
        encode_consume_effect_list(b, tag.get("death_effects"));
        return Some(true);
    }
    if ty == c.blocks_attacks {
        b.w_f32(get_f32(tag, "block_delay_seconds", 0.0).max(0.0));
        b.w_f32(get_f32(tag, "disable_cooldown_scale", 1.0).max(0.0));
        match tag.get("damage_reductions") {
            Some(Tag::List(l)) => {
                b.w_varint(l.len().min(64) as i32);
                for e in l.iter().take(64) {
                    b.w_f32(get_f32(e, "horizontal_blocking_angle", 90.0));
                    match e.get("type") {
                        Some(dt) => {
                            b.w_bool(true);
                            encode_holder_set(b, dt, "minecraft:damage_type", true);
                        }
                        None => b.w_bool(false),
                    }
                    b.w_f32(get_f32(e, "base", 0.0));
                    b.w_f32(get_f32(e, "factor", 1.0));
                }
            }
            _ => {
                b.w_varint(1);
                b.w_f32(90.0);
                b.w_bool(false);
                b.w_f32(0.0);
                b.w_f32(1.0);
            }
        }
        if let Some(d) = tag.get("item_damage") {
            b.w_f32(get_f32(d, "threshold", 1.0).max(0.0));
            b.w_f32(get_f32(d, "base", 0.0));
            b.w_f32(get_f32(d, "factor", 1.0));
        } else {
            b.w_f32(1.0);
            b.w_f32(0.0);
            b.w_f32(1.0);
        }
        match tag.get("bypassed_by") {
            Some(bb) => {
                b.w_bool(true);
                encode_holder_set(b, bb, "minecraft:damage_type", true);
            }
            None => b.w_bool(false),
        }
        match tag.get("block_sound") {
            Some(s) => {
                b.w_bool(true);
                encode_sound_holder(b, Some(s), "minecraft:item.shield.block");
            }
            None => b.w_bool(false),
        }
        match tag.get("disabled_sound") {
            Some(s) => {
                b.w_bool(true);
                encode_sound_holder(b, Some(s), "minecraft:item.shield.break");
            }
            None => b.w_bool(false),
        }
        return Some(true);
    }
    None
}

/// Decodes the 8 item-behavior data components (`DataComponentPatch.STREAM_CODEC`).
/// Returns `Ok(Some(tag))` if handled, `Ok(None)` if `ty` is not handled here.
pub(super) fn decode_behavior_component(
    r: &mut Reader,
    ty: u32,
    depth: u16,
    read_tpl: fn(&mut Reader, u16) -> Result<ItemTemplate, ProtoError>,
) -> Result<Option<Tag>, ProtoError> {
    let c = ids();
    if ty == c.food {
        let nutrition = r.varint()?;
        let saturation = r.f32()?;
        let can_always_eat = r.bool()?;
        return Ok(Some(
            Tag::compound()
                .with("nutrition", Tag::Int(nutrition))
                .with("saturation", Tag::Float(saturation))
                .with("can_always_eat", Tag::bool(can_always_eat)),
        ));
    }
    if ty == c.consumable {
        let consume_seconds = r.f32()?;
        let anim = ConsumeAnim::from_id(r.varint()?);
        let sound = decode_sound_holder(r)?;
        let has_consume_particles = r.bool()?;
        let effects = decode_consume_effect_list(r, depth)?;
        return Ok(Some(
            Tag::compound()
                .with("consume_seconds", Tag::Float(consume_seconds))
                .with("animation", Tag::String(anim.as_name().into()))
                .with("sound", sound)
                .with("has_consume_particles", Tag::bool(has_consume_particles))
                .with("on_consume_effects", effects),
        ));
    }
    if ty == c.use_remainder {
        let tpl = read_tpl(r, depth)?;
        let mut budget = DEFAULT_NBT_BUDGET;
        return Ok(ComponentPatch::item_to_nbt(&tpl, &mut budget));
    }
    if ty == c.use_cooldown {
        let seconds = r.f32()?;
        let mut t = Tag::compound().with("seconds", Tag::Float(seconds));
        if r.bool()? {
            t.put("cooldown_group", Tag::String(r.string(32767)?.to_string()));
        }
        return Ok(Some(t));
    }
    if ty == c.weapon {
        let dmg = r.varint()?;
        let dis = r.f32()?;
        return Ok(Some(
            Tag::compound()
                .with("item_damage_per_attack", Tag::Int(dmg))
                .with("disable_blocking_for_seconds", Tag::Float(dis)),
        ));
    }
    if ty == c.equippable {
        let slot_id = r.varint()?;
        let slot_name = EQUIP_SLOT_BY_ID.get(slot_id as usize).copied().unwrap_or("mainhand");
        let equip_sound = decode_sound_holder(r)?;
        let mut t = Tag::compound()
            .with("slot", Tag::String(slot_name.into()))
            .with("equip_sound", equip_sound);
        if r.bool()? {
            t.put("asset_id", Tag::String(r.string(32767)?.to_string()));
        }
        if r.bool()? {
            t.put("camera_overlay", Tag::String(r.string(32767)?.to_string()));
        }
        if r.bool()? {
            t.put("allowed_entities", decode_holder_set(r, "minecraft:entity_type", false)?);
        }
        t.put("dispensable", Tag::bool(r.bool()?));
        t.put("swappable", Tag::bool(r.bool()?));
        t.put("damage_on_hurt", Tag::bool(r.bool()?));
        t.put("equip_on_interact", Tag::bool(r.bool()?));
        t.put("can_be_sheared", Tag::bool(r.bool()?));
        t.put("shearing_sound", decode_sound_holder(r)?);
        return Ok(Some(t));
    }
    if ty == c.death_protection {
        let effects = decode_consume_effect_list(r, depth)?;
        return Ok(Some(Tag::compound().with("death_effects", effects)));
    }
    if ty == c.blocks_attacks {
        let delay = r.f32()?;
        let scale = r.f32()?;
        let n = r.varint()?;
        if !(0..=64).contains(&n) {
            return Err(ProtoError::Invalid("damage_reductions count"));
        }
        let mut reds = Vec::with_capacity(n as usize);
        for _ in 0..n {
            let angle = r.f32()?;
            let mut rt = Tag::compound().with("horizontal_blocking_angle", Tag::Float(angle));
            if r.bool()? {
                rt.put("type", decode_holder_set(r, "minecraft:damage_type", true)?);
            }
            rt.put("base", Tag::Float(r.f32()?));
            rt.put("factor", Tag::Float(r.f32()?));
            reds.push(rt);
        }
        let threshold = r.f32()?;
        let base = r.f32()?;
        let factor = r.f32()?;
        let mut t = Tag::compound()
            .with("block_delay_seconds", Tag::Float(delay))
            .with("disable_cooldown_scale", Tag::Float(scale))
            .with("damage_reductions", Tag::List(reds))
            .with(
                "item_damage",
                Tag::compound()
                    .with("threshold", Tag::Float(threshold))
                    .with("base", Tag::Float(base))
                    .with("factor", Tag::Float(factor)),
            );
        if r.bool()? {
            t.put("bypassed_by", decode_holder_set(r, "minecraft:damage_type", true)?);
        }
        if r.bool()? {
            t.put("block_sound", decode_sound_holder(r)?);
        }
        if r.bool()? {
            t.put("disabled_sound", decode_sound_holder(r)?);
        }
        return Ok(Some(t));
    }
    Ok(None)
}

#[cfg(test)]
mod damage_tag_tests {
    use super::*;

    #[test]
    fn damage_type_tags_resolve_from_registry() {
        rine_data::init();
        assert!(DamageTypeMatcher::Tag("minecraft:bypasses_armor".into()).matches("magic"));
        assert!(DamageTypeMatcher::Tag("minecraft:bypasses_armor".into()).matches("starve"));
        assert!(!DamageTypeMatcher::Tag("minecraft:bypasses_armor".into()).matches("player_attack"));
        assert!(DamageTypeMatcher::Tag("minecraft:is_player_attack".into()).matches("player_attack"));
        assert!(!DamageTypeMatcher::Tag("minecraft:is_player_attack".into()).matches("lava"));
        assert!(DamageTypeMatcher::Tag("minecraft:is_explosion".into()).matches("explosion"));
        assert!(DamageTypeMatcher::Tag("minecraft:is_fire".into()).matches("lava"));
    }
}
