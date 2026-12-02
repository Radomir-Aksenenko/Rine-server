#!/usr/bin/env python3
"""Extract exact vanilla 26.3 biome mob spawn tables from vanilla-data into
crates/rine-data/assets/biome_spawns.json."""

import json
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIOME_DIR = ROOT / "vanilla-data" / "generated" / "data" / "minecraft" / "worldgen" / "biome"
OUT_PATH = ROOT / "crates" / "rine-data" / "assets" / "biome_spawns.json"


def parse_count(val):
    if isinstance(val, int):
        return val, val
    if isinstance(val, dict):
        return int(val["min_inclusive"]), int(val["max_inclusive"])
    raise ValueError(f"Unsupported count format: {val!r}")


def strip_ns(s: str) -> str:
    return s[10:] if s.startswith("minecraft:") else s


def main():
    out = {}
    for path in sorted(BIOME_DIR.glob("*.json")):
        data = json.loads(path.read_text(encoding="utf-8"))
        attrs = data.get("attributes", {})
        creature_prob = float(attrs.get("minecraft:gameplay/creature_world_gen_spawn_probability", 0.1))
        nms = attrs.get("minecraft:gameplay/natural_mob_spawns", {})
        arg = nms.get("argument", nms) if isinstance(nms, dict) else {}
        spawns_raw = arg.get("spawns_by_category", {})
        costs_raw = arg.get("spawn_costs", {})

        spawns = {}
        for cat, entries in sorted(spawns_raw.items()):
            lst = []
            for e in entries:
                mn, mx = parse_count(e["count"])
                lst.append({
                    "type": strip_ns(e["type"]),
                    "weight": int(e["weight"]),
                    "min": mn,
                    "max": mx,
                })
            if lst:
                spawns[cat] = lst

        costs = {}
        for etype, c in sorted(costs_raw.items()):
            costs[strip_ns(etype)] = {
                "charge": float(c["charge"]),
                "energy_budget": float(c["energy_budget"]),
            }

        entry = {"creature_prob": creature_prob}
        if spawns:
            entry["spawns"] = spawns
        if costs:
            entry["costs"] = costs
        out[path.stem] = entry

    OUT_PATH.write_text(json.dumps(out, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(f"Wrote {len(out)} biomes to {OUT_PATH}")


if __name__ == "__main__":
    main()
