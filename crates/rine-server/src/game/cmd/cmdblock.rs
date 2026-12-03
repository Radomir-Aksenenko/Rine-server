//! Command blocks (impulse / chain / repeat): block entity state, the GUI
//! (`ServerPlayer.openCommandBlock`, `handleSetCommandBlock`) and
//! execution (`BaseCommandBlock`, `CommandBlockEntity`, `CommandBlock`).
//!
//! The chunk's block entity NBT is the single source of truth (so /data,
//! /clone and saving see the same state); parsed commands are cached by
//! the command parse cache, so repeating blocks never re-parse.
//! Power and scheduled ticks go through the redstone engine: its
//! `neighborChanged` hook updates `powered`, block ticks share LevelTicks
//! with every other block, so nothing is polled per tick.

use crate::game::Game;
use ahash::AHashSet;
use rine_protocol::buf::BlockPos;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_world::{ChunkPos, DimensionId};

const KINDS: [&str; 3] = ["command_block", "chain_command_block", "repeating_command_block"];

/// `CommandBlockEntity.Mode`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Sequence,
    Auto,
    Redstone,
}

#[derive(Default)]
pub struct State {
    /// Known command block positions across all dimensions (discovered on use, packet, scans).
    known: AHashSet<(DimensionId, [i32; 3])>,
    /// Dimension of the currently executing command block (used by `Output::CommandBlock` feedback).
    active_dim: Option<DimensionId>,
    /// Last activation tick per command block minecart entity id (`ACTIVATION_DELAY = 4`).
    minecart_last_act: ahash::AHashMap<i32, u64>,
}

/// Parsed block entity (`BaseCommandBlock` + `CommandBlockEntity`).
#[derive(Clone, Debug)]
pub struct Data {
    pub command: String,
    pub success_count: i32,
    pub custom_name: Option<Tag>,
    pub track_output: bool,
    pub last_output: Option<Tag>,
    pub update_last_execution: bool,
    pub last_execution: i64,
    pub powered: bool,
    pub condition_met: bool,
    pub auto: bool,
}

impl Default for Data {
    fn default() -> Self {
        Self {
            command: String::new(),
            success_count: 0,
            custom_name: None,
            track_output: true,
            last_output: None,
            update_last_execution: true,
            last_execution: -1,
            powered: false,
            condition_met: false,
            auto: false,
        }
    }
}

impl Data {
    fn load(t: &Tag) -> Data {
        let b = |k: &str, d: bool| match t.get(k) {
            Some(Tag::Byte(v)) => *v != 0,
            _ => d,
        };
        let track_output = b("TrackOutput", true);
        let update_last_execution = b("UpdateLastExecution", true);
        Data {
            command: match t.get("Command") {
                Some(Tag::String(s)) => s.clone(),
                _ => String::new(),
            },
            success_count: match t.get("SuccessCount") {
                Some(Tag::Int(v)) => *v,
                _ => 0,
            },
            custom_name: t.get("CustomName").cloned(),
            track_output,
            last_output: if track_output { t.get("LastOutput").cloned() } else { None },
            update_last_execution,
            last_execution: match (update_last_execution, t.get("LastExecution")) {
                (true, Some(Tag::Long(v))) => *v,
                _ => -1,
            },
            powered: b("powered", false),
            condition_met: b("conditionMet", false),
            auto: b("auto", false),
        }
    }

    /// `saveAdditional` (without metadata).
    fn save(&self) -> Tag {
        let mut t = Tag::compound().with("Command", Tag::String(self.command.clone())).with("SuccessCount", Tag::Int(self.success_count));
        if let Some(n) = &self.custom_name {
            t = t.with("CustomName", n.clone());
        }
        t = t.with("TrackOutput", Tag::Byte(self.track_output as i8));
        if self.track_output {
            if let Some(o) = &self.last_output {
                t = t.with("LastOutput", o.clone());
            }
        }
        t = t.with("UpdateLastExecution", Tag::Byte(self.update_last_execution as i8));
        if self.update_last_execution && self.last_execution != -1 {
            t = t.with("LastExecution", Tag::Long(self.last_execution));
        }
        t.with("powered", Tag::Byte(self.powered as i8)).with("conditionMet", Tag::Byte(self.condition_met as i8)).with("auto", Tag::Byte(self.auto as i8))
    }

    /// `getName()`: custom name or "@".
    fn name(&self) -> Text {
        match &self.custom_name {
            Some(t) => super::select::text_from_tag(t),
            None => Text::plain("@"),
        }
    }
}

struct Lut {
    /// Per state id: `0xFF` = not a command block, else `kind(0..3) | (cond << 2) | (dir << 3)`.
    state_info: Vec<u8>,
    /// Per state id: `true` for powered `minecraft:activator_rail`.
    powered_activator_rail: Vec<bool>,
    /// EntityType id for `minecraft:command_block_minecart`.
    cmd_minecart_ty: u16,
    be_type: u32,
    rule_seq_len: Option<usize>,
}

