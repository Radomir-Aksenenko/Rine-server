//! Vanilla 26.3 chunk boundary blending (`Blender` & `BlendingData`).
//!
//! Matches `Paper-26.3/.../world/level/levelgen/blending/{Blender,BlendingData}.java`:
//! - Stores per-chunk boundary heights, column densities, and quart biomes in `BlendingData`.
//! - Computes quart-cell `1 / d^4` inverse-distance-weighted blending factor (`blend_alpha`),
//!   height offset (`blend_offset`), and vertical density interpolation (`blend_density`) so
//!   newly generated chunks smoothly transition into older-version chunks.

use ahash::AHashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

/// Horizontal radius in chunks over which old chunks influence height/biomes (`Blender.java:59`: `7`, `dx^2 + dz^2 <= 64`).
pub const HEIGHT_BLENDING_RANGE_CHUNKS: i32 = 7;

/// Horizontal radius in quart cells over which old chunks influence height (`Blender.java:61`: `QuartPos.fromSection(7) - 1 = 27`).
pub const HEIGHT_BLENDING_RANGE_CELLS: i32 = 27;
/// Maximum horizontal distance in blocks where height blending applies (`27 * 4 = 108`).
pub const HEIGHT_BLENDING_RANGE_BLOCKS: f64 = (HEIGHT_BLENDING_RANGE_CELLS * 4) as f64;
/// Horizontal radius in quart cells over which old chunks influence density (`Blender.java:63`).
pub const DENSITY_BLENDING_RANGE_CELLS: i32 = 2;
/// Maximum horizontal distance in blocks where density blending applies (`2 * 4 = 8`).
pub const DENSITY_BLENDING_RANGE_BLOCKS: f64 = (DENSITY_BLENDING_RANGE_CELLS * 4) as f64;
/// Quart cells per chunk edge (`4`).
pub const CELL_WIDTH: i32 = 4;
/// Number of horizontal quart columns per chunk (`4 x 4 = 16`).
pub const CELLS_PER_CHUNK: usize = 16;

/// Per-chunk blending data persisted under Anvil `blending_data` (`BlendingData.java`).
#[derive(Debug, Clone, PartialEq)]
pub struct BlendingData {
    pub min_section: i32,
    pub max_section: i32,
    /// Optional 16-entry `heights` array (indexed `qx + qz * 4`, surface Y in blocks; `f64::MAX` = absent).
    pub heights: Vec<f64>,
    /// Optional per-column vertical density samples (`CELLS_PER_CHUNK` columns, each `(max_section - min_section) * 2 + 1` values at 8-block steps).
    pub densities: Vec<Option<Vec<f64>>>,
    /// Optional per-column biome names at 4-block vertical quart steps.
    pub biomes: Vec<Option<Vec<String>>>,
}

impl BlendingData {
    pub fn new(min_section: i32, max_section: i32) -> Self {
        Self {
            min_section,
            max_section,
            heights: vec![f64::MAX; CELLS_PER_CHUNK],
            densities: vec![None; CELLS_PER_CHUNK],
            biomes: vec![None; CELLS_PER_CHUNK],
        }
    }

    /// Creates `BlendingData` populated from a 16-column surface height grid (quart resolution `4x4`).
    pub fn from_surface_heights(min_section: i32, max_section: i32, heights: [f64; CELLS_PER_CHUNK]) -> Self {
        let mut bd = Self::new(min_section, max_section);
        bd.heights = heights.to_vec();
        bd
    }

    #[inline]
    pub fn cell_count_per_column(&self) -> usize {
        ((self.max_section - self.min_section).max(0) as usize) * 2 + 1
    }

    #[inline]
    pub fn height_at(&self, qx: usize, qz: usize) -> Option<f64> {
        let h = *self.heights.get(qz * 4 + qx)?;
        (h.is_finite() && h < 1.0e9).then_some(h)
    }

    /// Samples the stored vertical density for local quart `(qx, qz)` at world block `y`,
    /// linearly interpolating between 8-block density rows (`BlendingData.getDensity`).
    pub fn density_at(&self, qx: usize, qz: usize, y: i32) -> Option<f64> {
        let col = self.densities.get(qz * 4 + qx)?.as_deref()?;
        if col.is_empty() {
            return None;
        }
        let min_y = self.min_section * 16;
        let fy = ((y - min_y) as f64) / 8.0;
        if fy <= 0.0 {
            return Some(col[0]);
        }
        let max_idx = col.len() - 1;
        if fy >= max_idx as f64 {
            return Some(col[max_idx]);
        }
        let i0 = fy.floor() as usize;
        let frac = fy - i0 as f64;
        Some(col[i0] + (col[i0 + 1] - col[i0]) * frac)
    }

