//! `OreFeature` (vanilla 26.3, `levelgen/feature/OreFeature` + `AbstractOreFeature`), including the
//! ellipsoid vein shape, the discard-on-air-exposure roll and the rule tests of its targets.
//! Ore writes go straight to the section (`LevelChunkSection.setBlockState(..., false)`), so they do not
//! update heightmaps.

use super::region::{Region, Tags};
use super::rng::WorldgenRng;

/// A `RuleTest` subset: the predicates ore/replacement target lists use.
#[derive(Clone, Debug)]
pub enum RuleTest {
    /// `minecraft:always_true`.
    AlwaysTrue,
    /// `minecraft:block_match`: matches any state of the block id.
    BlockMatch(u16),
    /// `minecraft:blockstate_match`: matches an exact block state id.
    BlockStateMatch(u16),
    /// `minecraft:random_block_match`: matches block id with probability.
    RandomBlockMatch { block: u16, probability: f32 },
    /// `minecraft:random_blockstate_match`: matches exact state with probability.
    RandomBlockStateMatch { state: u16, probability: f32 },
    /// `minecraft:tag_match`: the block belongs to the tag (index into `Tags`).
    TagMatch(u16),
    /// `minecraft:any_of`.
    AnyOf(Vec<RuleTest>),
    /// `minecraft:all_of`.
    AllOf(Vec<RuleTest>),
    /// `minecraft:not`.
    Not(Box<RuleTest>),
    /// `minecraft:height_match`: `min <= pos.y <= max`.
    HeightMatch { min: i32, max: i32 },
}

impl RuleTest {
    /// `RuleTest.test(state, pos, random)`.
    pub fn test(&self, blk: u16, y: i32, rng: &mut WorldgenRng, tags: &Tags) -> bool {
        match self {
            RuleTest::AlwaysTrue => true,
            RuleTest::BlockMatch(b) => tags.is_block(blk, *b),
            RuleTest::BlockStateMatch(s) => blk == *s,
            RuleTest::RandomBlockMatch { block, probability } => tags.is_block(blk, *block) && rng.next_float() < *probability,
            RuleTest::RandomBlockStateMatch { state, probability } => blk == *state && rng.next_float() < *probability,
            RuleTest::TagMatch(t) => tags.has(blk, *t),
            RuleTest::AnyOf(rules) => rules.iter().any(|r| r.test(blk, y, rng, tags)),
            RuleTest::AllOf(rules) => rules.iter().all(|r| r.test(blk, y, rng, tags)),
            RuleTest::Not(r) => !r.test(blk, y, rng, tags),
            RuleTest::HeightMatch { min, max } => *min <= y && y <= *max,
        }
    }

    fn test_static(&self, blk: u16, tags: &Tags) -> bool {
        match self {
            RuleTest::AlwaysTrue => true,
            RuleTest::BlockMatch(b) => tags.is_block(blk, *b),
            RuleTest::BlockStateMatch(s) => blk == *s,
            RuleTest::TagMatch(t) => tags.has(blk, *t),
            RuleTest::AnyOf(rules) => rules.iter().any(|r| r.test_static(blk, tags)),
            RuleTest::AllOf(rules) => rules.iter().all(|r| r.test_static(blk, tags)),
            RuleTest::Not(r) => !r.test_static(blk, tags),
            RuleTest::HeightMatch { .. } | RuleTest::RandomBlockMatch { .. } | RuleTest::RandomBlockStateMatch { .. } => false,
        }
    }

    fn is_dynamic(&self) -> bool {
        match self {
            RuleTest::HeightMatch { .. } | RuleTest::RandomBlockMatch { .. } | RuleTest::RandomBlockStateMatch { .. } => true,
            RuleTest::AnyOf(rules) | RuleTest::AllOf(rules) => rules.iter().any(RuleTest::is_dynamic),
            RuleTest::Not(r) => r.is_dynamic(),
            RuleTest::AlwaysTrue | RuleTest::BlockMatch(_) | RuleTest::BlockStateMatch(_) | RuleTest::TagMatch(_) => false,
        }
    }
}

/// `BlockReplacement`: a target predicate and the replacement state.
#[derive(Clone, Debug)]
pub struct Target {
    pub test: RuleTest,
    pub state: u16,
}

#[derive(Clone, Debug)]
pub struct OreFeature {
    pub targets: Vec<Target>,
    pub size: i32,
    pub discard_chance_on_air_exposure: f32,
    pub(crate) fast_replace: Option<Box<[u16]>>,
}

/// `Mth.ceil(float)`.
fn ceil_f(v: f32) -> i32 {
    v.ceil() as i32
}

/// `Mth.floor(double)`.
fn floor_d(v: f64) -> i32 {
    v.floor() as i32
}

