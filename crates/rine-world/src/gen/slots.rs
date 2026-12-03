//! Disk store of the decoration frontier (`rine_worldgen::pipeline::SlotStore`):
//! stores 32x32 regions in crash-safe sector-packed `.rwg` files (`RegionPool`),
//! with fallback reads for legacy `s.<cx>.<cz>.bin` files. Bit 31 of the header
//! word stores `final_chunk` so `is_final()` completes from memory without file open.

use crate::chunk::ChunkPos;
use crate::storage::{with_scratch, RegionPool};
use rine_worldgen::pipeline::{slot_codec, SavedSlot, SlotStore};
use std::path::PathBuf;

/// Magic, then one uncompressed byte (1 = final marker), then the LZ4 payload.
const MAGIC: &[u8; 4] = b"RWG1";
const SLOT_REGION_MAGIC: [u8; 8] = *b"RWG20001";

pub struct DiskSlots {
    root: PathBuf,
    pool: RegionPool,
}

impl DiskSlots {
    pub fn open(world_dir: &str) -> Self {
        Self::open_dim(world_dir, crate::dim::DimensionId::Overworld)
    }

    /// Opens the decoration frontier store for `dim` (`<world_dir>/worldgen` for Overworld,
    /// `<world_dir>/<dim.storage_subpath()>/worldgen` for Nether/End).
    pub fn open_dim(world_dir: &str, dim: crate::dim::DimensionId) -> Self {
        let root = match dim {
            crate::dim::DimensionId::Overworld => PathBuf::from(world_dir).join("worldgen"),
            _ => PathBuf::from(world_dir).join(dim.storage_subpath()).join("worldgen"),
        };
        let _ = std::fs::create_dir_all(&root);
        Self { root: root.clone(), pool: RegionPool::new(root, "rwg", SLOT_REGION_MAGIC) }
    }

    fn path(&self, cx: i32, cz: i32) -> PathBuf {
        self.root.join(format!("r.{}.{}", cx >> 5, cz >> 5)).join(format!("s.{cx}.{cz}.bin"))
    }
}

impl SlotStore for DiskSlots {
    fn load(&self, cx: i32, cz: i32) -> Option<SavedSlot> {
        let cp = ChunkPos::new(cx, cz);
        let loaded = with_scratch(|sc| {
            if !self.pool.load_slot(cp, &mut sc.comp) {
                return None;
            }
            if sc.comp.len() < 9 || &sc.comp[..4] != MAGIC {
                return None;
            }
            let raw_len = u32::from_le_bytes([sc.comp[5], sc.comp[6], sc.comp[7], sc.comp[8]]) as usize;
            if raw_len > 16 * 1024 * 1024 {
                return None;
            }
            sc.raw.resize(raw_len, 0);
            let n = lz4_flex::block::decompress_into(&sc.comp[9..], &mut sc.raw).ok()?;
            if n != raw_len {
                return None;
            }
            decode(&sc.raw)
        });
        if loaded.is_some() {
            return loaded;
        }
        let data = std::fs::read(self.path(cx, cz)).ok()?;
        if data.len() < 9 || &data[..4] != MAGIC {
            return None;
        }
        let raw = lz4_flex::decompress_size_prepended(&data[5..]).ok()?;
        decode(&raw)
    }

    fn is_final(&self, cx: i32, cz: i32) -> bool {
        if let Some(f) = self.pool.slot_flag(ChunkPos::new(cx, cz)) {
            return f;
        }
        use std::io::Read;
        let mut head = [0u8; 5];
        std::fs::File::open(self.path(cx, cz)).and_then(|mut f| f.read_exact(&mut head)).is_ok()
            && &head[..4] == MAGIC
            && head[4] == 1
    }

    fn save(&self, cx: i32, cz: i32, slot: &SavedSlot) {
        let raw = encode(slot);
        let cp = ChunkPos::new(cx, cz);
        with_scratch(|sc| {
            let max_comp = lz4_flex::block::get_maximum_output_size(raw.len());
            sc.comp.resize(9 + max_comp, 0);
            sc.comp[..4].copy_from_slice(MAGIC);
            sc.comp[4] = slot.final_chunk as u8;
            sc.comp[5..9].copy_from_slice(&(raw.len() as u32).to_le_bytes());
            let Ok(written) = lz4_flex::block::compress_into(&raw, &mut sc.comp[9..]) else { return };
            sc.comp.truncate(9 + written);
            self.pool.save_slot(cp, &sc.comp, slot.final_chunk);
        });
    }

    fn delete(&self, cx: i32, cz: i32) {
        self.pool.clear_slot(ChunkPos::new(cx, cz));
        let _ = std::fs::remove_file(self.path(cx, cz));
    }
}

/// Payload format: `rine_worldgen::pipeline::slot_codec` (the compact palette record, block entities appended).
fn encode(s: &SavedSlot) -> Vec<u8> {
    slot_codec::encode(s).unwrap_or_else(|| vec![s.final_chunk as u8, s.decorated as u8])
}