    pub fn biome_at(&self, qx: usize, qy_abs: i32, qz: usize) -> Option<&str> {
        let col = self.biomes.get(qz * 4 + qx)?.as_deref()?;
        let min_qy = self.min_section * 4;
        let idx = (qy_abs - min_qy).clamp(0, col.len().saturating_sub(1) as i32) as usize;
        col.get(idx).map(String::as_str)
    }
}

/// Vanilla `Blender.BlendingOutput`: `(alpha, blending_offset)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BlendingOutput {
    /// Blending factor in `[0.0, 1.0]`: `1.0` = fully new terrain, `0.0` = fully old chunk boundary.
    pub alpha: f64,
    /// Vertical offset in `[-1.0, 1.0]` derived from neighbor surface heights (`heightToOffset`).
    pub blending_offset: f64,
}

impl Default for BlendingOutput {
    #[inline]
    fn default() -> Self {
        Self { alpha: 1.0, blending_offset: 0.0 }
    }
}

/// Vanilla 26.3 `Blender`: blends density, height offset, and biomes around existing
/// chunks carrying [`BlendingData`].
#[derive(Debug, Clone, Default)]
pub struct Blender {
    /// Keyed by `(chunk_x, chunk_z)`.
    chunks: AHashMap<(i32, i32), BlendingData>,
}

impl Blender {
    pub fn empty() -> Self {
        Self { chunks: AHashMap::new() }
    }

