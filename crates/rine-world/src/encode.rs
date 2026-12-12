//! Chunk -> ClientboundLevelChunkWithLightPacket encoding (packet id 46).
//! Wire layout follows docs/spec/02-play-join-chunks.md sections 5 and 6.

use bytes::BytesMut;
use rine_protocol::buf::Writer;

use crate::chunk::{Chunk, Section, SECTIONS};

pub const BLOCK_GLOBAL_BITS: u8 = 16; // ceil(log2(35723))
pub const BIOME_GLOBAL_BITS: u8 = 7; // ceil(log2(67))

const PACKET_ID: i32 = 46;

/// Write the body of ClientboundLevelChunkWithLightPacket (packet id 46) INCLUDING the leading VarInt packet id 46.
pub fn encode_chunk_packet(chunk: &Chunk, out: &mut BytesMut) {
    out.w_varint(PACKET_ID);
    out.w_i32(chunk.pos.x);
    out.w_i32(chunk.pos.z);

    // heightmaps: WORLD_SURFACE (1), MOTION_BLOCKING (4), MOTION_BLOCKING_NO_LEAVES (5)
    let hm_height = chunk.height();
    out.w_varint(3);
    write_heightmap(out, 1, hm_height, &chunk.world_surface);
    write_heightmap(out, 4, hm_height, &chunk.motion_blocking);
    write_heightmap(out, 5, hm_height, &chunk.motion_blocking_no_leaves);

    // section buffer, length-prefixed (reusing a thread-local scratch buffer)
    thread_local! {
        static SEC_BUF: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(Vec::with_capacity(SECTIONS * 2600));
    }
    SEC_BUF.with(|cell| match cell.try_borrow_mut() {
        Ok(mut buf) => {
            buf.clear();
            for s in &chunk.sections {
                write_section(s, &mut buf);
            }
            out.w_varint(buf.len() as i32);
            out.w_slice(&buf);
        }
        Err(_) => {
            let mut buf: Vec<u8> = Vec::with_capacity(SECTIONS * 2600);
            for s in &chunk.sections {
                write_section(s, &mut buf);
            }
            out.w_varint(buf.len() as i32);
            out.w_slice(&buf);
        }
    });

    // block entities
    out.w_varint(chunk.block_entities.len() as i32);
    for be in &chunk.block_entities {
        out.w_u8(((be.x & 15) << 4) | (be.z & 15));
        out.w_i16(be.y);
        out.w_varint(be.type_id as i32);
        write_update_tag(be, out);
    }

    write_light(chunk, out);
}

/// Encodes one Vanilla 26.3 heightmap (`SimpleBitStorage(Mth.ceillog2(chunk.getHeight() + 1), 256)`).
fn write_heightmap<W: Writer + ?Sized>(out: &mut W, type_id: i32, height: i32, map: &[u16; 256]) {
    let bits = ceil_log2((height.max(16) as usize) + 1).max(1) as usize;
    let per_long = 64 / bits;
    let n_longs = 256usize.div_ceil(per_long);
    let mask = (1u64 << bits) - 1;
    out.w_varint(type_id);
    out.w_varint(n_longs as i32);
    for j in 0..n_longs {
        let mut v: u64 = 0;
        for k in 0..per_long {
            let col = j * per_long + k;
            if col < 256 {
                v |= (u64::from(map[col]) & mask) << (k * bits);
            }
        }
        out.w_i64(v as i64);
    }
}

/// Write one section exactly like LevelChunkSection.write into `out`.
pub fn write_section(s: &Section, out: &mut Vec<u8>) {
    out.w_i16(s.non_air as i16);
    out.w_i16(s.fluids as i16);
    write_blocks(s, out);
    write_biomes(&s.biomes, out);
}

/// ceil(log2(n)) for n >= 1.
#[inline]
fn ceil_log2(n: usize) -> u32 {
    if n <= 1 {
        0
    } else {
        usize::BITS - (n - 1).leading_zeros()
    }
}

