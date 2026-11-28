//! Chunk persistence. Each chunk is stored as an LZ4-compressed blob with a
//! palette per section, grouped in a folder per 32x32 region. Writes go to a
//! temp file and are renamed, so a crash never leaves a torn chunk.
//! (Anvil import/export is a planned separate tool.)

use crate::chunk::{Chunk, ChunkPos, Section, SECTIONS};
use std::path::PathBuf;

const MAGIC: &[u8; 4] = b"RIN1";

pub struct RegionStore {
    root: PathBuf,
    dirs: parking_lot::RwLock<ahash::AHashSet<(i32, i32)>>,
}

impl RegionStore {
    pub fn open(dir: &str) -> Self {
        let root = PathBuf::from(dir).join("chunks");
        let _ = std::fs::create_dir_all(&root);
        Self { root, dirs: parking_lot::RwLock::new(ahash::AHashSet::new()) }
    }

    fn path(&self, p: ChunkPos) -> PathBuf {
        self.root.join(format!("r.{}.{}", p.x >> 5, p.z >> 5)).join(format!("c.{}.{}.bin", p.x, p.z))
    }

    pub fn load(&self, p: ChunkPos) -> Option<Chunk> {
        let data = std::fs::read(self.path(p)).ok()?;
        if data.len() < 8 || &data[..4] != MAGIC {
            return None;
        }
        let raw = lz4_flex::decompress_size_prepended(&data[4..]).ok()?;
        decode(p, &raw)
    }

    pub fn save(&self, c: &Chunk) {
        thread_local! {
            static RAW_BUF: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(Vec::with_capacity(16 * 1024));
        }
        let out = RAW_BUF.with(|cell| match cell.try_borrow_mut() {
            Ok(mut raw) => {
                raw.clear();
                encode_into(c, &mut raw);
                let mut out = Vec::with_capacity(raw.len() / 2 + 8);
                out.extend_from_slice(MAGIC);
                out.extend_from_slice(&lz4_flex::compress_prepend_size(&raw));
                out
            }
            Err(_) => {
                let raw = encode(c);
                let mut out = Vec::with_capacity(raw.len() / 2 + 8);
                out.extend_from_slice(MAGIC);
                out.extend_from_slice(&lz4_flex::compress_prepend_size(&raw));
                out
            }
        });
        let path = self.path(c.pos);
        let dir_key = (c.pos.x >> 5, c.pos.z >> 5);
        if !self.dirs.read().contains(&dir_key) {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            self.dirs.write().insert(dir_key);
        }
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, &out).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }

    pub fn flush(&self) {}
}

fn encode(c: &Chunk) -> Vec<u8> {
    let mut o = Vec::with_capacity(16 * 1024);
    encode_into(c, &mut o);
    o
}

fn encode_into(c: &Chunk, o: &mut Vec<u8>) {
    o.push(SECTIONS as u8);
    for s in &c.sections {
        match &s.blocks {
            None => {
                o.push(0);
                o.extend_from_slice(&s.single.to_le_bytes());
            }
            Some(arr) => {
                // palette + u8 indices when palette <= 256, else raw
                let mut table = [(u32::MAX, 0u8); 512];
                let mut pal = [0u16; 256];
                let mut pal_len = 0usize;
                let mut idx = [0u8; 4096];
                let mut overflow = false;
                let mut prev_state = u16::MAX;
                let mut prev_idx = 0u8;
                for (i, &st) in arr.iter().enumerate() {
                    if st == prev_state && i > 0 {
                        idx[i] = prev_idx;
                        continue;
                    }
                    let key = st as u32;
                    let mut h = ((key as usize).wrapping_mul(0x9E37)) & 511;
                    let k = loop {
                        let (tk, tv) = table[h];
                        if tk == key {
                            break tv;
                        }
                        if tk == u32::MAX {
                            if pal_len == 256 {
                                overflow = true;
                                break 0;
                            }
                            let n = pal_len as u8;
                            pal[pal_len] = st;
                            pal_len += 1;
                            table[h] = (key, n);
                            break n;
                        }
                        h = (h + 1) & 511;
                    };
                    if overflow {
                        break;
                    }
                    idx[i] = k;
                    prev_state = st;
                    prev_idx = k;
                }
                if !overflow {
                    o.push(1);
                    o.extend_from_slice(&(pal_len as u16).to_le_bytes());
                    for &p in &pal[..pal_len] {
                        o.extend_from_slice(&p.to_le_bytes());
                    }
                    o.extend_from_slice(&idx);
                } else {
                    o.push(2);
                    for st in arr.iter() {
                        o.extend_from_slice(&st.to_le_bytes());
                    }
                }
            }
        }
        o.extend_from_slice(&s.biomes);
    }
    // block entities (optional trailer; chunks written before it end here)
    o.extend_from_slice(BE_MARK);
    o.extend_from_slice(&(c.block_entities.len() as u32).to_le_bytes());
    for be in &c.block_entities {
        o.push(be.x);
        o.extend_from_slice(&be.y.to_le_bytes());
        o.push(be.z);
        o.extend_from_slice(&be.type_id.to_le_bytes());
        match &be.nbt {
            Some(t) => {
                o.push(1);
                t.write_network(o);
            }
            None => o.push(0),
        }
    }
    // precomputed light trailer (optional; chunks written before it recompute on decode)
    let mut sky_mask = 0u32;
    let mut block_mask = 0u32;
    for (sy, s) in c.sections.iter().enumerate() {
        if s.sky.is_some() {
            sky_mask |= 1u32 << sy;
        }
        if s.block_light.is_some() {
            block_mask |= 1u32 << sy;
        }
    }
    o.extend_from_slice(LIGHT_MARK);
    o.extend_from_slice(&sky_mask.to_le_bytes());
    o.extend_from_slice(&block_mask.to_le_bytes());
    for (sy, s) in c.sections.iter().enumerate() {
        if (sky_mask & (1u32 << sy)) != 0 {
            if let Some(sky) = &s.sky {
                o.extend_from_slice(&sky[..]);
            }
        }
    }
    for (sy, s) in c.sections.iter().enumerate() {
        if (block_mask & (1u32 << sy)) != 0 {
            if let Some(bl) = &s.block_light {
                o.extend_from_slice(&bl[..]);
            }
        }
    }
}

