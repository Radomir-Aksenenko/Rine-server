//! Minimal network-NBT writer (nameless root, used by protocol >= 764) and a
//! small owned tree for building compound values. Strings use Java modified
//! UTF-8; for BMP text without NUL this equals standard UTF-8, and we encode
//! supplementary characters as surrogate pairs to stay exact.

use crate::buf::Writer;

pub const END: u8 = 0;
pub const BYTE: u8 = 1;
pub const SHORT: u8 = 2;
pub const INT: u8 = 3;
pub const LONG: u8 = 4;
pub const FLOAT: u8 = 5;
pub const DOUBLE: u8 = 6;
pub const BYTE_ARRAY: u8 = 7;
pub const STRING: u8 = 8;
pub const LIST: u8 = 9;
pub const COMPOUND: u8 = 10;
pub const INT_ARRAY: u8 = 11;
pub const LONG_ARRAY: u8 = 12;

#[derive(Debug, Clone, PartialEq)]
pub enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(Vec<Tag>),
    Compound(Vec<(String, Tag)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Tag {
    pub fn id(&self) -> u8 {
        match self {
            Tag::Byte(_) => BYTE,
            Tag::Short(_) => SHORT,
            Tag::Int(_) => INT,
            Tag::Long(_) => LONG,
            Tag::Float(_) => FLOAT,
            Tag::Double(_) => DOUBLE,
            Tag::ByteArray(_) => BYTE_ARRAY,
            Tag::String(_) => STRING,
            Tag::List(_) => LIST,
            Tag::Compound(_) => COMPOUND,
            Tag::IntArray(_) => INT_ARRAY,
            Tag::LongArray(_) => LONG_ARRAY,
        }
    }

    pub fn compound() -> Self {
        Tag::Compound(Vec::new())
    }

    pub fn with(mut self, k: &str, v: Tag) -> Self {
        if let Tag::Compound(ref mut c) = self {
            c.push((k.to_string(), v));
        }
        self
    }

    pub fn get(&self, k: &str) -> Option<&Tag> {
        match self {
            Tag::Compound(c) => c.iter().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }

    /// Network form: type id + payload, no root name.
    pub fn write_network<W: Writer + ?Sized>(&self, w: &mut W) {
        w.w_u8(self.id());
        self.write_payload(w);
    }

    /// Disk form: type id + empty-or-given name + payload.
    pub fn write_named<W: Writer + ?Sized>(&self, w: &mut W, name: &str) {
        w.w_u8(self.id());
        write_mutf8(w, name);
        self.write_payload(w);
    }

    pub fn write_payload<W: Writer + ?Sized>(&self, w: &mut W) {
        self.payload_to(w, false)
    }

    /// Disk form of the payload: compound entries in the iteration order of
    /// the Java `HashMap` behind `CompoundTag`, so files match vanilla bytes.
    pub fn write_payload_disk<W: Writer + ?Sized>(&self, w: &mut W) {
        self.payload_to(w, true)
    }

    fn payload_to<W: Writer + ?Sized>(&self, w: &mut W, disk: bool) {
        match self {
            Tag::Byte(v) => w.w_i8(*v),
            Tag::Short(v) => w.w_i16(*v),
            Tag::Int(v) => w.w_i32(*v),
            Tag::Long(v) => w.w_i64(*v),
            Tag::Float(v) => w.w_f32(*v),
            Tag::Double(v) => w.w_f64(*v),
            Tag::ByteArray(v) => {
                w.w_i32(v.len() as i32);
                // SAFETY: i8 and u8 have identical layout and alignment 1.
                w.w_slice(unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len()) });
            }
            Tag::String(s) => write_mutf8(w, s),
            Tag::List(l) => {
                // `ListTag.identifyRawElementType`: mixed lists are written
                // as compounds, wrapping elements as {"": tag}
                // (`wrapIfNeeded`)
                let first = l.first().map(|t| t.id()).unwrap_or(END);
                let ty = if l.iter().all(|t| t.id() == first) { first } else { COMPOUND };
                w.w_u8(ty);
                w.w_i32(l.len() as i32);
                for t in l {
                    let wrapper = matches!(t, Tag::Compound(c) if c.len() == 1 && c[0].0.is_empty());
                    if ty == COMPOUND && (!matches!(t, Tag::Compound(_)) || wrapper) {
                        w.w_u8(t.id());
                        write_mutf8(w, "");
                        t.payload_to(w, disk);
                        w.w_u8(END);
                    } else {
                        t.payload_to(w, disk);
                    }
                }
            }
            Tag::Compound(c) => {
                let mut put = |k: &str, v: &Tag| {
                    w.w_u8(v.id());
                    write_mutf8(w, k);
                    v.payload_to(w, disk);
                };
                if disk && c.len() > 1 {
                    if c.len() <= 32 {
                        let mut cap = 16usize;
                        while c.len() * 4 > cap * 3 {
                            cap *= 2;
                        }
                        let mask = cap - 1;
                        let mut ord = [(0usize, 0usize); 32];
                        let n = c.len();
                        for (i, (k, _)) in c.iter().enumerate() {
                            ord[i] = (java_bucket(java_string_hash(k), mask), i);
                        }
                        ord[..n].sort_by_key(|&(b, _)| b);
                        for &(_, i) in &ord[..n] {
                            put(&c[i].0, &c[i].1);
                        }
                    } else {
                        for i in java_hash_order(c) {
                            put(&c[i].0, &c[i].1);
                        }
                    }
                } else {
                    for (k, v) in c {
                        put(k, v);
                    }
                }
                w.w_u8(END);
            }
            Tag::IntArray(v) => {
                w.w_i32(v.len() as i32);
                let mut buf = [0u8; 512];
                for chunk in v.chunks(128) {
                    for (dst, &x) in buf.chunks_exact_mut(4).zip(chunk) {
                        dst.copy_from_slice(&x.to_be_bytes());
                    }
                    w.w_slice(&buf[..chunk.len() * 4]);
                }
            }
            Tag::LongArray(v) => {
                w.w_i32(v.len() as i32);
                let mut buf = [0u8; 512];
                for chunk in v.chunks(64) {
                    for (dst, &x) in buf.chunks_exact_mut(8).zip(chunk) {
                        dst.copy_from_slice(&x.to_be_bytes());
                    }
                    w.w_slice(&buf[..chunk.len() * 8]);
                }
            }
        }
    }
}