impl OreFeature {
    pub(crate) fn compile_fast_table(&mut self, tags: &Tags, state_count: usize) {
        if self.targets.is_empty() || self.targets.iter().any(|t| t.test.is_dynamic()) {
            self.fast_replace = None;
            return;
        }
        let has_air_discard = self.discard_chance_on_air_exposure > 0.0;
        let mut table = vec![u16::MAX; state_count];
        for s in 0..state_count {
            let mut matched = None;
            for target in &self.targets {
                if target.test.test_static(s as u16, tags) {
                    if matched.is_none() {
                        matched = Some(target.state);
                    } else if has_air_discard {
                        self.fast_replace = None;
                        return;
                    }
                }
            }
            if let Some(repl) = matched {
                table[s] = repl;
            }
        }
        self.fast_replace = Some(table.into_boxed_slice());
    }

    /// `OreFeature.place`. Returns whether any block was placed.
    pub fn place(&self, region: &mut Region, rng: &mut WorldgenRng, origin: (i32, i32, i32)) -> bool {
        let (ox, oy, oz) = origin;
        let dir = rng.next_float() * std::f32::consts::PI;
        let spread_xy = self.size as f32 / 8.0;
        let max_radius = ceil_f((self.size as f32 / 16.0 * 2.0 + 1.0) / 2.0);
        let (sin_dir, cos_dir) = ((dir as f64).sin(), (dir as f64).cos());
        let x0 = ox as f64 + sin_dir * spread_xy as f64;
        let x1 = ox as f64 - sin_dir * spread_xy as f64;
        let z0 = oz as f64 + cos_dir * spread_xy as f64;
        let z1 = oz as f64 - cos_dir * spread_xy as f64;
        let y0 = oy as f64 + rng.next_int_bound(3) as f64 - 2.0;
        let y1 = oy as f64 + rng.next_int_bound(3) as f64 - 2.0;
        let x_start = ox - ceil_f(spread_xy) - max_radius;
        let y_start = oy - 2 - max_radius;
        if y_start > region.max_ocean_floor_wg() {
            return false;
        }
        let z_start = oz - ceil_f(spread_xy) - max_radius;
        let size_xz = 2 * (ceil_f(spread_xy) + max_radius);
        let size_y = 2 * (2 + max_radius);

        for xprobe in x_start..=x_start + size_xz {
            for zprobe in z_start..=z_start + size_xz {
                if y_start <= region.ocean_floor_wg(xprobe, zprobe) {
                    return self.do_place(region, rng, [x0, x1, z0, z1, y0, y1], [x_start, y_start, z_start], size_xz, size_y);
                }
            }
        }
        false
    }

