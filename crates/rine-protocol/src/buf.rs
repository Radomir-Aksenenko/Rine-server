use bytes::{BufMut, BytesMut};
use uuid::Uuid;

#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    #[error("unexpected end of packet")]
    Eof,
    #[error("varint too long")]
    VarIntTooLong,
    #[error("string too long: {0}")]
    StringTooLong(usize),
    #[error("invalid utf-8")]
    Utf8,
    #[error("invalid value: {0}")]
    Invalid(&'static str),
}

pub type Result<T> = std::result::Result<T, ProtoError>;

/// Block position packed like vanilla BlockPos.asLong: x:26 | z:26 | y:12.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct BlockPos {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl BlockPos {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
    #[inline]
    pub fn pack(self) -> i64 {
        ((self.x as i64 & 0x3FF_FFFF) << 38) | ((self.z as i64 & 0x3FF_FFFF) << 12) | (self.y as i64 & 0xFFF)
    }
    #[inline]
    pub fn unpack(v: i64) -> Self {
        let x = (v >> 38) as i32;
        let y = ((v << 52) >> 52) as i32;
        let z = ((v << 26) >> 38) as i32;
        Self { x, y, z }
    }
    #[inline]
    pub fn offset(self, dx: i32, dy: i32, dz: i32) -> Self {
        Self::new(self.x + dx, self.y + dy, self.z + dz)
    }
    /// Direction ids: 0 down, 1 up, 2 north(-z), 3 south(+z), 4 west(-x), 5 east(+x)
    #[inline]
    pub fn relative(self, dir: u8) -> Self {
        match dir {
            0 => self.offset(0, -1, 0),
            1 => self.offset(0, 1, 0),
            2 => self.offset(0, 0, -1),
            3 => self.offset(0, 0, 1),
            4 => self.offset(-1, 0, 0),
            _ => self.offset(1, 0, 0),
        }
    }
}

/// Zero-copy reader over a packet body.
pub struct Reader<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}