/// Writes `s` as Java Modified UTF-8 with a `u16` byte-length prefix,
/// rejecting strings whose encoded byte length exceeds `u16::MAX` (65535).
pub fn try_write_mutf8<W: Writer + ?Sized>(w: &mut W, s: &str) -> Result<(), crate::buf::ProtoError> {
    // MUTF-8 byte length is always >= UTF-8 byte length.
    if s.len() > u16::MAX as usize {
        return Err(crate::buf::ProtoError::StringTooLong(s.len()));
    }
    let bytes = s.as_bytes();
    if bytes.iter().all(|&b| b != 0 && b < 0x80) {
        w.w_u16(bytes.len() as u16);
        w.w_slice(bytes);
        return Ok(());
    }
    let fast = !bytes.contains(&0) && !s.chars().any(|c| (c as u32) > 0xFFFF);
    if fast {
        w.w_u16(bytes.len() as u16);
        w.w_slice(bytes);
        return Ok(());
    }
    let mut out = Vec::with_capacity(s.len() + 8);
    for u in s.encode_utf16() {
        match u {
            0x0001..=0x007F => out.push(u as u8),
            0x0000 | 0x0080..=0x07FF => {
                out.push(0xC0 | ((u >> 6) & 0x1F) as u8);
                out.push(0x80 | (u & 0x3F) as u8);
            }
            _ => {
                out.push(0xE0 | ((u >> 12) & 0x0F) as u8);
                out.push(0x80 | ((u >> 6) & 0x3F) as u8);
                out.push(0x80 | (u & 0x3F) as u8);
            }
        }
    }
    if out.len() > u16::MAX as usize {
        return Err(crate::buf::ProtoError::StringTooLong(out.len()));
    }
    w.w_u16(out.len() as u16);
    w.w_slice(&out);
    Ok(())
}

/// Writes `s` as Java Modified UTF-8 with a `u16` byte-length prefix.
/// Matches vanilla `NbtIo.StringFallbackDataOutput`: if the encoded length
/// exceeds 65535 bytes, writes an empty string instead of corrupting the stream.
pub fn write_mutf8<W: Writer + ?Sized>(w: &mut W, s: &str) {
    if try_write_mutf8(w, s).is_err() {
        w.w_u16(0);
    }
}

#[inline]
fn java_string_hash(k: &str) -> u32 {
    let mut h = 0i32;
    if k.is_ascii() {
        for &b in k.as_bytes() {
            h = h.wrapping_mul(31).wrapping_add(b as i32);
        }
    } else {
        for u in k.encode_utf16() {
            h = h.wrapping_mul(31).wrapping_add(u as i32);
        }
    }
    h as u32
}

#[inline]
fn java_bucket(hash: u32, mask: usize) -> usize {
    ((hash ^ (hash >> 16)) as usize) & mask
}

/// Iteration order of a `CompoundTag` (a Java `HashMap` filled one key at a
/// time): by bucket of `String.hashCode` in the table the map grew to, keys
/// of one bucket in insertion order.
pub fn java_hash_order(c: &[(String, Tag)]) -> Vec<usize> {
    let mut cap: usize = 16;
    while c.len() * 4 > cap * 3 {
        cap *= 2;
    }
    let mask = cap - 1;
    let mut pairs: Vec<(usize, usize)> = c
        .iter()
        .enumerate()
        .map(|(i, (k, _))| (java_bucket(java_string_hash(k), mask), i))
        .collect();
    pairs.sort_by_key(|&(b, _)| b);
    pairs.into_iter().map(|(_, i)| i).collect()
}

/// `NbtAccounter`: byte quota and nesting limit applied while reading, with
/// the per-tag sizes vanilla charges. Bounds what a hostile packet or file can
/// make us allocate.
pub struct Accounter {
    quota: u64,
    usage: u64,
    depth: u32,
    max_depth: u32,
}