/// Reusable thread-local generation-stamped open-addressing palette table + index buffer.
/// Increments `gen` per section so we avoid zeroing 8 KB per section (~112 KB per chunk).
pub(crate) struct PaletteScratch {
    table: [(u32, u8); 512],
    gen: u16,
    pub(crate) indices: [u8; 4096],
}

impl PaletteScratch {
    fn new() -> Self {
        Self { table: [(0, 0); 512], gen: 0, indices: [0; 4096] }
    }

    pub(crate) fn build(&mut self, arr: &[u16; 4096], palette: &mut [u16; 256]) -> Option<usize> {
        self.gen = self.gen.wrapping_add(1);
        if self.gen == 0 {
            self.table.fill((0, 0));
            self.gen = 1;
        }
        let tag = (self.gen as u32) << 16;

        let first = arr[0];
        let h0 = ((first as usize).wrapping_mul(0x9E37)) & 511;
        self.table[h0] = (tag | (first as u32), 0);
        palette[0] = first;
        self.indices[0] = 0;

        let mut pal_len = 1usize;
        let mut prev_state = first;
        let mut prev_idx = 0u8;

        for i in 1..4096 {
            let st = arr[i];
            if st == prev_state {
                self.indices[i] = prev_idx;
                continue;
            }
            let key = tag | (st as u32);
            let mut h = ((st as usize).wrapping_mul(0x9E37)) & 511;
            let k = loop {
                let (tk, tv) = self.table[h];
                if tk == key {
                    break tv;
                }
                if (tk & 0xFFFF_0000) != tag {
                    if pal_len == 256 {
                        return None;
                    }
                    let idx = pal_len as u8;
                    palette[pal_len] = st;
                    pal_len += 1;
                    self.table[h] = (key, idx);
                    break idx;
                }
                h = (h + 1) & 511;
            };
            self.indices[i] = k;
            prev_state = st;
            prev_idx = k;
        }
        Some(pal_len)
    }
}

pub(crate) fn with_palette_scratch<R>(f: impl FnOnce(&mut PaletteScratch) -> R) -> R {
    thread_local! {
        static PAL_SCRATCH: std::cell::RefCell<PaletteScratch> = std::cell::RefCell::new(PaletteScratch::new());
    }
    PAL_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut sc) => f(&mut sc),
        Err(_) => {
            let mut tmp = PaletteScratch::new();
            f(&mut tmp)
        }
    })
}

/// PalettedContainer for blocks (4096 entries).
fn write_blocks(s: &Section, out: &mut Vec<u8>) {
    let arr = match &s.blocks {
        None => {
            out.w_u8(0);
            out.w_varint(s.single as i32);
            return;
        }
        Some(a) => a,
    };

    with_palette_scratch(|sc| {
        let mut palette = [0u16; 256];
        let Some(pal_len) = sc.build(arr, &mut palette) else {
            // Global palette: no palette, 4 raw state ids per long (16 bits each).
            out.w_u8(BLOCK_GLOBAL_BITS);
            out.reserve(1024 * 8);
            for chunk in arr.chunks_exact(4) {
                let v = (chunk[0] as u64)
                    | ((chunk[1] as u64) << 16)
                    | ((chunk[2] as u64) << 32)
                    | ((chunk[3] as u64) << 48);
                out.extend_from_slice(&v.to_be_bytes());
            }
            return;
        };

        match pal_len {
            1 => {
                out.w_u8(0);
                out.w_varint(palette[0] as i32);
            }
            n => {
                let bits: u32 = if n <= 16 { 4 } else { ceil_log2(n) };
                out.w_u8(bits as u8);
                out.w_varint(n as i32);
                for &id in &palette[..n] {
                    out.w_varint(id as i32);
                }
                if bits == 4 {
                    out.reserve(256 * 8);
                    for c in sc.indices.chunks_exact(16) {
                        let v = (c[0] as u64)
                            | ((c[1] as u64) << 4)
                            | ((c[2] as u64) << 8)
                            | ((c[3] as u64) << 12)
                            | ((c[4] as u64) << 16)
                            | ((c[5] as u64) << 20)
                            | ((c[6] as u64) << 24)
                            | ((c[7] as u64) << 28)
                            | ((c[8] as u64) << 32)
                            | ((c[9] as u64) << 36)
                            | ((c[10] as u64) << 40)
                            | ((c[11] as u64) << 44)
                            | ((c[12] as u64) << 48)
                            | ((c[13] as u64) << 52)
                            | ((c[14] as u64) << 56)
                            | ((c[15] as u64) << 60);
                        out.extend_from_slice(&v.to_be_bytes());
                    }
                } else if bits == 8 {
                    out.reserve(512 * 8);
                    for c in sc.indices.chunks_exact(8) {
                        let v = (c[0] as u64)
                            | ((c[1] as u64) << 8)
                            | ((c[2] as u64) << 16)
                            | ((c[3] as u64) << 24)
                            | ((c[4] as u64) << 32)
                            | ((c[5] as u64) << 40)
                            | ((c[6] as u64) << 48)
                            | ((c[7] as u64) << 56);
                        out.extend_from_slice(&v.to_be_bytes());
                    }
                } else {
                    let per_long = (64 / bits) as usize;
                    out.reserve(4096usize.div_ceil(per_long) * 8);
                    for chunk in sc.indices.chunks(per_long) {
                        let mut v = 0u64;
                        let mut shift = 0u32;
                        for &k in chunk {
                            v |= (k as u64) << shift;
                            shift += bits;
                        }
                        out.extend_from_slice(&v.to_be_bytes());
                    }
                }
            }
        }
    });
}

