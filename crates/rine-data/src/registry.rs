use ahash::{AHashMap, AHashSet};
use rine_protocol::Writer;
use std::collections::BTreeMap;

/// Registries synchronized in configuration, in vanilla send order
/// (RegistryDataLoader.SYNCHRONIZED_REGISTRIES, see docs/spec/01).
pub const SYNCED: &[&str] = &[
    "minecraft:worldgen/biome",
    "minecraft:chat_type",
    "minecraft:trim_pattern",
    "minecraft:trim_material",
    "minecraft:wolf_variant",
    "minecraft:wolf_sound_variant",
    "minecraft:pig_variant",
    "minecraft:pig_sound_variant",
    "minecraft:frog_variant",
    "minecraft:cat_variant",
    "minecraft:cat_sound_variant",
    "minecraft:cow_sound_variant",
    "minecraft:cow_variant",
    "minecraft:chicken_sound_variant",
    "minecraft:chicken_variant",
    "minecraft:zombie_nautilus_variant",
    "minecraft:painting_variant",
    "minecraft:sulfur_cube_archetype",
    "minecraft:dimension_type",
    "minecraft:damage_type",
    "minecraft:banner_pattern",
    "minecraft:enchantment",
    "minecraft:jukebox_song",
    "minecraft:instrument",
    "minecraft:test_environment",
    "minecraft:test_instance",
    "minecraft:dialog",
    "minecraft:world_clock",
    "minecraft:timeline",
    "minecraft:decorated_pot_pattern",
    "minecraft:block_transformer",
    "minecraft:worldgen/block_state_provider",
];

pub struct Registry {
    pub name: String,
    pub entries: Vec<String>,
    pub index: AHashMap<String, u32>,
    short_index: AHashMap<String, u32>,
}

impl Registry {
    fn new(name: String, entries: Vec<String>) -> Self {
        let mut index = AHashMap::with_capacity(entries.len());
        let mut short_index = AHashMap::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            let id = i as u32;
            index.insert(e.clone(), id);
            if let Some(short) = e.strip_prefix("minecraft:") {
                short_index.insert(short.to_string(), id);
            }
        }
        Self { name, entries, index, short_index }
    }
    #[inline]
    pub fn id(&self, name: &str) -> Option<u32> {
        self.index.get(name).copied()
    }
    #[inline]
    pub fn id_with_default_ns(&self, name: &str) -> Option<u32> {
        if name.contains(':') { self.index.get(name).copied() } else { self.short_index.get(name).copied() }
    }
    pub fn name(&self, id: u32) -> Option<&str> {
        self.entries.get(id as usize).map(|s| s.as_str())
    }
}

struct TagMap {
    by_name: AHashMap<String, usize>,
    canon_keys: Vec<String>,
    sets: Vec<AHashSet<String>>,
}

pub struct Registries {
    /// Built-in (static) registries: block, item, entity_type, sound_event...
    pub builtin: AHashMap<String, Registry>,
    /// Synchronized datapack registries in SYNCED order.
    pub synced: Vec<Registry>,
    /// Raw resolved tags: registry -> tag -> entry names.
    pub tags: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    synced_index: AHashMap<String, usize>,
    tag_maps: AHashMap<String, TagMap>,
}

impl Registries {
    pub fn load() -> Self {
        let builtin_raw: BTreeMap<String, Vec<String>> =
            serde_json::from_str(include_str!("../assets/registries.json")).unwrap();
        let dp_raw: BTreeMap<String, Vec<String>> =
            serde_json::from_str(include_str!("../assets/datapack_registries.json")).unwrap();
        let tags: BTreeMap<String, BTreeMap<String, Vec<String>>> =
            serde_json::from_str(include_str!("../assets/tags.json")).unwrap();
        let builtin = builtin_raw.into_iter().map(|(k, v)| (k.clone(), Registry::new(k, v))).collect();
        let synced: Vec<Registry> = SYNCED
            .iter()
            .map(|r| Registry::new(r.to_string(), dp_raw.get(*r).cloned().unwrap_or_default()))
            .collect();
        let synced_index = synced.iter().enumerate().map(|(i, r)| (r.name.clone(), i)).collect();
        let mut tag_maps = AHashMap::with_capacity(tags.len());
        for (reg_name, reg_tags) in &tags {
            let mut canon_keys = Vec::with_capacity(reg_tags.len());
            let mut sets = Vec::with_capacity(reg_tags.len());
            let mut by_name = AHashMap::with_capacity(reg_tags.len() * 2);
            for (k, entries) in reg_tags {
                let idx = canon_keys.len();
                canon_keys.push(k.clone());
                let mut set = AHashSet::with_capacity(entries.len() * 2);
                for e in entries {
                    set.insert(e.clone());
                    if let Some(short) = e.strip_prefix("minecraft:") {
                        if !short.contains(':') {
                            set.insert(short.to_string());
                        }
                    }
                }
                sets.push(set);
                by_name.insert(k.clone(), idx);
            }
            for (idx, k) in canon_keys.iter().enumerate() {
                if let Some(short) = k.strip_prefix("minecraft:") {
                    by_name.entry(short.to_string()).or_insert(idx);
                }
            }
            for (idx, k) in canon_keys.iter().enumerate() {
                if !k.contains(':') {
                    by_name.entry(format!("minecraft:{k}")).or_insert(idx);
                }
            }
            tag_maps.insert(reg_name.clone(), TagMap { by_name, canon_keys, sets });
        }
        Self { builtin, synced, tags, synced_index, tag_maps }
    }