fn decode(d: &[u8]) -> Option<SavedSlot> {
    slot_codec::decode(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The record format before block entities (`slot_codec` must keep reading it).
    fn legacy_encode(s: &SavedSlot) -> Vec<u8> {
        let mut o = Vec::with_capacity(if s.final_chunk { 2 } else { 200 * 1024 });
        o.push(s.final_chunk as u8);
        o.push(s.decorated as u8);
        if s.final_chunk {
            return o;
        }
        let mut local = vec![u16::MAX; s.palette.len()];
        let mut names: Vec<&str> = Vec::new();
        let mut id = |v: u16| -> u16 {
            let slot = &mut local[v as usize];
            if *slot == u16::MAX {
                *slot = names.len() as u16;
                names.push(&s.palette[v as usize]);
            }
            *slot
        };
        let blocks: Vec<u16> = s.blocks.iter().map(|&v| id(v)).collect();
        let ticks: Vec<((i32, i32, i32), u16)> = s.ticks.iter().map(|&(p, v)| (p, id(v))).collect();
        strings(&mut o, names.iter().copied());
        u16s(&mut o, &blocks);
        strings(&mut o, s.biome_palette.iter().map(String::as_str));
        u16s(&mut o, &s.biomes);
        i32s(&mut o, &s.wg[0]);
        i32s(&mut o, &s.wg[1]);
        i32s(&mut o, &s.heights);
        o.extend_from_slice(&(ticks.len() as u32).to_le_bytes());
        for ((x, y, z), v) in ticks {
            for c in [x, y, z] {
                o.extend_from_slice(&c.to_le_bytes());
            }
            o.extend_from_slice(&v.to_le_bytes());
        }
        o
    }

    fn strings<'a>(o: &mut Vec<u8>, it: impl ExactSizeIterator<Item = &'a str>) {
        o.extend_from_slice(&(it.len() as u32).to_le_bytes());
        for s in it {
            o.extend_from_slice(&(s.len() as u16).to_le_bytes());
            o.extend_from_slice(s.as_bytes());
        }
    }

    fn u16s(o: &mut Vec<u8>, v: &[u16]) {
        o.extend_from_slice(&(v.len() as u32).to_le_bytes());
        for x in v {
            o.extend_from_slice(&x.to_le_bytes());
        }
    }

    fn i32s(o: &mut Vec<u8>, v: &[i32]) {
        o.extend_from_slice(&(v.len() as u32).to_le_bytes());
        for x in v {
            o.extend_from_slice(&x.to_le_bytes());
        }
    }


    #[test]
    fn round_trip_with_compacted_palette() {
        let dir = std::env::temp_dir().join(format!("rine-slots-{}", std::process::id()));
        let store = DiskSlots::open(dir.to_str().unwrap());
        let palette: Vec<String> = (0..10).map(|i| format!("minecraft:b{i}")).collect();
        let slot = SavedSlot {
            final_chunk: false,
            decorated: true,
            palette: palette.clone(),
            blocks: vec![7, 7, 2, 9],
            biome_palette: vec!["minecraft:plains".into(), "minecraft:desert".into()],
            biomes: vec![1, 0],
            wg: [vec![60, 61], vec![50]],
            heights: vec![1, 2, 3],
            ticks: vec![((-17, 64, 5), 3)],
            block_entities: Vec::new(),
        };
        // A record written before block entities existed still reads back.
        let old = decode(&legacy_encode(&slot)).expect("legacy record");
        assert_eq!((old.blocks.len(), old.ticks.len(), old.heights.clone()), (4, 1, slot.heights.clone()));
        store.save(-1, 0, &slot);
        let back = store.load(-1, 0).expect("record");
        let names = |s: &SavedSlot| s.blocks.iter().map(|&v| s.palette[v as usize].clone()).collect::<Vec<_>>();
        assert_eq!(names(&back), names(&slot));
        assert_eq!(back.palette.len(), 4, "only used names are written");
        assert_eq!(back.palette[back.ticks[0].1 as usize], "minecraft:b3");
        assert_eq!((back.biomes.clone(), back.wg.clone(), back.heights.clone()), (slot.biomes.clone(), slot.wg.clone(), slot.heights.clone()));
        let marker = SavedSlot { final_chunk: true, blocks: Vec::new(), palette: Vec::new(), ..slot };
        assert!(!store.is_final(-1, 0));
        store.save(-1, 0, &marker);
        assert!(store.load(-1, 0).expect("marker").final_chunk);
        assert!(store.is_final(-1, 0) && !store.is_final(5, 5));
        store.delete(-1, 0);
        assert!(!store.is_final(-1, 0));
        assert!(store.load(-1, 0).is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn region_slots_legacy_fallback_and_concurrency() {
        let dir = std::env::temp_dir().join(format!("rine-slots-rwg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let slot = SavedSlot {
            final_chunk: true,
            decorated: true,
            palette: vec!["minecraft:stone".into()],
            blocks: vec![0, 0],
            biome_palette: vec!["minecraft:plains".into()],
            biomes: vec![0],
            wg: [Vec::new(), Vec::new()],
            heights: vec![64],
            ticks: Vec::new(),
            block_entities: Vec::new(),
        };
        let legacy_path = dir.join("worldgen").join("r.0.0").join("s.4.5.bin");
        std::fs::create_dir_all(legacy_path.parent().unwrap()).unwrap();
        let raw = encode(&slot);
        let mut blob = Vec::new();
        blob.extend_from_slice(MAGIC);
        blob.push(1);
        blob.extend_from_slice(&lz4_flex::compress_prepend_size(&raw));
        std::fs::write(&legacy_path, blob).unwrap();

        let store = std::sync::Arc::new(DiskSlots::open(dir.to_str().unwrap()));
        assert!(store.is_final(4, 5));
        assert!(store.load(4, 5).expect("legacy loads").final_chunk);

        std::thread::scope(|s| {
            for t in 0..4i32 {
                let st = store.clone();
                let sl = slot.clone();
                s.spawn(move || {
                    for k in 0..8i32 {
                        st.save(t * 8 + k, t, &sl);
                        assert!(st.is_final(t * 8 + k, t));
                        assert!(st.load(t * 8 + k, t).is_some());
                    }
                });
            }
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
