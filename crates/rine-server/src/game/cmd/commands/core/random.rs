//! /random (`RandomCommand`, `RandomSequences`) and the server-side RNG for
//! selectors.
//!
//! Named sequences use vanilla's algorithm: Xoroshiro128++ seeded from the
//! world seed, a salt, and the MD5 of the sequence id (`RandomSupport`).
//! Stored per-`Game` in `commands::States::random` and persisted to
//! `data/minecraft/random_sequences.dat`.

use crate::game::cmd::{lit, Commands, Ctx};
use md5::{Digest, Md5};
use rine_command::args::misc::IntRange;
use rine_command::args::Arg;
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::Text;
use rine_world::level::RandomSequencesMeta;
use std::cell::RefCell;
use std::collections::BTreeMap;

pub fn register(c: &mut Commands) {
    c.exec("random value range", |x| sample(x, false));
    c.exec("random roll range", |x| sample(x, true));
    c.exec("random value range sequence", |x| sample_seq(x, false));
    c.exec("random roll range sequence", |x| sample_seq(x, true));
    c.exec("random reset *", reset_all);
    c.exec("random reset * seed", |x| reset_all_with(x, None));
    c.exec("random reset * seed includeWorldSeed", |x| reset_all_with(x, Some(false)));
    c.exec("random reset * seed includeWorldSeed includeSequenceId", reset_all_full);
    c.exec("random reset sequence", reset_seq);
    c.exec("random reset sequence seed", reset_seq_with);
    c.exec("random reset sequence seed includeWorldSeed", reset_seq_world);
    c.exec("random reset sequence seed includeWorldSeed includeSequenceId", reset_seq_full);
}

thread_local! {
    static STATE: RefCell<u64> = RefCell::new(0x9E37_79B9_7F4A_7C15 ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1));
}

/// `RandomSequences` state: sequences plus the defaults used for new ones.
pub struct State {
    /// Sequence id to Xoroshiro128++ state (lo, hi).
    pub map: BTreeMap<String, [u64; 2]>,
    pub salt: i32,
    pub include_world_seed: bool,
    pub include_sequence_id: bool,
    pub dirty: bool,
    /// Per-world RNG state used by `@r` / `sort=random` selectors (no `thread_local`).
    world_rng: std::sync::atomic::AtomicU64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            map: BTreeMap::new(),
            salt: 0,
            include_world_seed: true,
            include_sequence_id: true,
            dirty: false,
            world_rng: std::sync::atomic::AtomicU64::new(0),
        }
    }
}

impl State {
    /// Lists all active random sequence IDs (used for `/random` tab-completion).
    pub fn sequence_ids(&self) -> Vec<String> {
        self.map.keys().cloned().collect()
    }

    /// Per-world RNG next u32 (`ServerLevel.getRandom()` equivalent for selector shuffling).
    pub fn next_world_u32(&self, world_seed: i64, tick: u64) -> u32 {
        use std::sync::atomic::Ordering;
        let cur = self.world_rng.load(Ordering::Relaxed);
        let base = if cur == 0 {
            (world_seed as u64) ^ tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ GOLDEN
        } else {
            cur
        };
        let next = base.wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.world_rng.store(next, Ordering::Relaxed);
        let mut z = next;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    }
    fn create(&self, id: &str, world_seed: i64, salt: i32, inc_world: bool, inc_seq: bool) -> [u64; 2] {
        let seed = (if inc_world { world_seed } else { 0 }) ^ salt as i64;
        make_state(seed, if inc_seq { Some(id) } else { None })
    }

    pub fn clear_with_defaults(&mut self, seed: Option<(i32, bool, bool)>) -> usize {
        if let Some((salt, w, q)) = seed {
            self.salt = salt;
            self.include_world_seed = w;
            self.include_sequence_id = q;
        }
        let n = self.map.len();
        self.map.clear();
        self.dirty = true;
        n
    }

    pub fn reset_sequence(&mut self, id: &str, world_seed: i64) {
        let st = self.create(id, world_seed, self.salt, self.include_world_seed, self.include_sequence_id);
        self.map.insert(id.to_string(), st);
        self.dirty = true;
    }

    pub fn reset_sequence_custom(&mut self, id: &str, world_seed: i64, salt: i32, inc_world: bool, inc_seq: bool) {
        let st = self.create(id, world_seed, salt, inc_world, inc_seq);
        self.map.insert(id.to_string(), st);
        self.dirty = true;
    }

