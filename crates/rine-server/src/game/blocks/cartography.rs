//! Vanilla 26.3 Cartography Table & Map mechanics (`CartographyTableBlock`,
//! `CartographyTableMenu`, `EmptyMapItem`, `MapItem`, `MapItemSavedData`,
//! `MapColor`, `ClientboundMapItemDataPacket`).
//!
//! Block-state `MapColor` IDs, fluid flags, banner colors, and item IDs are
//! precomputed once at startup into flat `OnceLock` arrays for O(1),
//! zero-allocation lookups during progressive map rendering.

use crate::components::{self, DYE_COLORS};
use crate::out;
use crate::stack::Stack;
use ahash::AHashMap;
use bytes::BytesMut;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::sync::OnceLock;

/// `MapPostProcessing.LOCK.id()`.
pub const MAP_POST_LOCK: i32 = 0;
/// `MapPostProcessing.SCALE.id()`.
pub const MAP_POST_SCALE: i32 = 1;
/// `MapItemSavedData.MAX_SCALE`.
pub const MAX_MAP_SCALE: u8 = 4;
/// `MapItemSavedData.TRACKED_DECORATION_LIMIT`.
pub const TRACKED_DECORATION_LIMIT: usize = 256;

/// `MapColor` IDs used by `MapItem.update` (`MapColor.java`).
mod map_color {
    pub const NONE: u8 = 0;
    pub const GRASS: u8 = 1;
    pub const SAND: u8 = 2;
    pub const WOOL: u8 = 3;
    pub const FIRE: u8 = 4;
    pub const ICE: u8 = 5;
    pub const METAL: u8 = 6;
    pub const PLANT: u8 = 7;
    pub const SNOW: u8 = 8;
    pub const CLAY: u8 = 9;
    pub const DIRT: u8 = 10;
    pub const STONE: u8 = 11;
    pub const WATER: u8 = 12;
    pub const WOOD: u8 = 13;
    pub const QUARTZ: u8 = 14;
    pub const COLOR_ORANGE: u8 = 15;
    pub const COLOR_MAGENTA: u8 = 16;
    pub const COLOR_LIGHT_BLUE: u8 = 17;
    pub const COLOR_YELLOW: u8 = 18;
    pub const COLOR_LIGHT_GREEN: u8 = 19;
    pub const COLOR_PINK: u8 = 20;
    pub const COLOR_GRAY: u8 = 21;
    pub const COLOR_LIGHT_GRAY: u8 = 22;
    pub const COLOR_CYAN: u8 = 23;
    pub const COLOR_PURPLE: u8 = 24;
    pub const COLOR_BLUE: u8 = 25;
    pub const COLOR_BROWN: u8 = 26;
    pub const COLOR_GREEN: u8 = 27;
    pub const COLOR_RED: u8 = 28;
    pub const COLOR_BLACK: u8 = 29;
    pub const GOLD: u8 = 30;
    pub const DIAMOND: u8 = 31;
    pub const LAPIS: u8 = 32;
    pub const EMERALD: u8 = 33;
    pub const PODZOL: u8 = 34;
    pub const NETHER: u8 = 35;
    pub const TERRACOTTA_WHITE: u8 = 36;
    pub const TERRACOTTA_ORANGE: u8 = 37;
    pub const TERRACOTTA_MAGENTA: u8 = 38;
    pub const TERRACOTTA_LIGHT_BLUE: u8 = 39;
    pub const TERRACOTTA_YELLOW: u8 = 40;
    pub const TERRACOTTA_LIGHT_GREEN: u8 = 41;
    pub const TERRACOTTA_PINK: u8 = 42;
    pub const TERRACOTTA_GRAY: u8 = 43;
    pub const TERRACOTTA_LIGHT_GRAY: u8 = 44;
    pub const TERRACOTTA_CYAN: u8 = 45;
    pub const TERRACOTTA_PURPLE: u8 = 46;
    pub const TERRACOTTA_BLUE: u8 = 47;
    pub const TERRACOTTA_BROWN: u8 = 48;
    pub const TERRACOTTA_GREEN: u8 = 49;
    pub const TERRACOTTA_RED: u8 = 50;
    pub const TERRACOTTA_BLACK: u8 = 51;
    pub const CRIMSON_NYLIUM: u8 = 52;
    pub const CRIMSON_STEM: u8 = 53;
    pub const WARPED_NYLIUM: u8 = 55;
    pub const WARPED_STEM: u8 = 56;
    pub const WARPED_WART_BLOCK: u8 = 58;
    pub const DEEPSLATE: u8 = 59;
    pub const RAW_IRON: u8 = 60;
    pub const GLOW_LICHEN: u8 = 61;

    /// `MapColor.Brightness` IDs.
    pub const BRIGHT_LOW: u8 = 0;
    pub const BRIGHT_NORMAL: u8 = 1;
    pub const BRIGHT_HIGH: u8 = 2;

    #[inline]
    pub const fn packed(color: u8, brightness: u8) -> u8 {
        (color << 2) | (brightness & 3)
    }
}

struct CartographyLut {
    cartography_flag: Vec<bool>,
    state_map_color: Vec<u8>,
    state_is_fluid: Vec<bool>,
    /// Banner dye color index (0..16) for banner block states.
    state_banner_color: Vec<Option<u8>>,
    paper_id: u32,
    empty_map_id: u32,
    filled_map_id: u32,
    glass_pane_id: u32,
    extendable_map: Vec<bool>,
    map_invisibility_equip: Vec<bool>,
    deco_player: u32,
    deco_player_off_map: u32,
    deco_player_off_limits: u32,
    deco_banners: [u32; 16],
}

static LUT: OnceLock<CartographyLut> = OnceLock::new();

fn dye_map_color(color: &str) -> Option<u8> {
    use map_color::*;
    Some(match color {
        "white" => SNOW,
        "orange" => COLOR_ORANGE,
        "magenta" => COLOR_MAGENTA,
        "light_blue" => COLOR_LIGHT_BLUE,
        "yellow" => COLOR_YELLOW,
        "lime" => COLOR_LIGHT_GREEN,
        "pink" => COLOR_PINK,
        "gray" => COLOR_GRAY,
        "light_gray" => COLOR_LIGHT_GRAY,
        "cyan" => COLOR_CYAN,
        "purple" => COLOR_PURPLE,
        "blue" => COLOR_BLUE,
        "brown" => COLOR_BROWN,
        "green" => COLOR_GREEN,
        "red" => COLOR_RED,
        "black" => COLOR_BLACK,
        _ => return None,
    })
}

