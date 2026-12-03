//! Vanilla 26.3 `ArmorStand` and `Painting` decoration entity simulation.
//!
//! Covers:
//! - `net.minecraft.world.entity.decoration.painting.Painting` & `PaintingVariant` / `PaintingVariants`:
//!   precomputed O(1) variant dimension + `minecraft:placeable` LUT, `Painting.create` max-area selection,
//!   `calculateBoundingBoxStatic`, `HangingEntity.survives` / `canCoexist(false)` / `hasLevelCollision`,
//!   100-tick survival check, attack/explosion breaking & drops, synched metadata (IDs 8, 9), and NBT.
//! - `net.minecraft.world.entity.decoration.ArmorStand` & `ArmorStandItem`:
//!   6 equipment slots, `interact` / `getClickedSlot` / `isDisabled` / `swapItem`, `hurtServer` 5-tick
//!   wobble / creative break / survival double-hit / explosion drops / oak planks particles, client flags
//!   (`Small`, `ShowArms`, `NoBasePlate`, `Marker`, `Invisible`), 6 pose `Rotations` (IDs 15..=21),
//!   `C_SET_EQUIPMENT` sync, and full vanilla 26.3 NBT (`Pose`, `DisabledSlots`, `equipment`, flags).

use crate::components;
use crate::components::item_behavior::{equippable_override, ComponentOverride};
use crate::item_use::{self, ItemUseKind};
use crate::out;
use crate::stack::Stack;
use bytes::{Bytes, BytesMut};
use rine_protocol::nbt::Tag;
use rine_protocol::Writer;
use rine_world::DimensionId;
use std::sync::OnceLock;

/// Direction 3D step `(dx, dy, dz)` matching `net.minecraft.core.Direction`.
#[inline]
pub const fn dir_step(dir: u8) -> (i32, i32, i32) {
    match dir {
        0 => (0, -1, 0),
        1 => (0, 1, 0),
        2 => (0, 0, -1),
        3 => (0, 0, 1),
        4 => (-1, 0, 0),
        5 => (1, 0, 0),
        _ => (0, 0, 1),
    }
}

/// Horizontal 2D data value (`SOUTH=0, WEST=1, NORTH=2, EAST=3`).
#[inline]
pub const fn dir_2d(dir: u8) -> i32 {
    match dir {
        2 => 2,
        3 => 0,
        4 => 1,
        5 => 3,
        _ => 0,
    }
}

/// Converts 2D legacy facing (`0=SOUTH, 1=WEST, 2=NORTH, 3=EAST`) to 3D direction (`2..=5`).
#[inline]
pub const fn dir_from_2d(d2d: i32) -> u8 {
    match d2d.rem_euclid(4) {
        0 => 3,
        1 => 4,
        2 => 2,
        _ => 5,
    }
}

/// Counter-clockwise horizontal direction (`Direction.getCounterClockWise`).
#[inline]
const fn dir_ccw(dir: u8) -> u8 {
    match dir {
        2 => 4, // NORTH -> WEST
        4 => 3, // WEST -> SOUTH
        3 => 5, // SOUTH -> EAST
        5 => 2, // EAST -> NORTH
        _ => 5,
    }
}

#[inline]
pub fn aabb_intersects(a_min: [f64; 3], a_max: [f64; 3], b_min: [f64; 3], b_max: [f64; 3]) -> bool {
    a_min[0] < b_max[0]
        && a_max[0] > b_min[0]
        && a_min[1] < b_max[1]
        && a_max[1] > b_min[1]
        && a_min[2] < b_max[2]
        && a_max[2] > b_min[2]
}

#[inline]
pub fn is_diode_block(block_id: u16) -> bool {
    static DIODES: OnceLock<(u16, u16)> = OnceLock::new();
    let &(rep, cmp) = DIODES.get_or_init(|| {
        let b = &rine_data::get().blocks;
        (
            b.block("repeater").map_or(u16::MAX, |x| x.id as u16),
            b.block("comparator").map_or(u16::MAX, |x| x.id as u16),
        )
    });
    block_id == rep || block_id == cmp
}

/// `Level.noBlockCollision` check against block collision shapes in `[min, max]`.
pub fn has_block_collision(mut get_block: impl FnMut(i32, i32, i32) -> u16, min: [f64; 3], max: [f64; 3]) -> bool {
    let b = &rine_data::get().blocks;
    let x0 = (min[0] - 1.0e-7).floor() as i32;
    let x1 = (max[0] + 1.0e-7).floor() as i32;
    let y0 = (min[1] - 1.0e-7).floor() as i32;
    let y1 = (max[1] + 1.0e-7).floor() as i32;
    let z0 = (min[2] - 1.0e-7).floor() as i32;
    let z1 = (max[2] + 1.0e-7).floor() as i32;
    for x in x0..=x1 {
        for y in y0..=y1 {
            for z in z0..=z1 {
                let st = get_block(x, y, z);
                let si = b.state(st);
                if (si.flags & rine_data::blocks::flag::NO_COLLISION) != 0 {
                    continue;
                }
                for bb in &b.shapes[si.shape as usize] {
                    let bmin0 = x as f64 + bb[0] as f64;
                    let bmin1 = y as f64 + bb[1] as f64;
                    let bmin2 = z as f64 + bb[2] as f64;
                    let bmax0 = x as f64 + bb[3] as f64;
                    let bmax1 = y as f64 + bb[4] as f64;
                    let bmax2 = z as f64 + bb[5] as f64;
                    if bmin0 < max[0] - 1.0e-7
                        && bmax0 > min[0] + 1.0e-7
                        && bmin1 < max[1] - 1.0e-7
                        && bmax1 > min[1] + 1.0e-7
                        && bmin2 < max[2] - 1.0e-7
                        && bmax2 > min[2] + 1.0e-7
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Compact snapshot of a live hanging entity for `HangingEntity.canCoexist`.
#[derive(Clone, Copy, Debug)]
pub struct HangingSnap {
    pub eid: i32,
    pub dim: DimensionId,
    pub facing: u8,
    pub is_painting: bool,
    pub min: [f64; 3],
    pub max: [f64; 3],
}

// ============================================================================
// Painting (`net.minecraft.world.entity.decoration.painting.Painting`)
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub struct PaintingVariantInfo {
    pub width: u8,
    pub height: u8,
    pub placeable: bool,
}

impl PaintingVariantInfo {
    #[inline]
    pub const fn area(self) -> u16 {
        (self.width as u16) * (self.height as u16)
    }
}

struct PaintingVariantLut {
    by_id: Vec<PaintingVariantInfo>,
    placeable_ids: Vec<u16>,
}

fn vanilla_painting_dims(short_name: &str) -> (u8, u8) {
    match short_name {
        "kebab" | "aztec" | "alban" | "aztec2" | "bomb" | "plant" | "wasteland" | "meditative" => (1, 1),
        "pool" | "courbet" | "sea" | "sunset" | "creebet" => (2, 1),
        "wanderer" | "graham" | "prairie_ride" => (1, 2),
        "match" | "bust" | "stage" | "void" | "skull_and_roses" | "wither" | "earth" | "wind" | "water" | "fire"
        | "baroque" | "humble" => (2, 2),
        "fighters" | "changing" | "finding" | "lowmist" | "passage" => (4, 2),
        "bouquet" | "cavebird" | "cotan" | "endboss" | "fern" | "owlemons" | "sunflowers" | "tides" | "dennis" => {
            (3, 3)
        }
        "backyard" | "pond" => (3, 4),
        "skeleton" | "donkey_kong" => (4, 3),
        "pointer" | "pigscene" | "burning_skull" | "unpacked" | "orb" => (4, 4),
        _ => (1, 1),
    }
}

fn painting_lut() -> &'static PaintingVariantLut {
    static LUT: OnceLock<PaintingVariantLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let regs = &rine_data::get().registries;
        let placeable_set: ahash::AHashSet<&str> = regs
            .tags
            .get("minecraft:painting_variant")
            .and_then(|m| m.get("minecraft:placeable"))
            .map(|v| v.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let mut by_id = Vec::new();
        let mut placeable_ids = Vec::new();
        if let Some(reg) = regs.find("minecraft:painting_variant") {
            by_id.reserve(reg.entries.len());
            for (i, full_name) in reg.entries.iter().enumerate() {
                let short = full_name.strip_prefix("minecraft:").unwrap_or(full_name.as_str());
                let (width, height) = vanilla_painting_dims(short);
                let placeable = placeable_set.contains(full_name.as_str());
                by_id.push(PaintingVariantInfo { width, height, placeable });
                if placeable {
                    placeable_ids.push(i as u16);
                }
            }
        }
        if by_id.is_empty() {
            by_id.push(PaintingVariantInfo { width: 1, height: 1, placeable: true });
            placeable_ids.push(0);
        }
        PaintingVariantLut { by_id, placeable_ids }
    })
}

#[inline]
pub fn painting_variant_info(variant: u16) -> PaintingVariantInfo {
    let lut = painting_lut();
    lut.by_id
        .get(variant as usize)
        .copied()
        .unwrap_or(PaintingVariantInfo { width: 1, height: 1, placeable: false })
}

#[inline]
pub fn painting_variant_id_by_name(name: &str) -> Option<u16> {
    rine_data::get()
        .registries
        .find("minecraft:painting_variant")
        .and_then(|r| r.id_with_default_ns(name))
        .map(|id| id as u16)
}

#[inline]
pub fn painting_variant_name(variant: u16) -> Option<&'static str> {
    rine_data::get()
        .registries
        .find("minecraft:painting_variant")
        .and_then(|r| r.name(u32::from(variant)))
}

#[inline]
fn painting_item_id() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| rine_data::get().items.by_name("painting").map_or(0, |i| i.id))
}

