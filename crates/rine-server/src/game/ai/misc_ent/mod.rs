//! Vanilla 26.3 decoration & utility entities covering all remaining 16 non-mob entity types:
//! - `area_effect_cloud` (`AreaEffectCloud`)
//! - `end_crystal` (`EndCrystal`)
//! - `lightning_bolt` (`LightningBolt` + vanilla Creeper/Pig/Villager lightning transformations)
//! - `armor_stand` (`ArmorStand`), `mannequin`
//! - `item_frame`, `glow_item_frame` (`ItemFrame`, `GlowItemFrame`, `HangingEntity`, `BlockAttachedEntity`)
//! - `painting`, `leash_knot`, `cushion`
//! - `block_display`, `item_display`, `text_display`, `interaction`, `marker`, `ominous_item_spawner`

use super::path_type::ChunkBlockCache;
use crate::out;
use crate::stack::Stack;
use bytes::{Bytes, BytesMut};
use rine_protocol::nbt::Tag;
use rine_world::DimensionId;
use std::sync::OnceLock;

pub mod decoration;
pub mod display;
#[allow(unused_imports)]
pub use decoration::{
    aabb_intersects, dir_2d, dir_step, has_block_collision, is_diode_block, painting_variant_id_by_name,
    painting_variant_info, painting_variant_name, ArmorStandDamageOut, ArmorStandHurtOut, ArmorStandPistonReaction,
    ArmorStandPose, ArmorStandState, HangingSnap, PaintingState, AS_FLAG_MARKER, AS_FLAG_NO_BASEPLATE,
    AS_FLAG_SHOW_ARMS, AS_FLAG_SMALL, AS_SLOT_CHEST, AS_SLOT_FEET, AS_SLOT_HEAD, AS_SLOT_LEGS, AS_SLOT_MAINHAND,
    AS_SLOT_OFFHAND,
};
#[allow(unused_imports)]
pub use display::{
    CushionState, DisplayCommon, DisplayVariant, FallingBlockConfig, InteractionState, MannequinState,
    OminousSpawnerState, OminousTickEvent,
};

#[inline]
fn frame_item_ids() -> (u32, u32) {
    static IDS: OnceLock<(u32, u32)> = OnceLock::new();
    *IDS.get_or_init(|| {
        let items = &rine_data::get().items;
        (
            items.by_name("item_frame").map_or(0, |i| i.id),
            items.by_name("glow_item_frame").map_or(0, |i| i.id),
        )
    })
}

