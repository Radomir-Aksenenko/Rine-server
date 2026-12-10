//! ItemStack data components (`DataComponentPatch`, vanilla 26.3).
//!
//! Stores non-damage component patches on `Stack` with both canonical NBT
//! representation (for gameplay inspection, commands, block entities and disk
//! persistence) and an opaque wire-bytes fallback (so any exotic component
//! received from a creative client round-trips over the network losslessly).

pub mod crafting;
pub mod enchant_data;
pub mod enchant_effects;
pub mod item_behavior;
pub mod loot_catalog;
pub mod loot_cond;
pub mod loot_eval;
pub mod potion;
pub mod recipe_book;
pub mod specs;
pub mod stats;
pub mod variants;
mod wire;
mod wire_ext;
pub use wire::{read_delimited_patch, write_item_cost, write_item_stack_template, write_patch};

use bytes::{Bytes, BytesMut};
use rine_protocol::buf::varint_len;
use rine_protocol::nbt::Tag;
use std::borrow::Cow;
use std::sync::{Arc, OnceLock};

pub const MAX_DEPTH: u16 = 64;
const MAX_PATCH_ENTRIES: i32 = 256;
/// Hard per-item wire budget: leaves 1 MiB headroom under Minecraft's 8 MiB
/// `CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH` (8,388,608).
pub const MAX_ITEM_WIRE_BYTES: u32 = 7 * 1024 * 1024;
/// Cache encoded `DataComponentPatch` wire bytes on patches up to this size so
/// repeated children in a DAG (e.g. 27 identical nested chests) encode once and memcpy.
const MAX_CACHE_WIRE_BYTES: u32 = 64 * 1024;
/// Max NBT tag nodes emitted by a single `to_nbt` / `items_tag` conversion so
/// pathological DAGs can never OOM disk saves or `/data`.
pub const DEFAULT_NBT_BUDGET: usize = 500_000;

/// DyeColor registry order (`DyeColor.values()`).
pub const DYE_COLORS: [&str; 16] = [
    "white", "orange", "magenta", "light_blue", "yellow", "lime", "pink", "gray",
    "light_gray", "cyan", "purple", "blue", "brown", "green", "red", "black",
];

const RARITIES: [&str; 4] = ["common", "uncommon", "rare", "epic"];
const FW_SHAPES: [&str; 5] = ["small_ball", "large_ball", "star", "creeper", "burst"];

/// Cached `minecraft:data_component_type` registry ids resolved once at startup (all 122 vanilla 26.3 types).
pub struct ComponentIds {
    pub custom_data: u32,
    pub max_stack_size: u32,
    pub max_damage: u32,
    pub damage: u32,
    pub unbreakable: u32,
    pub use_effects: u32,
    pub custom_name: u32,
    pub minimum_attack_charge: u32,
    pub damage_type: u32,
    pub item_name: u32,
    pub item_model: u32,
    pub lore: u32,
    pub rarity: u32,
    pub enchantments: u32,
    pub can_place_on: u32,
    pub can_break: u32,
    pub attribute_modifiers: u32,
    pub custom_model_data: u32,
    pub tooltip_display: u32,
    pub enchantable: u32,
    pub repair_cost: u32,
    pub repairable: u32,
    pub creative_slot_lock: u32,
    pub enchantment_glint_override: u32,
    pub intangible_projectile: u32,
    pub glider: u32,
    pub tooltip_style: u32,
    pub additional_trade_cost: u32,
    pub stored_enchantments: u32,
    pub dye: u32,
    pub dyed_color: u32,
    pub map_id: u32,
    pub map_decorations: u32,
    pub map_post_processing: u32,
    pub charged_projectiles: u32,
    pub bundle_contents: u32,
    pub potion_contents: u32,
    pub potion_duration_scale: u32,
    pub suspicious_stew_effects: u32,
    pub instrument: u32,
    pub writable_book_content: u32,
    pub written_book_content: u32,
    pub debug_stick_state: u32,
    pub entity_data: u32,
    pub bucket_entity_data: u32,
    pub block_entity_data: u32,
    pub ominous_bottle_amplifier: u32,
    pub recipes: u32,
    pub lodestone_tracker: u32,
    pub firework_explosion: u32,
    pub fireworks: u32,
    pub profile: u32,
    pub note_block_sound: u32,
    pub base_color: u32,
    pub pot_decorations: u32,
    pub container: u32,
    pub block_state: u32,
    pub lock: u32,
    pub container_loot: u32,
    pub bees: u32,
    pub sulfur_cube_content: u32,
    pub break_sound: u32,
    pub compostable: u32,
    pub cooking_fuel: u32,
    pub mob_visibility: u32,
    pub damage_resistant: u32,
    pub tool: u32,
    pub attack_range: u32,
    pub piercing_weapon: u32,
    pub kinetic_weapon: u32,
    pub attack_animation: u32,
    pub interact_animation: u32,
    pub block_transformer: u32,
    pub villager_food: u32,
    pub provides_pottery_pattern: u32,
    pub villager_variant: u32,
    pub wolf_variant: u32,
    pub wolf_sound_variant: u32,
    pub wolf_collar: u32,
    pub fox_variant: u32,
    pub salmon_size: u32,
    pub parrot_variant: u32,
    pub tropical_fish_pattern: u32,
    pub tropical_fish_base_color: u32,
    pub tropical_fish_pattern_color: u32,
    pub mooshroom_variant: u32,
    pub rabbit_variant: u32,
    pub pig_variant: u32,
    pub pig_sound_variant: u32,
    pub cow_variant: u32,
    pub cow_sound_variant: u32,
    pub chicken_variant: u32,
    pub chicken_sound_variant: u32,
    pub zombie_nautilus_variant: u32,
    pub frog_variant: u32,
    pub horse_variant: u32,
    pub llama_variant: u32,
    pub axolotl_variant: u32,
    pub cat_variant: u32,
    pub cat_sound_variant: u32,
    pub cat_collar: u32,
    pub sheep_color: u32,
    pub shulker_color: u32,
    pub sign_text_front: u32,
    pub sign_text_back: u32,
    pub waxed: u32,
    pub cushion_color: u32,
    pub food: u32,
    pub consumable: u32,
    pub use_remainder: u32,
    pub use_cooldown: u32,
    pub weapon: u32,
    pub equippable: u32,
    pub death_protection: u32,
    pub blocks_attacks: u32,
    pub brewing_fuel: u32,
    pub trim: u32,
    pub provides_trim_material: u32,
    pub jukebox_playable: u32,
    pub banner_patterns: u32,
    pub provides_banner_patterns: u32,
    pub painting_variant: u32,
}