fn lut() -> &'static Lut {
    static LUT: std::sync::OnceLock<Lut> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let blocks = &d.blocks;
        let mut kind_by_blk = vec![0xFFu8; blocks.blocks.len()];
        for (k, name) in KINDS.iter().enumerate() {
            if let Some(b) = blocks.block(name) {
                kind_by_blk[b.id as usize] = k as u8;
            }
        }
        let activator_blk = blocks.block("activator_rail").map(|b| b.id);
        let mut state_info = vec![0xFFu8; blocks.states.len()];
        let mut powered_activator_rail = vec![false; blocks.states.len()];
        for (st_u, sinfo) in blocks.states.iter().enumerate() {
            let st = st_u as u16;
            if Some(sinfo.block) == activator_blk.map(|id| id as u16) && blocks.get_prop(st, "powered") == Some("true") {
                powered_activator_rail[st_u] = true;
            }
            let k = kind_by_blk[sinfo.block as usize];
            if k == 0xFF {
                continue;
            }
            let cond = (blocks.get_prop(st, "conditional") == Some("true")) as u8;
            let dir = match blocks.get_prop(st, "facing") {
                Some("down") => 0u8,
                Some("up") => 1,
                Some("north") => 2,
                Some("south") => 3,
                Some("west") => 4,
                _ => 5,
            };
            state_info[st_u] = k | (cond << 2) | (dir << 3);
        }
        let be_type = d.registries.find("minecraft:block_entity_type").and_then(|r| r.id("minecraft:command_block")).unwrap_or(0);
        let cmd_minecart_ty = d
            .entities
            .list
            .iter()
            .position(|e| e.name == "command_block_minecart")
            .map_or(u16::MAX, |i| i as u16);
        let rule_seq_len = super::rules::GameRules::index("max_command_sequence_length");
        Lut { state_info, powered_activator_rail, cmd_minecart_ty, be_type, rule_seq_len }
    })
}

#[inline]
fn block_kind_in(g: &Game, dim: DimensionId, pos: [i32; 3]) -> Option<(usize, u16)> {
    let s = g.dim_world(dim).get_block(pos[0], pos[1], pos[2]);
    let info = lut().state_info[s as usize];
    if info == 0xFF { None } else { Some(((info & 3) as usize, s)) }
}

/// Mode from the block (`CommandBlockEntity.getMode`).
#[inline]
fn mode_of(kind: usize) -> Mode {
    match kind {
        1 => Mode::Sequence,
        2 => Mode::Auto,
        _ => Mode::Redstone,
    }
}

#[inline]
fn facing(s: u16) -> [i32; 3] {
    match lut().state_info[s as usize] >> 3 {
        0 => [0, -1, 0],
        1 => [0, 1, 0],
        2 => [0, 0, -1],
        3 => [0, 0, 1],
        4 => [-1, 0, 0],
        _ => [1, 0, 0],
    }
}

#[inline]
fn is_conditional(s: u16) -> bool {
    (lut().state_info[s as usize] & 4) != 0
}

#[inline]
fn be_type_id() -> u32 {
    lut().be_type
}

#[inline]
fn max_sequence_length(g: &Game) -> i32 {
    match lut().rule_seq_len.map(|i| g.rules.get(i)) {
        Some(super::rules::Value::Int(v)) => v,
        Some(super::rules::Value::Bool(b)) => b as i32,
        None => 65536,
    }
}

/// Read the block entity in `dim` (`None` when the block is not a command block).
pub fn read_in(g: &Game, dim: DimensionId, pos: [i32; 3]) -> Option<Data> {
    block_kind_in(g, dim, pos)?;
    let slot = g.dim_world(dim).chunks.get(&ChunkPos::new(pos[0] >> 4, pos[2] >> 4))?;
    let be = slot.chunk.block_entities.iter().find(|b| b.x as i32 == pos[0] & 15 && b.z as i32 == pos[2] & 15 && b.y as i32 == pos[1]);
    Some(be.and_then(|b| b.nbt.as_ref()).map(Data::load).unwrap_or_default())
}

/// Read the block entity in Overworld (`None` when the block is not a command block).
pub fn read(g: &Game, pos: [i32; 3]) -> Option<Data> {
    read_in(g, DimensionId::Overworld, pos)
}