/// Vanilla `ItemFrame` / `GlowItemFrame` simulation state.
#[derive(Clone, Debug)]
pub struct ItemFrameState {
    glow: bool,
    facing: u8,
    rotation: u8,
    block_pos: [i32; 3],
    item: Stack,
    drop_chance: f32,
    fixed: bool,
    invisible: bool,
    ticks_since_check: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameInteractOut {
    Pass,
    Added { sound: &'static str },
    Rotated { sound: &'static str },
}

#[derive(Clone, Debug)]
pub enum FrameHurtOut {
    Blocked,
    RemovedItem {
        drop: Option<Stack>,
        drop_pos: [f64; 3],
        sound: &'static str,
    },
    BrokeFrame {
        frame_drop: Option<Stack>,
        item_drop: Option<Stack>,
        drop_pos: [f64; 3],
        sound: &'static str,
    },
}

impl ItemFrameState {
    /// Vanilla `ItemFrame` / `HangingEntity` defaults (`facing = SOUTH`).
    pub fn new(glow: bool) -> Self {
        Self {
            glow,
            facing: 3,
            rotation: 0,
            block_pos: [0, 0, 0],
            item: Stack::EMPTY,
            drop_chance: 1.0,
            fixed: false,
            invisible: false,
            ticks_since_check: 0,
        }
    }

    /// Creates a placed `ItemFrame` at `block_pos` facing `dir`, returning `(state, center, [yaw, pitch])`.
    pub fn place(glow: bool, block_pos: [i32; 3], dir: u8) -> (Self, [f64; 3], [f32; 2]) {
        let mut s = Self::new(glow);
        s.block_pos = block_pos;
        let (pos, rot) = s.set_direction(dir);
        (s, pos, rot)
    }

    #[inline]
    pub fn facing(&self) -> u8 {
        self.facing
    }

    #[inline]
    pub fn block_pos(&self) -> [i32; 3] {
        self.block_pos
    }

    #[inline]
    pub fn is_invisible(&self) -> bool {
        self.invisible
    }

    #[inline]
    pub fn is_fixed(&self) -> bool {
        self.fixed
    }

    #[inline]
    pub fn has_item(&self) -> bool {
        !self.item.is_empty()
    }

    /// `ItemFrame.getItem`: returns the framed stack (or `Stack::EMPTY`).
    #[inline]
    pub fn item(&self) -> &Stack {
        &self.item
    }

    /// `ItemFrame.setItem`: stores a 1-count copy when non-empty, or clears the frame.
    #[inline]
    pub fn set_item(&mut self, mut item: Stack) {
        if !item.is_empty() {
            item.count = 1;
        }
        self.item = item;
    }

    /// `ItemFrame.getAnalogOutput`: `0` when empty, else `(rotation % 8) + 1`.
    #[inline]
    pub fn analog_output(&self) -> u8 {
        if self.item.is_empty() {
            0
        } else {
            (self.rotation % 8) + 1
        }
    }

    #[inline]
    pub fn has_framed_map(&self) -> bool {
        self.item.has_component(crate::components::ids().map_id)
    }

    /// `ItemFrame.createBoundingBoxStatic`: 0.0625 deep against the wall, 0.75 (or 1.0 for maps) wide.
    #[inline]
    pub fn bounding_box_for(&self, has_map: bool) -> ([f64; 3], [f64; 3]) {
        let (sx, sy, sz) = dir_step(self.facing);
        let cx = self.block_pos[0] as f64 + 0.5 - (sx as f64) * 0.46875;
        let cy = self.block_pos[1] as f64 + 0.5 - (sy as f64) * 0.46875;
        let cz = self.block_pos[2] as f64 + 0.5 - (sz as f64) * 0.46875;
        let w = if has_map { 1.0 } else { 0.75 };
        let hx = if self.facing >= 4 { 0.03125 } else { w * 0.5 };
        let hy = if self.facing <= 1 { 0.03125 } else { w * 0.5 };
        let hz = if self.facing == 2 || self.facing == 3 { 0.03125 } else { w * 0.5 };
        ([cx - hx, cy - hy, cz - hz], [cx + hx, cy + hy, cz + hz])
    }

    #[inline]
    pub fn bounding_box(&self) -> ([f64; 3], [f64; 3]) {
        self.bounding_box_for(self.has_framed_map())
    }

    #[inline]
    pub fn pop_box(&self) -> ([f64; 3], [f64; 3]) {
        self.bounding_box_for(false)
    }

    #[inline]
    pub fn center(&self) -> [f64; 3] {
        let (sx, sy, sz) = dir_step(self.facing);
        [
            self.block_pos[0] as f64 + 0.5 - (sx as f64) * 0.46875,
            self.block_pos[1] as f64 + 0.5 - (sy as f64) * 0.46875,
            self.block_pos[2] as f64 + 0.5 - (sz as f64) * 0.46875,
        ]
    }

    /// `ItemFrame.setDirection` + `recalculateBoundingBox`: updates facing and returns `(center, [yaw, pitch])`.
    pub fn set_direction(&mut self, dir: u8) -> ([f64; 3], [f32; 2]) {
        self.facing = if dir < 6 { dir } else { 0 };
        let rot = if self.facing >= 2 {
            [(dir_2d(self.facing) * 90) as f32, 0.0]
        } else {
            let step = if self.facing == 1 { 1.0 } else { -1.0 };
            [0.0, -90.0 * step]
        };
        (self.center(), rot)
    }

    /// `ItemFrame.survives()` + `HangingEntity.canCoexist(true)` + `hasLevelCollision`.
    pub fn survives_with(
        &self,
        mut get_block: impl FnMut(i32, i32, i32) -> u16,
        border: (f64, f64, f64, f64),
        hanging: &[HangingSnap],
        self_eid: i32,
        dim: DimensionId,
    ) -> bool {
        if self.fixed {
            return true;
        }
        let (pmin, pmax) = self.pop_box();
        if pmin[0] < border.0 || pmax[0] > border.1 || pmin[2] < border.2 || pmax[2] > border.3 {
            return false;
        }
        if has_block_collision(&mut get_block, pmin, pmax) {
            return false;
        }
        let (sx, sy, sz) = dir_step(self.facing);
        let st = get_block(self.block_pos[0] - sx, self.block_pos[1] - sy, self.block_pos[2] - sz);
        let b = &rine_data::get().blocks;
        let si = b.state(st);
        let supported = (si.flags & rine_data::blocks::flag::SOLID) != 0
            || (self.facing >= 2 && is_diode_block(si.block));
        if !supported {
            return false;
        }
        self.coexists_with(hanging, self_eid, dim, pmin, pmax)
    }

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
                && h.facing == self.facing
                && aabb_intersects(pmin, pmax, h.min, h.max)
            {
                return false;
            }
        }
        true
    }

    /// `ItemFrame.interact`: places a 1-count copy when empty, or rotates `(rotation + 1) % 8`.
    pub fn interact(&mut self, held: &Stack) -> FrameInteractOut {
        if self.fixed {
            return FrameInteractOut::Pass;
        }
        if self.item.is_empty() {
            if held.is_empty() {
                return FrameInteractOut::Pass;
            }
            self.item = held.with_count(1);
            FrameInteractOut::Added { sound: self.add_item_sound() }
        } else {
            self.rotation = (self.rotation + 1) % 8;
            FrameInteractOut::Rotated { sound: self.rotate_item_sound() }
        }
    }

    /// `ItemFrame.hurtServer` + `BlockAttachedEntity.hurtServer` + `ItemFrame.dropItem`.
    pub fn hurt(
        &mut self,
        is_explosion: bool,
        creative: bool,
        entity_drops: bool,
        rng_roll: f32,
        custom_name: Option<&Tag>,
    ) -> FrameHurtOut {
        if self.fixed {
            if !creative {
                return FrameHurtOut::Blocked;
            }
            self.item = Stack::EMPTY;
            return FrameHurtOut::BrokeFrame {
                frame_drop: None,
                item_drop: None,
                drop_pos: self.drop_pos(),
                sound: self.break_sound(),
            };
        }
        let drop_pos = self.drop_pos();
        if !is_explosion && !self.item.is_empty() {
            let prev = std::mem::replace(&mut self.item, Stack::EMPTY);
            let drop = if entity_drops && !creative && rng_roll < self.drop_chance {
                Some(prev)
            } else {
                None
            };
            return FrameHurtOut::RemovedItem {
                drop,
                drop_pos,
                sound: self.remove_item_sound(),
            };
        }
        let prev = std::mem::replace(&mut self.item, Stack::EMPTY);
        let (frame_drop, item_drop) = if !entity_drops || creative {
            (None, None)
        } else {
            let f_drop = Some(self.frame_item_stack(custom_name));
            let i_drop = if !prev.is_empty() && rng_roll < self.drop_chance { Some(prev) } else { None };
            (f_drop, i_drop)
        };
        FrameHurtOut::BrokeFrame {
            frame_drop,
            item_drop,
            drop_pos,
            sound: self.break_sound(),
        }
    }

    /// Drops produced when an unsupported `ItemFrame` detaches on its 100-tick check.
    pub fn detach_drops(
        &mut self,
        entity_drops: bool,
        rng_roll: f32,
        custom_name: Option<&Tag>,
    ) -> (Option<Stack>, Option<Stack>, [f64; 3], &'static str, [i32; 3]) {
        let prev = std::mem::replace(&mut self.item, Stack::EMPTY);
        let (f_drop, i_drop) = if entity_drops {
            let f = Some(self.frame_item_stack(custom_name));
            let i = if !prev.is_empty() && rng_roll < self.drop_chance { Some(prev) } else { None };
            (f, i)
        } else {
            (None, None)
        };
        (f_drop, i_drop, self.drop_pos(), self.break_sound(), self.block_pos)
    }

    /// `ItemFrame.getPickResult`.
    pub fn pick_item(&self, custom_name: Option<&Tag>) -> Stack {
        if self.item.is_empty() {
            self.frame_item_stack(custom_name)
        } else {
            self.item.clone()
        }
    }

    /// `ItemFrame.getFrameItemStackWithData`.
    pub fn frame_item_stack(&self, custom_name: Option<&Tag>) -> Stack {
        let (plain, glow) = frame_item_ids();
        let id = if self.glow { glow } else { plain };
        let mut s = Stack::new(id, 1);
        if let Some(cn) = custom_name {
            s.set_component_nbt(crate::components::ids().custom_name, cn.clone());
        }
        s
    }

    #[inline]
    fn drop_pos(&self) -> [f64; 3] {
        let c = self.center();
        let (sx, _, sz) = dir_step(self.facing);
        [c[0] + (sx as f64) * 0.15, c[1], c[2] + (sz as f64) * 0.15]
    }

    #[inline]
    pub fn place_sound(&self) -> &'static str {
        if self.glow { "minecraft:entity.glow_item_frame.place" } else { "minecraft:entity.item_frame.place" }
    }