/// Vanilla `Painting` simulation state (`net.minecraft.world.entity.decoration.painting.Painting`).
#[derive(Clone, Debug)]
pub struct PaintingState {
    facing: u8,
    variant: u16,
    block_pos: [i32; 3],
    ticks_since_check: u8,
}

impl PaintingState {
    /// Vanilla `Painting` / `HangingEntity` defaults (`facing = SOUTH`, `variant = 0`).
    #[inline]
    pub fn new() -> Self {
        Self { facing: 3, variant: 0, block_pos: [0, 0, 0], ticks_since_check: 0 }
    }

    #[inline]
    pub fn facing(&self) -> u8 {
        self.facing
    }

    #[inline]
    pub fn variant(&self) -> u16 {
        self.variant
    }

    #[inline]
    pub fn block_pos(&self) -> [i32; 3] {
        self.block_pos
    }

    #[inline]
    pub fn set_variant(&mut self, variant: u16) {
        self.variant = variant;
    }

    /// `Painting.setDirection` (horizontal only: 2..=5) + `recalculateBoundingBox`.
    pub fn set_direction(&mut self, dir: u8) -> ([f64; 3], [f32; 2]) {
        self.facing = if (2..=5).contains(&dir) { dir } else { 3 };
        let (min, max) = self.bounding_box();
        let center = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5, (min[2] + max[2]) * 0.5];
        let rot = [(dir_2d(self.facing) * 90) as f32, 0.0];
        (center, rot)
    }

    /// `Painting.calculateBoundingBoxStatic`.
    #[inline]
    pub fn bounding_box_for(block_pos: [i32; 3], facing: u8, width: u8, height: u8) -> ([f64; 3], [f64; 3]) {
        let (sx, _, sz) = dir_step(facing);
        let ax = block_pos[0] as f64 + 0.5 - (sx as f64) * 0.46875;
        let ay = block_pos[1] as f64 + 0.5;
        let az = block_pos[2] as f64 + 0.5 - (sz as f64) * 0.46875;
        let h_off = if width % 2 == 0 { 0.5 } else { 0.0 };
        let v_off = if height % 2 == 0 { 0.5 } else { 0.0 };
        let (lx, _, lz) = dir_step(dir_ccw(facing));
        let cx = ax + (lx as f64) * h_off;
        let cy = ay + v_off;
        let cz = az + (lz as f64) * h_off;
        let hx = if facing == 4 || facing == 5 { 0.03125 } else { width as f64 * 0.5 };
        let hy = height as f64 * 0.5;
        let hz = if facing == 2 || facing == 3 { 0.03125 } else { width as f64 * 0.5 };
        ([cx - hx, cy - hy, cz - hz], [cx + hx, cy + hy, cz + hz])
    }

    #[inline]
    pub fn bounding_box(&self) -> ([f64; 3], [f64; 3]) {
        let info = painting_variant_info(self.variant);
        Self::bounding_box_for(self.block_pos, self.facing, info.width, info.height)
    }

    #[inline]
    pub fn center(&self) -> [f64; 3] {
        let (min, max) = self.bounding_box();
        [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5, (min[2] + max[2]) * 0.5]
    }

    /// `HangingEntity.survives` + `calculateSupportBox` + `canCoexist(false)` + `hasLevelCollision`.
    pub fn survives_with(
        &self,
        mut get_block: impl FnMut(i32, i32, i32) -> u16,
        border: (f64, f64, f64, f64),
        hanging: &[HangingSnap],
        self_eid: i32,
        dim: DimensionId,
    ) -> bool {
        let (pmin, pmax) = self.bounding_box();
        if pmin[0] < border.0 || pmax[0] > border.1 || pmin[2] < border.2 || pmax[2] > border.3 {
            return false;
        }
        if has_block_collision(&mut get_block, pmin, pmax) {
            return false;
        }
        // `HangingEntity.calculateSupportBox`: move(dir * -0.5).deflate(1e-7)
        let (sx, _, sz) = dir_step(self.facing);
        let dx = -(sx as f64) * 0.5;
        let dz = -(sz as f64) * 0.5;
        let smin = [pmin[0] + dx + 1.0e-7, pmin[1] + 1.0e-7, pmin[2] + dz + 1.0e-7];
        let smax = [pmax[0] + dx - 1.0e-7, pmax[1] - 1.0e-7, pmax[2] + dz - 1.0e-7];
        let x0 = smin[0].floor() as i32;
        let x1 = smax[0].floor() as i32;
        let y0 = smin[1].floor() as i32;
        let y1 = smax[1].floor() as i32;
        let z0 = smin[2].floor() as i32;
        let z1 = smax[2].floor() as i32;
        let b = &rine_data::get().blocks;
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    let st = get_block(x, y, z);
                    let si = b.state(st);
                    let solid = (si.flags & rine_data::blocks::flag::SOLID) != 0 || is_diode_block(si.block);
                    if !solid {
                        return false;
                    }
                }
            }
        }
        self.coexists_with(hanging, self_eid, dim, pmin, pmax)
    }

    /// `HangingEntity.canCoexist(false)`: blocks overlapping any painting OR any same-facing hanging entity.
    #[inline]
    pub fn coexists_with(
        &self,
        hanging: &[HangingSnap],
        self_eid: i32,
        dim: DimensionId,
        pmin: [f64; 3],
        pmax: [f64; 3],
    ) -> bool {
        for h in hanging {
            if h.eid != self_eid
                && h.dim == dim
                && (h.is_painting || h.facing == self.facing)
                && aabb_intersects(pmin, pmax, h.min, h.max)
            {
                return false;
            }
        }
        true
    }

    /// `Painting.create`: selects a random max-area surviving variant from `minecraft:placeable`.
    /// If `forced_variant` is `Some(v)`, uses that variant directly without filtering by `placeable`.
    pub fn create(
        block_pos: [i32; 3],
        facing: u8,
        forced_variant: Option<u16>,
        mut get_block: impl FnMut(i32, i32, i32) -> u16,
        border: (f64, f64, f64, f64),
        hanging: &[HangingSnap],
        self_eid: i32,
        dim: DimensionId,
        rng_seed: u64,
    ) -> Option<(Self, [f64; 3], [f32; 2])> {
        if !(2..=5).contains(&facing) {
            return None;
        }
        let mut candidate = Self { facing, variant: 0, block_pos, ticks_since_check: 0 };
        if let Some(v) = forced_variant {
            candidate.variant = v;
            let (center, rot) = candidate.set_direction(facing);
            return candidate
                .survives_with(&mut get_block, border, hanging, self_eid, dim)
                .then_some((candidate, center, rot));
        }
        let lut = painting_lut();
        if lut.placeable_ids.is_empty() {
            return None;
        }
        // Zero-allocation stack buffer for max-area surviving variants (51 vanilla variants <= 64).
        let mut best = [0u16; 64];
        let mut best_len = 0usize;
        let mut max_area = 0u16;
        for &vid in &lut.placeable_ids {
            let area = lut.by_id[vid as usize].area();
            if area < max_area {
                continue;
            }
            candidate.variant = vid;
            if !candidate.survives_with(&mut get_block, border, hanging, self_eid, dim) {
                continue;
            }
            if area > max_area {
                max_area = area;
                best[0] = vid;
                best_len = 1;
            } else if best_len < best.len() {
                best[best_len] = vid;
                best_len += 1;
            }
        }
        if best_len == 0 {
            return None;
        }
        let mut s = (rng_seed | 1).wrapping_add(0x9E37_79B9_7F4A_7C15);
        s = (s ^ (s >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        s = (s ^ (s >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let pick = ((s ^ (s >> 31)) as usize) % best_len;
        candidate.variant = best[pick];
        let (center, rot) = candidate.set_direction(facing);
        Some((candidate, center, rot))
    }

    /// `Painting.dropItem`: returns `(drop_stack, drop_pos, sound)`.
    pub fn drop_result(&self, creative: bool, entity_drops: bool, custom_name: Option<&Tag>) -> (Option<Stack>, [f64; 3], &'static str) {
        let c = self.center();
        let (sx, _, sz) = dir_step(self.facing);
        let drop_pos = [c[0] + (sx as f64) * 0.15, c[1], c[2] + (sz as f64) * 0.15];
        let stack = if entity_drops && !creative {
            let mut s = Stack::new(painting_item_id(), 1);
            if let Some(cn) = custom_name {
                s.set_component_nbt(components::ids().custom_name, cn.clone());
            }
            Some(s)
        } else {
            None
        };
        (stack, drop_pos, "minecraft:entity.painting.break")
    }

    /// Periodic 100-tick survival check (`BlockAttachedEntity.tick`).
    /// Returns `Some(check_coexist_only)` when detached.
    pub fn tick_survival(
        &mut self,
        mut get_block: impl FnMut(i32, i32, i32) -> u16,
        eid: i32,
        dim: DimensionId,
        border: (f64, f64, f64, f64),
        hanging: &[HangingSnap],
        removed: &mut bool,
    ) -> Option<bool> {
        self.ticks_since_check = self.ticks_since_check.wrapping_add(1);
        if self.ticks_since_check < 100 {
            return None;
        }
        self.ticks_since_check = 0;
        if !self.survives_with(&mut get_block, border, &[], eid, dim) {
            *removed = true;
            return Some(false);
        }
        let (pmin, pmax) = self.bounding_box();
        if !self.coexists_with(hanging, eid, dim, pmin, pmax) {
            return Some(true);
        }
        None
    }

    /// Encodes `Painting` synched metadata (`DATA_DIRECTION=8` serializer 12, `DATA_PAINTING_VARIANT_ID=9` serializer 34).
    pub fn encode_spawn_meta(&self, eid: i32) -> BytesMut {
        let mut m = out::Meta::new(eid);
        if self.facing != 3 {
            m = m.typed_varint(8, 12, i32::from(self.facing));
        }
        // `ByteBufCodecs.holder(Registries.PAINTING_VARIANT, ...)`: registry id + 1.
        m = m.typed_varint(9, 34, i32::from(self.variant) + 1);
        m.finish()
    }

    /// `Painting.addAdditionalSaveData` + `BlockAttachedEntity.addAdditionalSaveData`.
    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        out.push(("facing".into(), Tag::Byte(dir_2d(self.facing) as i8)));
        out.push(("block_pos".into(), Tag::IntArray(self.block_pos.to_vec())));
        if let Some(name) = painting_variant_name(self.variant) {
            out.push(("variant".into(), Tag::String(name.to_string())));
        }
    }

    /// `Painting.readAdditionalSaveData` + `BlockAttachedEntity.readAdditionalSaveData`.
    pub fn load_nbt(&mut self, t: &Tag, entity_pos: [f64; 3]) -> ([f64; 3], [f32; 2]) {
        if let Some(Tag::IntArray(arr)) = t.get("block_pos") {
            if arr.len() == 3 {
                let bp = [arr[0], arr[1], arr[2]];
                let dx = bp[0] as f64 - entity_pos[0];
                let dy = bp[1] as f64 - entity_pos[1];
                let dz = bp[2] as f64 - entity_pos[2];
                if dx * dx + dy * dy + dz * dz < 256.0 {
                    self.block_pos = bp;
                }
            }
        } else {
            self.block_pos = [
                entity_pos[0].floor() as i32,
                entity_pos[1].floor() as i32,
                entity_pos[2].floor() as i32,
            ];
        }
        let dir = t.get("facing").and_then(Tag::as_int).map(dir_from_2d).unwrap_or(3);
        if let Some(vname) = t.get_str("variant") {
            if let Some(id) = painting_variant_id_by_name(vname) {
                self.variant = id;
            }
        }
        self.set_direction(dir)
    }
}

impl Default for PaintingState {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// ArmorStand (`net.minecraft.world.entity.decoration.ArmorStand`)
// ============================================================================

pub const AS_FLAG_SMALL: u8 = 1;
pub const AS_FLAG_SHOW_ARMS: u8 = 4;
pub const AS_FLAG_NO_BASEPLATE: u8 = 8;
pub const AS_FLAG_MARKER: u8 = 16;

pub const AS_SLOT_MAINHAND: usize = 0;
pub const AS_SLOT_OFFHAND: usize = 1;
pub const AS_SLOT_FEET: usize = 2;
pub const AS_SLOT_LEGS: usize = 3;
pub const AS_SLOT_CHEST: usize = 4;
pub const AS_SLOT_HEAD: usize = 5;

const AS_SLOT_NAMES: [&str; 6] = ["mainhand", "offhand", "feet", "legs", "chest", "head"];
/// Maps our 0..6 slot index to `EquipmentSlot.getId()` (`MAINHAND=0, OFFHAND=5, FEET=1, LEGS=2, CHEST=3, HEAD=4`).
const AS_SLOT_FILTER_ID: [u32; 6] = [0, 5, 1, 2, 3, 4];

pub const DEFAULT_HEAD_POSE: [f32; 3] = [0.0, 0.0, 0.0];
pub const DEFAULT_BODY_POSE: [f32; 3] = [0.0, 0.0, 0.0];
pub const DEFAULT_LEFT_ARM_POSE: [f32; 3] = [-10.0, 0.0, -10.0];
pub const DEFAULT_RIGHT_ARM_POSE: [f32; 3] = [-15.0, 0.0, 10.0];
pub const DEFAULT_LEFT_LEG_POSE: [f32; 3] = [-1.0, 0.0, -1.0];
pub const DEFAULT_RIGHT_LEG_POSE: [f32; 3] = [1.0, 0.0, 1.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ArmorStandPose {
    pub head: [f32; 3],
    pub body: [f32; 3],
    pub left_arm: [f32; 3],
    pub right_arm: [f32; 3],
    pub left_leg: [f32; 3],
    pub right_leg: [f32; 3],
}

impl Default for ArmorStandPose {
    #[inline]
    fn default() -> Self {
        Self {
            head: DEFAULT_HEAD_POSE,
            body: DEFAULT_BODY_POSE,
            left_arm: DEFAULT_LEFT_ARM_POSE,
            right_arm: DEFAULT_RIGHT_ARM_POSE,
            left_leg: DEFAULT_LEFT_LEG_POSE,
            right_leg: DEFAULT_RIGHT_LEG_POSE,
        }
    }
}

/// Vanilla `PushReaction` for `ArmorStand.getPistonPushReaction`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArmorStandPistonReaction {
    /// Normal armor stands can be pushed by pistons (`PushReaction.NORMAL`).
    Normal,
    /// Marker armor stands ignore piston pushes (`PushReaction.IGNORE`).
    Ignore,
}

#[derive(Clone, Debug)]
pub enum ArmorStandHurtOut {
    Ignored,
    Wobble,
    Broken {
        stand_drop: Option<Stack>,
        equip_drops: Vec<Stack>,
        show_particles: bool,
    },
}

/// Full outcome of `ArmorStand.hurtServer` across all damage sources (including non-lethal fire/burn).
#[derive(Clone, Debug)]
pub enum ArmorStandDamageOut {
    Ignored,
    Wobble,
    Damaged {
        ignite_ticks: i32,
    },
    Broken {
        stand_drop: Option<Stack>,
        equip_drops: Vec<Stack>,
        show_particles: bool,
    },
}

#[inline]
fn armor_stand_item_id() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| rine_data::get().items.by_name("armor_stand").map_or(0, |i| i.id))
}

#[inline]
fn has_vanishing_curse(st: &Stack) -> bool {
    if st.is_empty() || st.patch.is_none() {
        return false;
    }
    if crate::combat_data::stack_enchants(st).get("vanishing_curse") > 0 {
        return true;
    }
    let Some(tag) = st.component_nbt(components::ids().enchantments) else { return false };
    tag.get("vanishing_curse").and_then(Tag::as_int).unwrap_or(0) > 0
        || tag.get("minecraft:vanishing_curse").and_then(Tag::as_int).unwrap_or(0) > 0
}

/// Vanilla `ArmorStand` simulation state (`net.minecraft.world.entity.decoration.ArmorStand`).
#[derive(Clone, Debug)]
pub struct ArmorStandState {
    pub flags: u8,
    pub invisible: bool,
    pub disabled_slots: i32,
    pub health: f32,
    pub last_hit: u64,
    pub pose: ArmorStandPose,
    pub slots: [Stack; 6],
    pub dirty_equip_mask: u8,
}

impl Default for ArmorStandState {
    fn default() -> Self {
        Self::new()
    }
}

impl ArmorStandState {
    pub fn new() -> Self {
        Self {
            flags: 0,
            invisible: false,
            disabled_slots: 0,
            health: 20.0,
            last_hit: 0,
            pose: ArmorStandPose::default(),
            slots: [Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY],
            dirty_equip_mask: 0,
        }
    }

    #[inline]
    pub fn is_small(&self) -> bool {
        (self.flags & AS_FLAG_SMALL) != 0
    }

    #[inline]
    pub fn show_arms(&self) -> bool {
        (self.flags & AS_FLAG_SHOW_ARMS) != 0
    }

    #[inline]
    pub fn no_base_plate(&self) -> bool {
        (self.flags & AS_FLAG_NO_BASEPLATE) != 0
    }

    #[inline]
    pub fn is_marker(&self) -> bool {
        (self.flags & AS_FLAG_MARKER) != 0
    }

    #[inline]
    pub fn is_invisible(&self) -> bool {
        self.invisible
    }

    #[inline]
    pub fn set_flag(&mut self, bit: u8, value: bool) {
        if value {
            self.flags |= bit;
        } else {
            self.flags &= !bit;
        }
    }

    /// `ArmorStand.getDefaultDimensions`: `(0, 0)` marker, `(0.25, 0.9875)` small, `(0.5, 1.975)` normal.
    #[inline]
    pub fn dimensions(&self) -> (f64, f64) {
        if self.is_marker() {
            (0.0, 0.0)
        } else if self.is_small() {
            (0.25, 0.9875)
        } else {
            (0.5, 1.975)
        }
    }

    /// `ArmorStand.isDisabled(EquipmentSlot)`.
    #[inline]
    pub fn is_disabled(&self, slot: usize) -> bool {
        if slot >= 6 {
            return true;
        }
        let bit = AS_SLOT_FILTER_ID[slot];
        (self.disabled_slots & (1i32 << bit)) != 0 || ((slot == AS_SLOT_MAINHAND || slot == AS_SLOT_OFFHAND) && !self.show_arms())
    }

    /// `ArmorStand.canUseSlot` + `LivingEntity.getEquipmentSlotForItem`.
    pub fn equipment_slot_for_item(&self, stack: &Stack) -> usize {
        if stack.is_empty() {
            return AS_SLOT_MAINHAND;
        }
        let player_slot = match equippable_override(stack.patch.as_deref()) {
            ComponentOverride::Custom(spec) => spec.player_slot,
            ComponentOverride::Removed => None,
            ComponentOverride::Default => match item_use::kind(stack.item) {
                ItemUseKind::Equippable(spec) => Some(spec.slot as usize),
                _ => None,
            },
        };
        let slot = match player_slot {
            Some(5) => AS_SLOT_HEAD,
            Some(6) => AS_SLOT_CHEST,
            Some(7) => AS_SLOT_LEGS,
            Some(8) => AS_SLOT_FEET,
            Some(45) => AS_SLOT_OFFHAND,
            _ => return AS_SLOT_MAINHAND,
        };
        if !self.is_disabled(slot) { slot } else { AS_SLOT_MAINHAND }
    }

    /// `ArmorStand.getClickedSlot(Vec3 location)`.
    pub fn clicked_slot(&self, location_y: f64) -> usize {
        let small = self.is_small();
        let scale = if small { 0.5 } else { 1.0 };
        let y = location_y / scale;
        if y >= 0.1 && y < 0.1 + (if small { 0.8 } else { 0.45 }) && !self.slots[AS_SLOT_FEET].is_empty() {
            AS_SLOT_FEET
        } else if y >= 0.9 + (if small { 0.3 } else { 0.0 })
            && y < 0.9 + (if small { 1.0 } else { 0.7 })
            && !self.slots[AS_SLOT_CHEST].is_empty()
        {
            AS_SLOT_CHEST
        } else if y >= 0.4 && y < 0.4 + (if small { 1.0 } else { 0.8 }) && !self.slots[AS_SLOT_LEGS].is_empty() {
            AS_SLOT_LEGS
        } else if y >= 1.6 && !self.slots[AS_SLOT_HEAD].is_empty() {
            AS_SLOT_HEAD
        } else if self.slots[AS_SLOT_MAINHAND].is_empty() && !self.slots[AS_SLOT_OFFHAND].is_empty() {
            AS_SLOT_OFFHAND
        } else {
            AS_SLOT_MAINHAND
        }
    }

    #[inline]
    pub fn set_slot(&mut self, slot: usize, stack: Stack) {
        if slot < 6 {
            self.slots[slot] = stack;
            self.dirty_equip_mask |= 1u8 << slot;
        }
    }

    /// `ArmorStand.interact` + `swapItem`.
    /// Mutates `player_held` in-place and returns `true` if the interaction succeeded.
    pub fn interact(&mut self, player_held: &mut Stack, location_y: f64, creative: bool) -> bool {
        if self.is_marker() {
            return false;
        }
        let item_slot = self.equipment_slot_for_item(player_held);
        if player_held.is_empty() {
            let clicked = self.clicked_slot(location_y);
            let target = if self.is_disabled(clicked) { item_slot } else { clicked };
            if !self.slots[target].is_empty() {
                return self.swap_item(target, player_held, creative);
            }
            false
        } else {
            if self.is_disabled(item_slot) {
                return false;
            }
            if (item_slot == AS_SLOT_MAINHAND || item_slot == AS_SLOT_OFFHAND) && !self.show_arms() {
                return false;
            }
            self.swap_item(item_slot, player_held, creative)
        }
    }

    /// `ArmorStand.swapItem`.
    fn swap_item(&mut self, slot: usize, player_held: &mut Stack, creative: bool) -> bool {
        let bit = AS_SLOT_FILTER_ID[slot];
        let stand_empty = self.slots[slot].is_empty();
        // DISABLE_TAKING_OFFSET = 8, DISABLE_PUTTING_OFFSET = 16
        if !stand_empty && (self.disabled_slots & (1i32 << (bit + 8))) != 0 {
            return false;
        }
        if stand_empty && (self.disabled_slots & (1i32 << (bit + 16))) != 0 {
            return false;
        }
        if creative && stand_empty && !player_held.is_empty() {
            self.set_slot(slot, player_held.with_count(1));
            return true;
        }
        if player_held.is_empty() || player_held.count <= 1 {
            let old_stand = std::mem::replace(&mut self.slots[slot], std::mem::replace(player_held, Stack::EMPTY));
            self.dirty_equip_mask |= 1u8 << slot;
            *player_held = old_stand;
            return true;
        }
        if !stand_empty {
            return false;
        }
        self.set_slot(slot, player_held.with_count(1));
        player_held.count -= 1;
        true
    }

    /// `ArmorStand.hurtServer` for player melee attacks (`CAN_BREAK_ARMOR_STAND`).
    pub fn hurt_by_player(
        &mut self,
        tick: u64,
        creative: bool,
        may_build: bool,
        invulnerable: bool,
        entity_drops: bool,
        custom_name: Option<&Tag>,
    ) -> ArmorStandHurtOut {
        if self.is_marker() || (!creative && invulnerable) || !may_build {
            return ArmorStandHurtOut::Ignored;
        }
        if creative {
            self.slots = [Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY];
            return ArmorStandHurtOut::Broken {
                stand_drop: None,
                equip_drops: Vec::new(),
                show_particles: true,
            };
        }
        if tick.saturating_sub(self.last_hit) > 5 {
            self.last_hit = tick;
            return ArmorStandHurtOut::Wobble;
        }
        let stand_drop = if entity_drops {
            let mut s = Stack::new(armor_stand_item_id(), 1);
            if let Some(cn) = custom_name {
                s.set_component_nbt(components::ids().custom_name, cn.clone());
            }
            Some(s)
        } else {
            None
        };
        let equip_drops = self.drain_equipment_drops(entity_drops);
        ArmorStandHurtOut::Broken { stand_drop, equip_drops, show_particles: true }
    }

    /// `ArmorStand.getPistonPushReaction`: `isMarker() ? IGNORE : NORMAL`.
    #[inline]
    pub fn piston_push_reaction(&self) -> ArmorStandPistonReaction {
        if self.is_marker() {
            ArmorStandPistonReaction::Ignore
        } else {
            ArmorStandPistonReaction::Normal
        }
    }

    /// Returns `true` if a piston can push this armor stand (`!isMarker()`).
    #[inline]
    pub fn can_be_pushed_by_piston(&self) -> bool {
        !self.is_marker()
    }

    /// `ArmorStand.isIgnoringBlockTriggers`: `this.isMarker()`.
    #[inline]
    pub fn is_ignoring_block_triggers(&self) -> bool {
        self.is_marker()
    }

    /// `ArmorStand.ignoreExplosion`: `!explosion.shouldAffectBlocklikeEntities() || this.isInvisible()`.
    #[inline]
    pub fn ignores_explosion(&self, affects_blocklike_entities: bool) -> bool {
        !affects_blocklike_entities || self.is_invisible()
    }

    /// `ArmorStand.hurtServer` for explosions (`IS_EXPLOSION` -> `brokenByAnything`).
    pub fn hurt_by_explosion(&mut self, invulnerable: bool, entity_drops: bool) -> Option<Vec<Stack>> {
        self.hurt_by_explosion_with_kind(invulnerable, entity_drops, true)
    }

    /// `ArmorStand.hurtServer` + `ignoreExplosion` for typed explosions (e.g. wind charges pass `affects_blocklike_entities = false`).
    pub fn hurt_by_explosion_with_kind(
        &mut self,
        invulnerable: bool,
        entity_drops: bool,
        affects_blocklike_entities: bool,
    ) -> Option<Vec<Stack>> {
        if self.is_marker() || self.ignores_explosion(affects_blocklike_entities) || invulnerable {
            return None;
        }
        Some(self.drain_equipment_drops(entity_drops))
    }

    /// Full Vanilla 26.3 `ArmorStand.hurtServer` covering `BYPASSES_INVULNERABILITY`, `MOB_GRIEFING`,
    /// `IS_EXPLOSION`, `IGNITES_ARMOR_STANDS`, `BURNS_ARMOR_STANDS`, `ALWAYS_KILLS_ARMOR_STANDS`,
    /// and `CAN_BREAK_ARMOR_STAND`.
    #[allow(clippy::too_many_arguments)]
    pub fn hurt_by_damage_source(
        &mut self,
        cause: &str,
        tick: u64,
        invulnerable: bool,
        mob_griefing: bool,
        attacker_is_mob: bool,
        creative: bool,
        may_build: bool,
        entity_drops: bool,
        fire_ticks: &mut i32,
        custom_name: Option<&Tag>,
    ) -> ArmorStandDamageOut {
        if !mob_griefing && attacker_is_mob {
            return ArmorStandDamageOut::Ignored;
        }
        // `DamageTypeTags.BYPASSES_INVULNERABILITY` kills unconditionally (even marker/invisible/invulnerable).
        if matches!(cause, "out_of_world" | "generic_kill") {
            self.slots = [Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY];
            return ArmorStandDamageOut::Broken { stand_drop: None, equip_drops: Vec::new(), show_particles: false };
        }
        if invulnerable || self.is_invisible() || self.is_marker() {
            return ArmorStandDamageOut::Ignored;
        }
        // `DamageTypeTags.IS_EXPLOSION` (`explosion`, `player_explosion`, `fireworks`, `bad_respawn_point`)
        if matches!(cause, "explosion" | "player_explosion" | "fireworks" | "bad_respawn_point") {
            let equip_drops = self.drain_equipment_drops(entity_drops);
            return ArmorStandDamageOut::Broken { stand_drop: None, equip_drops, show_particles: false };
        }
        // `DamageTypeTags.IGNITES_ARMOR_STANDS` (`in_fire`, `campfire`)
        if matches!(cause, "in_fire" | "campfire") {
            if *fire_ticks > 0 {
                return self.cause_damage(0.15, entity_drops);
            }
            *fire_ticks = 100;
            return ArmorStandDamageOut::Damaged { ignite_ticks: 100 };
        }
        // `DamageTypeTags.BURNS_ARMOR_STANDS` (`on_fire`)
        if cause == "on_fire" && self.health > 0.5 {
            return self.cause_damage(4.0, entity_drops);
        }
        // `DamageTypeTags.CAN_BREAK_ARMOR_STAND` & `ALWAYS_KILLS_ARMOR_STANDS`
        let allow_incremental = matches!(cause, "player_attack" | "mace_smash" | "spear" | "player_explosion");
        let should_kill = matches!(cause, "arrow" | "trident" | "fireball" | "wither_skull" | "wind_charge");
        if !allow_incremental && !should_kill {
            return ArmorStandDamageOut::Ignored;
        }
        if !may_build {
            return ArmorStandDamageOut::Ignored;
        }
        if creative {
            self.slots = [Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY, Stack::EMPTY];
            return ArmorStandDamageOut::Broken { stand_drop: None, equip_drops: Vec::new(), show_particles: true };
        }
        if tick.saturating_sub(self.last_hit) > 5 && !should_kill {
            self.last_hit = tick;
            return ArmorStandDamageOut::Wobble;
        }
        let stand_drop = if entity_drops {
            let mut s = Stack::new(armor_stand_item_id(), 1);
            if let Some(cn) = custom_name {
                s.set_component_nbt(components::ids().custom_name, cn.clone());
            }
            Some(s)
        } else {
            None
        };
        let equip_drops = self.drain_equipment_drops(entity_drops);
        ArmorStandDamageOut::Broken { stand_drop, equip_drops, show_particles: true }
    }

    fn cause_damage(&mut self, dmg: f32, entity_drops: bool) -> ArmorStandDamageOut {
        self.health -= dmg;
        if self.health <= 0.5 {
            let equip_drops = self.drain_equipment_drops(entity_drops);
            ArmorStandDamageOut::Broken { stand_drop: None, equip_drops, show_particles: false }
        } else {
            ArmorStandDamageOut::Damaged { ignite_ticks: 0 }
        }
    }

    fn drain_equipment_drops(&mut self, entity_drops: bool) -> Vec<Stack> {
        let mut out = Vec::new();
        for slot in &mut self.slots {
            let st = std::mem::replace(slot, Stack::EMPTY);
            if entity_drops && !st.is_empty() && !has_vanishing_curse(&st) {
                out.push(st);
            }
        }
        out
    }

    /// Encodes `ArmorStand` synched metadata (`DATA_CLIENT_FLAGS=15`, `DATA_*_POSE=16..=21`) when non-default.
    pub fn encode_spawn_meta(&self, eid: i32) -> Option<BytesMut> {
        let def = ArmorStandPose::default();
        if self.flags == 0 && self.pose == def {
            return None;
        }
        let mut m = out::Meta::new(eid);
        if self.flags != 0 {
            m = m.byte(15, self.flags);
        }
        if self.pose.head != def.head {
            m = m.rotations(16, self.pose.head);
        }
        if self.pose.body != def.body {
            m = m.rotations(17, self.pose.body);
        }
        if self.pose.left_arm != def.left_arm {
            m = m.rotations(18, self.pose.left_arm);
        }
        if self.pose.right_arm != def.right_arm {
            m = m.rotations(19, self.pose.right_arm);
        }
        if self.pose.left_leg != def.left_leg {
            m = m.rotations(20, self.pose.left_leg);
        }
        if self.pose.right_leg != def.right_leg {
            m = m.rotations(21, self.pose.right_leg);
        }
        Some(m.finish())
    }

    /// Encodes `ClientboundSetEquipmentPacket` for all non-empty slots (for spawn packet).
    pub fn encode_spawn_equipment_raw(&self, eid: i32) -> Option<BytesMut> {
        let mut mask = 0u8;
        for (i, st) in self.slots.iter().enumerate() {
            if !st.is_empty() {
                mask |= 1u8 << i;
            }
        }
        if mask == 0 {
            return None;
        }
        Some(self.encode_equipment_mask(eid, mask))
    }

    /// Encodes `ClientboundSetEquipmentPacket` for dirty slots and clears `dirty_equip_mask`.
    pub fn take_dirty_equipment_frame(&mut self, eid: i32) -> Option<Bytes> {
        let mask = self.dirty_equip_mask & 0x3F;
        if mask == 0 {
            return None;
        }
        self.dirty_equip_mask = 0;
        Some(out::frame(self.encode_equipment_mask(eid, mask)))
    }

    fn encode_equipment_mask(&self, eid: i32, mask: u8) -> BytesMut {
        rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_EQUIPMENT, |b| {
            b.w_varint(eid);
            let mut rem = mask & 0x3F;
            while rem != 0 {
                let slot = rem.trailing_zeros() as u8;
                rem &= rem - 1;
                let more = if rem != 0 { 0x80 } else { 0 };
                b.w_u8(slot | more);
                out::write_stack(b, &self.slots[slot as usize]);
            }
        })
    }

    /// `ArmorStand.addAdditionalSaveData` + `LivingEntity` `equipment`.
    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        out.push(("Invisible".into(), Tag::bool(self.invisible)));
        out.push(("Small".into(), Tag::bool(self.is_small())));
        out.push(("ShowArms".into(), Tag::bool(self.show_arms())));
        out.push(("DisabledSlots".into(), Tag::Int(self.disabled_slots)));
        out.push(("NoBasePlate".into(), Tag::bool(self.no_base_plate())));
        if self.is_marker() {
            out.push(("Marker".into(), Tag::bool(true)));
        }
        let pose_rot = |r: [f32; 3]| Tag::List(vec![Tag::Float(r[0]), Tag::Float(r[1]), Tag::Float(r[2])]);
        let mut pose_entries = Vec::new();
        if self.pose.head != DEFAULT_HEAD_POSE {
            pose_entries.push(("Head".into(), pose_rot(self.pose.head)));
        }
        if self.pose.body != DEFAULT_BODY_POSE {
            pose_entries.push(("Body".into(), pose_rot(self.pose.body)));
        }
        if self.pose.left_arm != DEFAULT_LEFT_ARM_POSE {
            pose_entries.push(("LeftArm".into(), pose_rot(self.pose.left_arm)));
        }
        if self.pose.right_arm != DEFAULT_RIGHT_ARM_POSE {
            pose_entries.push(("RightArm".into(), pose_rot(self.pose.right_arm)));
        }
        if self.pose.left_leg != DEFAULT_LEFT_LEG_POSE {
            pose_entries.push(("LeftLeg".into(), pose_rot(self.pose.left_leg)));
        }
        if self.pose.right_leg != DEFAULT_RIGHT_LEG_POSE {
            pose_entries.push(("RightLeg".into(), pose_rot(self.pose.right_leg)));
        }
        out.push(("Pose".into(), Tag::Compound(pose_entries)));
        let mut eq_entries = Vec::new();
        for (i, st) in self.slots.iter().enumerate() {
            if !st.is_empty() {
                eq_entries.push((AS_SLOT_NAMES[i].to_string(), st.to_nbt()));
            }
        }
        if !eq_entries.is_empty() {
            out.push(("equipment".into(), Tag::Compound(eq_entries)));
        }
    }

    /// `ArmorStand.readAdditionalSaveData` + `LivingEntity` `equipment`.
    pub fn load_nbt(&mut self, t: &Tag) {
        self.invisible = t.get_bool_or("Invisible", false);
        self.set_flag(AS_FLAG_SMALL, t.get_bool_or("Small", false));
        self.set_flag(AS_FLAG_SHOW_ARMS, t.get_bool_or("ShowArms", false));
        self.disabled_slots = t.get("DisabledSlots").and_then(Tag::as_int).unwrap_or(0);
        self.set_flag(AS_FLAG_NO_BASEPLATE, t.get_bool_or("NoBasePlate", false));
        self.set_flag(AS_FLAG_MARKER, t.get_bool_or("Marker", false));
        if let Some(p) = t.get("Pose") {
            let read_rot = |key: &str, def: [f32; 3]| -> [f32; 3] {
                if let Some(Tag::List(l)) = p.get(key) {
                    if l.len() >= 3 {
                        return [
                            l[0].as_float().unwrap_or(def[0]),
                            l[1].as_float().unwrap_or(def[1]),
                            l[2].as_float().unwrap_or(def[2]),
                        ];
                    }
                }
                def
            };
            self.pose = ArmorStandPose {
                head: read_rot("Head", DEFAULT_HEAD_POSE),
                body: read_rot("Body", DEFAULT_BODY_POSE),
                left_arm: read_rot("LeftArm", DEFAULT_LEFT_ARM_POSE),
                right_arm: read_rot("RightArm", DEFAULT_RIGHT_ARM_POSE),
                left_leg: read_rot("LeftLeg", DEFAULT_LEFT_LEG_POSE),
                right_leg: read_rot("RightLeg", DEFAULT_RIGHT_LEG_POSE),
            };
        }
        if let Some(eq) = t.get("equipment") {
            for (i, name) in AS_SLOT_NAMES.iter().enumerate() {
                if let Some(st) = eq.get(name).and_then(Stack::from_nbt) {
                    self.slots[i] = st;
                } else {
                    self.slots[i] = Stack::EMPTY;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::Reader;

    #[test]
    fn painting_geometry_max_area_selection_survival_and_nbt() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("stone");

        // 1. Exact `Painting.calculateBoundingBoxStatic` for 1x1 and 2x2 facing SOUTH (3)
        let (min1, max1) = PaintingState::bounding_box_for([4, 65, 2], 3, 1, 1);
        assert_eq!(min1, [4.0, 65.0, 2.0]);
        assert_eq!(max1, [5.0, 66.0, 2.0625]);

        let (min2, max2) = PaintingState::bounding_box_for([4, 65, 2], 3, 2, 2);
        // SOUTH CCW = EAST (+X), so 2x2 shifts +0.5 X and +0.5 Y from [4.5, 65.5, 2.03125] -> center [5.0, 66.0, 2.03125]
        assert_eq!(min2, [4.0, 65.0, 2.0]);
        assert_eq!(max2, [6.0, 67.0, 2.0625]);

        // 2. `Painting.create` picks max-area placeable variant: 2x2 wall -> 2x2 variant (not 1x1, never non-placeable)
        let border = (-100.0, 100.0, -100.0, 100.0);
        let wall_2x2 = |x: i32, y: i32, z: i32| {
            if z == 1 && (4..=5).contains(&x) && (65..=66).contains(&y) { stone } else { 0 }
        };
        let (p2, _, rot2) = PaintingState::create([4, 65, 2], 3, None, wall_2x2, border, &[], 1, DimensionId::Overworld, 12345)
            .expect("2x2 wall must create painting");
        let info2 = painting_variant_info(p2.variant());
        assert_eq!((info2.width, info2.height), (2, 2), "2x2 wall must select a 2x2 variant");
        assert!(info2.placeable, "selected variant must be in minecraft:placeable");
        assert_eq!(rot2, [0.0, 0.0]);

        // 1x1 wall -> 1x1 variant
        let wall_1x1 = |x: i32, y: i32, z: i32| if x == 4 && y == 65 && z == 1 { stone } else { 0 };
        let (p1, _, _) = PaintingState::create([4, 65, 2], 3, None, wall_1x1, border, &[], 2, DimensionId::Overworld, 777)
            .expect("1x1 wall must create painting");
        let info1 = painting_variant_info(p1.variant());
        assert_eq!((info1.width, info1.height), (1, 1));

        // 3. `HangingEntity.canCoexist(false)` blocks overlapping paintings even with different facing
        let (bmin, bmax) = p1.bounding_box();
        let existing = [HangingSnap { eid: 2, dim: DimensionId::Overworld, facing: 5, is_painting: true, min: bmin, max: bmax }];
        assert!(
            PaintingState::create([4, 65, 2], 3, None, wall_1x1, border, &existing, 3, DimensionId::Overworld, 777).is_none(),
            "overlapping painting must not survive"
        );

        // 4. NBT round-trip (`facing` 2D legacy byte, `block_pos`, `variant`)
        let mut entries = Vec::new();
        p2.save_nbt(&mut entries);
        let tag = Tag::Compound(entries);
        assert_eq!(tag.get("facing"), Some(&Tag::Byte(0)), "SOUTH = 2D facing 0");
        assert_eq!(tag.get("block_pos"), Some(&Tag::IntArray(vec![4, 65, 2])));
        let mut loaded = PaintingState::new();
        loaded.load_nbt(&tag, [4.5, 65.5, 2.03125]);
        assert_eq!(loaded.facing(), 3);
        assert_eq!(loaded.block_pos(), [4, 65, 2]);
        assert_eq!(loaded.variant(), p2.variant());
        assert!(!loaded.encode_spawn_meta(10).is_empty());

        // 5. 100-tick survival detachment when wall is removed
        let mut removed = false;
        for _ in 0..99 {
            assert!(loaded.tick_survival(|_, _, _| 0, 10, DimensionId::Overworld, border, &[], &mut removed).is_none());
        }
        assert_eq!(loaded.tick_survival(|_, _, _| 0, 10, DimensionId::Overworld, border, &[], &mut removed), Some(false));
        assert!(removed);
    }

    #[test]
    fn armor_stand_interact_disabled_slots_wobble_break_and_nbt() {
        rine_data::init();
        let items = &rine_data::get().items;
        let chest_id = items.by_name("diamond_chestplate").unwrap().id;
        let helm_id = items.by_name("iron_helmet").unwrap().id;
        let sword_id = items.by_name("diamond_sword").unwrap().id;
        let stand_id = items.by_name("armor_stand").unwrap().id;

        let mut stand = ArmorStandState::new();
        assert_eq!(stand.dimensions(), (0.5, 1.975));

        // 1. Equip chestplate, then mainhand fails without ShowArms, succeeds with ShowArms
        let mut held_chest = Stack::new(chest_id, 1);
        assert!(stand.interact(&mut held_chest, 1.0, false));
        assert!(held_chest.is_empty());
        assert_eq!(stand.slots[AS_SLOT_CHEST].item, chest_id);

        let mut held_sword = Stack::new(sword_id, 1);
        assert!(!stand.interact(&mut held_sword, 1.0, false), "mainhand requires ShowArms");
        stand.set_flag(AS_FLAG_SHOW_ARMS, true);
        assert!(stand.interact(&mut held_sword, 1.0, false));
        assert!(held_sword.is_empty());
        assert_eq!(stand.slots[AS_SLOT_MAINHAND].item, sword_id);

        // 2. Empty-hand click at chest Y (1.1) removes chestplate; DisabledSlots take-bit (+8) blocks taking
        stand.disabled_slots = 1 << (3 + 8); // CHEST id=3, DISABLE_TAKING_OFFSET=8
        let mut empty = Stack::EMPTY;
        assert!(!stand.interact(&mut empty, 1.1, false), "DisabledSlots take bit must block removing chestplate");
        stand.disabled_slots = 0;
        assert!(stand.interact(&mut empty, 1.1, false));
        assert_eq!(empty.item, chest_id);
        assert!(stand.slots[AS_SLOT_CHEST].is_empty());

        // 3. Creative equip copies 1 without consuming player's stack
        let mut creative_helm = Stack::new(helm_id, 1);
        assert!(stand.interact(&mut creative_helm, 1.7, true));
        assert_eq!(creative_helm.count, 1, "creative equip must not consume player item");
        assert_eq!(stand.slots[AS_SLOT_HEAD].item, helm_id);

        // 4. `hurt_by_player`: wobble on first hit, break on second hit within 5 ticks, skip vanishing_curse
        let mut cursed_chest = Stack::new(chest_id, 1);
        cursed_chest.set_component_nbt(
            components::ids().enchantments,
            Tag::compound().with("minecraft:vanishing_curse", Tag::Int(1)),
        );
        stand.set_slot(AS_SLOT_CHEST, cursed_chest);

        assert!(matches!(stand.hurt_by_player(100, false, false, false, true, None), ArmorStandHurtOut::Ignored));
        assert!(matches!(stand.hurt_by_player(100, false, true, false, true, None), ArmorStandHurtOut::Wobble));
        let broken = stand.hurt_by_player(104, false, true, false, true, None);
        match broken {
            ArmorStandHurtOut::Broken { stand_drop, equip_drops, show_particles } => {
                assert!(show_particles);
                assert_eq!(stand_drop.map(|s| s.item), Some(stand_id));
                assert!(equip_drops.iter().any(|s| s.item == helm_id));
                assert!(equip_drops.iter().any(|s| s.item == sword_id));
                assert!(!equip_drops.iter().any(|s| s.item == chest_id), "vanishing_curse item must not drop");
            }
            _ => panic!("second hit within 5 ticks must break armor stand"),
        }

        // 5. Explosion: invisible stand ignores explosion; visible stand drops equipment only (no stand item)
        let mut inv_stand = ArmorStandState::new();
        inv_stand.invisible = true;
        assert!(inv_stand.hurt_by_explosion(false, true).is_none());
        inv_stand.invisible = false;
        inv_stand.set_slot(AS_SLOT_HEAD, Stack::new(helm_id, 1));
        let exp_drops = inv_stand.hurt_by_explosion(false, true).expect("visible stand breaks in explosion");
        assert_eq!(exp_drops.len(), 1);
        assert_eq!(exp_drops[0].item, helm_id);

        // 6. NBT round-trip (`Small`, `ShowArms`, `NoBasePlate`, `Marker`, `Pose`, `equipment`)
        let mut nbt_stand = ArmorStandState::new();
        nbt_stand.set_flag(AS_FLAG_SMALL, true);
        nbt_stand.set_flag(AS_FLAG_SHOW_ARMS, true);
        nbt_stand.set_flag(AS_FLAG_NO_BASEPLATE, true);
        nbt_stand.set_flag(AS_FLAG_MARKER, true);
        nbt_stand.disabled_slots = 42;
        nbt_stand.pose.head = [15.0, -30.0, 5.0];
        nbt_stand.set_slot(AS_SLOT_HEAD, Stack::new(helm_id, 1));
        assert_eq!(nbt_stand.dimensions(), (0.0, 0.0));

        let mut entries = Vec::new();
        nbt_stand.save_nbt(&mut entries);
        let tag = Tag::Compound(entries);
        let mut loaded = ArmorStandState::new();
        loaded.load_nbt(&tag);
        assert!(loaded.is_small() && loaded.show_arms() && loaded.no_base_plate() && loaded.is_marker());
        assert_eq!(loaded.disabled_slots, 42);
        assert_eq!(loaded.pose.head, [15.0, -30.0, 5.0]);
        assert_eq!(loaded.slots[AS_SLOT_HEAD].item, helm_id);
        assert!(loaded.encode_spawn_meta(20).is_some());
        assert!(loaded.encode_spawn_equipment_raw(20).is_some());

        // 7. Piston push reaction, wind_charge vs TNT explosion, fire/burn, arrow instant-kill, mob_griefing, void
        let mut normal_stand = ArmorStandState::new();
        assert_eq!(normal_stand.piston_push_reaction(), ArmorStandPistonReaction::Normal);
        assert!(normal_stand.can_be_pushed_by_piston() && !normal_stand.is_ignoring_block_triggers());
        assert!(normal_stand.ignores_explosion(false), "wind_charge (blocklike=false) must be ignored");
        assert!(normal_stand.hurt_by_explosion_with_kind(false, true, false).is_none());

        let mut marker_stand = ArmorStandState::new();
        marker_stand.set_flag(AS_FLAG_MARKER, true);
        assert_eq!(marker_stand.piston_push_reaction(), ArmorStandPistonReaction::Ignore);
        assert!(!marker_stand.can_be_pushed_by_piston() && marker_stand.is_ignoring_block_triggers());

        // `BYPASSES_INVULNERABILITY` breaks even marker/invulnerable stands
        let mut ft = 0;
        assert!(matches!(
            marker_stand.hurt_by_damage_source("out_of_world", 10, true, true, false, false, false, true, &mut ft, None),
            ArmorStandDamageOut::Broken { stand_drop: None, .. }
        ));

        // `IGNITES_ARMOR_STANDS` + `BURNS_ARMOR_STANDS`
        let mut burn_stand = ArmorStandState::new();
        burn_stand.health = 4.2;
        assert!(matches!(
            burn_stand.hurt_by_damage_source("in_fire", 10, false, true, false, false, true, true, &mut ft, None),
            ArmorStandDamageOut::Damaged { ignite_ticks: 100 }
        ));
        assert_eq!(ft, 100);
        assert!(matches!(
            burn_stand.hurt_by_damage_source("on_fire", 11, false, true, false, false, true, true, &mut ft, None),
            ArmorStandDamageOut::Broken { stand_drop: None, .. }
        ));

        // `ALWAYS_KILLS_ARMOR_STANDS` (arrow breaks in 1 hit without wobble); `mob_griefing=false` blocks mob attacker
        let mut arrow_stand = ArmorStandState::new();
        assert!(matches!(
            arrow_stand.hurt_by_damage_source("arrow", 50, false, false, true, false, true, true, &mut ft, None),
            ArmorStandDamageOut::Ignored
        ));
        assert!(matches!(
            arrow_stand.hurt_by_damage_source("arrow", 50, false, true, false, false, true, true, &mut ft, None),
            ArmorStandDamageOut::Broken { stand_drop: Some(_), .. }
        ));
    }

    #[test]
    fn lpvec3_round_trip() {
        // `LpVec3` write/read round-trip (zero, interact hit offset, and continuation-bit vector)
        for v in [[0.0, 0.0, 0.0], [0.125, 1.35, -0.2], [5.5, -12.25, 0.75]] {
            let mut buf = BytesMut::new();
            out::write_lpvec3(&mut buf, v[0], v[1], v[2]);
            let mut r = Reader::new(&buf);
            let dec = out::read_lpvec3(&mut r).expect("decode lpvec3");
            assert_eq!(r.remaining(), 0);
            for i in 0..3 {
                assert!((dec[i] - v[i]).abs() < 0.01, "lpvec3 mismatch: got {dec:?}, want {v:?}");
            }
        }
    }
}