pub fn ids() -> &'static ComponentIds {
    static IDS: OnceLock<ComponentIds> = OnceLock::new();
    IDS.get_or_init(|| {
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        let get = |k: &str| reg.id(k).unwrap_or(u32::MAX);
        ComponentIds {
            custom_data: get("minecraft:custom_data"),
            max_stack_size: get("minecraft:max_stack_size"),
            max_damage: get("minecraft:max_damage"),
            damage: get("minecraft:damage"),
            unbreakable: get("minecraft:unbreakable"),
            use_effects: get("minecraft:use_effects"),
            custom_name: get("minecraft:custom_name"),
            minimum_attack_charge: get("minecraft:minimum_attack_charge"),
            damage_type: get("minecraft:damage_type"),
            item_name: get("minecraft:item_name"),
            item_model: get("minecraft:item_model"),
            lore: get("minecraft:lore"),
            rarity: get("minecraft:rarity"),
            enchantments: get("minecraft:enchantments"),
            can_place_on: get("minecraft:can_place_on"),
            can_break: get("minecraft:can_break"),
            attribute_modifiers: get("minecraft:attribute_modifiers"),
            custom_model_data: get("minecraft:custom_model_data"),
            tooltip_display: get("minecraft:tooltip_display"),
            enchantable: get("minecraft:enchantable"),
            repair_cost: get("minecraft:repair_cost"),
            repairable: get("minecraft:repairable"),
            creative_slot_lock: get("minecraft:creative_slot_lock"),
            enchantment_glint_override: get("minecraft:enchantment_glint_override"),
            intangible_projectile: get("minecraft:intangible_projectile"),
            glider: get("minecraft:glider"),
            tooltip_style: get("minecraft:tooltip_style"),
            additional_trade_cost: get("minecraft:additional_trade_cost"),
            stored_enchantments: get("minecraft:stored_enchantments"),
            dye: get("minecraft:dye"),
            dyed_color: get("minecraft:dyed_color"),
            map_id: get("minecraft:map_id"),
            map_decorations: get("minecraft:map_decorations"),
            map_post_processing: get("minecraft:map_post_processing"),
            charged_projectiles: get("minecraft:charged_projectiles"),
            bundle_contents: get("minecraft:bundle_contents"),
            potion_contents: get("minecraft:potion_contents"),
            potion_duration_scale: get("minecraft:potion_duration_scale"),
            suspicious_stew_effects: get("minecraft:suspicious_stew_effects"),
            instrument: get("minecraft:instrument"),
            writable_book_content: get("minecraft:writable_book_content"),
            written_book_content: get("minecraft:written_book_content"),
            debug_stick_state: get("minecraft:debug_stick_state"),
            entity_data: get("minecraft:entity_data"),
            bucket_entity_data: get("minecraft:bucket_entity_data"),
            block_entity_data: get("minecraft:block_entity_data"),
            ominous_bottle_amplifier: get("minecraft:ominous_bottle_amplifier"),
            recipes: get("minecraft:recipes"),
            lodestone_tracker: get("minecraft:lodestone_tracker"),
            firework_explosion: get("minecraft:firework_explosion"),
            fireworks: get("minecraft:fireworks"),
            profile: get("minecraft:profile"),
            note_block_sound: get("minecraft:note_block_sound"),
            base_color: get("minecraft:base_color"),
            pot_decorations: get("minecraft:pot_decorations"),
            container: get("minecraft:container"),
            block_state: get("minecraft:block_state"),
            lock: get("minecraft:lock"),
            container_loot: get("minecraft:container_loot"),
            bees: get("minecraft:bees"),
            sulfur_cube_content: get("minecraft:sulfur_cube_content"),
            break_sound: get("minecraft:break_sound"),
            compostable: get("minecraft:compostable"),
            cooking_fuel: get("minecraft:cooking_fuel"),
            mob_visibility: get("minecraft:mob_visibility"),
            damage_resistant: get("minecraft:damage_resistant"),
            tool: get("minecraft:tool"),
            attack_range: get("minecraft:attack_range"),
            piercing_weapon: get("minecraft:piercing_weapon"),
            kinetic_weapon: get("minecraft:kinetic_weapon"),
            attack_animation: get("minecraft:attack_animation"),
            interact_animation: get("minecraft:interact_animation"),
            block_transformer: get("minecraft:block_transformer"),
            villager_food: get("minecraft:villager_food"),
            provides_pottery_pattern: get("minecraft:provides_pottery_pattern"),
            villager_variant: get("minecraft:villager/variant"),
            wolf_variant: get("minecraft:wolf/variant"),
            wolf_sound_variant: get("minecraft:wolf/sound_variant"),
            wolf_collar: get("minecraft:wolf/collar"),
            fox_variant: get("minecraft:fox/variant"),
            salmon_size: get("minecraft:salmon/size"),
            parrot_variant: get("minecraft:parrot/variant"),
            tropical_fish_pattern: get("minecraft:tropical_fish/pattern"),
            tropical_fish_base_color: get("minecraft:tropical_fish/base_color"),
            tropical_fish_pattern_color: get("minecraft:tropical_fish/pattern_color"),
            mooshroom_variant: get("minecraft:mooshroom/variant"),
            rabbit_variant: get("minecraft:rabbit/variant"),
            pig_variant: get("minecraft:pig/variant"),
            pig_sound_variant: get("minecraft:pig/sound_variant"),
            cow_variant: get("minecraft:cow/variant"),
            cow_sound_variant: get("minecraft:cow/sound_variant"),
            chicken_variant: get("minecraft:chicken/variant"),
            chicken_sound_variant: get("minecraft:chicken/sound_variant"),
            zombie_nautilus_variant: get("minecraft:zombie_nautilus/variant"),
            frog_variant: get("minecraft:frog/variant"),
            horse_variant: get("minecraft:horse/variant"),
            llama_variant: get("minecraft:llama/variant"),
            axolotl_variant: get("minecraft:axolotl/variant"),
            cat_variant: get("minecraft:cat/variant"),
            cat_sound_variant: get("minecraft:cat/sound_variant"),
            cat_collar: get("minecraft:cat/collar"),
            sheep_color: get("minecraft:sheep/color"),
            shulker_color: get("minecraft:shulker/color"),
            sign_text_front: get("minecraft:sign_text_front"),
            sign_text_back: get("minecraft:sign_text_back"),
            waxed: get("minecraft:waxed"),
            cushion_color: get("minecraft:cushion/color"),
            food: get("minecraft:food"),
            consumable: get("minecraft:consumable"),
            use_remainder: get("minecraft:use_remainder"),
            use_cooldown: get("minecraft:use_cooldown"),
            weapon: get("minecraft:weapon"),
            equippable: get("minecraft:equippable"),
            death_protection: get("minecraft:death_protection"),
            blocks_attacks: get("minecraft:blocks_attacks"),
            brewing_fuel: get("minecraft:brewing_fuel"),
            trim: get("minecraft:trim"),
            provides_trim_material: get("minecraft:provides_trim_material"),
            jukebox_playable: get("minecraft:jukebox_playable"),
            banner_patterns: get("minecraft:banner_patterns"),
            provides_banner_patterns: get("minecraft:provides_banner_patterns"),
            painting_variant: get("minecraft:painting/variant"),
        }
    })
}

/// Immutable item stack entry inside `minecraft:container`, `minecraft:bundle_contents`,
/// or `minecraft:charged_projectiles` (mirrors vanilla `ItemStackTemplate`).
/// Shares child `Arc<ComponentPatch>` by pointer so recursive copies form a compact DAG.
#[derive(Clone, Debug)]
pub struct ItemTemplate {
    pub item: u32,
    pub count: i32,
    pub damage: u16,
    pub patch: Option<Arc<ComponentPatch>>,
}

impl ItemTemplate {
    #[inline]
    pub fn wire_size(&self) -> u32 {
        (varint_len(self.item as i32) as u32)
            .saturating_add(varint_len(self.count.max(1)) as u32)
            .saturating_add(ComponentPatch::opt_wire_size(self.damage, self.patch.as_deref()))
    }

