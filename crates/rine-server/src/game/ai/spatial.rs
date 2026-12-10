//! Zero-allocation O(1) CSR spatial grid with per-cell 64-bit role bitmasks.
//!
//! Built once per tick in O(N) over alive mobs and shared immutably across all rayon workers
//! for:
//! - Mob-vs-mob AI sensing (Creeper->Cat, Skeleton->Wolf, Zombie->Villager/Golem,
//!   IronGolem->Monster, Enderman->Endermite, Villager->Zombie/Illager, Wolf->Sheep/Skeleton,
//!   Axolotl->Fish/Drowned, Frog->TinySlime, Wither->NonUndead, BreedGoal, FollowParentGoal).
//! - O(1) spatial projectile raycasting instead of O(projectiles * mobs) scans.
//! - O(1) vehicle mob pickup and alert-others peer queries.
//!
//! Because every 8x8 cell caches the bitwise OR of all `role_mask`s inside it, cells that
//! contain no matching entity type are skipped in a single bitwise AND instruction.

use super::misc_ent::UtilityKind;
use super::mobs::{
    profile, ROLE_ADULT, ROLE_ANGRY, ROLE_BABY, ROLE_BREEDING, ROLE_LIVING_ANY, ROLE_PANICKING, ROLE_SITTING,
    ROLE_SMALL_SLIME, ROLE_TAMED,
};
use crate::game::entity::{Ent, Kind};
use rine_world::DimensionId;

const CELL_SHIFT: i32 = 3; // 8x8 blocks per horizontal cell
const NO_CELL: u32 = u32::MAX;

#[derive(Copy, Clone, Debug)]
pub struct MobSnap {
    pub ent_idx: u32,
    pub eid: i32,
    pub dim: DimensionId,
    pub ty: u16,
    pub pos: [f64; 3],
    pub eye_y: f64,
    pub hw: f32,
    pub h: f32,
    pub yaw: f32,
    pub is_dragon: bool,
    pub role_mask: u64,
}

#[derive(Copy, Clone)]
struct BucketSlot {
    key: u64,
    cell_idx: u32,
    gen: u32,
}

#[derive(Copy, Clone)]
struct GridCell {
    start: u32,
    count: u32,
    cursor: u32,
    role_mask: u64,
}

/// Generation-stamped open-addressed CSR spatial index for all alive mobs and targetable End Crystals.
pub struct MobSpatialGrid {
    snaps: Vec<MobSnap>,
    snap_cell: Vec<u32>,
    cells: Vec<GridCell>,
    order: Vec<u32>,
    buckets: Vec<BucketSlot>,
    mask: usize,
    gen: u32,
    end_crystal_count: [u32; 3],
    has_dragon: [bool; 3],
}

impl Default for MobSpatialGrid {
    fn default() -> Self {
        Self::new()
    }
}

impl MobSpatialGrid {
    pub fn new() -> Self {
        let cap = 256;
        Self {
            snaps: Vec::new(),
            snap_cell: Vec::new(),
            cells: Vec::new(),
            order: Vec::new(),
            buckets: vec![
                BucketSlot {
                    key: 0,
                    cell_idx: NO_CELL,
                    gen: 0,
                };
                cap
            ],
            mask: cap - 1,
            gen: 0,
            end_crystal_count: [0; 3],
            has_dragon: [false; 3],
        }
    }

    #[inline]
    pub fn end_crystal_count(&self, dim: DimensionId) -> u32 {
        self.end_crystal_count[dim.index()]
    }

