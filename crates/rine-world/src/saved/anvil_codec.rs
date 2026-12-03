//! Vanilla 26.3 Anvil region compression codecs (GZip, Zlib/Deflate, None, and `lz4-java` LZ4Block).

use flate2::read::{GzDecoder, ZlibDecoder};
use flate2::write::{GzEncoder, ZlibEncoder};
use flate2::Compression;
use std::io::{Read, Write};

pub(super) const MAX_UNCOMPRESSED_NBT: usize = 16 * 1024 * 1024;
pub(super) const VER_GZIP: u8 = 1;
pub(super) const VER_ZLIB: u8 = 2;
pub(super) const VER_NONE: u8 = 3;
pub(super) const VER_LZ4: u8 = 4;

pub(super) const LZ4_BLOCK_MAGIC: &[u8; 8] = b"LZ4Block";
pub(super) const LZ4_METHOD_RAW: u8 = 0x10;
pub(super) const LZ4_METHOD_LZ4: u8 = 0x20;
const LZ4_HEADER_BYTES: usize = 21;

/// Vanilla 26.3 `RegionFileVersion` (`region-file-compression` in `server.properties`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RegionCompression {
    Gzip = VER_GZIP,
    Deflate = VER_ZLIB,
    None = VER_NONE,
    Lz4 = VER_LZ4,
}

impl RegionCompression {
    /// Parses `server.properties` `region-file-compression` (`RegionFileVersion.fromOptionName`).
    pub fn from_option_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "gzip" => Some(Self::Gzip),
            "deflate" => Some(Self::Deflate),
            "none" => Some(Self::None),
            "lz4" => Some(Self::Lz4),
            _ => None,
        }
    }

    #[inline]
    pub const fn version_byte(self) -> u8 {
        self as u8
    }

    #[inline]
    pub(super) fn from_u8(v: u8) -> Self {
        match v {
            VER_GZIP => Self::Gzip,
            VER_NONE => Self::None,
            VER_LZ4 => Self::Lz4,
            _ => Self::Deflate,
        }
    }
}

pub(super) fn compress_anvil(compression: RegionCompression, src: &[u8], dst: &mut Vec<u8>) -> std::io::Result<()> {
    match compression {
        RegionCompression::Gzip => {
            let mut enc = GzEncoder::new(dst, Compression::fast());
            enc.write_all(src)?;
            enc.finish()?;
        }
        RegionCompression::Deflate => {
            let mut enc = ZlibEncoder::new(dst, Compression::fast());
            enc.write_all(src)?;
            enc.finish()?;
        }
        RegionCompression::None => {
            dst.extend_from_slice(src);
        }
        RegionCompression::Lz4 => {
            compress_lz4_java(src, dst);
        }
    }
    Ok(())
}

/// Exact `xxHash32` (seed `0x9747_B28C`) masked to 28 bits for `net.jpountz.lz4.LZ4BlockOutputStream`.
fn xxhash32_lz4(data: &[u8]) -> u32 {
    const P1: u32 = 0x9E37_79B1;
    const P2: u32 = 0x85EB_CA77;
    const P3: u32 = 0xC2B2_AE3D;
    const P4: u32 = 0x27D4_EB2F;
    const P5: u32 = 0x1656_67B1;
    const SEED: u32 = 0x9747_B28C;
    let len = data.len();
    let mut i = 0usize;
    let mut h: u32;
    if len >= 16 {
        let mut v1 = SEED.wrapping_add(P1).wrapping_add(P2);
        let mut v2 = SEED.wrapping_add(P2);
        let mut v3 = SEED;
        let mut v4 = SEED.wrapping_sub(P1);
        while i + 16 <= len {
            for (v, off) in [(&mut v1, 0), (&mut v2, 4), (&mut v3, 8), (&mut v4, 12)] {
                let k = u32::from_le_bytes([data[i + off], data[i + off + 1], data[i + off + 2], data[i + off + 3]]);
                *v = v.wrapping_add(k.wrapping_mul(P2)).rotate_left(13).wrapping_mul(P1);
            }
            i += 16;
        }
        h = v1.rotate_left(1).wrapping_add(v2.rotate_left(7)).wrapping_add(v3.rotate_left(12)).wrapping_add(v4.rotate_left(18));
    } else {
        h = SEED.wrapping_add(P5);
    }
    h = h.wrapping_add(len as u32);
    while i + 4 <= len {
        let k = u32::from_le_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]);
        h = h.wrapping_add(k.wrapping_mul(P3)).rotate_left(17).wrapping_mul(P4);
        i += 4;
    }
    while i < len {
        h = h.wrapping_add((data[i] as u32).wrapping_mul(P5)).rotate_left(11).wrapping_mul(P1);
        i += 1;
    }
    h ^= h >> 15;
    h = h.wrapping_mul(P2);
    h ^= h >> 13;
    h = h.wrapping_mul(P3);
    h ^= h >> 16;
    h & 0x0FFF_FFFF
}