    #[inline]
    pub fn depth(&self) -> u16 {
        self.patch.as_deref().map_or(0, ComponentPatch::depth)
    }

    #[inline]
    pub fn hash(&self) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        h = mix_u64(h, self.item as u64);
        h = mix_u64(h, self.count as u64);
        h = mix_u64(h, self.damage as u64);
        if let Some(p) = &self.patch {
            h = mix_u64(h, p.hash());
        }
        h
    }
}

impl PartialEq for ItemTemplate {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.item == other.item
            && self.count == other.count
            && self.damage == other.damage
            && ComponentPatch::opt_eq(&self.patch, &other.patch)
    }
}

impl Eq for ItemTemplate {}

/// Immutable `minecraft:container` (`ItemContainerContents`) value.
/// Dense slots `0..=last_non_empty` (max 256), sharing child patches via `Arc`.
#[derive(Debug)]
pub struct ContainerContents {
    slots: Box<[Option<ItemTemplate>]>,
    hash: u64,
    depth: u16,
    wire_size: u32,
}

impl ContainerContents {
    pub fn from_slots(mut slots: Vec<Option<ItemTemplate>>) -> Self {
        if slots.len() > 256 {
            slots.truncate(256);
        }
        while matches!(slots.last(), Some(None)) {
            slots.pop();
        }
        let mut hash = mix_u64(0x517c_c1b7_2722_0a95, slots.len() as u64);
        let mut max_child_depth = 0u16;
        let mut wire_size = varint_len(slots.len() as i32) as u32;
        for (i, opt) in slots.iter().enumerate() {
            wire_size = wire_size.saturating_add(1);
            if let Some(t) = opt {
                hash = mix_u64(hash, (i as u64).wrapping_add(1));
                hash = mix_u64(hash, t.hash());
                max_child_depth = max_child_depth.max(t.depth());
                wire_size = wire_size.saturating_add(t.wire_size());
            }
        }
        let depth = if slots.is_empty() { 0 } else { max_child_depth.saturating_add(1) };
        Self { slots: slots.into_boxed_slice(), hash, depth, wire_size }
    }

    #[inline]
    pub fn slots(&self) -> &[Option<ItemTemplate>] {
        &self.slots
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    #[inline]
    pub fn hash(&self) -> u64 {
        self.hash
    }

    #[inline]
    pub fn depth(&self) -> u16 {
        self.depth
    }

    #[inline]
    pub fn wire_size(&self) -> u32 {
        self.wire_size
    }
}

impl PartialEq for ContainerContents {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.slots == other.slots
    }
}

impl Eq for ContainerContents {}

/// Immutable item list for `minecraft:bundle_contents` / `minecraft:charged_projectiles`.
#[derive(Debug)]
pub struct ItemListContents {
    items: Box<[ItemTemplate]>,
    selected_item: i32,
    hash: u64,
    depth: u16,
    wire_size: u32,
}

impl ItemListContents {
    pub fn from_items(items: Vec<ItemTemplate>) -> Self {
        Self::from_items_selected(items, -1)
    }

    pub fn from_items_selected(mut items: Vec<ItemTemplate>, selected_item: i32) -> Self {
        if items.len() > 256 {
            items.truncate(256);
        }
        let selected_item = if selected_item >= 0 && (selected_item as usize) < items.len() { selected_item } else { -1 };
        let mut hash = mix_u64(0x9e37_79b9_7f4a_7c15, items.len() as u64);
        let mut max_child_depth = 0u16;
        let mut wire_size = varint_len(items.len() as i32) as u32;
        for t in &items {
            hash = mix_u64(hash, t.hash());
            max_child_depth = max_child_depth.max(t.depth());
            wire_size = wire_size.saturating_add(t.wire_size());
        }
        let depth = if items.is_empty() { 0 } else { max_child_depth.saturating_add(1) };
        Self { items: items.into_boxed_slice(), selected_item, hash, depth, wire_size }
    }

    #[inline]
    pub fn items(&self) -> &[ItemTemplate] {
        &self.items
    }

    #[inline]
    pub fn selected_item(&self) -> i32 {
        self.selected_item
    }

    #[inline]
    pub fn hash(&self) -> u64 {
        self.hash
    }

    #[inline]
    pub fn depth(&self) -> u16 {
        self.depth
    }

    #[inline]
    pub fn wire_size(&self) -> u32 {
        self.wire_size
    }
}

impl PartialEq for ItemListContents {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash && self.items == other.items
    }
}

impl Eq for ItemListContents {}

#[inline]
fn mix_u64(h: u64, v: u64) -> u64 {
    (h ^ v).wrapping_mul(0x0000_0100_0000_01b3)
}

#[inline]
fn hash_bytes(mut h: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        h = mix_u64(h, b as u64);
    }
    h
}

fn hash_tag(t: &Tag, depth: u16) -> u64 {
    if depth > MAX_DEPTH {
        return 0;
    }
    match t {
        Tag::Byte(v) => mix_u64(1, *v as u64),
        Tag::Short(v) => mix_u64(2, *v as u64),
        Tag::Int(v) => mix_u64(3, *v as u64),
        Tag::Long(v) => mix_u64(4, *v as u64),
        Tag::Float(v) => mix_u64(5, v.to_bits() as u64),
        Tag::Double(v) => mix_u64(6, v.to_bits()),
        Tag::ByteArray(v) => {
            let mut h = mix_u64(7, v.len() as u64);
            for &b in v {
                h = mix_u64(h, b as u64);
            }
            h
        }
        Tag::String(s) => hash_bytes(mix_u64(8, s.len() as u64), s.as_bytes()),
        Tag::List(l) => {
            let mut h = mix_u64(9, l.len() as u64);
            for x in l {
                h = mix_u64(h, hash_tag(x, depth + 1));
            }
            h
        }
        Tag::Compound(c) => {
            // Order-independent combine so compounds with reordered keys hash identically.
            let mut acc = 0u64;
            for (k, v) in c {
                let kh = hash_bytes(0x9e37_79b9_7f4a_7c15, k.as_bytes());
                let vh = hash_tag(v, depth + 1);
                acc = acc.wrapping_add(mix_u64(kh, vh));
            }
            mix_u64(mix_u64(10, c.len() as u64), acc)
        }
        Tag::IntArray(v) => {
            let mut h = mix_u64(11, v.len() as u64);
            for &x in v {
                h = mix_u64(h, x as u64);
            }
            h
        }
        Tag::LongArray(v) => {
            let mut h = mix_u64(12, v.len() as u64);
            for &x in v {
                h = mix_u64(h, x as u64);
            }
            h
        }
    }
}