/// PalettedContainer for biomes (64 entries, quart coordinates).
fn write_biomes(biomes: &[u8; 64], out: &mut Vec<u8>) {
    let first = biomes[0];
    if biomes.iter().all(|&b| b == first) {
        out.w_u8(0);
        out.w_varint(first as i32);
        return;
    }

    let mut palette = [0u8; 8];
    let mut pal_len = 0usize;
    let mut indices = [0u8; 64];
    let mut overflow = false;
    for (i, &b) in biomes.iter().enumerate() {
        let mut found = None;
        for (idx, &p) in palette[..pal_len].iter().enumerate() {
            if p == b {
                found = Some(idx as u8);
                break;
            }
        }
        let k = match found {
            Some(k) => k,
            None => {
                if pal_len == 8 {
                    overflow = true;
                    break;
                }
                let k = pal_len as u8;
                palette[pal_len] = b;
                pal_len += 1;
                k
            }
        };
        indices[i] = k;
    }

    if overflow {
        // Global palette: 9 entries per long, 7 bits each -> 8 longs.
        out.w_u8(BIOME_GLOBAL_BITS);
        for j in 0..8 {
            let mut v: u64 = 0;
            for k in 0..9 {
                let e = j * 9 + k;
                if e < 64 {
                    v |= ((biomes[e] as u64) & 0x7F) << (k * 7);
                }
            }
            out.w_i64(v as i64);
        }
        return;
    }

    match pal_len {
        1 => {
            out.w_u8(0);
            out.w_varint(palette[0] as i32);
        }
        n => {
            let bits = ceil_log2(n).max(1);
            let per_long = (64 / bits) as usize;
            out.w_u8(bits as u8);
            out.w_varint(n as i32);
            for &id in &palette[..n] {
                out.w_varint(id as i32);
            }
            for chunk in indices.chunks(per_long) {
                let mut v = 0u64;
                let mut shift = 0u32;
                for &k in chunk {
                    v |= (k as u64) << shift;
                    shift += bits;
                }
                out.w_i64(v as i64);
            }
        }
    }
}

#[inline]
fn set_bit(mask: &mut [u8; 33], i: usize) {
    mask[i >> 3] |= 1u8 << (i & 7);
}

fn write_bitset_bytes<W: Writer + ?Sized>(out: &mut W, bytes: &[u8; 33]) {
    let mut len = bytes.len();
    while len > 0 && bytes[len - 1] == 0 {
        len -= 1;
    }
    out.w_varint(len as i32);
    out.w_slice(&bytes[..len]);
}