fn terracotta_map_color(color: &str) -> Option<u8> {
    use map_color::*;
    Some(match color {
        "white" => TERRACOTTA_WHITE,
        "orange" => TERRACOTTA_ORANGE,
        "magenta" => TERRACOTTA_MAGENTA,
        "light_blue" => TERRACOTTA_LIGHT_BLUE,
        "yellow" => TERRACOTTA_YELLOW,
        "lime" => TERRACOTTA_LIGHT_GREEN,
        "pink" => TERRACOTTA_PINK,
        "gray" => TERRACOTTA_GRAY,
        "light_gray" => TERRACOTTA_LIGHT_GRAY,
        "cyan" => TERRACOTTA_CYAN,
        "purple" => TERRACOTTA_PURPLE,
        "blue" => TERRACOTTA_BLUE,
        "brown" => TERRACOTTA_BROWN,
        "green" => TERRACOTTA_GREEN,
        "red" => TERRACOTTA_RED,
        "black" => TERRACOTTA_BLACK,
        _ => return None,
    })
}

fn classify_block_map_color(short: &str, is_air: bool) -> u8 {
    use map_color::*;
    if is_air
        || matches!(
            short,
            "glass" | "glass_pane" | "barrier" | "light" | "structure_void" | "torch"
                | "wall_torch" | "soul_torch" | "soul_wall_torch" | "redstone_torch"
                | "redstone_wall_torch" | "ladder" | "lever" | "tripwire" | "tripwire_hook"
                | "redstone_wire" | "flower_pot" | "iron_bars" | "chain" | "end_rod"
        )
        || short.ends_with("_stained_glass_pane")
        || short.ends_with("_button")
        || short.ends_with("_candle")
    {
        return NONE;
    }
    if short == "water" || short == "bubble_column" || short == "kelp" || short == "kelp_plant" || short == "seagrass" || short == "tall_seagrass" {
        return WATER;
    }
    if short == "lava" || short == "fire" || short == "soul_fire" || short == "tnt" {
        return FIRE;
    }
    if short == "grass_block" || short == "slime_block" {
        return GRASS;
    }
    if short == "sand" || short == "sandstone" || short.contains("sandstone") || short == "birch_planks" || short == "end_stone" || short == "end_stone_bricks" || short == "bone_block" || short == "glowstone" || short == "scaffolding" || short == "turtle_egg" {
        return SAND;
    }
    if short == "podzol" || short == "spruce_planks" || short == "oak_log" || short == "camp_fire" || short == "campfire" {
        return PODZOL;
    }
    if short == "dirt" || short == "coarse_dirt" || short == "rooted_dirt" || short == "farmland" || short == "dirt_path" || short == "granite" || short == "jungle_planks" || short == "packed_mud" {
        return DIRT;
    }
    if short == "snow" || short == "snow_block" || short == "powder_snow" {
        return SNOW;
    }
    if short == "ice" || short == "packed_ice" || short == "blue_ice" || short == "frosted_ice" {
        return ICE;
    }
    if short == "clay" || short == "infested_stone" {
        return CLAY;
    }
    if short == "cobweb" || short == "mushroom_stem" {
        return WOOL;
    }
    if short == "iron_block" || short == "anvil" || short == "chipped_anvil" || short == "damaged_anvil" || short == "grindstone" || short == "brewing_stand" || short == "heavy_weighted_pressure_plate" {
        return METAL;
    }
    if short == "gold_block" || short == "raw_gold_block" || short == "light_weighted_pressure_plate" || short == "bell" {
        return GOLD;
    }
    if short == "diamond_block" || short == "beacon" || short == "prismarine_bricks" || short == "dark_prismarine" {
        return DIAMOND;
    }
    if short == "lapis_block" {
        return LAPIS;
    }
    if short == "emerald_block" {
        return EMERALD;
    }
    if short == "quartz_block" || short == "diorite" || short == "sea_lantern" || short == "target" || short == "calcite" {
        return QUARTZ;
    }
    if short == "raw_iron_block" {
        return RAW_IRON;
    }
    if short == "glow_lichen" {
        return GLOW_LICHEN;
    }
    if short.contains("deepslate") || short == "cobbled_deepslate" || short == "reinforced_deepslate" {
        return DEEPSLATE;
    }
    if short == "netherrack" || short == "nether_bricks" || short == "red_nether_bricks" || short == "nether_wart_block" || short == "magma_block" || short == "crimson_roots" {
        return NETHER;
    }
    if short == "crimson_nylium" {
        return CRIMSON_NYLIUM;
    }
    if short.starts_with("crimson_") {
        return CRIMSON_STEM;
    }
    if short == "warped_nylium" {
        return WARPED_NYLIUM;
    }
    if short == "warped_wart_block" {
        return WARPED_WART_BLOCK;
    }
    if short.starts_with("warped_") {
        return WARPED_STEM;
    }
    if short == "terracotta" {
        return COLOR_ORANGE;
    }
    if let Some(c) = short.strip_suffix("_terracotta") {
        if let Some(mc) = terracotta_map_color(c) {
            return mc;
        }
    }
    for suffix in ["_wool", "_carpet", "_concrete", "_concrete_powder", "_stained_glass", "_bed", "_shulker_box", "_glazed_terracotta", "_banner", "_wall_banner"] {
        if let Some(c) = short.strip_suffix(suffix) {
            if let Some(mc) = dye_map_color(c) {
                return mc;
            }
        }
    }
    if short.ends_with("_leaves") || short.ends_with("_sapling") || short.contains("grass") || short.contains("fern") || short.contains("vine") || short == "cactus" || short == "sugar_cane" || short == "bamboo" || short == "lily_pad" || short == "moss_block" || short == "moss_carpet" || short == "wheat" || short == "carrots" || short == "potatoes" || short == "beetroots" || short == "sweet_berry_bush" {
        return PLANT;
    }
    if short.ends_with("_planks") || short.ends_with("_log") || short.ends_with("_wood") || short.ends_with("_fence") || short.ends_with("_fence_gate") || short.ends_with("_door") || short.ends_with("_trapdoor") || short.ends_with("_sign") || short.ends_with("_slab") && short.contains("oak") || short == "crafting_table" || short == "bookshelf" || short == "loom" || short == "cartography_table" || short == "barrel" || short == "chest" || short == "trapped_chest" || short == "lectern" || short == "jukebox" || short == "note_block" || short == "composter" {
        return WOOD;
    }
    if short == "obsidian" || short == "crying_obsidian" || short == "blackstone" || short == "basalt" || short == "coal_block" || short == "netherite_block" || short == "sculk" || short == "end_portal_frame" {
        return COLOR_BLACK;
    }
    if short == "red_sand" || short == "red_sandstone" || short == "copper_block" || short == "pumpkin" || short == "carved_pumpkin" || short == "jack_o_lantern" || short == "honey_block" {
        return COLOR_ORANGE;
    }
    if short == "bricks" || short == "red_mushroom_block" || short == "redstone_block" {
        return COLOR_RED;
    }
    if short == "brown_mushroom_block" || short == "soul_sand" || short == "soul_soil" || short == "dark_oak_planks" {
        return COLOR_BROWN;
    }
    if short == "mycelium" || short == "purpur_block" || short == "amethyst_block" {
        return COLOR_PURPLE;
    }
    if short == "hay_block" || short == "sponge" || short == "wet_sponge" || short == "bee_nest" || short == "beehive" || short == "bamboo_planks" {
        return COLOR_YELLOW;
    }
    if short == "prismarine" || short == "oxidized_copper" {
        return COLOR_CYAN;
    }
    STONE
}

