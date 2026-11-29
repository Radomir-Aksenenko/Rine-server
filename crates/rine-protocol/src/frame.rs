//! Packet framing: `VarInt length | [VarInt dataLength] | payload`.
//! A `Frame` is a fully framed (and compressed if needed) packet, ready to be
//! written to any socket that uses the same compression threshold. Cloning a
//! Frame is a refcount bump, so broadcasts cost one encode for N viewers.

use crate::buf::{varint_len, ProtoError, Reader, Writer};
use bytes::{Bytes, BytesMut};
use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};
use std::cell::RefCell;

pub const MAX_PACKET: usize = 2_097_151; // 3-byte varint, vanilla Varint21FrameDecoder limit
pub const MAX_UNCOMPRESSED: usize = 8_388_608; // vanilla CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH
const SCRATCH_CAP_CAP: usize = 1 << 20;
const SCRATCH_CAP_KEEP: usize = 64 * 1024;

#[derive(Clone, Debug)]
pub struct Frame(pub Bytes);

struct CompressScratch {
    enc: Compress,
    buf: Vec<u8>,
}

impl CompressScratch {
    fn new() -> Self {
        Self {
            // Fast compression: level 1 gives ~same ratio on chunk data at a
            // fraction of the CPU of vanilla's default level.
            enc: Compress::new(Compression::new(1), true),
            buf: Vec::with_capacity(8192),
        }
    }

    fn compress(&mut self, payload: &[u8]) -> Result<(), ()> {
        self.enc.reset();
        self.buf.clear();
        let want = (payload.len() / 2 + 64).max(256);
        if self.buf.capacity() < want {
            self.buf.reserve(want - self.buf.capacity());
        }
        let mut in_off = 0usize;
        loop {
            let before_in = self.enc.total_in();
            let before_out = self.enc.total_out();
            if self.buf.len() == self.buf.capacity() {
                self.buf.reserve(self.buf.capacity().max(4096));
            }
            match self.enc.compress_vec(&payload[in_off..], &mut self.buf, FlushCompress::Finish) {
                Ok(Status::StreamEnd) => return Ok(()),
                Ok(Status::Ok | Status::BufError) => {
                    let read = (self.enc.total_in() - before_in) as usize;
                    let wrote = (self.enc.total_out() - before_out) as usize;
                    in_off += read;
                    if read == 0 && wrote == 0 {
                        self.buf.reserve(self.buf.capacity().max(4096));
                    }
                }
                Err(_) => return Err(()),
            }
        }
    }

    fn finish_compressed(&mut self, payload: &[u8]) -> Frame {
        if self.compress(payload).is_err() {
            return write_uncompressed_with_zero_dl(payload);
        }
        let dl = payload.len() as i32;
        let frame_len = varint_len(dl) + self.buf.len();
        let mut out = BytesMut::with_capacity(varint_len(frame_len as i32) + frame_len);
        out.w_varint(frame_len as i32);
        out.w_varint(dl);
        out.w_slice(&self.buf);
        if self.buf.capacity() > SCRATCH_CAP_CAP {
            self.buf = Vec::with_capacity(SCRATCH_CAP_KEEP);
        }
        Frame(out.freeze())
    }
}

thread_local! {
    static COMPRESS_SCRATCH: RefCell<CompressScratch> = RefCell::new(CompressScratch::new());
    static PACKET_SCRATCH: RefCell<BytesMut> = RefCell::new(BytesMut::with_capacity(256));
}

/// Build a packet body: call `f` to write id + fields into a scratch buffer.
#[inline]
pub fn packet(id: i32, f: impl FnOnce(&mut BytesMut)) -> BytesMut {
    let mut b = BytesMut::with_capacity(64);
    b.w_varint(id);
    f(&mut b);
    b
}

/// Build and frame a packet using thread-local payload scratch and exact output
/// capacity (`BytesMut::freeze` avoids refcount heap allocation when uncloned).
#[inline]
pub fn encode_packet(id: i32, threshold: i32, f: impl FnOnce(&mut BytesMut)) -> Frame {
    PACKET_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut b) => {
            b.clear();
            b.w_varint(id);
            f(&mut b);
            let frame = encode_frame(&b, threshold);
            if b.capacity() > SCRATCH_CAP_CAP {
                *b = BytesMut::with_capacity(SCRATCH_CAP_KEEP);
            }
            frame
        }
        Err(_) => {
            let b = packet(id, f);
            encode_frame(&b, threshold)
        }
    })
}

fn write_uncompressed_with_zero_dl(payload: &[u8]) -> Frame {
    let dl_len = payload.len() as i32;
    let total = dl_len + 1;
    let mut out = BytesMut::with_capacity(varint_len(total) + total as usize);
    out.w_varint(total);
    out.w_u8(0);
    out.w_slice(payload);
    Frame(out.freeze())
}