/// Write the block entity back in `dim` (creating it when missing).
pub fn write_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], d: &Data) {
    let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&ChunkPos::new(pos[0] >> 4, pos[2] >> 4)) else { return };
    let (lx, lz) = ((pos[0] & 15) as u8, (pos[2] & 15) as u8);
    let mut nbt = d.save();
    let ch = &mut slot.chunk;
    match ch.block_entities.iter_mut().find(|b| b.x == lx && b.z == lz && b.y as i32 == pos[1]) {
        Some(be) => {
            // keep keys we do not model (components, other data)
            if let (Some(Tag::Compound(old)), Tag::Compound(new)) = (&be.nbt, &mut nbt) {
                for (k, v) in old {
                    if !new.iter().any(|(nk, _)| nk == k) && !matches!(k.as_str(), "LastOutput" | "LastExecution" | "CustomName") {
                        new.push((k.clone(), v.clone()));
                    }
                }
            }
            be.nbt = Some(nbt);
        }
        None => ch.block_entities.push(rine_world::chunk::BlockEntity { x: lx, y: pos[1] as i16, z: lz, type_id: be_type_id(), nbt: Some(nbt) }),
    }
    ch.dirty = true;
    g.cs_cmdblock().known.insert((dim, pos));
}

/// Write the block entity back in Overworld (creating it when missing).
pub fn write(g: &mut Game, pos: [i32; 3], d: &Data) {
    write_in(g, DimensionId::Overworld, pos, d);
}

impl Game {
    fn cs_cmdblock(&mut self) -> &mut State {
        &mut self.cs.cmdblock
    }
}

fn locate_dim(g: &Game, pos: [i32; 3]) -> Option<DimensionId> {
    if let Some(d) = g.cs.cmdblock.active_dim {
        if block_kind_in(g, d, pos).is_some() {
            return Some(d);
        }
    }
    DimensionId::ALL.into_iter().find(|&d| block_kind_in(g, d, pos).is_some())
}

/// `TrackOutput` of the command block at `pos`.
pub fn tracks_output(g: &Game, pos: [i32; 3]) -> bool {
    let Some(dim) = locate_dim(g, pos) else { return true };
    read_in(g, dim, pos).is_none_or(|d| d.track_output)
}

/// `CloseableCommandBlockSource.sendSystemMessage`: `[HH:mm:ss] message`
/// as `LastOutput`.
pub fn set_last_output(g: &mut Game, pos: [i32; 3], t: &Text) {
    let Some(dim) = locate_dim(g, pos) else { return };
    let Some(mut d) = read_in(g, dim, pos) else { return };
    if !d.track_output {
        return;
    }
    let now = chrono_hms();
    d.last_output = Some(Text::plain(format!("[{now}] ")).push(t.clone()).to_nbt());
    write_in(g, dim, pos, &d);
}

/// Local wall-clock time as `HH:mm:ss`.
fn chrono_hms() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let offset = local_offset_secs();
    let t = (secs as i64 + offset).rem_euclid(86400);
    format!("{:02}:{:02}:{:02}", t / 3600, t % 3600 / 60, t % 60)
}

#[cfg(windows)]
fn local_offset_secs() -> i64 {
    #[repr(C)]
    struct Tzi {
        bias: i32,
        _rest: [u8; 168],
    }
    extern "system" {
        fn GetTimeZoneInformation(tzi: *mut Tzi) -> u32;
    }
    let mut tzi = Tzi { bias: 0, _rest: [0; 168] };
    // SAFETY: plain Win32 call filling a caller-owned struct of the
    // documented size (172 bytes); the return value 2 means daylight time.
    let r = unsafe { GetTimeZoneInformation(&mut tzi) };
    let daylight = if r == 2 { i32::from_le_bytes([tzi._rest[164], tzi._rest[165], tzi._rest[166], tzi._rest[167]]) } else { 0 };
    -((tzi.bias + daylight) as i64) * 60
}

#[cfg(not(windows))]
fn local_offset_secs() -> i64 {
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const u8,
    }
    extern "C" {
        fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
    // SAFETY: POSIX `localtime_r` writes into our caller-owned `Tm` struct.
    let ptr = unsafe { localtime_r(&secs, tm.as_mut_ptr()) };
    if ptr.is_null() {
        0
    } else {
        // SAFETY: `localtime_r` returned non-null, initializing `tm`.
        unsafe { tm.assume_init().tm_gmtoff as i64 }
    }
}

/// Read-only redstone level view for querying neighbor signals in Nether and End.
struct DimView<'a> {
    g: &'a Game,
    dim: DimensionId,
}