    #[allow(dead_code)]
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.snaps.is_empty()
    }

    #[allow(dead_code)]
    #[inline]
    pub fn len(&self) -> usize {
        self.snaps.len()
    }

    #[inline]
    fn pack_cell(dim: DimensionId, cx: i32, cz: i32) -> u64 {
        ((dim.index() as u64) << 62)
            | (((cx as u32 as u64) & 0x7FFF_FFFF) << 31)
            | ((cz as u32 as u64) & 0x7FFF_FFFF)
    }

    #[inline]
    fn hash_key(k: u64) -> usize {
        let mut x = k.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x ^= x >> 33;
        x = x.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
        x ^= x >> 33;
        x as usize
    }

    fn clear_table(&mut self, needed_cells: usize) {
        let target = (needed_cells * 2).max(256).next_power_of_two();
        if target > self.buckets.len() {
            self.buckets.resize(
                target,
                BucketSlot {
                    key: 0,
                    cell_idx: NO_CELL,
                    gen: 0,
                },
            );
            self.mask = target - 1;
            self.gen = self.gen.wrapping_add(1);
            if self.gen == 0 {
                for b in &mut self.buckets {
                    b.gen = 0;
                }
                self.gen = 1;
            }
            return;
        }
        self.gen = self.gen.wrapping_add(1);
        if self.gen == 0 {
            for b in &mut self.buckets {
                b.gen = 0;
            }
            self.gen = 1;
        }
    }

    #[inline]
    fn get_or_insert_cell(&mut self, key: u64) -> u32 {
        let mut idx = Self::hash_key(key) & self.mask;
        let gen = self.gen;
        loop {
            let b = &mut self.buckets[idx];
            if b.gen != gen {
                let ci = self.cells.len() as u32;
                b.key = key;
                b.cell_idx = ci;
                b.gen = gen;
                self.cells.push(GridCell {
                    start: 0,
                    count: 0,
                    cursor: 0,
                    role_mask: 0,
                });
                return ci;
            }
            if b.key == key {
                return b.cell_idx;
            }
            idx = (idx + 1) & self.mask;
        }
    }

    #[inline]
    fn find_cell(&self, dim: DimensionId, cx: i32, cz: i32) -> Option<&GridCell> {
        let key = Self::pack_cell(dim, cx, cz);
        let mut idx = Self::hash_key(key) & self.mask;
        let gen = self.gen;
        loop {
            let b = &self.buckets[idx];
            if b.gen != gen {
                return None;
            }
            if b.key == key {
                return self.cells.get(b.cell_idx as usize);
            }
            idx = (idx + 1) & self.mask;
        }
    }

    /// Rebuilds the CSR spatial grid in O(N) with zero heap allocations after warmup.
    pub fn rebuild(&mut self, list: &[Ent]) {
        self.snaps.clear();
        self.snap_cell.clear();
        self.cells.clear();
        self.end_crystal_count = [0; 3];
        self.has_dragon = [false; 3];

        let ents = &rine_data::get().entities;
        // Count live mobs + end crystals to size hash table cleanly (avoiding rehash mid-pass).
        let mut live_entries = 0usize;
        for e in list {
            if !e.removed {
                match &e.kind {
                    Kind::Mob(m) if !m.dead && m.health > 0.0 => live_entries += 1,
                    Kind::Utility(UtilityKind::EndCrystal { .. }) => {
                        live_entries += 1;
                        self.end_crystal_count[e.dim.index()] += 1;
                    }
                    _ => {}
                }
            }
        }
        if live_entries == 0 {
            return;
        }
        self.clear_table(live_entries);

        // Pass 1: collect snapshots & accumulate per-cell counts + role bitmasks.
        for (idx, e) in list.iter().enumerate() {
            if e.removed {
                continue;
            }
            let (rm, eye_y, hw, h, is_dragon) = match &e.kind {
                Kind::Mob(m) if !m.dead && m.health > 0.0 => {
                    let info = &ents.list[e.ty as usize];
                    let prof = profile(e.ty);
                    let mut rm = prof.role_mask | ROLE_LIVING_ANY;
                    if m.is_baby {
                        rm |= ROLE_BABY;
                    } else {
                        rm |= ROLE_ADULT;
                    }
                    if m.target.is_some() {
                        rm |= ROLE_ANGRY;
                    }
                    if m.slime_size == 1 {
                        rm |= ROLE_SMALL_SLIME;
                    }
                    if m.in_love > 0 {
                        rm |= ROLE_BREEDING;
                    }
                    if m.tamed {
                        rm |= ROLE_TAMED;
                    }
                    if m.panic_ticks > 0 || m.fire_ticks > 0 {
                        rm |= ROLE_PANICKING;
                    }
                    if m.sitting {
                        rm |= ROLE_SITTING;
                    }
                    let dr = m.behavior.ender_dragon_phase().is_some();
                    if dr {
                        self.has_dragon[e.dim.index()] = true;
                    }
                    (rm, e.pos[1] + info.eye_height as f64, info.width * 0.5, info.height, dr)
                }
                Kind::Utility(UtilityKind::EndCrystal { .. }) => {
                    // role_mask = 0 so mob-AI queries ignore End Crystals, while projectile raycast hits them.
                    (0, e.pos[1] + 1.0, 1.0, 2.0, false)
                }
                _ => continue,
            };
            let cx = (e.pos[0].floor() as i32) >> CELL_SHIFT;
            let cz = (e.pos[2].floor() as i32) >> CELL_SHIFT;
            let ci = self.get_or_insert_cell(Self::pack_cell(e.dim, cx, cz));
            let cell = &mut self.cells[ci as usize];
            cell.count += 1;
            cell.role_mask |= rm;

            self.snaps.push(MobSnap {
                ent_idx: idx as u32,
                eid: e.eid,
                dim: e.dim,
                ty: e.ty,
                pos: e.pos,
                eye_y,
                hw,
                h,
                yaw: e.rot[0],
                is_dragon,
                role_mask: rm,
            });
            self.snap_cell.push(ci);
        }

        // Prefix sum
        let mut offset = 0u32;
        for c in &mut self.cells {
            c.start = offset;
            c.cursor = offset;
            offset += c.count;
        }

        // Pass 2: scatter into flat CSR array
        self.order.resize(self.snaps.len(), 0);
        for (si, &ci) in self.snap_cell.iter().enumerate() {
            let c = &mut self.cells[ci as usize];
            self.order[c.cursor as usize] = si as u32;
            c.cursor += 1;
        }
    }

    /// Lookup snapshot by entity id within a local neighborhood, or fast fallback if needed.
    #[inline]
    pub fn by_eid(&self, eid: i32) -> Option<&MobSnap> {
        self.snaps.iter().find(|s| s.eid == eid)
    }

    /// Finds the nearest alive mob within `max_dist` matching `(role_mask & req_mask) != 0`
    /// and `(role_mask & forbid_mask) == 0`, optionally restricted to `same_ty`.
    /// Cells whose aggregate bitmask does not intersect `req_mask` are skipped in O(1).
    pub fn nearest_matching(
        &self,
        dim: DimensionId,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(&MobSnap, f64)> {
        if self.snaps.is_empty() {
            return None;
        }
        let max_sq = max_dist * max_dist;
        let x0 = ((pos[0] - max_dist).floor() as i32) >> CELL_SHIFT;
        let x1 = ((pos[0] + max_dist).floor() as i32) >> CELL_SHIFT;
        let z0 = ((pos[2] - max_dist).floor() as i32) >> CELL_SHIFT;
        let z1 = ((pos[2] + max_dist).floor() as i32) >> CELL_SHIFT;

        let mut best: Option<(usize, f64)> = None;
        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let Some(cell) = self.find_cell(dim, cx, cz) else { continue };
                if (cell.role_mask & req_mask) == 0 {
                    continue;
                }
                let end = (cell.start + cell.count) as usize;
                for &si in &self.order[cell.start as usize..end] {
                    let s = &self.snaps[si as usize];
                    if s.dim != dim || s.eid == exclude_eid {
                        continue;
                    }
                    if (s.role_mask & req_mask) == 0 || (s.role_mask & forbid_mask) != 0 {
                        continue;
                    }
                    if let Some(ty) = same_ty {
                        if s.ty != ty {
                            continue;
                        }
                    }
                    let dx = s.pos[0] - pos[0];
                    let dy = s.pos[1] - pos[1];
                    let dz = s.pos[2] - pos[2];
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                        best = Some((si as usize, d2));
                    }
                }
            }
        }
        best.map(|(i, d2)| (&self.snaps[i], d2))
    }

    /// Finds the nearest alive mob within `max_dist` matching ALL bits in `req_mask`
    /// (`(role_mask & req_mask) == req_mask`) and `(role_mask & forbid_mask) == 0`.
    pub fn nearest_matching_all(
        &self,
        dim: DimensionId,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        forbid_mask: u64,
        exclude_eid: i32,
        same_ty: Option<u16>,
    ) -> Option<(&MobSnap, f64)> {
        if self.snaps.is_empty() {
            return None;
        }
        let max_sq = max_dist * max_dist;
        let x0 = ((pos[0] - max_dist).floor() as i32) >> CELL_SHIFT;
        let x1 = ((pos[0] + max_dist).floor() as i32) >> CELL_SHIFT;
        let z0 = ((pos[2] - max_dist).floor() as i32) >> CELL_SHIFT;
        let z1 = ((pos[2] + max_dist).floor() as i32) >> CELL_SHIFT;

        let mut best: Option<(usize, f64)> = None;
        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let Some(cell) = self.find_cell(dim, cx, cz) else { continue };
                if (cell.role_mask & req_mask) != req_mask {
                    continue;
                }
                let end = (cell.start + cell.count) as usize;
                for &si in &self.order[cell.start as usize..end] {
                    let s = &self.snaps[si as usize];
                    if s.dim != dim || s.eid == exclude_eid {
                        continue;
                    }
                    if (s.role_mask & req_mask) != req_mask || (s.role_mask & forbid_mask) != 0 {
                        continue;
                    }
                    if let Some(ty) = same_ty {
                        if s.ty != ty {
                            continue;
                        }
                    }
                    let dx = s.pos[0] - pos[0];
                    let dy = s.pos[1] - pos[1];
                    let dz = s.pos[2] - pos[2];
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if d2 <= max_sq && best.is_none_or(|(_, bd)| d2 < bd) {
                        best = Some((si as usize, d2));
                    }
                }
            }
        }
        best.map(|(i, d2)| (&self.snaps[i], d2))
    }

    /// Finds the nearest matching adult parent inside `[-horiz..=horiz, -vert..=vert, -horiz..=horiz]`
    /// matching `FollowParentGoal`'s `boundingBox.inflate(8.0, 4.0, 8.0)`.
    pub fn nearest_matching_parent(
        &self,
        dim: DimensionId,
        pos: [f64; 3],
        horiz_dist: f64,
        vert_dist: f64,
        req_mask: u64,
        exclude_eid: i32,
        same_ty: u16,
    ) -> Option<(&MobSnap, f64)> {
        if self.snaps.is_empty() {
            return None;
        }
        let x0 = ((pos[0] - horiz_dist).floor() as i32) >> CELL_SHIFT;
        let x1 = ((pos[0] + horiz_dist).floor() as i32) >> CELL_SHIFT;
        let z0 = ((pos[2] - horiz_dist).floor() as i32) >> CELL_SHIFT;
        let z1 = ((pos[2] + horiz_dist).floor() as i32) >> CELL_SHIFT;

        let mut best: Option<(usize, f64)> = None;
        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let Some(cell) = self.find_cell(dim, cx, cz) else { continue };
                if (cell.role_mask & req_mask) == 0 {
                    continue;
                }
                let end = (cell.start + cell.count) as usize;
                for &si in &self.order[cell.start as usize..end] {
                    let s = &self.snaps[si as usize];
                    if s.dim != dim || s.eid == exclude_eid || s.ty != same_ty || (s.role_mask & req_mask) == 0 {
                        continue;
                    }
                    let dx = s.pos[0] - pos[0];
                    let dy = s.pos[1] - pos[1];
                    let dz = s.pos[2] - pos[2];
                    if dx.abs() > horiz_dist || dy.abs() > vert_dist || dz.abs() > horiz_dist {
                        continue;
                    }
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if best.is_none_or(|(_, bd)| d2 <= bd) {
                        best = Some((si as usize, d2));
                    }
                }
            }
        }
        best.map(|(i, d2)| (&self.snaps[i], d2))
    }

    /// Visits every mob within `max_dist` matching `req_mask` (with 1-cycle empty-cell skip).
    pub fn for_each_in_radius(
        &self,
        dim: DimensionId,
        pos: [f64; 3],
        max_dist: f64,
        req_mask: u64,
        exclude_eid: i32,
        mut f: impl FnMut(&MobSnap, f64),
    ) {
        if self.snaps.is_empty() {
            return;
        }
        let max_sq = max_dist * max_dist;
        let x0 = ((pos[0] - max_dist).floor() as i32) >> CELL_SHIFT;
        let x1 = ((pos[0] + max_dist).floor() as i32) >> CELL_SHIFT;
        let z0 = ((pos[2] - max_dist).floor() as i32) >> CELL_SHIFT;
        let z1 = ((pos[2] + max_dist).floor() as i32) >> CELL_SHIFT;

        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let Some(cell) = self.find_cell(dim, cx, cz) else { continue };
                if (cell.role_mask & req_mask) == 0 {
                    continue;
                }
                let end = (cell.start + cell.count) as usize;
                for &si in &self.order[cell.start as usize..end] {
                    let s = &self.snaps[si as usize];
                    if s.dim != dim || s.eid == exclude_eid || (s.role_mask & req_mask) == 0 {
                        continue;
                    }
                    let dx = s.pos[0] - pos[0];
                    let dy = s.pos[1] - pos[1];
                    let dz = s.pos[2] - pos[2];
                    let d2 = dx * dx + dy * dy + dz * dz;
                    if d2 <= max_sq {
                        f(s, d2);
                    }
                }
            }
        }
    }

    /// Visits every mob whose bounding box intersects `[min, max]` and matches `req_mask`.
    pub fn for_each_in_aabb(
        &self,
        dim: DimensionId,
        min: [f64; 3],
        max: [f64; 3],
        req_mask: u64,
        mut f: impl FnMut(&MobSnap),
    ) {
        if self.snaps.is_empty() {
            return;
        }
        let x0 = ((min[0] - 2.0).floor() as i32) >> CELL_SHIFT;
        let x1 = ((max[0] + 2.0).floor() as i32) >> CELL_SHIFT;
        let z0 = ((min[2] - 2.0).floor() as i32) >> CELL_SHIFT;
        let z1 = ((max[2] + 2.0).floor() as i32) >> CELL_SHIFT;

        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let Some(cell) = self.find_cell(dim, cx, cz) else { continue };
                if (cell.role_mask & req_mask) == 0 {
                    continue;
                }
                let end = (cell.start + cell.count) as usize;
                for &si in &self.order[cell.start as usize..end] {
                    let s = &self.snaps[si as usize];
                    if s.dim != dim || (s.role_mask & req_mask) == 0 {
                        continue;
                    }
                    let hw = f64::from(s.hw);
                    let h = f64::from(s.h);
                    if s.pos[0] + hw >= min[0]
                        && s.pos[0] - hw <= max[0]
                        && s.pos[1] + h >= min[1]
                        && s.pos[1] <= max[1]
                        && s.pos[2] + hw >= min[2]
                        && s.pos[2] - hw <= max[2]
                    {
                        f(s);
                    }
                }
            }
        }
    }

    /// O(1) spatial raycast against alive mob & End Crystal hitboxes (inflated by 0.3 like vanilla `ProjectileUtil`).
    /// Only inspects the 8x8 cells overlapped by the ray's bounding box.
    pub fn raycast_mob(
        &self,
        dim: DimensionId,
        start: [f64; 3],
        vel: [f64; 3],
        max_t: f64,
        skip_eid: i32,
        ray_aabb_t: impl Fn([f64; 3], [f64; 3], [f64; 6]) -> Option<f64>,
    ) -> Option<(usize, i32, f64)> {
        if self.snaps.is_empty() {
            return None;
        }
        let end_x = start[0] + vel[0] * max_t;
        let end_z = start[2] + vel[2] * max_t;
        let pad = if self.has_dragon[dim.index()] { 10.0 } else { 2.0 };
        let x0 = (start[0].min(end_x) - pad).floor() as i32 >> CELL_SHIFT;
        let x1 = (start[0].max(end_x) + pad).floor() as i32 >> CELL_SHIFT;
        let z0 = (start[2].min(end_z) - pad).floor() as i32 >> CELL_SHIFT;
        let z1 = (start[2].max(end_z) + pad).floor() as i32 >> CELL_SHIFT;

        let mut best: Option<(usize, i32, f64)> = None;
        for cx in x0..=x1 {
            for cz in z0..=z1 {
                let Some(cell) = self.find_cell(dim, cx, cz) else { continue };
                let end = (cell.start + cell.count) as usize;
                for &si in &self.order[cell.start as usize..end] {
                    let s = &self.snaps[si as usize];
                    if s.dim != dim || (skip_eid != 0 && s.eid == skip_eid) {
                        continue;
                    }
                    if s.is_dragon {
                        for part in super::behaviors::bosses::EnderDragonState::compute_parts(s.pos, s.yaw) {
                            let bb = [
                                part.min[0] - 0.3,
                                part.min[1] - 0.3,
                                part.min[2] - 0.3,
                                part.max[0] + 0.3,
                                part.max[1] + 0.3,
                                part.max[2] + 0.3,
                            ];
                            if let Some(t) = ray_aabb_t(start, vel, bb) {
                                if t <= max_t && best.is_none_or(|(_, _, bt)| t < bt) {
                                    best = Some((s.ent_idx as usize, s.eid, t));
                                }
                            }
                        }
                        continue;
                    }
                    let hw = s.hw as f64 + 0.3;
                    let bb = [
                        s.pos[0] - hw,
                        s.pos[1] - 0.3,
                        s.pos[2] - hw,
                        s.pos[0] + hw,
                        s.pos[1] + s.h as f64 + 0.3,
                        s.pos[2] + hw,
                    ];
                    if let Some(t) = ray_aabb_t(start, vel, bb) {
                        if t <= max_t && best.is_none_or(|(_, _, bt)| t < bt) {
                            best = Some((s.ent_idx as usize, s.eid, t));
                        }
                    }
                }
            }
        }
        best
    }
}

