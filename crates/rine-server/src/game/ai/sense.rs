//! AI sensory, targeting, player spatial index, Amanatides-Woo DDA line-of-sight,
//! and vanilla random-position generators (`LandRandomPos`, `DefaultRandomPos`).

use super::mobs::{
    next_int, FOOD_ARMADILLO, FOOD_BAMBOO, FOOD_BERRIES, FOOD_CAMEL, FOOD_CARROT_STICK, FOOD_FISH, FOOD_FLOWER,
    FOOD_HORSE, FOOD_LLAMA, FOOD_PIG, FOOD_RABBIT, FOOD_RABBIT_FOOT, FOOD_RED_MUSHROOM, FOOD_SEAGRASS, FOOD_SEEDS,
    FOOD_SLIME_BALL, FOOD_SNOWBALL, FOOD_STRIDER, FOOD_TROPICAL_FISH_BUCKET, FOOD_WHEAT, FOOD_WOLF_BEG,
};
use super::path_type::{floor_level, get_path_type_static, table, BlockLookup, PathType, PT_NO_COLLISION, PT_WATER};
use crate::game::player::{Player, POSE_SLEEPING};
use ahash::AHashMap;
use rine_world::{ChunkPos, MAX_Y, MIN_Y};
use std::sync::OnceLock;
use uuid::Uuid;

pub fn tempt_food_mask(item_id: u32) -> u32 {
    static LUT: OnceLock<Vec<u32>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let items = &rine_data::get().items;
        items
            .items
            .iter()
            .map(|info| match info.name.strip_prefix("minecraft:").unwrap_or(&info.name) {
                "wheat" => FOOD_WHEAT,
                "carrot" => FOOD_PIG | FOOD_RABBIT,
                "potato" | "beetroot" => FOOD_PIG,
                "carrot_on_a_stick" => FOOD_CARROT_STICK,
                "golden_carrot" => FOOD_RABBIT | FOOD_HORSE,
                "golden_apple" | "enchanted_golden_apple" => FOOD_HORSE,
                "hay_block" => FOOD_LLAMA,
                "wheat_seeds" | "melon_seeds" | "pumpkin_seeds" | "beetroot_seeds" | "torchflower_seeds" | "pitcher_pod" => FOOD_SEEDS,
                "cod" | "salmon" => FOOD_FISH,
                "dandelion" => FOOD_RABBIT | FOOD_FLOWER,
                "open_eyeblossom" | "poppy" | "blue_orchid" | "allium" | "azure_bluet" | "red_tulip" | "orange_tulip"
                | "white_tulip" | "pink_tulip" | "oxeye_daisy" | "cornflower" | "lily_of_the_valley" | "wither_rose"
                | "torchflower" | "sunflower" | "lilac" | "peony" | "rose_bush" | "pitcher_plant"
                | "flowering_azalea_leaves" | "flowering_azalea" | "mangrove_propagule" | "cherry_leaves"
                | "pink_petals" | "wildflowers" | "chorus_flower" | "spore_blossom" | "cactus_flower" => FOOD_FLOWER,
                "seagrass" => FOOD_SEAGRASS,
                "bamboo" => FOOD_BAMBOO,
                "warped_fungus" | "warped_fungus_on_a_stick" => FOOD_STRIDER,
                "red_mushroom" => FOOD_RED_MUSHROOM,
                "spider_eye" => FOOD_ARMADILLO,
                "cactus" => FOOD_CAMEL,
                "slime_ball" => FOOD_SLIME_BALL,
                "rabbit_foot" => FOOD_RABBIT_FOOT,
                "sweet_berries" | "glow_berries" => FOOD_BERRIES,
                "tropical_fish_bucket" => FOOD_TROPICAL_FISH_BUCKET,
                "snowball" => FOOD_SNOWBALL,
                "bone" | "beef" | "cooked_beef" | "porkchop" | "cooked_porkchop" | "mutton" | "cooked_mutton"
                | "chicken" | "cooked_chicken" | "rabbit" | "cooked_rabbit" | "rotten_flesh" => FOOD_WOLF_BEG,
                _ => 0,
            })
            .collect()
    });
    tbl.get(item_id as usize).copied().unwrap_or(0)
}

pub fn turtle_egg_block_id() -> u16 {
    static ID: OnceLock<u16> = OnceLock::new();
    *ID.get_or_init(|| rine_data::get().blocks.block("turtle_egg").map_or(u16::MAX, |b| b.id as u16))
}

#[inline]
pub fn is_powder_snow_state(st: u16) -> bool {
    static ID: OnceLock<u16> = OnceLock::new();
    let id = *ID.get_or_init(|| rine_data::get().blocks.block("powder_snow").map_or(u16::MAX, |b| b.id as u16));
    (rine_data::get().blocks.block_of(st).id as u16) == id
}

/// O(1) lookup for toggling wooden doors (`OpenDoorGoal` / `PathNavigation::step_doors`).
/// Returns `Some(target_state)` when `st` is a wooden door whose `open` property differs from `open`.
#[inline]
pub fn door_toggle_state(st: u16, open: bool) -> Option<u16> {
    static LUT: OnceLock<Vec<(u16, u16)>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (0..b.states.len())
            .map(|s| {
                let s16 = s as u16;
                let name = b.block_of(s16).name.as_str();
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                if short.ends_with("_door") && short != "iron_door" && !short.contains("copper_door") {
                    let is_open = b.get_prop(s16, "open") == Some("true");
                    let flipped = b.with_prop(s16, "open", if is_open { "false" } else { "true" }).unwrap_or(0);
                    if is_open {
                        (flipped, 0)
                    } else {
                        (0, flipped)
                    }
                } else {
                    (0, 0)
                }
            })
            .collect()
    });
    let (to_close, to_open) = tbl.get(st as usize).copied().unwrap_or((0, 0));
    let next = if open { to_open } else { to_close };
    (next != 0).then_some(next)
}

