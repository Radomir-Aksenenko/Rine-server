//! Complete Vanilla 26.3 Loot Table catalog (all 1447 built-in tables).
//!
//! Decompresses `rine_data::raw::ALL_LOOT_TABLES_Z` once and compiles all tables
//! into `CompiledTable`s backed by 20/20 `LootItemConditions`, 42/42 `LootItemFunctions`
//! (including real `enchant_randomly`, `enchant_with_levels`, `exploration_map`),
//! and 9/9 `LootPoolEntryTypes`.
//!
//! Reference: `net.minecraft.world.level.storage.loot.BuiltInLootTables`.

use super::loot_cond::{ensure_ns, LootEvalCtx};
use super::loot_eval::CompiledTable;
use super::ItemTemplate;
use ahash::AHashMap;
use serde_json::Value;
use std::io::Read;
use std::sync::OnceLock;

/// Precompiled registry of all 1447 Vanilla 26.3 loot tables, with O(1) zero-allocation
/// lookup indices for block (`minecraft:blocks/*`) and entity (`minecraft:entities/*`) tables.
pub struct LootCatalog {
    tables: Vec<CompiledTable>,
    by_name: AHashMap<String, usize>,
    block_idx: Vec<Option<usize>>,
    entity_idx: Vec<Option<usize>>,
}

static CATALOG: OnceLock<LootCatalog> = OnceLock::new();

pub fn catalog() -> &'static LootCatalog {
    CATALOG.get_or_init(LootCatalog::load_builtin)
}

impl LootCatalog {
    fn load_builtin() -> Self {
        let mut dec = flate2::read::ZlibDecoder::new(rine_data::raw::ALL_LOOT_TABLES_Z);
        let mut raw = Vec::with_capacity(700 * 1024);
        let _ = dec.read_to_end(&mut raw);
        let map: serde_json::Map<String, Value> =
            serde_json::from_slice(&raw).unwrap_or_default();
        let mut tables = Vec::with_capacity(map.len());
        let mut by_name = AHashMap::with_capacity(map.len());
        for (k, v) in &map {
            let idx = tables.len();
            tables.push(CompiledTable::parse(v));
            by_name.insert(ensure_ns(k), idx);
        }
        let data = rine_data::get();
        let mut block_idx = vec![None; data.blocks.blocks.len()];
        for b in &data.blocks.blocks {
            let short = b.name.strip_prefix("minecraft:").unwrap_or(&b.name);
            let key = format!("minecraft:blocks/{short}");
            if let Some(&ti) = by_name.get(&key) {
                block_idx[b.id as usize] = Some(ti);
            }
        }
        let mut entity_idx = vec![None; data.entities.list.len()];
        for (eid, et) in data.entities.list.iter().enumerate() {
            let short = et.name.strip_prefix("minecraft:").unwrap_or(&et.name);
            let key = format!("minecraft:entities/{short}");
            if let Some(&ti) = by_name.get(&key) {
                entity_idx[eid] = Some(ti);
            }
        }
        Self { tables, by_name, block_idx, entity_idx }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.tables.len()
    }

    #[inline]
    pub fn get(&self, id: &str) -> Option<&CompiledTable> {
        if let Some(&idx) = self.by_name.get(id) {
            return self.tables.get(idx);
        }
        if !id.contains(':') {
            let key = ensure_ns(id);
            return self.by_name.get(&key).and_then(|&idx| self.tables.get(idx));
        }
        None
    }

    #[inline]
    pub fn block_table(&self, block_id: usize) -> Option<&CompiledTable> {
        self.block_idx.get(block_id).copied().flatten().and_then(|i| self.tables.get(i))
    }

    #[inline]
    pub fn entity_table(&self, entity_id: usize) -> Option<&CompiledTable> {
        self.entity_idx.get(entity_id).copied().flatten().and_then(|i| self.tables.get(i))
    }

    #[inline]
    pub fn contains(&self, id: &str) -> bool {
        self.get(id).is_some()
    }

    /// Rolls any built-in loot table by id (`"minecraft:chests/simple_dungeon"` or `"chests/simple_dungeon"`).
    pub fn roll_templates(
        &self,
        table_id: &str,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
    ) -> Vec<ItemTemplate> {
        let mut out = Vec::new();
        let Some(table) = self.get(table_id) else {
            return out;
        };
        let lookup = |sub: &str| self.get(sub);
        table.roll(ctx, rng, &lookup, &mut out);
        out.retain(|t| t.item != 0 && t.count > 0);
        out
    }

