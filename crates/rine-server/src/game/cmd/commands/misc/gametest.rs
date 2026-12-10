//! /test (`TestCommand`, `net.minecraft.gametest.framework.*`), `TestBlock`,
//! and `TestInstanceBlock` runtime.
//!
//! Supports built-in (`minecraft:always_pass`), `/test create`-created, and
//! datapack (`data/<ns>/test_instance/*.json`) test instances, live per-tick
//! execution via `tick(g)`, and `S_SET_TEST_BLOCK` / `S_TEST_INSTANCE_BLOCK_ACTION`
//! block-entity updates with `C_TEST_INSTANCE_BLOCK_STATUS` and
//! `C_GAME_TEST_HIGHLIGHT_POS`.

use super::{brackets, lit};
use crate::game::cmd::{Commands, Ctx, SimpleFn};
use crate::game::Game;
use crate::net::packets::{
    ParsedSetTestBlock, ParsedTestInstanceBlockAction, TestBlockMode, TestInstanceBlockAction,
    TestInstanceStatus,
};
use crate::out;
use ahash::{AHashMap, AHashSet};
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::{click_copy, click_suggest, hover_text, Text};
use rine_protocol::BlockPos;
use rine_world::DimensionId;

/// Largest test structure side (`TestCommand.createNewStructure`).
const MAX_SIZE: i32 = 48;
const TEST_NEARBY_RADIUS: i32 = 15;
const TEST_FULL_RADIUS: i32 = 250;
const MAX_CLEAR_RADIUS: i32 = 1024;

#[derive(Clone, Debug)]
pub struct TestInstanceDef {
    pub id: String,
    pub environment: String,
    pub structure: String,
    pub max_ticks: i32,
    pub setup_ticks: i32,
    pub required: bool,
    pub rotation: u8,
}