pub fn edible_grass_lut(st: u16) -> u8 {
    // 1 = short_grass/fern (destroy), 2 = grass_block (turn into dirt)
    static LUT: OnceLock<Vec<u8>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (0..b.states.len())
            .map(|s| {
                let name = b.block_of(s as u16).name.as_str();
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                match short {
                    "short_grass" | "fern" | "short_dry_grass" => 1,
                    "grass_block" => 2,
                    _ => 0,
                }
            })
            .collect()
    });
    tbl.get(st as usize).copied().unwrap_or(0)
}

/// Bitflags for fast O(1) mob-environment block classification (zero string comparisons in tick).
pub const BLK_SNIFFER_DIGGABLE: u16 = 1 << 0;
pub const BLK_SAND: u16 = 1 << 1;
pub const BLK_FLOWER: u16 = 1 << 2;
pub const BLK_BEEHIVE: u16 = 1 << 3;
pub const BLK_JUKEBOX: u16 = 1 << 4;
pub const BLK_NOTE_BLOCK: u16 = 1 << 5;
pub const BLK_SOUL_REPELLENT: u16 = 1 << 6;
pub const BLK_HOGLIN_REPELLENT: u16 = 1 << 7;
pub const BLK_BED: u16 = 1 << 8;
pub const BLK_CAT_SIT: u16 = 1 << 9;
pub const BLK_SWEET_BERRY_RIPE: u16 = 1 << 10;
pub const BLK_WOODEN_DOOR: u16 = 1 << 11;
pub const BLK_RAVAGER_BREAKABLE: u16 = 1 << 12;
pub const BLK_INFESTED: u16 = 1 << 13;
pub const BLK_SILVERFISH_HOST: u16 = 1 << 14;
pub const BLK_ENDERMAN_HOLDABLE: u16 = 1 << 15;

#[inline]
pub fn mob_block_flags(st: u16) -> u16 {
    static LUT: OnceLock<Vec<u16>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (0..b.states.len())
            .map(|s| {
                let s16 = s as u16;
                let name = b.block_of(s16).name.as_str();
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                let mut f = 0u16;
                if matches!(
                    short,
                    "dirt" | "grass_block" | "podzol" | "coarse_dirt" | "rooted_dirt" | "moss_block"
                        | "pale_moss_block" | "mud" | "muddy_mangrove_roots"
                ) {
                    f |= BLK_SNIFFER_DIGGABLE;
                }
                if matches!(short, "sand" | "red_sand" | "suspicious_sand") {
                    f |= BLK_SAND;
                }
                if matches!(
                    short,
                    "dandelion" | "poppy" | "blue_orchid" | "allium" | "azure_bluet" | "red_tulip"
                        | "orange_tulip" | "white_tulip" | "pink_tulip" | "oxeye_daisy" | "cornflower"
                        | "lily_of_the_valley" | "wither_rose" | "torchflower" | "open_eyeblossom"
                        | "sunflower" | "lilac" | "rose_bush" | "peony" | "pitcher_plant"
                        | "pink_petals" | "wildflowers" | "cactus_flower" | "spore_blossom"
                        | "flowering_azalea" | "flowering_azalea_leaves" | "cherry_leaves" | "chorus_flower"
                ) {
                    f |= BLK_FLOWER;
                }
                if matches!(short, "beehive" | "bee_nest") {
                    f |= BLK_BEEHIVE;
                }
                if short == "jukebox" {
                    f |= BLK_JUKEBOX;
                }
                if short == "note_block" {
                    f |= BLK_NOTE_BLOCK;
                }
                if matches!(short, "soul_fire" | "soul_torch" | "soul_wall_torch" | "soul_lantern" | "soul_campfire") {
                    f |= BLK_SOUL_REPELLENT;
                }
                if matches!(short, "warped_fungus" | "potted_warped_fungus" | "nether_portal" | "respawn_anchor") {
                    f |= BLK_HOGLIN_REPELLENT;
                }
                if short.ends_with("_bed") {
                    f |= BLK_BED;
                }
                if matches!(short, "chest" | "trapped_chest")
                    || (short == "furnace" && b.get_prop(s16, "lit") == Some("true"))
                {
                    f |= BLK_CAT_SIT;
                }
                if short == "sweet_berry_bush" && matches!(b.get_prop(s16, "age"), Some("2" | "3")) {
                    f |= BLK_SWEET_BERRY_RIPE;
                }
                if short.ends_with("_door") && short != "iron_door" && !short.contains("copper_door") {
                    f |= BLK_WOODEN_DOOR;
                }
                if short.ends_with("_leaves")
                    || matches!(short, "wheat" | "carrots" | "potatoes" | "beetroots" | "melon_stem" | "pumpkin_stem")
                {
                    f |= BLK_RAVAGER_BREAKABLE;
                }
                if short.starts_with("infested_") {
                    f |= BLK_INFESTED;
                }
                if matches!(
                    short,
                    "stone" | "cobblestone" | "stone_bricks" | "mossy_stone_bricks" | "cracked_stone_bricks"
                        | "chiseled_stone_bricks" | "deepslate"
                ) {
                    f |= BLK_SILVERFISH_HOST;
                }
                if matches!(
                    short,
                    "dirt" | "grass_block" | "podzol" | "coarse_dirt" | "mycelium" | "rooted_dirt"
                        | "sand" | "red_sand" | "gravel" | "clay" | "pumpkin" | "carved_pumpkin"
                        | "melon" | "tnt" | "cactus" | "netherrack" | "crimson_nylium" | "warped_nylium"
                        | "dandelion" | "poppy" | "brown_mushroom" | "red_mushroom"
                ) {
                    f |= BLK_ENDERMAN_HOLDABLE;
                }
                f
            })
            .collect()
    });
    tbl.get(st as usize).copied().unwrap_or(0)
}