const BE_MARK: &[u8; 4] = b"BENT";
const LIGHT_MARK: &[u8; 4] = b"LGHT";

fn decode_block_entities(c: &mut Chunk, d: &[u8]) -> Option<usize> {
    if d.len() < 8 || &d[..4] != BE_MARK {
        return None;
    }
    let n = u32::from_le_bytes(d[4..8].try_into().ok()?) as usize;
    let mut r = rine_protocol::Reader::new(&d[8..]);
    for _ in 0..n {
        let x = r.u8().ok()?;
        let y = i16::from_le_bytes(r.bytes(2).ok()?.try_into().ok()?);
        let z = r.u8().ok()?;
        let t = r.bytes(4).ok()?;
        let type_id = u32::from_le_bytes(t.try_into().ok()?);
        let nbt = if r.u8().ok()? != 0 { rine_protocol::nbt::read::read_network(&mut r).ok()? } else { None };
        c.block_entities.push(crate::chunk::BlockEntity { x, y, z, type_id, nbt });
    }
    Some(8 + r.pos)
}

fn decode_light(c: &mut Chunk, d: &[u8]) -> Option<()> {
    if d.len() < 12 || &d[..4] != LIGHT_MARK {
        return None;
    }
    let sky_mask = u32::from_le_bytes(d[4..8].try_into().ok()?);
    let block_mask = u32::from_le_bytes(d[8..12].try_into().ok()?);
    let need = 12 + (sky_mask.count_ones() + block_mask.count_ones()) as usize * 2048;
    if d.len() < need {
        return None;
    }
    let mut pos = 12usize;
    for sy in 0..SECTIONS {
        if (sky_mask & (1u32 << sy)) != 0 {
            let mut arr = Box::new([0u8; 2048]);
            arr.copy_from_slice(&d[pos..pos + 2048]);
            c.sections[sy].sky = Some(arr);
            pos += 2048;
        }
    }
    for sy in 0..SECTIONS {
        if (block_mask & (1u32 << sy)) != 0 {
            let mut arr = Box::new([0u8; 2048]);
            arr.copy_from_slice(&d[pos..pos + 2048]);
            c.sections[sy].block_light = Some(arr);
            pos += 2048;
        }
    }
    Some(())
}

fn decode(p: ChunkPos, d: &[u8]) -> Option<Chunk> {
    let mut c = Chunk::new(p);
    let mut i = 0usize;
    let rd16 = |d: &[u8], i: &mut usize| -> Option<u16> {
        let v = u16::from_le_bytes(d.get(*i..*i + 2)?.try_into().ok()?);
        *i += 2;
        Some(v)
    };
    let n = *d.get(i)? as usize;
    i += 1;
    for sy in 0..n.min(SECTIONS) {
        let kind = *d.get(i)?;
        i += 1;
        let mut s = Section::default();
        match kind {
            0 => {
                s.single = rd16(d, &mut i)?;
            }
            1 => {
                let pl = rd16(d, &mut i)? as usize;
                let mut pal = Vec::with_capacity(pl);
                for _ in 0..pl {
                    pal.push(rd16(d, &mut i)?);
                }
                let idx = d.get(i..i + 4096)?;
                i += 4096;
                let mut arr = Box::new([0u16; 4096]);
                for (k, &b) in idx.iter().enumerate() {
                    arr[k] = *pal.get(b as usize)?;
                }
                s.blocks = Some(arr);
            }
            _ => {
                let mut arr = Box::new([0u16; 4096]);
                for v in arr.iter_mut() {
                    *v = rd16(d, &mut i)?;
                }
                s.blocks = Some(arr);
            }
        }
        s.biomes.copy_from_slice(d.get(i..i + 64)?);
        i += 64;
        c.sections[sy] = s;
    }
    let mut has_light = false;
    if let Some(rest) = d.get(i..) {
        match decode_block_entities(&mut c, rest) {
            Some(consumed) => {
                if let Some(lrest) = rest.get(consumed..) {
                    has_light = decode_light(&mut c, lrest).is_some();
                }
            }
            None => c.block_entities.clear(),
        }
    }
    c.finish_bulk();
    c.dirty = false;
    if !has_light {
        crate::light::light_chunk(&mut c);
    }
    Some(c)
}