    /// Hot-path O(1) zero-string block drop evaluation using the unified Vanilla 26.3 loot engine.
    pub fn roll_block_templates(
        &self,
        block_id: usize,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        out: &mut Vec<ItemTemplate>,
    ) {
        out.clear();
        let Some(table) = self.block_table(block_id) else {
            return;
        };
        let lookup = |sub: &str| self.get(sub);
        table.roll(ctx, rng, &lookup, out);
        out.retain(|t| t.item != 0 && t.count > 0);
    }

    /// Hot-path O(1) zero-string entity drop evaluation using the unified Vanilla 26.3 loot engine.
    pub fn roll_entity_templates(
        &self,
        entity_id: usize,
        ctx: &LootEvalCtx<'_>,
        rng: &mut u64,
        out: &mut Vec<ItemTemplate>,
    ) {
        out.clear();
        let Some(table) = self.entity_table(entity_id) else {
            return;
        };
        let lookup = |sub: &str| self.get(sub);
        table.roll(ctx, rng, &lookup, out);
        out.retain(|t| t.item != 0 && t.count > 0);
    }
}

/// Rolls `minecraft:gameplay/fishing` (`fish`, `junk`, `treasure` sub-tables with `luck`,
/// `fishing_in_open_water`, biome check for jungle bamboo/cocoa, and tool enchantments).
pub fn roll_fishing(
    luck: f32,
    in_open_water: bool,
    biome: Option<&str>,
    tool: Option<&ItemTemplate>,
    rng: &mut u64,
) -> Vec<ItemTemplate> {
    let ctx = LootEvalCtx {
        luck,
        fishing_in_open_water: Some(in_open_water),
        biome,
        tool,
        ..LootEvalCtx::default()
    };
    catalog().roll_templates("minecraft:gameplay/fishing", &ctx, rng)
}

/// Rolls a chest, TrialSpawner, Vault, or ominous Vault loot table with luck and origin.
pub fn roll_chest_or_vault(
    table_id: &str,
    luck: f32,
    origin: Option<[f64; 3]>,
    mut seed: u64,
) -> Vec<ItemTemplate> {
    if seed == 0 {
        seed = 0x9E37_79B9_7F4A_7C15;
    }
    let ctx = LootEvalCtx {
        luck,
        origin,
        ..LootEvalCtx::default()
    };
    catalog().roll_templates(table_id, &ctx, &mut seed)
}

/// Rolls `minecraft:entities/<entity_short>` using Vanilla 26.3 JSON loot tables
/// (handles sheep color/sheared, wither_skeleton skull, creeper music disc, bogged/stray
/// tipped arrows, elder_guardian tide armor trim, looting, fire smelting).
pub fn roll_entity_drops(
    entity_short: &str,
    ctx: &LootEvalCtx<'_>,
    rng: &mut u64,
) -> Vec<ItemTemplate> {
    let short = entity_short.strip_prefix("minecraft:").unwrap_or(entity_short);
    let table_id = format!("minecraft:entities/{short}");
    catalog().roll_templates(&table_id, ctx, rng)
}

/// Rolls `minecraft:gameplay/piglin_bartering` (exact Vanilla 26.3 weights, counts,
/// `soul_speed` books/boots, fire resistance potions, spectral arrows, etc.).
pub fn roll_piglin_barter(rng: &mut u64) -> Vec<ItemTemplate> {
    let ctx = LootEvalCtx::default();
    catalog().roll_templates("minecraft:gameplay/piglin_bartering", &ctx, rng)
}

/// Rolls `minecraft:gameplay/hero_of_the_village/<profession>_gift`.
pub fn roll_hero_of_the_village_gift(profession_short: &str, rng: &mut u64) -> Vec<ItemTemplate> {
    let short = profession_short.strip_prefix("minecraft:").unwrap_or(profession_short);
    let table_id = format!("minecraft:gameplay/hero_of_the_village/{short}_gift");
    let ctx = LootEvalCtx::default();
    catalog().roll_templates(&table_id, &ctx, rng)
}