/// O(1) lookup for `Rabbit.RaidGardenGoal`: returns `Some((age, next_state))` for `carrots` block states.
/// `age == 7` is mature; `next_state` is `age - 1` (or `0` air when `age == 0`).
#[inline]
pub fn carrot_crop_step(st: u16) -> Option<(u8, u16)> {
    static LUT: OnceLock<Vec<(u8, u16)>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (0..b.states.len())
            .map(|s| {
                let s16 = s as u16;
                let name = b.block_of(s16).name.as_str();
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                if short == "carrots" {
                    let age: u8 = b.get_prop(s16, "age").and_then(|v| v.parse().ok()).unwrap_or(0);
                    let next = if age == 0 {
                        0
                    } else {
                        let prev = (age - 1).to_string();
                        b.with_prop(s16, "age", &prev).unwrap_or(0)
                    };
                    (age.saturating_add(1), next)
                } else {
                    (0, 0)
                }
            })
            .collect()
    });
    let (age_p1, next) = tbl.get(st as usize).copied().unwrap_or((0, 0));
    if age_p1 > 0 { Some((age_p1 - 1, next)) } else { None }
}

/// O(1) lookup for `Bee.BeeGrowCropGoal`: returns `Some(next_age_state)` if `st` is a growable crop below max age.
#[inline]
pub fn grow_crop_next_state(st: u16) -> Option<u16> {
    static LUT: OnceLock<Vec<u16>> = OnceLock::new();
    let tbl = LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (0..b.states.len())
            .map(|s| {
                let s16 = s as u16;
                let name = b.block_of(s16).name.as_str();
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                let max_age: Option<u8> = match short {
                    "wheat" | "carrots" | "potatoes" | "melon_stem" | "pumpkin_stem" => Some(7),
                    "beetroots" | "sweet_berry_bush" => Some(3),
                    "torchflower_crop" => Some(1),
                    _ => None,
                };
                if let Some(mx) = max_age {
                    if let Some(age) = b.get_prop(s16, "age").and_then(|v| v.parse::<u8>().ok()) {
                        if age < mx {
                            let next_s = (age + 1).to_string();
                            return b.with_prop(s16, "age", &next_s).unwrap_or(0);
                        }
                    }
                }
                0
            })
            .collect()
    });
    let next = tbl.get(st as usize).copied().unwrap_or(0);
    (next != 0).then_some(next)
}

/// Default block state for `minecraft:frogspawn`.
#[inline]
pub fn frogspawn_default_state() -> u16 {
    static ST: OnceLock<u16> = OnceLock::new();
    *ST.get_or_init(|| rine_data::get().blocks.default_state("frogspawn"))
}

/// Block state for `minecraft:turtle_egg[eggs=count]` (`count` clamped `1..=4`).
#[inline]
pub fn turtle_egg_state_for_count(count: u8) -> u16 {
    static STATES: OnceLock<[u16; 4]> = OnceLock::new();
    let arr = STATES.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let base = b.default_state("turtle_egg");
        [
            b.with_prop(base, "eggs", "1").unwrap_or(base),
            b.with_prop(base, "eggs", "2").unwrap_or(base),
            b.with_prop(base, "eggs", "3").unwrap_or(base),
            b.with_prop(base, "eggs", "4").unwrap_or(base),
        ]
    });
    arr[(count.clamp(1, 4) - 1) as usize]
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MobTarget {
    Player(usize),
    Mob(i32),
}

#[derive(Copy, Clone, Debug)]
pub struct TargetSnap {
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub width: f32,
}