/// Frame a raw `id+body` payload. `threshold < 0` means compression disabled.
pub fn encode_frame(payload: &[u8], threshold: i32) -> Frame {
    if threshold < 0 {
        let len = payload.len();
        let mut out = BytesMut::with_capacity(varint_len(len as i32) + len);
        out.w_varint(len as i32);
        out.w_slice(payload);
        return Frame(out.freeze());
    }
    if (payload.len() as i32) < threshold {
        return write_uncompressed_with_zero_dl(payload);
    }
    COMPRESS_SCRATCH.with(|cell| match cell.try_borrow_mut() {
        Ok(mut scratch) => scratch.finish_compressed(payload),
        Err(_) => {
            let mut local = CompressScratch::new();
            local.finish_compressed(payload)
        }
    })
}

/// Incremental decoder for inbound bytes (already decrypted).
pub struct FrameDecoder {
    buf: BytesMut,
    threshold: i32,
    decomp: Option<Decompress>,
    decomp_buf: Vec<u8>,
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self {
            buf: BytesMut::with_capacity(4096),
            threshold: -1,
            decomp: None,
            decomp_buf: Vec::new(),
        }
    }
}

impl FrameDecoder {
    #[inline]
    pub fn set_compression(&mut self, threshold: i32) {
        self.threshold = threshold;
        if threshold < 0 {
            self.decomp = None;
        }
    }