    fn do_place(
        &self,
        region: &mut Region,
        rng: &mut WorldgenRng,
        ends: [f64; 6],
        start: [i32; 3],
        size_xz: i32,
        size_y: i32,
    ) -> bool {
        use std::mem::MaybeUninit;
        let [x0, x1, z0, z1, y0, y1] = ends;
        let [x_start, y_start, z_start] = start;
        let n = self.size as usize;
        let mut placed = 0;
        let total = (size_xz * size_y * size_xz).max(0) as usize;
        let words = total.div_ceil(64);
        let mut tested_stack = [const { MaybeUninit::<u64>::uninit() }; 64];
        let mut tested_heap = Vec::new();
        let tested: &mut [u64] = if words <= 64 {
            for slot in &mut tested_stack[..words] {
                slot.write(0);
            }
            unsafe { std::slice::from_raw_parts_mut(tested_stack.as_mut_ptr() as *mut u64, words) }
        } else {
            tested_heap.resize(words, 0);
            &mut tested_heap
        };
        // data[i] = (x, y, z, r)
        let mut data_stack = [const { MaybeUninit::<[f64; 4]>::uninit() }; 64];
        let mut data_heap = Vec::new();
        let data: &mut [[f64; 4]] = if n <= 64 {
            for (i, slot) in data_stack[..n].iter_mut().enumerate() {
                let step = i as f32 / self.size as f32;
                let xx = x0 + step as f64 * (x1 - x0);
                let yy = y0 + step as f64 * (y1 - y0);
                let zz = z0 + step as f64 * (z1 - z0);
                let ss = rng.next_double() * self.size as f64 / 16.0;
                let sin_term = crate::mth::sin((std::f32::consts::PI * step) as f64);
                let r = ((sin_term + 1.0f32) as f64 * ss + 1.0) / 2.0;
                slot.write([xx, yy, zz, r]);
            }
            unsafe { std::slice::from_raw_parts_mut(data_stack.as_mut_ptr() as *mut [f64; 4], n) }
        } else {
            data_heap.reserve_exact(n);
            for i in 0..n {
                let step = i as f32 / self.size as f32;
                let xx = x0 + step as f64 * (x1 - x0);
                let yy = y0 + step as f64 * (y1 - y0);
                let zz = z0 + step as f64 * (z1 - z0);
                let ss = rng.next_double() * self.size as f64 / 16.0;
                let sin_term = crate::mth::sin((std::f32::consts::PI * step) as f64);
                let r = ((sin_term + 1.0f32) as f64 * ss + 1.0) / 2.0;
                data_heap.push([xx, yy, zz, r]);
            }
            &mut data_heap
        };

        for i1 in 0..n.saturating_sub(1) {
            if !(data[i1][3] <= 0.0) {
                for i2 in i1 + 1..n {
                    if !(data[i2][3] <= 0.0) {
                        let dx = data[i1][0] - data[i2][0];
                        let dy = data[i1][1] - data[i2][1];
                        let dz = data[i1][2] - data[i2][2];
                        let dr = data[i1][3] - data[i2][3];
                        if dr * dr > dx * dx + dy * dy + dz * dz {
                            if dr > 0.0 {
                                data[i2][3] = -1.0;
                            } else {
                                data[i1][3] = -1.0;
                                break;
                            }
                        }
                    }
                }
            }
        }

        let y_lo = region.min_y();
        let y_hi = y_lo + region.height() - 1;
        let is_live = region.is_live();
        let (r_min_x, r_max_x, r_min_z, r_max_z) = region.bounds_xz();
        let (rcx, rcz) = region.chunk_coords();
        let step_z = size_xz * size_y;
        let no_air_discard = self.discard_chance_on_air_exposure <= 0.0;
        let fast_tbl = self.fast_replace.as_deref();

        for d in &*data {
            let r = d[3];
            if r < 0.0 {
                continue;
            }
            let (xx, yy, zz) = (d[0], d[1], d[2]);
            let mut x_min = floor_d(xx - r).max(x_start);
            let mut y_min = floor_d(yy - r).max(y_start);
            let mut z_min = floor_d(zz - r).max(z_start);
            let mut x_max = floor_d(xx + r).max(x_min);
            let mut y_max = floor_d(yy + r).max(y_min);
            let mut z_max = floor_d(zz + r).max(z_min);
            y_min = y_min.max(y_lo);
            y_max = y_max.min(y_hi);
            if y_min > y_max {
                continue;
            }
            if !is_live {
                x_min = x_min.max(r_min_x);
                x_max = x_max.min(r_max_x);
                z_min = z_min.max(r_min_z);
                z_max = z_max.min(r_max_z);
                if x_min > x_max || z_min > z_max {
                    continue;
                }
            }

            for x in x_min..=x_max {
                let xd = (x as f64 + 0.5 - xx) / r;
                let xd2 = xd * xd;
                if xd2 >= 1.0 {
                    continue;
                }
                let dx_chunk = ((x >> 4) - rcx + 1) as usize;
                let lx = (x & 15) as usize;
                for y in y_min..=y_max {
                    let yd = (y as f64 + 0.5 - yy) / r;
                    let xy2 = xd2 + yd * yd;
                    if xy2 >= 1.0 {
                        continue;
                    }
                    let y_off = ((y - y_lo) as usize) * 256;
                    let bit_xy = (x - x_start) + (y - y_start) * size_xz;
                    for z in z_min..=z_max {
                        let zd = (z as f64 + 0.5 - zz) / r;
                        if !(xy2 + zd * zd < 1.0) {
                            continue;
                        }
                        let bit = (bit_xy + (z - z_start) * step_z) as usize;
                        let w = bit >> 6;
                        let m = 1u64 << (bit & 63);
                        if (tested[w] & m) != 0 {
                            continue;
                        }
                        tested[w] |= m;
                        if is_live {
                            if !region.ensure_can_write(x, y, z) {
                                continue;
                            }
                            let state = region.get_block(x, y, z);
                            for target in &self.targets {
                                if target.test.test(state, y, rng, &region.tags)
                                    && (no_air_discard || self.should_skip_air_check(rng) || !region.is_adjacent_to_air(x, y, z))
                                {
                                    region.set_block_in_section(x, y, z, target.state);
                                    placed += 1;
                                    break;
                                }
                            }
                        } else {
                            let c = ((z >> 4) - rcz + 1) as usize * 3 + dx_chunk;
                            let bi = y_off + ((z & 15) as usize) * 16 + lx;
                            let state = region.block_at_slot(c, bi);
                            if let Some(tbl) = fast_tbl {
                                let repl = tbl[state as usize];
                                if repl != u16::MAX
                                    && (no_air_discard || self.should_skip_air_check(rng) || !region.is_adjacent_to_air_at(c, bi, x, y, z))
                                {
                                    region.set_block_at_slot(c, bi, (x, y, z), repl);
                                    placed += 1;
                                }
                            } else {
                                for target in &self.targets {
                                    if target.test.test(state, y, rng, &region.tags)
                                        && (no_air_discard || self.should_skip_air_check(rng) || !region.is_adjacent_to_air_at(c, bi, x, y, z))
                                    {
                                        region.set_block_at_slot(c, bi, (x, y, z), target.state);
                                        placed += 1;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        placed > 0
    }

    /// `shouldSkipAirCheck`: draws a float only when the chance is strictly between 0 and 1.
    fn should_skip_air_check(&self, rng: &mut WorldgenRng) -> bool {
        let d = self.discard_chance_on_air_exposure;
        d <= 0.0 || (!(d >= 1.0) && rng.next_float() >= d)
    }
}