fn estimate_tag_bytes(t: &Tag, depth: u16) -> u32 {
    if depth > MAX_DEPTH {
        return 1;
    }
    match t {
        Tag::Byte(_) => 2,
        Tag::Short(_) => 3,
        Tag::Int(_) | Tag::Float(_) => 5,
        Tag::Long(_) | Tag::Double(_) => 9,
        Tag::ByteArray(v) => 5u32.saturating_add(v.len().min(u32::MAX as usize) as u32),
        Tag::String(s) => 3u32.saturating_add(s.len().min(u32::MAX as usize) as u32),
        Tag::IntArray(v) => 5u32.saturating_add((v.len() as u32).saturating_mul(4)),
        Tag::LongArray(v) => 5u32.saturating_add((v.len() as u32).saturating_mul(8)),
        Tag::List(l) => {
            let mut n = 6u32;
            for x in l {
                n = n.saturating_add(estimate_tag_bytes(x, depth + 1));
                if n >= MAX_ITEM_WIRE_BYTES {
                    return n;
                }
            }
            n
        }
        Tag::Compound(c) => {
            let mut n = 2u32;
            for (k, v) in c {
                n = n
                    .saturating_add(3)
                    .saturating_add(k.len().min(u32::MAX as usize) as u32)
                    .saturating_add(estimate_tag_bytes(v, depth + 1));
                if n >= MAX_ITEM_WIRE_BYTES {
                    return n;
                }
            }
            n
        }
    }
}

/// Value of an added data component in a `ComponentPatch`.
#[derive(Clone, Debug)]
pub enum ComponentVal {
    Nbt(Tag),
    Wire(Bytes),
    /// Typed `minecraft:container` (`ItemContainerContents`), DAG-shared via `Arc`.
    Container(Arc<ContainerContents>),
    /// Typed `minecraft:bundle_contents` / `minecraft:charged_projectiles`, DAG-shared via `Arc`.
    ItemList(Arc<ItemListContents>),
}

impl ComponentVal {
    #[inline]
    fn hash(&self) -> u64 {
        match self {
            ComponentVal::Nbt(t) => mix_u64(0x11, hash_tag(t, 0)),
            ComponentVal::Wire(b) => hash_bytes(mix_u64(0x22, b.len() as u64), b),
            ComponentVal::Container(c) => mix_u64(0x33, c.hash()),
            ComponentVal::ItemList(l) => mix_u64(0x44, l.hash()),
        }
    }

    #[inline]
    fn depth(&self) -> u16 {
        match self {
            ComponentVal::Container(c) => c.depth(),
            ComponentVal::ItemList(l) => l.depth(),
            _ => 0,
        }
    }

    #[inline]
    fn wire_size(&self) -> u32 {
        match self {
            ComponentVal::Nbt(t) => estimate_tag_bytes(t, 0),
            ComponentVal::Wire(b) => b.len().min(u32::MAX as usize) as u32,
            ComponentVal::Container(c) => c.wire_size(),
            ComponentVal::ItemList(l) => l.wire_size(),
        }
    }

    pub fn to_nbt_cow(&self) -> Option<Cow<'_, Tag>> {
        let mut budget = DEFAULT_NBT_BUDGET;
        match self {
            ComponentVal::Nbt(t) => Some(Cow::Borrowed(t)),
            ComponentVal::Container(c) => Some(Cow::Owned(ComponentPatch::container_to_nbt(c, &mut budget))),
            ComponentVal::ItemList(l) => Some(Cow::Owned(ComponentPatch::item_list_to_nbt(l, &mut budget))),
            ComponentVal::Wire(raw) => Some(Cow::Owned(wire_bytes_to_nbt(raw))),
        }
    }
}

const WIRE_FALLBACK_KEY: &str = "__rine_wire";
const WIRE_UNKNOWN_ID_PREFIX: &str = "__rine_wire_id:";

fn wire_bytes_to_nbt(raw: &[u8]) -> Tag {
    let bytes: Vec<i8> = raw.iter().map(|&b| b as i8).collect();
    Tag::compound().with(WIRE_FALLBACK_KEY, Tag::ByteArray(bytes))
}

fn wire_bytes_from_nbt(tag: &Tag) -> Option<Bytes> {
    let Tag::Compound(fields) = tag else { return None };
    if fields.len() == 1 && fields[0].0 == WIRE_FALLBACK_KEY {
        if let Tag::ByteArray(arr) = &fields[0].1 {
            let bytes: Vec<u8> = arr.iter().map(|&b| b as u8).collect();
            return Some(Bytes::from(bytes));
        }
    }
    None
}

fn tags_eq(a: &Tag, b: &Tag) -> bool {
    match (a, b) {
        (Tag::Byte(x), Tag::Byte(y)) => x == y,
        (Tag::Short(x), Tag::Short(y)) => x == y,
        (Tag::Int(x), Tag::Int(y)) => x == y,
        (Tag::Long(x), Tag::Long(y)) => x == y,
        (Tag::Float(x), Tag::Float(y)) => x.to_bits() == y.to_bits(),
        (Tag::Double(x), Tag::Double(y)) => x.to_bits() == y.to_bits(),
        (Tag::ByteArray(x), Tag::ByteArray(y)) => x == y,
        (Tag::String(x), Tag::String(y)) => x == y,
        (Tag::IntArray(x), Tag::IntArray(y)) => x == y,
        (Tag::LongArray(x), Tag::LongArray(y)) => x == y,
        (Tag::List(x), Tag::List(y)) => x.len() == y.len() && x.iter().zip(y).all(|(u, v)| tags_eq(u, v)),
        (Tag::Compound(x), Tag::Compound(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.iter().find(|(k2, _)| k2 == k).is_some_and(|(_, v2)| tags_eq(v, v2)))
        }
        _ => false,
    }
}