#[cfg(test)]
mod tests {
    use super::super::mobs::{ROLE_CAT_OCELOT, ROLE_WOLF};
    use super::super::MobState;
    use super::*;
    use uuid::Uuid;

    #[test]
    fn spatial_grid_filters_by_role_bitmask_and_raycasts_accurately() {
        rine_data::init();
        let ents = &rine_data::get().entities;
        let z_ty = ents.id("zombie").unwrap() as u16;
        let c_ty = ents.id("cat").unwrap() as u16;

        let mut list = Vec::new();
        for i in 0..50 {
            list.push(Ent::new(
                100 + i,
                Uuid::nil(),
                z_ty,
                Kind::Mob(Box::new(MobState::new(z_ty))),
                [i as f64 * 0.2, 64.0, 0.5],
                [0.0; 3],
            ));
        }
        list.push(Ent::new(
            999,
            Uuid::nil(),
            c_ty,
            Kind::Mob(Box::new(MobState::new(c_ty))),
            [4.5, 64.0, 0.5],
            [0.0; 3],
        ));

        let mut grid = MobSpatialGrid::new();
        grid.rebuild(&list);
        assert_eq!(grid.len(), 51);

        let cat = grid.nearest_matching(DimensionId::Overworld, [0.5, 64.0, 0.5], 8.0, ROLE_CAT_OCELOT, 0, 0, None);
        assert_eq!(cat.map(|(s, _)| s.eid), Some(999));

        let no_wolf = grid.nearest_matching(DimensionId::Overworld, [0.5, 64.0, 0.5], 16.0, ROLE_WOLF, 0, 0, None);
        assert!(no_wolf.is_none());

        let hit = grid.raycast_mob(DimensionId::Overworld, [-1.0, 65.0, 0.5], [2.0, 0.0, 0.0], 1.0, 0, crate::game::projectile::ray_aabb_t);
        assert!(hit.is_some());
        assert_eq!(hit.unwrap().1, 100);
    }