#[cfg(test)]
mod be_tests {
    use super::*;
    use rine_protocol::nbt::Tag;

    /// With vanilla decoration every chunk comes back from disk after a restart (it is never regenerated),
    /// so the stored chunk must equal the generated and lit one: blocks, biomes, light, heightmaps.
    #[test]
    fn generated_chunk_round_trips() {
        rine_data::init();
        let g = crate::gen::Generator::with_options(31337, true);
        for pos in [ChunkPos::new(0, 0), ChunkPos::new(-9, 14)] {
            let mut c = g.generate(pos);
            crate::light::light_chunk(&mut c);
            let back = decode(pos, &encode(&c)).expect("decodes");
            for (sy, (a, b)) in c.sections.iter().zip(&back.sections).enumerate() {
                assert!((0..4096).all(|i| a.get(i) == b.get(i)), "blocks of section {sy}");
                assert_eq!(a.biomes, b.biomes, "biomes of section {sy}");
                assert_eq!(a.sky, b.sky, "sky light of section {sy}");
                assert_eq!(a.block_light, b.block_light, "block light of section {sy}");
                assert_eq!((a.non_air, a.fluids, a.ticking), (b.non_air, b.fluids, b.ticking), "counts of section {sy}");
            }
            assert_eq!(c.motion_blocking, back.motion_blocking);
            assert_eq!(c.world_surface, back.world_surface);
            assert_eq!(c.motion_blocking_no_leaves, back.motion_blocking_no_leaves);
            assert_eq!(c.block_entities.len(), back.block_entities.len());
        }
    }

    #[test]
    fn block_entities_round_trip() {
        rine_data::init();
        let mut c = Chunk::new(ChunkPos::new(3, -2));
        let nbt = Tag::compound().with("Command", Tag::String("say hi".into())).with("auto", Tag::Byte(1));
        c.block_entities.push(crate::chunk::BlockEntity { x: 5, y: -40, z: 15, type_id: 7, nbt: Some(nbt.clone()) });
        c.block_entities.push(crate::chunk::BlockEntity { x: 0, y: 300, z: 0, type_id: 2, nbt: None });
        let back = decode(c.pos, &encode(&c)).unwrap();
        assert_eq!(back.block_entities.len(), 2);
        let a = &back.block_entities[0];
        assert_eq!((a.x, a.y, a.z, a.type_id), (5, -40, 15, 7));
        assert_eq!(a.nbt.as_ref(), Some(&nbt));
        assert_eq!(back.block_entities[1].y, 300);
        assert!(back.block_entities[1].nbt.is_none());
    }

    #[test]
    fn old_chunks_without_trailer_load() {
        rine_data::init();
        let c = Chunk::new(ChunkPos::new(0, 0));
        let mut raw = encode(&c);
        // drop LGHT trailer and BENT trailer
        let bent_pos = raw.windows(4).rposition(|w| w == BE_MARK).unwrap();
        raw.truncate(bent_pos);
        assert!(decode(c.pos, &raw).unwrap().block_entities.is_empty());
    }

    #[test]
    fn light_trailer_round_trips_without_relight_and_legacy_falls_back() {
        rine_data::init();
        let mut c = Chunk::new(ChunkPos::new(1, -2));
        // Put a custom synthetic sky/block_light array that differs from light_chunk's output
        // to prove decode restores LGHT directly instead of running light_chunk.
        let mut custom_sky = Box::new([0u8; 2048]);
        custom_sky[0] = 0x5A;
        let mut custom_blk = Box::new([0u8; 2048]);
        custom_blk[7] = 0x3C;
        c.sections[5].sky = Some(custom_sky.clone());
        c.sections[5].block_light = Some(custom_blk.clone());

        let raw = encode(&c);
        let back = decode(c.pos, &raw).unwrap();
        assert_eq!(back.sections[5].sky.as_deref(), Some(&*custom_sky));
        assert_eq!(back.sections[5].block_light.as_deref(), Some(&*custom_blk));

        // Truncate LGHT trailer (keep BENT) -> fallback computes full open sky (0xFF)
        let lght_pos = raw.windows(4).rposition(|w| w == LIGHT_MARK).unwrap();
        let legacy = decode(c.pos, &raw[..lght_pos]).unwrap();
        assert!(legacy.sections[5].sky.as_ref().unwrap().iter().all(|&b| b == 0xFF));
        assert!(legacy.sections[5].block_light.is_none());
    }
}