/// Light part (ClientboundLightUpdatePacketData) for `chunk.sections.len() + 2` light sections.
/// Index i is section y = (min_section_y - 1) + i: index 0 is below the world, last index above it.
pub fn write_light(chunk: &Chunk, out: &mut impl Writer) {
    write_light_with_sky(chunk, chunk.dim.has_skylight(), out);
}

/// Light part (ClientboundLightUpdatePacketData) with an explicit `has_sky` flag.
pub fn write_light_with_sky(chunk: &Chunk, has_sky: bool, out: &mut impl Writer) {
    const MAX_N: usize = 256 + 2;
    static FULL: [u8; 2048] = [0xFF; 2048];
    let n = (chunk.sections.len() + 2).min(MAX_N);

    let mut sky_mask = [0u8; 33];
    let mut block_mask = [0u8; 33];
    let mut empty_sky = [0u8; 33];
    let mut empty_block = [0u8; 33];
    let mut sky_arrays: [&[u8]; MAX_N] = [&[]; MAX_N];
    let mut block_arrays: [&[u8]; MAX_N] = [&[]; MAX_N];
    let mut sky_n = 0usize;
    let mut block_n = 0usize;

    let nonzero = |a: &&[u8]| a.chunks_exact(8).any(|c| u64::from_ne_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]) != 0);

    for i in 0..n {
        let inside = i > 0 && i < n - 1;
        let sec = if inside { chunk.sections.get(i - 1) } else { None };

        if has_sky {
            let sky: Option<&[u8]> = if i == n - 1 {
                Some(&FULL[..])
            } else if inside {
                sec.and_then(|s| s.sky.as_ref()).and_then(|a| {
                    if crate::chunk::is_full_sky_arc(a) {
                        Some(&a[..])
                    } else {
                        Some(&a[..]).filter(nonzero)
                    }
                })
            } else {
                None
            };
            match sky {
                Some(a) => {
                    set_bit(&mut sky_mask, i);
                    sky_arrays[sky_n] = a;
                    sky_n += 1;
                }
                None => set_bit(&mut empty_sky, i),
            }
        }

        let blk: Option<&[u8]> = if i == 0 {
            chunk.block_light_below.as_deref().map(|a| &a[..]).filter(nonzero)
        } else if i == n - 1 {
            chunk.block_light_above.as_deref().map(|a| &a[..]).filter(nonzero)
        } else {
            sec.and_then(|s| s.block_light.as_deref()).map(|a| &a[..]).filter(nonzero)
        };
        match blk {
            Some(a) => {
                set_bit(&mut block_mask, i);
                block_arrays[block_n] = a;
                block_n += 1;
            }
            None => set_bit(&mut empty_block, i),
        }
    }

    write_bitset_bytes(out, &sky_mask);
    write_bitset_bytes(out, &block_mask);
    write_bitset_bytes(out, &empty_sky);
    write_bitset_bytes(out, &empty_block);
    out.w_varint(sky_n as i32);
    for &a in &sky_arrays[..sky_n] {
        out.w_varint(2048);
        out.w_slice(a);
    }
    out.w_varint(block_n as i32);
    for &a in &block_arrays[..block_n] {
        out.w_varint(2048);
        out.w_slice(a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{Chunk, ChunkPos};
    use rine_protocol::buf::Reader;

    #[test]
    fn packet_header_and_stone_section() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("stone");
        let mut chunk = Chunk::new(ChunkPos::new(3, -5));
        chunk.sections[4].fill(stone);

        let mut out = BytesMut::new();
        encode_chunk_packet(&chunk, &mut out);

        let mut r = Reader::new(&out);
        assert_eq!(r.varint().unwrap(), 46);
        assert_eq!(r.i32().unwrap(), 3);
        assert_eq!(r.i32().unwrap(), -5);
    }

    #[test]
    fn single_value_section_layout() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("stone");
        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        chunk.sections[4].fill(stone);

        let mut out = Vec::new();
        write_section(&chunk.sections[4], &mut out);

        let mut expected = Vec::new();
        expected.w_i16(4096);
        expected.w_i16(0);
        expected.w_u8(0);
        expected.w_varint(stone as i32);
        expected.w_u8(0);
        expected.w_varint(0);
        assert_eq!(out, expected);
    }

    #[test]
    fn two_state_section_uses_4_bit_palette() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("stone");
        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        let s = &mut chunk.sections[0];
        for i in 0..2048 {
            s.set(i, stone);
        }

        let mut out = Vec::new();
        write_blocks(&chunk.sections[0], &mut out);
        // bits byte (4), palette size (2), palette in first-seen order (stone, then air), then 256 longs
        let mut expected = Vec::new();
        expected.w_u8(4);
        expected.w_varint(2);
        expected.w_varint(stone as i32);
        expected.w_varint(0);
        expected.extend(std::iter::repeat(0u8).take(256 * 8));
        assert_eq!(out.len(), expected.len());
        assert_eq!(&out[..out.len() - 256 * 8], &expected[..expected.len() - 256 * 8]);
    }

    #[test]
    fn light_section_mask_after_light_pass() {
        rine_data::init();
        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        crate::light::light_chunk(&mut chunk);
        let mut out: Vec<u8> = Vec::new();
        write_light(&chunk, &mut out);

        // Sky: only index 0 (below world) is empty, so bits 1..=25 are set in skyMask
        // (index 25 is the full open-sky section, indices 1..=24 are all-15 open air).
        // Block light is empty everywhere.
        let mut r = Reader::new(&out);
        let sky_len = r.varint().unwrap() as usize;
        let sky_mask = r.bytes(sky_len).unwrap().to_vec();
        assert_eq!(sky_mask, vec![0xFE, 0xFF, 0xFF, 0x03]);
        let block_len = r.varint().unwrap() as usize;
        assert_eq!(block_len, 0);
    }

    #[test]
    fn write_light_encodes_extreme_block_light_sections() {
        rine_data::init();
        let glow = rine_data::get().blocks.default_state("glowstone");
        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        chunk.set(8, crate::chunk::MIN_Y, 8, glow);
        chunk.set(8, crate::chunk::MAX_Y, 8, glow);
        crate::light::light_chunk(&mut chunk);

        let mut out: Vec<u8> = Vec::new();
        write_light(&chunk, &mut out);

        let mut r = Reader::new(&out);
        let sky_len = r.varint().unwrap() as usize;
        let _ = r.bytes(sky_len).unwrap();
        let block_len = r.varint().unwrap() as usize;
        assert!(block_len >= 4, "expected non-empty block_mask bitset");
        let block_bytes = r.bytes(block_len).unwrap();
        let mut block_mask = 0u64;
        for (idx, &b) in block_bytes.iter().enumerate() {
            block_mask |= u64::from(b) << (idx * 8);
        }
        // Overworld has 24 sections -> n = 26 light sections (0 = sy=-1, 25 = sy=24).
        assert_ne!(block_mask & (1u64 << 0), 0, "bit 0 (sy=-1) must be set for glowstone at Y=-64");
        assert_ne!(block_mask & (1u64 << 1), 0, "bit 1 (sy=0) must be set for glowstone at Y=-64");
        assert_ne!(block_mask & (1u64 << 24), 0, "bit 24 (sy=23) must be set for glowstone at Y=319");
        assert_ne!(block_mask & (1u64 << 25), 0, "bit 25 (sy=n_sec) must be set for glowstone at Y=319");
    }

    #[test]
    fn write_blocks_handles_5bit_8bit_and_global_palette() {
        rine_data::init();
        let mut sec_5 = Section::default();
        for i in 0..20 {
            sec_5.set(i, i as u16 + 1);
        }
        let mut out = Vec::new();
        write_blocks(&sec_5, &mut out);
        let mut r = Reader::new(&out);
        assert_eq!(r.u8().unwrap(), 5);
        assert_eq!(r.varint().unwrap(), 21);

        let mut sec_global = Section::default();
        for i in 0..300 {
            sec_global.set(i, i as u16 + 1);
        }
        out.clear();
        write_blocks(&sec_global, &mut out);
        assert_eq!(out[0], BLOCK_GLOBAL_BITS);
        assert_eq!(out.len(), 1 + 1024 * 8);
    }

    #[test]
    fn palette_scratch_matches_naive_and_wraps_generation() {
        let mut sc = PaletteScratch::new();
        let naive = |arr: &[u16; 4096]| -> Option<(Vec<u16>, [u8; 4096])> {
            let mut pal = Vec::new();
            let mut idx = [0u8; 4096];
            for (i, &st) in arr.iter().enumerate() {
                if let Some(p) = pal.iter().position(|&x| x == st) {
                    idx[i] = p as u8;
                } else {
                    if pal.len() == 256 {
                        return None;
                    }
                    idx[i] = pal.len() as u8;
                    pal.push(st);
                }
            }
            Some((pal, idx))
        };

        for distinct in [1usize, 16, 17, 256, 257] {
            let mut arr = [0u16; 4096];
            for (i, cell) in arr.iter_mut().enumerate() {
                *cell = ((i * 7) % distinct) as u16 + 3;
            }
            let mut pal = [0u16; 256];
            let got = sc.build(&arr, &mut pal).map(|n| (pal[..n].to_vec(), sc.indices));
            assert_eq!(got, naive(&arr), "mismatch for distinct={distinct}");
        }

        // Force u16 generation wraparound back through 0 -> 1 cleanly.
        sc.gen = u16::MAX - 1;
        for step in 0..3u16 {
            let mut arr = [0u16; 4096];
            for (i, cell) in arr.iter_mut().enumerate() {
                *cell = ((i % 19) as u16) + step * 100;
            }
            let mut pal = [0u16; 256];
            let got = sc.build(&arr, &mut pal).map(|n| (pal[..n].to_vec(), sc.indices));
            assert_eq!(got, naive(&arr), "wraparound mismatch at step={step}");
        }
    }

    #[test]
    fn chunk_packet_omits_chest_items_and_keeps_sign_nbt() {
        rine_data::init();
        let reg = rine_data::get().registries.find("minecraft:block_entity_type").unwrap();
        let chest_ty = reg.id("minecraft:chest").unwrap();
        let sign_ty = reg.id("minecraft:sign").unwrap();
        let mut chunk = Chunk::new(ChunkPos::new(0, 0));
        let secret = "SECRET_CHEST_ITEM_PAYLOAD_MUST_NOT_LEAK";
        let sign_msg = "VISIBLE_SIGN_TEXT_FOR_CLIENT";
        chunk.block_entities.push(crate::chunk::BlockEntity {
            x: 1,
            y: 64,
            z: 1,
            type_id: chest_ty,
            nbt: Some(rine_protocol::nbt::Tag::compound().with("Items", rine_protocol::nbt::Tag::String(secret.into()))),
        });
        chunk.block_entities.push(crate::chunk::BlockEntity {
            x: 2,
            y: 64,
            z: 2,
            type_id: sign_ty,
            nbt: Some(rine_protocol::nbt::Tag::compound().with("front_text", rine_protocol::nbt::Tag::String(sign_msg.into()))),
        });
        let mut out = BytesMut::new();
        encode_chunk_packet(&chunk, &mut out);
        assert!(
            !out.windows(secret.len()).any(|w| w == secret.as_bytes()),
            "chest NBT must not be serialized into chunk packets"
        );
        assert!(
            out.windows(sign_msg.len()).any(|w| w == sign_msg.as_bytes()),
            "sign update tag must still be serialized into chunk packets"
        );
    }

    #[test]
    fn write_light_encodes_48_section_tall_chunk_bitset() {
        rine_data::init();
        let glow = rine_data::get().blocks.default_state("glowstone");
        let mut chunk = Chunk::new_with_bounds(ChunkPos::new(0, 0), crate::dim::DimensionId::Overworld, -64, 48);
        chunk.set(8, chunk.max_y(), 8, glow);
        crate::light::light_chunk(&mut chunk);

        let mut pkt = BytesMut::new();
        encode_chunk_packet(&chunk, &mut pkt);
        assert!(!pkt.is_empty());

        let mut out: Vec<u8> = Vec::new();
        write_light(&chunk, &mut out);
        let mut r = Reader::new(&out);
        let sky_len = r.varint().unwrap() as usize;
        let _ = r.bytes(sky_len).unwrap();
        let block_len = r.varint().unwrap() as usize;
        assert!(block_len >= 7, "expected >= 7 bytes for 50-bit block_mask, got {block_len}");
        let block_bytes = r.bytes(block_len).unwrap();
        assert_ne!(block_bytes[48 >> 3] & (1u8 << (48 & 7)), 0, "bit 48 (section 47) must be set");
        assert_ne!(block_bytes[49 >> 3] & (1u8 << (49 & 7)), 0, "bit 49 (above-world) must be set");
    }
}