    pub fn reg(&self, name: &str) -> &Registry {
        self.find(name).unwrap_or_else(|| panic!("unknown registry {name}"))
    }

    /// Id of an entry in a builtin or synced registry.
    #[inline]
    pub fn id(&self, reg: &str, entry: &str) -> Option<u32> {
        self.find(reg).and_then(|r| r.id(entry))
    }

    /// Registry by name, if it exists (builtin or synced).
    #[inline]
    pub fn find(&self, name: &str) -> Option<&Registry> {
        self.builtin.get(name).or_else(|| self.synced_index.get(name).map(|&i| &self.synced[i]))
    }

    /// Tag entries (`tag` and entries with or without `minecraft:`).
    #[inline]
    pub fn tag(&self, reg: &str, tag: &str) -> Option<&Vec<String>> {
        let tm = self.tag_maps.get(reg)?;
        let &idx = tm.by_name.get(tag)?;
        self.tags.get(reg)?.get(&tm.canon_keys[idx])
    }

    /// Whether `entry` is in `#tag` of `reg`.
    #[inline]
    pub fn tag_contains(&self, reg: &str, tag: &str, entry: &str) -> bool {
        let Some(tm) = self.tag_maps.get(reg) else { return false };
        let Some(&idx) = tm.by_name.get(tag) else { return false };
        tm.sets[idx].contains(entry)
    }

    #[inline]
    pub fn synced(&self, reg: &str) -> &Registry {
        &self.synced[self.synced_index[reg]]
    }

    /// Body of clientbound update_tags (without packet id).
    pub fn tags_payload(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut regs = Vec::new();
        for (reg, tags) in &self.tags {
            let r = match self.find(reg) {
                Some(r) => r,
                None => continue,
            };
            let mut body = Vec::new();
            let mut n = 0;
            for (tag, entries) in tags {
                let ids: Vec<u32> = entries.iter().filter_map(|e| r.id(e)).collect();
                body.w_str(tag);
                body.w_varint(ids.len() as i32);
                for id in ids {
                    body.w_varint(id as i32);
                }
                n += 1;
            }
            if n > 0 {
                regs.push((reg.clone(), n, body));
            }
        }
        out.w_varint(regs.len() as i32);
        for (reg, n, body) in regs {
            out.w_str(&reg);
            out.w_varint(n);
            out.extend_from_slice(&body);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    fn ref_tag<'a>(r: &'a super::Registries, reg: &str, tag: &str) -> Option<&'a Vec<String>> {
        let t = r.tags.get(reg)?;
        t.get(tag)
            .or_else(|| t.get(&format!("minecraft:{tag}")))
            .or_else(|| tag.strip_prefix("minecraft:").and_then(|x| t.get(x)))
    }

    #[test]
    fn synced_find_and_tag_lookups_match_reference() {
        let d = crate::init();
        let r = &d.registries;
        for name in super::SYNCED {
            assert_eq!(r.synced(name).name, *name);
            assert_eq!(r.find(name).map(|x| x.name.as_str()), Some(*name));
            assert_eq!(r.reg(name).name, *name);
        }
        let item_reg = r.reg("minecraft:item");
        assert_eq!(item_reg.id("minecraft:diamond"), item_reg.id_with_default_ns("diamond"));
        assert_eq!(item_reg.id("minecraft:diamond"), item_reg.id_with_default_ns("minecraft:diamond"));
        assert_eq!(item_reg.id_with_default_ns("custom:diamond"), None);

        for (reg, tags) in &r.tags {
            for (k, entries) in tags {
                assert_eq!(r.tag(reg, k), ref_tag(r, reg, k));
                if let Some(short) = k.strip_prefix("minecraft:") {
                    assert_eq!(r.tag(reg, short), ref_tag(r, reg, short));
                } else {
                    let full = format!("minecraft:{k}");
                    assert_eq!(r.tag(reg, &full), ref_tag(r, reg, &full));
                }
                if let Some(first) = entries.first() {
                    assert!(r.tag_contains(reg, k, first));
                    if let Some(short_e) = first.strip_prefix("minecraft:") {
                        assert!(r.tag_contains(reg, k, short_e));
                    }
                    assert!(!r.tag_contains(reg, k, "custom:nonexistent_entry"));
                }
            }
        }
        assert!(!r.tag_contains("minecraft:block", "leaves", "stone"));
        assert!(!r.tag_contains("minecraft:block", "leaves", "custom:oak_leaves"));
        assert!(!r.tag_contains("minecraft:nope", "leaves", "oak_leaves"));
    }
}
