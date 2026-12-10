//! Scoreboard join sync and data/scoreboard.dat (gzip NBT) persistence.

use super::*;

// ---------------------------------------------------------------------------
// Join and save/load
// ---------------------------------------------------------------------------

/// `PlayerList.placeNewPlayer` board part: every team, then the objectives
/// on display slots, sent to one player.
pub fn on_join(g: &mut Game, slot: usize) {
    let pkts = {
        let sb = &g.cs.scoreboard;
        let mut v: Vec<Bytes> = sb.teams().map(|t| team_pkt(t, TEAM_ADD, &t.members)).collect();
        let mut seen: Vec<u32> = Vec::new();
        for d in sb.displays.iter().flatten() {
            if !seen.contains(d) {
                seen.push(*d);
                v.extend(start_packets(sb, *d));
            }
        }
        v
    };
    for p in pkts {
        to_slot(g, slot, p);
    }
}

/// Serialize `data/scoreboard.dat` payload in memory (vanilla `ScoreboardSaveData`).
fn snapshot_nbt(sb: &State) -> Vec<u8> {
    let objectives: Vec<Tag> = sb.objectives().map(|(_, o)| objective_tag(o)).collect();
    let mut scores: Vec<Tag> = Vec::new();
    for ((hid, oid), s) in &sb.scores {
        let (Some(o), Some(h)) = (sb.obj(*oid), sb.holder_names.get(*hid as usize)) else { continue };
        let mut t = Tag::compound()
            .with("Name", Tag::String(h.clone()))
            .with("Objective", Tag::String(o.name.clone()))
            .with("Score", Tag::Int(s.value))
            .with("Locked", Tag::Byte(s.locked as i8));
        if let Some(d) = &s.display {
            t = t.with("display", d.to_nbt());
        }
        if let Some(f) = &s.format {
            t = t.with("format", fmt_tag(f));
        }
        scores.push(t);
    }
    let mut slots: Vec<(String, Tag)> = Vec::new();
    for (i, d) in sb.displays.iter().enumerate() {
        if let Some(oid) = d {
            if let Some(o) = sb.obj(*oid) {
                slots.push((SLOT_NAMES[i].to_string(), Tag::String(o.name.clone())));
            }
        }
    }
    let teams: Vec<Tag> = sb.teams().map(team_tag).collect();
    let data = Tag::compound()
        .with("Objectives", Tag::List(objectives))
        .with("PlayerScores", Tag::List(scores))
        .with("DisplaySlots", Tag::Compound(slots))
        .with("Teams", Tag::List(teams));
    nbt_root(&[("data", data), ("DataVersion", Tag::Int(DATA_VERSION))])
}

/// Write `data/scoreboard.dat` synchronously (shutdown / `save-all flush`).
pub fn save(g: &Game, world_dir: &str) {
    let raw = snapshot_nbt(&g.cs.scoreboard);
    write_gzip(&Path::new(world_dir).join("data").join("scoreboard.dat"), &raw);
}