    #[inline]
    pub fn break_sound(&self) -> &'static str {
        if self.glow { "minecraft:entity.glow_item_frame.break" } else { "minecraft:entity.item_frame.break" }
    }

    #[inline]
    fn add_item_sound(&self) -> &'static str {
        if self.glow { "minecraft:entity.glow_item_frame.add_item" } else { "minecraft:entity.item_frame.add_item" }
    }

    #[inline]
    fn remove_item_sound(&self) -> &'static str {
        if self.glow { "minecraft:entity.glow_item_frame.remove_item" } else { "minecraft:entity.item_frame.remove_item" }
    }

    #[inline]
    fn rotate_item_sound(&self) -> &'static str {
        if self.glow { "minecraft:entity.glow_item_frame.rotate_item" } else { "minecraft:entity.item_frame.rotate_item" }
    }

    /// Encodes synched entity metadata (`DATA_DIRECTION=8`, `DATA_ITEM=9`, `DATA_ROTATION=10`) when non-default.
    pub fn encode_spawn_meta(&self, eid: i32) -> Option<BytesMut> {
        if self.facing == 3 && self.item.is_empty() && self.rotation == 0 {
            return None;
        }
        let mut m = out::Meta::new(eid);
        if self.facing != 3 {
            m = m.typed_varint(8, 12, i32::from(self.facing));
        }
        if !self.item.is_empty() {
            m = m.item(9, &self.item);
        }
        if self.rotation != 0 {
            m = m.varint(10, i32::from(self.rotation % 8));
        }
        Some(m.finish())
    }

    #[inline]
    pub fn item_meta_frame(&self, eid: i32) -> Bytes {
        out::frame(out::Meta::new(eid).item(9, &self.item).finish())
    }

    #[inline]
    pub fn rotation_meta_frame(&self, eid: i32) -> Bytes {
        out::frame(out::Meta::new(eid).varint(10, i32::from(self.rotation % 8)).finish())
    }

    pub fn sync_meta_frame(&self, eid: i32) -> Bytes {
        out::frame(
            out::Meta::new(eid)
                .typed_varint(8, 12, i32::from(self.facing))
                .item(9, &self.item)
                .varint(10, i32::from(self.rotation % 8))
                .finish(),
        )
    }

    /// `BlockAttachedEntity.addAdditionalSaveData` + `ItemFrame.addAdditionalSaveData`.
    pub fn save_nbt(&self, out: &mut Vec<(String, Tag)>) {
        out.push(("block_pos".into(), Tag::IntArray(self.block_pos.to_vec())));
        if !self.item.is_empty() {
            out.push(("Item".into(), self.item.to_nbt()));
        }
        out.push(("ItemRotation".into(), Tag::Byte((self.rotation % 8) as i8)));
        out.push(("ItemDropChance".into(), Tag::Float(self.drop_chance)));
        out.push(("Facing".into(), Tag::Byte(self.facing as i8)));
        out.push(("Invisible".into(), Tag::bool(self.invisible)));
        out.push(("Fixed".into(), Tag::bool(self.fixed)));
    }

    /// `BlockAttachedEntity.readAdditionalSaveData` + `ItemFrame.readAdditionalSaveData`.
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
        self.item = t
            .get("Item")
            .and_then(Stack::from_nbt)
            .map(|s| if s.is_empty() { Stack::EMPTY } else { s.with_count(1) })
            .unwrap_or(Stack::EMPTY);
        self.rotation = t.get("ItemRotation").and_then(Tag::as_int).unwrap_or(0).rem_euclid(8) as u8;
        self.drop_chance = t.get("ItemDropChance").and_then(Tag::as_float).unwrap_or(1.0);
        let dir = t.get("Facing").and_then(Tag::as_int).map(|d| d.rem_euclid(6) as u8).unwrap_or(0);
        self.invisible = t.get_bool_or("Invisible", false);
        self.fixed = t.get_bool_or("Fixed", false);
        self.set_direction(dir)
    }

    /// Periodic 100-tick survival check (`BlockAttachedEntity.tick`).
    pub fn tick_survival(
        &mut self,
        mut get_block: impl FnMut(i32, i32, i32) -> u16,
        eid: i32,
        dim: DimensionId,
        border: (f64, f64, f64, f64),
        hanging: &[HangingSnap],
        removed: &mut bool,
    ) -> UtilityTickOut {
        self.ticks_since_check = self.ticks_since_check.wrapping_add(1);
        if self.ticks_since_check < 100 {
            return UtilityTickOut::None;
        }
        self.ticks_since_check = 0;
        if self.fixed {
            return UtilityTickOut::None;
        }
        if !self.survives_with(&mut get_block, border, &[], eid, dim) {
            *removed = true;
            return UtilityTickOut::FrameDetached { eid, check_coexist_only: false };
        }
        let (pmin, pmax) = self.pop_box();
        if !self.coexists_with(hanging, eid, dim, pmin, pmax) {
            return UtilityTickOut::FrameDetached { eid, check_coexist_only: true };
        }
        UtilityTickOut::None
    }
}