fn lut() -> &'static CartographyLut {
    LUT.get_or_init(|| {
        let data = rine_data::get();
        let n_states = data.blocks.states.len();
        let mut cartography_flag = vec![false; n_states];
        let mut state_map_color = vec![map_color::NONE; n_states];
        let mut state_is_fluid = vec![false; n_states];
        let mut state_banner_color = vec![None; n_states];

        for s in 0..n_states {
            let sid = s as u16;
            let blk = data.blocks.block_of(sid);
            let short = blk.name.strip_prefix("minecraft:").unwrap_or(&blk.name);
            if short == "cartography_table" {
                cartography_flag[s] = true;
            }
            let is_air = data.blocks.is_air(sid);
            state_map_color[s] = classify_block_map_color(short, is_air);
            state_is_fluid[s] = short == "water"
                || short == "lava"
                || short == "bubble_column"
                || short == "kelp"
                || short == "kelp_plant"
                || short == "seagrass"
                || short == "tall_seagrass"
                || data.blocks.get_prop(sid, "waterlogged") == Some("true");
            if let Some(c) = short.strip_suffix("_wall_banner").or_else(|| short.strip_suffix("_banner")) {
                if let Some(ci) = DYE_COLORS.iter().position(|&col| col == c) {
                    state_banner_color[s] = Some(ci as u8);
                }
            }
        }

        let n_items = data.items.items.len();
        let item_id = |name: &str| data.items.by_name(name).map_or(u32::MAX, |i| i.id);
        let paper_id = item_id("minecraft:paper");
        let empty_map_id = item_id("minecraft:map");
        let filled_map_id = item_id("minecraft:filled_map");
        let glass_pane_id = item_id("minecraft:glass_pane");

        let mut extendable_map = vec![false; n_items];
        let mut map_invisibility_equip = vec![false; n_items];
        if let Some(item_tags) = data.registries.tags.get("minecraft:item") {
            if let Some(list) = item_tags.get("minecraft:extendable_maps") {
                for name in list {
                    if let Some(id) = data.registries.id("minecraft:item", name) {
                        if let Some(slot) = extendable_map.get_mut(id as usize) {
                            *slot = true;
                        }
                    }
                }
            }
            if let Some(list) = item_tags.get("minecraft:map_invisibility_equipment") {
                for name in list {
                    if let Some(id) = data.registries.id("minecraft:item", name) {
                        if let Some(slot) = map_invisibility_equip.get_mut(id as usize) {
                            *slot = true;
                        }
                    }
                }
            }
        }

        let deco_id = |name: &str| data.registries.id("minecraft:map_decoration_type", name).unwrap_or(0);
        let deco_player = deco_id("minecraft:player");
        let deco_player_off_map = deco_id("minecraft:player_off_map");
        let deco_player_off_limits = deco_id("minecraft:player_off_limits");
        let mut deco_banners = [0u32; 16];
        for (i, color) in DYE_COLORS.iter().enumerate() {
            deco_banners[i] = deco_id(&format!("minecraft:banner_{color}"));
        }

        CartographyLut {
            cartography_flag,
            state_map_color,
            state_is_fluid,
            state_banner_color,
            paper_id,
            empty_map_id,
            filled_map_id,
            glass_pane_id,
            extendable_map,
            map_invisibility_equip,
            deco_player,
            deco_player_off_map,
            deco_player_off_limits,
            deco_banners,
        }
    })
}

/// True when `state` is `minecraft:cartography_table` (`CartographyTableMenu.stillValid`).
#[inline]
pub fn is_cartography_table_state(state: u16) -> bool {
    lut().cartography_flag.get(state as usize).copied().unwrap_or(false)
}

#[inline]
pub fn empty_map_item_id() -> u32 {
    lut().empty_map_id
}

#[inline]
pub fn filled_map_item_id() -> u32 {
    lut().filled_map_id
}

#[inline]
pub fn banner_color_of_state(state: u16) -> Option<u8> {
    lut().state_banner_color.get(state as usize).copied().flatten()
}

#[inline]
pub fn is_map_invisibility_item(item: u32) -> bool {
    lut().map_invisibility_equip.get(item as usize).copied().unwrap_or(false)
}

/// Vanilla `CartographyTableMenu` slot 0 `mayPlace`: `itemStack.has(DataComponents.MAP_ID)`.
#[inline]
pub fn may_place_map(stack: &Stack) -> bool {
    !stack.is_empty() && stack.component_nbt(components::ids().map_id).is_some()
}

/// Vanilla `CartographyTableMenu` slot 1 `mayPlace`: `PAPER || MAP || GLASS_PANE`.
#[inline]
pub fn may_place_additional(item: u32) -> bool {
    let l = lut();
    item == l.paper_id || item == l.empty_map_id || item == l.glass_pane_id
}

