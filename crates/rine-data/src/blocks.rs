//! Block states. State ids follow vanilla: for each block, properties are
//! ordered by name and the last property varies fastest, so a state id is
//! `min + sum(value_index * stride)`. This lets us read/modify properties
//! with pure arithmetic: no hash lookups on the hot path.

use crate::Registries;
use ahash::AHashMap;
use serde::Deserialize;

#[derive(Deserialize)]
struct RawBlock {
    n: String,
    p: Vec<(String, Vec<String>)>,
    min: u32,
    d: u32,
}

#[derive(Debug, Clone)]
pub struct Property {
    pub name: String,
    pub values: Vec<String>,
    pub stride: u32,
}

#[derive(Debug, Clone)]
pub struct BlockInfo {
    pub id: u32,
    pub name: String,
    pub props: Vec<Property>,
    pub min_state: u32,
    pub state_count: u32,
    pub default_state: u32,
}

/// Per-state flags (filled from the datadump when available).
pub mod flag {
    pub const AIR: u16 = 1;
    pub const OPAQUE: u16 = 2; // canOcclude: full opaque cube for culling/light
    pub const SOLID: u16 = 4; // blocks motion
    pub const FULL_CUBE: u16 = 8; // collision is exactly one full block
    pub const REPLACEABLE: u16 = 16;
    pub const RANDOM_TICK: u16 = 32;
    pub const TOOL_REQUIRED: u16 = 64;
    pub const WATER: u16 = 128;
    pub const LAVA: u16 = 256;
    pub const FLUID_SOURCE: u16 = 512;
    pub const NO_COLLISION: u16 = 1024;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct StateInfo {
    pub block: u16,
    pub flags: u16,
    pub light_emit: u8,
    pub light_block: u8,
    pub fluid_level: u8,
    pub hardness: f32,
    pub resistance: f32,
    /// Index into `Blocks::shapes` (collision boxes).
    pub shape: u32,
    /// Item id of block.asItem() (0 = air).
    pub item: u32,
}

pub struct Blocks {
    pub blocks: Vec<BlockInfo>,
    pub states: Vec<StateInfo>,
    pub by_name: AHashMap<String, u32>,
    by_short: AHashMap<String, u32>,
    /// Distinct collision shapes, each a list of AABBs in block-local coords.
    pub shapes: Vec<Vec<[f32; 6]>>,
    /// Per-state `[rot_cw90, rot_180, rot_ccw90, mirror_lr, mirror_fb]` exact vanilla 26.3 LUT.
    transforms: Vec<[u16; 5]>,
}

impl Blocks {
    pub fn load(regs: &Registries) -> Self {
        let raw: Vec<RawBlock> = serde_json::from_str(include_str!("../assets/blocks.json")).unwrap();
        let mut blocks = Vec::with_capacity(raw.len());
        let mut by_name = AHashMap::with_capacity(raw.len());
        let mut by_short = AHashMap::with_capacity(raw.len());
        let mut total = 0;
        for (i, b) in raw.into_iter().enumerate() {
            let mut props: Vec<Property> =
                b.p.into_iter().map(|(name, values)| Property { name, values, stride: 1 }).collect();
            let mut acc = 1u32;
            for p in props.iter_mut().rev() {
                p.stride = acc;
                acc *= p.values.len() as u32;
            }
            total = total.max(b.min + acc);
            by_name.insert(b.n.clone(), i as u32);
            if let Some(short) = b.n.strip_prefix("minecraft:") {
                by_short.insert(short.to_string(), i as u32);
            }
            blocks.push(BlockInfo { id: i as u32, name: b.n, props, min_state: b.min, state_count: acc, default_state: b.d });
        }
        let mut states = vec![StateInfo::default(); total as usize];
        for b in &blocks {
            for s in b.min_state..b.min_state + b.state_count {
                states[s as usize].block = b.id as u16;
            }
        }
        let mut me = Self {
            blocks,
            states,
            by_name,
            by_short,
            shapes: vec![Vec::new(), vec![[0.0, 0.0, 0.0, 1.0, 1.0, 1.0]]],
            transforms: load_state_transforms(total as usize),
        };
        me.load_ext(regs);
        me
    }