/// O(1) spatial index for live `ItemFrame` / `GlowItemFrame` entities (`ComparatorBlock.getItemFrame`).
#[derive(Default)]
pub struct ItemFrameGrid {
    grid: ahash::AHashMap<(DimensionId, [i32; 3]), Vec<i32>>,
    cells: ahash::AHashMap<i32, (DimensionId, [i32; 3], [i32; 3])>,
    count: usize,
    painting_count: usize,
    snaps_scratch: Vec<HangingSnap>,
}

impl ItemFrameGrid {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    #[inline]
    pub fn has_paintings(&self) -> bool {
        self.painting_count > 0
    }

    #[inline]
    pub fn register_painting(&mut self) {
        self.painting_count += 1;
    }

    #[inline]
    pub fn unregister_painting(&mut self) {
        self.painting_count = self.painting_count.saturating_sub(1);
    }

    pub fn register(&mut self, eid: i32, dim: DimensionId, min: [f64; 3], max: [f64; 3]) {
        self.unregister(eid);
        let c0 = [(min[0] + 1.0e-7).floor() as i32, (min[1] + 1.0e-7).floor() as i32, (min[2] + 1.0e-7).floor() as i32];
        let c1 = [(max[0] - 1.0e-7).floor() as i32, (max[1] - 1.0e-7).floor() as i32, (max[2] - 1.0e-7).floor() as i32];
        if c0[0] > c1[0] || c0[1] > c1[1] || c0[2] > c1[2] {
            return;
        }
        for x in c0[0]..=c1[0] {
            for y in c0[1]..=c1[1] {
                for z in c0[2]..=c1[2] {
                    self.grid.entry((dim, [x, y, z])).or_default().push(eid);
                }
            }
        }
        self.cells.insert(eid, (dim, c0, c1));
        self.count += 1;
    }

    pub fn unregister(&mut self, eid: i32) {
        let Some((dim, c0, c1)) = self.cells.remove(&eid) else { return };
        self.count = self.count.saturating_sub(1);
        for x in c0[0]..=c1[0] {
            for y in c0[1]..=c1[1] {
                for z in c0[2]..=c1[2] {
                    let key = (dim, [x, y, z]);
                    if let Some(v) = self.grid.get_mut(&key) {
                        v.retain(|&id| id != eid);
                        if v.is_empty() {
                            self.grid.remove(&key);
                        }
                    }
                }
            }
        }
    }

