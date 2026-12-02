//! Bundled vanilla 26.3 structure templates (`RSTR v1`), structure metadata
//! (`structures_data.json.z`), and `.nbt` StructureTemplate disk codec.

use std::io::Read;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use ahash::AHashMap;
use rine_protocol::nbt::{self, Accounter, Tag};
use serde_json::Value;

use super::geom::{Dir, FrontAndTop, Pos};

const TEMPLATES_Z: &[u8] = include_bytes!("../../assets/worldgen/structure_templates.bin.z");
const DATA_Z: &[u8] = include_bytes!("../../assets/worldgen/structures_data.json.z");

/// Vanilla 26.3 data version written into Structure Block `.nbt` files (`SharedConstants.WORLD_VERSION`).
pub const DATA_VERSION_26_3: i32 = 4781;

#[derive(Clone, Debug)]
pub struct TemplateBlock {
    pub pos: Pos,
    /// Global `rine_data::Blocks` state id.
    pub state: u16,
    pub nbt: Option<Arc<Tag>>,
}

#[derive(Clone, Debug)]
pub struct TemplateEntity {
    pub pos: (f64, f64, f64),
    pub block_pos: Pos,
    pub nbt: Arc<Tag>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JointType {
    Rollable,
    Aligned,
}

#[derive(Clone, Debug)]
pub struct JigsawBlockInfo {
    pub pos: Pos,
    pub state: u16,
    pub joint: JointType,
    pub name: String,
    pub pool: String,
    pub target: String,
    pub placement_priority: i32,
    pub selection_priority: i32,
}

impl JigsawBlockInfo {
    pub fn parse(pos: Pos, state: u16, nbt: &Tag) -> Self {
        let front = FrontAndTop::of_jigsaw_state(state).map_or(Dir::North, |ft| ft.front);
        let default_joint = if front.is_horizontal() { JointType::Aligned } else { JointType::Rollable };
        let joint = match nbt.get("joint") {
            Some(Tag::String(s)) if s == "rollable" => JointType::Rollable,
            Some(Tag::String(s)) if s == "aligned" => JointType::Aligned,
            _ => default_joint,
        };
        let str_or = |k: &str, def: &str| match nbt.get(k) {
            Some(Tag::String(s)) => s.clone(),
            _ => def.to_string(),
        };
        let int_or = |k: &str| match nbt.get(k) {
            Some(Tag::Int(v)) => *v,
            Some(Tag::Short(v)) => i32::from(*v),
            Some(Tag::Byte(v)) => i32::from(*v),
            _ => 0,
        };
        Self {
            pos,
            state,
            joint,
            name: str_or("name", "minecraft:empty"),
            pool: str_or("pool", "minecraft:empty"),
            target: str_or("target", "minecraft:empty"),
            placement_priority: int_or("placement_priority"),
            selection_priority: int_or("selection_priority"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct TemplatePalette {
    pub blocks: Vec<TemplateBlock>,
    /// Pre-parsed jigsaw blocks in this palette (avoids scanning `blocks` during Jigsaw assembly).
    pub jigsaws: Vec<JigsawBlockInfo>,
    /// Indices into `blocks` of `minecraft:structure_block` data markers.
    pub data_markers: Vec<usize>,
}

impl TemplatePalette {
    pub fn build(blocks: Vec<TemplateBlock>) -> Self {
        let d = rine_data::init();
        let jigsaw_blk = d.blocks.block("minecraft:jigsaw").map_or(u32::MAX, |b| b.id);
        let struct_blk = d.blocks.block("minecraft:structure_block").map_or(u32::MAX, |b| b.id);
        let mut jigsaws = Vec::new();
        let mut data_markers = Vec::new();
        for (idx, b) in blocks.iter().enumerate() {
            let bid = d.blocks.state(b.state).block as u32;
            if bid == jigsaw_blk {
                if let Some(nbt) = &b.nbt {
                    jigsaws.push(JigsawBlockInfo::parse(b.pos, b.state, nbt));
                }
            } else if bid == struct_blk {
                data_markers.push(idx);
            }
        }
        Self { blocks, jigsaws, data_markers }
    }
}

#[derive(Clone, Debug)]
pub struct StructureTemplate {
    pub size: Pos,
    pub palettes: Vec<TemplatePalette>,
    pub entities: Vec<TemplateEntity>,
}

impl StructureTemplate {
    pub fn size_rotated(&self, rot: super::geom::Rotation) -> Pos {
        match rot {
            super::geom::Rotation::Cw90 | super::geom::Rotation::Ccw90 => (self.size.2, self.size.1, self.size.0),
            _ => self.size,
        }
    }

    /// Decode a vanilla `.nbt` compound tag (`StructureTemplate.load`).
    /// Supports both 26.3 (`id`/`properties`) and legacy (`Name`/`Properties`) state format.
    pub fn from_nbt(tag: &Tag) -> Result<Self, String> {
        let d = rine_data::init();
        let b = &d.blocks;
        let size = match tag.get("size") {
            Some(Tag::List(l)) if l.len() >= 3 => (tag_i32(&l[0]), tag_i32(&l[1]), tag_i32(&l[2])),
            _ => (0, 0, 0),
        };
        let raw_blocks = match tag.get("blocks") {
            Some(Tag::List(l)) => l.as_slice(),
            _ => &[],
        };
        let mut palettes = Vec::new();
        if let Some(Tag::List(pals)) = tag.get("palettes") {
            for pal in pals {
                if let Tag::List(entries) = pal {
                    palettes.push(decode_palette(b, entries, raw_blocks));
                }
            }
        } else if let Some(Tag::List(entries)) = tag.get("palette") {
            palettes.push(decode_palette(b, entries, raw_blocks));
        }

        let mut entities = Vec::new();
        if let Some(Tag::List(ents)) = tag.get("entities") {
            for e in ents {
                let pos = match e.get("pos") {
                    Some(Tag::List(l)) if l.len() >= 3 => (tag_f64(&l[0]), tag_f64(&l[1]), tag_f64(&l[2])),
                    _ => (0.0, 0.0, 0.0),
                };
                let block_pos = match e.get("blockPos") {
                    Some(Tag::List(l)) if l.len() >= 3 => (tag_i32(&l[0]), tag_i32(&l[1]), tag_i32(&l[2])),
                    _ => (pos.0.floor() as i32, pos.1.floor() as i32, pos.2.floor() as i32),
                };
                if let Some(nbt @ Tag::Compound(_)) = e.get("nbt") {
                    entities.push(TemplateEntity { pos, block_pos, nbt: Arc::new(nbt.clone()) });
                }
            }
        }

        Ok(Self { size, palettes, entities })
    }

    /// Encode to vanilla 26.3 `.nbt` compound tag (`StructureTemplate.save`).
    pub fn to_nbt(&self) -> Tag {
        let d = rine_data::init();
        let b = &d.blocks;
        let mut root = Tag::compound();
        if self.palettes.is_empty() {
            root.put("blocks", Tag::List(Vec::new()));
            root.put("palette", Tag::List(Vec::new()));
        } else {
            let mut main_pal: Vec<u16> = Vec::new();
            let mut main_idx: AHashMap<u16, i32> = AHashMap::new();
            let main_blocks = &self.palettes[0].blocks;
            let mut block_tags = Vec::with_capacity(main_blocks.len());
            for blk in main_blocks {
                let id = *main_idx.entry(blk.state).or_insert_with(|| {
                    let next = main_pal.len() as i32;
                    main_pal.push(blk.state);
                    next
                });
                let mut bt = Tag::compound()
                    .with("pos", Tag::List(vec![Tag::Int(blk.pos.0), Tag::Int(blk.pos.1), Tag::Int(blk.pos.2)]))
                    .with("state", Tag::Int(id));
                if let Some(nbt) = &blk.nbt {
                    bt.put("nbt", (**nbt).clone());
                }
                block_tags.push(bt);
            }
            root.put("blocks", Tag::List(block_tags));
            let pal_tags: Vec<Tag> = main_pal.iter().map(|&st| encode_state_nbt(b, st)).collect();
            root.put("palette", Tag::List(pal_tags));
        }

        let mut ent_tags = Vec::with_capacity(self.entities.len());
        for e in &self.entities {
            let et = Tag::compound()
                .with("pos", Tag::List(vec![Tag::Double(e.pos.0), Tag::Double(e.pos.1), Tag::Double(e.pos.2)]))
                .with(
                    "blockPos",
                    Tag::List(vec![Tag::Int(e.block_pos.0), Tag::Int(e.block_pos.1), Tag::Int(e.block_pos.2)]),
                )
                .with("nbt", (*e.nbt).clone());
            ent_tags.push(et);
        }
        root.put("entities", Tag::List(ent_tags));
        root.put("size", Tag::List(vec![Tag::Int(self.size.0), Tag::Int(self.size.1), Tag::Int(self.size.2)]));
        root.put("DataVersion", Tag::Int(DATA_VERSION_26_3));
        root
    }

    pub fn load_file(path: &Path) -> Result<Self, String> {
        let tag = nbt::io::read_file_compressed(path).map_err(|e| e.to_string())?;
        Self::from_nbt(&tag)
    }

    pub fn save_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tag = self.to_nbt();
        nbt::io::write_file_compressed(path, &tag).map_err(|e| e.to_string())
    }
}

fn decode_palette(b: &rine_data::blocks::Blocks, entries: &[Tag], raw_blocks: &[Tag]) -> TemplatePalette {
    let air = b.default_state("minecraft:air");
    let states: Vec<u16> = entries.iter().map(|e| decode_state_nbt(b, e).unwrap_or(air)).collect();
    let mut full = Vec::new();
    let mut other = Vec::new();
    let mut bes = Vec::new();
    for bt in raw_blocks {
        let pos = match bt.get("pos") {
            Some(Tag::List(l)) if l.len() >= 3 => (tag_i32(&l[0]), tag_i32(&l[1]), tag_i32(&l[2])),
            _ => continue,
        };
        let st_idx = bt.get("state").map_or(0, tag_i32) as usize;
        let state = states.get(st_idx).copied().unwrap_or(air);
        let nbt = bt.get("nbt").and_then(|t| matches!(t, Tag::Compound(_)).then(|| Arc::new(t.clone())));
        let blk = TemplateBlock { pos, state, nbt };
        if blk.nbt.is_some() {
            bes.push(blk);
        } else if b.has(state, rine_data::blocks::flag::FULL_CUBE) {
            full.push(blk);
        } else {
            other.push(blk);
        }
    }
    let key = |x: &TemplateBlock| (x.pos.1, x.pos.0, x.pos.2);
    full.sort_by_key(key);
    other.sort_by_key(key);
    bes.sort_by_key(key);
    let mut blocks = Vec::with_capacity(full.len() + other.len() + bes.len());
    blocks.extend(full);
    blocks.extend(other);
    blocks.extend(bes);
    TemplatePalette::build(blocks)
}

pub fn decode_state_nbt(b: &rine_data::blocks::Blocks, tag: &Tag) -> Option<u16> {
    let name = match tag.get("id").or_else(|| tag.get("Name")) {
        Some(Tag::String(s)) => s.as_str(),
        _ => return None,
    };
    let mut st = b.block(name)?.default_state as u16;
    if let Some(Tag::Compound(props)) = tag.get("properties").or_else(|| tag.get("Properties")) {
        for (k, v) in props {
            if let Tag::String(val) = v {
                if let Some(next) = b.with_prop(st, k, val) {
                    st = next;
                }
            }
        }
    }
    Some(st)
}

pub fn encode_state_nbt(b: &rine_data::blocks::Blocks, state: u16) -> Tag {
    let info = b.block_of(state);
    let mut t = Tag::compound().with("id", Tag::String(info.name.clone()));
    if !info.props.is_empty() {
        let local = state as u32 - info.min_state;
        let mut props = Vec::with_capacity(info.props.len());
        for p in &info.props {
            let idx = (local / p.stride) % p.values.len() as u32;
            props.push((p.name.clone(), Tag::String(p.values[idx as usize].clone())));
        }
        t.put("properties", Tag::Compound(props));
    }
    t
}

fn tag_i32(t: &Tag) -> i32 {
    match t {
        Tag::Int(v) => *v,
        Tag::Short(v) => i32::from(*v),
        Tag::Byte(v) => i32::from(*v),
        Tag::Long(v) => *v as i32,
        _ => 0,
    }
}

fn tag_f64(t: &Tag) -> f64 {
    match t {
        Tag::Double(v) => *v,
        Tag::Float(v) => f64::from(*v),
        Tag::Int(v) => f64::from(*v),
        _ => 0.0,
    }
}

/// Process-wide loaded vanilla template bank (all 1,511 templates).
pub struct TemplateBank {
    templates: AHashMap<String, Arc<StructureTemplate>>,
}

impl TemplateBank {
    pub fn get(&self, id: &str) -> Option<&Arc<StructureTemplate>> {
        if let Some(t) = self.templates.get(id) {
            return Some(t);
        }
        if !id.contains(':') {
            let full = format!("minecraft:{id}");
            return self.templates.get(&full);
        }
        None
    }

    pub fn len(&self) -> usize {
        self.templates.len()
    }

    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.templates.keys().map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = &StructureTemplate> {
        self.templates.values().map(Arc::as_ref)
    }
}

pub fn templates() -> &'static TemplateBank {
    static BANK: OnceLock<TemplateBank> = OnceLock::new();
    BANK.get_or_init(load_template_bank)
}

fn load_template_bank() -> TemplateBank {
    let d = rine_data::init();
    let b = &d.blocks;
    let air = b.default_state("minecraft:air");

    let mut dec = flate2::read::ZlibDecoder::new(TEMPLATES_Z);
    let mut raw = Vec::with_capacity(16 * 1024 * 1024);
    dec.read_to_end(&mut raw).expect("decompress structure_templates.bin.z");

    let mut cur = BinCursor::new(&raw);
    assert_eq!(cur.bytes(4), b"RSTR", "bad RSTR magic");
    let version = cur.u32();
    assert_eq!(version, 1, "unsupported RSTR version");

    let state_count = cur.u32() as usize;
    let mut states = Vec::with_capacity(state_count);
    for _ in 0..state_count {
        let s = cur.str();
        let id = b.parse_state(s).unwrap_or_else(|| {
            let base = s.split('[').next().unwrap_or(s);
            b.block(base).map_or(air, |blk| blk.default_state as u16)
        });
        states.push(id);
    }

    let nbt_count = cur.u32() as usize;
    let mut nbts = Vec::with_capacity(nbt_count);
    for _ in 0..nbt_count {
        let len = cur.u32() as usize;
        let slice = cur.bytes(len);
        let tag = nbt::io::read(slice, &mut Accounter::unlimited()).expect("parse bundled template nbt");
        nbts.push(Arc::new(tag));
    }

    let tpl_count = cur.u32() as usize;
    let mut map = AHashMap::with_capacity(tpl_count);
    for _ in 0..tpl_count {
        let id = cur.str().to_string();
        let sx = cur.i32();
        let sy = cur.i32();
        let sz = cur.i32();
        let pal_count = cur.u8() as usize;
        let mut palettes = Vec::with_capacity(pal_count);
        for _ in 0..pal_count {
            let blk_count = cur.u32() as usize;
            let mut blocks = Vec::with_capacity(blk_count);
            for _ in 0..blk_count {
                let x = cur.i16() as i32;
                let y = cur.i16() as i32;
                let z = cur.i16() as i32;
                let st = states[cur.u16() as usize];
                let nbt_idx = cur.i32();
                let nbt = if nbt_idx >= 0 { Some(Arc::clone(&nbts[nbt_idx as usize])) } else { None };
                blocks.push(TemplateBlock { pos: (x, y, z), state: st, nbt });
            }
            palettes.push(TemplatePalette::build(blocks));
        }
        let ent_count = cur.u16() as usize;
        let mut entities = Vec::with_capacity(ent_count);
        for _ in 0..ent_count {
            let px = cur.f64();
            let py = cur.f64();
            let pz = cur.f64();
            let bx = cur.i16() as i32;
            let by = cur.i16() as i32;
            let bz = cur.i16() as i32;
            let nbt_idx = cur.i32();
            if nbt_idx >= 0 {
                entities.push(TemplateEntity {
                    pos: (px, py, pz),
                    block_pos: (bx, by, bz),
                    nbt: Arc::clone(&nbts[nbt_idx as usize]),
                });
            }
        }
        map.insert(id, Arc::new(StructureTemplate { size: (sx, sy, sz), palettes, entities }));
    }
    TemplateBank { templates: map }
}

struct BinCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> BinCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn bytes(&mut self, n: usize) -> &'a [u8] {
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        s
    }
    fn u8(&mut self) -> u8 {
        let v = self.data[self.pos];
        self.pos += 1;
        v
    }
    fn u16(&mut self) -> u16 {
        let b = self.bytes(2);
        u16::from_be_bytes([b[0], b[1]])
    }
    fn i16(&mut self) -> i16 {
        let b = self.bytes(2);
        i16::from_be_bytes([b[0], b[1]])
    }
    fn u32(&mut self) -> u32 {
        let b = self.bytes(4);
        u32::from_be_bytes([b[0], b[1], b[2], b[3]])
    }
    fn i32(&mut self) -> i32 {
        let b = self.bytes(4);
        i32::from_be_bytes([b[0], b[1], b[2], b[3]])
    }
    fn f64(&mut self) -> f64 {
        let b = self.bytes(8);
        f64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    }
    fn str(&mut self) -> &'a str {
        let len = self.u16() as usize;
        std::str::from_utf8(self.bytes(len)).expect("utf8 string in RSTR")
    }
}