    pub fn should_save(&self) -> bool {
        self.dirty || !self.map.is_empty() || self.salt != 0 || !self.include_world_seed || !self.include_sequence_id
    }

    pub fn to_meta(&self) -> RandomSequencesMeta {
        RandomSequencesMeta {
            salt: self.salt,
            include_world_seed: self.include_world_seed,
            include_sequence_id: self.include_sequence_id,
            sequences: self
                .map
                .iter()
                .map(|(k, &[lo, hi])| (k.clone(), [lo as i64, hi as i64]))
                .collect(),
        }
    }

    pub fn apply_meta(&mut self, meta: &RandomSequencesMeta) {
        self.salt = meta.salt;
        self.include_world_seed = meta.include_world_seed;
        self.include_sequence_id = meta.include_sequence_id;
        self.map.clear();
        for (k, &[lo, hi]) in &meta.sequences {
            self.map.insert(k.clone(), [lo as u64, hi as u64]);
        }
        self.dirty = false;
    }

    /// Samples one integer in `[0, bound)` from sequence `id`, creating it with current defaults if missing.
    pub fn sample_bounded(&mut self, id: &str, world_seed: i64, bound: i32) -> i32 {
        let (salt, inc_w, inc_s) = (self.salt, self.include_world_seed, self.include_sequence_id);
        let st = if let Some(existing) = self.map.get_mut(id) {
            existing
        } else {
            let init = self.create(id, world_seed, salt, inc_w, inc_s);
            self.map.entry(id.to_string()).or_insert(init)
        };
        self.dirty = true;
        bounded(|| next_long(st) as i32, bound)
    }
}

/// Fast non-cryptographic RNG (splitmix64) for shuffles.
pub fn next_u32() -> u32 {
    STATE.with(|s| {
        let mut z = s.borrow().wrapping_add(0x9E37_79B9_7F4A_7C15);
        *s.borrow_mut() = z;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 32) as u32
    })
}

/// 128 random bits (UUIDs of new boss bars).
pub fn random_u128() -> u128 {
    ((next_u32() as u128) << 96) | ((next_u32() as u128) << 64) | ((next_u32() as u128) << 32) | next_u32() as u128
}

const GOLDEN: u64 = (-7046029254386353131i64) as u64;
const SILVER: u64 = 7640891576956012809;

/// `RandomSupport.mixStafford13`.
fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul((-4658895280553007687i64) as u64);
    z = (z ^ (z >> 27)).wrapping_mul((-7723592293110705685i64) as u64);
    z ^ (z >> 31)
}

/// `new XoroshiroRandomSource(upgradeSeedTo128bitUnmixed(seed).xor(key).mixed())`.
fn make_state(seed: i64, key: Option<&str>) -> [u64; 2] {
    let mut lo = (seed as u64) ^ SILVER;
    let mut hi = lo.wrapping_add(GOLDEN);
    if let Some(k) = key {
        let h: [u8; 16] = Md5::digest(k.as_bytes()).into();
        let hash_lo = u64::from_be_bytes(h[0..8].try_into().unwrap_or([0; 8]));
        let hash_hi = u64::from_be_bytes(h[8..16].try_into().unwrap_or([0; 8]));
        lo ^= hash_lo;
        hi ^= hash_hi;
    }
    lo = mix(lo);
    hi = mix(hi);
    if lo | hi == 0 {
        return [GOLDEN, SILVER];
    }
    [lo, hi]
}

/// `Xoroshiro128PlusPlus.nextLong`.
fn next_long(s: &mut [u64; 2]) -> u64 {
    let s0 = s[0];
    let mut s1 = s[1];
    let result = s0.wrapping_add(s1).rotate_left(17).wrapping_add(s0);
    s1 ^= s0;
    s[0] = s0.rotate_left(49) ^ s1 ^ (s1 << 21);
    s[1] = s1.rotate_left(28);
    result
}

/// `RandomSource.nextInt(bound)` (Lemire-style with rejection), as in
/// `XoroshiroRandomSource`.
fn bounded(mut next_int: impl FnMut() -> i32, bound: i32) -> i32 {
    let mut bits = next_int() as u32 as u64;
    let mut mult = bits * bound as u64;
    let mut frac = mult & 0xFFFF_FFFF;
    if frac < bound as u64 {
        let start = ((!(bound as u32)).wrapping_add(1)) % bound as u32;
        while frac < start as u64 {
            bits = next_int() as u32 as u64;
            mult = bits * bound as u64;
            frac = mult & 0xFFFF_FFFF;
        }
    }
    (mult >> 32) as i32
}