/// Reads `DataComponents.MAP_ID` from `stack`.
#[inline]
pub fn map_id_of(stack: &Stack) -> Option<i32> {
    if stack.is_empty() {
        return None;
    }
    match stack.component_nbt(components::ids().map_id) {
        Some(Tag::Int(id)) => Some(*id),
        _ => None,
    }
}

/// Vanilla `CartographyTableMenu.setupResultSlot`.
pub fn compute_result(map_stack: &Stack, additional: &Stack, maps: &MapStorage) -> Stack {
    if map_stack.is_empty() || additional.is_empty() {
        return Stack::EMPTY;
    }
    let Some(id) = map_id_of(map_stack) else {
        return Stack::EMPTY;
    };
    let Some(data) = maps.get(id) else {
        return Stack::EMPTY;
    };
    let l = lut();
    let c = components::ids();
    if additional.item == l.paper_id
        && l.extendable_map.get(map_stack.item as usize).copied().unwrap_or(false)
        && !data.locked
        && data.scale < MAX_MAP_SCALE
    {
        let mut res = map_stack.clone().with_count(1);
        res.set_component_nbt(c.map_post_processing, Tag::Int(MAP_POST_SCALE));
        res
    } else if additional.item == l.glass_pane_id && !data.locked {
        let mut res = map_stack.clone().with_count(1);
        res.set_component_nbt(c.map_post_processing, Tag::Int(MAP_POST_LOCK));
        res
    } else if additional.item == l.empty_map_id {
        map_stack.clone().with_count(2)
    } else {
        Stack::EMPTY
    }
}

/// Vanilla `MapItem.onCraftedPostProcess`: resolves `MAP_POST_PROCESSING` (`LOCK` or `SCALE`).
pub fn on_crafted_post_process(stack: &mut Stack, maps: &mut MapStorage) {
    let c = components::ids();
    let pp = match stack.component_nbt(c.map_post_processing) {
        Some(Tag::Int(v)) => *v,
        _ => return,
    };
    stack.clear_component(c.map_post_processing);
    let Some(orig_id) = map_id_of(stack) else {
        return;
    };
    let new_data = match pp {
        MAP_POST_LOCK => maps.get(orig_id).map(MapItemSavedData::locked),
        MAP_POST_SCALE => maps.get(orig_id).map(MapItemSavedData::scaled),
        _ => None,
    };
    if let Some(data) = new_data {
        let new_id = maps.insert_new(data);
        stack.set_component_nbt(c.map_id, Tag::Int(new_id));
    }
}

/// Creates a fresh `minecraft:filled_map` stack (`MapItem.create`).
pub fn create_map_stack(
    maps: &mut MapStorage,
    origin_x: i32,
    origin_z: i32,
    scale: u8,
    tracking_position: bool,
    unlimited_tracking: bool,
    dimension: DimensionId,
) -> Stack {
    let data = MapItemSavedData::create_fresh(origin_x, origin_z, scale, tracking_position, unlimited_tracking, dimension);
    let id = maps.insert_new(data);
    let mut stack = Stack::new(filled_map_item_id(), 1);
    stack.set_component_nbt(components::ids().map_id, Tag::Int(id));
    stack
}

/// One map marker (`MapDecoration`).
#[derive(Clone, Debug, PartialEq)]
pub struct MapDecoration {
    pub deco_type: u32,
    pub x: i8,
    pub y: i8,
    pub rot: i8,
    pub name: Option<Text>,
    pub track_count: bool,
}

/// Banner marker stored on a map (`MapBanner`).
#[derive(Clone, Debug, PartialEq)]
pub struct MapBanner {
    pub pos: BlockPos,
    pub color: u8,
    pub name: Option<Text>,
}

impl MapBanner {
    fn key(&self) -> String {
        format!("banner-{}-{}-{}", self.pos.x, self.pos.y, self.pos.z)
    }
}

/// Per-holder dirty rectangle + update cadence (`MapItemSavedData.HoldingPlayer`).
#[derive(Clone, Debug)]
struct HoldingPlayer {
    eid: i32,
    dirty_data: bool,
    min_dirty_x: u8,
    min_dirty_y: u8,
    max_dirty_x: u8,
    max_dirty_y: u8,
    dirty_decorations: bool,
    tick: u32,
    step: i32,
}

impl HoldingPlayer {
    fn new(eid: i32) -> Self {
        Self {
            eid,
            dirty_data: true,
            min_dirty_x: 0,
            min_dirty_y: 0,
            max_dirty_x: 127,
            max_dirty_y: 127,
            dirty_decorations: true,
            tick: 0,
            step: 0,
        }
    }

    #[inline]
    fn mark_colors_dirty(&mut self, x: u8, y: u8) {
        if self.dirty_data {
            self.min_dirty_x = self.min_dirty_x.min(x);
            self.min_dirty_y = self.min_dirty_y.min(y);
            self.max_dirty_x = self.max_dirty_x.max(x);
            self.max_dirty_y = self.max_dirty_y.max(y);
        } else {
            self.dirty_data = true;
            self.min_dirty_x = x;
            self.min_dirty_y = y;
            self.max_dirty_x = x;
            self.max_dirty_y = y;
        }
    }
}

/// Vanilla `MapItemSavedData`.
#[derive(Clone, Debug)]
pub struct MapItemSavedData {
    pub center_x: i32,
    pub center_z: i32,
    pub dimension: DimensionId,
    pub scale: u8,
    pub tracking_position: bool,
    pub unlimited_tracking: bool,
    pub locked: bool,
    pub colors: Box<[u8; 16384]>,
    carried_by: Vec<HoldingPlayer>,
    decorations: Vec<(String, MapDecoration)>,
    banners: Vec<MapBanner>,
    tracked_decoration_count: usize,
}