    pub fn from_chunks(chunks: AHashMap<(i32, i32), BlendingData>) -> Self {
        Self { chunks }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    pub fn insert(&mut self, cx: i32, cz: i32, data: BlendingData) {
        self.chunks.insert((cx, cz), data);
    }

    /// Vanilla `Blender.heightToOffset(double height)` (`Blender.java:188-193`).
    #[inline]
    pub fn height_to_offset(height: f64) -> f64 {
        let target_y = height + 0.5;
        let m = target_y.rem_euclid(8.0);
        (32.0 * (target_y - 128.0) - 3.0 * (target_y - 120.0) * m + 3.0 * m * m) / (128.0 * (32.0 - 3.0 * m))
    }

    /// Vanilla `Blender.blendOffsetAndFactor(int x, int z)`:
    /// computes `(alpha, blending_offset)` using inverse-fourth-power distance weights (`1 / d^4`)
    /// over all nearby stored `BlendingData` quart cells within `HEIGHT_BLENDING_RANGE_CELLS`.
    pub fn blend_offset_and_factor(&self, x: i32, z: i32) -> BlendingOutput {
        if self.chunks.is_empty() {
            return BlendingOutput::default();
        }
        let qx_center = x >> 2;
        let qz_center = z >> 2;
        let cx_min = (qx_center - HEIGHT_BLENDING_RANGE_CELLS) >> 2;
        let cx_max = (qx_center + HEIGHT_BLENDING_RANGE_CELLS) >> 2;
        let cz_min = (qz_center - HEIGHT_BLENDING_RANGE_CELLS) >> 2;
        let cz_max = (qz_center + HEIGHT_BLENDING_RANGE_CELLS) >> 2;

        let mut min_dist_sq = f64::INFINITY;
        let mut weight_sum = 0.0f64;
        let mut height_sum = 0.0f64;

        for cz in cz_min..=cz_max {
            for cx in cx_min..=cx_max {
                let Some(bd) = self.chunks.get(&(cx, cz)) else { continue };
                for lqz in 0..4usize {
                    let cell_z = ((cz * 4 + lqz as i32) * 4 + 2) as f64;
                    let dz = (z as f64) - cell_z;
                    for lqx in 0..4usize {
                        let Some(h) = bd.height_at(lqx, lqz) else { continue };
                        let cell_x = ((cx * 4 + lqx as i32) * 4 + 2) as f64;
                        let dx = (x as f64) - cell_x;
                        let d2 = dx * dx + dz * dz;
                        if d2 < min_dist_sq {
                            min_dist_sq = d2;
                        }
                        if d2 <= HEIGHT_BLENDING_RANGE_BLOCKS * HEIGHT_BLENDING_RANGE_BLOCKS {
                            let d2_safe = d2.max(1.0);
                            let w = 1.0 / (d2_safe * d2_safe);
                            weight_sum += w;
                            height_sum += h * w;
                        }
                    }
                }
            }
        }

        if !min_dist_sq.is_finite() || weight_sum <= 0.0 {
            return BlendingOutput::default();
        }
        let dist = min_dist_sq.sqrt();
        if dist >= HEIGHT_BLENDING_RANGE_BLOCKS {
            return BlendingOutput::default();
        }
        // Smoothstep alpha from 0.0 at old boundary -> 1.0 at `HEIGHT_BLENDING_RANGE_BLOCKS`.
        // Vanilla `Blender.java:185`: returns `heightToOffset(avg_height)` directly (the noise router applies `blend_alpha`).
        let t = (dist / HEIGHT_BLENDING_RANGE_BLOCKS).clamp(0.0, 1.0);
        let alpha = t * t * (3.0 - 2.0 * t);
        let avg_height = height_sum / weight_sum;
        let offset = Self::height_to_offset(avg_height);
        BlendingOutput { alpha, blending_offset: offset }
    }

    /// Vanilla `Blender.blendDensity(ctx, density)`: blends new `density` toward stored
    /// neighbor `BlendingData` densities within `DENSITY_BLENDING_RANGE_CELLS` (`2` quart cells).
    pub fn blend_density(&self, x: i32, y: i32, z: i32, density: f64) -> f64 {
        if self.chunks.is_empty() {
            return density;
        }
        let qx_center = x >> 2;
        let qz_center = z >> 2;
        let cx_min = (qx_center - DENSITY_BLENDING_RANGE_CELLS) >> 2;
        let cx_max = (qx_center + DENSITY_BLENDING_RANGE_CELLS) >> 2;
        let cz_min = (qz_center - DENSITY_BLENDING_RANGE_CELLS) >> 2;
        let cz_max = (qz_center + DENSITY_BLENDING_RANGE_CELLS) >> 2;

        let mut min_dist_sq = f64::INFINITY;
        let mut weight_sum = 0.0f64;
        let mut dens_sum = 0.0f64;

        for cz in cz_min..=cz_max {
            for cx in cx_min..=cx_max {
                let Some(bd) = self.chunks.get(&(cx, cz)) else { continue };
                for lqz in 0..4usize {
                    let cell_z = ((cz * 4 + lqz as i32) * 4 + 2) as f64;
                    let dz = (z as f64) - cell_z;
                    for lqx in 0..4usize {
                        let Some(d_old) = bd.density_at(lqx, lqz, y) else { continue };
                        let cell_x = ((cx * 4 + lqx as i32) * 4 + 2) as f64;
                        let dx = (x as f64) - cell_x;
                        let d2 = dx * dx + dz * dz;
                        if d2 < min_dist_sq {
                            min_dist_sq = d2;
                        }
                        if d2 <= DENSITY_BLENDING_RANGE_BLOCKS * DENSITY_BLENDING_RANGE_BLOCKS {
                            let d2_safe = d2.max(1.0);
                            let w = 1.0 / (d2_safe * d2_safe);
                            weight_sum += w;
                            dens_sum += d_old * w;
                        }
                    }
                }
            }
        }

        if !min_dist_sq.is_finite() || weight_sum <= 0.0 {
            return density;
        }
        let dist = min_dist_sq.sqrt();
        if dist >= DENSITY_BLENDING_RANGE_BLOCKS {
            return density;
        }
        // Vanilla `Blender.java:233`: linear alpha over density blending range (not smoothstep).
        let alpha = (dist / DENSITY_BLENDING_RANGE_BLOCKS).clamp(0.0, 1.0);
        let target = dens_sum / weight_sum;
        target + (density - target) * alpha
    }

    /// Deterministic shift perturbation matching Vanilla `Blender.SHIFT_NOISE` horizontal jitter.
    #[inline]
    fn biome_shift_noise(qx: i32, qz: i32) -> f64 {
        let mut h = (qx as i64 as u64).wrapping_mul(0x517C_C1B7_2722_0A95)
            ^ (qz as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ 42u64;
        h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let u = ((h ^ (h >> 31)) >> 11) as f64 * (1.0 / (1u64 << 53) as f64);
        (u * 2.0 - 1.0) * 12.0
    }

    /// Blends biome at quart coordinates `(qx, qy, qz)` from nearest stored `BlendingData`
    /// within `HEIGHT_BLENDING_RANGE_CELLS` (`27` quart cells, `Blender.java:278-302`).
    pub fn blend_biome(&self, qx: i32, qy: i32, qz: i32) -> Option<&str> {
        if self.chunks.is_empty() {
            return None;
        }
        let mut best: Option<(i32, &str)> = None;
        let max_d2 = HEIGHT_BLENDING_RANGE_CELLS * HEIGHT_BLENDING_RANGE_CELLS;
        for (&(cx, cz), bd) in &self.chunks {
            // Quick chunk-level reject before scanning 16 columns.
            let dx_c = (qx - (cx * 4 + 2)).abs();
            let dz_c = (qz - (cz * 4 + 2)).abs();
            if dx_c > HEIGHT_BLENDING_RANGE_CELLS + 4 || dz_c > HEIGHT_BLENDING_RANGE_CELLS + 4 {
                continue;
            }
            for lqz in 0..4usize {
                let gqz = cz * 4 + lqz as i32;
                let dz = qz - gqz;
                for lqx in 0..4usize {
                    let Some(b) = bd.biome_at(lqx, qy, lqz) else { continue };
                    let gqx = cx * 4 + lqx as i32;
                    let dx = qx - gqx;
                    let d2 = dx * dx + dz * dz;
                    if d2 <= max_d2 && best.is_none_or(|(bd2, _)| d2 < bd2) {
                        best = Some((d2, b));
                    }
                }
            }
        }
        let (best_d2, biome) = best?;
        let dist = (best_d2 as f64).sqrt();
        let shifted = (dist + Self::biome_shift_noise(qx, qz)) / (HEIGHT_BLENDING_RANGE_CELLS as f64 + 1.0);
        (shifted <= 0.5).then_some(biome)
    }
}

/// Thread-safe registry of loaded old-chunk [`BlendingData`] attached to `Pipeline` / `OverworldGen`.
///
/// Zero-cost fast path (`AtomicBool::load(Relaxed)`) on normal worlds with no legacy chunks.
#[derive(Default)]
pub struct BlendingRegistry {
    has_any: AtomicBool,
    chunks: RwLock<AHashMap<(i32, i32), BlendingData>>,
}

impl BlendingRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn has_any(&self) -> bool {
        self.has_any.load(Ordering::Relaxed)
    }

    pub fn register(&self, cx: i32, cz: i32, data: BlendingData) {
        if let Ok(mut map) = self.chunks.write() {
            map.insert((cx, cz), data);
            self.has_any.store(true, Ordering::Release);
        }
    }

    /// Builds a scoped [`Blender`] containing all registered old chunks within
    /// `HEIGHT_BLENDING_RANGE_CHUNKS` (`dx^2 + dz^2 <= 64`) of `(cx, cz)`, or `None` if none exist.
    pub fn blender_for_chunk(&self, cx: i32, cz: i32) -> Option<Arc<Blender>> {
        if !self.has_any.load(Ordering::Acquire) {
            return None;
        }
        let map = self.chunks.read().ok()?;
        let mut nearby = AHashMap::new();
        for dz in -HEIGHT_BLENDING_RANGE_CHUNKS..=HEIGHT_BLENDING_RANGE_CHUNKS {
            for dx in -HEIGHT_BLENDING_RANGE_CHUNKS..=HEIGHT_BLENDING_RANGE_CHUNKS {
                if dx * dx + dz * dz > 64 {
                    continue;
                }
                let key = (cx + dx, cz + dz);
                if let Some(bd) = map.get(&key) {
                    nearby.insert(key, bd.clone());
                }
            }
        }
        if nearby.is_empty() {
            None
        } else {
            Some(Arc::new(Blender::from_chunks(nearby)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blender_smoothly_transitions_alpha_offset_and_density_across_chunk_border() {
        assert_eq!(HEIGHT_BLENDING_RANGE_CELLS, 27);
        assert_eq!(DENSITY_BLENDING_RANGE_CELLS, 2);
        // Verify exact Vanilla `Blender.heightToOffset` formula.
        assert!((Blender::height_to_offset(127.5) - 0.0).abs() < 1e-12);
        let expected_96 = {
            let ty = 96.5f64;
            let m = ty.rem_euclid(8.0);
            (32.0 * (ty - 128.0) - 3.0 * (ty - 120.0) * m + 3.0 * m * m) / (128.0 * (32.0 - 3.0 * m))
        };
        assert!((Blender::height_to_offset(96.0) - expected_96).abs() < 1e-12);

        let mut bd = BlendingData::from_surface_heights(-4, 20, [96.0; CELLS_PER_CHUNK]);
        let col_dens = vec![1.0f64; bd.cell_count_per_column()];
        for slot in &mut bd.densities {
            *slot = Some(col_dens.clone());
        }
        let mut blender = Blender::empty();
        blender.insert(0, 0, bd);

        // Height blending spans 27 quart cells (108 blocks): returns raw `height_to_offset(avg_height)`.
        let near = blender.blend_offset_and_factor(16, 8);
        let mid = blender.blend_offset_and_factor(64, 8);
        let far = blender.blend_offset_and_factor(160, 8);
        assert!(near.alpha < mid.alpha && mid.alpha < far.alpha);
        assert!((far.alpha - 1.0).abs() < 1e-9);
        assert!((near.blending_offset - expected_96).abs() < 1e-9);
        assert!((mid.blending_offset - expected_96).abs() < 1e-9);
        assert_eq!(far.blending_offset, 0.0);

        // Density blending spans 2 quart cells (8 blocks from nearest cell at x=14).
        let d_near = blender.blend_density(16, 64, 8, -1.0);
        let d_mid = blender.blend_density(20, 64, 8, -1.0);
        let d_far = blender.blend_density(28, 64, 8, -1.0);
        assert!(d_near > d_mid && d_mid > d_far, "{d_near} > {d_mid} > {d_far}");
        assert!((d_far - (-1.0)).abs() < 1e-9);
    }
}