/// Rolls `minecraft:shearing/*` (`sheep/<color>`, `mooshroom/red`, `mooshroom/brown`,
/// `bogged`, `snow_golem`, or `copper_golem` fallback).
pub fn roll_shearing(
    entity_short: &str,
    variant_or_color: Option<&str>,
    rng: &mut u64,
) -> Vec<ItemTemplate> {
    let short = entity_short.strip_prefix("minecraft:").unwrap_or(entity_short);
    let ctx = LootEvalCtx::default();
    if let Some(var) = variant_or_color {
        let vshort = var.strip_prefix("minecraft:").unwrap_or(var);
        let specific = format!("minecraft:shearing/{short}/{vshort}");
        if catalog().contains(&specific) {
            return catalog().roll_templates(&specific, &ctx, rng);
        }
    }
    let general = format!("minecraft:shearing/{short}");
    if catalog().contains(&general) {
        return catalog().roll_templates(&general, &ctx, rng);
    }
    if short == "copper_golem" {
        if let Some(poppy) = rine_data::get().items.by_name("minecraft:poppy") {
            return vec![ItemTemplate { item: poppy.id, count: 1, damage: 0, patch: None }];
        }
    }
    Vec::new()
}

/// Rolls `minecraft:gameplay/cat_morning_gift`.
pub fn roll_cat_morning_gift(rng: &mut u64) -> Vec<ItemTemplate> {
    catalog().roll_templates("minecraft:gameplay/cat_morning_gift", &LootEvalCtx::default(), rng)
}

/// Rolls `minecraft:gameplay/sniffer_digging`.
pub fn roll_sniffer_digging(rng: &mut u64) -> Vec<ItemTemplate> {
    catalog().roll_templates("minecraft:gameplay/sniffer_digging", &LootEvalCtx::default(), rng)
}

