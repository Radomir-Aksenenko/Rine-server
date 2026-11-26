"""Build crates/rine-data/assets/entity_types.json from the 26.3 sources.

Reads every `register(EntityTypeIds.X, EntityType.Builder...)` in
EntityTypes.java and applies the builder defaults from EntityType.Builder:
trackingRange 5, updateInterval 3, summon/save/trackDeltas/peaceful true,
fireImmune false. Protocol ids come from vanilla-data/dump/entities.json (registry order),
which also gives the eye height the dumper measured.

Run from the repo root: python tools/entity_types.py
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "Paper-26.3/paper-server/src/minecraft/java/net/minecraft/world/entity"
OUT = ROOT / "crates/rine-data/assets/entity_types.json"

ids_src = (SRC / "EntityTypeIds.java").read_text(encoding="utf-8")
names = dict(re.findall(r'ResourceKey<EntityType<\?>> (\w+) = create\("([a-z0-9_]+)"\)', ids_src))

types_src = (SRC / "EntityTypes.java").read_text(encoding="utf-8")
types = {}
for m in re.finditer(r"public static final EntityType<([\w.<>?, ]+)> (\w+) = register\(", types_src):
    # body up to the matching close paren of register(
    i, depth = m.end(), 1
    while depth:
        c = types_src[i]
        depth += c == "("
        depth -= c == ")"
        i += 1
    body = types_src[m.end():i]
    idm = re.match(r"\s*EntityTypeIds\.(\w+)", body)
    if not idm:
        sys.exit(f"no id in {m.group(2)}")
    name = names[idm.group(1)]
    cat = re.search(r"MobCategory\.(\w+)", body)

    def num(method, default):
        r = re.search(r"\." + method + r"\(([-0-9.]+)F?\)", body)
        return float(r.group(1)) if r else default

    size = re.search(r"\.sized\(([-0-9.]+)F, ([-0-9.]+)F\)", body)
    update = 2**31 - 1 if ".noUpdateInterval()" in body else int(num("updateInterval", 3))
    types[name] = {
        "category": cat.group(1).lower() if cat else "misc",
        "width": float(size.group(1)) if size else 0.6,
        "height": float(size.group(2)) if size else 1.8,
        "trackRange": int(num("clientTrackingRange", 5)),
        "updateInterval": update,
        "trackDeltas": ".dontTrackDeltas()" not in body,
        "fireImmune": ".fireImmune()" in body,
        "summon": ".noSummon()" not in body,
        "save": ".noSave()" not in body,
        "peaceful": ".notInPeaceful()" not in body,
    }

dump = json.loads((ROOT / "vanilla-data/dump/entities.json").read_text(encoding="utf-8"))
out = []
for d in sorted(dump, key=lambda d: d["id"]):
    name = d["name"].removeprefix("minecraft:")
    t = types.get(name)
    if t is None:
        sys.exit(f"{name} is in the registry but not in EntityTypes.java")
    if abs(t["width"] - d["width"]) > 1e-6 or abs(t["height"] - d["height"]) > 1e-6:
        sys.exit(f"{name}: size {t['width']}x{t['height']} vs dump {d['width']}x{d['height']}")
    out.append({"id": d["id"], "name": name, "eyeHeight": d["eyeHeight"], **t})
missing = set(types) - {e["name"] for e in out}
if missing:
    sys.exit(f"not in registry: {sorted(missing)}")
OUT.write_text(json.dumps(out, indent=1) + "\n", encoding="utf-8", newline="\n")
print(f"{len(out)} entity types -> {OUT.relative_to(ROOT)}")
