//! MaterialSystem.buildSurface (vanilla 26.3): walks every column top-down, evaluates the surface rule
//! tree per solid block with the MaterialRuleContext state, and runs the eroded-badlands and
//! frozen-ocean extensions. Heights follow the WORLD_SURFACE_WG heightmap, updated by every placed block.

use crate::volume::Vol;
use crate::overworld::blocks::{Blk, AIR};
use crate::overworld::rules::{Cond, OreVein, Rule};
use crate::overworld::{BiomeMap, Overworld, Samplers};
use crate::random::{AnyRng, Rng};

/// `DimensionType.WAY_BELOW_MIN_Y` = `MIN_Y << 4`.
const WAY_BELOW_MIN_Y: i32 = -32512;

fn is_stone(o: &Overworld, b: Blk) -> bool {
    b != AIR && !o.interner().is_fluid(b)
}

fn java_round(v: f32) -> i32 {
    ((v as f64) + 0.5).floor() as i32
}

fn map_d(value: f64, from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> f64 {
    let alpha = (value - from_min) / (from_max - from_min);
    to_min + alpha * (to_max - to_min)
}

enum OreState {
    Uninit,
    Empty,
    Active {
        vol: Vol,
        density: Vec<f32>,
        richness: Option<Vec<f32>>,
        active_y_min: i32,
        active_y_max: i32,
    },
}

const MAX_ORE_VEINS: usize = 4;

struct Eval<'a, 'b> {
    o: &'a Overworld,
    s: &'b mut Samplers<'a>,
    biomes: &'b BiomeMap<'a>,
    cx: i32,
    cz: i32,
    min_y: i32,
    max_y: i32,
    h: usize,
    blocks: &'b mut [u16],
    heights: &'b mut [i32; 256],
    narrow: Vol,
    prelim_vol: Vol,
    prelim: &'b mut Option<Vec<f32>>,
    surf_noise: Option<&'b [f32; 256]>,
    ore: [OreState; MAX_ORE_VEINS],
    empty_ore_mask: u8,
    col_biomes: (&'b [u16], &'b [u16], &'b [u16], &'b [u16]),
    quart_masks: [u128; 36],
    all_under_128: bool,
    col_biomes_mask: u128,
    col_uniform_biome: u16,
    // MaterialRuleContext state.
    block_x: i32,
    block_z: i32,
    grad_x: i32,
    grad_z: i32,
    surface_depth: i32,
    min_surface: Option<i32>,
    block_y: i32,
    stone_above: i32,
    stone_below: i32,
    water_height: i32,
    /// `MaterialRuleContext` memoizes the biome per block (`biome` supplier reset by `updateY`) and the
    /// column values per `updateXZ`; the rule tree asks for them many times per block.
    biome_memo: (i32, i32, i32, u16),
    noise2d_memo: ([(usize, f64); 16], usize, i32, i32),
}

impl<'a, 'b> Eval<'a, 'b> {
    #[inline]
    fn get(&self, bx: i32, by: i32, bz: i32) -> Blk {
        if by < self.min_y || by > self.max_y {
            return AIR;
        }
        let lx = bx - self.cx * 16;
        let lz = bz - self.cz * 16;
        let col = (lz * 16 + lx) as usize;
        Blk(self.blocks[col * self.h + (by - self.min_y) as usize])
    }

    /// `BlockColumn.setBlock` on the proto chunk: bounds-checked, updates WORLD_SURFACE_WG.
    #[inline]
    fn set(&mut self, bx: i32, by: i32, bz: i32, b: Blk) {
        if by < self.min_y || by > self.max_y {
            return;
        }
        let lx = bx - self.cx * 16;
        let lz = bz - self.cz * 16;
        let col = (lz * 16 + lx) as usize;
        self.blocks[col * self.h + (by - self.min_y) as usize] = b.0;
        if b != AIR {
            let col = (lx * 16 + lz) as usize;
            if by >= self.heights[col] {
                self.heights[col] = by + 1;
            }
        }
    }

    fn height(&self, lx: i32, lz: i32) -> i32 {
        self.heights[(lx * 16 + lz) as usize]
    }

    fn noise(&self, idx: usize, x: f64, y: f64, z: f64) -> f64 {
        self.o.tree().noises[idx].get_value(x, y, z) as f64
    }

    /// A 2D noise (y = 0) at a column, memoized for the current column.
    #[inline]
    fn noise2d(&mut self, idx: usize, bx: i32, bz: i32) -> f64 {
        if self.noise2d_memo.2 == bx && self.noise2d_memo.3 == bz {
            for &(k, v) in &self.noise2d_memo.0[..self.noise2d_memo.1] {
                if k == idx {
                    return v;
                }
            }
        } else {
            self.noise2d_memo.1 = 0;
            self.noise2d_memo.2 = bx;
            self.noise2d_memo.3 = bz;
        }
        let v = if idx == self.o.noises.surface {
            if let Some(buf) = self.surf_noise {
                let lx = bx - self.cx * 16;
                let lz = bz - self.cz * 16;
                if (lx as u32) < 16 && (lz as u32) < 16 {
                    buf[self.prelim_vol.index(lx, 0, lz)] as f64
                } else {
                    self.noise(idx, bx as f64, 0.0, bz as f64)
                }
            } else {
                self.noise(idx, bx as f64, 0.0, bz as f64)
            }
        } else {
            self.noise(idx, bx as f64, 0.0, bz as f64)
        };
        if self.noise2d_memo.1 < self.noise2d_memo.0.len() {
            let len = self.noise2d_memo.1;
            self.noise2d_memo.0[len] = (idx, v);
            self.noise2d_memo.1 = len + 1;
        }
        v
    }

    /// `BiomeManager.getBiome` at a block, memoized for the last block asked.
    #[inline]
    fn biome(&mut self, bx: i32, by: i32, bz: i32) -> u16 {
        let (mx, my, mz, b) = self.biome_memo;
        if (mx, my, mz) == (bx, by, bz) {
            return b;
        }
        let b = if bx == self.block_x && bz == self.block_z && self.col_uniform_biome != u16::MAX {
            self.col_uniform_biome
        } else if bx == self.block_x && bz == self.block_z && !self.col_biomes.0.is_empty() {
            self.biomes.fiddled_with_slices(bx, by, bz, self.col_biomes)
        } else {
            self.biomes.fiddled(bx, by, bz)
        };
        self.biome_memo = (bx, by, bz, b);
        b
    }

    fn surface_depth_at(&mut self, bx: i32, bz: i32) -> i32 {
        let nv = self.noise2d(self.o.noises.surface, bx, bz);
        let mut r = self.o.root_random().at(bx, 0, bz);
        let v = nv * 2.75 + 3.0 + r.next_double() * 0.25;
        v as i32
    }

    fn update_xz(
        &mut self,
        bx: i32,
        bz: i32,
        gx: i32,
        gz: i32,
        col_biomes: (&'b [u16], &'b [u16], &'b [u16], &'b [u16]),
    ) {
        self.block_x = bx;
        self.block_z = bz;
        self.grad_x = gx;
        self.grad_z = gz;
        self.col_biomes = col_biomes;
        let ix = ((bx - 2) >> 2) - (self.cx * 4 - 1);
        let iz = ((bz - 2) >> 2) - (self.cz * 4 - 1);
        if self.all_under_128 && (0..=4).contains(&ix) && (0..=4).contains(&iz) {
            let idx = iz as usize * 6 + ix as usize;
            let m = self.quart_masks[idx]
                | self.quart_masks[idx + 1]
                | self.quart_masks[idx + 6]
                | self.quart_masks[idx + 7];
            self.col_biomes_mask = m;
            self.col_uniform_biome = if m.count_ones() == 1 {
                m.trailing_zeros() as u16
            } else {
                u16::MAX
            };
        } else {
            self.col_biomes_mask = 0;
            self.col_uniform_biome = u16::MAX;
        }
        self.surface_depth = self.surface_depth_at(bx, bz);
        self.min_surface = None;
    }

    fn update_y(&mut self, stone_above: i32, stone_below: i32, water_height: i32, by: i32) {
        self.block_y = by;
        self.stone_above = stone_above;
        self.stone_below = stone_below;
        self.water_height = water_height;
    }

    /// `MaterialRuleContext.getMinSurfaceLevel`.
    fn min_surface_level(&mut self) -> i32 {
        if let Some(v) = self.min_surface {
            return v;
        }
        if self.prelim.is_none() {
            let mut buf = self.s.ctx.take_buf(self.prelim_vol.size());
            if self.o.prelim_from_surface_grid {
                let v00 = self.biomes.climates[4].surface[0] as f32;
                let v10 = self.biomes.climates[5].surface[0] as f32;
                let v01 = self.biomes.climates[7].surface[0] as f32;
                let v11 = self.biomes.climates[8].surface[0] as f32;
                let inv_xz = 1.0f32 / 16.0f32;
                for z in 0..16 {
                    let az = z as f32 * inv_xz;
                    let v0_ = crate::mth::lerp(az, v00, v01);
                    let v1_ = crate::mth::lerp(az, v10, v11);
                    for x in 0..16 {
                        let ax = x as f32 * inv_xz;
                        buf[(z * 16 + x) as usize] = crate::mth::lerp(ax, v0_, v1_);
                    }
                }
            } else {
                self.s.volume(self.o.router.preliminary_surface, &self.prelim_vol, &mut buf);
            }
            *self.prelim = Some(buf);
        }
        let lx = self.block_x - self.cx * 16;
        let lz = self.block_z - self.cz * 16;
        let level = self.prelim.as_ref().expect("filled")[self.prelim_vol.index(lx, 0, lz)];
        let v = (level as f64).floor() as i32 + self.surface_depth - 8;
        self.min_surface = Some(v);
        v
    }

    fn surface_secondary(&mut self, bx: i32, bz: i32) -> f64 {
        self.noise2d(self.o.noises.surface_secondary, bx, bz)
    }

    /// `MaterialSystem.getBand`.
    fn band(&mut self, bx: i32, by: i32, bz: i32) -> Blk {
        let offset = java_round(self.noise2d(self.o.noises.clay_bands_offset, bx, bz) as f32 * 4.0f32);
        let len = 192;
        let i = (by + offset + len).rem_euclid(len);
        self.o.bands()[i as usize]
    }

    fn warm(&mut self, bx: i32, by: i32, bz: i32) -> bool {
        let biome = self.biome(bx, by, bz);
        self.o
            .biome_source()
            .warm_enough_to_rain(biome, bx, by, bz, self.o.sea_level())
    }

    fn ensure_ore_buffer(&mut self, v: OreVein) -> usize {
        let slot = v.slot as usize;
        debug_assert!(slot < MAX_ORE_VEINS);
        if !matches!(self.ore[slot], OreState::Uninit) {
            return slot;
        }
        let mut y0 = self.narrow.my.max(v.y_min);
        let y1 = (self.narrow.my + self.narrow.sy).min(v.y_max);
        let state = if y0 >= y1 {
            self.empty_ore_mask |= 1u8 << slot;
            OreState::Empty
        } else if let Some(fc) = v.fast_check {
            let full_ore_vol = Vol::new(self.narrow.sx, y1 - y0, self.narrow.sz, self.narrow.mx, y0, self.narrow.mz);
            let coarse_range = fc
                .toggle_coarse
                .and_then(|(tid, need_ge)| self.s.tree.eval_toggle_coarse_y_range(tid, &mut self.s.ctx, &full_ore_vol, need_ge, 0.39));
            let ore_vol = match coarse_range {
                Some(None) => {
                    self.empty_ore_mask |= 1u8 << slot;
                    self.ore[slot] = OreState::Empty;
                    return slot;
                }
                Some(Some((ty0, ty1))) => {
                    y0 = ty0;
                    Vol::new(self.narrow.sx, ty1 - ty0, self.narrow.sz, self.narrow.mx, ty0, self.narrow.mz)
                }
                None => full_ore_vol,
            };
            let mut inner_buf = self.s.ctx.take_buf(ore_vol.size());
            self.s.volume(fc.inner, &ore_vol, &mut inner_buf);
                let sy_full = ore_vol.sy as usize;
                let cols = (ore_vol.sx * ore_vol.sz) as usize;
                let mut lo_iy = ore_vol.sy;
                let mut hi_iy = -1i32;
                for col in 0..cols {
                    let base = col * sy_full;
                    for iy in 0..sy_full {
                        let val = inner_buf[base + iy];
                        if val >= fc.inner_min && val < fc.inner_max {
                            let yi = iy as i32;
                            lo_iy = lo_iy.min(yi);
                            hi_iy = hi_iy.max(yi);
                        }
                    }
                }
                if hi_iy < 0 {
                    self.s.ctx.put_buf(inner_buf);
                    self.empty_ore_mask |= 1u8 << slot;
                    OreState::Empty
                } else {
                    let active_y_min = y0 + lo_iy;
                    let active_y_max = y0 + hi_iy + 1;
                    let active_vol = Vol::new(
                        self.narrow.sx,
                        active_y_max - active_y_min,
                        self.narrow.sz,
                        self.narrow.mx,
                        active_y_min,
                        self.narrow.mz,
                    );
                    let mut outer_buf = self.s.ctx.take_buf(active_vol.size());
                    self.s.volume(fc.outer, &active_vol, &mut outer_buf);
                    let sy_act = active_vol.sy as usize;
                    let off = lo_iy as usize;
                    let mut any_pos = false;
                    for col in 0..cols {
                        let ib = col * sy_full + off;
                        let ob = col * sy_act;
                        for iy in 0..sy_act {
                            let iv = inner_buf[ib + iy];
                            let ov = outer_buf[ob + iy];
                            if ov >= fc.outer_min && ov < fc.outer_max && iv >= fc.inner_min && iv < fc.inner_max {
                                outer_buf[ob + iy] = fc.pos_val;
                                any_pos = true;
                            } else {
                                outer_buf[ob + iy] = fc.neg_val;
                            }
                        }
                    }
                    self.s.ctx.put_buf(inner_buf);
                    if !any_pos {
                        self.s.ctx.put_buf(outer_buf);
                        self.empty_ore_mask |= 1u8 << slot;
                        OreState::Empty
                    } else {
                        OreState::Active {
                            vol: active_vol,
                            density: outer_buf,
                            richness: None,
                            active_y_min,
                            active_y_max,
                        }
                    }
                }
        } else {
            let ore_vol = Vol::new(self.narrow.sx, y1 - y0, self.narrow.sz, self.narrow.mx, y0, self.narrow.mz);
            let mut density = self.s.ctx.take_buf(ore_vol.size());
            self.s.volume(v.density, &ore_vol, &mut density);
            if !density.iter().any(|&d| d > 0.0) {
                self.s.ctx.put_buf(density);
                self.empty_ore_mask |= 1u8 << slot;
                OreState::Empty
            } else {
                OreState::Active {
                    vol: ore_vol,
                    density,
                    richness: None,
                    active_y_min: y0,
                    active_y_max: y1,
                }
            }
        };
        self.ore[slot] = state;
        slot
    }

    fn ore_vein(&mut self, v: OreVein, bx: i32, by: i32, bz: i32) -> Option<Blk> {
        if by < v.y_min || by >= v.y_max {
            return None;
        }
        let ore_idx = self.ensure_ore_buffer(v);
        let index;
        let density = match &self.ore[ore_idx] {
            OreState::Uninit => unreachable!(),
            OreState::Empty => return None,
            OreState::Active { vol, density, active_y_min, active_y_max, .. } => {
                if by < *active_y_min || by >= *active_y_max {
                    return None;
                }
                index = vol.index_of_block(bx, by, bz);
                match index {
                    Some(i) => density[i],
                    None => self.s.value(v.density, bx, by, bz),
                }
            }
        };
        if density <= 0.0 {
            return None;
        }
        let mut random: AnyRng = v.rng.at(bx, by, bz);
        if random.next_float() > density {
            return None;
        }
        let richness = match index {
            Some(i) => match &mut self.ore[ore_idx] {
                OreState::Active { vol, richness, .. } => {
                    let r_buf = richness.get_or_insert_with(|| {
                        let mut buf = self.s.ctx.take_buf(vol.size());
                        self.s.volume(v.richness, vol, &mut buf);
                        buf
                    });
                    r_buf[i]
                }
                OreState::Empty | OreState::Uninit => unreachable!(),
            },
            None => self.s.value(v.richness, bx, by, bz),
        };
        if random.next_float() < richness && self.s.value(v.filler_gap, bx, by, bz) < 0.0 {
            if random.next_float() < v.raw_ore_chance {
                Some(v.raw_ore)
            } else {
                Some(v.ore)
            }
        } else {
            Some(v.filler)
        }
    }

    fn eval_cond(&mut self, c: u32, bx: i32, by: i32, bz: i32) -> bool {
        let o = self.o;
        match &o.conds[c as usize] {
            Cond::Biome(set) => {
                if bx == self.block_x && bz == self.block_z && self.col_biomes_mask != 0 && set.is_empty_extra() {
                    let sm = set.mask();
                    if (sm & self.col_biomes_mask) == 0 {
                        return false;
                    }
                    if (self.col_biomes_mask & !sm) == 0 {
                        return true;
                    }
                }
                let biome = self.biome(bx, by, bz);
                set.contains(biome)
            }
            Cond::NoiseThreshold { noise, min, max, is_3d } => {
                let value = if *is_3d { self.noise(*noise, bx as f64, by as f64, bz as f64) } else { self.noise2d(*noise, bx, bz) };
                value >= *min && value <= *max
            }
            Cond::VerticalGradient { rng, true_at, false_at } => {
                if by <= *true_at {
                    return true;
                }
                if by >= *false_at {
                    return false;
                }
                let probability = map_d(by as f64, *true_at as f64, *false_at as f64, 1.0, 0.0);
                let mut r = rng.at(bx, by, bz);
                (r.next_float() as f64) < probability
            }
            Cond::YAbove {
                anchor,
                multiplier,
                add_stone_depth,
            } => {
                let stone = if *add_stone_depth { self.stone_above } else { 0 };
                by + stone >= *anchor + self.surface_depth * *multiplier
            }
            Cond::Water {
                offset,
                multiplier,
                add_stone_depth,
            } => {
                if self.water_height == i32::MIN {
                    return true;
                }
                let stone = if *add_stone_depth { self.stone_above } else { 0 };
                by + stone >= self.water_height + *offset + self.surface_depth * *multiplier
            }
            Cond::Temperature => !self.warm(bx, by, bz),
            Cond::Steep => self.grad_x <= -4 || self.grad_z >= 4,
            Cond::Hole => self.surface_depth <= 0,
            Cond::AbovePreliminary => by >= self.min_surface_level(),
            Cond::StoneDepth {
                offset,
                add_surface_depth,
                secondary_range,
                ceiling,
            } => {
                let stone_depth = if *ceiling { self.stone_below } else { self.stone_above };
                let surface = if *add_surface_depth { self.surface_depth } else { 0 };
                let secondary = if *secondary_range == 0 {
                    0
                } else {
                    map_d(self.surface_secondary(bx, bz), -1.0, 1.0, 0.0, *secondary_range as f64) as i32
                };
                stone_depth <= 1 + *offset + surface + secondary
            }
            Cond::Not(inner) => {
                let inner = *inner;
                !self.eval_cond(inner, bx, by, bz)
            }
        }
    }

    #[inline]
    fn eff_underground_range(&self, r: u32) -> Option<(i32, i32)> {
        let m = &self.o.rule_meta[r as usize];
        if m.needs_above_prelim {
            return None;
        }
        if m.has_biome_req && self.col_biomes_mask != 0 && (self.col_biomes_mask & m.biome_mask) == 0 {
            return None;
        }
        let mut lo = m.y_min;
        let mut hi = m.y_max;
        if let Some(slot) = m.ore_slot {
            match &self.ore[slot as usize] {
                OreState::Empty => return None,
                OreState::Active { active_y_min, active_y_max, .. } => {
                    lo = lo.max(*active_y_min);
                    hi = hi.min(*active_y_max - 1);
                }
                OreState::Uninit => {}
            }
        }
        (lo <= hi).then_some((lo, hi))
    }

    #[inline]
    fn rule_pruned(&self, r: u32, by: i32) -> bool {
        let m = &self.o.rule_meta[r as usize];
        if by < m.y_min || by > m.y_max {
            return true;
        }
        if m.has_biome_req && self.col_biomes_mask != 0 && (self.col_biomes_mask & m.biome_mask) == 0 {
            return true;
        }
        if m.needs_above_prelim && self.min_surface.is_some_and(|ms| by < ms) {
            return true;
        }
        if let Some(slot) = m.ore_slot {
            match &self.ore[slot as usize] {
                OreState::Empty => return true,
                OreState::Active { active_y_min, active_y_max, .. } => {
                    if by < *active_y_min || by >= *active_y_max {
                        return true;
                    }
                }
                OreState::Uninit => {}
            }
        }
        false
    }

    /// `RuleEvaluator.tryApply` of rule `r` at a block.
    fn eval_rule(&mut self, r: u32, bx: i32, by: i32, bz: i32) -> Option<Blk> {
        let o = self.o;
        match &o.rules[r as usize] {
            Rule::Block(b) => Some(*b),
            Rule::Bandlands => Some(self.band(bx, by, bz)),
            Rule::Sequence(kids) => {
                for &k in kids {
                    if self.rule_pruned(k, by) {
                        continue;
                    }
                    if let Some((ty, blk)) = o.rule_meta[k as usize].uncond_below {
                        if by <= ty {
                            return Some(blk);
                        }
                    }
                    if let Some(b) = self.eval_rule(k, bx, by, bz) {
                        return Some(b);
                    }
                }
                None
            }
            Rule::Condition { cond, then } => {
                let (cond, then) = (*cond, *then);
                if !self.eval_cond(cond, bx, by, bz) {
                    None
                } else {
                    self.eval_rule(then, bx, by, bz)
                }
            }
            Rule::OreVein(v) => {
                let v = *v;
                self.ore_vein(v, bx, by, bz)
            }
        }
    }

    /// `MaterialSystem.erodedBadlandsExtension`.
    fn eroded_badlands(&mut self, bx: i32, bz: i32, height: i32) {
        let n = self.o.noises;
        let surface = self.noise(n.badlands_surface, bx as f64, 0.0, bz as f64) * 8.25;
        let pillar = (self.noise_f32(n.badlands_pillar, bx as f64 * 0.2, 0.0, bz as f64 * 0.2) * 15.0f32) as f64;
        let pillar_buffer = surface.abs().min(pillar);
        if pillar_buffer <= 0.0 {
            return;
        }
        let pillar_floor = (self.noise(n.badlands_pillar_roof, bx as f64 * 0.75, 0.0, bz as f64 * 0.75) * 1.5).abs();
        let extension_top = 64.0 + (pillar_buffer * pillar_buffer * 2.5).min((pillar_floor * 50.0).ceil() + 24.0);
        let start_y = extension_top.floor() as i32;
        if height <= start_y {
            let mut y = start_y;
            while y >= self.min_y {
                let old = self.get(bx, y, bz);
                if old == self.o.ids().stone {
                    break;
                }
                if old == self.o.ids().water {
                    return;
                }
                y -= 1;
            }
            let mut y = start_y;
            while y >= self.min_y && self.get(bx, y, bz) == AIR {
                let stone = self.o.ids().stone;
                self.set(bx, y, bz, stone);
                y -= 1;
            }
        }
    }

    fn noise_f32(&self, idx: usize, x: f64, y: f64, z: f64) -> f32 {
        self.o.tree().noises[idx].get_value(x, y, z)
    }

    /// `MaterialSystem.frozenOceanExtension`.
    fn frozen_ocean(&mut self, min_surface: i32, biome: u16, bx: i32, bz: i32, height: i32) {
        let n = self.o.noises;
        let sea = self.o.sea_level();
        let iceberg_surface = self.noise(n.iceberg_surface, bx as f64, 0.0, bz as f64) * 8.25;
        let iceberg_pillar = (self.noise_f32(n.iceberg_pillar, bx as f64 * 1.28, 0.0, bz as f64 * 1.28) * 15.0f32) as f64;
        let iceberg = iceberg_surface.abs().min(iceberg_pillar);
        if iceberg <= 1.8 {
            return;
        }
        let roof = (self.noise(n.iceberg_pillar_roof, bx as f64 * 1.17, 0.0, bz as f64 * 1.17) * 1.5).abs();
        let mut top = (iceberg * iceberg * 1.2).min((roof * 40.0).ceil() + 14.0);
        if self.o.biome_source().melts_iceberg(biome, bx, sea, bz, sea) {
            top -= 2.0;
        }
        if top <= 2.0 {
            return;
        }
        let extension_bottom = sea as f64 - top - 7.0;
        top += sea as f64;
        let extension_top = top;
        let mut random = self.o.root_random().at(bx, 0, bz);
        let max_snow_depth = 2 + random.next_int_bound(4);
        let min_snow_height = sea + 18 + random.next_int_bound(10);
        let mut snow_depth = 0;
        let start = height.max(extension_top as i32 + 1);
        let mut y = start;
        while y >= min_surface {
            let cond1 = self.get(bx, y, bz) == AIR && (y as f64) < extension_top && random.next_double() > 0.01;
            let cond2 = !cond1
                && self.get(bx, y, bz) == self.o.ids().water
                && (y as f64) > extension_bottom
                && y < sea
                && random.next_double() > 0.15;
            if cond1 || cond2 {
                if snow_depth <= max_snow_depth && y > min_snow_height {
                    let snow = self.o.ids().snow_block;
                    self.set(bx, y, bz, snow);
                    snow_depth += 1;
                } else {
                    let ice = self.o.ids().packed_ice;
                    self.set(bx, y, bz, ice);
                }
            }
            y -= 1;
        }
    }
}

/// Runs the surface step over a chunk whose noise fill is already in `blocks` / `heights`.
pub(crate) fn build<'a>(
    o: &'a Overworld,
    s: &mut Samplers<'a>,
    biomes: &BiomeMap<'a>,
    cx: i32,
    cz: i32,
    blocks: &mut [u16],
    heights: &mut [i32; 256],
    prelim: &mut Option<Vec<f32>>,
) {
    // Fast skip when material rule is a trivial constant equal to default_block (e.g. `material_rule/end.json`)
    // and no special biome extensions exist in this dimension.
    if o.eroded_badlands_id().is_none()
        && o.frozen_ocean_ids() == [None, None]
        && matches!(o.rules[o.root_rule as usize], Rule::Block(b) if b == o.ids().stone)
    {
        return;
    }
    let min_y = o.min_y();
    let max_y = min_y + o.height() - 1;
    // Highest filled section decides the narrowed volume used by the ore veins.
    let max_h = heights.iter().copied().max().unwrap_or(min_y);
    let top = (max_h > min_y).then_some((max_h - 1).min(max_y));
    let max_block_y = match top {
        Some(t) => (t >> 4) * 16 + 15,
        None => ((min_y >> 4) - 1) * 16 + 15,
    };
    let size_y = (max_block_y - min_y + 1).max(1);
    let narrow = Vol::new(16, size_y, 16, cx * 16, min_y, cz * 16);
    let prelim_vol = Vol::new(16, 1, 16, cx * 16, 0, cz * 16);

    let mut quart_masks = [0u128; 36];
    let mut all_under_128 = true;
    for qz_off in 0..6usize {
        let qz = cz * 4 - 1 + qz_off as i32;
        let dz = ((qz >> 2) - cz + 1) as usize;
        let lz = (qz & 3) as usize;
        for qx_off in 0..6usize {
            let qx = cx * 4 - 1 + qx_off as i32;
            let dx = ((qx >> 2) - cx + 1) as usize;
            let lx = (qx & 3) as usize;
            let climate = &biomes.climates[dz * 3 + dx];
            all_under_128 &= climate.all_under_128;
            quart_masks[qz_off * 6 + qx_off] = climate.quart_masks[lz * 4 + lx];
        }
    }

    let mut surf_noise = [0.0f32; 256];
    o.tree().noises[o.noises.surface].add_to_volume(&mut surf_noise, &prelim_vol, 1.0, 1.0, 1.0);

    let h = o.height() as usize;
    let mut e = Eval {
        o,
        s,
        biomes,
        cx,
        cz,
        min_y,
        max_y,
        h,
        blocks,
        heights,
        narrow,
        prelim_vol,
        prelim,
        surf_noise: Some(&surf_noise),
        ore: [const { OreState::Uninit }; MAX_ORE_VEINS],
        empty_ore_mask: 0,
        col_biomes: (&[], &[], &[], &[]),
        quart_masks,
        all_under_128,
        col_biomes_mask: 0,
        col_uniform_biome: u16::MAX,
        block_x: 0,
        block_z: 0,
        grad_x: 0,
        grad_z: 0,
        surface_depth: 0,
        min_surface: None,
        block_y: 0,
        stone_above: 0,
        stone_below: 0,
        water_height: i32::MIN,
        biome_memo: (i32::MIN, i32::MIN, i32::MIN, 0),
        noise2d_memo: ([(0, 0.0); 16], 0, i32::MIN, i32::MIN),
    };
    let root = o.root_rule;
    let frozen = o.frozen_ocean_ids();
    let eroded = o.eroded_badlands_id();
    let (non_prelim_needs_stone_below, non_prelim_needs_stone_state) = match &o.rules[root as usize] {
        Rule::Sequence(kids) => {
            let mut sb = false;
            let mut ss = false;
            for &k in kids {
                let km = &o.rule_meta[k as usize];
                if !km.needs_above_prelim {
                    sb |= km.needs_stone_below;
                    ss |= km.needs_stone_state;
                }
            }
            (sb, ss)
        }
        _ => {
            let rm = &o.rule_meta[root as usize];
            (rm.needs_stone_below, rm.needs_stone_state)
        }
    };

    for lx in 0..16 {
        for lz in 0..16 {
            let bx = cx * 16 + lx;
            let bz = cz * 16 + lz;
            let starting = e.height(lx, lz);
            let col_slices = e.biomes.column_slices(bx, bz);
            let surface_biome = e.biomes.fiddled_with_slices(bx, starting, bz, col_slices);
            if Some(surface_biome) == eroded {
                e.eroded_badlands(bx, bz, starting);
            }
            let height = e.height(lx, lz);
            let gx = e.height((lx + 1).min(15), lz) - e.height((lx - 1).max(0), lz);
            let gz = e.height(lx, (lz + 1).min(15)) - e.height(lx, (lz - 1).max(0));
            e.update_xz(bx, bz, gx, gz, col_slices);

            let mut stone_above = 0;
            let mut water_height = i32::MIN;
            let mut next_ceiling = i32::MAX;
            let col_base = (lz * 16 + lx) as usize * h;
            let mut y = height;
            while y >= min_y {
                let old = if y <= max_y {
                    Blk(e.blocks[col_base + (y - min_y) as usize])
                } else {
                    AIR
                };
                if old == AIR {
                    stone_above = 0;
                    water_height = i32::MIN;
                } else if o.interner().is_fluid(old) {
                    if water_height == i32::MIN {
                        water_height = y + 1;
                    }
                } else {
                    stone_above += 1;
                    let below_prelim = e.min_surface.is_some_and(|ms| y < ms);
                    if below_prelim {
                        if let Rule::Sequence(kids) = &o.rules[root as usize] {
                            let mut any_active = false;
                            let mut uncond: Option<Blk> = None;
                            for &k in kids {
                                if e.rule_pruned(k, y) {
                                    continue;
                                }
                                any_active = true;
                                if let Some((ty, blk)) = o.rule_meta[k as usize].uncond_below {
                                    if y <= ty {
                                        uncond = Some(blk);
                                    }
                                    break;
                                }
                                if let Rule::Sequence(sub) = &o.rules[k as usize] {
                                    for &sk in sub {
                                        if e.rule_pruned(sk, y) {
                                            continue;
                                        }
                                        if let Some((ty, blk)) = o.rule_meta[sk as usize].uncond_below {
                                            if y <= ty {
                                                uncond = Some(blk);
                                            }
                                        }
                                        break;
                                    }
                                }
                                break;
                            }
                            if !any_active {
                                y -= 1;
                                continue;
                            }
                            if let Some(blk) = uncond {
                                if y <= max_y {
                                    e.blocks[col_base + (y - min_y) as usize] = blk.0;
                                }
                                y -= 1;
                                continue;
                            }
                        }
                    }
                    let stone_below = if below_prelim && !non_prelim_needs_stone_below {
                        0
                    } else {
                        if next_ceiling >= y {
                            next_ceiling = WAY_BELOW_MIN_Y;
                            let mut la = y - 1;
                            while la >= min_y - 1 {
                                let ns = if la >= min_y {
                                    Blk(e.blocks[col_base + (la - min_y) as usize])
                                } else {
                                    AIR
                                };
                                if !is_stone(o, ns) {
                                    next_ceiling = la + 1;
                                    break;
                                }
                                la -= 1;
                            }
                        }
                        y - next_ceiling + 1
                    };
                    e.update_y(stone_above, stone_below, water_height, y);
                    if y <= max_y {
                        if let Some(st) = e.eval_rule(root, bx, y, bz) {
                            e.set(bx, y, bz, st);
                        }
                    }
                }
                y -= 1;
                if !non_prelim_needs_stone_state && e.min_surface.is_some_and(|ms| y < ms) {
                    if let Rule::Sequence(kids) = &o.rules[root as usize] {
                        let mut uy = y.min(max_y);
                        while uy >= min_y {
                            let mut max_act = i32::MIN;
                            for &k in kids {
                                if let Some((lo, hi)) = e.eff_underground_range(k) {
                                    if lo <= uy {
                                        max_act = max_act.max(hi.min(uy));
                                    }
                                }
                            }
                            if max_act < min_y {
                                break;
                            }
                            if max_act < uy {
                                uy = max_act;
                            }
                            let mut earliest_wakeup = min_y;
                            let mut uncond_band: Option<(i32, Blk)> = None;
                            for &k in kids {
                                let Some((lo, hi)) = e.eff_underground_range(k) else { continue };
                                if lo > uy {
                                    continue;
                                }
                                if hi < uy {
                                    earliest_wakeup = earliest_wakeup.max(hi + 1);
                                    continue;
                                }
                                if let Some((ty, blk)) = o.rule_meta[k as usize].uncond_below {
                                    if uy <= ty && blk != AIR {
                                        uncond_band = Some((earliest_wakeup.max(lo).max(min_y), blk));
                                    }
                                    break;
                                }
                                if let Rule::Sequence(sub) = &o.rules[k as usize] {
                                    let mut sub_wakeup = earliest_wakeup.max(lo).max(min_y);
                                    for &sk in sub {
                                        let Some((slo, shi)) = e.eff_underground_range(sk) else { continue };
                                        if slo > uy {
                                            continue;
                                        }
                                        if shi < uy {
                                            sub_wakeup = sub_wakeup.max(shi + 1);
                                            continue;
                                        }
                                        if let Some((ty, blk)) = o.rule_meta[sk as usize].uncond_below {
                                            if uy <= ty && blk != AIR {
                                                uncond_band = Some((sub_wakeup.max(slo), blk));
                                            }
                                        }
                                        break;
                                    }
                                }
                                break;
                            }
                            if let Some((band_lo, blk)) = uncond_band {
                                let lo_idx = col_base + (band_lo - min_y) as usize;
                                let hi_idx = col_base + (uy - min_y) as usize;
                                let interner = o.interner();
                                for slot in e.blocks[lo_idx..=hi_idx].iter_mut() {
                                    let old = Blk(*slot);
                                    if old != AIR && !interner.is_fluid(old) {
                                        *slot = blk.0;
                                    }
                                }
                                uy = band_lo - 1;
                                continue;
                            }
                            let old = Blk(e.blocks[col_base + (uy - min_y) as usize]);
                            if old != AIR && !o.interner().is_fluid(old) {
                                e.update_y(0, 0, i32::MIN, uy);
                                if let Some(st) = e.eval_rule(root, bx, uy, bz) {
                                    e.set(bx, uy, bz, st);
                                }
                            }
                            uy -= 1;
                        }
                        break;
                    }
                }
            }

            if Some(surface_biome) == frozen[0] || Some(surface_biome) == frozen[1] {
                let min_surface = e.min_surface_level();
                e.frozen_ocean(min_surface, surface_biome, bx, bz, starting);
            }
        }
    }
    for state in &mut e.ore {
        if let OreState::Active { density, richness, .. } = std::mem::replace(state, OreState::Uninit) {
            e.s.ctx.put_buf(density);
            if let Some(r) = richness {
                e.s.ctx.put_buf(r);
            }
        }
    }
}