impl crate::game::redstone::engine::Lvl for DimView<'_> {
    fn get(&self, p: BlockPos) -> u16 {
        self.g.dim_world(self.dim).get_block(p.x, p.y, p.z)
    }
    fn loaded(&self, p: BlockPos) -> bool {
        (self.dim.min_y()..=self.dim.max_y()).contains(&p.y) && self.g.dim_world(self.dim).is_loaded(p.x, p.z)
    }
    fn raw_set(&mut self, _p: BlockPos, _st: u16) -> u16 {
        0
    }
    fn time(&self) -> u64 {
        self.g.dim_world(self.dim).rs_time
    }
    fn day_time(&self) -> i64 {
        self.g.day_time
    }
    fn sky_light(&self, _p: BlockPos) -> u8 {
        0
    }
    fn level_event(&mut self, _ev: i32, _p: BlockPos, _data: i32) {}
    fn sound(&mut self, _name: &str, _p: BlockPos, _vol: f32, _pitch: f32, _cat: i32, _skip_actor: bool) {}
    fn block_event_packet(&mut self, _p: BlockPos, _block: u16, _a: u8, _b: u8) {}
    fn drop_block(&mut self, _p: BlockPos, _st: u16) {}
    fn prime_tnt(&mut self, _p: BlockPos) {}
    fn count_entities(&self, _min: [f64; 3], _max: [f64; 3], _living_only: bool) -> usize {
        0
    }
    fn container_signal(&self, p: BlockPos, st: u16) -> Option<u8> {
        crate::game::containers::analog_signal_in(self.dim, p, st)
    }
    fn chest_viewers(&self, _p: BlockPos) -> u8 {
        0
    }
    fn rand(&mut self) -> f32 {
        0.0
    }
    fn dim(&self) -> DimensionId {
        self.dim
    }
}

/// `level.scheduleTick(pos, block, delay)`: a normal-priority block tick in
/// the dimension's redstone engine `LevelTicks`.
fn schedule_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], delay: u64) {
    let bp = BlockPos::new(pos[0], pos[1], pos[2]);
    let st = g.dim_world(dim).get_block(pos[0], pos[1], pos[2]);
    let blk = crate::game::redstone::data::block(st);
    if !crate::game::redstone::engine::has_scheduled(&g.dim_world(dim).redstone, bp, blk)
        && (dim.min_y()..=dim.max_y()).contains(&pos[1])
        && g.dim_world(dim).is_loaded(pos[0], pos[2])
    {
        let due = g.dim_world(dim).rs_time + delay;
        g.dim_world_mut(dim).redstone.schedule_at(bp, blk, due, 0);
    }
}

/// `CommandBlockEntity.markConditionMet`.
fn mark_condition_met_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], d: &mut Data) -> bool {
    d.condition_met = true;
    let Some((_, s)) = block_kind_in(g, dim, pos) else { return true };
    if is_conditional(s) {
        let f = facing(s);
        let behind = [pos[0] - f[0], pos[1] - f[1], pos[2] - f[2]];
        d.condition_met = read_in(g, dim, behind).is_some_and(|b| b.success_count > 0);
    }
    d.condition_met
}

/// `CommandBlock.setPoweredAndUpdate`.
fn set_powered_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], powered: bool) {
    let Some(mut d) = read_in(g, dim, pos) else { return };
    if d.powered == powered {
        return;
    }
    d.powered = powered;
    let Some((kind, _)) = block_kind_in(g, dim, pos) else { return };
    if powered && !d.auto && mode_of(kind) != Mode::Sequence {
        mark_condition_met_in(g, dim, pos, &mut d);
        write_in(g, dim, pos, &d);
        schedule_in(g, dim, pos, 1);
    } else {
        write_in(g, dim, pos, &d);
    }
}

/// `CommandBlockEntity.setAutomatic`.
fn set_automatic_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], d: &mut Data, auto: bool) {
    let was = d.auto;
    d.auto = auto;
    let Some((kind, _)) = block_kind_in(g, dim, pos) else { return };
    if !was && auto && !d.powered && mode_of(kind) != Mode::Sequence {
        mark_condition_met_in(g, dim, pos, d);
        write_in(g, dim, pos, d);
        schedule_in(g, dim, pos, 1);
    }
}