/// Bundled vanilla 26.3 structure metadata JSONs & resolved tags.
pub struct StructureMeta {
    pub structures: AHashMap<String, Value>,
    pub structure_sets: AHashMap<String, Value>,
    pub template_pools: AHashMap<String, Value>,
    pub processor_lists: AHashMap<String, Value>,
    pub biome_tags: AHashMap<String, Vec<String>>,
    pub structure_tags: AHashMap<String, Vec<String>>,
    pub block_tags: AHashMap<String, Vec<String>>,
}

impl StructureMeta {
    /// Resolve a biome tag (`#minecraft:has_structure/...`) or single biome id or list into a set of biome names.
    pub fn resolve_biomes(&self, val: &Value) -> Vec<String> {
        match val {
            Value::String(s) => {
                if let Some(tag) = s.strip_prefix('#') {
                    self.biome_tags.get(tag).cloned().unwrap_or_default()
                } else {
                    vec![s.clone()]
                }
            }
            Value::Array(arr) => arr.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
            _ => Vec::new(),
        }
    }

    /// Resolve a block tag (`#minecraft:...`) or single block id or list into `rine_data` block IDs (`u16`).
    pub fn resolve_block_ids(&self, val: &Value) -> Vec<u16> {
        let b = &rine_data::init().blocks;
        let names: Vec<&str> = match val {
            Value::String(s) => {
                if let Some(tag) = s.strip_prefix('#') {
                    self.block_tags.get(tag).map(|v| v.iter().map(String::as_str).collect()).unwrap_or_default()
                } else {
                    vec![s.as_str()]
                }
            }
            Value::Array(arr) => arr.iter().filter_map(|v| v.as_str()).collect(),
            _ => Vec::new(),
        };
        let mut out: Vec<u16> = names.into_iter().filter_map(|n| b.block(n).map(|bi| bi.id as u16)).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    pub fn block_tag_ids(&self, tag: &str) -> Vec<u16> {
        let b = &rine_data::init().blocks;
        let key = tag.strip_prefix('#').unwrap_or(tag);
        let full = if key.contains(':') { key.to_string() } else { format!("minecraft:{key}") };
        let mut out: Vec<u16> = self
            .block_tags
            .get(&full)
            .into_iter()
            .flatten()
            .filter_map(|n| b.block(n).map(|bi| bi.id as u16))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

pub fn meta() -> &'static StructureMeta {
    static META: OnceLock<StructureMeta> = OnceLock::new();
    META.get_or_init(|| {
        let mut dec = flate2::read::ZlibDecoder::new(DATA_Z);
        let mut raw = Vec::with_capacity(1024 * 1024);
        dec.read_to_end(&mut raw).expect("decompress structures_data.json.z");
        let root: Value = serde_json::from_slice(&raw).expect("parse structures_data.json");
        let obj = |k: &str| -> AHashMap<String, Value> {
            root[k]
                .as_object()
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default()
        };
        let tags = |k: &str| -> AHashMap<String, Vec<String>> {
            root[k]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| {
                            let list = v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                            (k.clone(), list)
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        StructureMeta {
            structures: obj("structures"),
            structure_sets: obj("structure_sets"),
            template_pools: obj("template_pools"),
            processor_lists: obj("processor_lists"),
            biome_tags: tags("biome_tags"),
            structure_tags: tags("structure_tags"),
            block_tags: tags("block_tags"),
        }
    })
}
