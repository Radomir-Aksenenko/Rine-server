//! Vanilla 26.3 `TestBlock`, `TestBlockEntity`, `TestInstanceBlock`, and `TestInstanceBlockEntity`
//! (`net.minecraft.world.level.block.TestBlock`, `TestBlockEntity`, `TestInstanceBlockEntity`).
//!
//! Pure leaf module providing:
//! - `TestBlockMode` (`start`/`log`/`fail`/`accept`), NBT serialization, redstone trigger/reset
//!   semantics, and `ServerboundSetTestBlockPacket` decoding.
//! - `TestInstanceData` (`test`, `size`, `rotation`, `ignore_entities`, `status`, `error_message`),
//!   exact structure/test bounding box math (`STRUCTURE_OFFSET = (0, 1, 1)` + padding + rotation),
//!   boundary encasing, `ServerboundTestInstanceBlockActionPacket` decoding, and
//!   `ClientboundTestInstanceBlockStatus` encoding.

use super::{block_id, block_of};
use bytes::BytesMut;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, Reader, Writer};
use std::sync::OnceLock;

/// `TestInstanceBlockEntity.STRUCTURE_OFFSET = new Vec3i(0, 1, 1)`.
pub const STRUCTURE_OFFSET: (i32, i32, i32) = (0, 1, 1);

struct Lut {
    test_block: u16,
    test_instance_block: u16,
    mode_states: [u16; 4],
}

fn lut() -> &'static Lut {
    static L: OnceLock<Lut> = OnceLock::new();
    L.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let test_block = block_id("test_block");
        let test_instance_block = block_id("test_instance_block");
        let def = b.default_state("test_block");
        let mode_states = [
            b.with_prop(def, "mode", "start").unwrap_or(def),
            b.with_prop(def, "mode", "log").unwrap_or(def),
            b.with_prop(def, "mode", "fail").unwrap_or(def),
            b.with_prop(def, "mode", "accept").unwrap_or(def),
        ];
        Lut { test_block, test_instance_block, mode_states }
    })
}

#[inline]
pub fn is_test_block(state: u16) -> bool {
    block_of(state) == lut().test_block
}

#[inline]
pub fn is_test_instance_block(state: u16) -> bool {
    block_of(state) == lut().test_instance_block
}

/// Vanilla 26.3 `TestBlockMode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum TestBlockMode {
    #[default]
    Start = 0,
    Log = 1,
    Fail = 2,
    Accept = 3,
}

impl TestBlockMode {
    pub fn by_id(id: i32) -> Self {
        match id {
            0 => Self::Start,
            1 => Self::Log,
            2 => Self::Fail,
            3 => Self::Accept,
            _ => Self::Start,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "start" => Self::Start,
            "log" => Self::Log,
            "fail" => Self::Fail,
            "accept" => Self::Accept,
            _ => return None,
        })
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Log => "log",
            Self::Fail => "fail",
            Self::Accept => "accept",
        }
    }

    #[inline]
    pub fn state_id(self) -> u16 {
        lut().mode_states[self as usize]
    }
}

pub fn mode_of_state(state: u16) -> Option<TestBlockMode> {
    if !is_test_block(state) {
        return None;
    }
    let l = lut();
    for (i, &s) in l.mode_states.iter().enumerate() {
        if s == state {
            return Some(TestBlockMode::by_id(i as i32));
        }
    }
    Some(TestBlockMode::Start)
}

/// Vanilla `TestBlockEntity` state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestBlockData {
    mode: TestBlockMode,
    message: String,
    powered: bool,
    triggered: bool,
}

impl Default for TestBlockData {
    fn default() -> Self {
        Self::new(TestBlockMode::Start)
    }
}

impl TestBlockData {
    pub fn new(mode: TestBlockMode) -> Self {
        Self { mode, message: String::new(), powered: false, triggered: false }
    }

    #[inline]
    pub fn mode(&self) -> TestBlockMode {
        self.mode
    }