/// Snapshot `data/scoreboard.dat` in memory and write asynchronously via `spawn` (`IO_SAVE_POOL`).
pub fn save_async(g: &Game, world_dir: &str, spawn: impl FnOnce(Box<dyn FnOnce() + Send + 'static>)) {
    save_state_async(&g.cs.scoreboard, world_dir, spawn);
}

fn save_state_async(sb: &State, world_dir: &str, spawn: impl FnOnce(Box<dyn FnOnce() + Send + 'static>)) {
    let raw = snapshot_nbt(sb);
    let path = Path::new(world_dir).join("data").join("scoreboard.dat");
    spawn(Box::new(move || write_gzip(&path, &raw)));
}

/// Read `data/scoreboard.dat` if present, replacing the board.
pub fn load(g: &mut Game, world_dir: &str) {
    let path = Path::new(world_dir).join("data").join("scoreboard.dat");
    let Some(root) = read_root_file(&path) else { return };
    let Some((_, data)) = root.iter().find(|(k, _)| k == "data") else { return };
    g.cs.scoreboard = State::default();
    let sb = &mut g.cs.scoreboard;
    for o in list_of(data, "Objectives") {
        let name = str_of(o, "Name").unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let crit = criteria_of(&str_of(o, "CriteriaName").unwrap_or_else(|| "dummy".into()));
        let render = if str_of(o, "RenderType").as_deref() == Some("hearts") { 1 } else { 0 };
        let display = o.get("DisplayName").map(select::text_from_tag).unwrap_or_else(|| Text::plain(name.clone()));
        sb.insert_objective(Objective {
            name,
            criteria: crit,
            display,
            render,
            auto_update: byte_of(o, "display_auto_update") != 0,
            format: o.get("format").and_then(fmt_from_tag),
        });
    }
    for s in list_of(data, "PlayerScores") {
        let (Some(h), Some(on)) = (str_of(s, "Name"), str_of(s, "Objective")) else { continue };
        let Some(oid) = sb.obj_id(&on) else { continue };
        let hid = sb.holder_id(&h);
        let score = Score {
            value: match s.get("Score") {
                Some(Tag::Int(v)) => *v,
                _ => 0,
            },
            locked: byte_of(s, "Locked") != 0,
            display: s.get("display").map(select::text_from_tag),
            format: s.get("format").and_then(fmt_from_tag),
        };
        if sb.scores.insert((hid, oid), score).is_none() {
            sb.holder_objs.entry(hid).or_default().push(oid);
            if let Some(oh) = sb.obj_holders.get_mut(oid as usize) {
                oh.push(hid);
            }
        }
    }
    if let Some(Tag::Compound(slots)) = data.get("DisplaySlots") {
        for (k, v) in slots {
            let (Some(i), Tag::String(on)) = (SLOT_NAMES.iter().position(|n| n == k), v) else { continue };
            if let Some(oid) = sb.obj_id(on) {
                sb.displays[i] = Some(oid);
            }
        }
    }
    for t in list_of(data, "Teams") {
        let Some(name) = str_of(t, "Name") else { continue };
        let mut team = Team::new(&name);
        if let Some(d) = t.get("DisplayName") {
            team.display = select::text_from_tag(d);
        }
        team.color = str_of(t, "TeamColor").and_then(|c| COLOR_NAMES.iter().position(|n| *n == c).map(|i| i as u8));
        team.friendly_fire = byte_default(t, "AllowFriendlyFire", 1) != 0;
        team.see_invisibles = byte_default(t, "SeeFriendlyInvisibles", 1) != 0;
        team.prefix = t.get("MemberNamePrefix").map(select::text_from_tag).unwrap_or_default();
        team.suffix = t.get("MemberNameSuffix").map(select::text_from_tag).unwrap_or_default();
        team.name_tag = str_of(t, "NameTagVisibility").and_then(|v| VIS_NAMES.iter().position(|n| *n == v)).unwrap_or(0) as u8;
        team.death_msg = str_of(t, "DeathMessageVisibility").and_then(|v| VIS_NAMES.iter().position(|n| *n == v)).unwrap_or(0) as u8;
        team.collision = str_of(t, "CollisionRule").and_then(|v| COLL_NAMES.iter().position(|n| *n == v)).unwrap_or(0) as u8;
        for p in list_of_strings(t, "Players") {
            team.members.push(p);
        }
        sb.insert_team(team);
    }
    sync_push_team_cache(sb);
}

fn objective_tag(o: &Objective) -> Tag {
    let mut t = Tag::compound()
        .with("Name", Tag::String(o.name.clone()))
        .with("CriteriaName", Tag::String(o.criteria.name.clone()))
        .with("DisplayName", o.display.to_nbt())
        .with("RenderType", Tag::String(RENDER_NAMES[o.render as usize & 1].to_string()))
        .with("display_auto_update", Tag::Byte(o.auto_update as i8));
    if let Some(f) = &o.format {
        t = t.with("format", fmt_tag(f));
    }
    t
}

fn team_tag(t: &Team) -> Tag {
    let mut c = Tag::compound()
        .with("Name", Tag::String(t.name.clone()))
        .with("DisplayName", t.display.to_nbt())
        .with("AllowFriendlyFire", Tag::Byte(t.friendly_fire as i8))
        .with("SeeFriendlyInvisibles", Tag::Byte(t.see_invisibles as i8))
        .with("MemberNamePrefix", t.prefix.to_nbt())
        .with("MemberNameSuffix", t.suffix.to_nbt())
        .with("NameTagVisibility", Tag::String(VIS_NAMES[t.name_tag as usize & 3].to_string()))
        .with("DeathMessageVisibility", Tag::String(VIS_NAMES[t.death_msg as usize & 3].to_string()))
        .with("CollisionRule", Tag::String(COLL_NAMES[t.collision as usize & 3].to_string()))
        .with("Players", Tag::List(t.members.iter().map(|m| Tag::String(m.clone())).collect()));
    if let Some(col) = t.color {
        c = c.with("TeamColor", Tag::String(COLOR_NAMES[col as usize & 15].to_string()));
    }
    c
}

/// `NumberFormatTypes` map codec: `type` plus the type's fields.
fn fmt_tag(f: &NumFmt) -> Tag {
    match f {
        NumFmt::Blank => Tag::compound().with("type", Tag::String("minecraft:blank".into())),
        NumFmt::Fixed(t) => Tag::compound().with("type", Tag::String("minecraft:fixed".into())).with("value", t.to_nbt()),
        NumFmt::Styled(Tag::Compound(fields)) => {
            let mut c = vec![("type".to_string(), Tag::String("minecraft:styled".into()))];
            c.extend(fields.iter().cloned());
            Tag::Compound(c)
        }
        NumFmt::Styled(_) => Tag::compound().with("type", Tag::String("minecraft:styled".into())),
    }
}

fn fmt_from_tag(t: &Tag) -> Option<NumFmt> {
    match str_of(t, "type")?.as_str() {
        "minecraft:blank" => Some(NumFmt::Blank),
        "minecraft:fixed" => Some(NumFmt::Fixed(t.get("value").map(select::text_from_tag).unwrap_or_default())),
        "minecraft:styled" => {
            let fields: Vec<(String, Tag)> = match t {
                Tag::Compound(f) => f.iter().filter(|(k, _)| k != "type").cloned().collect(),
                _ => Vec::new(),
            };
            Some(NumFmt::Styled(Tag::Compound(fields)))
        }
        _ => None,
    }
}

fn list_of<'a>(t: &'a Tag, key: &str) -> Vec<&'a Tag> {
    match t.get(key) {
        Some(Tag::List(v)) => v.iter().collect(),
        _ => Vec::new(),
    }
}