/// `MaterialSystem.topMaterial` (vanilla 26.3): the surface rule evaluated at one block `(bx, by, bz)` of
/// chunk `(cx, cz)`, used by the carver step to turn the dirt under a carved grass opening into the
/// top material. Gradients read the live WORLD_SURFACE_WG heights in `heights`, and the rule context
/// shares `prelim` with `surface::build`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn top_material<'a>(
    o: &'a Overworld,
    s: &mut Samplers<'a>,
    biomes: &BiomeMap<'a>,
    cx: i32,
    cz: i32,
    blocks: &mut [u16],
    heights: &mut [i32; 256],
    prelim: &mut Option<Vec<f32>>,
    bx: i32,
    by: i32,
    bz: i32,
    under_fluid: bool,
) -> Option<Blk> {
    let min_y = o.min_y();
    let max_y = min_y + o.height() - 1;
    let h = o.height() as usize;
    let mut e = Eval {
        o,
        s,
        biomes,
        cx,
        cz,
        min_y,
        max_y,
        h,
        blocks,
        heights,
        narrow: Vol::new(1, 1, 1, bx, by, bz),
        prelim_vol: Vol::new(16, 1, 16, cx * 16, 0, cz * 16),
        prelim,
        surf_noise: None,
        ore: [const { OreState::Uninit }; MAX_ORE_VEINS],
        empty_ore_mask: 0,
        col_biomes: (&[], &[], &[], &[]),
        quart_masks: [0; 36],
        all_under_128: false,
        col_biomes_mask: 0,
        col_uniform_biome: u16::MAX,
        block_x: 0,
        block_z: 0,
        grad_x: 0,
        grad_z: 0,
        surface_depth: 0,
        min_surface: None,
        block_y: 0,
        stone_above: 0,
        stone_below: 0,
        water_height: i32::MIN,
        biome_memo: (i32::MIN, i32::MIN, i32::MIN, 0),
        noise2d_memo: ([(0, 0.0); 16], 0, i32::MIN, i32::MIN),
    };
    let lx = bx - cx * 16;
    let lz = bz - cz * 16;
    let gx = e.height((lx + 1).min(15), lz) - e.height((lx - 1).max(0), lz);
    let gz = e.height(lx, (lz + 1).min(15)) - e.height(lx, (lz - 1).max(0));
    let col_slices = e.biomes.column_slices(bx, bz);
    e.update_xz(bx, bz, gx, gz, col_slices);
    e.update_y(1, 1, if under_fluid { by + 1 } else { i32::MIN }, by);
    let out = e.eval_rule(o.root_rule, bx, by, bz);
    for state in &mut e.ore {
        if let OreState::Active { density, richness, .. } = std::mem::replace(state, OreState::Uninit) {
            e.s.ctx.put_buf(density);
            if let Some(r) = richness {
                e.s.ctx.put_buf(r);
            }
        }
    }
    out
}
