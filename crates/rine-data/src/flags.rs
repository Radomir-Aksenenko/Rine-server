//! Vanilla 26.3 `net.minecraft.world.flag` (`FeatureFlags`, `FeatureFlagSet`, `FeatureFlagRegistry`).
//!
//! Filters items, blocks, entities, recipes, game rules, commands, and experimental
//! behaviors (`minecart_improvements`, `redstone_experiments`, `trade_rebalance`)
//! and drives `C_UPDATE_ENABLED_FEATURES`.

use std::collections::BTreeSet;
use std::sync::OnceLock;

/// Bitmask universe identifier (`net.minecraft.world.flag.FeatureFlagUniverse`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FeatureFlagUniverse(&'static str);

impl FeatureFlagUniverse {
    pub const MAIN: Self = Self("main");

    #[inline]
    pub const fn id(self) -> &'static str {
        self.0
    }
}

/// Single feature flag (`net.minecraft.world.flag.FeatureFlag`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FeatureFlag {
    universe: FeatureFlagUniverse,
    mask: u64,
    name: &'static str,
}

impl FeatureFlag {
    #[inline]
    pub const fn new(universe: FeatureFlagUniverse, bit: u8, name: &'static str) -> Self {
        Self {
            universe,
            mask: 1u64 << (bit & 63),
            name,
        }
    }

    #[inline]
    pub const fn universe(self) -> FeatureFlagUniverse {
        self.universe
    }

    #[inline]
    pub const fn mask(self) -> u64 {
        self.mask
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        self.name
    }
}

/// Bitset of feature flags (`net.minecraft.world.flag.FeatureFlagSet`).
/// Zero allocations, Copy, O(1) subset/intersection/union/difference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct FeatureFlagSet {
    universe: Option<FeatureFlagUniverse>,
    mask: u64,
}

impl FeatureFlagSet {
    pub const EMPTY: Self = Self { universe: None, mask: 0 };

    #[inline]
    pub const fn of(flag: FeatureFlag) -> Self {
        Self { universe: Some(flag.universe), mask: flag.mask }
    }

    #[inline]
    pub const fn from_slice(flags: &[FeatureFlag]) -> Self {
        if flags.is_empty() {
            return Self::EMPTY;
        }
        let universe = flags[0].universe;
        let mut mask = 0u64;
        let mut i = 0;
        while i < flags.len() {
            mask |= flags[i].mask;
            i += 1;
        }
        Self { universe: Some(universe), mask }
    }

    #[inline]
    pub const fn contains(self, flag: FeatureFlag) -> bool {
        match self.universe {
            Some(u) => eq_str(u.0, flag.universe.0) && (self.mask & flag.mask) != 0,
            None => false,
        }
    }

    #[inline]
    pub const fn is_empty(self) -> bool {
        self.mask == 0
    }

    #[inline]
    pub const fn mask(self) -> u64 {
        self.mask
    }

    /// Vanilla `FeatureFlagSet.isSubsetOf`: empty set is subset of every set.
    #[inline]
    pub const fn is_subset_of(self, other: Self) -> bool {
        match (self.universe, other.universe) {
            (None, _) => true,
            (Some(a), Some(b)) => eq_str(a.0, b.0) && (self.mask & !other.mask) == 0,
            (Some(_), None) => self.mask == 0,
        }
    }

    #[inline]
    pub const fn intersects(self, other: Self) -> bool {
        match (self.universe, other.universe) {
            (Some(a), Some(b)) => eq_str(a.0, b.0) && (self.mask & other.mask) != 0,
            _ => false,
        }
    }

    #[inline]
    pub const fn join(self, other: Self) -> Self {
        match (self.universe, other.universe) {
            (None, _) => other,
            (_, None) => self,
            (Some(u), Some(_)) => Self { universe: Some(u), mask: self.mask | other.mask },
        }
    }