impl MapItemSavedData {
    /// Vanilla `MapItemSavedData.createFresh`.
    pub fn create_fresh(
        origin_x: i32,
        origin_z: i32,
        scale: u8,
        tracking_position: bool,
        unlimited_tracking: bool,
        dimension: DimensionId,
    ) -> Self {
        let scale = scale.min(MAX_MAP_SCALE);
        let size = 128i32 * (1i32 << scale);
        let area_x = ((origin_x as f64 + 64.0) / size as f64).floor() as i32;
        let area_z = ((origin_z as f64 + 64.0) / size as f64).floor() as i32;
        let center_x = area_x * size + size / 2 - 64;
        let center_z = area_z * size + size / 2 - 64;
        Self {
            center_x,
            center_z,
            dimension,
            scale,
            tracking_position,
            unlimited_tracking,
            locked: false,
            colors: Box::new([0u8; 16384]),
            carried_by: Vec::new(),
            decorations: Vec::new(),
            banners: Vec::new(),
            tracked_decoration_count: 0,
        }
    }

    /// Vanilla `MapItemSavedData.locked()`.
    pub fn locked(&self) -> Self {
        Self {
            center_x: self.center_x,
            center_z: self.center_z,
            dimension: self.dimension,
            scale: self.scale,
            tracking_position: self.tracking_position,
            unlimited_tracking: self.unlimited_tracking,
            locked: true,
            colors: self.colors.clone(),
            carried_by: Vec::new(),
            decorations: self.decorations.clone(),
            banners: self.banners.clone(),
            tracked_decoration_count: self.tracked_decoration_count,
        }
    }

    /// Vanilla `MapItemSavedData.scaled()`.
    pub fn scaled(&self) -> Self {
        Self::create_fresh(
            self.center_x,
            self.center_z,
            (self.scale + 1).min(MAX_MAP_SCALE),
            self.tracking_position,
            self.unlimited_tracking,
            self.dimension,
        )
    }

    #[inline]
    pub(crate) fn set_color(&mut self, x: usize, y: usize, color: u8) {
        if x < 128 && y < 128 {
            self.colors[x + y * 128] = color;
            for h in &mut self.carried_by {
                h.mark_colors_dirty(x as u8, y as u8);
            }
        }
    }

    #[inline]
    fn update_color(&mut self, x: usize, y: usize, new_color: u8) -> bool {
        if x < 128 && y < 128 && self.colors[x + y * 128] != new_color {
            self.set_color(x, y, new_color);
            true
        } else {
            false
        }
    }

    #[inline]
    #[allow(dead_code)]
    fn decorations(&self) -> &[(String, MapDecoration)] {
        &self.decorations
    }

    #[inline]
    #[cfg(test)]
    pub fn banners(&self) -> &[MapBanner] {
        &self.banners
    }

    fn holding_player_mut(&mut self, eid: i32) -> &mut HoldingPlayer {
        if let Some(pos) = self.carried_by.iter().position(|h| h.eid == eid) {
            return &mut self.carried_by[pos];
        }
        self.carried_by.push(HoldingPlayer::new(eid));
        let last = self.carried_by.len() - 1;
        &mut self.carried_by[last]
    }

    fn set_decorations_dirty(&mut self) {
        for h in &mut self.carried_by {
            h.dirty_decorations = true;
        }
    }

    fn remove_decoration(&mut self, key: &str) {
        if let Some(idx) = self.decorations.iter().position(|(k, _)| k == key) {
            let (_, removed) = self.decorations.remove(idx);
            if removed.track_count {
                self.tracked_decoration_count = self.tracked_decoration_count.saturating_sub(1);
            }
            self.set_decorations_dirty();
        }
    }

    fn calculate_rotation(&self, game_time: u64, y_rot: f32) -> i8 {
        if self.dimension == DimensionId::Nether {
            let s = (game_time / 10) as i32;
            (((s.wrapping_mul(s).wrapping_mul(34_187_121).wrapping_add(s.wrapping_mul(121))) >> 15) & 15) as i8
        } else {
            let adj = if y_rot < 0.0 { y_rot as f64 - 8.0 } else { y_rot as f64 + 8.0 };
            (adj * 16.0 / 360.0) as i8
        }
    }

    fn add_decoration(
        &mut self,
        deco_type: u32,
        track_count: bool,
        is_player: bool,
        game_time: u64,
        key: &str,
        x_pos: f64,
        z_pos: f64,
        y_rot: f32,
        name: Option<Text>,
    ) {
        let scaling = (1i32 << self.scale) as f64;
        let xd = ((x_pos - self.center_x as f64) / scaling) as f32;
        let yd = ((z_pos - self.center_z as f64) / scaling) as f32;
        let cx = clamp_map_coord(xd);
        let cy = clamp_map_coord(yd);
        let inside = (-63.0..=63.0).contains(&xd) && (-63.0..=63.0).contains(&yd);

        let final_type = if is_player {
            if inside {
                deco_type
            } else if xd.abs() < 320.0 && yd.abs() < 320.0 {
                lut().deco_player_off_map
            } else if self.unlimited_tracking {
                lut().deco_player_off_limits
            } else {
                self.remove_decoration(key);
                return;
            }
        } else if !inside && !self.unlimited_tracking {
            self.remove_decoration(key);
            return;
        } else {
            deco_type
        };

        let rot = self.calculate_rotation(game_time, y_rot) & 15;
        let new_deco = MapDecoration { deco_type: final_type, x: cx, y: cy, rot, name, track_count };
        if let Some((_, existing)) = self.decorations.iter_mut().find(|(k, _)| k == key) {
            if *existing != new_deco {
                if existing.track_count != new_deco.track_count {
                    if existing.track_count {
                        self.tracked_decoration_count = self.tracked_decoration_count.saturating_sub(1);
                    }
                    if new_deco.track_count {
                        self.tracked_decoration_count += 1;
                    }
                }
                *existing = new_deco;
                self.set_decorations_dirty();
            }
        } else {
            if new_deco.track_count {
                self.tracked_decoration_count += 1;
            }
            self.decorations.push((key.to_string(), new_deco));
            self.set_decorations_dirty();
        }
    }

    /// Updates player cursor tracking (`MapItemSavedData.tickCarriedBy`).
    pub fn tick_carried_by(
        &mut self,
        eid: i32,
        player_name: &str,
        player_dim: DimensionId,
        pos_x: f64,
        pos_z: f64,
        yaw: f32,
        game_time: u64,
    ) {
        let _ = self.holding_player_mut(eid);
        if self.tracking_position && player_dim == self.dimension {
            self.add_decoration(
                lut().deco_player,
                true,
                true,
                game_time,
                player_name,
                pos_x,
                pos_z,
                yaw,
                None,
            );
        } else {
            self.remove_decoration(player_name);
        }
    }

