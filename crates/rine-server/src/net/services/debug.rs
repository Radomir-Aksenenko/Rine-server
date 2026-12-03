//! Vanilla 26.3 Debug Subscriptions & Gizmos (`net.minecraft.util.debug.*`,
//! `net.minecraft.gizmos.*`) and wire encoders for:
//! - `play/C minecraft:debug/block_value` (id 26)
//! - `play/C minecraft:debug/chunk_value` (id 27)
//! - `play/C minecraft:debug/entity_value` (id 28)
//! - `play/C minecraft:debug/event` (id 29)
//!
//! Hot-path performance: `ServerDebugSubscribers` tracks active subscriptions
//! in a `u32` bitmask so `has_any_subscriber(sub_id)` is a single bit test (O(1),
//! zero allocations), and broadcast packets are encoded once into `Bytes`.

use ahash::AHashMap;
use bytes::{Bytes, BytesMut};
use rine_protocol::frame::packet;
use rine_protocol::ids::play::*;
use rine_protocol::{BlockPos, Writer};

/// Built-in `minecraft:debug_subscription` registry IDs (protocol 777).
pub mod sub_id {
    pub const DEDICATED_SERVER_TICK_TIME: i32 = 0;
    pub const BEES: i32 = 1;
    pub const BRAINS: i32 = 2;
    pub const BREEZES: i32 = 3;
    pub const GOAL_SELECTORS: i32 = 4;
    pub const ENTITY_PATHS: i32 = 5;
    pub const ENTITY_BLOCK_INTERSECTIONS: i32 = 6;
    pub const BEE_HIVES: i32 = 7;
    pub const POIS: i32 = 8;
    pub const REDSTONE_WIRE_ORIENTATIONS: i32 = 9;
    pub const VILLAGE_SECTIONS: i32 = 10;
    pub const RAIDS: i32 = 11;
    pub const STRUCTURES: i32 = 12;
    pub const GAME_EVENT_LISTENERS: i32 = 13;
    pub const NEIGHBOR_UPDATES: i32 = 14;
    pub const GAME_EVENTS: i32 = 15;
    pub const COUNT: usize = 16;

    /// Vanilla `DebugSubscription.expireAfterTicks` (`0` = does not expire).
    #[inline]
    pub const fn expire_after_ticks(id: i32) -> u32 {
        match id {
            ENTITY_BLOCK_INTERSECTIONS => 100,
            REDSTONE_WIRE_ORIENTATIONS | NEIGHBOR_UPDATES => 200,
            GAME_EVENTS => 60,
            _ => 0,
        }
    }
}

/// Vanilla `DebugEntityBlockIntersection` (`IN_BLOCK=0`, `IN_FLUID=1`, `IN_AIR=2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum DebugEntityBlockIntersection {
    InBlock = 0,
    InFluid = 1,
    InAir = 2,
}

/// Vanilla `DebugGoalInfo.DebugGoal`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugGoal {
    pub priority: i32,
    pub is_running: bool,
    pub name: String,
}

/// Vanilla `DebugStructureInfo.Piece`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugStructurePiece {
    pub min: BlockPos,
    pub max: BlockPos,
    pub is_start: bool,
}

/// Vanilla `DebugStructureInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DebugStructureInfo {
    pub min: BlockPos,
    pub max: BlockPos,
    pub pieces: Vec<DebugStructurePiece>,
}

/// Vanilla `Node.DEBUG_STREAM_CODEC` / `Target.DEBUG_STREAM_CODEC`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DebugPathNode {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub walked_distance: f32,
    pub cost_malus: f32,
    pub closed: bool,
    pub path_type_id: i32,
    pub f: f32,
}

impl DebugPathNode {
    fn write(&self, b: &mut BytesMut) {
        b.w_i32(self.x);
        b.w_i32(self.y);
        b.w_i32(self.z);
        b.w_f32(self.walked_distance);
        b.w_f32(self.cost_malus);
        b.w_bool(self.closed);
        b.w_varint(self.path_type_id);
        b.w_f32(self.f);
    }
}