    #[inline]
    pub fn set_mode(&mut self, mode: TestBlockMode) {
        self.mode = mode;
    }

    #[inline]
    pub fn message(&self) -> &str {
        &self.message
    }

    #[inline]
    pub fn set_message(&mut self, msg: String) {
        self.message = msg;
    }

    #[inline]
    pub fn is_powered(&self) -> bool {
        self.powered
    }

    #[inline]
    pub fn set_powered(&mut self, powered: bool) {
        self.powered = powered;
    }

    #[inline]
    pub fn has_triggered(&self) -> bool {
        self.triggered
    }

    /// `TestBlock.ownSignal`: `START` emits 15 when powered, other modes emit 0.
    #[inline]
    pub fn own_signal(&self) -> u8 {
        if self.mode == TestBlockMode::Start && self.powered { 15 } else { 0 }
    }

    /// `TestBlockEntity.reset`: clears `triggered`; for `START`, clears `powered`.
    /// Returns `true` if neighbors must be updated (START mode).
    pub fn reset(&mut self) -> bool {
        self.triggered = false;
        if self.mode == TestBlockMode::Start {
            self.powered = false;
            true
        } else {
            false
        }
    }

    /// `TestBlockEntity.trigger`: for `START`, sets `powered=true` and requests 1-tick pulse;
    /// for `LOG`/`FAIL`/`ACCEPT`, sets `triggered=true`.
    /// Returns `(pulse_start_mode, log_message)`.
    pub fn trigger(&mut self) -> (bool, Option<&str>) {
        if self.mode == TestBlockMode::Start {
            self.powered = true;
            let msg = (!self.message.trim().is_empty()).then_some(self.message.as_str());
            (true, msg)
        } else {
            self.triggered = true;
            let msg = if self.mode == TestBlockMode::Log && !self.message.trim().is_empty() {
                Some(self.message.as_str())
            } else {
                None
            };
            (false, msg)
        }
    }

    pub fn from_nbt(tag: Option<&Tag>, fallback_mode: TestBlockMode) -> Self {
        let Some(t) = tag else { return Self::new(fallback_mode) };
        let mode = t
            .get_str("mode")
            .and_then(TestBlockMode::from_name)
            .unwrap_or(TestBlockMode::Fail);
        let message = t.get_str("message").unwrap_or("").to_string();
        let powered = matches!(t.get("powered"), Some(Tag::Byte(b)) if *b != 0);
        Self { mode, message, powered, triggered: false }
    }

    pub fn to_nbt(&self) -> Tag {
        Tag::compound()
            .with("mode", Tag::String(self.mode.as_str().to_string()))
            .with("message", Tag::String(self.message.clone()))
            .with("powered", Tag::Byte(i8::from(self.powered)))
    }
}

/// Decoded `ServerboundSetTestBlockPacket` (`S_SET_TEST_BLOCK = 61`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetTestBlockPacket {
    pub pos: BlockPos,
    pub mode: TestBlockMode,
    pub message: String,
}

impl SetTestBlockPacket {
    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut r = Reader::new(data);
        let pos = r.block_pos().ok()?;
        let mode_id = r.varint().ok()?;
        let message = r.string(32767).ok()?.to_string();
        Some(Self { pos, mode: TestBlockMode::by_id(mode_id), message })
    }
}

/// Vanilla `Rotation` (`0 = none`, `1 = clockwise_90`, `2 = 180`, `3 = counterclockwise_90`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum TestRotation {
    #[default]
    None = 0,
    Clockwise90 = 1,
    Clockwise180 = 2,
    Counterclockwise90 = 3,
}

impl TestRotation {
    pub fn by_id(id: i32) -> Self {
        match id.rem_euclid(4) {
            1 => Self::Clockwise90,
            2 => Self::Clockwise180,
            3 => Self::Counterclockwise90,
            _ => Self::None,
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "clockwise_90" => Self::Clockwise90,
            "180" | "clockwise_180" => Self::Clockwise180,
            "counterclockwise_90" => Self::Counterclockwise90,
            _ => Self::None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Clockwise90 => "clockwise_90",
            Self::Clockwise180 => "180",
            Self::Counterclockwise90 => "counterclockwise_90",
        }
    }