fn world_seed(x: &Ctx) -> i64 {
    x.g.world_seed
}

fn sample(x: &mut Ctx, announce: bool) -> CmdResult<i32> {
    let range = match x.arg("range")? {
        Arg::IntRange(r) => *r,
        _ => IntRange::default(),
    };
    let value = roll(range, None, announce, x)?;
    Ok(value)
}

fn sample_seq(x: &mut Ctx, announce: bool) -> CmdResult<i32> {
    let range = match x.arg("range")? {
        Arg::IntRange(r) => *r,
        _ => IntRange::default(),
    };
    let id = x.id("sequence")?.to_string();
    let seed = world_seed(x);
    roll(range, Some((id, seed)), announce, x)
}

/// `RandomCommand.randomSample`.
fn roll(range: IntRange, seq: Option<(String, i64)>, announce: bool, x: &mut Ctx) -> CmdResult<i32> {
    let min = range.min.unwrap_or(i32::MIN);
    let max = range.max.unwrap_or(i32::MAX);
    let span = max as i64 - min as i64;
    if span == 0 {
        return Err(CmdError::key("commands.random.error.range_too_small"));
    }
    if span >= 2147483647 {
        return Err(CmdError::key("commands.random.error.range_too_large"));
    }
    let bound = (max - min).wrapping_add(1);
    let r = match &seq {
        Some((id, ws)) => x.g.cs.random.sample_bounded(id, *ws, bound),
        None => bounded(|| next_u32() as i32, bound),
    };
    let value = r.wrapping_add(min);
    if announce {
        let who = (*x.src.display).clone();
        let t = Text::tr("commands.random.roll", vec![who, lit(value), lit(min), lit(max)]);
        x.g.broadcast_msg(&t);
    } else {
        x.success(Text::tr("commands.random.sample.success", vec![lit(value)]), false);
    }
    Ok(value)
}

fn reset_done(x: &mut Ctx, count: usize) -> CmdResult<i32> {
    x.success(Text::tr("commands.random.reset.all.success", vec![lit(count)]), false);
    Ok(count as i32)
}

fn reset_all(x: &mut Ctx) -> CmdResult<i32> {
    let n = x.g.cs.random.clear_with_defaults(None);
    reset_done(x, n)
}

fn reset_all_with(x: &mut Ctx, inc_world: Option<bool>) -> CmdResult<i32> {
    let salt = x.int("seed")?;
    let n = x.g.cs.random.clear_with_defaults(Some((salt, inc_world.unwrap_or(true), true)));
    reset_done(x, n)
}

fn reset_all_full(x: &mut Ctx) -> CmdResult<i32> {
    let salt = x.int("seed")?;
    let w = x.bool("includeWorldSeed")?;
    let q = x.bool("includeSequenceId")?;
    let n = x.g.cs.random.clear_with_defaults(Some((salt, w, q)));
    reset_done(x, n)
}

fn reset_seq_msg(x: &mut Ctx, id: &str) -> CmdResult<i32> {
    x.success(Text::tr("commands.random.reset.success", vec![lit(id)]), false);
    Ok(1)
}

fn reset_seq(x: &mut Ctx) -> CmdResult<i32> {
    let id = x.id("sequence")?.to_string();
    let seed = world_seed(x);
    x.g.cs.random.reset_sequence(&id, seed);
    reset_seq_msg(x, &id)
}

fn reset_seq_custom(x: &mut Ctx, salt: i32, inc_world: bool, inc_seq: bool) -> CmdResult<i32> {
    let id = x.id("sequence")?.to_string();
    let seed = world_seed(x);
    x.g.cs.random.reset_sequence_custom(&id, seed, salt, inc_world, inc_seq);
    reset_seq_msg(x, &id)
}

fn reset_seq_with(x: &mut Ctx) -> CmdResult<i32> {
    let salt = x.int("seed")?;
    reset_seq_custom(x, salt, true, true)
}

fn reset_seq_world(x: &mut Ctx) -> CmdResult<i32> {
    let salt = x.int("seed")?;
    let w = x.bool("includeWorldSeed")?;
    reset_seq_custom(x, salt, w, true)
}

fn reset_seq_full(x: &mut Ctx) -> CmdResult<i32> {
    let salt = x.int("seed")?;
    let w = x.bool("includeWorldSeed")?;
    let q = x.bool("includeSequenceId")?;
    reset_seq_custom(x, salt, w, q)
}