/// Vanilla `DebugSubscription` typed wire values for all 15 value-bearing subscriptions.
#[derive(Debug, Clone, PartialEq)]
pub enum DebugValue {
    /// `minecraft:bees` (id 1) — `DebugBeeInfo`
    Bee {
        hive_pos: Option<BlockPos>,
        flower_pos: Option<BlockPos>,
        travel_ticks: i32,
        blacklisted_hives: Vec<BlockPos>,
    },
    /// `minecraft:brains` (id 2) — `DebugBrainDump`
    Brain {
        name: String,
        profession: String,
        xp: i32,
        health: f32,
        max_health: f32,
        inventory: String,
        wants_golem: bool,
        anger_level: i32,
        activities: Vec<String>,
        behaviors: Vec<String>,
        memories: Vec<String>,
        gossips: Vec<String>,
        pois: Vec<BlockPos>,
        potential_pois: Vec<BlockPos>,
    },
    /// `minecraft:breezes` (id 3) — `DebugBreezeInfo`
    Breeze {
        attack_target: Option<i32>,
        jump_target: Option<BlockPos>,
    },
    /// `minecraft:goal_selectors` (id 4) — `DebugGoalInfo`
    GoalSelectors(Vec<DebugGoal>),
    /// `minecraft:entity_paths` (id 5) — `DebugPathInfo`
    EntityPath {
        reached: bool,
        next_node_index: i32,
        target: BlockPos,
        nodes: Vec<DebugPathNode>,
        open_set: Vec<DebugPathNode>,
        closed_set: Vec<DebugPathNode>,
        target_nodes: Vec<DebugPathNode>,
        max_node_distance: f32,
    },
    /// `minecraft:entity_block_intersections` (id 6)
    EntityBlockIntersection(DebugEntityBlockIntersection),
    /// `minecraft:bee_hives` (id 7) — `DebugHiveInfo`
    BeeHive {
        block_id: i32,
        occupant_count: i32,
        honey_level: i32,
        sedated: bool,
    },
    /// `minecraft:pois` (id 8) — `DebugPoiInfo`
    Poi {
        pos: BlockPos,
        poi_type_id: i32,
        free_ticket_count: i32,
    },
    /// `minecraft:redstone_wire_orientations` (id 9) — `Orientation` (index 0..48)
    RedstoneWireOrientation(i32),
    /// `minecraft:village_sections` (id 10) — `Unit` (0 bytes)
    VillageSection,
    /// `minecraft:raids` (id 11) — `List<BlockPos>`
    Raids(Vec<BlockPos>),
    /// `minecraft:structures` (id 12) — `List<DebugStructureInfo>`
    Structures(Vec<DebugStructureInfo>),
    /// `minecraft:game_event_listeners` (id 13) — `DebugGameEventListenerInfo`
    GameEventListener { radius: i32 },
    /// `minecraft:neighbor_updates` (id 14) — `BlockPos`
    NeighborUpdate(BlockPos),
    /// `minecraft:game_events` (id 15) — `DebugGameEventInfo`
    GameEvent { event_id: i32, pos: [f64; 3] },
}

impl DebugValue {
    #[inline]
    pub fn subscription_id(&self) -> i32 {
        match self {
            Self::Bee { .. } => sub_id::BEES,
            Self::Brain { .. } => sub_id::BRAINS,
            Self::Breeze { .. } => sub_id::BREEZES,
            Self::GoalSelectors(_) => sub_id::GOAL_SELECTORS,
            Self::EntityPath { .. } => sub_id::ENTITY_PATHS,
            Self::EntityBlockIntersection(_) => sub_id::ENTITY_BLOCK_INTERSECTIONS,
            Self::BeeHive { .. } => sub_id::BEE_HIVES,
            Self::Poi { .. } => sub_id::POIS,
            Self::RedstoneWireOrientation(_) => sub_id::REDSTONE_WIRE_ORIENTATIONS,
            Self::VillageSection => sub_id::VILLAGE_SECTIONS,
            Self::Raids(_) => sub_id::RAIDS,
            Self::Structures(_) => sub_id::STRUCTURES,
            Self::GameEventListener { .. } => sub_id::GAME_EVENT_LISTENERS,
            Self::NeighborUpdate(_) => sub_id::NEIGHBOR_UPDATES,
            Self::GameEvent { .. } => sub_id::GAME_EVENTS,
        }
    }

