//! Block state properties by arithmetic on the state id, with no string work
//! at run time. Property names are a fixed enum (`Pr`); enum values (like
//! "north", "straight") are interned to small ids once (`vid`).
//!
//! Add a property by appending a variant to `Pr` and its name to `NAMES`.

use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Pr {
    Age,
    Moisture,
    Distance,
    Persistent,
    Layers,
    Snowy,
    Lit,
    Stage,
    Hatch,
    Eggs,
    Bites,
    Candles,
    Level,
    Shape,
    Facing,
    Half,
    North,
    East,
    South,
    West,
    Up,
    Down,
    Waterlogged,
    InWall,
    Open,
    Hinge,
    Axis,
    Powered,
    Type,
    Attached,
    Hydration,
    Berries,
    Thickness,
    VerticalDirection,
    Leaves,
    Charges,
    Unstable,
    Bottom,
    Hanging,
    Tilt,
    Pickles,
    Rotation,
    HasRecord,
    HasBook,
    Drag,
    Dusted,
    FlowerAmount,
    SegmentAmount,
    HoneyLevel,
    Occupied,
    Part,
    Face,
    Power,
    Attachment,
    Disarmed,
    Conditional,
    Mode,
    Triggered,
    Enabled,
    Inverted,
    Extended,
    Short,
    Note,
    Instrument,
    Delay,
    Locked,
    Bloom,
    CanSummon,
}

const NAMES: &[&str] = &[
    "age",
    "moisture",
    "distance",
    "persistent",
    "layers",
    "snowy",
    "lit",
    "stage",
    "hatch",
    "eggs",
    "bites",
    "candles",
    "level",
    "shape",
    "facing",
    "half",
    "north",
    "east",
    "south",
    "west",
    "up",
    "down",
    "waterlogged",
    "in_wall",
    "open",
    "hinge",
    "axis",
    "powered",
    "type",
    "attached",
    "hydration",
    "berries",
    "thickness",
    "vertical_direction",
    "leaves",
    "charges",
    "unstable",
    "bottom",
    "hanging",
    "tilt",
    "pickles",
    "rotation",
    "has_record",
    "has_book",
    "drag",
    "dusted",
    "flower_amount",
    "segment_amount",
    "honey_level",
    "occupied",
    "part",
    "face",
    "power",
    "attachment",
    "disarmed",
    "conditional",
    "mode",
    "triggered",
    "enabled",
    "inverted",
    "extended",
    "short",
    "note",
    "instrument",
    "delay",
    "locked",
    "bloom",
    "can_summon",
];

const NPR: usize = 68;
const MAXV: usize = 32;

struct Ph {
    min_state: u32,
    stride: u32,
    n: u32,
    stride_recip: u64,
    n_recip: u64,
    int_table_complete: bool,
    int_idx: [u8; MAXV],
    /// Integer value of each index (numbers as written, true=1, false=0, enums by index).
    ints: [i16; MAXV],
    /// Interned value id of each index.
    vids: [u8; MAXV],
}

#[inline]
fn recip(d: u32) -> u64 {
    ((1u64 << 32) + d as u64 - 1) / d as u64
}

#[inline]
fn fast_div(x: u32, r: u64) -> u32 {
    ((x as u64 * r) >> 32) as u32
}

struct Tables {
    state_block: Vec<u16>,
    handles: Vec<[u16; NPR]>,
    ph: Vec<Ph>,
    values: Vec<String>,
}

fn tables() -> &'static Tables {
    static T: OnceLock<Tables> = OnceLock::new();
    T.get_or_init(build)
}