    pub const fn combine(self, other: Self) -> Self {
        match (self as u8 + other as u8) & 3 {
            1 => Self::Clockwise90,
            2 => Self::Clockwise180,
            3 => Self::Counterclockwise90,
            _ => Self::None,
        }
    }
}

/// Vanilla `TestInstanceBlockEntity.Status`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum TestInstanceStatus {
    #[default]
    Cleared = 0,
    Running = 1,
    Finished = 2,
}

impl TestInstanceStatus {
    pub fn by_id(id: i32) -> Self {
        match id {
            1 => Self::Running,
            2 => Self::Finished,
            _ => Self::Cleared,
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "running" => Self::Running,
            "finished" => Self::Finished,
            _ => Self::Cleared,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Cleared => "cleared",
            Self::Running => "running",
            Self::Finished => "finished",
        }
    }
}

/// Vanilla `ServerboundTestInstanceBlockActionPacket.Action`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum TestInstanceAction {
    Init = 0,
    Query = 1,
    Set = 2,
    Reset = 3,
    Save = 4,
    Export = 5,
    Run = 6,
}

impl TestInstanceAction {
    pub fn by_id(id: i32) -> Self {
        match id {
            0 => Self::Init,
            1 => Self::Query,
            2 => Self::Set,
            3 => Self::Reset,
            4 => Self::Save,
            5 => Self::Export,
            6 => Self::Run,
            _ => Self::Init,
        }
    }
}

/// `TestInstanceBlockEntity.ErrorMarker`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ErrorMarker {
    pub pos: BlockPos,
    pub text: String,
}

/// `TestInstanceBlockEntity.Data` + error markers.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct TestInstanceData {
    pub test: Option<String>,
    pub size: (i32, i32, i32),
    pub rotation: TestRotation,
    pub ignore_entities: bool,
    pub status: TestInstanceStatus,
    pub error_message: Option<String>,
    pub errors: Vec<ErrorMarker>,
}

impl TestInstanceData {
    /// `TestInstanceBlockEntity.getTransformedSize`.
    pub fn transformed_size(&self) -> (i32, i32, i32) {
        let switched = matches!(self.rotation, TestRotation::Clockwise90 | TestRotation::Counterclockwise90);
        if switched {
            (self.size.2, self.size.1, self.size.0)
        } else {
            self.size
        }
    }

    /// `TestInstanceBlockEntity.getStructurePos` (`block_pos + (padding, padding, padding) + (0, 1, 1)`).
    pub fn structure_pos(&self, block_pos: BlockPos, padding: i32) -> BlockPos {
        block_pos.offset(
            STRUCTURE_OFFSET.0 + padding,
            STRUCTURE_OFFSET.1 + padding,
            STRUCTURE_OFFSET.2 + padding,
        )
    }

    /// `TestInstanceBlockEntity.getStartCorner`.
    pub fn start_corner(&self, block_pos: BlockPos, padding: i32) -> BlockPos {
        let nw = self.structure_pos(block_pos, padding);
        match self.rotation {
            TestRotation::None => nw,
            TestRotation::Clockwise90 => nw.offset(self.size.2 - 1, 0, 0),
            TestRotation::Clockwise180 => nw.offset(self.size.0 - 1, 0, self.size.2 - 1),
            TestRotation::Counterclockwise90 => nw.offset(0, 0, self.size.0 - 1),
        }
    }

    /// `TestInstanceBlockEntity.getStructureBoundingBox` as `(min, max)` inclusive corners.
    pub fn structure_bounds(&self, block_pos: BlockPos, padding: i32) -> (BlockPos, BlockPos) {
        let c1 = self.structure_pos(block_pos, padding);
        let (sx, sy, sz) = self.transformed_size();
        let c2 = c1.offset(sx - 1, sy - 1, sz - 1);
        (
            BlockPos::new(c1.x.min(c2.x), c1.y.min(c2.y), c1.z.min(c2.z)),
            BlockPos::new(c1.x.max(c2.x), c1.y.max(c2.y), c1.z.max(c2.z)),
        )
    }