/// `BaseCommandBlock.performCommand`: false when it already ran this tick.
fn perform_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], d: &mut Data) -> bool {
    let now = g.tick as i64;
    if now == d.last_execution {
        return false;
    }
    if d.command.eq_ignore_ascii_case("Searge") {
        d.last_output = Some(Text::plain("#itzlipofutzli").to_nbt());
        d.success_count = 1;
        return true;
    }
    d.success_count = 0;
    // `BaseCommandBlock.performCommand` + `ServerLevel.isCommandBlockEnabled` (`GameRules.COMMAND_BLOCKS_WORK`).
    if g.shared.config.enable_command_block
        && g.rules.bool_at(super::rules::IDX_COMMAND_BLOCKS_WORK)
        && !d.command.is_empty()
    {
        d.last_output = None;
        write_in(g, dim, pos, d);
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
        let c2 = counter.clone();
        let cb: super::exec::Callback = Some(std::sync::Arc::new(move |_g: &mut Game, ok, _v| {
            if ok {
                c2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }));
        let name = d.name();
        let mut src = super::source::Source::command_block(pos, &super::render_plain(&name), name).with_callback(cb);
        src.dim = dim.key();
        let prev_dim = g.cs.cmdblock.active_dim.replace(dim);
        super::perform(g, src, &d.command);
        g.cs.cmdblock.active_dim = prev_dim;
        // re-read: the command may have changed this block (output, data)
        if let Some(cur) = read_in(g, dim, pos) {
            d.last_output = cur.last_output;
            d.command = cur.command;
            d.track_output = cur.track_output;
            d.custom_name = cur.custom_name;
        }
        d.success_count = counter.load(std::sync::atomic::Ordering::Relaxed);
    }
    d.last_execution = if d.update_last_execution { now } else { -1 };
    true
}

/// `CommandBlock.tick` (a scheduled tick).
fn tick_block_in(g: &mut Game, dim: DimensionId, pos: [i32; 3]) {
    let Some((kind, s)) = block_kind_in(g, dim, pos) else { return };
    let Some(mut d) = read_in(g, dim, pos) else { return };
    let has_command = !d.command.is_empty();
    let was_met = d.condition_met;
    match mode_of(kind) {
        Mode::Auto => {
            mark_condition_met_in(g, dim, pos, &mut d);
            if was_met {
                execute_in(g, dim, pos, s, &mut d, has_command);
            } else if is_conditional(s) {
                d.success_count = 0;
            }
            write_in(g, dim, pos, &d);
            if d.powered || d.auto {
                schedule_in(g, dim, pos, 1);
            }
        }
        Mode::Redstone => {
            if was_met {
                execute_in(g, dim, pos, s, &mut d, has_command);
            } else if is_conditional(s) {
                d.success_count = 0;
            }
            write_in(g, dim, pos, &d);
        }
        Mode::Sequence => {}
    }
}

/// `CommandBlock.execute` + `executeChain`.
fn execute_in(g: &mut Game, dim: DimensionId, pos: [i32; 3], s: u16, d: &mut Data, has_command: bool) {
    if has_command {
        perform_in(g, dim, pos, d);
    } else {
        d.success_count = 0;
    }
    write_in(g, dim, pos, d);
    let mut p = pos;
    let mut dir = facing(s);
    let max_len = max_sequence_length(g);
    let mut left = max_len;
    while left > 0 {
        left -= 1;
        p = [p[0] + dir[0], p[1] + dir[1], p[2] + dir[2]];
        let Some((1, ns)) = block_kind_in(g, dim, p) else { break };
        let Some(mut nd) = read_in(g, dim, p) else { break };
        if nd.powered || nd.auto {
            if mark_condition_met_in(g, dim, p, &mut nd) {
                let ran = perform_in(g, dim, p, &mut nd);
                write_in(g, dim, p, &nd);
                if !ran {
                    break;
                }
            } else {
                if is_conditional(ns) {
                    nd.success_count = 0;
                }
                write_in(g, dim, p, &nd);
            }
        }
        dir = facing(ns);
    }
    if left <= 0 {
        tracing::warn!("Command Block chain tried to execute more than {} steps!", max_len.max(0));
    }
}

/// `Level.hasNeighborSignal` in `dim`, from the redstone engine.
pub fn neighbor_signal_in(g: &Game, dim: DimensionId, pos: [i32; 3]) -> bool {
    let bp = BlockPos::new(pos[0], pos[1], pos[2]);
    if dim == DimensionId::Overworld {
        crate::game::redstone::has_neighbor_signal(g, bp)
    } else {
        crate::game::redstone::engine::has_neighbor_signal(&g.dim_world(dim).redstone, &DimView { g, dim }, bp)
    }
}

/// `Level.hasNeighborSignal` in Overworld, from the redstone engine.
pub fn neighbor_signal(g: &Game, pos: [i32; 3]) -> bool {
    neighbor_signal_in(g, DimensionId::Overworld, pos)
}

/// `CommandBlock.neighborChanged`.
fn hook_neighbor(g: &mut Game, pos: BlockPos, st: u16) {
    let p = [pos.x, pos.y, pos.z];
    for dim in DimensionId::ALL {
        if g.dim_world(dim).is_loaded(pos.x, pos.z) && g.dim_world(dim).get_block(pos.x, pos.y, pos.z) == st {
            let powered = neighbor_signal_in(g, dim, p);
            set_powered_in(g, dim, p, powered);
        }
    }
}

/// `CommandBlock.tick`.
fn hook_tick(g: &mut Game, pos: BlockPos, st: u16) {
    let p = [pos.x, pos.y, pos.z];
    for dim in DimensionId::ALL {
        if g.dim_world(dim).is_loaded(pos.x, pos.z) && g.dim_world(dim).get_block(pos.x, pos.y, pos.z) == st {
            tick_block_in(g, dim, p);
        }
    }
}

fn register_hooks() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let h = crate::game::redstone::BlockHooks { neighbor_changed: Some(hook_neighbor), tick: Some(hook_tick) };
        for k in KINDS {
            crate::game::redstone::register_hooks(k, h);
        }
    });
}