    pub fn write(&self, b: &mut BytesMut) {
        match self {
            Self::Bee { hive_pos, flower_pos, travel_ticks, blacklisted_hives } => {
                write_opt_pos(b, *hive_pos);
                write_opt_pos(b, *flower_pos);
                b.w_varint(*travel_ticks);
                write_pos_list(b, blacklisted_hives);
            }
            Self::Brain {
                name,
                profession,
                xp,
                health,
                max_health,
                inventory,
                wants_golem,
                anger_level,
                activities,
                behaviors,
                memories,
                gossips,
                pois,
                potential_pois,
            } => {
                b.w_str(name);
                b.w_str(profession);
                b.w_i32(*xp);
                b.w_f32(*health);
                b.w_f32(*max_health);
                b.w_str(inventory);
                b.w_bool(*wants_golem);
                b.w_i32(*anger_level);
                write_str_list(b, activities);
                write_str_list(b, behaviors);
                write_str_list(b, memories);
                write_str_list(b, gossips);
                write_pos_list(b, pois);
                write_pos_list(b, potential_pois);
            }
            Self::Breeze { attack_target, jump_target } => {
                b.w_bool(attack_target.is_some());
                if let Some(id) = attack_target {
                    b.w_varint(*id);
                }
                write_opt_pos(b, *jump_target);
            }
            Self::GoalSelectors(goals) => {
                b.w_varint(goals.len() as i32);
                for g in goals {
                    b.w_varint(g.priority);
                    b.w_bool(g.is_running);
                    b.w_str(&g.name);
                }
            }
            Self::EntityPath {
                reached,
                next_node_index,
                target,
                nodes,
                open_set,
                closed_set,
                target_nodes,
                max_node_distance,
            } => {
                b.w_bool(*reached);
                b.w_i32(*next_node_index);
                b.w_pos(*target);
                write_node_list(b, nodes);
                write_node_list(b, open_set);
                write_node_list(b, closed_set);
                write_node_list(b, target_nodes);
                b.w_f32(*max_node_distance);
            }
            Self::EntityBlockIntersection(v) => b.w_varint(*v as i32),
            Self::BeeHive { block_id, occupant_count, honey_level, sedated } => {
                b.w_varint(*block_id);
                b.w_varint(*occupant_count);
                b.w_varint(*honey_level);
                b.w_bool(*sedated);
            }
            Self::Poi { pos, poi_type_id, free_ticket_count } => {
                b.w_pos(*pos);
                b.w_varint(*poi_type_id);
                b.w_varint(*free_ticket_count);
            }
            Self::RedstoneWireOrientation(index) => b.w_varint(*index),
            Self::VillageSection => {}
            Self::Raids(positions) => write_pos_list(b, positions),
            Self::Structures(list) => {
                b.w_varint(list.len() as i32);
                for st in list {
                    b.w_pos(st.min);
                    b.w_pos(st.max);
                    b.w_varint(st.pieces.len() as i32);
                    for piece in &st.pieces {
                        b.w_pos(piece.min);
                        b.w_pos(piece.max);
                        b.w_bool(piece.is_start);
                    }
                }
            }
            Self::GameEventListener { radius } => b.w_varint(*radius),
            Self::NeighborUpdate(pos) => b.w_pos(*pos),
            Self::GameEvent { event_id, pos } => {
                b.w_varint(*event_id);
                b.w_f64(pos[0]);
                b.w_f64(pos[1]);
                b.w_f64(pos[2]);
            }
        }
    }
}

#[inline]
fn write_opt_pos(b: &mut BytesMut, pos: Option<BlockPos>) {
    b.w_bool(pos.is_some());
    if let Some(p) = pos {
        b.w_pos(p);
    }
}

#[inline]
fn write_pos_list(b: &mut BytesMut, list: &[BlockPos]) {
    b.w_varint(list.len() as i32);
    for &p in list {
        b.w_pos(p);
    }
}

#[inline]
fn write_str_list(b: &mut BytesMut, list: &[String]) {
    b.w_varint(list.len() as i32);
    for s in list {
        b.w_str(s);
    }
}

#[inline]
fn write_node_list(b: &mut BytesMut, list: &[DebugPathNode]) {
    b.w_varint(list.len() as i32);
    for n in list {
        n.write(b);
    }
}