fn list_of_strings(t: &Tag, key: &str) -> Vec<String> {
    match t.get(key) {
        Some(Tag::List(v)) => v.iter().filter_map(|x| if let Tag::String(s) = x { Some(s.clone()) } else { None }).collect(),
        _ => Vec::new(),
    }
}

fn str_of(t: &Tag, key: &str) -> Option<String> {
    match t.get(key) {
        Some(Tag::String(s)) => Some(s.clone()),
        _ => None,
    }
}

fn byte_of(t: &Tag, key: &str) -> i8 {
    match t.get(key) {
        Some(Tag::Byte(b)) => *b,
        _ => 0,
    }
}

fn byte_default(t: &Tag, key: &str, d: i8) -> i8 {
    match t.get(key) {
        Some(Tag::Byte(b)) => *b,
        _ => d,
    }
}

/// Unnamed root compound (`TAG_Compound`, empty name) with the given fields,
/// as in vanilla `data/*.dat` files.
pub(crate) fn nbt_root(children: &[(&str, Tag)]) -> Vec<u8> {
    let mut raw = vec![10u8, 0, 0];
    for (k, v) in children {
        v.write_named(&mut raw, k);
    }
    raw.push(0);
    raw
}

/// Fields of the root compound of a (gzip or plain) NBT file.
pub(crate) fn read_root_file(path: &Path) -> Option<Vec<(String, Tag)>> {
    let bytes = std::fs::read(path).ok()?;
    let raw = if bytes.starts_with(&[0x1f, 0x8b]) {
        gunzip(&bytes).ok()?
    } else {
        bytes
    };
    let mut r = Reader::new(&raw);
    match rine_protocol::nbt::read::read_named(&mut r).ok()??.1 {
        Tag::Compound(fields) => Some(fields),
        _ => None,
    }
}