    #[test]
    fn phase1_cross_dimension_isolation_and_end_crystal_raycast() {
        rine_data::init();
        let ents = &rine_data::get().entities;
        let z_ty = ents.id("zombie").unwrap() as u16;
        let crystal_ty = ents.id("end_crystal").unwrap() as u16;

        let mut nether_zombie = Ent::new(201, Uuid::nil(), z_ty, Kind::Mob(Box::new(MobState::new(z_ty))), [2.0, 64.0, 0.5], [0.0; 3]);
        nether_zombie.dim = DimensionId::Nether;

        let mut end_crystal = Ent::new(
            301,
            Uuid::nil(),
            crystal_ty,
            Kind::Utility(UtilityKind::EndCrystal { show_bottom: true, beam_target: None }),
            [5.0, 64.0, 0.5],
            [0.0; 3],
        );
        end_crystal.dim = DimensionId::End;

        let mut end_crystal_2 = Ent::new(
            302,
            Uuid::nil(),
            crystal_ty,
            Kind::Utility(UtilityKind::EndCrystal { show_bottom: true, beam_target: None }),
            [15.0, 64.0, 0.5],
            [0.0; 3],
        );
        end_crystal_2.dim = DimensionId::End;

        let list = vec![nether_zombie, end_crystal, end_crystal_2];
        let mut grid = MobSpatialGrid::new();
        grid.rebuild(&list);

        // Cross-dimension isolation: Nether zombie is invisible to Overworld queries, visible in Nether.
        assert!(grid.nearest_matching(DimensionId::Overworld, [2.0, 64.0, 0.5], 16.0, ROLE_LIVING_ANY, 0, 0, None).is_none());
        assert_eq!(grid.nearest_matching(DimensionId::Nether, [2.0, 64.0, 0.5], 16.0, ROLE_LIVING_ANY, 0, 0, None).map(|(s, _)| s.eid), Some(201));
        assert!(grid.raycast_mob(DimensionId::Overworld, [0.0, 65.0, 0.5], [5.0, 0.0, 0.0], 1.0, 0, crate::game::projectile::ray_aabb_t).is_none());
        assert_eq!(grid.raycast_mob(DimensionId::Nether, [0.0, 65.0, 0.5], [5.0, 0.0, 0.0], 1.0, 0, crate::game::projectile::ray_aabb_t).map(|(_, eid, _)| eid), Some(201));

        // End crystal count per dimension + projectile raycast hits EndCrystal in End (not Overworld).
        assert_eq!(grid.end_crystal_count(DimensionId::End), 2);
        assert_eq!(grid.end_crystal_count(DimensionId::Overworld), 0);
        assert!(grid.raycast_mob(DimensionId::Overworld, [2.0, 65.0, 0.5], [6.0, 0.0, 0.0], 1.0, 0, crate::game::projectile::ray_aabb_t).is_none());
        let crystal_hit = grid.raycast_mob(DimensionId::End, [2.0, 65.0, 0.5], [6.0, 0.0, 0.0], 1.0, 0, crate::game::projectile::ray_aabb_t);
        assert_eq!(crystal_hit.map(|(_, eid, _)| eid), Some(301));
    }
}