#[inline]
fn write_debug_update(b: &mut BytesMut, sub_id: i32, value: Option<&DebugValue>) {
    b.w_varint(sub_id);
    match value {
        Some(v) => {
            b.w_bool(true);
            v.write(b);
        }
        None => b.w_bool(false),
    }
}

/// `ClientboundDebugBlockValuePacket` (`play::C_DEBUG_BLOCK_VALUE`, id 26).
pub fn debug_block_value(pos: BlockPos, sub_id: i32, value: Option<&DebugValue>) -> BytesMut {
    packet(C_DEBUG_BLOCK_VALUE, |b| {
        b.w_pos(pos);
        write_debug_update(b, sub_id, value);
    })
}

/// `ClientboundDebugChunkValuePacket` (`play::C_DEBUG_CHUNK_VALUE`, id 27).
pub fn debug_chunk_value(cx: i32, cz: i32, sub_id: i32, value: Option<&DebugValue>) -> BytesMut {
    packet(C_DEBUG_CHUNK_VALUE, |b| {
        b.w_i64((cx as u32 as i64) | ((cz as u32 as i64) << 32));
        write_debug_update(b, sub_id, value);
    })
}

/// `ClientboundDebugEntityValuePacket` (`play::C_DEBUG_ENTITY_VALUE`, id 28).
pub fn debug_entity_value(entity_id: i32, sub_id: i32, value: Option<&DebugValue>) -> BytesMut {
    packet(C_DEBUG_ENTITY_VALUE, |b| {
        b.w_varint(entity_id);
        write_debug_update(b, sub_id, value);
    })
}

/// `ClientboundDebugEventPacket` (`play::C_DEBUG_EVENT`, id 29).
pub fn debug_event(value: &DebugValue) -> BytesMut {
    packet(C_DEBUG_EVENT, |b| {
        b.w_varint(value.subscription_id());
        value.write(b);
    })
}

// ---------------------------------------------------------------------------
// ServerDebugSubscribers: O(1) bitset subscription tracker (`util/debug`)
// ---------------------------------------------------------------------------

/// Tracks active debug subscriptions per player slot with O(1) global check.
#[derive(Default)]
pub struct ServerDebugSubscribers {
    per_player: AHashMap<usize, u32>,
    any_mask: u32,
}

impl ServerDebugSubscribers {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_player_subscriptions(&mut self, slot: usize, ids: &[i32]) {
        let mut mask = 0u32;
        for &id in ids {
            if (0..32).contains(&id) {
                mask |= 1u32 << (id as u32);
            }
        }
        if mask == 0 {
            self.per_player.remove(&slot);
        } else {
            self.per_player.insert(slot, mask);
        }
        self.recompute_any();
    }

    pub fn remove_player(&mut self, slot: usize) {
        if self.per_player.remove(&slot).is_some() {
            self.recompute_any();
        }
    }

    #[inline]
    fn recompute_any(&mut self) {
        let mut m = 0u32;
        for &v in self.per_player.values() {
            m |= v;
        }
        self.any_mask = m;
    }

    #[inline]
    pub fn has_any_subscriber(&self, sub_id: i32) -> bool {
        (0..32).contains(&sub_id) && (self.any_mask & (1u32 << (sub_id as u32))) != 0
    }

    /// Collects player slots subscribed to `sub_id` into `out` (reusing caller buffer).
    pub fn subscribers_for(&self, sub_id: i32, out: &mut Vec<usize>) {
        out.clear();
        if !self.has_any_subscriber(sub_id) {
            return;
        }
        let bit = 1u32 << (sub_id as u32);
        for (&slot, &mask) in &self.per_player {
            if (mask & bit) != 0 {
                out.push(slot);
            }
        }
        out.sort_unstable();
    }

    /// Encodes a debug update ONCE into a shared [`Bytes`] frame if any player is subscribed.
    pub fn build_block_frame(
        &self,
        pos: BlockPos,
        sub_id: i32,
        value: Option<&DebugValue>,
    ) -> Option<Bytes> {
        self.has_any_subscriber(sub_id)
            .then(|| crate::out::frame(debug_block_value(pos, sub_id, value)))
    }

    pub fn build_chunk_frame(
        &self,
        cx: i32,
        cz: i32,
        sub_id: i32,
        value: Option<&DebugValue>,
    ) -> Option<Bytes> {
        self.has_any_subscriber(sub_id)
            .then(|| crate::out::frame(debug_chunk_value(cx, cz, sub_id, value)))
    }