pub(crate) fn write_gzip(path: &Path, raw: &[u8]) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = path.with_extension("dat.tmp");
    if std::fs::write(&tmp, gzip_stored(raw)).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

fn crc32(d: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in d {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

/// gzip container with stored (uncompressed) deflate blocks.
pub(crate) fn gzip_stored(raw: &[u8]) -> Vec<u8> {
    let mut o = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
    let empty: &[u8] = &[];
    let chunks: Vec<&[u8]> = if raw.is_empty() { vec![empty] } else { raw.chunks(65535).collect() };
    let n = chunks.len();
    for (i, c) in chunks.iter().enumerate() {
        o.push(if i + 1 == n { 1 } else { 0 });
        let l = c.len() as u16;
        o.extend_from_slice(&l.to_le_bytes());
        o.extend_from_slice(&(!l).to_le_bytes());
        o.extend_from_slice(c);
    }
    o.extend_from_slice(&crc32(raw).to_le_bytes());
    o.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    o
}

/// gzip member decoder (RFC 1952 header, RFC 1951 inflate).
pub(crate) fn gunzip(d: &[u8]) -> Result<Vec<u8>, &'static str> {
    if d.len() < 18 || d[0] != 0x1f || d[1] != 0x8b || d[2] != 8 {
        return Err("not gzip");
    }
    let flg = d[3];
    let mut p = 10usize;
    if flg & 4 != 0 {
        let xlen = *d.get(p).ok_or("eof")? as usize | (*d.get(p + 1).ok_or("eof")? as usize) << 8;
        p += 2 + xlen;
    }
    if flg & 8 != 0 {
        while *d.get(p).ok_or("eof")? != 0 {
            p += 1;
        }
        p += 1;
    }
    if flg & 16 != 0 {
        while *d.get(p).ok_or("eof")? != 0 {
            p += 1;
        }
        p += 1;
    }
    if flg & 2 != 0 {
        p += 2;
    }
    inflate(d.get(p..).ok_or("eof")?)
}

struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u32,
    cnt: u32,
}

impl Bits<'_> {
    fn bit(&mut self) -> Result<u32, &'static str> {
        if self.cnt == 0 {
            self.buf = *self.d.get(self.pos).ok_or("eof")? as u32;
            self.pos += 1;
            self.cnt = 8;
        }
        let v = self.buf & 1;
        self.buf >>= 1;
        self.cnt -= 1;
        Ok(v)
    }
    fn bits(&mut self, n: u32) -> Result<u32, &'static str> {
        let mut v = 0;
        for i in 0..n {
            v |= self.bit()? << i;
        }
        Ok(v)
    }
}

struct Huff {
    count: [u16; 16],
    sym: Vec<u16>,
}

fn build_huff(lengths: &[u8]) -> Huff {
    let mut count = [0u16; 16];
    for &l in lengths {
        count[l as usize & 15] += 1;
    }
    count[0] = 0;
    let mut offs = [0usize; 16];
    for len in 1..15 {
        offs[len + 1] = offs[len] + count[len] as usize;
    }
    let mut sym = vec![0u16; lengths.len()];
    for (s, &l) in lengths.iter().enumerate() {
        if l != 0 {
            let o = offs[l as usize & 15];
            if let Some(slot) = sym.get_mut(o) {
                *slot = s as u16;
            }
            offs[l as usize & 15] += 1;
        }
    }
    Huff { count, sym }
}

fn decode(b: &mut Bits, h: &Huff) -> Result<u16, &'static str> {
    let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
    for len in 1..16 {
        code |= b.bit()? as i32;
        let count = h.count[len] as i32;
        if code - count < first {
            return h.sym.get((index + (code - first)) as usize).copied().ok_or("bad code");
        }
        index += count;
        first += count;
        first <<= 1;
        code <<= 1;
    }
    Err("bad code")
}