    pub fn feed(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Transforms any already-buffered unread bytes in place (used when
    /// enabling AES/CFB8 mid-stream if the peer pipelined encrypted bytes).
    #[inline]
    pub fn map_buffered(&mut self, f: impl FnOnce(&mut [u8])) {
        if !self.buf.is_empty() {
            f(&mut self.buf);
        }
    }

    /// Returns the next decoded `id+body` payload, if a full frame is buffered.
    pub fn next(&mut self) -> Result<Option<BytesMut>, ProtoError> {
        let mut r = Reader::new(&self.buf);
        let len = match r.varint() {
            Ok(l) => l,
            Err(ProtoError::Eof) => return Ok(None),
            Err(e) => return Err(e),
        };
        if len < 0 || len as usize > MAX_PACKET {
            return Err(ProtoError::Invalid("frame length"));
        }
        let hdr = r.pos;
        if self.buf.len() < hdr + len as usize {
            return Ok(None);
        }
        let _ = self.buf.split_to(hdr);
        let frame = self.buf.split_to(len as usize);
        if self.threshold < 0 {
            return Ok(Some(frame));
        }
        let mut r = Reader::new(&frame);
        let dl = r.varint()?;
        let off = r.pos;
        if dl == 0 {
            let mut f = frame;
            let _ = f.split_to(off);
            return Ok(Some(f));
        }
        if dl < 0 || dl as usize > MAX_UNCOMPRESSED || dl < self.threshold {
            return Err(ProtoError::Invalid("bad compressed length"));
        }
        let want = dl as usize;
        let dec = self.decomp.get_or_insert_with(|| Decompress::new(true));
        dec.reset(true);
        self.decomp_buf.clear();
        // Reserve one extra byte so zlib can finish consuming the 4-byte trailer
        // without hitting a zero-remaining output slice when `len == want`.
        if self.decomp_buf.capacity() < want + 1 {
            self.decomp_buf.reserve(want + 1 - self.decomp_buf.capacity());
        }
        let src = &frame[off..];
        let mut in_off = 0usize;
        loop {
            let before_in = dec.total_in();
            let before_out = dec.total_out();
            match dec.decompress_vec(&src[in_off..], &mut self.decomp_buf, FlushDecompress::Finish) {
                Ok(Status::StreamEnd) => break,
                Ok(Status::Ok | Status::BufError) => {
                    let read = (dec.total_in() - before_in) as usize;
                    let wrote = (dec.total_out() - before_out) as usize;
                    in_off += read;
                    if self.decomp_buf.len() > want {
                        return Err(ProtoError::Invalid("decompressed length mismatch"));
                    }
                    if self.decomp_buf.len() == self.decomp_buf.capacity() {
                        self.decomp_buf.reserve(64);
                    } else if read == 0 && wrote == 0 {
                        return Err(ProtoError::Invalid("zlib"));
                    }
                }
                Err(_) => return Err(ProtoError::Invalid("zlib")),
            }
        }
        if self.decomp_buf.len() != want {
            return Err(ProtoError::Invalid("decompressed length mismatch"));
        }
        let out = BytesMut::from(&self.decomp_buf[..]);
        if self.decomp_buf.capacity() > SCRATCH_CAP_CAP {
            self.decomp_buf = Vec::with_capacity(SCRATCH_CAP_KEEP);
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip() {
        for th in [-1, 0, 256] {
            let payload: Vec<u8> = (0..1000u32).map(|i| (i % 7) as u8).collect();
            let f = encode_frame(&payload, th);
            let mut d = FrameDecoder { threshold: th, ..Default::default() };
            d.feed(&f.0);
            assert_eq!(&d.next().unwrap().unwrap()[..], &payload[..]);
            assert!(d.next().unwrap().is_none());
        }
    }

    #[test]
    fn threshold_boundary_and_reuse() {
        let th = 256;
        let mut d = FrameDecoder { threshold: th, ..Default::default() };
        for len in [0usize, 1, 255, 256, 257, 16 * 1024, 32 * 1024] {
            let payload: Vec<u8> = (0..len).map(|i| ((i * 31 + 7) & 0xFF) as u8).collect();
            let f = encode_frame(&payload, th);
            d.feed(&f.0);
            let got = d.next().unwrap().unwrap();
            assert_eq!(&got[..], &payload[..], "len={len}");
            assert!(d.next().unwrap().is_none());
        }
    }

    #[test]
    fn incompressible_payload_grows_scratch_and_roundtrips() {
        let mut x = 0x1234_5678_9ABC_DEF0u64;
        let mut payload = vec![0u8; 20_000];
        for b in &mut payload {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x >> 24) as u8;
        }
        let f = encode_frame(&payload, 256);
        let mut d = FrameDecoder { threshold: 256, ..Default::default() };
        d.feed(&f.0);
        let got = d.next().unwrap().unwrap();
        assert_eq!(&got[..], &payload[..]);
    }

    #[test]
    fn rejects_mismatched_decompressed_length() {
        let payload = vec![42u8; 4096];
        let mut comp = CompressScratch::new();
        comp.compress(&payload).unwrap();
        // Lie about uncompressed length (claim 1024 instead of 4096).
        let fake_dl = 1024i32;
        let frame_len = varint_len(fake_dl) + comp.buf.len();
        let mut raw = BytesMut::new();
        raw.w_varint(frame_len as i32);
        raw.w_varint(fake_dl);
        raw.w_slice(&comp.buf);
        let mut d = FrameDecoder { threshold: 256, ..Default::default() };
        d.feed(&raw);
        assert!(d.next().is_err());
    }

    #[test]
    #[ignore]
    fn bench_encode_frame_10k() {
        let mut payload = vec![0u8; 16 * 1024];
        for (i, b) in payload.iter_mut().enumerate() {
            *b = ((i / 17) ^ (i & 7)) as u8;
        }
        let _ = encode_frame(&payload, 256);
        let start = std::time::Instant::now();
        let mut bytes = 0usize;
        for _ in 0..10_000 {
            let f = encode_frame(&payload, 256);
            bytes += f.0.len();
        }
        let el = start.elapsed();
        println!("encode_frame 10k x 16KiB: {:?} (total {} KiB)", el, bytes / 1024);
    }

    #[test]
    fn encode_packet_matches_packet_plus_encode_frame() {
        for th in [-1, 256] {
            let mut d = FrameDecoder { threshold: th, ..Default::default() };
            let mut frames = Vec::new();
            for i in 0..200i32 {
                let sz = if i % 25 == 0 { 400 } else { 18 };
                let write = |b: &mut BytesMut| {
                    b.w_varint(i);
                    for j in 0..sz {
                        b.w_u8(((i + j) & 0xFF) as u8);
                    }
                };
                let expected = encode_frame(&packet(47, write), th);
                let actual = encode_packet(47, th, write);
                assert_eq!(&actual.0[..], &expected.0[..], "th={th} i={i}");
                frames.push(actual);
            }
            for (i, f) in frames.into_iter().enumerate() {
                d.feed(&f.0);
                let got = d.next().unwrap().unwrap();
                let exp = packet(47, |b| {
                    let sz = if i % 25 == 0 { 400 } else { 18 };
                    b.w_varint(i as i32);
                    for j in 0..sz {
                        b.w_u8(((i + j) & 0xFF) as u8);
                    }
                });
                assert_eq!(&got[..], &exp[..]);
            }
        }
    }

    #[test]
    #[ignore]
    fn bench_encode_small_frames_100k() {
        let start = std::time::Instant::now();
        let mut bytes = 0usize;
        for i in 0..100_000i32 {
            let p = packet(47, |b| {
                b.w_varint(i);
                b.w_i16(12);
                b.w_i16(-3);
                b.w_i16(8);
                b.w_u8(64);
                b.w_u8(0);
            });
            let f = encode_frame(&p, 256);
            bytes += f.0.len();
        }
        let el_frame = start.elapsed();

        let start2 = std::time::Instant::now();
        let mut bytes2 = 0usize;
        for i in 0..100_000i32 {
            let f = encode_packet(47, 256, |b| {
                b.w_varint(i);
                b.w_i16(12);
                b.w_i16(-3);
                b.w_i16(8);
                b.w_u8(64);
                b.w_u8(0);
            });
            bytes2 += f.0.len();
        }
        let el_pkt = start2.elapsed();
        println!(
            "encode small frames 100k: packet+encode_frame={el_frame:?} ({} KiB), encode_packet={el_pkt:?} ({} KiB)",
            bytes / 1024,
            bytes2 / 1024
        );
    }
}