impl Accounter {
    pub const MAX_DEPTH: u32 = 512;
    /// `NbtAccounter.DEFAULT_NBT_QUOTA` (network NBT).
    pub const DEFAULT_QUOTA: u64 = 2_097_152;
    /// `NbtAccounter.UNCOMPRESSED_NBT_QUOTA`.
    pub const UNCOMPRESSED_QUOTA: u64 = 104_857_600;

    pub fn new(quota: u64) -> Self {
        Self::with_limits(quota, Self::MAX_DEPTH)
    }
    pub fn with_limits(quota: u64, max_depth: u32) -> Self {
        Self { quota, usage: 0, depth: 0, max_depth }
    }
    pub fn default_quota() -> Self {
        Self::new(Self::DEFAULT_QUOTA)
    }
    pub fn unlimited() -> Self {
        Self::new(u64::MAX)
    }
    pub fn usage(&self) -> u64 {
        self.usage
    }
    fn account(&mut self, size: u64) -> Result<(), crate::buf::ProtoError> {
        match self.usage.checked_add(size) {
            Some(u) if u <= self.quota => {
                self.usage = u;
                Ok(())
            }
            _ => Err(crate::buf::ProtoError::Invalid("nbt tag too big")),
        }
    }
    fn push(&mut self) -> Result<(), crate::buf::ProtoError> {
        if self.depth >= self.max_depth {
            return Err(crate::buf::ProtoError::Invalid("nbt too deep"));
        }
        self.depth += 1;
        Ok(())
    }
    fn pop(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }
}

/// Reader for NBT (network or disk), with `NbtAccounter` limits.
pub mod read {
    use super::*;
    use crate::buf::{ProtoError, Reader};

    /// `FriendlyByteBuf.readNbt`: nameless root, default 2 MiB quota.
    pub fn read_network(r: &mut Reader) -> Result<Option<Tag>, ProtoError> {
        read_network_with(r, &mut Accounter::default_quota())
    }

    pub fn read_network_with(r: &mut Reader, acc: &mut Accounter) -> Result<Option<Tag>, ProtoError> {
        let ty = r.u8()?;
        if ty == END {
            return Ok(None);
        }
        Ok(Some(payload(r, ty, acc)?))
    }

    /// Named root (disk form), unlimited heap like `NbtIo.read(DataInput)`.
    pub fn read_named(r: &mut Reader) -> Result<Option<(String, Tag)>, ProtoError> {
        read_named_with(r, &mut Accounter::unlimited())
    }

    pub fn read_named_with(r: &mut Reader, acc: &mut Accounter) -> Result<Option<(String, Tag)>, ProtoError> {
        let ty = r.u8()?;
        if ty == END {
            return Ok(None);
        }
        let name = mutf8(r)?;
        Ok(Some((name, payload(r, ty, acc)?)))
    }

    fn mutf8(r: &mut Reader) -> Result<String, ProtoError> {
        let len = r.u16()? as usize;
        let b = r.bytes(len)?;
        if b.is_ascii() {
            // SAFETY: ASCII bytes are valid UTF-8 and contain no 0xC0 0x80 or 0xED bytes.
            return Ok(unsafe { std::str::from_utf8_unchecked(b) }.to_owned());
        }
        if let Ok(s) = std::str::from_utf8(b) {
            if !b.windows(2).any(|w| w == [0xC0, 0x80]) && !b.contains(&0xED) {
                return Ok(s.to_string());
            }
        }
        // decode modified utf-8 via utf16
        let mut units = Vec::with_capacity(len);
        let mut i = 0;
        while i < b.len() {
            let c = b[i] as u16;
            if c < 0x80 {
                units.push(c);
                i += 1;
            } else if c & 0xE0 == 0xC0 && i + 1 < b.len() {
                units.push(((c & 0x1F) << 6) | (b[i + 1] as u16 & 0x3F));
                i += 2;
            } else if i + 2 < b.len() {
                units.push(((c & 0x0F) << 12) | ((b[i + 1] as u16 & 0x3F) << 6) | (b[i + 2] as u16 & 0x3F));
                i += 3;
            } else {
                return Err(ProtoError::Utf8);
            }
        }
        Ok(String::from_utf16_lossy(&units))
    }

    /// Java `String.length()` (UTF-16 units) for the accounter.
    fn jlen(s: &str) -> u64 {
        if s.is_ascii() {
            s.len() as u64
        } else {
            s.encode_utf16().count() as u64
        }
    }

    /// Array length, refusing negative counts and counts the input cannot hold,
    /// so a forged length never turns into a giant allocation.
    fn count(r: &mut Reader, elem: usize) -> Result<usize, ProtoError> {
        let n = r.i32()?;
        if n < 0 {
            return Err(ProtoError::Invalid("nbt negative length"));
        }
        let n = n as usize;
        if n > r.remaining() / elem {
            return Err(ProtoError::Invalid("nbt length past end"));
        }
        Ok(n)
    }