#[derive(Clone, Copy, Debug)]
pub enum ProjectileShot {
    Arrow { start: [f64; 3], vel: [f64; 3], damage: f32 },
    Trident { start: [f64; 3], vel: [f64; 3] },
    Snowball { start: [f64; 3], vel: [f64; 3] },
    SmallFireball { start: [f64; 3], vel: [f64; 3] },
    LargeFireball { start: [f64; 3], vel: [f64; 3], power: u8 },
    DragonFireball { start: [f64; 3], vel: [f64; 3] },
    WitherSkull { start: [f64; 3], vel: [f64; 3], dangerous: bool },
    BreezeWindCharge { start: [f64; 3], vel: [f64; 3] },
    ShulkerBullet { start: [f64; 3], target_player: Option<usize>, target_mob: Option<i32> },
    LlamaSpit { start: [f64; 3], vel: [f64; 3] },
    SplashPotion { start: [f64; 3], vel: [f64; 3], potion_id: u16 },
    EvokerFangs { pos: [f64; 3] },
    SummonVex { pos: [f64; 3] },
    SonicBoom { target_player: Option<usize>, target_mob: Option<i32>, damage: f32 },
    GuardianLaser { target_player: Option<usize>, target_mob: Option<i32>, magic_damage: f32, attack_damage: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpecialRangedKind {
    Blaze,
    Ghast,
    Witch,
    SnowGolem,
    Llama,
    Breeze,
    Shulker,
    Guardian,
    Evoker,
    Warden,
    Wither,
    EnderDragon,
}

#[derive(Clone, Debug)]
pub struct PlayerSnap {
    pub slot: usize,
    pub eid: i32,
    pub uuid: Uuid,
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub look_dir: [f32; 3],
    pub width: f32,
    pub gamemode: u8,
    pub dead: bool,
    pub held_main: u32,
    pub held_off: u32,
    pub dim: rine_world::DimensionId,
    pub wearing_gold: bool,
    pub wearing_pumpkin: bool,
    /// Active `minecraft:invisibility` status effect (`LivingEntity.getVisibilityPercent`).
    pub invisible: bool,
    /// Fraction of 4 armor slots occupied (`0.0..=1.0`, `LivingEntity.getArmorCoverPercentage`).
    pub armor_cover: f32,
    /// Worn helmet stack for `minecraft:mob_visibility` / mob head detection scaling.
    pub head_stack: crate::stack::Stack,
    pub sprinting: bool,
    pub sneaking: bool,
    pub swimming: bool,
    pub sleeping: bool,
    pub last_hurt_by_eid: Option<i32>,
    pub last_hurt_by_ts: i32,
    pub last_hurt_by_no_retaliate: bool,
    pub last_hurt_target_eid: Option<i32>,
    pub last_hurt_target_ts: i32,
}

impl PlayerSnap {
    /// Vanilla `LivingEntity.getVisibilityPercent(Entity)`:
    /// - Sneaking multiplies by `0.8`.
    /// - Invisibility multiplies by `0.7 * max(armor_cover, 0.1)` (0.07 without armor, 0.175 with 1 piece, 0.7 with full armor).
    /// - Wearing a matching mob head or `minecraft:mob_visibility` component multiplies by its factor (`0.5` for mob heads).
    #[inline]
    pub fn visibility_percent(&self, viewer_entity_name: &str) -> f64 {
        let mut pct = 1.0f64;
        if self.sneaking {
            pct *= 0.8;
        }
        if self.invisible {
            let cover = (self.armor_cover as f64).max(0.1);
            pct *= 0.7 * cover;
        }
        let head_factor = crate::item_use::mob_visibility_factor(&self.head_stack, viewer_entity_name) as f64;
        pct *= head_factor;
        pct
    }
}

/// Fast spatial lookup of alive non-spectator players for AI targeting and despawn checks.
pub struct PlayerIndex {
    list: Vec<PlayerSnap>,
    grid: Option<AHashMap<(rine_world::DimensionId, ChunkPos), Vec<usize>>>,
}

impl PlayerIndex {
    pub fn from_players(players: &[Option<Player>]) -> Self {
        Self::from_players_with_invis(players, |_| false)
    }

    pub fn from_players_with_invis(players: &[Option<Player>], is_invisible: impl Fn(i32) -> bool) -> Self {
        static WEAR_IDS: OnceLock<([u32; 4], u32)> = OnceLock::new();
        let &(gold_ids, pumpkin_id) = WEAR_IDS.get_or_init(|| {
            let it = &rine_data::get().items;
            let id = |n: &str| it.by_name(n).map_or(0, |i| i.id);
            ([id("golden_helmet"), id("golden_chestplate"), id("golden_leggings"), id("golden_boots")], id("carved_pumpkin"))
        });
        let mut list = Vec::new();
        for p in players.iter().flatten() {
            let yr = (p.yaw as f64).to_radians();
            let pr = (p.pitch as f64).to_radians();
            let cp = pr.cos();
            let head = p.inv.slots[5].item;
            let wearing_gold = (5..=8).any(|s| {
                let id = p.inv.slots[s].item;
                id != 0 && gold_ids.contains(&id)
            });
            let armor_pieces = (5..=8).filter(|&s| !p.inv.slots[s].is_empty()).count() as f32;
            let wearing_pumpkin = pumpkin_id != 0 && head == pumpkin_id;
            list.push(PlayerSnap {
                slot: p.slot,
                eid: p.eid,
                uuid: p.uuid,
                pos: p.pos,
                eye_y: p.pos[1] + if p.sneaking { 1.27 } else { 1.62 },
                look_dir: [(-yr.sin() * cp) as f32, (-pr.sin()) as f32, (yr.cos() * cp) as f32],
                width: 0.6,
                gamemode: p.gamemode,
                dead: p.dead,
                held_main: p.inv.hotbar(p.held).item,
                held_off: p.inv.slots[45].item,
                dim: p.dim,
                wearing_gold,
                wearing_pumpkin,
                invisible: is_invisible(p.eid),
                armor_cover: armor_pieces / 4.0,
                head_stack: p.inv.slots[5].clone(),
                sprinting: p.sprinting,
                sneaking: p.sneaking,
                swimming: p.swimming,
                sleeping: p.pose == POSE_SLEEPING,
                last_hurt_by_eid: p.last_hurt_by_eid,
                last_hurt_by_ts: p.last_hurt_by_ts,
                last_hurt_by_no_retaliate: p.last_hurt_by_no_retaliate,
                last_hurt_target_eid: p.last_hurt_target_eid,
                last_hurt_target_ts: p.last_hurt_target_ts,
            });
        }
        let grid = if list.len() > 32 {
            let mut g: AHashMap<(rine_world::DimensionId, ChunkPos), Vec<usize>> = AHashMap::with_capacity(list.len());
            for (idx, p) in list.iter().enumerate() {
                let cp = ChunkPos::of_block(p.pos[0].floor() as i32, p.pos[2].floor() as i32);
                g.entry((p.dim, cp)).or_default().push(idx);
            }
            Some(g)
        } else {
            None
        };
        Self { list, grid }
    }

    pub fn nearest_tempting(&self, dim: rine_world::DimensionId, pos: [f64; 3], food_mask: u32, max_dist_sq: f64) -> Option<usize> {
        let mut best: Option<(usize, f64)> = None;
        if let Some(grid) = &self.grid {
            let r = (max_dist_sq.sqrt() / 16.0).ceil() as i32 + 1;
            let cx = pos[0].floor() as i32 >> 4;
            let cz = pos[2].floor() as i32 >> 4;
            for dx in -r..=r {
                for dz in -r..=r {
                    if let Some(bucket) = grid.get(&(dim, ChunkPos::new(cx + dx, cz + dz))) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.dim != dim || p.dead || p.gamemode == 3 {
                                continue;
                            }
                            let held = tempt_food_mask(p.held_main) | tempt_food_mask(p.held_off);
                            if (held & food_mask) == 0 {
                                continue;
                            }
                            let d2 = dist_sq(pos, p.pos);
                            if d2 <= max_dist_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                                best = Some((p.slot, d2));
                            }
                        }
                    }
                }
            }
        } else {
            for p in &self.list {
                if p.dim != dim || p.dead || p.gamemode == 3 {
                    continue;
                }
                let held = tempt_food_mask(p.held_main) | tempt_food_mask(p.held_off);
                if (held & food_mask) == 0 {
                    continue;
                }
                let d2 = dist_sq(pos, p.pos);
                if d2 <= max_dist_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((p.slot, d2));
                }
            }
        }
        best.map(|(slot, _)| slot)
    }

    pub fn raycast_player(
        &self,
        dim: rine_world::DimensionId,
        start: [f64; 3],
        vel: [f64; 3],
        max_t: f64,
        skip_eid: i32,
        ray_aabb_t: impl Fn([f64; 3], [f64; 3], [f64; 6]) -> Option<f64>,
    ) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        if let Some(grid) = &self.grid {
            let ex = start[0] + vel[0] * max_t;
            let ez = start[2] + vel[2] * max_t;
            let x0 = (start[0].min(ex) - 1.0).floor() as i32 >> 4;
            let x1 = (start[0].max(ex) + 1.0).floor() as i32 >> 4;
            let z0 = (start[2].min(ez) - 1.0).floor() as i32 >> 4;
            let z1 = (start[2].max(ez) + 1.0).floor() as i32 >> 4;
            for cx in x0..=x1 {
                for cz in z0..=z1 {
                    if let Some(bucket) = grid.get(&(dim, ChunkPos::new(cx, cz))) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.dim != dim || p.dead || p.gamemode == 3 || (skip_eid != 0 && p.eid == skip_eid) {
                                continue;
                            }
                            let bb = [p.pos[0] - 0.6, p.pos[1] - 0.3, p.pos[2] - 0.6, p.pos[0] + 0.6, p.pos[1] + 2.1, p.pos[2] + 0.6];
                            if let Some(t) = ray_aabb_t(start, vel, bb) {
                                if t <= max_t && best.is_none_or(|(_, bt)| t < bt) {
                                    best = Some((p.slot, t));
                                }
                            }
                        }
                    }
                }
            }
        } else {
            for p in &self.list {
                if p.dim != dim || p.dead || p.gamemode == 3 || (skip_eid != 0 && p.eid == skip_eid) {
                    continue;
                }
                let bb = [p.pos[0] - 0.6, p.pos[1] - 0.3, p.pos[2] - 0.6, p.pos[0] + 0.6, p.pos[1] + 2.1, p.pos[2] + 0.6];
                if let Some(t) = ray_aabb_t(start, vel, bb) {
                    if t <= max_t && best.is_none_or(|(_, bt)| t < bt) {
                        best = Some((p.slot, t));
                    }
                }
            }
        }
        best
    }

    #[inline]
    pub fn by_slot(&self, slot: usize) -> Option<&PlayerSnap> {
        self.list.iter().find(|p| p.slot == slot)
    }

    /// Visits alive, non-creative/spectator players inside the axis-aligned box around `center`.
    #[inline]
    pub fn for_each_attackable_in_box(&self, dim: rine_world::DimensionId, center: [f64; 3], half: [f64; 3], mut f: impl FnMut(&PlayerSnap)) {
        for p in &self.list {
            if p.dim == dim
                && !p.dead
                && p.gamemode != 1
                && p.gamemode != 3
                && (p.pos[0] - center[0]).abs() <= half[0]
                && (p.pos[1] - center[1]).abs() <= half[1]
                && (p.pos[2] - center[2]).abs() <= half[2]
            {
                f(p);
            }
        }
    }
    pub fn by_eid(&self, eid: i32) -> Option<&PlayerSnap> {
        self.list.iter().find(|p| p.eid == eid)
    }

    #[inline]
    pub fn by_uuid(&self, uuid: Uuid) -> Option<&PlayerSnap> {
        self.list.iter().find(|p| p.uuid == uuid)
    }

    #[inline]
    pub fn nearest(&self, dim: rine_world::DimensionId, pos: [f64; 3], max_dist: f64) -> Option<(&PlayerSnap, f64)> {
        self.nearest_player(dim, pos, max_dist, true)
    }

    pub fn nearest_player(&self, dim: rine_world::DimensionId, pos: [f64; 3], max_dist: f64, targetable_only: bool) -> Option<(&PlayerSnap, f64)> {
        let max_sq = max_dist * max_dist;
        let mut best: Option<(usize, f64)> = None;
        if let Some(grid) = &self.grid {
            let r = (max_dist / 16.0).ceil() as i32 + 1;
            let cx = pos[0].floor() as i32 >> 4;
            let cz = pos[2].floor() as i32 >> 4;
            for dx in -r..=r {
                for dz in -r..=r {
                    if let Some(bucket) = grid.get(&(dim, ChunkPos::new(cx + dx, cz + dz))) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.dim != dim || p.gamemode == 3 || (targetable_only && (p.dead || p.gamemode == 1)) {
                                continue;
                            }
                            let d2 = dist_sq(pos, p.pos);
                            if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                                best = Some((i, d2));
                            }
                        }
                    }
                }
            }
        } else {
            for (i, p) in self.list.iter().enumerate() {
                if p.dim != dim || p.gamemode == 3 || (targetable_only && (p.dead || p.gamemode == 1)) {
                    continue;
                }
                let d2 = dist_sq(pos, p.pos);
                if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                    best = Some((i, d2));
                }
            }
        }
        best.map(|(i, d2)| (&self.list[i], d2))
    }

    /// Nearest targetable player within `base_dist * p.visibility_percent(viewer_entity_name)`
    /// (`TargetingConditions.test` + `LivingEntity.getVisibilityPercent`).
    pub fn nearest_visible_player(&self, dim: rine_world::DimensionId, pos: [f64; 3], base_dist: f64, viewer_entity_name: &str) -> Option<(&PlayerSnap, f64)> {
        let mut best: Option<(usize, f64)> = None;
        for (i, p) in self.list.iter().enumerate() {
            if p.dim != dim || p.gamemode == 3 || p.dead || p.gamemode == 1 {
                continue;
            }
            let eff_dist = (base_dist * p.visibility_percent(viewer_entity_name)).max(2.0);
            let d2 = dist_sq(pos, p.pos);
            if d2 <= eff_dist * eff_dist && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((i, d2));
            }
        }
        best.map(|(i, d2)| (&self.list[i], d2))
    }

    pub fn nearest_any_player_d2(&self, dim: rine_world::DimensionId, pos: [f64; 3]) -> Option<f64> {
        if self.list.is_empty() {
            return None;
        }
        if let Some(grid) = &self.grid {
            let cx = pos[0].floor() as i32 >> 4;
            let cz = pos[2].floor() as i32 >> 4;
            let mut best: Option<f64> = None;
            for dx in -8..=8 {
                for dz in -8..=8 {
                    if let Some(bucket) = grid.get(&(dim, ChunkPos::new(cx + dx, cz + dz))) {
                        for &i in bucket {
                            let p = &self.list[i];
                            if p.dim != dim || p.gamemode == 3 {
                                continue;
                            }
                            let d2 = dist_sq(pos, p.pos);
                            if best.is_none_or(|b| d2 < b) {
                                best = Some(d2);
                            }
                        }
                    }
                }
            }
            if best.is_some() {
                return best;
            }
            return self.list.iter().any(|p| p.dim == dim && p.gamemode != 3).then_some(129.0 * 129.0);
        }
        let mut best: Option<f64> = None;
        for p in &self.list {
            if p.dim != dim || p.gamemode == 3 {
                continue;
            }
            let d2 = dist_sq(pos, p.pos);
            if best.is_none_or(|b| d2 < b) {
                best = Some(d2);
            }
        }
        best
    }
    /// True if any alive non-creative/non-spectator player within `max_dist` is looking toward `pos` (`Creaking.checkCanMove`).
    pub fn any_looking_at(&self, dim: rine_world::DimensionId, pos: [f64; 3], max_dist: f64) -> bool {
        let max_sq = max_dist * max_dist;
        for p in &self.list {
            if p.dim != dim || p.dead || p.gamemode == 1 || p.gamemode == 3 || p.wearing_pumpkin {
                continue;
            }
            let dx = pos[0] - p.pos[0];
            let dy = (pos[1] + 1.4) - p.eye_y;
            let dz = pos[2] - p.pos[2];
            let d2 = dx * dx + dy * dy + dz * dz;
            if d2 < 1e-4 || d2 > max_sq {
                continue;
            }
            let dot = (dx * p.look_dir[0] as f64 + dy * p.look_dir[1] as f64 + dz * p.look_dir[2] as f64) / d2.sqrt();
            if dot > 0.5 {
                return true;
            }
        }
        false
    }

    /// Nearest alive non-spectator swimming player within `max_dist` (`Dolphin.DolphinSwimWithPlayerGoal`).
    pub fn nearest_swimming_player(&self, dim: rine_world::DimensionId, pos: [f64; 3], max_dist: f64) -> Option<(&PlayerSnap, f64)> {
        let max_sq = max_dist * max_dist;
        let mut best: Option<(usize, f64)> = None;
        for (i, p) in self.list.iter().enumerate() {
            if p.dim != dim || p.dead || p.gamemode == 3 || !p.swimming {
                continue;
            }
            let d2 = dist_sq(pos, p.pos);
            if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((i, d2));
            }
        }
        best.map(|(i, d2)| (&self.list[i], d2))
    }

    /// True if any non-spectator sprinting player is within `(7.0, 2.0, 7.0)` (`Armadillo.isScaredBy`).
    pub fn any_scary_to_armadillo(&self, dim: rine_world::DimensionId, pos: [f64; 3]) -> bool {
        for p in &self.list {
            if p.dim != dim || p.dead || p.gamemode == 3 || !p.sprinting {
                continue;
            }
            if (p.pos[0] - pos[0]).abs() <= 7.0
                && (p.pos[1] - pos[1]).abs() <= 2.0
                && (p.pos[2] - pos[2]).abs() <= 7.0
            {
                return true;
            }
        }
        false
    }

    /// Nearest alive non-spectator player within `max_dist` whose held item matches `food_mask`.
    pub fn nearest_holding(&self, dim: rine_world::DimensionId, pos: [f64; 3], food_mask: u32, max_dist: f64) -> Option<(&PlayerSnap, f64)> {
        let max_sq = max_dist * max_dist;
        let mut best: Option<(usize, f64)> = None;
        for (i, p) in self.list.iter().enumerate() {
            if p.dim != dim || p.dead || p.gamemode == 3 {
                continue;
            }
            if ((tempt_food_mask(p.held_main) | tempt_food_mask(p.held_off)) & food_mask) == 0 {
                continue;
            }
            let d2 = dist_sq(pos, p.pos);
            if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                best = Some((i, d2));
            }
        }
        best.map(|(i, d2)| (&self.list[i], d2))
    }

    /// Constructs a `PlayerIndex` directly from prebuilt snapshots (for tests and isolated simulation).
    pub fn from_snaps(list: Vec<PlayerSnap>) -> Self {
        Self { list, grid: None }
    }
}