/// Rolls `minecraft:gameplay/panda_sneeze`.
pub fn roll_panda_sneeze(rng: &mut u64) -> Vec<ItemTemplate> {
    catalog().roll_templates("minecraft:gameplay/panda_sneeze", &LootEvalCtx::default(), rng)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::ids;

    #[test]
    fn loads_all_1447_vanilla_loot_tables_and_rolls_every_category() {
        rine_data::init();
        let cat = catalog();
        assert_eq!(cat.len(), 1447, "all 1447 Vanilla 26.3 loot tables must load");

        let mut rng = 0x1234_5678_9ABC_DEF1_u64;

        // 1. Piglin bartering
        let mut saw_soul_speed_or_potion = false;
        for _ in 0..300 {
            let items = roll_piglin_barter(&mut rng);
            assert!(!items.is_empty());
            for s in &items {
                let name = rine_data::get().items.get(s.item).map(|i| i.name.as_str()).unwrap_or("");
                if name == "minecraft:enchanted_book" || name == "minecraft:potion" {
                    saw_soul_speed_or_potion = true;
                }
            }
        }
        assert!(saw_soul_speed_or_potion, "piglin bartering must produce enchanted_book/potion");

        // 2. Hero of the village gifts
        assert!(!roll_hero_of_the_village_gift("librarian", &mut rng).is_empty());
        assert!(!roll_hero_of_the_village_gift("armorer", &mut rng).is_empty());

        // 3. Gameplay & shearing tables
        assert!(!roll_cat_morning_gift(&mut rng).is_empty());
        assert!(!roll_sniffer_digging(&mut rng).is_empty());
        assert!(!roll_shearing("sheep", Some("red"), &mut rng).is_empty());
        assert!(!roll_shearing("mooshroom", Some("brown"), &mut rng).is_empty());
        assert!(!roll_shearing("bogged", None, &mut rng).is_empty());
        assert!(!roll_shearing("copper_golem", None, &mut rng).is_empty());

        // 4. Entity drops (colored sheep, sheared sheep, creeper by skeleton, wither_skeleton with looting, elder_guardian)
        let red_sheep_ctx = LootEvalCtx {
            entity_name: Some("sheep"),
            sheep_color: Some("red"),
            sheep_sheared: Some(false),
            ..LootEvalCtx::default()
        };
        let red_drops = roll_entity_drops("sheep", &red_sheep_ctx, &mut rng);
        assert!(
            red_drops.iter().any(|s| rine_data::get().items.get(s.item).is_some_and(|i| i.name == "minecraft:red_wool")),
            "unsheared red sheep must drop red_wool"
        );
        let sheared_ctx = LootEvalCtx {
            entity_name: Some("sheep"),
            sheep_color: Some("red"),
            sheep_sheared: Some(true),
            ..LootEvalCtx::default()
        };
        let sheared_drops = roll_entity_drops("sheep", &sheared_ctx, &mut rng);
        assert!(
            !sheared_drops.iter().any(|s| rine_data::get().items.get(s.item).is_some_and(|i| i.name.ends_with("_wool"))),
            "sheared sheep must not drop wool"
        );

        let creeper_ctx = LootEvalCtx {
            entity_name: Some("creeper"),
            attacker_entity_type: Some("skeleton"),
            ..LootEvalCtx::default()
        };
        let creeper_drops = roll_entity_drops("creeper", &creeper_ctx, &mut rng);
        assert!(
            creeper_drops.iter().any(|s| rine_data::get().items.get(s.item).is_some_and(|i| i.name.starts_with("minecraft:music_disc_"))),
            "creeper killed by skeleton must drop music disc"
        );

        let ws_ctx = LootEvalCtx {
            entity_name: Some("wither_skeleton"),
            killed_by_player: true,
            attacker_looting: 3,
            ..LootEvalCtx::default()
        };
        let mut saw_skull = false;
        for _ in 0..200 {
            if roll_entity_drops("wither_skeleton", &ws_ctx, &mut rng)
                .iter()
                .any(|s| rine_data::get().items.get(s.item).is_some_and(|i| i.name == "minecraft:wither_skeleton_skull"))
            {
                saw_skull = true;
                break;
            }
        }
        assert!(saw_skull, "wither_skeleton killed by player with looting 3 must drop skull");

        let eg_ctx = LootEvalCtx {
            entity_name: Some("elder_guardian"),
            killed_by_player: true,
            ..LootEvalCtx::default()
        };
        let mut saw_trim = false;
        for _ in 0..80 {
            if roll_entity_drops("elder_guardian", &eg_ctx, &mut rng)
                .iter()
                .any(|s| rine_data::get().items.get(s.item).is_some_and(|i| i.name == "minecraft:tide_armor_trim_smithing_template"))
            {
                saw_trim = true;
                break;
            }
        }
        assert!(saw_trim, "elder_guardian must drop tide_armor_trim_smithing_template");

        // 5. Shipwreck map exploration_map (real map_id + map_decorations with red_x)
        let mut saw_map = false;
        for seed in 1..40u64 {
            for s in roll_chest_or_vault("minecraft:chests/shipwreck_map", 0.0, Some([100.0, 64.0, 200.0]), seed * 997) {
                if rine_data::get().items.get(s.item).is_some_and(|i| i.name == "minecraft:filled_map") {
                    assert!(s.patch.as_deref().and_then(|p| p.get_nbt(ids().map_id)).is_some(), "exploration_map must assign map_id");
                    assert!(s.patch.as_deref().and_then(|p| p.get_nbt(ids().map_decorations)).is_some(), "exploration_map must set map_decorations");
                    saw_map = true;
                    break;
                }
            }
            if saw_map {
                break;
            }
        }
        assert!(saw_map, "chests/shipwreck_map must generate a real exploration filled_map");

        // 6. End city / Bastion / Ominous Vault chests produce REAL enchantments (not unenchanted stubs!)
        let mut saw_enchanted_gear = false;
        for seed in 1..40u64 {
            for s in roll_chest_or_vault("minecraft:chests/end_city_treasure", 0.0, None, seed * 7919) {
                let p = s.patch.as_deref();
                if p.and_then(|p| p.get_nbt(ids().enchantments)).is_some()
                    || p.and_then(|p| p.get_nbt(ids().stored_enchantments)).is_some()
                {
                    saw_enchanted_gear = true;
                    break;
                }
            }
            if saw_enchanted_gear {
                break;
            }
        }
        assert!(saw_enchanted_gear, "end_city_treasure must produce real enchanted items");

        let mut saw_vault_reward = false;
        for seed in 1..40u64 {
            for s in roll_chest_or_vault("minecraft:chests/trial_chambers/reward_ominous", 0.0, None, seed * 1009) {
                let p = s.patch.as_deref();
                if p.and_then(|p| p.get_nbt(ids().enchantments)).is_some()
                    || p.and_then(|p| p.get_nbt(ids().stored_enchantments)).is_some()
                {
                    saw_vault_reward = true;
                    break;
                }
            }
            if saw_vault_reward {
                break;
            }
        }
        assert!(saw_vault_reward, "trial_chambers/reward_ominous must produce real enchanted vault rewards");
    }
}
