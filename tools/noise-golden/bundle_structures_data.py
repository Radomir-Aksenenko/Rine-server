"""Bundle vanilla 26.3 structure metadata, tags, and structure loot tables."""
import glob
import json
import os
import zlib

BASE = "vanilla-data/generated/data/minecraft"


def load_tags(subdir):
    root = f"{BASE}/tags/{subdir}"
    raw = {}
    for p in sorted(glob.glob(f"{root}/**/*.json", recursive=True)):
        rel = os.path.relpath(p, root).replace("\\", "/")[:-5]
        raw[f"minecraft:{rel}"] = json.load(open(p, encoding="utf-8")).get("values", [])

    resolved = {}

    def resolve(tag_id, visiting=None):
        if tag_id in resolved:
            return resolved[tag_id]
        if visiting is None:
            visiting = set()
        if tag_id in visiting:
            return []
        visiting.add(tag_id)
        out = []
        seen = set()
        for entry in raw.get(tag_id, []):
            val = entry["id"] if isinstance(entry, dict) else entry
            if val.startswith("#"):
                for sub in resolve(val[1:], visiting):
                    if sub not in seen:
                        seen.add(sub)
                        out.append(sub)
            else:
                if val not in seen:
                    seen.add(val)
                    out.append(val)
        resolved[tag_id] = out
        return out

    for k in sorted(raw):
        resolve(k)
    return resolved


def main():
    structures = {}
    for p in sorted(glob.glob(f"{BASE}/worldgen/structure/*.json")):
        name = "minecraft:" + os.path.basename(p)[:-5]
        structures[name] = json.load(open(p, encoding="utf-8"))

    structure_sets = {}
    for p in sorted(glob.glob(f"{BASE}/worldgen/structure_set/*.json")):
        name = "minecraft:" + os.path.basename(p)[:-5]
        structure_sets[name] = json.load(open(p, encoding="utf-8"))

    template_pools = {}
    pool_root = f"{BASE}/worldgen/template_pool"
    for p in sorted(glob.glob(f"{pool_root}/**/*.json", recursive=True)):
        rel = os.path.relpath(p, pool_root).replace("\\", "/")[:-5]
        template_pools[f"minecraft:{rel}"] = json.load(open(p, encoding="utf-8"))

    processor_lists = {}
    for p in sorted(glob.glob(f"{BASE}/worldgen/processor_list/*.json")):
        name = "minecraft:" + os.path.basename(p)[:-5]
        processor_lists[name] = json.load(open(p, encoding="utf-8"))

    biome_tags = load_tags("worldgen/biome")
    structure_tags = load_tags("worldgen/structure")
    block_tags = load_tags("block")

    bundle = {
        "structures": structures,
        "structure_sets": structure_sets,
        "template_pools": template_pools,
        "processor_lists": processor_lists,
        "biome_tags": biome_tags,
        "structure_tags": structure_tags,
        "block_tags": block_tags,
    }
    raw = json.dumps(bundle, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    comp = zlib.compress(raw, 9)
    out = "crates/rine-worldgen/assets/worldgen/structures_data.json.z"
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "wb") as f:
        f.write(comp)
    print(f"Wrote {out}: {len(structures)} structures, {len(structure_sets)} sets, "
          f"{len(template_pools)} pools, {len(processor_lists)} processors, "
          f"raw={len(raw)} bytes, compressed={len(comp)} bytes")

    # Bundle all non-block structure/chest/archaeology/dispenser/barrel/pot/spawner loot tables
    loot = {}
    lt_root = f"{BASE}/loot_table"
    for cat in ("chests", "archaeology", "barrels", "dispensers", "pots", "spawners", "gameplay", "equipment"):
        for p in sorted(glob.glob(f"{lt_root}/{cat}/**/*.json", recursive=True)):
            rel = os.path.relpath(p, lt_root).replace("\\", "/")[:-5]
            loot[f"minecraft:{rel}"] = json.load(open(p, encoding="utf-8"))
    raw_lt = json.dumps(loot, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    comp_lt = zlib.compress(raw_lt, 9)
    out_lt = "crates/rine-data/assets/structure_loot.json.z"
    os.makedirs(os.path.dirname(out_lt), exist_ok=True)
    with open(out_lt, "wb") as f:
        f.write(comp_lt)
    print(f"Wrote {out_lt}: {len(loot)} loot tables, raw={len(raw_lt)} bytes, compressed={len(comp_lt)} bytes")


if __name__ == "__main__":
    main()
