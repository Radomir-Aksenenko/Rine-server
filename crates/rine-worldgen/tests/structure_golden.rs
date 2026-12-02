//! Vanilla 26.3 golden parity test for structure placements (all Overworld
//! RandomSpread sets in `-64..=64` + all 128 Stronghold ConcentricRings positions)
//! across two independent world seeds (`1592598566` and `12345`).

use std::collections::BTreeMap;
use std::path::PathBuf;

use rine_worldgen::overworld::Overworld;
use rine_worldgen::structure::placement::{all_structure_sets, PlacementKind, PlacementState};

const RANGE: i32 = 64;

#[test]
fn overworld_structure_placements_match_vanilla_26_3_golden() {
    let golden_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tools/noise-golden/structure_golden.json");
    let raw = std::fs::read_to_string(&golden_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", golden_path.display()));
    let golden: BTreeMap<String, BTreeMap<String, Vec<[i32; 2]>>> =
        serde_json::from_str(&raw).expect("valid structure_golden.json");

    let sets = all_structure_sets();
    let mut total_sets_checked = 0usize;
    let mut total_chunks_checked = 0usize;
    let mut mismatches: Vec<String> = Vec::new();

    for (seed_str, expected_sets) in &golden {
        let seed: i64 = seed_str.parse().expect("seed i64");
        let ow = Overworld::new(seed);
        let state = PlacementState::for_overworld(&ow);

        // Verify the exact active Overworld structure set list matches vanilla 26.3.
        let mut active_ids: Vec<String> = state
            .active_sets()
            .iter()
            .map(|&idx| sets[idx].id.clone())
            .collect();
        active_ids.sort();
        let expected_ids: Vec<String> = expected_sets.keys().cloned().collect();
        assert_eq!(active_ids, expected_ids, "active Overworld sets differ for seed {seed}");

        for (set_id, expected_positions) in expected_sets {
            let set_idx = sets
                .iter()
                .position(|s| &s.id == set_id)
                .unwrap_or_else(|| panic!("missing structure set {set_id} in bundle"));

            let actual: Vec<[i32; 2]> = match &sets[set_idx].placement.kind {
                PlacementKind::ConcentricRings { .. } => {
                    let rings = state
                        .ring_positions(set_idx)
                        .unwrap_or_else(|| panic!("missing ring positions for {set_id}"));
                    rings.iter().map(|&(x, z)| [x, z]).collect()
                }
                PlacementKind::RandomSpread { .. } => {
                    let mut out = Vec::new();
                    for cx in -RANGE..=RANGE {
                        for cz in -RANGE..=RANGE {
                            if state.is_structure_chunk(set_idx, cx, cz) {
                                out.push([cx, cz]);
                            }
                        }
                    }
                    out
                }
            };

            total_sets_checked += 1;
            total_chunks_checked += expected_positions.len();

            if &actual != expected_positions {
                let mut diffs = Vec::new();
                let max_len = actual.len().max(expected_positions.len());
                for i in 0..max_len {
                    let a = actual.get(i);
                    let e = expected_positions.get(i);
                    if a != e {
                        diffs.push(format!("idx {i}: actual={a:?} expected={e:?}"));
                        if diffs.len() >= 10 {
                            break;
                        }
                    }
                }
                let total_diffs = (0..max_len).filter(|&i| actual.get(i) != expected_positions.get(i)).count();
                mismatches.push(format!(
                    "seed={seed} set={set_id}: total_diffs={total_diffs} actual_len={} expected_len={} [{}]",
                    actual.len(),
                    expected_positions.len(),
                    diffs.join(", ")
                ));
            }
        }
    }

    eprintln!(
        "structure_golden: checked {total_sets_checked} sets ({total_chunks_checked} structure chunks), mismatches={}",
        mismatches.len()
    );
    assert!(
        mismatches.is_empty(),
        "Vanilla 26.3 structure placement parity mismatches:\n{}",
        mismatches.join("\n")
    );
}