    /// `TestInstanceBlockEntity.getTestBoundingBox` (structure bounds inflated by `padding`).
    pub fn test_bounds(&self, block_pos: BlockPos, padding: i32) -> (BlockPos, BlockPos) {
        let (lo, hi) = self.structure_bounds(block_pos, padding);
        (
            lo.offset(-padding, -padding, -padding),
            hi.offset(padding, padding, padding),
        )
    }

    pub fn from_nbt(tag: Option<&Tag>) -> Self {
        let Some(root) = tag else { return Self::default() };
        let data = root.get("data").unwrap_or(root);
        let test = data.get_str("test").map(str::to_owned);
        let size = match data.get("size") {
            Some(Tag::IntArray(v)) if v.len() == 3 => (v[0], v[1], v[2]),
            Some(Tag::List(v)) if v.len() == 3 => (nbt_i32(&v[0]), nbt_i32(&v[1]), nbt_i32(&v[2])),
            _ => (0, 0, 0),
        };
        let rotation = data.get_str("rotation").map(TestRotation::from_name).unwrap_or(TestRotation::None);
        let ignore_entities = matches!(data.get("ignore_entities"), Some(Tag::Byte(b)) if *b != 0);
        let status = data.get_str("status").map(TestInstanceStatus::from_name).unwrap_or(TestInstanceStatus::Cleared);
        let error_message = data.get_str("error_message").map(str::to_owned);
        let mut errors = Vec::new();
        if let Some(Tag::List(list)) = root.get("errors") {
            for item in list {
                if let Some(Tag::IntArray(c)) = item.get("pos") {
                    if c.len() == 3 {
                        let text = item.get_str("text").unwrap_or("").to_string();
                        errors.push(ErrorMarker { pos: BlockPos::new(c[0], c[1], c[2]), text });
                    }
                }
            }
        }
        Self { test, size, rotation, ignore_entities, status, error_message, errors }
    }

    pub fn to_nbt(&self) -> Tag {
        let mut d = Tag::compound()
            .with("size", Tag::IntArray(vec![self.size.0, self.size.1, self.size.2]))
            .with("rotation", Tag::String(self.rotation.as_str().to_string()))
            .with("ignore_entities", Tag::Byte(i8::from(self.ignore_entities)))
            .with("status", Tag::String(self.status.as_str().to_string()));
        if let Some(ref test) = self.test {
            d = d.with("test", Tag::String(test.clone()));
        }
        if let Some(ref err) = self.error_message {
            d = d.with("error_message", Tag::String(err.clone()));
        }
        let mut root = Tag::compound().with("data", d);
        if !self.errors.is_empty() {
            let list: Vec<Tag> = self
                .errors
                .iter()
                .map(|m| {
                    Tag::compound()
                        .with("pos", Tag::IntArray(vec![m.pos.x, m.pos.y, m.pos.z]))
                        .with("text", Tag::String(m.text.clone()))
                })
                .collect();
            root = root.with("errors", Tag::List(list));
        }
        root
    }
}

fn nbt_i32(t: &Tag) -> i32 {
    match t {
        Tag::Byte(v) => i32::from(*v),
        Tag::Short(v) => i32::from(*v),
        Tag::Int(v) => *v,
        Tag::Long(v) => *v as i32,
        _ => 0,
    }
}

/// Decoded `ServerboundTestInstanceBlockActionPacket` (`S_TEST_INSTANCE_BLOCK_ACTION = 65`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TestInstanceBlockActionPacket {
    pub pos: BlockPos,
    pub action: TestInstanceAction,
    pub data: TestInstanceData,
}