fn build() -> Tables {
    debug_assert_eq!(NAMES.len(), NPR);
    let b = &rine_data::get().blocks;
    let state_block = b.states.iter().map(|s| s.block).collect();
    let mut values: Vec<String> = Vec::new();
    let intern = |v: &str, values: &mut Vec<String>| -> u8 {
        match values.iter().position(|x| x == v) {
            Some(i) => i as u8,
            None => {
                values.push(v.to_string());
                assert!(values.len() < 256, "too many distinct property values");
                (values.len() - 1) as u8
            }
        }
    };
    let mut handles = Vec::with_capacity(b.blocks.len());
    let mut ph = Vec::new();
    for blk in &b.blocks {
        let mut h = [u16::MAX; NPR];
        for p in &blk.props {
            let Some(pi) = NAMES.iter().position(|n| *n == p.name) else { continue };
            assert!(p.values.len() <= MAXV);
            let mut ints = [0i16; MAXV];
            let mut vids = [0u8; MAXV];
            let mut int_idx = [255u8; MAXV];
            let mut int_table_complete = true;
            for (i, v) in p.values.iter().enumerate() {
                let iv = match v.as_str() {
                    "true" => 1,
                    "false" => 0,
                    s => s.parse::<i16>().unwrap_or(i as i16),
                };
                ints[i] = iv;
                if iv >= 0 && (iv as usize) < MAXV {
                    if int_idx[iv as usize] == 255 {
                        int_idx[iv as usize] = i as u8;
                    }
                } else {
                    int_table_complete = false;
                }
                vids[i] = intern(v, &mut values);
            }
            let n = p.values.len() as u32;
            h[pi] = ph.len() as u16;
            ph.push(Ph {
                min_state: blk.min_state,
                stride: p.stride,
                n,
                stride_recip: recip(p.stride),
                n_recip: recip(n),
                int_table_complete,
                int_idx,
                ints,
                vids,
            });
        }
        handles.push(h);
    }
    Tables { state_block, handles, ph, values }
}

#[inline]
fn handle(st: u16, p: Pr) -> Option<&'static Ph> {
    let t = tables();
    let b = t.state_block[st as usize] as usize;
    let h = t.handles[b][p as usize];
    if h == u16::MAX {
        None
    } else {
        Some(&t.ph[h as usize])
    }
}

#[inline]
fn index_of(ph: &Ph, st: u16) -> u32 {
    let q = fast_div(st as u32 - ph.min_state, ph.stride_recip);
    q - fast_div(q, ph.n_recip) * ph.n
}

#[inline]
fn with_index(ph: &Ph, st: u16, i: u32) -> u16 {
    let cur = index_of(ph, st);
    (st as u32 - cur * ph.stride + i * ph.stride) as u16
}

/// Interned id of a property value string ("north", "true", "3").
/// Call at init time; unknown values give 255.
pub fn vid(v: &str) -> u8 {
    tables().values.iter().position(|x| x == v).map(|i| i as u8).unwrap_or(255)
}

#[inline]
pub fn has(st: u16, p: Pr) -> bool {
    handle(st, p).is_some()
}

/// Integer value (numbers as written, booleans 1/0, enums by index); -1 if absent.
#[inline]
pub fn geti(st: u16, p: Pr) -> i32 {
    match handle(st, p) {
        Some(ph) => ph.ints[index_of(ph, st) as usize] as i32,
        None => -1,
    }
}

/// `st` with the property set to the integer value `v`; unchanged if absent or invalid.
#[inline]
pub fn seti(st: u16, p: Pr, v: i32) -> u16 {
    let Some(ph) = handle(st, p) else { return st };
    let idx = if ph.int_table_complete {
        if (v as u32) < MAXV as u32 {
            ph.int_idx[v as usize]
        } else {
            255
        }
    } else {
        ph.ints[..ph.n as usize].iter().position(|&x| x as i32 == v).map(|i| i as u8).unwrap_or(255)
    };
    if idx == 255 { st } else { with_index(ph, st, idx as u32) }
}

#[inline]
pub fn getb(st: u16, p: Pr) -> bool {
    geti(st, p) == 1
}

#[inline]
pub fn setb(st: u16, p: Pr, v: bool) -> u16 {
    seti(st, p, v as i32)
}

/// Interned value id (compare with `vid("...")`); 255 if absent.
#[inline]
pub fn getv(st: u16, p: Pr) -> u8 {
    match handle(st, p) {
        Some(ph) => ph.vids[index_of(ph, st) as usize],
        None => 255,
    }
}

/// `st` with the property set to the value id `v`; unchanged if absent or invalid.
#[inline]
pub fn setv(st: u16, p: Pr, v: u8) -> u16 {
    let Some(ph) = handle(st, p) else { return st };
    match ph.vids[..ph.n as usize].iter().position(|&x| x == v) {
        Some(i) => with_index(ph, st, i as u32),
        None => st,
    }
}