/// Per-tick work: a periodic scan of loaded chunks for command blocks and
/// ticking command block minecarts on powered activator rails (`ACTIVATE_TICK_INTERVAL = 4`).
pub fn tick(g: &mut Game) {
    register_hooks();
    if g.tick % 20 == 0 {
        scan(g);
    }
    tick_minecarts(g);
}

/// Find command blocks in loaded chunks across all dimensions; restart automatic / powered
/// ones found for the first time (their saved block ticks).
fn scan(g: &mut Game) {
    let ty = be_type_id();
    let mut found: Vec<(DimensionId, [i32; 3])> = Vec::new();
    for dim in DimensionId::ALL {
        for (cp, slot) in g.dim_world(dim).chunks.iter() {
            if slot.chunk.block_entities.is_empty() {
                continue;
            }
            for be in &slot.chunk.block_entities {
                if be.type_id == ty {
                    let pos = [cp.x * 16 + be.x as i32, be.y as i32, cp.z * 16 + be.z as i32];
                    if !g.cs.cmdblock.known.contains(&(dim, pos)) {
                        found.push((dim, pos));
                    }
                }
            }
        }
    }
    for (dim, pos) in found {
        let Some((kind, _)) = block_kind_in(g, dim, pos) else { continue };
        g.cs.cmdblock.known.insert((dim, pos));
        if let Some(d) = read_in(g, dim, pos) {
            if (d.auto || d.powered) && mode_of(kind) != Mode::Sequence {
                schedule_in(g, dim, pos, 1);
            }
        }
    }
}

/// `CommandBlock.useWithoutItem`: op in creative opens the editor.
/// Returns true when the click was handled.
pub fn on_use(g: &mut Game, slot: usize, pos: BlockPos) -> bool {
    let Some((dim, name, gm)) = g.players.get(slot).and_then(|p| p.as_ref()).map(|p| (p.dim, p.name.clone(), p.gamemode)) else {
        return false;
    };
    let p3 = [pos.x, pos.y, pos.z];
    if block_kind_in(g, dim, p3).is_none() {
        return false;
    }
    let level = g.op_level_of(&name);
    if gm != 1 || level < 2 {
        return false;
    }
    let d = read_in(g, dim, p3).unwrap_or_default();
    write_in(g, dim, p3, &d);
    let nbt = d.save();
    let pkt = rine_protocol::frame::packet(rine_protocol::ids::play::C_BLOCK_ENTITY_DATA, |b| {
        use rine_protocol::buf::Writer;
        b.w_i64(pos.pack());
        b.w_varint(be_type_id() as i32);
        nbt.write_network(b);
    });
    if let Some(p) = g.player(slot) {
        p.send(pkt);
    }
    true
}

/// `ServerGamePacketListenerImpl.handleSetCommandBlock`.
pub fn handle_set(g: &mut Game, slot: usize, pos: BlockPos, command: &str, mode: i32, flags: u8) {
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
    let (dim, name, gm) = (p.dim, p.name.clone(), p.gamemode);
    if !g.shared.config.enable_command_block {
        if let Some(p) = g.player(slot) {
            p.msg(&Text::key("advMode.notEnabled"));
        }
        return;
    }
    if gm != 1 || g.op_level_of(&name) < 2 {
        if let Some(p) = g.player(slot) {
            p.msg(&Text::key("advMode.notAllowed"));
        }
        return;
    }
    let p3 = [pos.x, pos.y, pos.z];
    let Some((kind, s)) = block_kind_in(g, dim, p3) else { return };
    let mut d = read_in(g, dim, p3).unwrap_or_default();
    let old_mode = mode_of(kind);
    let new_mode = match mode {
        0 => Mode::Sequence,
        1 => Mode::Auto,
        _ => Mode::Redstone,
    };
    let (track, conditional, automatic) = (flags & 1 != 0, flags & 2 != 0, flags & 4 != 0);
    let blocks = &rine_data::get().blocks;
    let target = match new_mode {
        Mode::Sequence => "minecraft:chain_command_block",
        Mode::Auto => "minecraft:repeating_command_block",
        Mode::Redstone => "minecraft:command_block",
    };
    let face = blocks.get_prop(s, "facing").unwrap_or("north").to_string();
    let short = target.trim_start_matches("minecraft:");
    let mut ns = blocks.block(target).or_else(|| blocks.block(short)).map(|b| b.default_state as u16).unwrap_or(s);
    if let Some(v) = blocks.with_prop(ns, "facing", &face) {
        ns = v;
    }
    if let Some(v) = blocks.with_prop(ns, "conditional", if conditional { "true" } else { "false" }) {
        ns = v;
    }
    if ns != s {
        g.dim_world_mut(dim).set_block(pos, ns);
    }
    d.command = command.to_string();
    d.track_output = track;
    if !track {
        d.last_output = None;
    }
    write_in(g, dim, p3, &d);
    set_automatic_in(g, dim, p3, &mut d, automatic);
    if old_mode != new_mode && d.auto {
        // `onModeSwitch`
        d.auto = false;
        set_automatic_in(g, dim, p3, &mut d, true);
    }
    write_in(g, dim, p3, &d);
    if !command.is_empty() {
        if let Some(p) = g.player(slot) {
            p.msg(&Text::tr("advMode.setCommand.success", vec![Text::plain(command)]));
        }
    }
}

