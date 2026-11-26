"""List, per entity type, every NBT key vanilla 26.3 reads or writes in
`readAdditionalSaveData` / `addAdditionalSaveData`, following the class chain,
implemented interfaces and the helper methods those call.

A key Rine does not model is kept only if vanilla knows it for that type;
anything else is dropped on load, as vanilla drops it. Keys of Paper,
Bukkit and Spigot patches are left out (`Paper.*`, `Bukkit.*`, `Spigot.*`,
and lines marked `// Paper` or `// CraftBukkit`).

Writes crates/rine-data/assets/entity_keys.json: {type name: [keys]}.
Run from the repo root: python tools/entity_keys.py
"""
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MC = ROOT / "Paper-26.3/paper-server/src/minecraft/java/net/minecraft"
OUT = ROOT / "crates/rine-data/assets/entity_keys.json"

files = {}
for f in sorted(MC.rglob("*.java")):
    # prefer world/ classes when simple names collide
    if f.stem not in files or "world" in f.parts:
        files[f.stem] = f
# nested classes (Display.ItemDisplay) live in their outer class's file
for stem, f in list(files.items()):
    if "world" in f.parts and "entity" in f.parts:
        for inner in re.findall(r"\n\s+(?:public |protected |private )?(?:static )?(?:final )?(?:abstract )?class (\w+)", f.read_text(encoding="utf-8")):
            files.setdefault(inner, f)
src_cache = {}


NESTED = re.compile(r"\n[ \t]+(?:public |protected |private )?(?:static )?(?:final )?(?:abstract )?class (\w+)[^{;]*\{")


def nested_spans(text):
    """(name, start, end) of each class nested one level in `text`."""
    out, pos = [], 0
    while True:
        m = NESTED.search(text, pos)
        if not m:
            return out
        i, depth = m.end(), 1
        while depth and i < len(text):
            depth += text[i] == "{"
            depth -= text[i] == "}"
            i += 1
        out.append((m.group(1), m.start(), i))
        pos = i


def src(name):
    """Source of one class: a nested class alone, an outer class without its
    nested ones, patch-only lines removed."""
    if name not in src_cache:
        f = files.get(name)
        text = f.read_text(encoding="utf-8") if f else ""
        text = "\n".join(l for l in text.splitlines() if not re.search(r"//\s*(Paper|CraftBukkit|Spigot)\b", l))
        spans = nested_spans(text)
        if f and f.stem != name:
            text = next((text[a:b] for n, a, b in spans if n == name), "")
        else:
            for n, a, b in reversed(spans):
                text = text[:a] + text[b:]
        src_cache[name] = text
    return src_cache[name]


def parents(name):
    """Superclass and interfaces of a class."""
    s = src(name)
    m = re.search(r"\b(?:class|interface|record)\s+" + name + r"\b", s)
    if not m:
        return []
    head = s[m.end():s.find("{", m.end())]
    # drop the class's own type parameters
    if head.lstrip().startswith("<"):
        depth = 0
        for i, c in enumerate(head):
            depth += c == "<"
            depth -= c == ">"
            if depth == 0 and c == ">":
                head = head[i + 1:]
                break
    ext = re.search(r"\bextends\s+(.*?)(?=\bimplements\b|$)", head, re.S)
    imp = re.search(r"\bimplements\s+(.*)$", head, re.S)
    out = []
    for grp in (ext and ext.group(1), imp and imp.group(1)):
        if grp:
            depth, cur = 0, ""
            for c in grp:
                depth += c == "<"
                depth -= c == ">"
                if c == "," and depth == 0:
                    out.append(cur)
                    cur = ""
                elif depth == 0 and c not in "<>":
                    cur += c
            out.append(cur)
    return [p.strip().split(".")[-1] for p in out if p.strip()]


chain_cache = {}


def chain(name):
    if name in chain_cache:
        return chain_cache[name]
    chain_cache[name] = _chain(name)
    return chain_cache[name]


def _chain(name):
    seen, todo = [], [name]
    while todo:
        n = todo.pop(0)
        if n in seen or n not in files or n == "Entity":
            continue
        seen.append(n)
        todo += parents(n)
    return seen


decl_cache = {}


def declares(cls):
    if cls not in decl_cache:
        decl_cache[cls] = set(re.findall(r"\b([a-z]\w*)\s*\([^;{)]*\)\s*(?:throws[^{]*)?\{", src(cls)))
    return decl_cache[cls]


const_cache = {}


def bodies(cls, method):
    s = src(cls)
    for m in re.finditer(r"\b" + method + r"\s*\(([^;{)]*)\)\s*(?:throws[^{]*)?\{", s):
        i, depth = m.end(), 1
        while depth and i < len(s):
            depth += s[i] == "{"
            depth -= s[i] == "}"
            i += 1
        yield s[m.end():i]


def constants(classes):
    out = {}
    for c in classes:
        for k, v in re.findall(r"\bString (\w+)\s*=\s*\"([^\"]+)\"", src(c)):
            out.setdefault(k, v)
    return out


# a key may be any argument of a save/load call: EntityReference.store(owner, output, "Owner")
CALLARGS = re.compile(r"\.(?:put\w*|store\w*|read\w*|get\w*|child\w*|list\w*|discard|contains)\(([^;]*)")
KEY = re.compile(r"\"([^\"]+)\"|\b([A-Z][A-Z0-9_]+)\b")
CALL = re.compile(r"(?:\b(this|super|[A-Z]\w*)\s*\.\s*)?\b([a-z]\w*)\s*\(")