impl PartialEq for ComponentVal {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (ComponentVal::Container(a), ComponentVal::Container(b)) => Arc::ptr_eq(a, b) || a == b,
            (ComponentVal::ItemList(a), ComponentVal::ItemList(b)) => Arc::ptr_eq(a, b) || a == b,
            (ComponentVal::Nbt(a), ComponentVal::Nbt(b)) => tags_eq(a, b),
            (ComponentVal::Wire(a), ComponentVal::Wire(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for ComponentVal {}

#[derive(Clone, Copy, Debug)]
struct PatchMeta {
    hash: u64,
    depth: u16,
    wire_size: u32,
}

/// Sparse component patch stored on `Stack` (everything except positive `minecraft:damage`,
/// which lives inline on `Stack.damage` for zero-allocation wear updates).
/// Lazily caches structural hash, nesting depth, wire size, and encoded wire bytes so
/// `Arc`-shared patches compare in O(1) and encode via single `memcpy`.
#[derive(Debug, Default)]
pub struct ComponentPatch {
    added: Vec<(u32, ComponentVal)>,
    removed: Vec<u32>,
    meta: OnceLock<PatchMeta>,
    wire: OnceLock<Option<Bytes>>,
}

impl Clone for ComponentPatch {
    fn clone(&self) -> Self {
        let meta = OnceLock::new();
        if let Some(&m) = self.meta.get() {
            let _ = meta.set(m);
        }
        let wire = OnceLock::new();
        if let Some(w) = self.wire.get() {
            let _ = wire.set(w.clone());
        }
        Self {
            added: self.added.clone(),
            removed: self.removed.clone(),
            meta,
            wire,
        }
    }
}

impl PartialEq for ComponentPatch {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        if self.added.len() != other.added.len() || self.removed.len() != other.removed.len() {
            return false;
        }
        if self.hash() != other.hash() {
            return false;
        }
        self.removed == other.removed && self.added == other.added
    }
}

impl Eq for ComponentPatch {}

impl ComponentPatch {
    /// O(1) pointer-short-circuiting equality for `Option<Arc<ComponentPatch>>`.
    #[inline]
    pub fn opt_eq(a: &Option<Arc<ComponentPatch>>, b: &Option<Arc<ComponentPatch>>) -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(x), Some(y)) => Arc::ptr_eq(x, y) || x == y,
            _ => false,
        }
    }

    /// O(1) estimated wire size of `DataComponentPatch.STREAM_CODEC` for `(damage, patch)`.
    #[inline]
    pub fn opt_wire_size(damage: u16, patch: Option<&ComponentPatch>) -> u32 {
        let dmg_extra = if damage > 0 { 4u32 } else { 0 };
        match patch {
            None => 2u32 + dmg_extra,
            Some(p) => p.wire_size().saturating_add(dmg_extra),
        }
    }

    #[inline]
    fn invalidate(&mut self) {
        self.meta = OnceLock::new();
        self.wire = OnceLock::new();
    }

    fn meta(&self) -> PatchMeta {
        *self.meta.get_or_init(|| {
            let mut hash = mix_u64(0x2545_f491_4f6c_dd1d, self.added.len() as u64);
            hash = mix_u64(hash, self.removed.len() as u64);
            let mut depth = 0u16;
            let mut wire_size = (varint_len(self.added.len() as i32) as u32)
                .saturating_add(varint_len(self.removed.len() as i32) as u32);
            for (ty, val) in &self.added {
                hash = mix_u64(hash, *ty as u64);
                hash = mix_u64(hash, val.hash());
                depth = depth.max(val.depth());
                wire_size = wire_size
                    .saturating_add(varint_len(*ty as i32) as u32)
                    .saturating_add(val.wire_size());
            }
            for &ty in &self.removed {
                hash = mix_u64(hash, (ty as u64) | (1u64 << 32));
                wire_size = wire_size.saturating_add(varint_len(ty as i32) as u32);
            }
            PatchMeta { hash, depth, wire_size }
        })
    }

    #[inline]
    pub fn hash(&self) -> u64 {
        self.meta().hash
    }

    #[inline]
    pub fn depth(&self) -> u16 {
        self.meta().depth
    }

    #[inline]
    pub fn wire_size(&self) -> u32 {
        self.meta().wire_size
    }

    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty()
    }

    pub fn get(&self, ty: u32) -> Option<&ComponentVal> {
        self.added.binary_search_by_key(&ty, |(k, _)| *k).ok().map(|i| &self.added[i].1)
    }

    pub fn get_nbt(&self, ty: u32) -> Option<&Tag> {
        match self.get(ty)? {
            ComponentVal::Nbt(t) => Some(t),
            _ => None,
        }
    }

    pub fn get_nbt_cow(&self, ty: u32) -> Option<Cow<'_, Tag>> {
        self.get(ty)?.to_nbt_cow()
    }

    pub fn get_container(&self, ty: u32) -> Option<&Arc<ContainerContents>> {
        match self.get(ty)? {
            ComponentVal::Container(c) => Some(c),
            _ => None,
        }
    }

    pub fn get_item_list(&self, ty: u32) -> Option<&Arc<ItemListContents>> {
        match self.get(ty)? {
            ComponentVal::ItemList(l) => Some(l),
            _ => None,
        }
    }

    pub fn is_removed(&self, ty: u32) -> bool {
        self.removed.binary_search(&ty).is_ok()
    }

    pub fn set(&mut self, ty: u32, val: ComponentVal) {
        self.invalidate();
        if let Ok(i) = self.removed.binary_search(&ty) {
            self.removed.remove(i);
        }
        match self.added.binary_search_by_key(&ty, |(k, _)| *k) {
            Ok(i) => self.added[i].1 = val,
            Err(i) => self.added.insert(i, (ty, val)),
        }
    }

    /// Sets a component from NBT, automatically upgrading recursive item containers
    /// (`minecraft:container`, `minecraft:bundle_contents`, `minecraft:charged_projectiles`)
    /// to DAG-shared typed representations.
    pub fn set_nbt(&mut self, ty: u32, tag: Tag) {
        let c = ids();
        if ty == c.container {
            if let Some(contents) = Self::container_from_nbt(&tag, 0) {
                self.set(ty, ComponentVal::Container(Arc::new(contents)));
                return;
            }
        } else if ty == c.bundle_contents || ty == c.charged_projectiles {
            if let Some(list) = Self::item_list_from_nbt(&tag, 0) {
                self.set(ty, ComponentVal::ItemList(Arc::new(list)));
                return;
            }
        }
        self.set(ty, ComponentVal::Nbt(tag));
    }

    pub fn set_container(&mut self, ty: u32, contents: Arc<ContainerContents>) {
        self.set(ty, ComponentVal::Container(contents));
    }

    pub fn remove(&mut self, ty: u32) {
        self.invalidate();
        if let Ok(i) = self.added.binary_search_by_key(&ty, |(k, _)| *k) {
            self.added.remove(i);
        }
        if let Err(i) = self.removed.binary_search(&ty) {
            self.removed.insert(i, ty);
        }
    }

    pub fn clear(&mut self, ty: u32) {
        self.invalidate();
        if let Ok(i) = self.added.binary_search_by_key(&ty, |(k, _)| *k) {
            self.added.remove(i);
        }
        if let Ok(i) = self.removed.binary_search(&ty) {
            self.removed.remove(i);
        }
    }

    /// Copies added components from `src` whose type id satisfies `filter`.
    pub fn merge_added_from(&mut self, src: &ComponentPatch, filter: impl Fn(u32) -> bool) {
        for &(ty, ref val) in &src.added {
            if filter(ty) {
                self.set(ty, val.clone());
            }
        }
    }

    /// Applies all added and removed component entries from `src` onto `self`.
    pub fn apply_patch(&mut self, src: &ComponentPatch) {
        for &(ty, ref val) in &src.added {
            self.set(ty, val.clone());
        }
        for &ty in &src.removed {
            self.remove(ty);
        }
    }

    /// Checks whether every expected component in `self` is identically present on `other`.
    pub fn matches_patch(&self, other: Option<&ComponentPatch>) -> bool {
        let Some(other) = other else {
            return self.added.is_empty();
        };
        self.added.iter().all(|(ty, val)| other.get(*ty).is_some_and(|ov| ov == val))
    }

    /// Collects extra block-entity components (excluding implicit ones in `skip`) as `(name, Tag)`.
    pub fn extra_block_entity_nbt(&self, skip: &[u32]) -> Vec<(String, Tag)> {
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        let mut extra = Vec::new();
        for (ty, val) in &self.added {
            if skip.contains(ty) {
                continue;
            }
            if let (Some(name), Some(tag)) = (reg.name(*ty), val.to_nbt_cow()) {
                extra.push((name.to_string(), tag.into_owned()));
            }
        }
        extra
    }

    /// Lazily encodes `damage == 0` patch bytes for patches `<= MAX_CACHE_WIRE_BYTES`.
    pub(super) fn get_or_init_wire(&self, encode: impl FnOnce(&mut BytesMut)) -> Option<&Bytes> {
        if self.wire_size() > MAX_CACHE_WIRE_BYTES {
            return None;
        }
        self.wire
            .get_or_init(|| {
                let mut buf = BytesMut::with_capacity((self.wire_size() as usize).min(MAX_CACHE_WIRE_BYTES as usize));
                encode(&mut buf);
                Some(buf.freeze())
            })
            .as_ref()
    }

    /// Streams `DataComponentPatch.STREAM_CODEC` entries into `b` without exposing internal storage.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn encode_wire_entries(
        &self,
        b: &mut BytesMut,
        damage: u16,
        depth: u16,
        budget: u32,
        mut encode_nbt: impl FnMut(&mut BytesMut, u32, &Tag, u16, u32) -> bool,
        mut encode_container: impl FnMut(&mut BytesMut, &ContainerContents, u16, u32),
        mut encode_list: impl FnMut(&mut BytesMut, &ItemListContents, u16, u32),
    ) {
        use rine_protocol::Writer;
        let c = ids();
        let dmg_removed = self.is_removed(c.damage);
        let has_damage = damage > 0 && !dmg_removed;

        let mut remaining = budget;
        let mut added_count = i32::from(has_damage);
        let mut flags: [u8; 64] = [0; 64];
        let mut extra_flags: Vec<u8> = if self.added.len() > 64 { vec![0; self.added.len()] } else { Vec::new() };
        let mut nbt_blobs: Vec<(usize, Bytes)> = Vec::new();
        let mut nbt_scratch = BytesMut::new();

        for (idx, (ty, val)) in self.added.iter().enumerate() {
            if *ty == c.damage {
                continue;
            }
            let kind = match val {
                ComponentVal::Container(cc) => {
                    if depth < MAX_DEPTH && cc.wire_size() <= remaining {
                        remaining = remaining.saturating_sub(cc.wire_size());
                        1
                    } else {
                        0
                    }
                }
                ComponentVal::ItemList(il) => {
                    if depth < MAX_DEPTH && il.wire_size() <= remaining {
                        remaining = remaining.saturating_sub(il.wire_size());
                        1
                    } else {
                        0
                    }
                }
                ComponentVal::Wire(raw) => {
                    let len = raw.len().min(u32::MAX as usize) as u32;
                    if depth <= MAX_DEPTH && len <= remaining {
                        remaining = remaining.saturating_sub(len);
                        1
                    } else {
                        0
                    }
                }
                ComponentVal::Nbt(tag) => {
                    nbt_scratch.clear();
                    if depth <= MAX_DEPTH && encode_nbt(&mut nbt_scratch, *ty, tag, depth, remaining) {
                        let len = nbt_scratch.len().min(u32::MAX as usize) as u32;
                        if len <= remaining {
                            remaining = remaining.saturating_sub(len);
                            nbt_blobs.push((idx, nbt_scratch.split().freeze()));
                            2
                        } else {
                            0
                        }
                    } else {
                        0
                    }
                }
            };
            if kind != 0 {
                added_count += 1;
                if idx < 64 {
                    flags[idx] = kind;
                } else {
                    extra_flags[idx] = kind;
                }
            }
        }

        b.w_varint(added_count);
        b.w_varint(self.removed.len() as i32);
        if has_damage {
            b.w_varint(c.damage as i32);
            b.w_varint(damage as i32);
        }

        let mut blob_cursor = 0usize;
        let mut stream_rem = budget;
        for (idx, (ty, val)) in self.added.iter().enumerate() {
            let f = if idx < 64 { flags[idx] } else { extra_flags[idx] };
            if f == 0 {
                continue;
            }
            b.w_varint(*ty as i32);
            if f == 2 {
                let blob = &nbt_blobs[blob_cursor].1;
                blob_cursor += 1;
                b.w_slice(blob);
                stream_rem = stream_rem.saturating_sub(blob.len().min(u32::MAX as usize) as u32);
                continue;
            }
            match val {
                ComponentVal::Container(cc) => {
                    encode_container(b, cc, depth, stream_rem);
                    stream_rem = stream_rem.saturating_sub(cc.wire_size());
                }
                ComponentVal::ItemList(il) => {
                    encode_list(b, il, depth, stream_rem);
                    stream_rem = stream_rem.saturating_sub(il.wire_size());
                }
                ComponentVal::Wire(raw) => {
                    b.w_slice(raw);
                    stream_rem = stream_rem.saturating_sub(raw.len().min(u32::MAX as usize) as u32);
                }
                ComponentVal::Nbt(_) => {}
            }
        }
        for &ty in &self.removed {
            b.w_varint(ty as i32);
        }
    }

    /// Streams `DataComponentExactPredicate.STREAM_CODEC`: `VarInt(count)` followed by `(VarInt(type_id), value)`.
    pub(super) fn encode_exact_predicate_entries(
        &self,
        b: &mut BytesMut,
        mut encode_nbt: impl FnMut(&mut BytesMut, u32, &Tag, u16, u32) -> bool,
        mut encode_container: impl FnMut(&mut BytesMut, &ContainerContents, u16, u32),
        mut encode_list: impl FnMut(&mut BytesMut, &ItemListContents, u16, u32),
    ) {
        use rine_protocol::Writer;
        let mut blobs: Vec<(u32, Bytes)> = Vec::with_capacity(self.added.len());
        let mut scratch = BytesMut::new();
        for (ty, val) in &self.added {
            scratch.clear();
            let ok = match val {
                ComponentVal::Wire(raw) => {
                    scratch.extend_from_slice(raw);
                    true
                }
                ComponentVal::Container(cc) => {
                    encode_container(&mut scratch, cc, 1, MAX_ITEM_WIRE_BYTES);
                    true
                }
                ComponentVal::ItemList(il) => {
                    encode_list(&mut scratch, il, 1, MAX_ITEM_WIRE_BYTES);
                    true
                }
                ComponentVal::Nbt(tag) => encode_nbt(&mut scratch, *ty, tag, 0, MAX_ITEM_WIRE_BYTES),
            };
            if ok {
                blobs.push((*ty, scratch.split().freeze()));
            }
        }
        b.w_varint(blobs.len() as i32);
        for (ty, raw) in blobs {
            b.w_varint(ty as i32);
            b.w_slice(&raw);
        }
    }

    #[cfg(test)]
    pub(super) fn encode_delimited_for_test(&self, out: &mut BytesMut, mut enc: impl FnMut(&mut BytesMut, u32, &ComponentVal) -> bool) {
        use rine_protocol::Writer;
        out.w_varint(self.added.len() as i32);
        out.w_varint(self.removed.len() as i32);
        for (ty, val) in &self.added {
            let mut body = BytesMut::new();
            assert!(enc(&mut body, *ty, val));
            out.w_varint(*ty as i32);
            out.w_varint(body.len() as i32);
            out.w_slice(&body);
        }
        for &ty in &self.removed {
            out.w_varint(ty as i32);
        }
    }

    pub(super) fn item_from_nbt(t: &Tag, depth: u16) -> Option<ItemTemplate> {
        if depth > MAX_DEPTH {
            return None;
        }
        let reg = rine_data::get().registries.reg("minecraft:item");
        if let Tag::String(s) = t {
            let item = reg.id_with_default_ns(s)?;
            return (item != 0).then_some(ItemTemplate { item, count: 1, damage: 0, patch: None });
        }
        let item = reg.id_with_default_ns(t.get_str("id")?)?;
        let count = t.get_int_or("count", 1);
        if item == 0 || !(1..=99).contains(&count) {
            return None;
        }
        let (damage, patch) = t.get("components").map(|c| Self::from_nbt_at(c, depth)).unwrap_or((0, None));
        Some(ItemTemplate { item, count, damage, patch: patch.map(Arc::new) })
    }

    pub(super) fn item_to_nbt(tpl: &ItemTemplate, budget: &mut usize) -> Option<Tag> {
        if *budget < 3 {
            return None;
        }
        *budget -= 3;
        let reg = rine_data::get().registries.reg("minecraft:item");
        let mut c = Tag::compound()
            .with("id", Tag::String(reg.name(tpl.item).unwrap_or("minecraft:air").to_string()))
            .with("count", Tag::Int(tpl.count));
        if let Some(comps) = Self::to_nbt_budgeted(tpl.damage, tpl.patch.as_deref(), budget) {
            c.put("components", comps);
        }
        Some(c)
    }

    pub(super) fn container_from_nbt(tag: &Tag, depth: u16) -> Option<ContainerContents> {
        let Tag::List(entries) = tag else { return None };
        let mut max_slot: Option<usize> = None;
        let mut parsed: Vec<(usize, ItemTemplate)> = Vec::with_capacity(entries.len().min(256));
        for e in entries {
            let Some(slot) = e.get("slot").and_then(|t| t.as_int()) else { continue };
            if !(0..256).contains(&slot) {
                continue;
            }
            let Some(item_tag) = e.get("item") else { continue };
            let Some(tpl) = Self::item_from_nbt(item_tag, depth.saturating_add(1)) else { continue };
            let s = slot as usize;
            max_slot = Some(max_slot.map_or(s, |m| m.max(s)));
            parsed.push((s, tpl));
        }
        let Some(last) = max_slot else {
            return Some(ContainerContents::from_slots(Vec::new()));
        };
        let mut slots = vec![None; (last + 1).min(256)];
        for (s, tpl) in parsed {
            if s < slots.len() {
                slots[s] = Some(tpl);
            }
        }
        Some(ContainerContents::from_slots(slots))
    }

    pub(super) fn container_to_nbt(cc: &ContainerContents, budget: &mut usize) -> Tag {
        let mut entries = Vec::new();
        for (i, opt) in cc.slots().iter().enumerate() {
            let Some(tpl) = opt else { continue };
            if *budget < 2 {
                break;
            }
            *budget -= 2;
            let Some(item_tag) = Self::item_to_nbt(tpl, budget) else { break };
            entries.push(Tag::compound().with("slot", Tag::Int(i as i32)).with("item", item_tag));
        }
        Tag::List(entries)
    }

    pub(super) fn item_list_from_nbt(tag: &Tag, depth: u16) -> Option<ItemListContents> {
        let Tag::List(entries) = tag else { return None };
        let items: Vec<ItemTemplate> = entries
            .iter()
            .take(256)
            .filter_map(|e| Self::item_from_nbt(e, depth.saturating_add(1)))
            .collect();
        Some(ItemListContents::from_items(items))
    }

    pub(super) fn item_list_to_nbt(il: &ItemListContents, budget: &mut usize) -> Tag {
        let mut entries = Vec::with_capacity(il.items().len());
        for tpl in il.items() {
            let Some(item_tag) = Self::item_to_nbt(tpl, budget) else { break };
            entries.push(item_tag);
        }
        Tag::List(entries)
    }

    pub fn to_nbt_budgeted(damage: u16, patch: Option<&ComponentPatch>, budget: &mut usize) -> Option<Tag> {
        if *budget == 0 {
            return None;
        }
        let c = ids();
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        let dmg_removed = patch.is_some_and(|p| p.is_removed(c.damage));
        let mut fields: Vec<(String, Tag)> = Vec::new();
        if damage > 0 && !dmg_removed {
            *budget = budget.saturating_sub(1);
            fields.push(("minecraft:damage".to_string(), Tag::Int(i32::from(damage))));
        }
        if let Some(p) = patch {
            for (ty, val) in &p.added {
                if *ty == c.damage || *budget == 0 {
                    continue;
                }
                let Some(name) = reg.name(*ty) else {
                    if let ComponentVal::Wire(raw) = val {
                        *budget = budget.saturating_sub(1);
                        fields.push((format!("{WIRE_UNKNOWN_ID_PREFIX}{ty}"), wire_bytes_to_nbt(raw)));
                    }
                    continue;
                };
                match val {
                    ComponentVal::Nbt(tag) => {
                        *budget = budget.saturating_sub(1);
                        fields.push((name.to_string(), tag.clone()));
                    }
                    ComponentVal::Container(cc) => {
                        fields.push((name.to_string(), Self::container_to_nbt(cc, budget)));
                    }
                    ComponentVal::ItemList(il) => {
                        fields.push((name.to_string(), Self::item_list_to_nbt(il, budget)));
                    }
                    ComponentVal::Wire(raw) => {
                        *budget = budget.saturating_sub(1);
                        fields.push((name.to_string(), wire_bytes_to_nbt(raw)));
                    }
                }
            }
            for &ty in &p.removed {
                if *budget == 0 {
                    break;
                }
                if let Some(name) = reg.name(ty) {
                    *budget = budget.saturating_sub(1);
                    fields.push((format!("!{name}"), Tag::compound()));
                }
            }
        }
        if fields.is_empty() { None } else { Some(Tag::Compound(fields)) }
    }

    pub fn from_nbt_at(tag: &Tag, depth: u16) -> (u16, Option<ComponentPatch>) {
        if depth > MAX_DEPTH {
            return (0, None);
        }
        let Tag::Compound(fields) = tag else { return (0, None) };
        let c = ids();
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        let mut damage = 0u16;
        let mut patch = ComponentPatch::default();
        for (k, v) in fields {
            if let Some(rest) = k.strip_prefix('!') {
                if let Some(ty) = reg.id_with_default_ns(rest) {
                    patch.remove(ty);
                }
                continue;
            }
            if let Some(id_str) = k.strip_prefix(WIRE_UNKNOWN_ID_PREFIX) {
                if let (Ok(ty), Some(raw)) = (id_str.parse::<u32>(), wire_bytes_from_nbt(v)) {
                    patch.set(ty, ComponentVal::Wire(raw));
                }
                continue;
            }
            let Some(ty) = reg.id_with_default_ns(k) else { continue };
            if let Some(raw) = wire_bytes_from_nbt(v) {
                patch.set(ty, ComponentVal::Wire(raw));
                continue;
            }
            if ty == c.damage {
                damage = v.as_int().unwrap_or(0).clamp(0, u16::MAX as i32) as u16;
            } else if ty == c.container {
                if let Some(cc) = Self::container_from_nbt(v, depth) {
                    patch.set_container(ty, Arc::new(cc));
                }
            } else if ty == c.bundle_contents || ty == c.charged_projectiles {
                if let Some(il) = Self::item_list_from_nbt(v, depth) {
                    patch.set(ty, ComponentVal::ItemList(Arc::new(il)));
                }
            } else {
                patch.set(ty, ComponentVal::Nbt(v.clone()));
            }
        }
        let out = if patch.is_empty() { None } else { Some(patch) };
        (damage, out)
    }
}