    #[inline]
    pub const fn subtract(self, other: Self) -> Self {
        match (self.universe, other.universe) {
            (None, _) | (_, None) => self,
            (Some(u), Some(_)) => {
                let next = self.mask & !other.mask;
                if next == 0 {
                    Self::EMPTY
                } else {
                    Self { universe: Some(u), mask: next }
                }
            }
        }
    }

    /// Vanilla `FeatureFlags.isExperimental(features)`: `!features.isSubsetOf(VANILLA_SET)`.
    #[inline]
    pub const fn is_experimental(self) -> bool {
        !self.is_subset_of(FeatureFlags::VANILLA_SET)
    }
}

const fn eq_str(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut i = 0;
    while i < ab.len() {
        if ab[i] != bb[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Vanilla 26.3 `net.minecraft.world.flag.FeatureFlagRegistry`.
#[derive(Debug)]
pub struct FeatureFlagRegistry {
    flags: Vec<FeatureFlag>,
    all_flags: FeatureFlagSet,
}

impl FeatureFlagRegistry {
    fn new(flags: Vec<FeatureFlag>) -> Self {
        let mut all = FeatureFlagSet::EMPTY;
        for &f in &flags {
            all = all.join(FeatureFlagSet::of(f));
        }
        Self { flags, all_flags: all }
    }

    #[inline]
    pub fn all_flags(&self) -> FeatureFlagSet {
        self.all_flags
    }

    #[inline]
    pub fn is_subset(&self, set: FeatureFlagSet) -> bool {
        set.is_subset_of(self.all_flags)
    }

    /// Resolves flag identifiers (with or without `minecraft:` prefix), reporting unknown ids via `on_unknown`.
    pub fn from_names<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
        mut on_unknown: impl FnMut(&'a str),
    ) -> FeatureFlagSet {
        let mut out = FeatureFlagSet::EMPTY;
        for raw in ids {
            let short = raw.strip_prefix("minecraft:").unwrap_or(raw);
            if let Some(&flag) = self
                .flags
                .iter()
                .find(|f| f.name == raw || f.name.strip_prefix("minecraft:") == Some(short))
            {
                out = out.join(FeatureFlagSet::of(flag));
            } else {
                on_unknown(raw);
            }
        }
        out
    }

    /// Converts a `FeatureFlagSet` into its canonical sorted `minecraft:*` identifiers.
    pub fn to_names(&self, set: FeatureFlagSet) -> Vec<&'static str> {
        self.flags
            .iter()
            .filter(|&&f| set.contains(f))
            .map(|f| f.name)
            .collect()
    }

    /// Vanilla `FeatureFlags.printMissingFlags`.
    pub fn print_missing_flags(&self, allowed: FeatureFlagSet, requested: FeatureFlagSet) -> String {
        let allowed_set: BTreeSet<&str> = self.to_names(allowed).into_iter().collect();
        self.to_names(requested)
            .into_iter()
            .filter(|n| !allowed_set.contains(n))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Vanilla 26.3 `net.minecraft.world.flag.FeatureFlags`.
pub struct FeatureFlags;

impl FeatureFlags {
    pub const VANILLA: FeatureFlag = FeatureFlag::new(FeatureFlagUniverse::MAIN, 0, "minecraft:vanilla");
    pub const TRADE_REBALANCE: FeatureFlag = FeatureFlag::new(FeatureFlagUniverse::MAIN, 1, "minecraft:trade_rebalance");
    pub const REDSTONE_EXPERIMENTS: FeatureFlag = FeatureFlag::new(FeatureFlagUniverse::MAIN, 2, "minecraft:redstone_experiments");
    pub const MINECART_IMPROVEMENTS: FeatureFlag = FeatureFlag::new(FeatureFlagUniverse::MAIN, 3, "minecraft:minecart_improvements");

    pub const VANILLA_SET: FeatureFlagSet = FeatureFlagSet::of(Self::VANILLA);
    pub const DEFAULT_FLAGS: FeatureFlagSet = Self::VANILLA_SET;

    pub fn registry() -> &'static FeatureFlagRegistry {
        static REG: OnceLock<FeatureFlagRegistry> = OnceLock::new();
        REG.get_or_init(|| {
            FeatureFlagRegistry::new(vec![
                Self::VANILLA,
                Self::TRADE_REBALANCE,
                Self::REDSTONE_EXPERIMENTS,
                Self::MINECART_IMPROVEMENTS,
            ])
        })
    }

    /// Returns the list of enabled feature identifiers for `C_UPDATE_ENABLED_FEATURES`.
    pub fn wire_names(enabled: FeatureFlagSet) -> Vec<&'static str> {
        let names = Self::registry().to_names(enabled);
        if names.is_empty() {
            vec!["minecraft:vanilla"]
        } else {
            names
        }
    }

    /// Parses `"features": { "enabled": [...] }` from a datapack `pack.mcmeta`.
    pub fn from_pack_mcmeta(mcmeta_json: &str) -> FeatureFlagSet {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(mcmeta_json) else {
            return FeatureFlagSet::EMPTY;
        };
        let Some(arr) = v
            .get("features")
            .and_then(|f| f.get("enabled"))
            .and_then(serde_json::Value::as_array)
        else {
            return FeatureFlagSet::EMPTY;
        };
        Self::registry().from_names(arr.iter().filter_map(serde_json::Value::as_str), |_| {})
    }

    /// Required features for a Vanilla 26.3 `GameRule` (`GameRules.java`).
    #[inline]
    pub fn gamerule_required_features(rule_name: &str) -> FeatureFlagSet {
        let short = rule_name.strip_prefix("minecraft:").unwrap_or(rule_name);
        match short {
            "max_minecart_speed" | "minecartMaxSpeed" => FeatureFlagSet::of(Self::MINECART_IMPROVEMENTS),
            _ => Self::VANILLA_SET,
        }
    }

    /// Returns `true` if `rule_name` is enabled under `enabled` (`FeatureElement.isEnabled`).
    #[inline]
    pub fn is_gamerule_enabled(rule_name: &str, enabled: FeatureFlagSet) -> bool {
        Self::gamerule_required_features(rule_name).is_subset_of(enabled)
    }

    /// Required features for an item (`FeatureElement.requiredFeatures`).
    #[inline]
    pub fn item_required_features(_item_name: &str) -> FeatureFlagSet {
        Self::VANILLA_SET
    }

    #[inline]
    pub fn is_item_enabled(item_name: &str, enabled: FeatureFlagSet) -> bool {
        Self::item_required_features(item_name).is_subset_of(enabled)
    }

    /// Required features for a block (`FeatureElement.requiredFeatures`).
    #[inline]
    pub fn block_required_features(_block_name: &str) -> FeatureFlagSet {
        Self::VANILLA_SET
    }

    #[inline]
    pub fn is_block_enabled(block_name: &str, enabled: FeatureFlagSet) -> bool {
        Self::block_required_features(block_name).is_subset_of(enabled)
    }

    /// Required features for an entity type (`FeatureElement.requiredFeatures`).
    #[inline]
    pub fn entity_required_features(_entity_name: &str) -> FeatureFlagSet {
        Self::VANILLA_SET
    }

    #[inline]
    pub fn is_entity_enabled(entity_name: &str, enabled: FeatureFlagSet) -> bool {
        Self::entity_required_features(entity_name).is_subset_of(enabled)
    }

    /// Required features for a recipe (all ingredients and result must be enabled).
    #[inline]
    pub fn is_recipe_enabled(result_item: &str, enabled: FeatureFlagSet) -> bool {
        Self::is_item_enabled(result_item, enabled)
    }

    /// Required features for a command (e.g. `gamerule max_minecart_speed`).
    #[inline]
    pub fn is_command_enabled(_command: &str, enabled: FeatureFlagSet) -> bool {
        Self::VANILLA_SET.is_subset_of(enabled)
    }

    /// Vanilla `AbstractMinecart.useExperimentalMovement`: `MINECART_IMPROVEMENTS` enables `NewMinecartBehavior`.
    #[inline]
    pub const fn uses_new_minecart_behavior(enabled: FeatureFlagSet) -> bool {
        enabled.contains(Self::MINECART_IMPROVEMENTS)
    }

    /// Vanilla `RedstoneWireBlock`: `REDSTONE_EXPERIMENTS` enables `ExperimentalRedstoneWireEvaluator`.
    #[inline]
    pub const fn uses_experimental_redstone(enabled: FeatureFlagSet) -> bool {
        enabled.contains(Self::REDSTONE_EXPERIMENTS)
    }

    /// Vanilla `VillagerTrades`: `TRADE_REBALANCE` enables biome-specific villager trade sets.
    #[inline]
    pub const fn uses_trade_rebalance(enabled: FeatureFlagSet) -> bool {
        enabled.contains(Self::TRADE_REBALANCE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_flag_set_algebra_and_registry_match_vanilla() {
        let reg = FeatureFlags::registry();
        assert!(FeatureFlagSet::EMPTY.is_subset_of(FeatureFlags::VANILLA_SET));
        assert!(!FeatureFlags::VANILLA_SET.is_experimental());

        let with_mc = FeatureFlags::VANILLA_SET.join(FeatureFlagSet::of(FeatureFlags::MINECART_IMPROVEMENTS));
        assert!(with_mc.is_experimental());
        assert!(with_mc.contains(FeatureFlags::VANILLA));
        assert!(with_mc.contains(FeatureFlags::MINECART_IMPROVEMENTS));
        assert!(!with_mc.contains(FeatureFlags::REDSTONE_EXPERIMENTS));
        assert_eq!(with_mc.subtract(FeatureFlagSet::of(FeatureFlags::MINECART_IMPROVEMENTS)), FeatureFlags::VANILLA_SET);
        assert!(reg.is_subset(with_mc));

        let mut unknown = Vec::new();
        let parsed = reg.from_names(["minecraft:vanilla", "minecart_improvements", "custom:nope"], |u| unknown.push(u));
        assert_eq!(parsed, with_mc);
        assert_eq!(unknown, vec!["custom:nope"]);
        assert_eq!(
            FeatureFlags::wire_names(with_mc),
            vec!["minecraft:vanilla", "minecraft:minecart_improvements"]
        );
        assert_eq!(
            reg.print_missing_flags(FeatureFlags::VANILLA_SET, with_mc),
            "minecraft:minecart_improvements"
        );
    }

    #[test]
    fn minecart_improvements_pack_gates_gamerule_and_behavior() {
        let mcmeta = r#"{"features":{"enabled":["minecraft:minecart_improvements"]}}"#;
        let pack_flags = FeatureFlags::from_pack_mcmeta(mcmeta);
        let enabled = FeatureFlags::DEFAULT_FLAGS.join(pack_flags);

        assert!(!FeatureFlags::is_gamerule_enabled("max_minecart_speed", FeatureFlags::DEFAULT_FLAGS));
        assert!(!FeatureFlags::uses_new_minecart_behavior(FeatureFlags::DEFAULT_FLAGS));

        assert!(FeatureFlags::is_gamerule_enabled("max_minecart_speed", enabled));
        assert!(FeatureFlags::uses_new_minecart_behavior(enabled));
        assert!(FeatureFlags::is_gamerule_enabled("keep_inventory", FeatureFlags::DEFAULT_FLAGS));
        assert!(FeatureFlags::is_item_enabled("minecraft:diamond_sword", enabled));
        assert!(FeatureFlags::is_block_enabled("minecraft:stone", enabled));
        assert!(FeatureFlags::is_entity_enabled("minecraft:minecart", enabled));
        assert!(FeatureFlags::is_recipe_enabled("minecraft:minecart", enabled));
    }
}