/// Value string (for messages and tests, not for hot paths).
pub fn name(st: u16, p: Pr) -> Option<&'static str> {
    let ph = handle(st, p)?;
    Some(tables().values[ph.vids[index_of(ph, st) as usize] as usize].as_str())
}

/// Number of values of the property in this block (0 if absent).
pub fn count(st: u16, p: Pr) -> u32 {
    handle(st, p).map(|ph| ph.n).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_and_bool_and_enum() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let wheat = b.default_state("wheat");
        assert_eq!(geti(wheat, Pr::Age), 0);
        let w5 = seti(wheat, Pr::Age, 5);
        assert_eq!(geti(w5, Pr::Age), 5);
        assert_eq!(b.get_prop(w5, "age"), Some("5"));
        let leaves = b.default_state("oak_leaves");
        assert_eq!(geti(leaves, Pr::Distance), 7);
        let l1 = setb(seti(leaves, Pr::Distance, 1), Pr::Persistent, true);
        assert_eq!(b.get_prop(l1, "distance"), Some("1"));
        assert_eq!(b.get_prop(l1, "persistent"), Some("true"));
        let stairs = b.default_state("oak_stairs");
        let s = setv(stairs, Pr::Shape, vid("outer_left"));
        assert_eq!(b.get_prop(s, "shape"), Some("outer_left"));
        assert_eq!(name(s, Pr::Shape), Some("outer_left"));
        assert_eq!(getv(s, Pr::Shape), vid("outer_left"));
        assert!(!has(wheat, Pr::Shape));
        assert_eq!(seti(wheat, Pr::Age, 99), wheat);
    }

    #[test]
    fn props_fast_div_and_setters_match_exact_all_states() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let t = tables();
        for st_u32 in 0..b.states.len() {
            let st = st_u32 as u16;
            let blk = t.state_block[st_u32] as usize;
            let row = t.handles[blk];
            for &h in &row {
                if h == u16::MAX {
                    continue;
                }
                let ph = &t.ph[h as usize];
                let exact_idx = ((st as u32 - ph.min_state) / ph.stride) % ph.n;
                assert_eq!(index_of(ph, st), exact_idx, "st={st}");
                assert_eq!(with_index(ph, st, exact_idx), st);
            }
            for p_idx in 0..NPR {
                // SAFETY: NPR == 66 matches the Pr #[repr(u8)] enum range 0..66.
                let pr: Pr = unsafe { std::mem::transmute(p_idx as u8) };
                if let Some(ph) = handle(st, pr) {
                    for &v in &ph.ints[..ph.n as usize] {
                        let expected_idx = ph.ints[..ph.n as usize].iter().position(|&x| x == v).unwrap() as u32;
                        let expected = with_index(ph, st, expected_idx);
                        assert_eq!(seti(st, pr, v as i32), expected, "st={st} pr={pr:?} v={v}");
                    }
                    assert_eq!(seti(st, pr, -1), st);
                    assert_eq!(seti(st, pr, 99), st);
                }
            }
        }
    }

    #[test]
    #[ignore]
    fn bench_props_10m() {
        use std::hint::black_box;
        use std::time::Instant;

        rine_data::init();
        let b = &rine_data::get().blocks;
        let samples = [
            b.default_state("wheat"),
            b.default_state("oak_leaves"),
            b.default_state("oak_stairs"),
            b.default_state("fire"),
            b.default_state("farmland"),
        ];
        let shape_vid = vid("outer_left");
        let t0 = Instant::now();
        let mut acc = 0u64;
        for i in 0..10_000_000u32 {
            let st = black_box(samples[(i & 3) as usize]);
            let a = seti(st, Pr::Age, (i & 7) as i32);
            let s = setv(samples[2], Pr::Shape, shape_vid);
            let l = setb(a, Pr::Waterlogged, (i & 1) != 0);
            acc += geti(l, Pr::Age) as u64 + getv(s, Pr::Shape) as u64 + getb(samples[1], Pr::Persistent) as u64;
        }
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("bench_props_10m: {ms:.3}ms (acc={acc})");
    }
}