    /// Vanilla `MapItemSavedData.toggleBanner`: adds or removes a banner marker within map bounds.
    pub fn toggle_banner(&mut self, pos: BlockPos, color: u8, name: Option<Text>, game_time: u64) -> bool {
        let x_pos = pos.x as f64 + 0.5;
        let z_pos = pos.z as f64 + 0.5;
        let scale = (1i32 << self.scale) as f64;
        let xd = (x_pos - self.center_x as f64) / scale;
        let yd = (z_pos - self.center_z as f64) / scale;
        if !(-63.0..=63.0).contains(&xd) || !(-63.0..=63.0).contains(&yd) {
            return false;
        }
        let banner = MapBanner { pos, color, name: name.clone() };
        let key = banner.key();
        if let Some(idx) = self.banners.iter().position(|b| b.pos == pos && b.color == color && b.name == name) {
            self.banners.remove(idx);
            self.remove_decoration(&key);
            return true;
        }
        if self.tracked_decoration_count > TRACKED_DECORATION_LIMIT {
            return false;
        }
        let deco_ty = lut().deco_banners.get(color as usize).copied().unwrap_or(0);
        self.banners.push(banner);
        self.add_decoration(deco_ty, true, false, game_time, &key, x_pos, z_pos, 180.0, name);
        true
    }

    /// Progressive terrain update (`MapItem.update`), using a flat stack `[u16; 64]` histogram
    /// instead of Java's `LinkedHashMultiset` for zero per-pixel heap allocations.
    pub fn update_terrain(
        &mut self,
        player_eid: i32,
        player_dim: DimensionId,
        player_x: f64,
        player_z: f64,
        min_y: i32,
        max_y: i32,
        is_chunk_loaded: impl Fn(i32, i32) -> bool,
        get_block: impl Fn(i32, i32, i32) -> u16,
    ) {
        if self.locked || player_dim != self.dimension {
            return;
        }
        let l = lut();
        let scale = 1i32 << self.scale;
        let center_x = self.center_x;
        let center_z = self.center_z;
        let player_img_x = (player_x - center_x as f64).floor() as i32 / scale + 64;
        let player_img_y = (player_z - center_z as f64).floor() as i32 / scale + 64;
        let has_ceiling = self.dimension == DimensionId::Nether;
        let mut radius = 128 / scale;
        if has_ceiling {
            radius /= 2;
        }

        let step = {
            let hp = self.holding_player_mut(player_eid);
            hp.step = hp.step.wrapping_add(1);
            hp.step
        };

        let mut found_consecutive_changes = false;
        let scale_sq = (scale * scale) as f64;
        let mut counts = [0u16; 64];

        for img_x in (player_img_x - radius + 1)..(player_img_x + radius) {
            if (img_x & 15) == (step & 15) || found_consecutive_changes {
                found_consecutive_changes = false;
                let mut prev_avg_height = 0.0f64;

                for img_y in (player_img_y - radius - 1)..(player_img_y + radius) {
                    if !(0..128).contains(&img_x) || !(-1..128).contains(&img_y) {
                        continue;
                    }
                    let dx = img_x - player_img_x;
                    let dy = img_y - player_img_y;
                    let dist_sq = dx * dx + dy * dy;
                    let dither_black = dist_sq > (radius - 2) * (radius - 2);
                    let area_min_x = (center_x / scale + img_x - 64) * scale;
                    let area_min_z = (center_z / scale + img_y - 64) * scale;
                    if !is_chunk_loaded(area_min_x >> 4, area_min_z >> 4) {
                        continue;
                    }

                    counts.fill(0);
                    let mut water_depth = 0i32;
                    let mut avg_height = 0.0f64;

                    if has_ceiling {
                        let n = area_min_x.wrapping_add(area_min_z.wrapping_mul(231_871));
                        let n = n.wrapping_mul(n).wrapping_mul(31_287_121).wrapping_add(n.wrapping_mul(11));
                        if ((n >> 20) & 1) == 0 {
                            counts[map_color::DIRT as usize] += 10;
                        } else {
                            counts[map_color::STONE as usize] += 100;
                        }
                        avg_height = 100.0;
                    } else {
                        for ox in 0..scale {
                            for oz in 0..scale {
                                let bx = area_min_x + ox;
                                let bz = area_min_z + oz;
                                let mut col_y = max_y;
                                let mut mc = map_color::NONE;
                                let mut st = 0u16;
                                while col_y >= min_y {
                                    st = get_block(bx, col_y, bz);
                                    mc = l.state_map_color.get(st as usize).copied().unwrap_or(map_color::NONE);
                                    if mc != map_color::NONE {
                                        break;
                                    }
                                    col_y -= 1;
                                }
                                if col_y < min_y {
                                    col_y = min_y;
                                    mc = map_color::STONE;
                                } else if l.state_is_fluid.get(st as usize).copied().unwrap_or(false) {
                                    let mut solid_y = col_y - 1;
                                    while solid_y > min_y {
                                        let below = get_block(bx, solid_y, bz);
                                        water_depth += 1;
                                        if !l.state_is_fluid.get(below as usize).copied().unwrap_or(false) {
                                            break;
                                        }
                                        solid_y -= 1;
                                    }
                                }
                                avg_height += col_y as f64 / scale_sq;
                                if (mc as usize) < 64 {
                                    counts[mc as usize] = counts[mc as usize].saturating_add(1);
                                }
                            }
                        }
                    }

                    water_depth /= scale * scale;
                    let mut best_color = map_color::NONE;
                    let mut best_count = 0u16;
                    for (ci, &cnt) in counts.iter().enumerate() {
                        if cnt > best_count {
                            best_count = cnt;
                            best_color = ci as u8;
                        }
                    }

                    let brightness = if best_color == map_color::WATER {
                        let diff = water_depth as f64 * 0.1 + ((img_x + img_y) & 1) as f64 * 0.2;
                        if diff < 0.5 {
                            map_color::BRIGHT_HIGH
                        } else if diff > 0.9 {
                            map_color::BRIGHT_LOW
                        } else {
                            map_color::BRIGHT_NORMAL
                        }
                    } else {
                        let diff = (avg_height - prev_avg_height) * 4.0 / (scale as f64 + 4.0)
                            + (((img_x + img_y) & 1) as f64 - 0.5) * 0.4;
                        if diff > 0.6 {
                            map_color::BRIGHT_HIGH
                        } else if diff < -0.6 {
                            map_color::BRIGHT_LOW
                        } else {
                            map_color::BRIGHT_NORMAL
                        }
                    };

                    prev_avg_height = avg_height;
                    if img_y >= 0 && dist_sq < radius * radius && (!dither_black || ((img_x + img_y) & 1) != 0) {
                        found_consecutive_changes |=
                            self.update_color(img_x as usize, img_y as usize, map_color::packed(best_color, brightness));
                    }
                }
            }
        }
    }

