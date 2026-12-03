//! Pure leaf helpers for datapack block-tag merging and built-in extra configured feature JSONs.

use std::collections::{BTreeSet, HashMap, HashSet};

use serde_json::Value;

use crate::datapack::{normalize_id, WorldgenOverlay};

/// Built-in vanilla configured features outside the overworld biome feature bundle.
pub(super) const BUILTIN_EXTRA_CONFIGURED: &[(&str, &str)] = &[
    ("minecraft:bonus_chest", r#"{"type":"minecraft:bonus_chest"}"#),
    ("minecraft:chorus_plant", r#"{"type":"minecraft:chorus_plant"}"#),
    ("minecraft:end_island", r#"{"type":"minecraft:end_island"}"#),
    ("minecraft:end_platform", r#"{"type":"minecraft:end_platform"}"#),
    ("minecraft:end_gateway_delayed", r#"{"type":"minecraft:end_gateway","exact":false}"#),
    ("minecraft:end_gateway_return", r#"{"type":"minecraft:end_gateway","exact":true,"exit":[100,50,0]}"#),
    ("minecraft:void_start_platform", r#"{"type":"minecraft:void_start_platform"}"#),
    ("minecraft:delta", r#"{"type":"minecraft:delta_feature","contents":"minecraft:lava","rim":"minecraft:magma_block","rim_size":{"type":"minecraft:uniform","min_inclusive":0,"max_inclusive":2},"size":{"type":"minecraft:uniform","min_inclusive":3,"max_inclusive":7}}"#),
    ("minecraft:basalt_blobs", r#"{"type":"minecraft:netherrack_replace_blobs","radius":{"type":"minecraft:uniform","min_inclusive":3,"max_inclusive":7},"state":"minecraft:basalt","target":"minecraft:netherrack"}"#),
    ("minecraft:blackstone_blobs", r#"{"type":"minecraft:netherrack_replace_blobs","radius":{"type":"minecraft:uniform","min_inclusive":3,"max_inclusive":7},"state":"minecraft:blackstone","target":"minecraft:netherrack"}"#),
    ("minecraft:pile_hay", r#"{"type":"minecraft:block_pile","state_provider":{"type":"minecraft:rotated_block","state":"minecraft:hay_block"}}"#),
    ("minecraft:pile_ice", r#"{"type":"minecraft:block_pile","state_provider":{"type":"minecraft:weighted","entries":[{"data":"minecraft:blue_ice","weight":1},{"data":"minecraft:packed_ice","weight":5}]}}"#),
    ("minecraft:pile_melon", r#"{"type":"minecraft:block_pile","state_provider":"minecraft:melon"}"#),
    ("minecraft:pile_pumpkin", r#"{"type":"minecraft:block_pile","state_provider":"minecraft:pumpkin"}"#),
    ("minecraft:pile_snow", r#"{"type":"minecraft:block_pile","state_provider":"minecraft:snow_block"}"#),
];

pub(super) fn merged_block_tags(
    bundle: &Value,
    overlay: Option<&WorldgenOverlay>,
) -> Result<HashMap<String, Vec<String>>, String> {
    let mut tags: HashMap<String, Vec<String>> = bundle["blockTags"]
        .as_object()
        .ok_or("blockTags")?
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                v.as_array()
                    .unwrap()
                    .iter()
                    .map(|b| b.as_str().unwrap().to_string())
                    .collect(),
            )
        })
        .collect();
    let Some(ov) = overlay else { return Ok(tags) };
    if ov.block_tags.is_empty() {
        return Ok(tags);
    }
    fn resolve(
        key: &str,
        ov: &WorldgenOverlay,
        base: &HashMap<String, Vec<String>>,
        seen: &mut HashSet<String>,
        out: &mut BTreeSet<String>,
    ) {
        let norm = normalize_id(key.strip_prefix('#').unwrap_or(key));
        if !seen.insert(norm.clone()) {
            return;
        }
        if let Some((replace, entries)) = ov.block_tags.get(&norm) {
            if !replace {
                if let Some(orig) = base.get(&norm) {
                    for b in orig {
                        out.insert(b.clone());
                    }
                }
            }
            for e in entries {
                if e.starts_with('#') {
                    resolve(e, ov, base, seen, out);
                } else {
                    out.insert(normalize_id(e));
                }
            }
        } else if let Some(orig) = base.get(&norm) {
            for b in orig {
                out.insert(b.clone());
            }
        }
    }
    let snapshot = tags.clone();
    for key in ov.block_tags.keys() {
        let mut seen = HashSet::new();
        let mut out = BTreeSet::new();
        resolve(key, ov, &snapshot, &mut seen, &mut out);
        tags.insert(key.clone(), out.into_iter().collect());
    }
    Ok(tags)
}