    fn payload(r: &mut Reader, ty: u8, acc: &mut Accounter) -> Result<Tag, ProtoError> {
        Ok(match ty {
            BYTE => {
                acc.account(9)?;
                Tag::Byte(r.i8()?)
            }
            SHORT => {
                acc.account(10)?;
                Tag::Short(r.i16()?)
            }
            INT => {
                acc.account(12)?;
                Tag::Int(r.i32()?)
            }
            LONG => {
                acc.account(16)?;
                Tag::Long(r.i64()?)
            }
            FLOAT => {
                acc.account(12)?;
                Tag::Float(r.f32()?)
            }
            DOUBLE => {
                acc.account(16)?;
                Tag::Double(r.f64()?)
            }
            BYTE_ARRAY => {
                acc.account(24)?;
                let n = count(r, 1)?;
                acc.account(n as u64)?;
                Tag::ByteArray(r.bytes(n)?.iter().map(|b| *b as i8).collect())
            }
            STRING => {
                acc.account(36)?;
                let s = mutf8(r)?;
                acc.account(2 * jlen(&s))?;
                Tag::String(s)
            }
            LIST => {
                acc.push()?;
                let out = list(r, acc);
                acc.pop();
                out?
            }
            COMPOUND => {
                acc.push()?;
                let out = compound(r, acc);
                acc.pop();
                out?
            }
            INT_ARRAY => {
                acc.account(24)?;
                let n = count(r, 4)?;
                acc.account(4 * n as u64)?;
                let bytes = r.bytes(n * 4)?;
                let v = bytes
                    .chunks_exact(4)
                    .map(|c| i32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                    .collect();
                Tag::IntArray(v)
            }
            LONG_ARRAY => {
                acc.account(24)?;
                let n = count(r, 8)?;
                acc.account(8 * n as u64)?;
                let bytes = r.bytes(n * 8)?;
                let v = bytes
                    .chunks_exact(8)
                    .map(|c| i64::from_be_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
                    .collect();
                Tag::LongArray(v)
            }
            _ => return Err(ProtoError::Invalid("nbt tag type")),
        })
    }

    /// `ListTag.loadList`: elements of a compound list written as `{"": tag}`
    /// are unwrapped again (`addAndUnwrap`).
    fn list(r: &mut Reader, acc: &mut Accounter) -> Result<Tag, ProtoError> {
        acc.account(36)?;
        let et = r.u8()?;
        let n = r.i32()?;
        if n < 0 {
            return Err(ProtoError::Invalid("nbt negative list length"));
        }
        let n = n as usize;
        if et == END && n > 0 {
            return Err(ProtoError::Invalid("nbt list without type"));
        }
        acc.account(4 * n as u64)?;
        // every element takes at least one input byte
        if n > r.remaining() {
            return Err(ProtoError::Invalid("nbt length past end"));
        }
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(match payload(r, et, acc)? {
                Tag::Compound(mut c) if c.len() == 1 && c[0].0.is_empty() => match c.pop() {
                    Some((_, inner)) => inner,
                    None => Tag::Compound(c),
                },
                t => t,
            });
        }
        Ok(Tag::List(v))
    }

    /// `CompoundTag.loadCompound`: a repeated key replaces the earlier value
    /// in place (`HashMap.put`) and is charged once.
    fn compound(r: &mut Reader, acc: &mut Accounter) -> Result<Tag, ProtoError> {
        acc.account(48)?;
        let mut c: Vec<(String, Tag)> = Vec::new();
        loop {
            let t = r.u8()?;
            if t == END {
                break;
            }
            let k = mutf8(r)?;
            acc.account(28 + 2 * jlen(&k))?;
            let v = payload(r, t, acc)?;
            match c.iter_mut().find(|(n, _)| *n == k) {
                Some(slot) => slot.1 = v,
                None => {
                    acc.account(36)?;
                    c.push((k, v));
                }
            }
        }
        Ok(Tag::Compound(c))
    }
}

/// `NbtIo`: whole files. The root is a compound with an empty name.
pub mod io {
    use super::*;
    use crate::buf::{ProtoError, Reader};
    use std::io::{Read, Write};

    /// `NbtIo.write(CompoundTag, DataOutput)`, uncompressed.
    pub fn write(root: &Tag) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::with_capacity(256);
        out.w_u8(root.id());
        write_mutf8(&mut out, "");
        root.write_payload_disk(&mut out);
        out
    }

    /// `NbtIo.writeCompressed`: gzip around `write`.
    pub fn write_compressed(root: &Tag) -> std::io::Result<Vec<u8>> {
        let raw = write(root);
        let mut gz = flate2::write::GzEncoder::new(Vec::with_capacity(raw.len() / 2 + 64), flate2::Compression::default());
        gz.write_all(&raw)?;
        gz.finish()
    }

    /// `NbtIo.read(DataInput)`: the root must be a compound.
    pub fn read(bytes: &[u8], acc: &mut Accounter) -> Result<Tag, ProtoError> {
        let mut r = Reader::new(bytes);
        match read::read_named_with(&mut r, acc)? {
            Some((_, t @ Tag::Compound(_))) => Ok(t),
            _ => Err(ProtoError::Invalid("root tag must be a named compound tag")),
        }
    }