    fn load_ext(&mut self, regs: &Registries) {
        // Extended per-state data from the vanilla datadump (optional asset).
        #[derive(Deserialize)]
        struct Ext {
            id: u32,
            air: bool,
            opaque: bool,
            light: u8,
            #[serde(rename = "lightBlock")]
            light_block: u8,
            solid: bool,
            collision: Vec<[f64; 6]>,
            hardness: f32,
            resistance: f32,
            #[serde(rename = "toolRequired")]
            tool_required: bool,
            replaceable: bool,
            fluid: String,
            #[serde(rename = "fluidLevel")]
            fluid_level: u8,
            #[serde(rename = "fluidSource")]
            fluid_source: bool,
            #[serde(rename = "randomTicks")]
            random_ticks: bool,
            item: String,
        }
        let text = include_str!("../assets/blocks_ext.json");
        if text.trim().is_empty() {
            return;
        }
        let ext: Vec<Ext> = serde_json::from_str(text).expect("blocks_ext.json");
        let mut shape_ids: AHashMap<Vec<[u32; 6]>, u32> = AHashMap::new();
        shape_ids.insert(Vec::new(), 0);
        shape_ids.insert(vec![[0f32.to_bits(), 0f32.to_bits(), 0f32.to_bits(), 1f32.to_bits(), 1f32.to_bits(), 1f32.to_bits()]], 1);
        for e in ext {
            let s = &mut self.states[e.id as usize];
            let mut f = 0;
            if e.air { f |= flag::AIR; }
            if e.opaque { f |= flag::OPAQUE; }
            if e.solid { f |= flag::SOLID; }
            if e.replaceable { f |= flag::REPLACEABLE; }
            if e.random_ticks { f |= flag::RANDOM_TICK; }
            if e.tool_required { f |= flag::TOOL_REQUIRED; }
            if e.fluid_source { f |= flag::FLUID_SOURCE; }
            match e.fluid.as_str() {
                "water" => f |= flag::WATER,
                "lava" => f |= flag::LAVA,
                _ => {}
            }
            let boxes: Vec<[f32; 6]> = e.collision.iter().map(|b| b.map(|v| v as f32)).collect();
            if boxes.is_empty() { f |= flag::NO_COLLISION; }
            if boxes.len() == 1 && boxes[0] == [0.0, 0.0, 0.0, 1.0, 1.0, 1.0] { f |= flag::FULL_CUBE; }
            let key: Vec<[u32; 6]> = boxes.iter().map(|b| b.map(f32::to_bits)).collect();
            let next = self.shapes.len() as u32;
            let sid = *shape_ids.entry(key).or_insert_with(|| next);
            if sid == next {
                self.shapes.push(boxes);
            }
            s.flags = f;
            s.light_emit = e.light;
            s.light_block = e.light_block;
            s.fluid_level = e.fluid_level;
            s.hardness = e.hardness;
            s.resistance = e.resistance;
            s.shape = sid;
            s.item = regs.id("minecraft:item", &e.item).unwrap_or(0);
        }
    }
}

impl Blocks {
    #[inline]
    pub fn state(&self, id: u16) -> &StateInfo {
        &self.states[id as usize]
    }
    #[inline]
    pub fn block_of(&self, state: u16) -> &BlockInfo {
        &self.blocks[self.states[state as usize].block as usize]
    }
    #[inline]
    pub fn block(&self, name: &str) -> Option<&BlockInfo> {
        let id = if name.contains(':') { self.by_name.get(name) } else { self.by_short.get(name) };
        id.map(|&i| &self.blocks[i as usize])
    }
    /// Default state of a block by name ("stone" or "minecraft:stone").
    pub fn default_state(&self, name: &str) -> u16 {
        self.block(name).map(|b| b.default_state as u16).unwrap_or_else(|| panic!("unknown block {name}"))
    }
    /// Value of property `prop` in `state`.
    pub fn get_prop(&self, state: u16, prop: &str) -> Option<&str> {
        let b = self.block_of(state);
        let local = state as u32 - b.min_state;
        let p = b.props.iter().find(|p| p.name == prop)?;
        let idx = (local / p.stride) % p.values.len() as u32;
        Some(&p.values[idx as usize])
    }
    /// `state` with property `prop` set to `value`; None if not applicable.
    pub fn with_prop(&self, state: u16, prop: &str, value: &str) -> Option<u16> {
        let b = self.block_of(state);
        let local = state as u32 - b.min_state;
        let p = b.props.iter().find(|p| p.name == prop)?;
        let n = p.values.len() as u32;
        let cur = (local / p.stride) % n;
        let new = p.values.iter().position(|v| v == value)? as u32;
        Some((b.min_state + local - cur * p.stride + new * p.stride) as u16)
    }
    /// Parse "minecraft:oak_log[axis=x]" into a state id.
    pub fn parse_state(&self, s: &str) -> Option<u16> {
        let (name, props) = match s.find('[') {
            Some(i) => (&s[..i], Some(s[i + 1..].trim_end_matches(']'))),
            None => (s, None),
        };
        let mut st = self.block(name)?.default_state as u16;
        if let Some(props) = props {
            for kv in props.split(',').filter(|x| !x.is_empty()) {
                let (k, v) = kv.split_once('=')?;
                st = self.with_prop(st, k.trim(), v.trim())?;
            }
        }
        Some(st)
    }
    #[inline]
    pub fn is_air(&self, state: u16) -> bool {
        self.states[state as usize].flags & flag::AIR != 0
    }
    #[inline]
    pub fn has(&self, state: u16, f: u16) -> bool {
        self.states[state as usize].flags & f != 0
    }
    /// Exact vanilla `BlockState.rotate(Rotation)`: 0=None, 1=CW90, 2=180, 3=CCW90.
    #[inline]
    pub fn rotate_state(&self, state: u16, rot: u8) -> u16 {
        let r = rot & 3;
        if r == 0 {
            return state;
        }
        self.transforms.get(state as usize).map_or(state, |t| t[(r - 1) as usize])
    }
    /// Exact vanilla `BlockState.mirror(Mirror)`: 0=None, 1=LeftRight, 2=FrontBack.
    #[inline]
    pub fn mirror_state(&self, state: u16, mirror: u8) -> u16 {
        match mirror {
            1 => self.transforms.get(state as usize).map_or(state, |t| t[3]),
            2 => self.transforms.get(state as usize).map_or(state, |t| t[4]),
            _ => state,
        }
    }
    /// Format a state id back into canonical `minecraft:name[k=v,...]`.
    pub fn format_state(&self, state: u16) -> String {
        let b = self.block_of(state);
        if b.props.is_empty() {
            return b.name.clone();
        }
        let local = state as u32 - b.min_state;
        let mut s = String::with_capacity(b.name.len() + 32);
        s.push_str(&b.name);
        s.push('[');
        for (i, p) in b.props.iter().enumerate() {
            if i > 0 {
                s.push(',');
            }
            let idx = (local / p.stride) % p.values.len() as u32;
            s.push_str(&p.name);
            s.push('=');
            s.push_str(&p.values[idx as usize]);
        }
        s.push(']');
        s
    }
}

fn load_state_transforms(expected: usize) -> Vec<[u16; 5]> {
    use std::io::Read;
    const RAW: &[u8] = include_bytes!("../assets/state_transforms.bin.z");
    let mut dec = flate2::read::ZlibDecoder::new(RAW);
    let mut buf = Vec::with_capacity(12 + expected * 10);
    dec.read_to_end(&mut buf).expect("decompress state_transforms.bin.z");
    assert!(buf.len() >= 12 && &buf[0..4] == b"RSTX", "bad RSTX header");
    let count = u32::from_be_bytes([buf[8], buf[9], buf[10], buf[11]]) as usize;
    assert_eq!(count, expected, "state_transforms count mismatch");
    let mut out = Vec::with_capacity(count);
    let mut off = 12usize;
    for _ in 0..count {
        let mut row = [0u16; 5];
        for v in &mut row {
            *v = u16::from_be_bytes([buf[off], buf[off + 1]]);
            off += 2;
        }
        out.push(row);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn block_lookup_matches_full_and_short_names() {
        let d = crate::init();
        for blk in &d.blocks.blocks {
            assert_eq!(d.blocks.block(&blk.name).map(|b| b.id), Some(blk.id));
            if let Some(short) = blk.name.strip_prefix("minecraft:") {
                assert_eq!(d.blocks.block(short).map(|b| b.id), Some(blk.id));
            }
        }
        assert!(d.blocks.block("nope").is_none());
        assert!(d.blocks.block("custom:stone").is_none());
        assert!(d.blocks.block("minecraft:nope").is_none());
    }

    #[test]
    fn state_transforms_group_laws_and_samples() {
        let d = crate::init();
        let b = &d.blocks;
        // 4x CW90 == identity, 2x 180 == identity, 2x mirror == identity for every block state.
        for s in 0..b.states.len() as u16 {
            let r1 = b.rotate_state(s, 1);
            let r2 = b.rotate_state(r1, 1);
            let r3 = b.rotate_state(r2, 1);
            let r4 = b.rotate_state(r3, 1);
            assert_eq!(r2, b.rotate_state(s, 2), "rot180 mismatch for {}", b.format_state(s));
            assert_eq!(r3, b.rotate_state(s, 3), "rot270 mismatch for {}", b.format_state(s));
            assert_eq!(r4, s, "rot360 != id for {}", b.format_state(s));
            assert_eq!(b.mirror_state(b.mirror_state(s, 1), 1), s, "mirror LR^2 != id for {}", b.format_state(s));
            assert_eq!(b.mirror_state(b.mirror_state(s, 2), 2), s, "mirror FB^2 != id for {}", b.format_state(s));
        }
        let north_stair = b.parse_state("minecraft:oak_stairs[facing=north,half=bottom,shape=straight,waterlogged=false]").unwrap();
        let east_stair = b.parse_state("minecraft:oak_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]").unwrap();
        let south_stair = b.parse_state("minecraft:oak_stairs[facing=south,half=bottom,shape=straight,waterlogged=false]").unwrap();
        assert_eq!(b.rotate_state(north_stair, 1), east_stair);
        assert_eq!(b.mirror_state(north_stair, 1), south_stair);
    }

    #[test]
    #[ignore]
    fn bench_data_lookups_1m() {
        use std::hint::black_box;
        use std::time::Instant;

        let d = crate::init();
        let block_names = ["stone", "minecraft:oak_planks", "oak_leaves", "redstone_wire", "wheat", "minecraft:air"];
        let item_names = ["diamond", "minecraft:apple", "iron_pickaxe", "dried_kelp", "wheat_seeds", "minecraft:stick"];
        let tag_queries = [
            ("minecraft:block", "leaves", "oak_leaves"),
            ("minecraft:block", "minecraft:logs", "minecraft:oak_log"),
            ("minecraft:block", "planks", "stone"),
            ("minecraft:block", "infiniburn_overworld", "netherrack"),
        ];

        // Naive baseline replicating the old format! + linear scan paths.
        let t0 = Instant::now();
        let mut acc = 0u64;
        for i in 0..1_000_000usize {
            let bn = block_names[i % block_names.len()];
            let full_b = if bn.contains(':') { bn.to_string() } else { format!("minecraft:{bn}") };
            acc += d.blocks.by_name.get(&full_b).map(|x| *x as u64).unwrap_or(0);

            let iname = item_names[i % item_names.len()];
            let full_i = if iname.contains(':') { iname.to_string() } else { format!("minecraft:{iname}") };
            acc += d.items.items.iter().find(|it| it.name == full_i).map(|it| it.id as u64).unwrap_or(0);

            let (reg, tag, entry) = tag_queries[i % tag_queries.len()];
            let full_e = if entry.contains(':') { entry.to_string() } else { format!("minecraft:{entry}") };
            let hit = d
                .registries
                .tags
                .get(reg)
                .and_then(|t| t.get(tag).or_else(|| t.get(&format!("minecraft:{tag}"))).or_else(|| tag.strip_prefix("minecraft:").and_then(|x| t.get(x))))
                .is_some_and(|v| v.iter().any(|e| *e == full_e || e == entry));
            acc += hit as u64;
        }
        let baseline_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mut acc2 = 0u64;
        for i in 0..1_000_000usize {
            let bn = black_box(block_names[i % block_names.len()]);
            acc2 += d.blocks.block(bn).map(|b| b.id as u64).unwrap_or(0);

            let iname = black_box(item_names[i % item_names.len()]);
            acc2 += d.items.by_name(iname).map(|it| it.id as u64).unwrap_or(0);

            let (reg, tag, entry) = black_box(tag_queries[i % tag_queries.len()]);
            acc2 += d.registries.tag_contains(reg, tag, entry) as u64;
        }
        let fast_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(acc, acc2);
        println!(
            "bench_data_lookups_1m: baseline={baseline_ms:.3}ms fast={fast_ms:.3}ms speedup={:.2}x (acc={acc2})",
            baseline_ms / fast_ms.max(1e-6)
        );
    }
}