    /// Builds `ClientboundMapItemDataPacket` if this holder has dirty colors or decorations
    /// (`MapItemSavedData.HoldingPlayer.nextUpdatePacket`).
    pub fn next_update_packet(&mut self, map_id: i32, player_eid: i32) -> Option<BytesMut> {
        let idx = self.carried_by.iter().position(|h| h.eid == player_eid)?;
        let (patch_rect, send_decos) = {
            let hp = &mut self.carried_by[idx];
            if !hp.dirty_data && hp.tick % 5 != 0 {
                hp.tick = hp.tick.wrapping_add(1);
                return None;
            }
            let rect = if hp.dirty_data {
                hp.dirty_data = false;
                Some((hp.min_dirty_x, hp.min_dirty_y, hp.max_dirty_x, hp.max_dirty_y))
            } else {
                None
            };
            let send_decos = if hp.dirty_decorations && hp.tick % 5 == 0 {
                hp.dirty_decorations = false;
                true
            } else {
                false
            };
            hp.tick = hp.tick.wrapping_add(1);
            (rect, send_decos)
        };

        if patch_rect.is_none() && !send_decos {
            return None;
        }

        let mut patch_buf = Vec::new();
        let patch = patch_rect.map(|(min_x, min_y, max_x, max_y)| {
            let w = (max_x - min_x + 1) as usize;
            let h = (max_y - min_y + 1) as usize;
            patch_buf.resize(w * h, 0);
            for x in 0..w {
                for y in 0..h {
                    patch_buf[x + y * w] = self.colors[(min_x as usize + x) + (min_y as usize + y) * 128];
                }
            }
            (min_x, min_y, w as u8, h as u8)
        });

        let decos_vec: Vec<(u32, i8, i8, i8, Option<Text>)> = if send_decos {
            self.decorations
                .iter()
                .map(|(_, d)| (d.deco_type, d.x, d.y, d.rot, d.name.clone()))
                .collect()
        } else {
            Vec::new()
        };

        Some(out::map_item_data(
            map_id,
            self.scale,
            self.locked,
            send_decos.then_some(decos_vec.as_slice()),
            patch.map(|(sx, sy, w, h)| (sx, sy, w, h, patch_buf.as_slice())),
        ))
    }
}

/// Vanilla `MapItemSavedData.clampMapCoordinate`.
#[inline]
fn clamp_map_coord(delta: f32) -> i8 {
    if delta <= -63.0 {
        -128
    } else if delta >= 63.0 {
        127
    } else {
        (delta as f64 * 2.0 + 0.5) as i8
    }
}

/// Per-`Game` map saved-data storage (isolated per world instance, no global statics).
#[derive(Default, Debug)]
pub struct MapStorage {
    maps: AHashMap<i32, MapItemSavedData>,
    next_id: i32,
}

impl MapStorage {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn get(&self, id: i32) -> Option<&MapItemSavedData> {
        self.maps.get(&id)
    }

    #[inline]
    pub fn get_mut(&mut self, id: i32) -> Option<&mut MapItemSavedData> {
        self.maps.get_mut(&id)
    }

    pub fn insert_new(&mut self, data: MapItemSavedData) -> i32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.maps.insert(id, data);
        id
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.maps.len()
    }

    /// Hydrates live map data from persistent `MapStore` on world load.
    pub fn import_from_store(
        &mut self,
        store: &mut crate::game::cmd::commands::world::MapStore,
        world_dir: &str,
        max_id: i32,
        game_time: u64,
    ) {
        if max_id < 0 || !self.maps.is_empty() {
            return;
        }
        for id in 0..=max_id {
            let live = match store.get_or_load(world_dir, id) {
                Some(saved) => MapItemSavedData::from_saved(saved, game_time),
                None => MapItemSavedData::create_fresh(0, 0, 0, true, false, DimensionId::Overworld),
            };
            let _ = self.insert_new(live);
        }
    }

    /// Exports modified live maps into `MapStore` for persistence.
    pub fn export_to_store(&self, store: &mut crate::game::cmd::commands::world::MapStore) {
        for id in 0..(self.maps.len() as i32) {
            let Some(live) = self.maps.get(&id) else { continue };
            let frames = store.maps.get(&id).map_or_else(Vec::new, |m| m.frames.clone());
            let saved = live.to_saved(frames);
            if store.maps.get(&id) != Some(&saved) {
                store.insert(id, saved);
            }
        }
    }

    /// Appends live maps that differ from `store` into a background save snapshot.
    pub fn collect_dirty_for_save(
        &self,
        store: &crate::game::cmd::commands::world::MapStore,
        last_map_id: &mut Option<i32>,
        dirty_maps: &mut Vec<(i32, rine_world::level::MapSavedData)>,
    ) {
        for id in 0..(self.maps.len() as i32) {
            let Some(live) = self.maps.get(&id) else { continue };
            let frames = store.maps.get(&id).map_or_else(Vec::new, |m| m.frames.clone());
            let saved = live.to_saved(frames);
            *last_map_id = Some(last_map_id.map_or(id, |cur| cur.max(id)));
            if store.maps.get(&id) != Some(&saved) {
                if let Some(existing) = dirty_maps.iter_mut().find(|(mid, _)| *mid == id) {
                    existing.1 = saved;
                } else {
                    dirty_maps.push((id, saved));
                }
            }
        }
    }
}

fn dye_color_idx(name: &str) -> u8 {
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    crate::components::DYE_COLORS
        .iter()
        .position(|&c| c == short)
        .unwrap_or(0) as u8
}