impl Default for TestInstanceDef {
    fn default() -> Self {
        Self {
            id: "minecraft:always_pass".to_string(),
            environment: "minecraft:default".to_string(),
            structure: "minecraft:empty".to_string(),
            max_ticks: 100,
            setup_ticks: 0,
            required: true,
            rotation: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct TestInstanceBlockRecord {
    pub dim: DimensionId,
    pub pos: [i32; 3],
    pub test: Option<String>,
    pub size: [i32; 3],
    pub rotation: u8,
    pub ignore_entities: bool,
    pub status: TestInstanceStatus,
    pub error_message: Option<String>,
}

impl TestInstanceBlockRecord {
    /// Vanilla `TestInstanceBlockEntity.STRUCTURE_OFFSET = (0, 1, 1)`.
    #[inline]
    pub fn structure_pos(&self) -> [i32; 3] {
        [self.pos[0], self.pos[1] + 1, self.pos[2] + 1]
    }

    pub fn contains_block(&self, p: [i32; 3]) -> bool {
        let lo = self.structure_pos();
        let (sx, sy, sz) = self.transformed_size();
        p[0] >= lo[0]
            && p[0] < lo[0] + sx.max(1)
            && p[1] >= lo[1]
            && p[1] < lo[1] + sy.max(1)
            && p[2] >= lo[2]
            && p[2] < lo[2] + sz.max(1)
    }

    #[inline]
    pub fn transformed_size(&self) -> (i32, i32, i32) {
        if self.rotation == 1 || self.rotation == 3 {
            (self.size[2], self.size[1], self.size[0])
        } else {
            (self.size[0], self.size[1], self.size[2])
        }
    }
}

#[derive(Clone, Debug)]
pub struct TestBlockRecord {
    pub dim: DimensionId,
    pub pos: [i32; 3],
    pub mode: TestBlockMode,
    pub message: String,
    pub triggered: bool,
}

#[derive(Clone, Debug)]
pub struct ActiveTestRun {
    pub test_id: String,
    pub dim: DimensionId,
    pub block_pos: [i32; 3],
    pub elapsed_ticks: i32,
    pub max_ticks: i32,
    pub required: bool,
}

#[derive(Default)]
pub struct State {
    pub instances: AHashMap<String, TestInstanceDef>,
    pub instance_blocks: AHashMap<(DimensionId, [i32; 3]), TestInstanceBlockRecord>,
    pub test_blocks: AHashMap<(DimensionId, [i32; 3]), TestBlockRecord>,
    pub active_runs: Vec<ActiveTestRun>,
    pub failed_tests: AHashSet<String>,
    pub passed_count: u32,
    pub failed_count: u32,
}

impl State {
    pub fn ensure_builtins(&mut self) {
        if !self.instances.contains_key("minecraft:always_pass") {
            self.instances.insert("minecraft:always_pass".to_string(), TestInstanceDef::default());
        }
    }

    pub fn all_instance_ids(&self, g: &Game) -> Vec<String> {
        let mut ids: AHashSet<String> = self.instances.keys().cloned().collect();
        ids.insert("minecraft:always_pass".to_string());
        if let Some(map) = g.cs.datapack.dynamic_registries.get("minecraft:test_instance") {
            for k in map.keys() {
                ids.insert(k.clone());
            }
        }
        let mut v: Vec<String> = ids.into_iter().collect();
        v.sort_unstable();
        v
    }
}

pub fn register(c: &mut Commands) {
    let paths: Vec<&'static str> = c
        .tree
        .nodes
        .iter()
        .filter(|n| n.executable && n.path.starts_with("test "))
        .map(|n| n.path)
        .collect();
    for p in paths {
        if let Some(f) = handler(p) {
            c.exec(p, f);
        }
    }
}

fn handler(path: &str) -> Option<SimpleFn> {
    let word = path.split(' ').nth(1)?;
    let f: SimpleFn = match word {
        "run" => run_selected,
        "runmultiple" => run_multiple,
        "runthese" => run_these,
        "runclosest" => run_closest,
        "runthat" => run_that,
        "runfailed" => run_failed,
        "resetclosest" => reset_closest,
        "resetthese" => reset_these,
        "resetthat" => reset_that,
        "clearthat" => clear_that,
        "clearthese" => clear_these,
        "clearall" => clear_all,
        "stop" => stop,
        "pos" => pos,
        "verify" => verify,
        "locate" => locate,
        "create" => create,
        _ => return None,
    };
    Some(f)
}

fn wildcard_match(text: &str, pat: &str) -> bool {
    let (t, p) = (text.as_bytes(), pat.as_bytes());
    let (mut ti, mut pi) = (0usize, 0usize);
    let mut star: Option<usize> = None;
    let mut star_t = 0usize;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star = Some(pi);
            star_t = ti;
            pi += 1;
        } else if let Some(sp) = star {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn lookup_def(g: &Game, id: &str) -> Option<TestInstanceDef> {
    if let Some(def) = g.cs.gametest.instances.get(id) {
        return Some(def.clone());
    }
    if id == "minecraft:always_pass" {
        return Some(TestInstanceDef::default());
    }
    if let Some(val) = g
        .cs
        .datapack
        .dynamic_registries
        .get("minecraft:test_instance")
        .and_then(|m| m.get(id))
    {
        return Some(TestInstanceDef {
            id: id.to_string(),
            environment: val
                .get("environment")
                .and_then(|v| v.as_str())
                .unwrap_or("minecraft:default")
                .to_string(),
            structure: val
                .get("structure")
                .and_then(|v| v.as_str())
                .unwrap_or(id)
                .to_string(),
            max_ticks: val.get_int_or("max_ticks", 100),
            setup_ticks: val.get_int_or("setup_ticks", 0),
            required: val.get_bool_or("required", true),
            rotation: 0,
        });
    }
    None
}

fn resolve_selector_ids(g: &mut Game, pattern: &str) -> Vec<String> {
    g.cs.gametest.ensure_builtins();
    let all = g.cs.gametest.all_instance_ids(g);
    let norm = if pattern.contains(':') { pattern.to_string() } else { format!("minecraft:{pattern}") };
    all.into_iter().filter(|id| wildcard_match(id, &norm)).collect()
}

fn dist_sq_3d(a: [i32; 3], b: [i32; 3]) -> i64 {
    let dx = (a[0] - b[0]) as i64;
    let dy = (a[1] - b[1]) as i64;
    let dz = (a[2] - b[2]) as i64;
    dx * dx + dy * dy + dz * dz
}

fn src_block_pos(x: &Ctx) -> [i32; 3] {
    [
        x.src.pos[0].floor() as i32,
        x.src.pos[1].floor() as i32,
        x.src.pos[2].floor() as i32,
    ]
}

fn find_blocks_within(g: &Game, dim: DimensionId, center: [i32; 3], radius: i32) -> Vec<(DimensionId, [i32; 3])> {
    let r2 = (radius as i64) * (radius as i64);
    let mut found: Vec<((DimensionId, [i32; 3]), i64)> = g
        .cs
        .gametest
        .instance_blocks
        .values()
        .filter(|b| b.dim == dim)
        .filter_map(|b| {
            let d = dist_sq_3d(b.pos, center);
            (d <= r2).then_some(((b.dim, b.pos), d))
        })
        .collect();
    found.sort_by_key(|(_, d)| *d);
    found.into_iter().map(|(k, _)| k).collect()
}

fn find_looked_at_block(x: &Ctx) -> Option<(DimensionId, [i32; 3])> {
    let dim = x.src.dim_id();
    let pitch = (x.src.rot[0] as f64).to_radians();
    let yaw = (x.src.rot[1] as f64).to_radians();
    let dx = -yaw.sin() * pitch.cos();
    let dy = -pitch.sin();
    let dz = yaw.cos() * pitch.cos();
    let eye = [x.src.pos[0], x.src.pos[1] + 1.62, x.src.pos[2]];
    for step in 1..=250 {
        let t = step as f64 * 0.5;
        let p = [
            (eye[0] + dx * t).floor() as i32,
            (eye[1] + dy * t).floor() as i32,
            (eye[2] + dz * t).floor() as i32,
        ];
        if x.g.cs.gametest.instance_blocks.contains_key(&(dim, p)) {
            return Some((dim, p));
        }
    }
    find_blocks_within(x.g, dim, src_block_pos(x), TEST_NEARBY_RADIUS).into_iter().next()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum RunOutcome {
    Passed,
    Failed(String),
    Running,
}

/// Polls placed `TestBlock`s (both tracked `test_blocks` records and live chunk `test_block`
/// block entities) inside `rec`'s structure bounding box for triggered/powered `Accept`/`Fail`.
fn poll_test_blocks_in_bounds(g: &Game, rec: &TestInstanceBlockRecord, test_id: &str) -> (bool, Option<String>) {
    use crate::game::blocks::test_block::{self, TestBlockData, TestBlockMode as BlkMode};
    let mut accepted = false;
    let mut fail_msg: Option<String> = None;

    for tb in g.cs.gametest.test_blocks.values() {
        if tb.dim != rec.dim || !rec.contains_block(tb.pos) {
            continue;
        }
        let powered = tb.triggered || crate::game::cmd::cmdblock::neighbor_signal_in(g, tb.dim, tb.pos);
        if !powered {
            continue;
        }
        match tb.mode {
            TestBlockMode::Fail => {
                fail_msg = Some(if tb.message.is_empty() {
                    format!("Test {test_id} hit fail block at {:?}.", tb.pos)
                } else {
                    tb.message.clone()
                });
            }
            TestBlockMode::Accept => {
                accepted = true;
            }
            TestBlockMode::Start | TestBlockMode::Log => {}
        }
    }

    let lo = rec.structure_pos();
    let (sx, sy, sz) = rec.transformed_size();
    let w = g.dim_world(rec.dim);
    for dx in 0..sx.clamp(1, MAX_SIZE) {
        for dy in 0..sy.clamp(1, MAX_SIZE) {
            for dz in 0..sz.clamp(1, MAX_SIZE) {
                let p = [lo[0] + dx, lo[1] + dy, lo[2] + dz];
                let st = w.get_block(p[0], p[1], p[2]);
                let Some(fallback) = test_block::mode_of_state(st) else { continue };
                let cp = rine_world::ChunkPos::new(p[0] >> 4, p[2] >> 4);
                let bp = BlockPos::new(p[0], p[1], p[2]);
                let nbt = w
                    .chunks
                    .get(&cp)
                    .and_then(|s| crate::game::blockent::find(&s.chunk, bp))
                    .and_then(|be| be.nbt.as_ref());
                let data = TestBlockData::from_nbt(nbt, fallback);
                let active = data.is_powered() || crate::game::cmd::cmdblock::neighbor_signal_in(g, rec.dim, p);
                if !active {
                    continue;
                }
                match data.mode() {
                    BlkMode::Fail => {
                        fail_msg = Some(if data.message().is_empty() {
                            format!("Test {test_id} hit fail block at {:?}.", p)
                        } else {
                            data.message().to_string()
                        });
                    }
                    BlkMode::Accept => {
                        accepted = true;
                    }
                    BlkMode::Start | BlkMode::Log => {}
                }
            }
        }
    }

    (accepted, fail_msg)
}

/// Evaluates a single test instance block (triggers START blocks, checks immediate or defers multi-tick).
fn execute_test_block_instance(g: &mut Game, key: (DimensionId, [i32; 3]), def: &TestInstanceDef) -> RunOutcome {
    use crate::game::blocks::test_block::{self, TestBlockData, TestBlockMode as BlkMode};
    let Some(rec) = g.cs.gametest.instance_blocks.get(&key).cloned() else {
        return RunOutcome::Failed(format!("Test instance block missing for '{}'", def.id));
    };
    let mut start_positions: Vec<[i32; 3]> = Vec::new();
    let mut has_fail: Option<String> = None;
    let mut has_accept = false;
    let mut has_start = false;
    for tb in g.cs.gametest.test_blocks.values_mut() {
        if tb.dim == rec.dim && rec.contains_block(tb.pos) {
            match tb.mode {
                TestBlockMode::Start => {
                    tb.triggered = true;
                    has_start = true;
                    start_positions.push(tb.pos);
                }
                TestBlockMode::Accept => {
                    tb.triggered = false;
                    has_accept = true;
                }
                TestBlockMode::Fail => {
                    tb.triggered = false;
                    has_fail = Some(if tb.message.is_empty() {
                        format!("Test {} hit fail block at {:?}.", def.id, tb.pos)
                    } else {
                        tb.message.clone()
                    });
                }
                TestBlockMode::Log => {
                    tracing::info!("gametest [{}] log: {}", def.id, tb.message);
                }
            }
        }
    }
    // Also discover placed `test_block` blocks inside the structure bounding box.
    let lo = rec.structure_pos();
    let (sx, sy, sz) = rec.transformed_size();
    {
        let w = g.dim_world(rec.dim);
        for dx in 0..sx.clamp(1, MAX_SIZE) {
            for dy in 0..sy.clamp(1, MAX_SIZE) {
                for dz in 0..sz.clamp(1, MAX_SIZE) {
                    let p = [lo[0] + dx, lo[1] + dy, lo[2] + dz];
                    let st = w.get_block(p[0], p[1], p[2]);
                    let Some(fallback) = test_block::mode_of_state(st) else { continue };
                    let cp = rine_world::ChunkPos::new(p[0] >> 4, p[2] >> 4);
                    let bp = BlockPos::new(p[0], p[1], p[2]);
                    let nbt = w
                        .chunks
                        .get(&cp)
                        .and_then(|s| crate::game::blockent::find(&s.chunk, bp))
                        .and_then(|be| be.nbt.as_ref());
                    let data = TestBlockData::from_nbt(nbt, fallback);
                    if data.mode() == BlkMode::Start {
                        has_start = true;
                        if !start_positions.contains(&p) {
                            start_positions.push(p);
                        }
                    }
                }
            }
        }
    }
    // Trigger START blocks in the live redstone engine so multi-tick circuits start pulsing.
    for p in start_positions {
        crate::game::redstone::trigger_test_block(g, rec.dim, BlockPos::new(p[0], p[1], p[2]));
    }
    if !has_start {
        if let Some(err) = has_fail {
            if let Some(b) = g.cs.gametest.instance_blocks.get_mut(&key) {
                b.status = TestInstanceStatus::Finished;
                b.error_message = Some(err.clone());
            }
            return RunOutcome::Failed(err);
        }
        if has_accept || def.id == "minecraft:always_pass" || g.cs.gametest.test_blocks.values().all(|tb| !(tb.dim == rec.dim && rec.contains_block(tb.pos))) {
            if let Some(b) = g.cs.gametest.instance_blocks.get_mut(&key) {
                b.status = TestInstanceStatus::Finished;
                b.error_message = None;
            }
            return RunOutcome::Passed;
        }
    }
    if def.id == "minecraft:always_pass" {
        if let Some(b) = g.cs.gametest.instance_blocks.get_mut(&key) {
            b.status = TestInstanceStatus::Finished;
            b.error_message = None;
        }
        return RunOutcome::Passed;
    }
    let (polled_accept, polled_fail) = poll_test_blocks_in_bounds(g, &rec, &def.id);
    if let Some(err) = polled_fail {
        if let Some(b) = g.cs.gametest.instance_blocks.get_mut(&key) {
            b.status = TestInstanceStatus::Finished;
            b.error_message = Some(err.clone());
        }
        return RunOutcome::Failed(err);
    }
    if polled_accept {
        if let Some(b) = g.cs.gametest.instance_blocks.get_mut(&key) {
            b.status = TestInstanceStatus::Finished;
            b.error_message = None;
        }
        return RunOutcome::Passed;
    }
    // Deferred multi-tick run
    if let Some(b) = g.cs.gametest.instance_blocks.get_mut(&key) {
        b.status = TestInstanceStatus::Running;
        b.error_message = None;
    }
    g.cs.gametest.active_runs.push(ActiveTestRun {
        test_id: def.id.clone(),
        dim: rec.dim,
        block_pos: rec.pos,
        elapsed_ticks: 0,
        max_ticks: def.max_ticks.max(1),
        required: def.required,
    });
    RunOutcome::Running
}

/// Evaluates a test without a pre-placed `test_instance_block` by resolving and inspecting its structure.
fn evaluate_unplaced_test(g: &Game, def: &TestInstanceDef) -> RunOutcome {
    if def.id == "minecraft:always_pass" {
        return RunOutcome::Passed;
    }
    let Some(tpl) = crate::game::structures::resolve_template(g.world_dir(), &def.structure) else {
        return RunOutcome::Failed(format!("Missing test structure '{}' for test '{}'", def.structure, def.id));
    };
    let mut has_accept = false;
    let mut fail_msg: Option<String> = None;
    if let Some(palette) = tpl.palettes.first() {
        for blk in &palette.blocks {
            if let Some(nbt) = blk.nbt.as_deref() {
                if nbt.get_str("id").is_some_and(|id| id == "minecraft:test_block" || id == "test_block") {
                    match nbt.get_str("mode").unwrap_or("") {
                        "fail" => {
                            let msg = nbt.get_str("message").unwrap_or("");
                            fail_msg = Some(if msg.is_empty() {
                                format!("Test {} structure contains fail block.", def.id)
                            } else {
                                msg.to_string()
                            });
                        }
                        "accept" => has_accept = true,
                        _ => {}
                    }
                }
            }
        }
    }
    if let Some(err) = fail_msg {
        return RunOutcome::Failed(err);
    }
    if has_accept {
        RunOutcome::Passed
    } else {
        RunOutcome::Failed(format!(
            "Test '{}' has no placed test_instance_block and structure '{}' has no ACCEPT block",
            def.id, def.structure
        ))
    }
}

fn broadcast_status(g: &mut Game, msg: &Text, size: Option<[i32; 3]>) {
    let pkt = out::frame(out::test_instance_block_status(msg, size));
    for p in g.players.iter_mut().flatten() {
        p.send_frame(pkt.clone());
    }
}

fn run_batch(x: &mut Ctx, targets: Vec<(Option<(DimensionId, [i32; 3])>, TestInstanceDef)>) -> CmdResult<i32> {
    x.g.cs.gametest.active_runs.clear();
    if targets.is_empty() {
        x.success(Text::key("commands.test.no_tests"), false);
        return Ok(0);
    }
    x.g.cs.gametest.failed_tests.clear();
    let total = targets.len() as i32;
    x.success(Text::tr("commands.test.run.running", vec![lit(total)]), false);

    let mut failed_required = 0i32;
    let mut failed_optional = 0i32;
    for (maybe_key, def) in targets {
        let outcome = match maybe_key {
            Some(k) => execute_test_block_instance(x.g, k, &def),
            None => evaluate_unplaced_test(x.g, &def),
        };
        match outcome {
            RunOutcome::Passed => {
                x.g.cs.gametest.passed_count += 1;
            }
            RunOutcome::Failed(_err) => {
                x.g.cs.gametest.failed_count += 1;
                x.g.cs.gametest.failed_tests.insert(def.id.clone());
                if def.required {
                    failed_required += 1;
                } else {
                    failed_optional += 1;
                }
            }
            RunOutcome::Running => {}
        }
    }

    if x.g.cs.gametest.active_runs.is_empty() {
        x.success(Text::tr("commands.test.summary", vec![lit(total)]).color("white"), true);
        if failed_required > 0 {
            x.failure(Text::tr("commands.test.summary.failed", vec![lit(failed_required)]));
        } else {
            x.success(Text::key("commands.test.summary.all_required_passed").color("green"), true);
        }
        if failed_optional > 0 {
            x.system(Text::tr("commands.test.summary.optional_failed", vec![lit(failed_optional)]));
        }
    }
    Ok(1)
}

fn run_selected(x: &mut Ctx) -> CmdResult<i32> {
    let sel = x.id("tests")?.to_string();
    let ids = resolve_selector_ids(x.g, &sel);
    let mut targets = Vec::new();
    for id in ids {
        if let Some(def) = lookup_def(x.g, &id) {
            let block_key = x
                .g
                .cs
                .gametest
                .instance_blocks
                .values()
                .find(|b| b.test.as_deref() == Some(id.as_str()))
                .map(|b| (b.dim, b.pos));
            targets.push((block_key, def));
        }
    }
    run_batch(x, targets)
}

fn run_multiple(x: &mut Ctx) -> CmdResult<i32> {
    let sel = x.id("tests")?.to_string();
    let amount = if x.has("amount") { x.int("amount")?.clamp(1, 100) } else { 1 };
    let ids = resolve_selector_ids(x.g, &sel);
    let mut targets = Vec::new();
    for id in ids {
        if let Some(def) = lookup_def(x.g, &id) {
            for _ in 0..amount {
                targets.push((None, def.clone()));
            }
        }
    }
    run_batch(x, targets)
}

fn run_from_blocks(x: &mut Ctx, keys: Vec<(DimensionId, [i32; 3])>) -> CmdResult<i32> {
    let mut targets = Vec::new();
    for k in keys {
        if let Some(rec) = x.g.cs.gametest.instance_blocks.get(&k).cloned() {
            if let Some(tid) = rec.test {
                if let Some(def) = lookup_def(x.g, &tid) {
                    targets.push((Some(k), def));
                } else {
                    x.failure(Text::tr("commands.test.error.non_existant_test", vec![Text::plain(tid)]));
                }
            }
        }
    }
    run_batch(x, targets)
}

fn run_these(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_blocks_within(x.g, x.src.dim_id(), src_block_pos(x), TEST_NEARBY_RADIUS);
    run_from_blocks(x, keys)
}

fn run_closest(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_blocks_within(x.g, x.src.dim_id(), src_block_pos(x), TEST_FULL_RADIUS)
        .into_iter()
        .take(1)
        .collect();
    run_from_blocks(x, keys)
}

fn run_that(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_looked_at_block(x).into_iter().collect();
    run_from_blocks(x, keys)
}

fn run_failed(x: &mut Ctx) -> CmdResult<i32> {
    let only_req = x.has("onlyRequiredTests") && x.bool("onlyRequiredTests")?;
    let failed: Vec<String> = x.g.cs.gametest.failed_tests.iter().cloned().collect();
    let mut targets = Vec::new();
    for id in failed {
        if let Some(def) = lookup_def(x.g, &id) {
            if !only_req || def.required {
                targets.push((None, def));
            }
        }
    }
    run_batch(x, targets)
}

fn verify(x: &mut Ctx) -> CmdResult<i32> {
    run_selected(x)
}

fn reset_blocks(x: &mut Ctx, keys: Vec<(DimensionId, [i32; 3])>) -> CmdResult<i32> {
    x.g.cs.gametest.active_runs.clear();
    if keys.is_empty() {
        return Err(CmdError::key("commands.test.clear.error.no_tests"));
    }
    let count = keys.len() as i32;
    for k in keys {
        if let Some(rec) = x.g.cs.gametest.instance_blocks.get_mut(&k) {
            rec.status = TestInstanceStatus::Cleared;
            rec.error_message = None;
            let tname = rec.test.clone().unwrap_or_else(|| "invalid".to_string());
            x.system(Text::tr("test_instance_block.reset_success", vec![Text::plain(tname)]).color("green"));
        }
    }
    x.success(Text::tr("commands.test.reset.success", vec![lit(count)]), true);
    Ok(count)
}

fn reset_closest(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_blocks_within(x.g, x.src.dim_id(), src_block_pos(x), TEST_FULL_RADIUS)
        .into_iter()
        .take(1)
        .collect();
    reset_blocks(x, keys)
}

fn reset_these(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_blocks_within(x.g, x.src.dim_id(), src_block_pos(x), TEST_NEARBY_RADIUS);
    reset_blocks(x, keys)
}

fn reset_that(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_looked_at_block(x).into_iter().collect();
    reset_blocks(x, keys)
}

fn clear_blocks(x: &mut Ctx, keys: Vec<(DimensionId, [i32; 3])>) -> CmdResult<i32> {
    x.g.cs.gametest.active_runs.clear();
    if keys.is_empty() {
        return Err(CmdError::key("commands.test.clear.error.no_tests"));
    }
    let count = keys.len() as i32;
    for k in keys {
        if let Some(rec) = x.g.cs.gametest.instance_blocks.remove(&k) {
            let lo = rec.structure_pos();
            let (sx, sy, sz) = rec.transformed_size();
            let w = x.g.dim_world_mut(rec.dim);
            w.set_block(BlockPos::new(rec.pos[0], rec.pos[1], rec.pos[2]), 0);
            for bx in lo[0]..lo[0] + sx.max(1) {
                for by in lo[1]..lo[1] + sy.max(1) {
                    for bz in lo[2]..lo[2] + sz.max(1) {
                        w.set_block(BlockPos::new(bx, by, bz), 0);
                    }
                }
            }
            x.g.cs.gametest.test_blocks.retain(|&(d, p), _| !(d == rec.dim && rec.contains_block(p)));
        }
    }
    x.success(Text::tr("commands.test.clear.success", vec![lit(count)]), true);
    Ok(count)
}

fn clear_that(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_looked_at_block(x).into_iter().collect();
    clear_blocks(x, keys)
}

fn clear_these(x: &mut Ctx) -> CmdResult<i32> {
    let keys = find_blocks_within(x.g, x.src.dim_id(), src_block_pos(x), TEST_NEARBY_RADIUS);
    clear_blocks(x, keys)
}

fn clear_all(x: &mut Ctx) -> CmdResult<i32> {
    let radius = if x.has("radius") { x.int("radius")?.clamp(0, MAX_CLEAR_RADIUS) } else { TEST_FULL_RADIUS };
    let keys = find_blocks_within(x.g, x.src.dim_id(), src_block_pos(x), radius);
    clear_blocks(x, keys)
}

fn stop(x: &mut Ctx) -> CmdResult<i32> {
    x.g.cs.gametest.active_runs.clear();
    Ok(1)
}

fn pos(x: &mut Ctx) -> CmdResult<i32> {
    let slot = x.source_player()?;
    let var_name = if x.has("var") { x.str("var")?.to_string() } else { "pos".to_string() };
    let dim = x.src.dim_id();
    let target = src_block_pos(x);
    let found = x
        .g
        .cs
        .gametest
        .instance_blocks
        .values()
        .find(|b| b.dim == dim && b.contains_block(target))
        .cloned();
    let Some(rec) = found else {
        return Err(CmdError::tr(
            "commands.test.error.no_test_containing_pos",
            vec![lit(target[0]), lit(target[1]), lit(target[2])],
        ));
    };
    let origin = rec.structure_pos();
    let rel = [target[0] - origin[0], target[1] - origin[1], target[2] - origin[2]];
    let desc = format!("{}, {}, {}", rel[0], rel[1], rel[2]);
    let test_name = rec.test.clone().unwrap_or_else(|| "invalid".to_string());
    let coords = Text::tr("commands.test.coordinates", vec![lit(rel[0]), lit(rel[1]), lit(rel[2])])
        .bold()
        .color("green")
        .on_hover(hover_text(&Text::key("commands.test.coordinates.copy")))
        .on_click(click_copy(format!("final BlockPos {var_name} = new BlockPos({desc});")));
    x.success(Text::tr("commands.test.relative_position", vec![Text::plain(test_name), coords]), false);
    if let Some(p) = x.g.player(slot) {
        p.send(out::game_test_highlight_pos(
            BlockPos::new(target[0], target[1], target[2]),
            BlockPos::new(rel[0], rel[1], rel[2]),
        ));
    }
    Ok(1)
}

fn locate(x: &mut Ctx) -> CmdResult<i32> {
    x.system(Text::key("commands.test.locate.started"));
    let pat = x.id("tests")?.to_string();
    let selected: AHashSet<String> = resolve_selector_ids(x.g, &pat).into_iter().collect();
    let src_pos = src_block_pos(x);
    let src_dim = x.src.dim_id();
    let matches: Vec<TestInstanceBlockRecord> = x
        .g
        .cs
        .gametest
        .instance_blocks
        .values()
        .filter(|b| b.test.as_ref().is_some_and(|t| selected.contains(t)))
        .cloned()
        .collect();
    if matches.is_empty() {
        return Err(CmdError::key("commands.test.error.no_test_instances"));
    }
    let count = matches.len() as i32;
    for rec in matches {
        let dist = if rec.dim == src_dim {
            let dx = (src_pos[0] - rec.pos[0]) as f64;
            let dz = (src_pos[2] - rec.pos[2]) as f64;
            ((dx * dx + dz * dz).sqrt().floor() as i32).to_string()
        } else {
            "N/A".to_string()
        };
        let dim_id = rec.dim.key();
        let tp_cmd = format!(
            "/execute in {dim_id} run tp @s {} {} {} 0 0",
            rec.pos[0],
            rec.pos[1],
            rec.pos[2] - 3
        );
        let coords = brackets(Text::tr(
            "chat.coordinates",
            vec![lit(rec.pos[0]), lit(rec.pos[1]), lit(rec.pos[2])],
        ))
        .color("green")
        .on_click(click_suggest(tp_cmd))
        .on_hover(hover_text(&Text::key("chat.coordinates.tooltip")));
        x.success(Text::tr("commands.test.locate.found", vec![coords, Text::plain(dist)]), false);
    }
    x.success(Text::tr("commands.test.locate.done", vec![lit(count)]), true);
    Ok(count)
}

/// `TestCommand.createNewStructure`: validates `<= 48`, places `test_instance_block`
/// and a bedrock floor at `structure_pos`, and registers the test instance.
fn create(x: &mut Ctx) -> CmdResult<i32> {
    let id = x.id("id")?.to_string();
    let (w, h, d) = if x.has("width") {
        let w = x.int("width")?;
        if x.has("height") {
            (w, x.int("height")?, x.int("depth")?)
        } else {
            (w, w, w)
        }
    } else {
        (5, 5, 5)
    };
    if w > MAX_SIZE || h > MAX_SIZE || d > MAX_SIZE || w <= 0 || h <= 0 || d <= 0 {
        return Err(CmdError::tr("commands.test.error.too_large", vec![lit(MAX_SIZE)]));
    }
    let dim = x.src.dim_id();
    let p = src_block_pos(x);
    let block_pos = [p[0], p[1], p[2] + 3];
    let tib_state = rine_data::get()
        .blocks
        .block("test_instance_block")
        .map(|b| b.default_state)
        .unwrap_or(0);
    let bedrock_state = rine_data::get()
        .blocks
        .block("bedrock")
        .map(|b| b.default_state)
        .unwrap_or(0);

    let world = x.g.dim_world_mut(dim);
    if tib_state != 0 {
        world.set_block(BlockPos::new(block_pos[0], block_pos[1], block_pos[2]), tib_state as u16);
    }
    let rec = TestInstanceBlockRecord {
        dim,
        pos: block_pos,
        test: Some(id.clone()),
        size: [w, h, d],
        rotation: 0,
        ignore_entities: false,
        status: TestInstanceStatus::Cleared,
        error_message: None,
    };
    let lo = rec.structure_pos();
    if bedrock_state != 0 {
        for bx in lo[0]..lo[0] + w {
            for bz in lo[2]..lo[2] + d {
                world.set_block(BlockPos::new(bx, lo[1], bz), bedrock_state as u16);
            }
        }
    }
    x.g.cs.gametest.instances.entry(id.clone()).or_insert_with(|| TestInstanceDef {
        id: id.clone(),
        structure: id.clone(),
        ..TestInstanceDef::default()
    });
    x.g.cs
        .datapack
        .dynamic_registries
        .entry("minecraft:test_instance".to_string())
        .or_default()
        .entry(id.clone())
        .or_insert_with(|| {
            use rine_protocol::nbt::Tag;
            Tag::compound()
                .with("type", Tag::String("minecraft:block_based".to_string()))
                .with("structure", Tag::String(id.clone()))
                .with("max_ticks", Tag::Int(100))
                .with("setup_ticks", Tag::Int(0))
                .with("required", Tag::Byte(1))
        });
    let overlay = x.g.cs.datapack.build_parse_overlay();
    x.g.cmds.set_dynamic_registries(overlay);
    x.g.cs.gametest.instance_blocks.insert((dim, block_pos), rec);
    x.success(Text::tr("commands.test.create.success", vec![Text::plain(id)]), true);
    Ok(1)
}

/// Per-tick GameTest runner advancement (`GameTestTicker.tick`).
pub fn tick(g: &mut Game) {
    if g.cs.gametest.active_runs.is_empty() {
        return;
    }
    let mut finished = Vec::new();
    for idx in 0..g.cs.gametest.active_runs.len() {
        let (dim, block_pos, test_id, elapsed, max_ticks) = {
            let run = &g.cs.gametest.active_runs[idx];
            (run.dim, run.block_pos, run.test_id.clone(), run.elapsed_ticks, run.max_ticks)
        };
        if let Some(rec) = g.cs.gametest.instance_blocks.get(&(dim, block_pos)).cloned() {
            let (accepted, fail_msg) = poll_test_blocks_in_bounds(g, &rec, &test_id);
            if let Some(err) = fail_msg {
                finished.push((idx, false, err));
                continue;
            }
            if accepted {
                finished.push((idx, true, format!("Test {test_id} passed in {elapsed} ticks")));
                continue;
            }
        }
        let run = &mut g.cs.gametest.active_runs[idx];
        run.elapsed_ticks += 1;
        if run.elapsed_ticks >= max_ticks {
            finished.push((idx, false, format!("Test {test_id} timed out after {max_ticks} ticks")));
        }
    }
    for (idx, passed, msg) in finished.into_iter().rev() {
        let run = g.cs.gametest.active_runs.remove(idx);
        if let Some(rec) = g.cs.gametest.instance_blocks.get_mut(&(run.dim, run.block_pos)) {
            rec.status = TestInstanceStatus::Finished;
            rec.error_message = if passed { None } else { Some(msg.clone()) };
        }
        if passed {
            g.cs.gametest.passed_count += 1;
        } else {
            g.cs.gametest.failed_count += 1;
            g.cs.gametest.failed_tests.insert(run.test_id);
        }
        broadcast_status(g, &Text::plain(msg), None);
    }
}

/// Handles `ServerboundSetTestBlockPacket` (`S_SET_TEST_BLOCK`) from a player.
pub fn handle_set_test_block(g: &mut Game, slot: usize, pkt: &ParsedSetTestBlock) {
    let Some((dim, allowed)) = g
        .players
        .get(slot)
        .and_then(|p| p.as_ref())
        .map(|p| (p.dim, p.gamemode == 1 && g.op_level_of(&p.name) >= 2))
    else {
        return;
    };
    if !allowed {
        return;
    }
    let pos = [pkt.position.x, pkt.position.y, pkt.position.z];
    g.cs.gametest.test_blocks.insert(
        (dim, pos),
        TestBlockRecord {
            dim,
            pos,
            mode: pkt.mode,
            message: pkt.message.clone(),
            triggered: false,
        },
    );
}

/// Handles `ServerboundTestInstanceBlockActionPacket` (`S_TEST_INSTANCE_BLOCK_ACTION`).
pub fn handle_test_instance_block_action(g: &mut Game, slot: usize, pkt: &ParsedTestInstanceBlockAction) {
    let Some((dim, allowed)) = g
        .players
        .get(slot)
        .and_then(|p| p.as_ref())
        .map(|p| (p.dim, p.gamemode == 1 && g.op_level_of(&p.name) >= 2))
    else {
        return;
    };
    if !allowed {
        return;
    }
    let pos = [pkt.pos.x, pkt.pos.y, pkt.pos.z];
    let key = (dim, pos);
    match pkt.action {
        TestInstanceBlockAction::Init | TestInstanceBlockAction::Set => {
            let rec = TestInstanceBlockRecord {
                dim,
                pos,
                test: pkt.data.test.clone(),
                size: pkt.data.size,
                rotation: pkt.data.rotation,
                ignore_entities: pkt.data.ignore_entities,
                status: pkt.data.status,
                error_message: pkt.data.error_message.as_ref().map(|t| format!("{t:?}")),
            };
            let size = rec.size;
            let status_txt = Text::plain(rec.test.clone().unwrap_or_default());
            g.cs.gametest.instance_blocks.insert(key, rec);
            if let Some(p) = g.player(slot) {
                p.send(out::test_instance_block_status(&status_txt, Some(size)));
            }
        }
        TestInstanceBlockAction::Query => {
            let (txt, sz) = match g.cs.gametest.instance_blocks.get(&key) {
                Some(r) => (
                    Text::plain(r.test.clone().unwrap_or_else(|| "invalid".to_string())),
                    Some(r.size),
                ),
                None => (Text::key("test_instance_block.invalid_test"), None),
            };
            if let Some(p) = g.player(slot) {
                p.send(out::test_instance_block_status(&txt, sz));
            }
        }
        TestInstanceBlockAction::Reset => {
            if let Some(rec) = g.cs.gametest.instance_blocks.get_mut(&key) {
                rec.status = TestInstanceStatus::Cleared;
                rec.error_message = None;
                let sz = rec.size;
                if let Some(p) = g.player(slot) {
                    p.send(out::test_instance_block_status(&Text::key("test_instance_block.reset_success"), Some(sz)));
                }
            }
        }
        TestInstanceBlockAction::Save | TestInstanceBlockAction::Export => {
            if let Some(rec) = g.cs.gametest.instance_blocks.get(&key) {
                let sz = rec.size;
                if let Some(p) = g.player(slot) {
                    p.send(out::test_instance_block_status(&Text::plain("Saved"), Some(sz)));
                }
            }
        }
        TestInstanceBlockAction::Run => {
            if let Some(rec) = g.cs.gametest.instance_blocks.get(&key).cloned() {
                let tid = rec.test.clone().unwrap_or_else(|| "minecraft:always_pass".to_string());
                let def = lookup_def(g, &tid).unwrap_or_default();
                let txt = match execute_test_block_instance(g, key, &def) {
                    RunOutcome::Passed => Text::key("commands.test.summary.all_required_passed"),
                    RunOutcome::Running => Text::tr("test_instance_block.starting", vec![Text::plain(tid)]),
                    RunOutcome::Failed(err) => Text::plain(err),
                };
                if let Some(p) = g.player(slot) {
                    p.send(out::test_instance_block_status(&txt, Some(rec.size)));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::game::cmd::commands::chat;
    use crate::game::cmd::commands::misc::dialog;
    use crate::game::cmd::exec;
    use crate::game::cmd::source::Source;
    use crate::game::plugins;
    use rine_plugin::{Action, Query, QueryResult};
    use rine_protocol::nbt::Tag;
    use std::sync::Arc;

    fn run_console(g: &mut crate::game::Game, cmd: &str) -> (bool, i32) {
        let res = Arc::new(std::sync::Mutex::new((false, 0i32)));
        let res2 = res.clone();
        let mut s = Source::console(g);
        s.callback = Some(Arc::new(move |_g, ok, v| {
            *res2.lock().unwrap() = (ok, v);
        }));
        let ch = g.cmds.parse(cmd, s.level).expect("parse cmd");
        exec::in_context(g, |g| exec::queue_command(g, Arc::from(cmd), ch, s, None));
        let out = *res.lock().unwrap();
        out
    }

    #[test]
    fn wave3_and_wave4_gametest_jfr_dev_dialog_chat_and_plugin_queries() {
        let mut g = crate::game::redstone::game_tests::setup("wave34-cmds");

        // 1. `/test create`, `/test locate`, `/test run`, `/test resetthese`, `/test clearall`, `/test stop`
        assert!(run_console(&mut g, "test create demo:my_test 5").0);
        assert!(g.cs.gametest.instances.contains_key("demo:my_test"));
        assert_eq!(g.cs.gametest.instance_blocks.len(), 1);
        let (ok_loc, n_loc) = run_console(&mut g, "test locate demo:my_test");
        assert!(ok_loc && n_loc == 1);
        assert!(run_console(&mut g, "test run demo:my_test").0);
        assert!(run_console(&mut g, "test resetthese").0);
        assert!(run_console(&mut g, "test clearall 64").0);
        assert!(g.cs.gametest.instance_blocks.is_empty());
        assert!(run_console(&mut g, "test stop").0);

        // 2. `/jfr start` -> `/jfr stop` writes JSON flight recorder dump
        assert!(run_console(&mut g, "jfr start").0);
        g.tick += 15;
        assert!(run_console(&mut g, "jfr stop").0);
        let jfr_path = g.cs.profiling.last_jfr_dump.clone().expect("jfr dump");
        let jfr_txt = std::fs::read_to_string(&jfr_path).unwrap();
        assert!(jfr_txt.contains("rine-native-jfr") && jfr_txt.contains("\"ticks\": 15"));
        let _ = std::fs::remove_file(&jfr_path);

        // 3. Opt-in integrated (`/publish`, `/unpublish`) & dev (`/chase`, `/serverpack`) commands
        g.cmds.enable_integrated_commands();
        g.cmds.enable_dev_commands();
        let (ok_pub, port) = run_console(&mut g, "publish true 25577");
        assert!(ok_pub && port == 25577);
        assert!(!run_console(&mut g, "publish true 25578").0); // already published
        assert!(run_console(&mut g, "unpublish").0);
        assert!(run_console(&mut g, "chase lead 0.0.0.0 10000").0);
        assert!(run_console(&mut g, "chase stop").0);

        // 4. Custom datapack chat_type resolution + dialog custom click
        g.cs.datapack
            .dynamic_registries
            .entry("minecraft:chat_type".into())
            .or_default()
            .insert("demo:custom_chat".into(), Tag::compound());
        assert!(chat::resolve_chat_type_id(&g, "minecraft:say_command").is_some());
        assert!(chat::resolve_chat_type_id(&g, "demo:custom_chat").is_some());

        // 5. Plugin Query & Action API (SetBlockIn, Query::BlockAt, Query::WorldInfo, BroadcastComponent)
        let bx = g.spawn[0] as i32;
        let by = 200;
        let bz = g.spawn[2] as i32;
        plugins::apply_action(
            &mut g,
            Action::SetBlockIn {
                dim: "minecraft:overworld".into(),
                x: bx,
                y: by,
                z: bz,
                block: "minecraft:diamond_block".into(),
            },
        );
        assert_eq!(
            plugins::query(&g, Query::BlockAt { dim: "minecraft:overworld".into(), x: bx, y: by, z: bz }),
            QueryResult::Block { state: "minecraft:diamond_block".into() }
        );
        assert!(matches!(
            plugins::query(&g, Query::WorldInfo { dim: "minecraft:overworld".into() }),
            QueryResult::WorldInfo { .. }
        ));
        let txt = plugins::parse_component_text(r#"{"text":"Rich","color":"gold"}"#);
        assert_eq!(crate::game::cmd::render_plain(&txt), "Rich");
        dialog::handle_custom_click_action(&mut g, 0, "demo:btn", Some(Tag::compound()));
    }
}