    #[inline]
    pub fn analog_at<'a>(
        &self,
        dim: DimensionId,
        pos: rine_protocol::BlockPos,
        facing: u8,
        get_frame: impl Fn(i32) -> Option<(DimensionId, &'a ItemFrameState)>,
    ) -> Option<u8> {
        if self.count == 0 {
            return None;
        }
        let list = self.grid.get(&(dim, [pos.x, pos.y, pos.z]))?;
        let bmin = [pos.x as f64, pos.y as f64, pos.z as f64];
        let bmax = [bmin[0] + 1.0, bmin[1] + 1.0, bmin[2] + 1.0];
        let mut matches = 0u32;
        let mut sig = 0u8;
        for &eid in list {
            let Some((edim, f)) = get_frame(eid) else { continue };
            if edim != dim || f.facing() != facing {
                continue;
            }
            let (min, max) = f.bounding_box();
            if aabb_intersects(min, max, bmin, bmax) {
                matches += 1;
                if matches > 1 {
                    return None;
                }
                sig = f.analog_output();
            }
        }
        (matches == 1).then_some(sig)
    }

    pub fn fill_snaps(&mut self, iter: impl Iterator<Item = HangingSnap>) -> &[HangingSnap] {
        self.snaps_scratch.clear();
        if self.count == 0 && self.painting_count == 0 {
            return &[];
        }
        self.snaps_scratch.extend(iter);
        &self.snaps_scratch
    }
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub enum UtilityKind {
    EndCrystal {
        show_bottom: bool,
        beam_target: Option<rine_protocol::BlockPos>,
    },
    LightningBolt {
        life: i8,
        flashes: u8,
        visual_only: bool,
        rng: u64,
    },
    ArmorStand(Box<ArmorStandState>),
    ItemFrame(Box<ItemFrameState>),
    Painting(Box<PaintingState>),
    LeashKnot([i32; 3]),
    Cushion(Box<CushionState>),
    HangingStatic, // legacy alias kept for compatibility
    OminousItemSpawner {
        spawn_after: i32,
        state: Box<OminousSpawnerState>,
    },
    Display(Box<DisplayVariant>),
    Interaction(Box<InteractionState>),
    Mannequin(Box<MannequinState>),
    DisplayOrMarker, // marker (untracked server-only)
}

pub fn classify_utility(name: &str) -> Option<UtilityKind> {
    match name {
        "end_crystal" => Some(UtilityKind::EndCrystal { show_bottom: true, beam_target: None }),
        "lightning_bolt" => Some(UtilityKind::LightningBolt { life: 2, flashes: u8::MAX, visual_only: false, rng: 0 }),
        "armor_stand" => Some(UtilityKind::ArmorStand(Box::new(ArmorStandState::new()))),
        "item_frame" => Some(UtilityKind::ItemFrame(Box::new(ItemFrameState::new(false)))),
        "glow_item_frame" => Some(UtilityKind::ItemFrame(Box::new(ItemFrameState::new(true)))),
        "painting" => Some(UtilityKind::Painting(Box::new(PaintingState::new()))),
        "leash_knot" => Some(UtilityKind::LeashKnot([0, 0, 0])),
        "cushion" => Some(UtilityKind::Cushion(Box::new(CushionState::default()))),
        "ominous_item_spawner" => Some(UtilityKind::OminousItemSpawner {
            spawn_after: 60,
            state: Box::new(OminousSpawnerState::default()),
        }),
        "block_display" => Some(UtilityKind::Display(Box::new(DisplayVariant::new_block()))),
        "item_display" => Some(UtilityKind::Display(Box::new(DisplayVariant::new_item()))),
        "text_display" => Some(UtilityKind::Display(Box::new(DisplayVariant::new_text()))),
        "interaction" => Some(UtilityKind::Interaction(Box::new(InteractionState::default()))),
        "mannequin" => Some(UtilityKind::Mannequin(Box::new(MannequinState::default()))),
        "marker" => Some(UtilityKind::DisplayOrMarker),
        _ => None,
    }
}

/// Encodes non-default `EndCrystal` synched data for spawn packets (`EndCrystal.defineSynchedData`).
/// Defaults: index 8 (`DATA_BEAM_TARGET`) = `None`, index 9 (`DATA_SHOW_BOTTOM`) = `true`.
#[inline]
pub fn encode_end_crystal_spawn_meta(
    eid: i32,
    show_bottom: bool,
    beam_target: Option<rine_protocol::BlockPos>,
) -> Option<bytes::BytesMut> {
    if beam_target.is_none() && show_bottom {
        return None;
    }
    let mut m = crate::out::Meta::new(eid);
    if beam_target.is_some() {
        m = m.optional_block_pos(8, beam_target);
    }
    if !show_bottom {
        m = m.boolean(9, false);
    }
    Some(m.finish())
}

/// Encodes `EndCrystal.DATA_BEAM_TARGET` (index 8) update packet once for all viewers.
#[inline]
pub fn encode_end_crystal_beam_meta(eid: i32, beam_target: Option<rine_protocol::BlockPos>) -> bytes::Bytes {
    crate::out::frame(crate::out::Meta::new(eid).optional_block_pos(8, beam_target).finish())
}

#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub enum UtilityTickOut {
    None,
    LightningStrike {
        eid: i32,
        dim: DimensionId,
        pos: [f64; 3],
        initial_strike: bool,
        flash_fire: bool,
        hit_entities: bool,
        visual_only: bool,
        seed: u64,
    },
    OminousSpawnItem { eid: i32, pos: [f64; 3], as_projectile: bool },
    OminousAboutToSpawn { pos: [f64; 3] },
    FrameDetached { eid: i32, check_coexist_only: bool },
    PaintingDetached { eid: i32, check_coexist_only: bool },
    BubbleSurface { dim: DimensionId, pos: [i32; 3] },
}