    /// `NbtIo.readCompressed` (vanilla passes `NbtAccounter.unlimitedHeap()`
    /// for player and level data). Bounds decompression before reading into RAM.
    pub fn read_compressed(bytes: &[u8], acc: &mut Accounter) -> Result<Tag, ProtoError> {
        let max_bytes: u64 = if acc.quota == u64::MAX {
            Accounter::UNCOMPRESSED_QUOTA
        } else {
            let rem = acc.quota.saturating_sub(acc.usage);
            // Allow 1.5x headroom for 3-byte MUTF-8 vs 2-byte UTF-16 accounting.
            rem.saturating_add(rem / 2).saturating_add(64)
        };
        let init_cap = bytes.len().saturating_mul(4).min(max_bytes.min(1024 * 1024) as usize);
        let mut raw = Vec::with_capacity(init_cap);
        flate2::read::MultiGzDecoder::new(bytes)
            .take(max_bytes.saturating_add(1))
            .read_to_end(&mut raw)
            .map_err(|_| ProtoError::Invalid("nbt gzip"))?;
        if raw.len() as u64 > max_bytes {
            return Err(ProtoError::Invalid("nbt tag too big"));
        }
        read(&raw, acc)
    }

    /// Write to `path` safely: temp file next to it, then rename over the old one.
    pub fn write_file_compressed(path: &std::path::Path, root: &Tag) -> std::io::Result<()> {
        let data = write_compressed(root)?;
        let tmp = path.with_extension("dat_tmp");
        std::fs::write(&tmp, &data)?;
        std::fs::rename(&tmp, path)
    }

    pub fn read_file_compressed(path: &std::path::Path) -> std::io::Result<Tag> {
        let bytes = std::fs::read(path)?;
        read_compressed(&bytes, &mut Accounter::unlimited()).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{e:?}")))
    }
}

/// Typed access with the leniency of `CompoundTag.get*Or` / `TagValueInput`:
/// any numeric tag converts with `NumericTag` rules (floats floor to ints,
/// wider ints wrap), anything else gives the default.
impl Tag {
    pub fn get_mut(&mut self, k: &str) -> Option<&mut Tag> {
        match self {
            Tag::Compound(c) => c.iter_mut().find(|(n, _)| n == k).map(|(_, v)| v),
            _ => None,
        }
    }

    /// `CompoundTag.put`: replace in place, or append.
    pub fn put(&mut self, k: &str, v: Tag) {
        if let Tag::Compound(c) = self {
            match c.iter_mut().find(|(n, _)| n == k) {
                Some(slot) => slot.1 = v,
                None => c.push((k.to_string(), v)),
            }
        }
    }

    pub fn remove(&mut self, k: &str) -> Option<Tag> {
        match self {
            Tag::Compound(c) => c.iter().position(|(n, _)| n == k).map(|i| c.remove(i).1),
            _ => None,
        }
    }

    pub fn is_numeric(&self) -> bool {
        matches!(self, Tag::Byte(_) | Tag::Short(_) | Tag::Int(_) | Tag::Long(_) | Tag::Float(_) | Tag::Double(_))
    }