    pub fn build_entity_frame(
        &self,
        entity_id: i32,
        sub_id: i32,
        value: Option<&DebugValue>,
    ) -> Option<Bytes> {
        self.has_any_subscriber(sub_id)
            .then(|| crate::out::frame(debug_entity_value(entity_id, sub_id, value)))
    }

    pub fn build_event_frame(&self, value: &DebugValue) -> Option<Bytes> {
        self.has_any_subscriber(value.subscription_id())
            .then(|| crate::out::frame(debug_event(value)))
    }

    /// Encodes a `ClientboundDebugSamplePacket` (`RemoteDebugSampleType.TICK_TIME`, F3+2 MSPT graph)
    /// ONCE and returns `(player_slot, frame)` pairs for every subscribed player.
    /// Zero allocations when no client is subscribed to `DEDICATED_SERVER_TICK_TIME`.
    /// Sample order matches Vanilla `TpsDebugDimensions`:
    /// `[FULL_TICK, TICK_SERVER_METHOD, SCHEDULED_TASKS, IDLE]`.
    pub fn sample_tick_frames(
        &self,
        tick_ns: i64,
        scheduled_tasks_ns: i64,
        idle_ns: i64,
        full_tick_ns: i64,
    ) -> Vec<(usize, Bytes)> {
        if !self.has_any_subscriber(sub_id::DEDICATED_SERVER_TICK_TIME) {
            return Vec::new();
        }
        let samples = [full_tick_ns, tick_ns, scheduled_tasks_ns, idle_ns];
        let frame = crate::out::frame(crate::out::debug_sample(
            &samples,
            sub_id::DEDICATED_SERVER_TICK_TIME,
        ));
        let mut slots = Vec::new();
        self.subscribers_for(sub_id::DEDICATED_SERVER_TICK_TIME, &mut slots);
        slots.into_iter().map(|slot| (slot, frame.clone())).collect()
    }
}

// ---------------------------------------------------------------------------
// Vanilla 26.3 Gizmos (`net.minecraft.gizmos.*`)
// ---------------------------------------------------------------------------

/// Visual style for a debug gizmo (`GizmoStyle`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GizmoStyle {
    pub stroke_argb: u32,
    pub stroke_width: f32,
    pub fill_argb: u32,
}

impl GizmoStyle {
    pub const fn stroke(argb: u32, width: f32) -> Self {
        Self { stroke_argb: argb, stroke_width: width, fill_argb: 0 }
    }

    pub const fn fill(argb: u32) -> Self {
        Self { stroke_argb: 0, stroke_width: 0.0, fill_argb: argb }
    }

    pub const fn stroke_and_fill(stroke_argb: u32, width: f32, fill_argb: u32) -> Self {
        Self { stroke_argb, stroke_width: width, fill_argb }
    }
}

/// Per-gizmo lifetime & rendering properties (`GizmoProperties`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GizmoProperties {
    pub always_on_top: bool,
    pub persist_for_millis: u64,
    pub fade_out: bool,
}

/// Vanilla 26.3 `Gizmo` primitives (`net.minecraft.gizmos.*`).
#[derive(Debug, Clone, PartialEq)]
pub enum GizmoShape {
    Cuboid { min: [f64; 3], max: [f64; 3], style: GizmoStyle, colored_corner: bool },
    Circle { pos: [f64; 3], radius: f32, style: GizmoStyle },
    Line { start: [f64; 3], end: [f64; 3], argb: u32, width: f32 },
    Arrow { start: [f64; 3], end: [f64; 3], argb: u32, width: f32 },
    Rect { corners: [[f64; 3]; 4], style: GizmoStyle },
    Point { pos: [f64; 3], argb: u32, size: f32 },
    BillboardText { pos: [f64; 3], text: String, argb: u32, scale: f32 },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecordedGizmo {
    pub shape: GizmoShape,
    pub props: GizmoProperties,
}

/// Collector implementing `net.minecraft.gizmos.GizmoCollector` & `SimpleGizmoCollector`.
#[derive(Debug, Default)]
pub struct GizmoCollector {
    gizmos: Vec<RecordedGizmo>,
}

impl GizmoCollector {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, shape: GizmoShape) -> &mut GizmoProperties {
        self.gizmos.push(RecordedGizmo { shape, props: GizmoProperties::default() });
        let idx = self.gizmos.len() - 1;
        &mut self.gizmos[idx].props
    }