/// Encodes `net.jpountz.lz4.LZ4BlockOutputStream` 64 KiB framed stream (Vanilla `RegionFileVersion.VERSION_LZ4`).
fn compress_lz4_java(src: &[u8], dst: &mut Vec<u8>) {
    const BLOCK_SIZE: usize = 65_536;
    const LEVEL_64K: u8 = 0x06;
    let mut pos = 0usize;
    while pos < src.len() {
        let end = (pos + BLOCK_SIZE).min(src.len());
        let chunk = &src[pos..end];
        let compressed = lz4_flex::block::compress(chunk);
        let (method, payload): (u8, &[u8]) = if compressed.len() < chunk.len() {
            (LZ4_METHOD_LZ4, &compressed)
        } else {
            (LZ4_METHOD_RAW, chunk)
        };
        let checksum = xxhash32_lz4(chunk);
        dst.extend_from_slice(LZ4_BLOCK_MAGIC);
        dst.push(method | LEVEL_64K);
        dst.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        dst.extend_from_slice(&(chunk.len() as u32).to_le_bytes());
        dst.extend_from_slice(&checksum.to_le_bytes());
        dst.extend_from_slice(payload);
        pos = end;
    }
    dst.extend_from_slice(LZ4_BLOCK_MAGIC);
    dst.push(LZ4_METHOD_RAW | LEVEL_64K);
    dst.extend_from_slice(&0u32.to_le_bytes());
    dst.extend_from_slice(&0u32.to_le_bytes());
    dst.extend_from_slice(&0u32.to_le_bytes());
}

pub(super) fn decompress_anvil(ver: u8, src: &[u8], dst: &mut Vec<u8>) -> bool {
    match ver {
        VER_GZIP => {
            let mut dec = GzDecoder::new(src).take(MAX_UNCOMPRESSED_NBT as u64 + 1);
            dec.read_to_end(dst).is_ok() && dst.len() <= MAX_UNCOMPRESSED_NBT
        }
        VER_ZLIB => {
            let mut dec = ZlibDecoder::new(src).take(MAX_UNCOMPRESSED_NBT as u64 + 1);
            dec.read_to_end(dst).is_ok() && dst.len() <= MAX_UNCOMPRESSED_NBT
        }
        VER_NONE => {
            if src.len() > MAX_UNCOMPRESSED_NBT {
                return false;
            }
            dst.extend_from_slice(src);
            true
        }
        VER_LZ4 => decompress_lz4_java(src, dst),
        _ => false,
    }
}

/// Decompresses `net.jpountz.lz4.LZ4BlockInputStream` frames.
fn decompress_lz4_java(src: &[u8], dst: &mut Vec<u8>) -> bool {
    let mut cur = 0usize;
    while cur < src.len() {
        if cur + LZ4_HEADER_BYTES > src.len() || &src[cur..cur + 8] != LZ4_BLOCK_MAGIC {
            return false;
        }
        let token = src[cur + 8];
        let method = token & 0xF0;
        let comp_len = u32::from_le_bytes([src[cur + 9], src[cur + 10], src[cur + 11], src[cur + 12]]) as usize;
        let decomp_len = u32::from_le_bytes([src[cur + 13], src[cur + 14], src[cur + 15], src[cur + 16]]) as usize;
        cur += LZ4_HEADER_BYTES;
        if decomp_len == 0 && comp_len == 0 {
            break;
        }
        if cur.checked_add(comp_len).is_none_or(|e| e > src.len()) {
            return false;
        }
        if dst.len().checked_add(decomp_len).is_none_or(|e| e > MAX_UNCOMPRESSED_NBT) {
            return false;
        }
        match method {
            LZ4_METHOD_RAW => {
                if comp_len != decomp_len {
                    return false;
                }
                dst.extend_from_slice(&src[cur..cur + comp_len]);
            }
            LZ4_METHOD_LZ4 => {
                let old_len = dst.len();
                dst.resize(old_len + decomp_len, 0);
                let Ok(n) = lz4_flex::block::decompress_into(&src[cur..cur + comp_len], &mut dst[old_len..]) else {
                    return false;
                };
                if n != decomp_len {
                    return false;
                }
            }
            _ => return false,
        }
        cur += comp_len;
    }
    !dst.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn region_compression_roundtrips_all_four_codecs() {
        let mut payload = Vec::with_capacity(80_000);
        for i in 0..80_000usize {
            payload.push(((i / 17) ^ (i & 7)) as u8);
        }
        for (name, codec) in [
            ("gzip", RegionCompression::Gzip),
            ("deflate", RegionCompression::Deflate),
            ("none", RegionCompression::None),
            ("lz4", RegionCompression::Lz4),
        ] {
            assert_eq!(RegionCompression::from_option_name(name), Some(codec));
            let mut enc = Vec::new();
            compress_anvil(codec, &payload, &mut enc).unwrap();
            let mut dec = Vec::new();
            assert!(decompress_anvil(codec.version_byte(), &enc, &mut dec), "codec {name} failed");
            assert_eq!(dec, payload, "codec {name} mismatch");
        }
    }
}