// ---------------------------------------------------------------------------
// MinecartCommandBlock (`command_block_minecart`)
// ---------------------------------------------------------------------------

const MINECART_ACTIVATION_DELAY: u64 = 4;

fn read_minecart(g: &Game, eid: i32) -> Data {
    g.ent_meta
        .get(&eid)
        .and_then(|m| m.extra.as_ref())
        .map(Data::load)
        .unwrap_or_default()
}

fn write_minecart(g: &mut Game, eid: i32, d: &Data) {
    let meta = g.ent_meta.entry(eid).or_default();
    let mut tag = meta.extra.take().unwrap_or_else(Tag::compound);
    if !matches!(tag, Tag::Compound(_)) {
        tag = Tag::compound();
    }
    tag.put("Command", Tag::String(d.command.clone()));
    tag.put("SuccessCount", Tag::Int(d.success_count));
    tag.put("TrackOutput", Tag::Byte(d.track_output as i8));
    tag.put("UpdateLastExecution", Tag::Byte(d.update_last_execution as i8));
    if d.track_output {
        if let Some(o) = &d.last_output {
            tag.put("LastOutput", o.clone());
        }
    } else if let Tag::Compound(entries) = &mut tag {
        entries.retain(|(k, _)| k != "LastOutput");
    }
    if d.update_last_execution && d.last_execution != -1 {
        tag.put("LastExecution", Tag::Long(d.last_execution));
    }
    meta.extra = Some(tag);
}

/// `TrackOutput` of a `command_block_minecart`.
pub fn minecart_tracks_output(g: &Game, eid: i32) -> bool {
    read_minecart(g, eid).track_output
}

/// Updates `LastOutput` on a `command_block_minecart` and syncs entity metadata.
pub fn set_minecart_last_output(g: &mut Game, eid: i32, t: &Text) {
    let mut d = read_minecart(g, eid);
    if !d.track_output {
        return;
    }
    let now = chrono_hms();
    d.last_output = Some(Text::plain(format!("[{now}] ")).push(t.clone()).to_nbt());
    write_minecart(g, eid, &d);
    sync_minecart_metadata(g, eid, &d);
}

/// Sends `C_SET_ENTITY_DATA` for `MinecartCommandBlock` (`DATA_ID_COMMAND_NAME = 13`,
/// `DATA_ID_LAST_OUTPUT = 14`) so clients see the current command and output in the GUI.
pub fn sync_minecart_metadata(g: &mut Game, eid: i32, d: &Data) {
    let last_out = d
        .last_output
        .as_ref()
        .map(super::select::text_from_tag)
        .unwrap_or_else(Text::empty);
    let pkt = rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_ENTITY_DATA, |b| {
        use rine_protocol::buf::Writer;
        b.w_varint(eid);
        // 13: DATA_ID_COMMAND_NAME (EntityDataSerializers.STRING = 4)
        b.w_u8(13);
        b.w_varint(4);
        b.w_str(&d.command);
        // 14: DATA_ID_LAST_OUTPUT (EntityDataSerializers.COMPONENT = 5)
        b.w_u8(14);
        b.w_varint(5);
        last_out.to_nbt().write_network(b);
        b.w_u8(0xFF);
    });
    g.broadcast.push(crate::out::frame(pkt));
}