    pub fn cuboid_block(&mut self, pos: BlockPos, style: GizmoStyle) -> &mut GizmoProperties {
        self.add(GizmoShape::Cuboid {
            min: [pos.x as f64, pos.y as f64, pos.z as f64],
            max: [(pos.x + 1) as f64, (pos.y + 1) as f64, (pos.z + 1) as f64],
            style,
            colored_corner: false,
        })
    }

    pub fn line(&mut self, start: [f64; 3], end: [f64; 3], argb: u32) -> &mut GizmoProperties {
        self.add(GizmoShape::Line { start, end, argb, width: 3.0 })
    }

    pub fn billboard_text_over_block(
        &mut self,
        text: impl Into<String>,
        pos: BlockPos,
        row: i32,
        argb: u32,
        scale: f32,
    ) -> &mut GizmoProperties {
        let props = self.add(GizmoShape::BillboardText {
            pos: [pos.x as f64 + 0.5, pos.y as f64 + 1.3 + row as f64 * 0.2, pos.z as f64 + 0.5],
            text: text.into(),
            argb,
            scale,
        });
        props.always_on_top = true;
        props
    }

    #[inline]
    pub fn entries(&self) -> &[RecordedGizmo] {
        &self.gizmos
    }

    #[inline]
    pub fn clear(&mut self) {
        self.gizmos.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::Reader;

    #[test]
    fn debug_block_chunk_entity_and_event_packets_match_vanilla_26_3() {
        // C_DEBUG_BLOCK_VALUE (id 26) with DebugPoiInfo
        let pos = BlockPos::new(12, 64, -8);
        let poi = DebugValue::Poi { pos, poi_type_id: 3, free_ticket_count: 1 };
        let bp = debug_block_value(pos, sub_id::POIS, Some(&poi));
        let mut r = Reader::new(&bp);
        assert_eq!(r.varint().unwrap(), C_DEBUG_BLOCK_VALUE);
        assert_eq!(r.block_pos().unwrap(), pos);
        assert_eq!(r.varint().unwrap(), sub_id::POIS);
        assert!(r.bool().unwrap());
        assert_eq!(r.block_pos().unwrap(), pos);
        assert_eq!(r.varint().unwrap(), 3);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.remaining(), 0);

        // C_DEBUG_BLOCK_VALUE clear update (value = None)
        let clr = debug_block_value(pos, sub_id::POIS, None);
        let mut r = Reader::new(&clr);
        assert_eq!(r.varint().unwrap(), C_DEBUG_BLOCK_VALUE);
        assert_eq!(r.block_pos().unwrap(), pos);
        assert_eq!(r.varint().unwrap(), sub_id::POIS);
        assert!(!r.bool().unwrap());
        assert_eq!(r.remaining(), 0);

        // C_DEBUG_CHUNK_VALUE (id 27) with Raids
        let raids = DebugValue::Raids(vec![BlockPos::new(100, 70, 200)]);
        let cp = debug_chunk_value(-2, 5, sub_id::RAIDS, Some(&raids));
        let mut r = Reader::new(&cp);
        assert_eq!(r.varint().unwrap(), C_DEBUG_CHUNK_VALUE);
        let packed = r.i64().unwrap();
        assert_eq!(packed as i32, -2);
        assert_eq!((packed >> 32) as i32, 5);
        assert_eq!(r.varint().unwrap(), sub_id::RAIDS);
        assert!(r.bool().unwrap());
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.block_pos().unwrap(), BlockPos::new(100, 70, 200));
        assert_eq!(r.remaining(), 0);