/// Per-type client update-tag rule mirroring vanilla 26.3 `BlockEntity.getUpdateTag()`.
/// The base class returns an empty `CompoundTag` (`None` here -> written as `TAG_End`),
/// so storage containers (`chest`, `barrel`, `shulker_box`, `hopper`, `furnace`, etc.)
/// never serialize their `Items` into chunk packets.
#[derive(Clone, Copy)]
enum UpdateTagRule {
    /// Vanilla `BlockEntity.getUpdateTag()` returns empty compound.
    Empty,
    /// Sends saved NBT except the listed server-only keys.
    SendExcept(&'static [&'static str]),
}

fn update_tag_rule(type_id: u32) -> UpdateTagRule {
    static TABLE: std::sync::OnceLock<Vec<UpdateTagRule>> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let Some(reg) = rine_data::get().registries.find("minecraft:block_entity_type") else { return Vec::new() };
        let mut v: Vec<UpdateTagRule> = vec![UpdateTagRule::Empty; reg.entries.len()];
        let rules: [(&str, &'static [&'static str]); 20] = [
            ("minecraft:banner", &[]),
            ("minecraft:beacon", &[]),
            ("minecraft:brushable_block", &["LootTable", "LootTableSeed"]),
            ("minecraft:campfire", &[]),
            ("minecraft:conduit", &[]),
            ("minecraft:copper_golem_statue", &[]),
            ("minecraft:creaking_heart", &[]),
            ("minecraft:decorated_pot", &[]),
            ("minecraft:jigsaw", &[]),
            ("minecraft:shelf", &[]),
            ("minecraft:sign", &[]),
            ("minecraft:hanging_sign", &[]),
            ("minecraft:skull", &[]),
            ("minecraft:mob_spawner", &["SpawnPotentials"]),
            ("minecraft:structure_block", &[]),
            ("minecraft:test_block", &[]),
            ("minecraft:test_instance_block", &[]),
            ("minecraft:end_gateway", &[]),
            ("minecraft:trial_spawner", &[]),
            ("minecraft:vault", &[]),
        ];
        for (name, hidden) in rules {
            if let Some(id) = reg.id(name) {
                v[id as usize] = UpdateTagRule::SendExcept(hidden);
            }
        }
        v
    });
    table.get(type_id as usize).copied().unwrap_or(UpdateTagRule::Empty)
}

fn write_update_tag<W: Writer + ?Sized>(be: &crate::chunk::BlockEntity, out: &mut W) {
    use rine_protocol::nbt::Tag;
    let hidden = match update_tag_rule(be.type_id) {
        UpdateTagRule::Empty => {
            out.w_u8(0);
            return;
        }
        UpdateTagRule::SendExcept(h) => h,
    };
    let Some(tag) = &be.nbt else {
        out.w_u8(0);
        return;
    };
    match tag {
        Tag::Compound(fields) if !hidden.is_empty() && fields.iter().any(|(k, _)| hidden.contains(&k.as_str())) => {
            let kept: Vec<(String, Tag)> = fields.iter().filter(|(k, _)| !hidden.contains(&k.as_str())).cloned().collect();
            if kept.is_empty() {
                out.w_u8(0);
            } else {
                Tag::Compound(kept).write_network(out);
            }
        }
        _ => tag.write_network(out),
    }
}