/// `MinecartCommandBlock.activateMinecart`: runs the cart's command on a powered
/// activator rail with Vanilla's 4-tick cooldown (`ACTIVATION_DELAY = 4`).
pub fn activate_minecart(g: &mut Game, eid: i32) {
    let last = g.cs.cmdblock.minecart_last_act.get(&eid).copied().unwrap_or(0);
    if last > 0 && g.tick.saturating_sub(last) < MINECART_ACTIVATION_DELAY {
        return;
    }
    let Some((pos, rot, dim)) = g.entities.get(eid).filter(|e| !e.removed).map(|e| (e.pos, [e.rot[1], e.rot[0]], e.dim)) else {
        return;
    };
    g.cs.cmdblock.minecart_last_act.insert(eid, g.tick);
    let mut d = read_minecart(g, eid);
    let now = g.tick as i64;
    if now == d.last_execution {
        return;
    }
    if d.command.eq_ignore_ascii_case("Searge") {
        d.last_output = Some(Text::plain("#itzlipofutzli").to_nbt());
        d.success_count = 1;
        write_minecart(g, eid, &d);
        sync_minecart_metadata(g, eid, &d);
        return;
    }
    d.success_count = 0;
    if g.shared.config.enable_command_block
        && g.rules.bool_at(super::rules::IDX_COMMAND_BLOCKS_WORK)
        && !d.command.is_empty()
    {
        d.last_output = None;
        write_minecart(g, eid, &d);
        let counter = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
        let c2 = counter.clone();
        let cb: super::exec::Callback = Some(std::sync::Arc::new(move |_g: &mut Game, ok, _v| {
            if ok {
                c2.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }));
        let name = g
            .ent_meta
            .get(&eid)
            .and_then(|m| m.custom_name.clone())
            .unwrap_or_else(|| d.name());
        let src = super::source::Source::command_minecart(eid, pos, rot, dim.key(), &super::render_plain(&name), name).with_callback(cb);
        super::perform(g, src, &d.command);
        let cur = read_minecart(g, eid);
        d.last_output = cur.last_output;
        d.command = cur.command;
        d.track_output = cur.track_output;
        d.success_count = counter.load(std::sync::atomic::Ordering::Relaxed);
    }
    d.last_execution = if d.update_last_execution { now } else { -1 };
    write_minecart(g, eid, &d);
    sync_minecart_metadata(g, eid, &d);
}

/// Scans live `command_block_minecart` entities sitting on a powered `activator_rail`.
pub fn tick_minecarts(g: &mut Game) {
    let l = lut();
    if l.cmd_minecart_ty == u16::MAX {
        return;
    }
    let mut to_activate: Vec<i32> = Vec::new();
    for e in &g.entities.list {
        if e.removed || e.ty != l.cmd_minecart_ty {
            continue;
        }
        let bx = e.pos[0].floor() as i32;
        let by = e.pos[1].floor() as i32;
        let bz = e.pos[2].floor() as i32;
        let st = g.dim_world(e.dim).get_block(bx, by, bz);
        if l.powered_activator_rail.get(st as usize).copied().unwrap_or(false) {
            to_activate.push(e.eid);
        }
    }
    for eid in to_activate {
        activate_minecart(g, eid);
    }
}

/// `MinecartCommandBlock.interact`: sends synced metadata so client opens minecart editor.
pub fn interact_minecart(g: &mut Game, slot: usize, eid: i32) -> bool {
    let l = lut();
    if g.entities.get(eid).is_none_or(|e| e.removed || e.ty != l.cmd_minecart_ty) {
        return false;
    }
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return false };
    if p.gamemode != 1 || g.op_level_of(&p.name) < 2 {
        return false;
    }
    let d = read_minecart(g, eid);
    sync_minecart_metadata(g, eid, &d);
    true
}

/// `ServerGamePacketListenerImpl.handleSetCommandMinecart` (`S_SET_COMMAND_MINECART`).
pub fn handle_set_minecart(g: &mut Game, slot: usize, eid: i32, command: &str, track_output: bool) {
    let Some(p) = g.players.get(slot).and_then(|p| p.as_ref()) else { return };
    let (name, gm) = (p.name.clone(), p.gamemode);
    if !g.shared.config.enable_command_block {
        if let Some(p) = g.player(slot) {
            p.msg(&Text::key("advMode.notEnabled"));
        }
        return;
    }
    if gm != 1 || g.op_level_of(&name) < 2 {
        if let Some(p) = g.player(slot) {
            p.msg(&Text::key("advMode.notAllowed"));
        }
        return;
    }
    let l = lut();
    if g.entities.get(eid).is_none_or(|e| e.removed || e.ty != l.cmd_minecart_ty) {
        return;
    }
    let mut d = read_minecart(g, eid);
    d.command = command.to_string();
    d.track_output = track_output;
    if !track_output {
        d.last_output = None;
    }
    write_minecart(g, eid, &d);
    sync_minecart_metadata(g, eid, &d);
    if !command.is_empty() {
        if let Some(p) = g.player(slot) {
            p.msg(&Text::tr("advMode.setCommand.success", vec![Text::plain(command)]));
        }
    }
}