    /// `NumericTag.intValue`.
    pub fn as_int(&self) -> Option<i32> {
        Some(match *self {
            Tag::Byte(v) => v as i32,
            Tag::Short(v) => v as i32,
            Tag::Int(v) => v,
            Tag::Long(v) => v as i32,
            Tag::Float(v) => floor_i32(v as f64),
            Tag::Double(v) => floor_i32(v),
            _ => return None,
        })
    }
    /// `NumericTag.longValue`: floats truncate (`(long) value`), doubles floor.
    pub fn as_long(&self) -> Option<i64> {
        Some(match *self {
            Tag::Byte(v) => v as i64,
            Tag::Short(v) => v as i64,
            Tag::Int(v) => v as i64,
            Tag::Long(v) => v,
            Tag::Float(v) => v as i64,
            Tag::Double(v) => v.floor() as i64,
            _ => return None,
        })
    }
    /// `NumericTag.shortValue`: ints wrap, floats floor then wrap.
    pub fn as_short(&self) -> Option<i16> {
        self.as_int_bits().map(|v| v as i16)
    }
    /// `NumericTag.byteValue`.
    pub fn as_byte(&self) -> Option<i8> {
        self.as_int_bits().map(|v| v as i8)
    }
    fn as_int_bits(&self) -> Option<i64> {
        Some(match *self {
            Tag::Long(v) => v,
            _ => self.as_int()? as i64,
        })
    }
    pub fn as_float(&self) -> Option<f32> {
        self.as_double().map(|v| match *self {
            Tag::Float(f) => f,
            _ => v as f32,
        })
    }
    pub fn as_double(&self) -> Option<f64> {
        Some(match *self {
            Tag::Byte(v) => v as f64,
            Tag::Short(v) => v as f64,
            Tag::Int(v) => v as f64,
            Tag::Long(v) => v as f64,
            Tag::Float(v) => v as f64,
            Tag::Double(v) => v,
            _ => return None,
        })
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Tag::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_list(&self) -> &[Tag] {
        match self {
            Tag::List(l) => l,
            _ => &[],
        }
    }
    pub fn entries(&self) -> &[(String, Tag)] {
        match self {
            Tag::Compound(c) => c,
            _ => &[],
        }
    }

    pub fn get_int(&self, k: &str) -> Option<i32> {
        self.get(k).and_then(Tag::as_int)
    }
    pub fn get_int_or(&self, k: &str, d: i32) -> i32 {
        self.get_int(k).unwrap_or(d)
    }
    pub fn get_long_or(&self, k: &str, d: i64) -> i64 {
        self.get(k).and_then(Tag::as_long).unwrap_or(d)
    }
    pub fn get_short_or(&self, k: &str, d: i16) -> i16 {
        self.get(k).and_then(Tag::as_short).unwrap_or(d)
    }
    pub fn get_byte_or(&self, k: &str, d: i8) -> i8 {
        self.get(k).and_then(Tag::as_byte).unwrap_or(d)
    }
    /// `getBooleanOr`: `getByteOr(name, default) != 0`.
    pub fn get_bool_or(&self, k: &str, d: bool) -> bool {
        self.get_byte_or(k, d as i8) != 0
    }
    pub fn get_float_or(&self, k: &str, d: f32) -> f32 {
        self.get(k).and_then(Tag::as_float).unwrap_or(d)
    }
    pub fn get_double_or(&self, k: &str, d: f64) -> f64 {
        self.get(k).and_then(Tag::as_double).unwrap_or(d)
    }
    pub fn get_str(&self, k: &str) -> Option<&str> {
        self.get(k).and_then(Tag::as_str)
    }
    pub fn get_list(&self, k: &str) -> &[Tag] {
        self.get(k).map(Tag::as_list).unwrap_or(&[])
    }
    pub fn get_compound(&self, k: &str) -> Option<&Tag> {
        self.get(k).filter(|t| matches!(t, Tag::Compound(_)))
    }

    /// A list of exactly `N` numbers read as doubles (`Pos`, `Motion`).
    pub fn get_doubles<const N: usize>(&self, k: &str) -> Option<[f64; N]> {
        let l = self.get_list(k);
        if l.len() != N {
            return None;
        }
        let mut out = [0.0; N];
        for (o, t) in out.iter_mut().zip(l) {
            *o = t.as_double()?;
        }
        Some(out)
    }
    pub fn get_floats<const N: usize>(&self, k: &str) -> Option<[f32; N]> {
        let l = self.get_list(k);
        if l.len() != N {
            return None;
        }
        let mut out = [0.0; N];
        for (o, t) in out.iter_mut().zip(l) {
            *o = t.as_float()?;
        }
        Some(out)
    }

    /// `UUIDUtil.CODEC` field.
    pub fn get_uuid(&self, k: &str) -> Option<uuid::Uuid> {
        self.get(k).and_then(uuid_from_tag)
    }

    pub fn doubles(v: &[f64]) -> Tag {
        Tag::List(v.iter().map(|x| Tag::Double(*x)).collect())
    }
    pub fn floats(v: &[f32]) -> Tag {
        Tag::List(v.iter().map(|x| Tag::Float(*x)).collect())
    }
    pub fn bool(v: bool) -> Tag {
        Tag::Byte(v as i8)
    }
}

/// `Mth.floor` as used by the float-to-int conversions (Java `(int)` saturates).
fn floor_i32(v: f64) -> i32 {
    let f = v.floor();
    if f.is_nan() {
        0
    } else if f >= i32::MAX as f64 {
        i32::MAX
    } else if f <= i32::MIN as f64 {
        i32::MIN
    } else {
        f as i32
    }
}

/// `UUIDUtil.uuidToIntArray`: four ints, most significant first.
pub fn uuid_tag(u: uuid::Uuid) -> Tag {
    let v = u.as_u128();
    Tag::IntArray(vec![(v >> 96) as i32, (v >> 64) as i32, (v >> 32) as i32, v as i32])
}

/// `UUIDUtil.CODEC` decode: an int stream of exactly four values (an int
/// array, or a list of numbers through `NbtOps.getIntStream`).
pub fn uuid_from_tag(t: &Tag) -> Option<uuid::Uuid> {
    let mut w = [0u32; 4];
    match t {
        Tag::IntArray(v) if v.len() == 4 => {
            for (o, x) in w.iter_mut().zip(v) {
                *o = *x as u32;
            }
        }
        Tag::List(l) if l.len() == 4 => {
            for (o, x) in w.iter_mut().zip(l) {
                *o = x.as_int()? as u32;
            }
        }
        _ => return None,
    }
    let w = |i: usize| w[i] as u128;
    Some(uuid::Uuid::from_u128((w(0) << 96) | (w(1) << 64) | (w(2) << 32) | w(3)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buf::Reader;

    fn sample() -> Tag {
        Tag::compound()
            .with("Pos", Tag::doubles(&[1.5, -2.0, 3.25]))
            .with("name", Tag::String("Ünïcode \u{1F600}".into()))
            .with("ints", Tag::IntArray(vec![1, -2, 3]))
            .with("mixed", Tag::List(vec![Tag::Int(1), Tag::String("a".into())]))
            .with("nested", Tag::compound().with("b", Tag::Byte(-1)))
    }

    #[test]
    fn disk_round_trip_through_gzip() {
        let t = sample();
        let gz = io::write_compressed(&t).unwrap();
        let back = io::read_compressed(&gz, &mut Accounter::unlimited()).unwrap();
        // the disk writer reorders keys, so compare by key
        for (k, v) in t.entries() {
            assert_eq!(back.get(k), Some(v), "{k}");
        }
        assert_eq!(back.entries().len(), t.entries().len());
    }

    #[test]
    fn network_round_trip_keeps_order_and_unwraps_mixed_lists() {
        let t = sample();
        let mut b: Vec<u8> = Vec::new();
        t.write_network(&mut b);
        let back = read::read_network(&mut Reader::new(&b)).unwrap().unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn forged_lengths_and_depth_are_refused_without_allocating() {
        let mut huge: Vec<u8> = vec![INT_ARRAY];
        huge.extend_from_slice(&i32::MAX.to_be_bytes());
        assert!(read::read_network(&mut Reader::new(&huge)).is_err());
        let mut deep: Vec<u8> = vec![LIST];
        for _ in 0..600 {
            deep.push(LIST);
            deep.extend_from_slice(&1i32.to_be_bytes());
        }
        assert!(read::read_network(&mut Reader::new(&deep)).is_err());
        // 2 MiB network quota: 24 + 8 * 300000 bytes is over it
        let big = Tag::LongArray(vec![0; 300_000]);
        let mut b: Vec<u8> = Vec::new();
        big.write_network(&mut b);
        assert!(read::read_network(&mut Reader::new(&b)).is_err());
        assert!(read::read_network_with(&mut Reader::new(&b), &mut Accounter::unlimited()).is_ok());
    }

    #[test]
    fn duplicate_keys_replace_in_place() {
        let mut b: Vec<u8> = vec![COMPOUND];
        for v in [1i32, 2] {
            b.push(INT);
            write_mutf8(&mut b, "k");
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.push(END);
        let t = read::read_network(&mut Reader::new(&b)).unwrap().unwrap();
        assert_eq!(t, Tag::compound().with("k", Tag::Int(2)));
    }

    #[test]
    fn numeric_conversions_follow_numeric_tag() {
        let t = Tag::compound()
            .with("f", Tag::Float(-1.5))
            .with("d", Tag::Double(-0.5))
            .with("l", Tag::Long(0x1_0000_0005))
            .with("s", Tag::String("x".into()));
        assert_eq!(t.get_int_or("f", 9), -2);
        assert_eq!(t.get_int_or("d", 9), -1);
        assert_eq!(t.get_int_or("l", 9), 5);
        assert_eq!(t.get_int_or("s", 9), 9);
        assert_eq!(t.get_long_or("f", 9), -1);
        assert!(!t.get_bool_or("missing", false));
        assert!(t.get_bool_or("l", false));
    }

    #[test]
    fn uuid_codec_round_trips() {
        let u = uuid::Uuid::from_u128(0x0123_4567_89ab_cdef_fedc_ba98_7654_3210);
        assert_eq!(uuid_from_tag(&uuid_tag(u)), Some(u));
        assert_eq!(uuid_from_tag(&Tag::IntArray(vec![1, 2, 3])), None);
    }

    #[test]
    fn java_hash_order_and_arrays_roundtrip() {
        let mut big = Tag::compound();
        for i in 0..40 {
            big = big.with(&format!("k_{i}"), Tag::Int(i));
        }
        big = big
            .with("Ünïc", Tag::Byte(1))
            .with("тест", Tag::Byte(2))
            .with("\u{1F600}", Tag::Byte(3))
            .with("z\0a", Tag::Byte(4))
            .with("bytes", Tag::ByteArray((-128..=127).collect()))
            .with("ints", Tag::IntArray((0..300).map(|i| i * 1009 - 500).collect()))
            .with("longs", Tag::LongArray((0..150).map(|i| (i as i64) * 0x1_0001_0001).collect()));

        let raw = io::write(&big);
        let back = io::read(&raw, &mut Accounter::unlimited()).unwrap();
        assert_eq!(back.entries().len(), big.entries().len());
        for (k, v) in big.entries() {
            assert_eq!(back.get(k), Some(v), "key={k}");
        }

        // Verify disk write preserves the exact same key order as java_hash_order
        let small = Tag::compound()
            .with("alpha", Tag::Int(1))
            .with("Ünïc", Tag::Int(2))
            .with("z\0a", Tag::Int(3))
            .with("\u{1F600}", Tag::Int(4));
        let disk_bytes = io::write(&small);
        let disk_back = read::read_named(&mut Reader::new(&disk_bytes)).unwrap().unwrap().1;
        let expected: Vec<&str> = java_hash_order(small.entries())
            .into_iter()
            .map(|i| small.entries()[i].0.as_str())
            .collect();
        let actual: Vec<&str> = disk_back.entries().iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(actual, expected);

        let mut net = Vec::new();
        big.write_network(&mut net);
        let net_back = read::read_network_with(&mut Reader::new(&net), &mut Accounter::unlimited())
            .unwrap()
            .unwrap();
        assert_eq!(net_back, big);
    }

    #[test]
    fn mutf8_oversized_is_rejected_without_corrupting_stream() {
        let too_long_ascii = "a".repeat(65_536);
        let mut checked = Vec::new();
        assert!(matches!(
            try_write_mutf8(&mut checked, &too_long_ascii),
            Err(crate::buf::ProtoError::StringTooLong(65_536))
        ));
        assert!(checked.is_empty());

        // UTF-8 len = 48_000 (<= 65535), but MUTF-8 len = 72_000 (> 65535).
        let too_long_emoji = "\u{1F600}".repeat(12_000);
        assert!(matches!(
            try_write_mutf8(&mut checked, &too_long_emoji),
            Err(crate::buf::ProtoError::StringTooLong(72_000))
        ));
        assert!(checked.is_empty());

        // Infallible write_mutf8 falls back to "" like NbtIo.StringFallbackDataOutput so sibling fields stay intact.
        let c = Tag::compound().with("big", Tag::String(too_long_ascii)).with("after", Tag::Int(42));
        let mut raw = Vec::new();
        c.write_network(&mut raw);
        let back = read::read_network(&mut Reader::new(&raw)).unwrap().unwrap();
        assert_eq!(back.get_str("big"), Some(""));
        assert_eq!(back.get_int("after"), Some(42));
    }

    #[test]
    fn negative_list_length_is_rejected() {
        for elem_type in [INT, END] {
            let mut b = vec![LIST, elem_type];
            b.extend_from_slice(&(-1i32).to_be_bytes());
            assert!(read::read_network(&mut Reader::new(&b)).is_err(), "elem_type={elem_type}");
        }
    }

    #[test]
    fn read_compressed_bounds_gzip_bomb() {
        use std::io::Write;
        let zeros = vec![0u8; 512 * 1024];
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        gz.write_all(&zeros).unwrap();
        let bomb = gz.finish().unwrap();
        assert!(bomb.len() < 4096);
        let err = io::read_compressed(&bomb, &mut Accounter::new(1024)).unwrap_err();
        assert!(matches!(err, crate::buf::ProtoError::Invalid("nbt tag too big")));
    }

    #[ignore]
    #[test]
    fn bench_nbt_chunk_roundtrip() {
        let mut sections = Vec::with_capacity(16);
        for y in -4..12 {
            let mut palette = Vec::with_capacity(8);
            for i in 0..8 {
                let props = Tag::compound()
                    .with("facing", Tag::String("north".into()))
                    .with("waterlogged", Tag::String(if i % 2 == 0 { "false" } else { "true" }.into()));
                palette.push(
                    Tag::compound()
                        .with("Name", Tag::String(format!("minecraft:block_{i}")))
                        .with("Properties", props),
                );
            }
            let block_states = Tag::compound()
                .with("palette", Tag::List(palette))
                .with("data", Tag::LongArray(vec![0x1234_5678_9ABC_DEF0u64 as i64; 256]));
            sections.push(
                Tag::compound()
                    .with("Y", Tag::Byte(y))
                    .with("block_states", block_states)
                    .with("BlockLight", Tag::ByteArray(vec![0x55i8; 2048]))
                    .with("SkyLight", Tag::ByteArray(vec![0x7Fi8; 2048])),
            );
        }
        let mut bes = Vec::with_capacity(16);
        for i in 0..16 {
            bes.push(
                Tag::compound()
                    .with("id", Tag::String("minecraft:chest".into()))
                    .with("x", Tag::Int(i))
                    .with("y", Tag::Int(64))
                    .with("z", Tag::Int(i))
                    .with("keepPacked", Tag::Byte(0)),
            );
        }
        let chunk = Tag::compound()
            .with("DataVersion", Tag::Int(4325))
            .with("xPos", Tag::Int(0))
            .with("zPos", Tag::Int(0))
            .with("yPos", Tag::Int(-4))
            .with("Status", Tag::String("minecraft:full".into()))
            .with("LastUpdate", Tag::Long(123456))
            .with("InhabitedTime", Tag::Long(9000))
            .with("sections", Tag::List(sections))
            .with("block_entities", Tag::List(bes))
            .with(
                "Heightmaps",
                Tag::compound()
                    .with("MOTION_BLOCKING", Tag::LongArray(vec![0x5555_5555_5555_5555; 37]))
                    .with("WORLD_SURFACE", Tag::LongArray(vec![0x3333_3333_3333_3333; 37])),
            );
        let t0 = std::time::Instant::now();
        let mut total_bytes = 0usize;
        for _ in 0..200 {
            let raw = io::write(&chunk);
            total_bytes += raw.len();
            let back = io::read(&raw, &mut Accounter::unlimited()).unwrap();
            std::hint::black_box(back);
        }
        let dt = t0.elapsed();
        println!("nbt chunk roundtrip x200: {dt:?} ({} KiB written)", total_bytes / 1024);
    }
}