const LBASE: [usize; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [usize; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DEXT: [u32; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];

fn codes(b: &mut Bits, out: &mut Vec<u8>, lit: &Huff, dist: &Huff) -> Result<(), &'static str> {
    loop {
        let sym = decode(b, lit)? as usize;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let s = sym - 257;
            let len = LBASE.get(s).ok_or("bad len")? + b.bits(*LEXT.get(s).ok_or("bad len")?)? as usize;
            let ds = decode(b, dist)? as usize;
            let d = DBASE.get(ds).ok_or("bad dist")? + b.bits(*DEXT.get(ds).ok_or("bad dist")?)? as usize;
            let start = out.len().checked_sub(d).ok_or("dist too far")?;
            for i in 0..len {
                let c = out[start + i];
                out.push(c);
            }
        }
    }
}

fn inflate(d: &[u8]) -> Result<Vec<u8>, &'static str> {
    let mut b = Bits { d, pos: 0, buf: 0, cnt: 0 };
    let mut out = Vec::new();
    loop {
        let last = b.bits(1)?;
        let ty = b.bits(2)?;
        match ty {
            0 => {
                b.buf = 0;
                b.cnt = 0;
                let p = b.pos;
                let len = *d.get(p).ok_or("eof")? as usize | (*d.get(p + 1).ok_or("eof")? as usize) << 8;
                let body = d.get(p + 4..p + 4 + len).ok_or("eof")?;
                out.extend_from_slice(body);
                b.pos = p + 4 + len;
            }
            1 => {
                let mut l = [0u8; 288];
                for (i, v) in l.iter_mut().enumerate() {
                    *v = match i {
                        0..=143 => 8,
                        144..=255 => 9,
                        256..=279 => 7,
                        _ => 8,
                    };
                }
                let lit = build_huff(&l);
                let dist = build_huff(&[5u8; 30]);
                codes(&mut b, &mut out, &lit, &dist)?;
            }
            2 => {
                let nlen = b.bits(5)? as usize + 257;
                let ndist = b.bits(5)? as usize + 1;
                let ncode = b.bits(4)? as usize + 4;
                const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
                let mut cl = [0u8; 19];
                for &o in ORDER.iter().take(ncode) {
                    cl[o] = b.bits(3)? as u8;
                }
                let clh = build_huff(&cl);
                let total = nlen + ndist;
                let mut lens = vec![0u8; total];
                let mut i = 0usize;
                while i < total {
                    let sym = decode(&mut b, &clh)?;
                    let (val, rep) = match sym {
                        0..=15 => (sym as u8, 1usize),
                        16 => {
                            if i == 0 {
                                return Err("repeat without previous");
                            }
                            (lens[i - 1], 3 + b.bits(2)? as usize)
                        }
                        17 => (0, 3 + b.bits(3)? as usize),
                        _ => (0, 11 + b.bits(7)? as usize),
                    };
                    if i + rep > total {
                        return Err("too many lengths");
                    }
                    for _ in 0..rep {
                        lens[i] = val;
                        i += 1;
                    }
                }
                let lit = build_huff(&lens[..nlen]);
                let dist = build_huff(&lens[nlen..]);
                codes(&mut b, &mut out, &lit, &dist)?;
            }
            _ => return Err("bad block type"),
        }
        if last == 1 {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod async_save_tests {
    use super::*;

    #[test]
    fn save_async_dispatches_to_spawn_callback_off_tick() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-sb-async-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let wdir = dir.to_string_lossy().to_string();

        let mut sb = State::default();
        sb.insert_objective(Objective {
            name: "test_obj".into(),
            criteria: criteria_of("dummy"),
            display: Text::plain("Test"),
            render: 0,
            auto_update: false,
            format: None,
        });

        let mut queued: Vec<Box<dyn FnOnce() + Send + 'static>> = Vec::new();
        save_state_async(&sb, &wdir, |job| queued.push(job));
        assert_eq!(queued.len(), 1, "save_async must enqueue 1 background job");
        let path = Path::new(&wdir).join("data").join("scoreboard.dat");
        assert!(!path.exists(), "save_async must not write synchronously on tick");

        queued.pop().unwrap()();
        assert!(path.exists(), "running the queued job must persist scoreboard.dat");

        let root = read_root_file(&path).expect("saved scoreboard.dat readable");
        let (_, data) = root.iter().find(|(k, _)| k == "data").expect("data compound");
        let objs = list_of(data, "Objectives");
        assert!(objs.iter().any(|o| str_of(o, "Name").as_deref() == Some("test_obj")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}