impl<'a> Reader<'a> {
    #[inline]
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    #[inline]
    pub fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }
    #[inline]
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.remaining() < n {
            return Err(ProtoError::Eof);
        }
        let s = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    #[inline]
    pub fn rest(&mut self) -> &'a [u8] {
        let s = &self.data[self.pos..];
        self.pos = self.data.len();
        s
    }
    #[inline]
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    #[inline]
    pub fn i8(&mut self) -> Result<i8> {
        Ok(self.u8()? as i8)
    }
    #[inline]
    pub fn bool(&mut self) -> Result<bool> {
        Ok(self.u8()? != 0)
    }
    #[inline]
    pub fn u16(&mut self) -> Result<u16> {
        let s = self.bytes(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }
    #[inline]
    pub fn i16(&mut self) -> Result<i16> {
        Ok(self.u16()? as i16)
    }
    #[inline]
    pub fn i32(&mut self) -> Result<i32> {
        let s = self.bytes(4)?;
        Ok(i32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    #[inline]
    pub fn i64(&mut self) -> Result<i64> {
        let s = self.bytes(8)?;
        Ok(i64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
    }
    #[inline]
    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.i32()? as u32))
    }
    #[inline]
    pub fn f64(&mut self) -> Result<f64> {
        Ok(f64::from_bits(self.i64()? as u64))
    }
    #[inline]
    pub fn varint(&mut self) -> Result<i32> {
        let mut pos = self.pos;
        let data = self.data;
        if pos >= data.len() {
            return Err(ProtoError::Eof);
        }
        let b0 = data[pos];
        pos += 1;
        if b0 < 0x80 {
            self.pos = pos;
            return Ok(b0 as i32);
        }
        let mut res = (b0 & 0x7F) as u32;
        let mut shift = 7u32;
        while shift < 35 {
            if pos >= data.len() {
                return Err(ProtoError::Eof);
            }
            let b = data[pos];
            pos += 1;
            res |= ((b & 0x7F) as u32) << shift;
            if b < 0x80 {
                self.pos = pos;
                return Ok(res as i32);
            }
            shift += 7;
        }
        Err(ProtoError::VarIntTooLong)
    }
    #[inline]
    pub fn varlong(&mut self) -> Result<i64> {
        let mut pos = self.pos;
        let data = self.data;
        if pos >= data.len() {
            return Err(ProtoError::Eof);
        }
        let b0 = data[pos];
        pos += 1;
        if b0 < 0x80 {
            self.pos = pos;
            return Ok(b0 as i64);
        }
        let mut res = (b0 & 0x7F) as u64;
        let mut shift = 7u32;
        while shift < 70 {
            if pos >= data.len() {
                return Err(ProtoError::Eof);
            }
            let b = data[pos];
            pos += 1;
            res |= ((b & 0x7F) as u64) << shift;
            if b < 0x80 {
                self.pos = pos;
                return Ok(res as i64);
            }
            shift += 7;
        }
        Err(ProtoError::VarIntTooLong)
    }
    #[inline]
    pub fn string(&mut self, max_chars: usize) -> Result<&'a str> {
        let len = self.varint()?;
        if len < 0 || len as usize > max_chars.saturating_mul(3) {
            return Err(ProtoError::StringTooLong(len.max(0) as usize));
        }
        let b = self.bytes(len as usize)?;
        let s = std::str::from_utf8(b).map_err(|_| ProtoError::Utf8)?;
        if s.len() > max_chars {
            if s.is_ascii() {
                return Err(ProtoError::StringTooLong(s.len()));
            }
            let utf16_len = s.encode_utf16().count();
            if utf16_len > max_chars {
                return Err(ProtoError::StringTooLong(utf16_len));
            }
        }
        Ok(s)
    }
    #[inline]
    pub fn uuid(&mut self) -> Result<Uuid> {
        let hi = self.i64()? as u64;
        let lo = self.i64()? as u64;
        Ok(Uuid::from_u64_pair(hi, lo))
    }
    #[inline]
    pub fn block_pos(&mut self) -> Result<BlockPos> {
        Ok(BlockPos::unpack(self.i64()?))
    }
    #[inline]
    pub fn byte_array(&mut self, max: usize) -> Result<&'a [u8]> {
        let len = self.varint()?;
        if len < 0 || len as usize > max {
            return Err(ProtoError::Invalid("byte array length"));
        }
        self.bytes(len as usize)
    }
}

/// Writer helpers on top of BytesMut.
pub trait Writer {
    fn w_u8(&mut self, v: u8);
    #[inline]
    fn w_bool(&mut self, v: bool) {
        self.w_u8(v as u8)
    }
    #[inline]
    fn w_i8(&mut self, v: i8) {
        self.w_u8(v as u8)
    }
    fn w_i16(&mut self, v: i16);
    #[inline]
    fn w_u16(&mut self, v: u16) {
        self.w_i16(v as i16)
    }
    fn w_i32(&mut self, v: i32);
    fn w_i64(&mut self, v: i64);
    #[inline]
    fn w_f32(&mut self, v: f32) {
        self.w_i32(v.to_bits() as i32)
    }
    #[inline]
    fn w_f64(&mut self, v: f64) {
        self.w_i64(v.to_bits() as i64)
    }
    fn w_slice(&mut self, v: &[u8]);
    #[inline]
    fn w_varint(&mut self, v: i32) {
        let mut v = v as u32;
        loop {
            if v & !0x7F == 0 {
                self.w_u8(v as u8);
                return;
            }
            self.w_u8((v as u8 & 0x7F) | 0x80);
            v >>= 7;
        }
    }
    #[inline]
    fn w_varlong(&mut self, v: i64) {
        let mut v = v as u64;
        loop {
            if v & !0x7F == 0 {
                self.w_u8(v as u8);
                return;
            }
            self.w_u8((v as u8 & 0x7F) | 0x80);
            v >>= 7;
        }
    }
    #[inline]
    fn w_str(&mut self, s: &str) {
        self.w_varint(s.len() as i32);
        self.w_slice(s.as_bytes());
    }
    #[inline]
    fn w_uuid(&mut self, u: Uuid) {
        let (hi, lo) = u.as_u64_pair();
        self.w_i64(hi as i64);
        self.w_i64(lo as i64);
    }
    #[inline]
    fn w_pos(&mut self, p: BlockPos) {
        self.w_i64(p.pack())
    }
    #[inline]
    fn w_byte_array(&mut self, b: &[u8]) {
        self.w_varint(b.len() as i32);
        self.w_slice(b);
    }
    /// Rotation as "angle byte" (degrees * 256 / 360).
    #[inline]
    fn w_angle(&mut self, deg: f32) {
        self.w_u8(((deg * 256.0 / 360.0).floor() as i32) as u8)
    }
}

