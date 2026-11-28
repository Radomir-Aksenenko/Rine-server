use ahash::AHashMap;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct ItemInfo {
    pub id: u32,
    pub name: String,
    #[serde(rename = "maxStack")]
    pub max_stack: i32,
    #[serde(rename = "maxDamage", default)]
    pub max_damage: i32,
    /// Name of the block this item places, if any.
    pub block: Option<String>,
    #[serde(default)]
    pub food: Option<serde_json::Value>,
}

pub struct Items {
    pub items: Vec<ItemInfo>,
    /// item id -> default block state it places (0 = none)
    pub places: Vec<u16>,
    by_name: AHashMap<String, u32>,
    by_short: AHashMap<String, u32>,
}

impl Items {
    pub fn load(blocks: &crate::blocks::Blocks) -> Self {
        let items: Vec<ItemInfo> = serde_json::from_str(include_str!("../assets/items.json")).expect("items.json");
        let places = items
            .iter()
            .map(|i| i.block.as_deref().and_then(|b| blocks.block(b)).map(|b| b.default_state as u16).unwrap_or(0))
            .collect();
        let mut by_name = AHashMap::with_capacity(items.len());
        let mut by_short = AHashMap::with_capacity(items.len());
        for (idx, item) in items.iter().enumerate() {
            let idx = idx as u32;
            by_name.entry(item.name.clone()).or_insert(idx);
            if let Some(short) = item.name.strip_prefix("minecraft:") {
                by_short.entry(short.to_string()).or_insert(idx);
            }
        }
        Self { items, places, by_name, by_short }
    }
    pub fn get(&self, id: u32) -> Option<&ItemInfo> {
        self.items.get(id as usize)
    }
    #[inline]
    pub fn by_name(&self, name: &str) -> Option<&ItemInfo> {
        let id = if name.contains(':') { self.by_name.get(name) } else { self.by_short.get(name) };
        id.map(|&i| &self.items[i as usize])
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn item_lookup_matches_full_and_short_names() {
        let d = crate::init();
        for item in &d.items.items {
            assert_eq!(d.items.by_name(&item.name).map(|it| it.id), Some(item.id));
            if let Some(short) = item.name.strip_prefix("minecraft:") {
                assert_eq!(d.items.by_name(short).map(|it| it.id), Some(item.id));
            }
        }
        assert!(d.items.by_name("nope_item").is_none());
        assert!(d.items.by_name("custom:apple").is_none());
        assert!(d.items.by_name("minecraft:nope_item").is_none());
    }
}