impl MapItemSavedData {
    fn from_saved(m: &rine_world::level::MapSavedData, game_time: u64) -> Self {
        let dim = DimensionId::from_key(&m.dimension).unwrap_or(DimensionId::Overworld);
        let mut live = Self::create_fresh(
            m.x_center,
            m.z_center,
            m.scale.clamp(0, 4) as u8,
            m.tracking_position,
            m.unlimited_tracking,
            dim,
        );
        live.center_x = m.x_center;
        live.center_z = m.z_center;
        let copy_len = m.colors.len().min(16384);
        live.colors[..copy_len].copy_from_slice(&m.colors[..copy_len]);
        for b in &m.banners {
            let name = b.name.as_ref().map(crate::game::cmd::select::text_from_tag);
            let _ = live.toggle_banner(
                BlockPos::new(b.pos.0, b.pos.1, b.pos.2),
                dye_color_idx(&b.color),
                name,
                game_time,
            );
        }
        live.locked = m.locked;
        live
    }

    fn to_saved(
        &self,
        existing_frames: Vec<rine_world::level::MapFrameMeta>,
    ) -> rine_world::level::MapSavedData {
        let banners = self
            .banners
            .iter()
            .map(|b| rine_world::level::MapBannerMeta {
                pos: (b.pos.x, b.pos.y, b.pos.z),
                color: crate::components::DYE_COLORS
                    .get(b.color as usize)
                    .copied()
                    .unwrap_or("white")
                    .to_string(),
                name: b.name.as_ref().map(|t| t.to_nbt()),
            })
            .collect();
        rine_world::level::MapSavedData {
            dimension: self.dimension.key().to_string(),
            x_center: self.center_x,
            z_center: self.center_z,
            scale: self.scale as i8,
            colors: self.colors.to_vec(),
            tracking_position: self.tracking_position,
            unlimited_tracking: self.unlimited_tracking,
            locked: self.locked,
            banners,
            frames: existing_frames,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::Reader;

    fn item_id(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap_or_else(|| panic!("missing item {name}")).id
    }

    #[test]
    fn map_center_snapping_scale_lock_clone_and_packet() {
        rine_data::init();
        let mut maps = MapStorage::new();

        // Vanilla `MapItemSavedData.createFresh` grid snapping:
        // origin (0, 0) scale 0 -> size 128, areaX=0, centerX=0; origin (100, -100) -> center (128, -128).
        let m0 = MapItemSavedData::create_fresh(0, 0, 0, true, false, DimensionId::Overworld);
        assert_eq!((m0.center_x, m0.center_z, m0.scale), (0, 0, 0));
        let m1 = MapItemSavedData::create_fresh(100, -100, 0, true, false, DimensionId::Overworld);
        assert_eq!((m1.center_x, m1.center_z), (128, -128));

        let map_stack = create_map_stack(&mut maps, 0, 0, 0, true, false, DimensionId::Overworld);
        let orig_id = map_id_of(&map_stack).expect("map_id");
        assert_eq!(orig_id, 0);

        let paper = Stack::new(item_id("minecraft:paper"), 1);
        let glass_pane = Stack::new(item_id("minecraft:glass_pane"), 1);
        let empty_map = Stack::new(item_id("minecraft:map"), 1);

        // 1. Paper -> MAP_POST_PROCESSING = SCALE (1); post-process allocates new map_id at scale 1.
        let mut scaled = compute_result(&map_stack, &paper, &maps);
        assert_eq!(scaled.count, 1);
        assert_eq!(scaled.component_nbt(components::ids().map_post_processing), Some(&Tag::Int(MAP_POST_SCALE)));
        on_crafted_post_process(&mut scaled, &mut maps);
        assert!(scaled.component_nbt(components::ids().map_post_processing).is_none());
        let scaled_id = map_id_of(&scaled).expect("scaled id");
        assert_ne!(scaled_id, orig_id);
        assert_eq!(maps.get(scaled_id).unwrap().scale, 1);
        assert_eq!(maps.get(orig_id).unwrap().scale, 0);

        // 2. Glass pane -> MAP_POST_PROCESSING = LOCK (0); post-process allocates locked copy.
        maps.get_mut(orig_id).unwrap().set_color(10, 20, 42);
        let mut locked = compute_result(&map_stack, &glass_pane, &maps);
        assert_eq!(locked.component_nbt(components::ids().map_post_processing), Some(&Tag::Int(MAP_POST_LOCK)));
        on_crafted_post_process(&mut locked, &mut maps);
        let locked_id = map_id_of(&locked).expect("locked id");
        assert_ne!(locked_id, orig_id);
        assert!(maps.get(locked_id).unwrap().locked);
        assert_eq!(maps.get(locked_id).unwrap().colors[10 + 20 * 128], 42);
        assert!(!maps.get(orig_id).unwrap().locked);

        // Locked map cannot be scaled or locked again, but CAN be cloned with empty map.
        assert!(compute_result(&locked, &paper, &maps).is_empty());
        assert!(compute_result(&locked, &glass_pane, &maps).is_empty());
        let cloned = compute_result(&locked, &empty_map, &maps);
        assert_eq!(cloned.count, 2);
        assert_eq!(map_id_of(&cloned), Some(locked_id));

        // 3. Banner toggle & ClientboundMapItemDataPacket encoding.
        let d = maps.get_mut(orig_id).unwrap();
        assert!(d.toggle_banner(BlockPos::new(10, 64, 10), 14, None, 100));
        assert_eq!(d.banners().len(), 1);
        assert!(d.toggle_banner(BlockPos::new(10, 64, 10), 14, None, 101));
        assert_eq!(d.banners().len(), 0);
        // Out-of-bounds banner is rejected.
        assert!(!d.toggle_banner(BlockPos::new(500, 64, 500), 14, None, 102));

        d.tick_carried_by(7, "Steve", DimensionId::Overworld, 0.0, 0.0, 90.0, 105);
        let pk = d.next_update_packet(orig_id, 7).expect("dirty map packet");
        let mut r = Reader::new(&pk);
        assert_eq!(r.varint().unwrap(), rine_protocol::ids::play::C_MAP_ITEM_DATA);
        assert_eq!(r.varint().unwrap(), orig_id);
        assert_eq!(r.u8().unwrap(), 0); // scale
        assert!(!r.bool().unwrap()); // unlocked
        assert!(r.bool().unwrap()); // has decorations
        assert_eq!(r.varint().unwrap(), 1); // 1 player cursor
    }
}