impl Writer for BytesMut {
    #[inline]
    fn w_u8(&mut self, v: u8) {
        self.put_u8(v)
    }
    #[inline]
    fn w_i16(&mut self, v: i16) {
        self.put_i16(v)
    }
    #[inline]
    fn w_i32(&mut self, v: i32) {
        self.put_i32(v)
    }
    #[inline]
    fn w_i64(&mut self, v: i64) {
        self.put_i64(v)
    }
    #[inline]
    fn w_slice(&mut self, v: &[u8]) {
        self.put_slice(v)
    }
}

impl Writer for Vec<u8> {
    #[inline]
    fn w_u8(&mut self, v: u8) {
        self.push(v)
    }
    #[inline]
    fn w_i16(&mut self, v: i16) {
        self.extend_from_slice(&v.to_be_bytes())
    }
    #[inline]
    fn w_i32(&mut self, v: i32) {
        self.extend_from_slice(&v.to_be_bytes())
    }
    #[inline]
    fn w_i64(&mut self, v: i64) {
        self.extend_from_slice(&v.to_be_bytes())
    }
    #[inline]
    fn w_slice(&mut self, v: &[u8]) {
        self.extend_from_slice(v)
    }
}

#[inline]
pub fn varint_len(v: i32) -> usize {
    let bits = 31 - ((v as u32) | 1).leading_zeros();
    (((bits + 7) * 37) >> 8) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn varint_roundtrip() {
        for v in [0, 1, 127, 128, 255, 25565, 2097151, i32::MAX, -1, i32::MIN] {
            let mut b = Vec::new();
            b.w_varint(v);
            assert_eq!(b.len(), varint_len(v));
            assert_eq!(Reader::new(&b).varint().unwrap(), v);
        }
    }
    #[test]
    fn pos_roundtrip() {
        for p in [BlockPos::new(0, 0, 0), BlockPos::new(-1, -64, -1), BlockPos::new(30000000, 319, -30000000), BlockPos::new(18357644, 831, -20882616)] {
            assert_eq!(BlockPos::unpack(p.pack()), p);
        }
    }

    #[test]
    fn varint_len_matches_all_bit_widths() {
        let mut vals = vec![0i32, 1, -1, i32::MIN, i32::MAX];
        for k in 1..32u32 {
            let p = 1u32 << k;
            vals.push(p as i32);
            vals.push((p - 1) as i32);
            vals.push((p + 1) as i32);
        }
        vals.push(u32::MAX as i32);
        for v in vals {
            let mut b = Vec::new();
            b.w_varint(v);
            assert_eq!(varint_len(v), b.len(), "v={v}");
            assert_eq!(Reader::new(&b).varint().unwrap(), v, "v={v}");
        }
    }

    #[test]
    fn varint_and_varlong_errors() {
        assert!(matches!(Reader::new(&[]).varint(), Err(ProtoError::Eof)));
        assert!(matches!(Reader::new(&[0x80]).varint(), Err(ProtoError::Eof)));
        assert!(matches!(Reader::new(&[0x80, 0x80, 0x80, 0x80, 0x80]).varint(), Err(ProtoError::VarIntTooLong)));
        assert!(matches!(Reader::new(&[0x80; 10]).varlong(), Err(ProtoError::VarIntTooLong)));
        for v in [0i64, 1, 127, 128, 16384, i64::MAX, -1, i64::MIN] {
            let mut b = Vec::new();
            b.w_varlong(v);
            assert_eq!(Reader::new(&b).varlong().unwrap(), v);
        }
    }

    #[test]
    fn string_char_limit_ascii_and_multibyte() {
        let mut b = Vec::new();
        b.w_str("hello");
        assert_eq!(Reader::new(&b).string(5).unwrap(), "hello");
        assert!(matches!(Reader::new(&b).string(4), Err(ProtoError::StringTooLong(_))));

        // 4 Cyrillic chars = 8 UTF-8 bytes (> max_chars=4, but UTF-16 length == 4).
        let mut c = Vec::new();
        c.w_str("тест");
        assert_eq!(Reader::new(&c).string(4).unwrap(), "тест");
        assert!(matches!(Reader::new(&c).string(3), Err(ProtoError::StringTooLong(_))));

        // Supplementary plane chars count as 2 UTF-16 code units each (Vanilla Utf8String.read).
        let mut e = Vec::new();
        e.w_str("a\u{1F600}");
        assert_eq!(Reader::new(&e).string(3).unwrap(), "a\u{1F600}");
        assert!(matches!(Reader::new(&e).string(2), Err(ProtoError::StringTooLong(3))));

        let mut e2 = Vec::new();
        e2.w_str("\u{1F600}\u{1F600}");
        assert_eq!(Reader::new(&e2).string(4).unwrap(), "\u{1F600}\u{1F600}");
        assert!(matches!(Reader::new(&e2).string(3), Err(ProtoError::StringTooLong(4))));
    }

    #[test]
    #[ignore]
    fn bench_buf_varint_10m() {
        use std::hint::black_box;
        use std::time::Instant;

        let vals = [0i32, 42, 127, 128, 16383, 16384, 2_097_151, 268_435_455, -1, 123456];
        let mut enc_old = Vec::with_capacity(64);
        let mut enc_new = Vec::with_capacity(64);

        let t0 = Instant::now();
        let mut acc_old = 0i64;
        for i in 0..1_000_000usize {
            enc_old.clear();
            for &v in &vals {
                let mut u = black_box(v) as u32;
                loop {
                    if u & !0x7F == 0 {
                        enc_old.push(u as u8);
                        break;
                    }
                    enc_old.push((u as u8 & 0x7F) | 0x80);
                    u >>= 7;
                }
            }
            let mut pos = 0usize;
            for _ in 0..vals.len() {
                let mut res = 0u32;
                for k in 0..5 {
                    let b = enc_old[pos];
                    pos += 1;
                    res |= ((b & 0x7F) as u32) << (7 * k);
                    if b & 0x80 == 0 {
                        acc_old += (res as i32) as i64 + (i & 1) as i64;
                        break;
                    }
                }
            }
        }
        let old_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mut acc_new = 0i64;
        for i in 0..1_000_000usize {
            enc_new.clear();
            for &v in &vals {
                enc_new.w_varint(black_box(v));
            }
            let mut r = Reader::new(&enc_new);
            for _ in 0..vals.len() {
                acc_new += r.varint().unwrap() as i64 + (i & 1) as i64;
            }
        }
        let new_ms = t1.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(acc_old, acc_new);
        println!("bench_buf_varint_10m: old={old_ms:.3}ms new={new_ms:.3}ms speedup={:.2}x", old_ms / new_ms.max(1e-6));
    }
}