/// Steps one tick of a utility/decoration entity in parallel.
#[allow(clippy::too_many_arguments)]
pub fn step_utility(
    cache: &mut ChunkBlockCache<'_>,
    eid: i32,
    dim: DimensionId,
    age: i32,
    pos: &mut [f64; 3],
    vel: &mut [f64; 3],
    on_ground: &mut bool,
    no_gravity: bool,
    removed: &mut bool,
    border: (f64, f64, f64, f64),
    hanging: &[HangingSnap],
    kind: &mut UtilityKind,
) -> UtilityTickOut {
    match kind {
        UtilityKind::LightningBolt { life, flashes, visual_only, rng } => {
            if *flashes == u8::MAX {
                let mut s = (*rng) ^ (eid as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((age as u64).wrapping_add(1)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                s = super::mobs::next_u64(&mut s) | 1;
                *rng = s;
                *flashes = 1 + (super::mobs::next_int(&mut *rng, 3) as u8);
            }
            let initial_strike = *life == 2;
            *life -= 1;
            let mut flash_fire = false;
            if *life < 0 {
                if *flashes == 0 {
                    *removed = true;
                } else {
                    let threshold = -(super::mobs::next_int(&mut *rng, 10) as i8);
                    if *life < threshold {
                        *flashes -= 1;
                        *life = 1;
                        flash_fire = true;
                    }
                }
            }
            let hit_entities = *life >= 0 && !*visual_only;
            if initial_strike || flash_fire || hit_entities {
                UtilityTickOut::LightningStrike {
                    eid,
                    dim,
                    pos: *pos,
                    initial_strike,
                    flash_fire,
                    hit_entities,
                    visual_only: *visual_only,
                    seed: *rng,
                }
            } else {
                UtilityTickOut::None
            }
        }
        UtilityKind::ArmorStand(stand) => {
            if !stand.is_marker() && !no_gravity {
                let (w, h) = stand.dimensions();
                let fluid = super::fluid::sample_entity_fluids(cache, *pos, w, h, h * 0.85, true);
                let prev_pos = *pos;
                if fluid.in_water() {
                    fluid.apply_currents(vel, false);
                    let _ = crate::game::entity::move_box_cached(cache, pos, vel, 0.0, w, h, on_ground, 0.0);
                    vel[0] *= 0.8;
                    vel[1] = (vel[1] - 0.02) * 0.8;
                    vel[2] *= 0.8;
                } else {
                    vel[1] = (vel[1] - 0.08) * 0.98;
                    let _ = crate::game::entity::move_box_cached(cache, pos, vel, 0.0, w, h, on_ground, 0.0);
                    vel[0] *= 0.91;
                    vel[2] *= 0.91;
                }
                let bres = super::fluid::apply_bubble_column_effects(
                    cache,
                    prev_pos,
                    *pos,
                    w,
                    h,
                    super::fluid::BubbleMode::Standard,
                    vel,
                    None,
                );
                if let Some(bp) = bres.above_pos {
                    return UtilityTickOut::BubbleSurface { dim, pos: bp };
                }
            }
            UtilityTickOut::None
        }
        UtilityKind::ItemFrame(f) => {
            use super::path_type::BlockLookup as _;
            f.tick_survival(|x, y, z| cache.get_block(x, y, z), eid, dim, border, hanging, removed)
        }
        UtilityKind::Painting(p) => {
            use super::path_type::BlockLookup as _;
            if let Some(check_coexist_only) = p.tick_survival(|x, y, z| cache.get_block(x, y, z), eid, dim, border, hanging, removed) {
                UtilityTickOut::PaintingDetached { eid, check_coexist_only }
            } else {
                UtilityTickOut::None
            }
        }
        UtilityKind::OminousItemSpawner { spawn_after, state } => {
            if state.spawn_item_after_ticks <= 0 {
                state.spawn_item_after_ticks = i64::from(*spawn_after);
            }
            match state.tick(i64::from(age)) {
                OminousTickEvent::AboutToSpawnSound => UtilityTickOut::OminousAboutToSpawn { pos: *pos },
                OminousTickEvent::SpawnProjectile => {
                    *removed = true;
                    UtilityTickOut::OminousSpawnItem { eid, pos: *pos, as_projectile: true }
                }
                OminousTickEvent::SpawnItem => {
                    *removed = true;
                    UtilityTickOut::OminousSpawnItem { eid, pos: *pos, as_projectile: false }
                }
                OminousTickEvent::None if i64::from(age) >= state.spawn_item_after_ticks => {
                    *removed = true;
                    UtilityTickOut::None
                }
                OminousTickEvent::None => UtilityTickOut::None,
            }
        }
        UtilityKind::EndCrystal { .. }
        | UtilityKind::LeashKnot(_)
        | UtilityKind::Cushion(_)
        | UtilityKind::Display(_)
        | UtilityKind::Interaction(_)
        | UtilityKind::Mannequin(_)
        | UtilityKind::HangingStatic
        | UtilityKind::DisplayOrMarker => UtilityTickOut::None,
    }
}

/// Handles player left-click (attack) on `UtilityKind::Cushion` or `UtilityKind::Interaction`.
/// Returns `Some((optional_drop, optional_sound))` when handled.
pub fn attack_utility_entity(
    ent: &mut crate::game::entity::Ent,
    player_uuid: uuid::Uuid,
    game_time: i64,
    creative: bool,
) -> Option<(Option<Stack>, Option<&'static str>)> {
    match &mut ent.kind {
        crate::game::entity::Kind::Utility(UtilityKind::Cushion(c)) => {
            ent.removed = true;
            let drop = if creative { None } else { c.drop_item() };
            Some((drop, Some(CushionState::SOUND_BREAK)))
        }
        crate::game::entity::Kind::Utility(UtilityKind::Interaction(st)) => {
            st.on_attack(player_uuid, game_time);
            Some((None, None))
        }
        _ => None,
    }
}

/// Handles player right-click (interact) on `UtilityKind::Interaction` or `UtilityKind::Cushion`.
/// Returns `Some((should_swing_or_mount, optional_sound))` when handled.
pub fn interact_utility_entity(
    ent: &mut crate::game::entity::Ent,
    player_uuid: uuid::Uuid,
    game_time: i64,
) -> Option<(bool, Option<&'static str>)> {
    match &mut ent.kind {
        crate::game::entity::Kind::Utility(UtilityKind::Interaction(st)) => {
            st.on_interact(player_uuid, game_time);
            Some((st.response, None))
        }
        crate::game::entity::Kind::Utility(UtilityKind::Cushion(_)) => {
            Some((true, Some(CushionState::SOUND_SIT)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_frame_geometry_and_directions_match_vanilla() {
        // DOWN=0, UP=1, NORTH=2, SOUTH=3, WEST=4, EAST=5
        let (f_down, p_down, r_down) = ItemFrameState::place(false, [8, -50, 8], 0);
        assert_eq!(p_down, [8.5, -49.03125, 8.5]);
        assert_eq!(r_down, [0.0, 90.0]);
        assert_eq!(f_down.facing(), 0);

        let (_f_up, p_up, r_up) = ItemFrameState::place(false, [0, 64, 0], 1);
        assert_eq!(p_up, [0.5, 64.03125, 0.5]);
        assert_eq!(r_up, [0.0, -90.0]);

        let (_f_n, p_n, r_n) = ItemFrameState::place(false, [1, 64, 2], 2);
        assert_eq!(p_n, [1.5, 64.5, 2.96875]);
        assert_eq!(r_n, [180.0, 0.0]);

        let (_f_s, p_s, r_s) = ItemFrameState::place(false, [1, 64, 2], 3);
        assert_eq!(p_s, [1.5, 64.5, 2.03125]);
        assert_eq!(r_s, [0.0, 0.0]);

        let (_f_w, p_w, r_w) = ItemFrameState::place(false, [1, 64, 2], 4);
        assert_eq!(p_w, [1.96875, 64.5, 2.5]);
        assert_eq!(r_w, [90.0, 0.0]);

        let (_f_e, p_e, r_e) = ItemFrameState::place(false, [1, 64, 2], 5);
        assert_eq!(p_e, [1.03125, 64.5, 2.5]);
        assert_eq!(r_e, [270.0, 0.0]);
    }

    #[test]
    fn item_frame_interact_rotate_analog_hurt_and_nbt() {
        rine_data::init();
        let sword_id = rine_data::get().items.by_name("diamond_sword").unwrap().id;
        let mut sword = Stack::new(sword_id, 3);
        sword.set_component_nbt(crate::components::ids().custom_name, Tag::String("Excalibur".into()));

        let (mut f, _, _) = ItemFrameState::place(true, [4, 64, 4], 3);
        assert_eq!(f.analog_output(), 0);
        assert_eq!(f.interact(&Stack::EMPTY), FrameInteractOut::Pass);

        // Place 1-count copy, analog output starts at 1
        assert_eq!(f.interact(&sword), FrameInteractOut::Added { sound: "minecraft:entity.glow_item_frame.add_item" });
        assert_eq!(f.analog_output(), 1);
        assert_eq!(f.pick_item(None), sword.with_count(1));

        // Rotate 1..7 then wrap back to 0 (analog output 2..=8 -> 1)
        for expected in 2..=8u8 {
            assert_eq!(f.interact(&Stack::EMPTY), FrameInteractOut::Rotated { sound: "minecraft:entity.glow_item_frame.rotate_item" });
            assert_eq!(f.analog_output(), expected);
        }
        assert_eq!(f.interact(&Stack::EMPTY), FrameInteractOut::Rotated { sound: "minecraft:entity.glow_item_frame.rotate_item" });
        assert_eq!(f.analog_output(), 1);

        // NBT save/load roundtrip preserves item, rotation, facing, block_pos, invisible, fixed
        let mut tags = Vec::new();
        f.save_nbt(&mut tags);
        let compound = Tag::Compound(tags);
        let mut f2 = ItemFrameState::new(true);
        let (pos2, rot2) = f2.load_nbt(&compound, [4.5, 64.5, 4.03125]);
        assert_eq!(pos2, [4.5, 64.5, 4.03125]);
        assert_eq!(rot2, [0.0, 0.0]);
        assert_eq!(f2.analog_output(), 1);
        assert_eq!(f2.pick_item(None), sword.with_count(1));

        // First non-explosion punch removes item only (frame stays, analog=0)
        match f.hurt(false, false, true, 0.0, None) {
            FrameHurtOut::RemovedItem { drop, sound, .. } => {
                assert_eq!(sound, "minecraft:entity.glow_item_frame.remove_item");
                assert_eq!(drop, Some(sword.with_count(1)));
            }
            other => panic!("expected RemovedItem, got {other:?}"),
        }
        assert_eq!(f.analog_output(), 0);
        assert!(!f.has_item());

        // Second punch breaks empty frame and preserves custom name
        let cn = Tag::String("MyFrame".into());
        match f.hurt(false, false, true, 0.0, Some(&cn)) {
            FrameHurtOut::BrokeFrame { frame_drop, item_drop, sound, .. } => {
                assert_eq!(sound, "minecraft:entity.glow_item_frame.break");
                assert!(item_drop.is_none());
                let fd = frame_drop.expect("frame drop");
                assert_eq!(fd.item, rine_data::get().items.by_name("glow_item_frame").unwrap().id);
                assert_eq!(fd.component_nbt(crate::components::ids().custom_name), Some(&cn));
            }
            other => panic!("expected BrokeFrame, got {other:?}"),
        }
    }

    #[test]
    fn item_frame_survival_checks_solid_diode_collision_and_coexist() {
        rine_data::init();
        let stone = rine_data::get().blocks.default_state("stone");
        let rep = rine_data::get().blocks.default_state("repeater");
        let torch = rine_data::get().blocks.default_state("torch");
        let border = (-100.0, 100.0, -100.0, 100.0);

        // East-facing at (1, 64, 0) needs solid or diode at (0, 64, 0)
        let (f_east, _, _) = ItemFrameState::place(false, [1, 64, 0], 5);
        assert!(!f_east.survives_with(|_, _, _| 0, border, &[], 1, DimensionId::Overworld), "air behind must fail");
        assert!(
            f_east.survives_with(|x, y, z| if (x, y, z) == (0, 64, 0) { stone } else { 0 }, border, &[], 1, DimensionId::Overworld),
            "stone behind must survive"
        );
        assert!(
            f_east.survives_with(|x, y, z| if (x, y, z) == (0, 64, 0) { rep } else { 0 }, border, &[], 1, DimensionId::Overworld),
            "horizontal diode support must survive"
        );
        // Non-colliding torch in frame's own cell must not block survival
        assert!(
            f_east.survives_with(
                |x, y, z| match (x, y, z) {
                    (0, 64, 0) => stone,
                    (1, 64, 0) => torch,
                    _ => 0,
                },
                border,
                &[],
                1,
                DimensionId::Overworld
            ),
            "non-colliding block in frame cell must allow survival"
        );
        // Solid block occupying frame cell must fail collision check
        assert!(
            !f_east.survives_with(
                |x, y, z| match (x, y, z) {
                    (0, 64, 0) | (1, 64, 0) => stone,
                    _ => 0,
                },
                border,
                &[],
                1,
                DimensionId::Overworld
            ),
            "solid block at frame pos must fail"
        );
        // Vertical UP-facing frame on top of repeater must fail (DiodeBlock only supports horizontal)
        let (f_up, _, _) = ItemFrameState::place(false, [0, 65, 0], 1);
        assert!(!f_up.survives_with(|x, y, z| if (x, y, z) == (0, 64, 0) { rep } else { 0 }, border, &[], 1, DimensionId::Overworld));

        // Coexistence: different direction in same cell succeeds, same direction fails
        let (bmin, bmax) = f_east.bounding_box();
        let other_south = HangingSnap { eid: 2, dim: DimensionId::Overworld, facing: 3, is_painting: false, min: bmin, max: bmax };
        let other_east = HangingSnap { eid: 3, dim: DimensionId::Overworld, facing: 5, is_painting: false, min: bmin, max: bmax };
        assert!(f_east.survives_with(|x, y, z| if (x, y, z) == (0, 64, 0) { stone } else { 0 }, border, &[other_south], 1, DimensionId::Overworld));
        assert!(!f_east.survives_with(|x, y, z| if (x, y, z) == (0, 64, 0) { stone } else { 0 }, border, &[other_east], 1, DimensionId::Overworld));
    }
}