def keys_of(cls):
    classes = chain(cls)
    consts = constants(classes)
    keys, done = set(), set()
    todo = [(c, m) for c in classes for m in ("addAdditionalSaveData", "readAdditionalSaveData")]
    while todo:
        c, m = todo.pop()
        if (c, m) in done or len(done) > 20000:
            continue
        done.add((c, m))
        for body in bodies(c, m):
            for lit, const in (k for args in CALLARGS.findall(body) for k in KEY.findall(args)):
                if c not in const_cache:
                    const_cache[c] = constants([c])
                k = lit or consts.get(const) or const_cache[c].get(const)
                if k and re.fullmatch(r"[A-Za-z_][\w.]*", k) and not k.startswith(("Paper.", "Bukkit.", "Spigot.")):
                    keys.add(k)
            for owner, name in CALL.findall(body):
                if name in ("addAdditionalSaveData", "readAdditionalSaveData") or name in ("put", "get", "store", "read"):
                    continue
                targets = [owner] if owner and owner not in ("this", "super") and owner in files else classes
                for t in targets:
                    if name in declares(t):
                        todo.append((t, name))
            # helpers held in fields: this.spawner.save(output)
            for field, name in FIELDCALL.findall(body):
                ty = field_type(classes, field)
                for t in chain(ty) if ty else []:
                    if name in declares(t):
                        todo.append((t, name))
    return keys


FIELDCALL = re.compile(r"\b(?:this\.)?([a-z]\w*)\.([a-z]\w*)\s*\(")


FIELD = re.compile(r"\n[ \t]+(?:(?:private|protected|public|final|static|volatile|transient) )+([A-Z]\w*)(?:<[^;=()]*>)?\s+(\w+)\s*[=;]")
field_cache = {}


def fields(c):
    """Field name -> declared type, for types with a source file."""
    if c not in field_cache:
        field_cache[c] = {n: t for t, n in FIELD.findall(src(c)) if t in files}
    return field_cache[c]


def field_type(classes, field):
    for c in classes:
        t = fields(c).get(field)
        if t:
            return t
    return None


def top_keys(snbt):
    """Top-level keys of an SNBT compound."""
    keys, depth, i, n = [], 0, 0, len(snbt)
    expect_key = False
    while i < n:
        c = snbt[i]
        if c in "\"'":
            j = i + 1
            while snbt[j] != c:
                j += 2 if snbt[j] == "\\" else 1
            if depth == 1 and expect_key:
                keys.append(snbt[i + 1:j])
                expect_key = False
            i = j + 1
            continue
        if c in "{[":
            depth += 1
            expect_key = depth == 1
        elif c in "}]":
            depth -= 1
        elif c == "," and depth == 1:
            expect_key = True
        elif depth == 1 and expect_key and not c.isspace():
            m = re.match(r"[\w.+-]+", snbt[i:])
            keys.append(m.group(0))
            expect_key = False
            i += len(m.group(0))
            continue
        i += 1
    return keys


types_src = (MC / "world/entity/EntityTypes.java").read_text(encoding="utf-8")
ids_src = (MC / "world/entity/EntityTypeIds.java").read_text(encoding="utf-8")
names = dict(re.findall(r'ResourceKey<EntityType<\?>> (\w+) = create\("([a-z0-9_]+)"\)', ids_src))
FACTORY = {"boatFactory": "Boat", "chestBoatFactory": "ChestBoat", "raftFactory": "Raft", "chestRaftFactory": "ChestRaft"}
out = {}
for m in re.finditer(r"public static final EntityType<([\w.]+)(?:<[^>]*>)?> (\w+) = register\(\s*EntityTypeIds\.(\w+),(?=(.{0,200}))", types_src, re.S):
    cls, ident, rest = m.group(1).split(".")[-1], m.group(3), m.group(4)
    f = re.search(r"\b(boatFactory|chestBoatFactory|raftFactory|chestRaftFactory)\(", rest)
    if f:
        cls = FACTORY[f.group(1)]
    if cls not in files:
        sys.exit(f"no source for {cls} ({ident})")
    out[names[ident]] = keys_of(cls)
# plus every key vanilla actually saved for the type (entity_defaults.py):
# some come through helpers the scan above does not follow
BASE = {"Pos", "Motion", "Rotation", "fall_distance", "Fire", "Air", "OnGround", "Invulnerable", "invulnerable_time",
        "PortalCooldown", "UUID", "CustomName", "CustomNameVisible", "Silent", "NoGravity", "Glowing", "TicksFrozen",
        "HasVisualFire", "Tags", "data", "Passengers", "id"}
for line in (ROOT / "crates/rine-data/assets/entity_defaults.snbt").read_text(encoding="utf-8").splitlines():
    if line and not line.startswith("#"):
        name, snbt = line.split("\t", 1)
        out[name] |= set(top_keys(snbt)) - BASE
out = {k: sorted(v) for k, v in out.items()}
OUT.write_text(json.dumps(out, indent=0, sort_keys=True) + "\n", encoding="utf-8", newline="\n")
print(f"{len(out)} types -> {OUT.relative_to(ROOT)}")