// ---------------------------------------------------------------- NBT helpers

/// Encodes `damage` + `patch` into the vanilla `components` compound tag.
pub fn patch_to_nbt(damage: u16, patch: Option<&ComponentPatch>) -> Option<Tag> {
    let mut budget = DEFAULT_NBT_BUDGET;
    ComponentPatch::to_nbt_budgeted(damage, patch, &mut budget)
}

/// Budgeted NBT encoding of `damage` + `patch` so deep DAGs cannot OOM saves or `/data`.
pub fn patch_to_nbt_budgeted(damage: u16, patch: Option<&ComponentPatch>, budget: &mut usize) -> Option<Tag> {
    ComponentPatch::to_nbt_budgeted(damage, patch, budget)
}

/// Decodes a vanilla `components` compound tag into `(damage, Option<ComponentPatch>)`.
pub fn patch_from_nbt(tag: &Tag) -> (u16, Option<ComponentPatch>) {
    ComponentPatch::from_nbt_at(tag, 0)
}

/// Builds a `ComponentPatch` from parsed command item components (`[(name, Option<Tag>)]`).
pub fn patch_from_cmd_args(comps: &[(String, Option<Tag>)]) -> Result<(u16, Option<ComponentPatch>), String> {
    let c = ids();
    let reg = rine_data::get().registries.reg("minecraft:data_component_type");
    let mut damage = 0u16;
    let mut patch = ComponentPatch::default();
    for (k, val) in comps {
        let Some(ty) = reg.id_with_default_ns(k) else {
            return Err(k.clone());
        };
        match val {
            None => {
                if ty == c.damage {
                    damage = 0;
                }
                patch.remove(ty);
            }
            Some(tag) => {
                if ty == c.damage {
                    damage = tag.as_int().unwrap_or(0).clamp(0, u16::MAX as i32) as u16;
                } else {
                    patch.set_nbt(ty, tag.clone());
                }
            }
        }
    }
    let out = if patch.is_empty() { None } else { Some(patch) };
    Ok((damage, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nbt_round_trip_preserves_components() {
        rine_data::init();
        let c = ids();
        let mut patch = ComponentPatch::default();
        patch.set_nbt(c.custom_name, Tag::String("Excalibur".into()));
        patch.set_nbt(c.enchantments, Tag::compound().with("minecraft:sharpness", Tag::Int(5)));
        patch.set_nbt(c.unbreakable, Tag::compound());
        let nbt = patch_to_nbt(12, Some(&patch)).unwrap();
        let (dmg, back) = patch_from_nbt(&nbt);
        assert_eq!(dmg, 12);
        assert_eq!(back.unwrap(), patch);
    }

    #[test]
    fn wire_fallback_persists_through_nbt_round_trip() {
        rine_data::init();
        let c = ids();
        let mut patch = ComponentPatch::default();
        let raw_known = Bytes::from_static(&[0xDE, 0xAD, 0xBE, 0xEF, 0x01]);
        let raw_unknown = Bytes::from_static(&[0x01, 0x02, 0x03]);
        patch.set(c.custom_data, ComponentVal::Wire(raw_known.clone()));
        patch.set(9999, ComponentVal::Wire(raw_unknown.clone()));

        let nbt = patch_to_nbt(0, Some(&patch)).expect("wire components serialized");
        let (dmg, back) = patch_from_nbt(&nbt);
        assert_eq!(dmg, 0);
        let back = back.expect("restored patch");
        assert_eq!(back.get(c.custom_data), Some(&ComponentVal::Wire(raw_known)));
        assert_eq!(back.get(9999), Some(&ComponentVal::Wire(raw_unknown)));
        assert_eq!(back, patch);

        // Also survives inside a chest/stack container save/load
        let chest = rine_data::get().items.by_name("chest").unwrap().id;
        let stick = rine_data::get().items.by_name("stick").unwrap().id;
        let inner = crate::stack::Stack::with_patch(stick, 1, 0, Some(patch));
        let mut outer = crate::stack::Stack::new(chest, 1);
        outer.set_container(Arc::new(crate::stack::Stack::build_container(&[inner.clone()])));
        let saved = outer.to_nbt();
        let loaded = crate::stack::Stack::from_nbt(&saved).expect("loaded chest");
        assert_eq!(loaded, outer);
        assert_eq!(loaded.container_items(27).unwrap()[0], inner);
    }

    #[test]
    fn all_122_vanilla_data_component_types_registered_and_unique() {
        rine_data::init();
        let reg = rine_data::get().registries.reg("minecraft:data_component_type");
        let c = ids();
        let all: [u32; 122] = [
            c.custom_data, c.max_stack_size, c.max_damage, c.damage, c.unbreakable, c.use_effects,
            c.custom_name, c.minimum_attack_charge, c.damage_type, c.item_name, c.item_model, c.lore,
            c.rarity, c.enchantments, c.can_place_on, c.can_break, c.attribute_modifiers, c.custom_model_data,
            c.tooltip_display, c.enchantable, c.repair_cost, c.repairable, c.creative_slot_lock,
            c.enchantment_glint_override, c.intangible_projectile, c.glider, c.tooltip_style,
            c.additional_trade_cost, c.stored_enchantments, c.dye, c.dyed_color, c.map_id,
            c.map_decorations, c.map_post_processing, c.charged_projectiles, c.bundle_contents,
            c.potion_contents, c.potion_duration_scale, c.suspicious_stew_effects, c.instrument,
            c.writable_book_content, c.written_book_content, c.debug_stick_state, c.entity_data,
            c.bucket_entity_data, c.block_entity_data, c.ominous_bottle_amplifier, c.recipes,
            c.lodestone_tracker, c.firework_explosion, c.fireworks, c.profile, c.note_block_sound,
            c.base_color, c.pot_decorations, c.container, c.block_state, c.lock, c.container_loot,
            c.bees, c.sulfur_cube_content, c.break_sound, c.compostable, c.cooking_fuel,
            c.mob_visibility, c.damage_resistant, c.tool, c.attack_range, c.piercing_weapon,
            c.kinetic_weapon, c.attack_animation, c.interact_animation, c.block_transformer,
            c.villager_food, c.provides_pottery_pattern, c.villager_variant, c.wolf_variant,
            c.wolf_sound_variant, c.wolf_collar, c.fox_variant, c.salmon_size, c.parrot_variant,
            c.tropical_fish_pattern, c.tropical_fish_base_color, c.tropical_fish_pattern_color,
            c.mooshroom_variant, c.rabbit_variant, c.pig_variant, c.pig_sound_variant, c.cow_variant,
            c.cow_sound_variant, c.chicken_variant, c.chicken_sound_variant, c.zombie_nautilus_variant,
            c.frog_variant, c.horse_variant, c.llama_variant, c.axolotl_variant, c.cat_variant,
            c.cat_sound_variant, c.cat_collar, c.sheep_color, c.shulker_color, c.sign_text_front,
            c.sign_text_back, c.waxed, c.cushion_color, c.food, c.consumable, c.use_remainder,
            c.use_cooldown, c.weapon, c.equippable, c.death_protection, c.blocks_attacks,
            c.brewing_fuel, c.trim, c.provides_trim_material, c.jukebox_playable, c.banner_patterns,
            c.provides_banner_patterns, c.painting_variant,
        ];
        assert_eq!(reg.entries.len(), 122, "expected 122 vanilla 26.3 data_component_type entries");
        let mut seen = std::collections::BTreeSet::new();
        for id in all {
            assert_ne!(id, u32::MAX, "unregistered component id");
            assert!(seen.insert(id), "duplicate component id {id}");
        }
        assert_eq!(seen.len(), 122);
    }
}