/// Vanilla `Enderman.isBeingStaredBy0` dot-product check (`dot > 1.0 - 0.025 / dist`, pumpkin mask immunity).
#[inline]
pub fn is_being_stared_at(mob_pos: [f64; 3], mob_eye_y: f64, p: &PlayerSnap) -> bool {
    if p.wearing_pumpkin {
        return false;
    }
    let dx = mob_pos[0] - p.pos[0];
    let dy = mob_eye_y - p.eye_y;
    let dz = mob_pos[2] - p.pos[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt();
    if len < 1e-4 || len > 64.0 {
        return false;
    }
    let dot = (dx * p.look_dir[0] as f64 + dy * p.look_dir[1] as f64 + dz * p.look_dir[2] as f64) / len;
    dot > 1.0 - 0.025 / len
}

#[inline]
pub fn dist_sq(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

/// Zero-allocation 3D Amanatides-Woo DDA voxel raycast for vanilla `Sensing.hasLineOfSight`.
pub fn has_line_of_sight<L: BlockLookup>(lookup: &mut L, from: [f64; 3], to: [f64; 3]) -> bool {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    let dist_sq = dx * dx + dy * dy + dz * dz;
    if dist_sq < 1e-6 {
        return true;
    }
    if dist_sq > 128.0 * 128.0 {
        return false;
    }

    let mut x = from[0].floor() as i32;
    let mut y = from[1].floor() as i32;
    let mut z = from[2].floor() as i32;
    let end_x = to[0].floor() as i32;
    let end_y = to[1].floor() as i32;
    let end_z = to[2].floor() as i32;

    let step_x = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let step_y = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 };
    let step_z = if dz > 0.0 { 1 } else if dz < 0.0 { -1 } else { 0 };

    let t_delta_x = if step_x != 0 { (1.0 / dx).abs() } else { f64::INFINITY };
    let t_delta_y = if step_y != 0 { (1.0 / dy).abs() } else { f64::INFINITY };
    let t_delta_z = if step_z != 0 { (1.0 / dz).abs() } else { f64::INFINITY };

    let mut t_max_x = if step_x > 0 {
        ((x as f64 + 1.0) - from[0]) * t_delta_x
    } else if step_x < 0 {
        (from[0] - x as f64) * t_delta_x
    } else {
        f64::INFINITY
    };
    let mut t_max_y = if step_y > 0 {
        ((y as f64 + 1.0) - from[1]) * t_delta_y
    } else if step_y < 0 {
        (from[1] - y as f64) * t_delta_y
    } else {
        f64::INFINITY
    };
    let mut t_max_z = if step_z > 0 {
        ((z as f64 + 1.0) - from[2]) * t_delta_z
    } else if step_z < 0 {
        (from[2] - z as f64) * t_delta_z
    } else {
        f64::INFINITY
    };

    let tb = table();
    for _ in 0..200 {
        if x == end_x && y == end_y && z == end_z {
            return true;
        }
        if t_max_x < t_max_y {
            if t_max_x < t_max_z {
                x += step_x;
                t_max_x += t_delta_x;
            } else {
                z += step_z;
                t_max_z += t_delta_z;
            }
        } else if t_max_y < t_max_z {
            y += step_y;
            t_max_y += t_delta_y;
        } else {
            z += step_z;
            t_max_z += t_delta_z;
        }
        if y < MIN_Y || y > MAX_Y {
            return false;
        }
        if x == end_x && y == end_y && z == end_z {
            return true;
        }
        let st = lookup.get_block(x, y, z);
        if st != 0 && (tb.flags(st) & (super::path_type::PT_BLOCKS_LIGHT | PT_WATER | super::path_type::PT_LAVA)) == super::path_type::PT_BLOCKS_LIGHT {
            return false;
        }
    }
    false
}

/// Vanilla `LandRandomPos.getPos`: tries up to 10 random candidates and returns the best walkable pos.
pub fn land_random_pos<L: BlockLookup>(
    lookup: &mut L,
    rng: &mut u64,
    origin: [f64; 3],
    xz_range: i32,
    y_range: i32,
    avoid_water: bool,
) -> Option<[i32; 3]> {
    let ox = origin[0].floor() as i32;
    let oy = origin[1].floor() as i32;
    let oz = origin[2].floor() as i32;
    let tb = table();
    let mut best: Option<[i32; 3]> = None;
    let mut best_score = f32::NEG_INFINITY;

    for _ in 0..10 {
        let rx = ox + next_int(rng, 2 * xz_range + 1) - xz_range;
        let ry = (oy + next_int(rng, 2 * y_range + 1) - y_range).clamp(MIN_Y + 1, MAX_Y - 2);
        let rz = oz + next_int(rng, 2 * xz_range + 1) - xz_range;
        if !lookup.is_chunk_loaded(rx >> 4, rz >> 4) {
            continue;
        }
        let mut sy = ry;
        if (tb.flags(lookup.get_block(rx, sy, rz)) & super::path_type::PT_SOLID) != 0 {
            while sy < MAX_Y - 1 && (tb.flags(lookup.get_block(rx, sy, rz)) & super::path_type::PT_SOLID) != 0 && sy < ry + 4 {
                sy += 1;
            }
        } else {
            let mut down = 0;
            while sy > MIN_Y + 1 && down < 6 && (tb.flags(lookup.get_block(rx, sy - 1, rz)) & super::path_type::PT_SOLID) == 0 {
                sy -= 1;
                down += 1;
            }
        }
        let st = lookup.get_block(rx, sy, rz);
        if avoid_water && (tb.flags(st) & PT_WATER) != 0 {
            continue;
        }
        let pt = get_path_type_static(lookup, rx, sy, rz);
        if pt.default_malus() < 0.0 || (avoid_water && pt == super::path_type::PathType::Water) {
            continue;
        }
        let fy = floor_level(lookup, rx, sy, rz);
        if fy < (sy - 2) as f64 {
            continue;
        }
        let score = 0.0 - pt.default_malus();
        if score > best_score {
            best_score = score;
            best = Some([rx, sy, rz]);
        }
    }
    best
}

/// Random water block position for `Guardian` `RandomStrollGoal` (`DefaultRandomPos.getPos` in water).
pub fn water_random_pos<L: BlockLookup>(
    lookup: &mut L,
    rng: &mut u64,
    origin: [f64; 3],
    xz_range: i32,
    y_range: i32,
) -> Option<[i32; 3]> {
    let ox = origin[0].floor() as i32;
    let oy = origin[1].floor() as i32;
    let oz = origin[2].floor() as i32;
    let tb = table();
    for _ in 0..10 {
        let rx = ox + next_int(rng, 2 * xz_range + 1) - xz_range;
        let ry = (oy + next_int(rng, 2 * y_range + 1) - y_range).clamp(MIN_Y + 1, MAX_Y - 2);
        let rz = oz + next_int(rng, 2 * xz_range + 1) - xz_range;
        if !lookup.is_chunk_loaded(rx >> 4, rz >> 4) {
            continue;
        }
        let fl = tb.flags(lookup.get_block(rx, ry, rz));
        if (fl & (PT_WATER | PT_NO_COLLISION)) == (PT_WATER | PT_NO_COLLISION) {
            return Some([rx, ry, rz]);
        }
    }
    None
}

/// Computes a flee position away from `threat_pos` (vanilla `DefaultRandomPos.getPosAway`).
pub fn pos_away_from<L: BlockLookup>(
    lookup: &mut L,
    rng: &mut u64,
    origin: [f64; 3],
    threat: [f64; 3],
    xz_range: i32,
    y_range: i32,
) -> Option<[i32; 3]> {
    let dx = origin[0] - threat[0];
    let dz = origin[2] - threat[2];
    let len = (dx * dx + dz * dz).sqrt().max(1e-3);
    let nx = dx / len;
    let nz = dz / len;
    let ox = origin[0].floor() as i32;
    let oy = origin[1].floor() as i32;
    let oz = origin[2].floor() as i32;
    let tb = table();
    for _ in 0..10 {
        let rx = ox + (nx * xz_range as f64) as i32 + next_int(rng, xz_range + 1) - xz_range / 2;
        let ry = (oy + next_int(rng, 2 * y_range + 1) - y_range).clamp(MIN_Y + 1, MAX_Y - 2);
        let rz = oz + (nz * xz_range as f64) as i32 + next_int(rng, xz_range + 1) - xz_range / 2;
        if !lookup.is_chunk_loaded(rx >> 4, rz >> 4) {
            continue;
        }
        if dist_sq([rx as f64, ry as f64, rz as f64], threat) < dist_sq(origin, threat) {
            continue;
        }
        let mut sy = ry;
        while sy > MIN_Y + 1 && (tb.flags(lookup.get_block(rx, sy - 1, rz)) & super::path_type::PT_SOLID) == 0 && ry - sy < 6 {
            sy -= 1;
        }
        if get_path_type_static(lookup, rx, sy, rz).default_malus() == 0.0 {
            return Some([rx, sy, rz]);
        }
    }
    land_random_pos(lookup, rng, origin, xz_range, y_range, true)
}

/// Vanilla `TamableAnimal.teleportToAroundBlockPos`: 10 attempts in `[-3..=3, -1..=1, -3..=3]`
/// excluding the immediate `[-1..=1, *, -1..=1]` core, requiring `Walkable` (no leaves unless `can_fly`).
pub fn try_teleport_to_owner<L: BlockLookup>(
    lookup: &mut L,
    rng: &mut u64,
    owner_pos: [f64; 3],
    can_fly: bool,
) -> Option<[f64; 3]> {
    let ox = owner_pos[0].floor() as i32;
    let oy = owner_pos[1].floor() as i32;
    let oz = owner_pos[2].floor() as i32;
    let tb = table();
    for _ in 0..10 {
        let xd = next_int(rng, 7) - 3;
        let zd = next_int(rng, 7) - 3;
        if xd.abs() < 2 && zd.abs() < 2 {
            continue;
        }
        let yd = next_int(rng, 3) - 1;
        let tx = ox + xd;
        let ty = (oy + yd).clamp(MIN_Y + 1, MAX_Y - 2);
        let tz = oz + zd;
        if !lookup.is_chunk_loaded(tx >> 4, tz >> 4) {
            continue;
        }
        if get_path_type_static(lookup, tx, ty, tz) != PathType::Walkable {
            continue;
        }
        if !can_fly && tb.raw(lookup.get_block(tx, ty - 1, tz)) == PathType::Leaves {
            continue;
        }
        if get_path_type_static(lookup, tx, ty + 1, tz).default_malus() < 0.0 {
            continue;
        }
        return Some([tx as f64 + 0.5, ty as f64, tz as f64 + 0.5]);
    }
    None
}