        // C_DEBUG_ENTITY_VALUE (id 28) with GoalSelectors
        let goals = DebugValue::GoalSelectors(vec![DebugGoal {
            priority: 2,
            is_running: true,
            name: "LookAtPlayerGoal".into(),
        }]);
        let ep = debug_entity_value(77, sub_id::GOAL_SELECTORS, Some(&goals));
        let mut r = Reader::new(&ep);
        assert_eq!(r.varint().unwrap(), C_DEBUG_ENTITY_VALUE);
        assert_eq!(r.varint().unwrap(), 77);
        assert_eq!(r.varint().unwrap(), sub_id::GOAL_SELECTORS);
        assert!(r.bool().unwrap());
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.varint().unwrap(), 2);
        assert!(r.bool().unwrap());
        assert_eq!(r.string(255).unwrap(), "LookAtPlayerGoal");
        assert_eq!(r.remaining(), 0);

        // C_DEBUG_EVENT (id 29) with GameEvent
        let ev = DebugValue::GameEvent { event_id: 14, pos: [1.5, 65.0, -3.5] };
        let evp = debug_event(&ev);
        let mut r = Reader::new(&evp);
        assert_eq!(r.varint().unwrap(), C_DEBUG_EVENT);
        assert_eq!(r.varint().unwrap(), sub_id::GAME_EVENTS);
        assert_eq!(r.varint().unwrap(), 14);
        assert_eq!([r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()], [1.5, 65.0, -3.5]);
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn subscribers_bitset_and_gizmo_collector_work() {
        let mut subs = ServerDebugSubscribers::new();
        assert!(!subs.has_any_subscriber(sub_id::POIS));
        assert!(subs.build_block_frame(BlockPos::new(0, 64, 0), sub_id::POIS, None).is_none());

        subs.set_player_subscriptions(1, &[sub_id::POIS, sub_id::DEDICATED_SERVER_TICK_TIME]);
        subs.set_player_subscriptions(4, &[sub_id::POIS]);
        assert!(subs.has_any_subscriber(sub_id::POIS));
        assert!(subs.build_block_frame(BlockPos::new(0, 64, 0), sub_id::POIS, None).is_some());

        let mut recipients = Vec::new();
        subs.subscribers_for(sub_id::POIS, &mut recipients);
        assert_eq!(recipients, vec![1, 4]);

        subs.remove_player(1);
        subs.subscribers_for(sub_id::DEDICATED_SERVER_TICK_TIME, &mut recipients);
        assert!(recipients.is_empty());

        let mut gc = GizmoCollector::new();
        gc.cuboid_block(BlockPos::new(1, 64, 2), GizmoStyle::stroke(0xFFFF0000, 2.0)).fade_out = true;
        gc.billboard_text_over_block("POI", BlockPos::new(1, 64, 2), 0, 0xFFFFFFFF, 1.0);
        assert_eq!(gc.entries().len(), 2);
        assert!(gc.entries()[0].props.fade_out);
        assert!(gc.entries()[1].props.always_on_top);
    }

    #[test]
    fn sample_tick_frames_emits_c_debug_sample_only_when_subscribed() {
        let mut subs = ServerDebugSubscribers::new();
        assert!(subs.sample_tick_frames(1_000_000, 200_000, 50_000, 1_500_000).is_empty());

        subs.set_player_subscriptions(2, &[sub_id::DEDICATED_SERVER_TICK_TIME]);
        subs.set_player_subscriptions(7, &[sub_id::POIS, sub_id::DEDICATED_SERVER_TICK_TIME]);
        let frames = subs.sample_tick_frames(1_000_000, 200_000, 50_000, 1_500_000);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].0, 2);
        assert_eq!(frames[1].0, 7);
        assert_eq!(frames[0].1, frames[1].1);

        let mut dec = rine_protocol::FrameDecoder::default();
        dec.set_compression(crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed));
        dec.feed(&frames[0].1);
        let pkt = dec.next().unwrap().expect("decoded debug_sample frame");
        let mut r = Reader::new(&pkt);
        assert_eq!(r.varint().unwrap(), C_DEBUG_SAMPLE);
        assert_eq!(r.varint().unwrap(), 4);
        assert_eq!(r.i64().unwrap(), 1_500_000); // FULL_TICK
        assert_eq!(r.i64().unwrap(), 1_000_000); // TICK_SERVER_METHOD
        assert_eq!(r.i64().unwrap(), 200_000);   // SCHEDULED_TASKS
        assert_eq!(r.i64().unwrap(), 50_000);    // IDLE
        assert_eq!(r.varint().unwrap(), sub_id::DEDICATED_SERVER_TICK_TIME);
        assert_eq!(r.remaining(), 0);
    }
}