impl TestInstanceBlockActionPacket {
    pub fn decode(data: &[u8]) -> Option<Self> {
        let mut r = Reader::new(data);
        let pos = r.block_pos().ok()?;
        let action = TestInstanceAction::by_id(r.varint().ok()?);
        let has_test = r.bool().ok()?;
        let test = if has_test { Some(r.string(32767).ok()?.to_string()) } else { None };
        let sx = r.varint().ok()?;
        let sy = r.varint().ok()?;
        let sz = r.varint().ok()?;
        let rotation = TestRotation::by_id(r.varint().ok()?);
        let ignore_entities = r.bool().ok()?;
        let status = TestInstanceStatus::by_id(r.varint().ok()?);
        let has_err = r.bool().ok()?;
        let error_message = if has_err {
            // Optional Component serialized as anonymous NBT
            let tag = rine_protocol::nbt::read::read_network(&mut r).ok()??;
            Some(match tag {
                Tag::String(s) => s,
                other => other.get_str("text").unwrap_or("").to_string(),
            })
        } else {
            None
        };
        Some(Self {
            pos,
            action,
            data: TestInstanceData {
                test,
                size: (sx, sy, sz),
                rotation,
                ignore_entities,
                status,
                error_message,
                errors: Vec::new(),
            },
        })
    }
}

/// Encodes `ClientboundTestInstanceBlockStatus` (`C_TEST_INSTANCE_BLOCK_STATUS = 129`).
pub fn encode_status_packet(status: &Text, size: Option<(i32, i32, i32)>) -> BytesMut {
    let mut b = BytesMut::new();
    b.w_varint(rine_protocol::ids::play::C_TEST_INSTANCE_BLOCK_STATUS);
    status.to_nbt().write_network(&mut b);
    match size {
        Some((x, y, z)) => {
            b.w_bool(true);
            b.w_varint(x);
            b.w_varint(y);
            b.w_varint(z);
        }
        None => b.w_bool(false),
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_block_modes_trigger_reset_and_nbt() {
        rine_data::init();
        let mut tb = TestBlockData::new(TestBlockMode::Start);
        tb.set_message("starting".to_string());
        assert_eq!(tb.own_signal(), 0);
        let (pulsed, msg) = tb.trigger();
        assert!(pulsed);
        assert_eq!(msg, Some("starting"));
        assert_eq!(tb.own_signal(), 15);
        assert!(tb.reset());
        assert_eq!(tb.own_signal(), 0);

        tb.set_mode(TestBlockMode::Accept);
        let (pulsed, _) = tb.trigger();
        assert!(!pulsed);
        assert!(tb.has_triggered());
        assert_eq!(tb.own_signal(), 0);

        let tag = tb.to_nbt();
        let restored = TestBlockData::from_nbt(Some(&tag), TestBlockMode::Start);
        assert_eq!(restored.mode(), TestBlockMode::Accept);
        assert_eq!(restored.message(), "starting");
    }

    #[test]
    fn test_instance_bounds_and_packet_roundtrip() {
        let pos = BlockPos::new(10, 64, 20);
        let d = TestInstanceData {
            test: Some("minecraft:always_pass".to_string()),
            size: (5, 4, 3),
            rotation: TestRotation::Clockwise90,
            ignore_entities: true,
            status: TestInstanceStatus::Running,
            error_message: None,
            errors: vec![],
        };
        assert_eq!(d.transformed_size(), (3, 4, 5));
        assert_eq!(d.structure_pos(pos, 0), BlockPos::new(10, 65, 21));
        assert_eq!(d.start_corner(pos, 0), BlockPos::new(12, 65, 21));
        assert_eq!(d.structure_bounds(pos, 0), (BlockPos::new(10, 65, 21), BlockPos::new(12, 68, 25)));
        assert_eq!(d.test_bounds(pos, 1), (BlockPos::new(10, 65, 21), BlockPos::new(14, 70, 27)));

        let nbt = d.to_nbt();
        let restored = TestInstanceData::from_nbt(Some(&nbt));
        assert_eq!(restored, d);

        let pkt = encode_status_packet(&Text::plain("ok"), Some((5, 4, 3)));
        assert!(!pkt.is_empty());
    }
}
