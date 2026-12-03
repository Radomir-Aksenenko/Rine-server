//! /debug (`DebugCommand`), /perf (`PerfCommand`), /jfr (`JfrCommand`).
//!
//! Profiling timers and per-tick sample accumulators live on `Game.cs.profiling`
//! (isolated per `Game` instance). All file & ZIP writes execute off-tick on a
//! dedicated background thread (`rine-profiling-io`) into server root `debug/`
//! so the 50 ms game tick never performs blocking disk I/O.
//! `/debug function` runs functions under `exec::Tracer` (`TraceCallbacks`) and
//! writes `debug/debug-trace-<ts>.txt`; `/debug stop` writes
//! `debug/profile-results-<ts>.txt`; `/perf start` records real tick duration /
//! MSPT / entity / chunk / player samples and auto-stops after 10 seconds
//! (200 ticks, `ActiveMetricsRecorder.MAXIMUM_PROFILING_DURATION_SECONDS`) or on
//! `/perf stop`, writing a valid IEEE-CRC32 `.zip` metrics bundle under
//! `debug/profiling/` and reporting `commands.perf.reportSaved`.

use super::lit;
use crate::game::cmd::commands::function::resolve;
use crate::game::cmd::exec::{Action, Entry, Frame, FrameControl, Mods, Tracer};
use crate::game::cmd::feedback::send_failure;
use crate::game::cmd::feedback::send_success;
use crate::game::cmd::source::Source;
use crate::game::cmd::{Commands, Ctx};
use crate::game::Game;
use rine_command::args::misc::FunctionRef;
use rine_command::args::Arg;
use rine_command::{Chain, CmdError, CmdResult};
use rine_protocol::text::Text;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// Vanilla `ActiveMetricsRecorder.MAXIMUM_PROFILING_DURATION_SECONDS` = 10 s (200 ticks).
pub const PERF_AUTO_STOP_TICKS: u64 = 200;
const MAX_STORED_SAMPLES: usize = 600;

pub fn register(c: &mut Commands) {
    c.exec("debug start", debug_start);
    c.exec("debug stop", debug_stop);
    c.exec_custom("debug function name", debug_function);
    c.exec("perf start", perf_start);
    c.exec("perf stop", perf_stop);
    c.exec("jfr start", jfr_start);
    c.exec("jfr stop", jfr_stop);
}

/// Start wall clock and tick of a running profile.
#[derive(Clone, Copy)]
pub struct Timer {
    start: Instant,
    tick: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct TickSample {
    pub tick: u64,
    pub mspt: f64,
    pub tps: f64,
    pub peak_ms: f64,
    pub entities: usize,
    pub chunks: usize,
    pub players: usize,
}

#[derive(Clone, Debug, Default)]
pub struct SampleStats {
    pub samples: u64,
    pub sum_mspt: f64,
    pub min_mspt: f64,
    pub max_mspt: f64,
    pub peak_ms: f64,
    pub sum_tps: f64,
    pub min_tps: f64,
    pub max_entities: usize,
    pub max_chunks: usize,
    pub max_players: usize,
    pub history: Vec<TickSample>,
}

impl SampleStats {
    fn record(&mut self, s: TickSample) {
        if self.samples == 0 {
            self.min_mspt = s.mspt;
            self.max_mspt = s.mspt;
            self.peak_ms = s.peak_ms.max(s.mspt);
            self.min_tps = s.tps;
        } else {
            self.min_mspt = self.min_mspt.min(s.mspt);
            self.max_mspt = self.max_mspt.max(s.mspt);
            self.peak_ms = self.peak_ms.max(s.peak_ms).max(s.mspt);
            self.min_tps = self.min_tps.min(s.tps);
        }
        self.samples += 1;
        self.sum_mspt += s.mspt;
        self.sum_tps += s.tps;
        self.max_entities = self.max_entities.max(s.entities);
        self.max_chunks = self.max_chunks.max(s.chunks);
        self.max_players = self.max_players.max(s.players);
        if self.history.len() < MAX_STORED_SAMPLES {
            self.history.push(s);
        }
    }

    fn avg_mspt(&self) -> f64 {
        if self.samples == 0 { 0.0 } else { self.sum_mspt / self.samples as f64 }
    }

    fn avg_tps(&self) -> f64 {
        if self.samples == 0 { 0.0 } else { self.sum_tps / self.samples as f64 }
    }
}

pub struct DebugSession {
    timer: Timer,
    stats: SampleStats,
}

pub struct PerfSession {
    timer: Timer,
    stats: SampleStats,
    source: Source,
}

pub struct JfrSession {
    start: Instant,
    start_tick: u64,
    start_players: usize,
    start_chunks: usize,
    start_entities: usize,
    stats: SampleStats,
}

#[derive(Default)]
pub struct State {
    debug: Option<DebugSession>,
    perf: Option<PerfSession>,
    jfr: Option<JfrSession>,
    pub last_debug_dump: Option<PathBuf>,
    pub last_trace_dump: Option<PathBuf>,
    pub last_perf_zip: Option<PathBuf>,
    pub last_jfr_dump: Option<PathBuf>,
}

/// `(seconds, ticks)` since the timer started.
fn elapsed(t: Timer, now_tick: u64) -> (f64, i32) {
    let secs = (t.start.elapsed().as_nanos() as f64 / 1e9).max(1e-6);
    let ticks = now_tick.saturating_sub(t.tick) as i32;
    (secs, ticks)
}

fn timestamp_slug() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{ms}-{n}")
}

/// Server-root `debug/` directory matching Vanilla `DebugCommand` / `MetricsPersister`.
fn debug_dir() -> PathBuf {
    PathBuf::from("debug")
}

/// Writes `bytes` to `path` on a background thread so the game tick never blocks on disk I/O.
fn write_dump_off_tick(path: PathBuf, bytes: Vec<u8>) {
    let task = move || {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(&path, bytes) {
            tracing::warn!("failed to write profiling dump {}: {e}", path.display());
        }
    };
    #[cfg(not(test))]
    {
        let _ = std::thread::Builder::new().name("rine-profiling-io".into()).spawn(task);
    }
    #[cfg(test)]
    {
        if let Ok(h) = std::thread::Builder::new().name("rine-profiling-io".into()).spawn(task) {
            let _ = h.join();
        }
    }
}

fn total_loaded_chunks(g: &Game) -> usize {
    g.dim_world(rine_world::DimensionId::Overworld).chunks.len()
        + g.dim_world(rine_world::DimensionId::Nether).chunks.len()
        + g.dim_world(rine_world::DimensionId::End).chunks.len()
}

fn capture_sample(g: &Game) -> TickSample {
    TickSample {
        tick: g.tick,
        mspt: g.mspt,
        tps: g.tps,
        peak_ms: g.peak_ms,
        entities: g.entities.list.len(),
        chunks: total_loaded_chunks(g),
        players: g.players.iter().flatten().count(),
    }
}

/// Per-tick profiling hook (called once per game tick from `Game::tick`):
/// records live tick metrics into active `/debug`, `/perf`, and `/jfr` sessions,
/// and automatically finishes `/perf` after 10 seconds (200 ticks).
pub fn tick(g: &mut Game) {
    if g.cs.profiling.debug.is_none() && g.cs.profiling.perf.is_none() && g.cs.profiling.jfr.is_none() {
        return;
    }
    let sample = capture_sample(g);
    if let Some(d) = g.cs.profiling.debug.as_mut() {
        d.stats.record(sample);
    }
    if let Some(j) = g.cs.profiling.jfr.as_mut() {
        j.stats.record(sample);
    }
    let should_auto_stop = if let Some(p) = g.cs.profiling.perf.as_mut() {
        p.stats.record(sample);
        g.tick.saturating_sub(p.timer.tick) >= PERF_AUTO_STOP_TICKS
    } else {
        false
    };
    if should_auto_stop {
        if let Some(sess) = g.cs.profiling.perf.take() {
            let src = sess.source.clone();
            finish_perf_session(g, sess, &src);
        }
    }
}

fn debug_start(x: &mut Ctx) -> CmdResult<i32> {
    if x.g.cs.profiling.debug.is_some() {
        return Err(CmdError::key("commands.debug.alreadyRunning"));
    }
    x.g.cs.profiling.debug = Some(DebugSession {
        timer: Timer { start: Instant::now(), tick: x.g.tick },
        stats: SampleStats::default(),
    });
    x.success(Text::key("commands.debug.started"), true);
    Ok(0)
}

/// `DebugCommand.stop`: writes `debug/profile-results-<ts>.txt` off-tick and returns TPS (truncated).
fn debug_stop(x: &mut Ctx) -> CmdResult<i32> {
    let Some(sess) = x.g.cs.profiling.debug.take() else {
        return Err(CmdError::key("commands.debug.notRunning"));
    };
    let (secs, ticks) = elapsed(sess.timer, x.g.tick);
    let tps = ticks as f64 / secs;
    let loaded_chunks = total_loaded_chunks(x.g);
    let online_players = x.g.players.iter().flatten().count();
    let entities = x.g.entities.list.len();
    let st = &sess.stats;
    let mut report = format!(
        "---- Minecraft Profiler Results ----\nTime span: {secs:.2} s\nTick span: {ticks} ticks\nAverage TPS: {tps:.2}\nSampled ticks: {}\nMSPT avg/min/max: {:.2} / {:.2} / {:.2} ms (peak {:.2} ms)\nOnline players: {online_players} (max {})\nLoaded chunks: {loaded_chunks} (max {})\nActive entities: {entities} (max {})\n",
        st.samples,
        st.avg_mspt(),
        st.min_mspt,
        st.max_mspt,
        st.peak_ms.max(x.g.peak_ms),
        st.max_players.max(online_players),
        st.max_chunks.max(loaded_chunks),
        st.max_entities.max(entities),
    );
    if !st.history.is_empty() {
        report.push_str("\n--- Tick Samples (tick, mspt, tps, entities, chunks, players) ---\n");
        for s in &st.history {
            report.push_str(&format!(
                "tick={} mspt={:.2} tps={:.2} entities={} chunks={} players={}\n",
                s.tick, s.mspt, s.tps, s.entities, s.chunks, s.players
            ));
        }
    }
    let file = debug_dir().join(format!("profile-results-{}.txt", timestamp_slug()));
    x.g.cs.profiling.last_debug_dump = Some(file.clone());
    write_dump_off_tick(file, report.into_bytes());
    x.success(
        Text::tr(
            "commands.debug.stopped",
            vec![Text::plain(format!("{secs:.2}")), lit(ticks), Text::plain(format!("{tps:.2}"))],
        ),
        true,
    );
    Ok(tps as i32)
}

/// `DebugCommand.TraceCustomExecutor`: executes resolved functions under `exec::Tracer`
/// and writes `debug/debug-trace-<ts>.txt` off-tick.
fn debug_function(g: &mut Game, source: Source, chain: Arc<Chain>, mods: Mods, frame: Frame) {
    if mods.is_return() {
        send_failure(g, &source, &Text::key("commands.debug.function.noReturnRun"));
        return;
    }
    if g.exec.tracer.is_some() {
        send_failure(g, &source, &Text::key("commands.debug.function.noRecursion"));
        return;
    }
    let Some(Arg::Function(fref)) = chain.executable.arg("name").map(|a| &a.value) else {
        send_failure(g, &source, &Text::key("commands.debug.function.traceFailed"));
        return;
    };
    let fref: FunctionRef = fref.clone();
    let funcs = match resolve(&*g, &fref) {
        Ok(v) => v,
        Err(e) => {
            send_failure(g, &source, &e.msg);
            return;
        }
    };
    let output_name = format!("debug-trace-{}.txt", timestamp_slug());
    let out_path = debug_dir().join(&output_name);

    let mut insts = Vec::with_capacity(funcs.len());
    let mut total_cmds: i32 = 0;
    for func in &funcs {
        match func.instantiate(g, None) {
            Ok(inst) => {
                total_cmds += inst.lines.len() as i32;
                insts.push(inst);
            }
            Err(e) => {
                send_failure(g, &source, &e);
                return;
            }
        }
    }

    let fn_count = insts.len();
    let first_id = insts.first().map(|f| f.id.clone()).unwrap_or_default();
    let mut fn_src = source.clone();
    fn_src.level = fn_src.level.min(2);
    fn_src.silent = true;

    g.exec.tracer = Some(Tracer::new());

    // `queue_next` executes entries in the order queued (FIFO via `push_new` reverse-to-front).
    for inst in insts {
        let header_id = inst.id.clone();
        let f_src = fn_src.clone();
        let call_frame = Frame { depth: frame.depth, ret: None, control: FrameControl::DiscardFrom(frame.depth + 1) };
        g.exec.queue_next(Entry {
            frame: frame.clone(),
            action: Action::Task(Box::new(move |g, _| {
                if let Some(tr) = g.exec.tracer.as_mut() {
                    tr.write_header(&header_id);
                }
            })),
        });
        g.exec.queue_next(Entry {
            frame: call_frame,
            action: Action::Call { func: inst, cb: None, return_parent: false, source: f_src },
        });
    }

    let report_src = source.clone();
    let report_name = output_name.clone();
    g.exec.queue_next(Entry {
        frame: frame.clone(),
        action: Action::Task(Box::new(move |g, _| {
            let content = g.exec.tracer.take().map(Tracer::finish).unwrap_or_default();
            g.cs.profiling.last_trace_dump = Some(out_path.clone());
            write_dump_off_tick(out_path, content.into_bytes());
            let msg = if fn_count == 1 {
                Text::tr(
                    "commands.debug.function.success.single",
                    vec![lit(total_cmds), Text::plain(first_id), Text::plain(report_name)],
                )
            } else {
                Text::tr(
                    "commands.debug.function.success.multiple",
                    vec![lit(total_cmds), lit(fn_count), Text::plain(report_name)],
                )
            };
            send_success(g, &report_src, &msg, true);
        })),
    });
}

fn perf_start(x: &mut Ctx) -> CmdResult<i32> {
    if x.g.cs.profiling.perf.is_some() {
        return Err(CmdError::key("commands.perf.alreadyRunning"));
    }
    x.g.cs.profiling.perf = Some(PerfSession {
        timer: Timer { start: Instant::now(), tick: x.g.tick },
        stats: SampleStats::default(),
        source: x.src.clone(),
    });
    x.success(Text::key("commands.perf.started"), false);
    Ok(0)
}

/// Standard IEEE 802.3 CRC32 lookup table (polynomial 0xEDB88320).
const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

/// Computes IEEE 802.3 CRC32 over `data` (used for valid ZIP archive headers).
pub(crate) fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        let idx = ((crc ^ u32::from(b)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_TABLE[idx];
    }
    !crc
}

/// Builds a stored-entry ZIP archive in memory with real IEEE CRC32 checksums (`FileZipper`).
fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let off = out.len() as u32;
        let nbytes = name.as_bytes();
        let sz = data.len() as u32;
        let crc = crc32_ieee(data);
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
        out.extend_from_slice(&(nbytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(nbytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&sz.to_le_bytes());
        central.extend_from_slice(&sz.to_le_bytes());
        central.extend_from_slice(&(nbytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(nbytes);
    }
    let cd_off = out.len() as u32;
    let cd_sz = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_sz.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn finish_perf_session(g: &mut Game, sess: PerfSession, notify_src: &Source) {
    let (secs, ticks) = elapsed(sess.timer, g.tick);
    let tps = ticks as f64 / secs;
    send_success(
        g,
        notify_src,
        &Text::tr(
            "commands.perf.stopped",
            vec![Text::plain(format!("{secs:.2}")), lit(ticks), Text::plain(format!("{tps:.2}"))],
        ),
        false,
    );
    let dir = debug_dir().join("profiling");
    let level_name = Path::new(&g.shared.config.world_dir)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("world");
    let zip_name = format!("{}-{}-{}.zip", timestamp_slug(), level_name, rine_protocol::VERSION_NAME);
    let zip_path = dir.join(&zip_name);
    let loaded_chunks = total_loaded_chunks(g);
    let online_players = g.players.iter().flatten().count();
    let entities = g.entities.list.len();
    let st = &sess.stats;
    let sys_txt = format!(
        "Server: Rine {}\nOS: {}\nTick: {}\nPlayers: {}\nChunks: {}\nEntities: {}\n",
        rine_protocol::VERSION_NAME,
        std::env::consts::OS,
        g.tick,
        online_players,
        loaded_chunks,
        entities,
    );
    let prof_txt = format!(
        "Time span: {secs:.2} s\nTick span: {ticks}\nAverage TPS: {tps:.2}\nSampled ticks: {}\nMSPT avg/min/max: {:.2} / {:.2} / {:.2} ms (peak {:.2} ms)\nSampled TPS avg/min: {:.2} / {:.2}\nMax players: {}\nMax chunks: {}\nMax entities: {}\n",
        st.samples,
        st.avg_mspt(),
        st.min_mspt,
        st.max_mspt,
        st.peak_ms.max(g.peak_ms),
        st.avg_tps(),
        st.min_tps,
        st.max_players.max(online_players),
        st.max_chunks.max(loaded_chunks),
        st.max_entities.max(entities),
    );
    let mut csv = String::from("tick,mspt,tps,peak_ms,entities,chunks,players\n");
    for s in &st.history {
        csv.push_str(&format!(
            "{},{:.3},{:.3},{:.3},{},{},{}\n",
            s.tick, s.mspt, s.tps, s.peak_ms, s.entities, s.chunks, s.players
        ));
    }
    let zip_bytes = build_stored_zip(&[
        ("system.txt", sys_txt.as_bytes()),
        ("profiling.txt", prof_txt.as_bytes()),
        ("metrics/ticking.csv", csv.as_bytes()),
    ]);
    g.cs.profiling.last_perf_zip = Some(zip_path.clone());
    write_dump_off_tick(zip_path, zip_bytes);
    send_success(g, notify_src, &Text::tr("commands.perf.reportSaved", vec![Text::plain(zip_name)]), false);
}

/// `PerfCommand.whenStopped` + `PerfCommand.saveResults`.
fn perf_stop(x: &mut Ctx) -> CmdResult<i32> {
    let Some(sess) = x.g.cs.profiling.perf.take() else {
        return Err(CmdError::key("commands.perf.notRunning"));
    };
    let src = x.src.clone();
    finish_perf_session(x.g, sess, &src);
    Ok(0)
}

/// `JfrCommand.startJfr`: starts Rine's native flight recorder metrics session.
fn jfr_start(x: &mut Ctx) -> CmdResult<i32> {
    if x.g.cs.profiling.jfr.is_some() {
        return Err(CmdError::key("commands.jfr.start.failed"));
    }
    let chunks = total_loaded_chunks(x.g);
    x.g.cs.profiling.jfr = Some(JfrSession {
        start: Instant::now(),
        start_tick: x.g.tick,
        start_players: x.g.players.iter().flatten().count(),
        start_chunks: chunks,
        start_entities: x.g.entities.list.len(),
        stats: SampleStats::default(),
    });
    x.success(Text::key("commands.jfr.started"), false);
    Ok(1)
}

/// `JfrCommand.stopJfr`: dumps native flight recorder JSON metrics off-tick to
/// `debug/server-<ts>-<level>.jfr.json` and reports `commands.jfr.stopped`.
fn jfr_stop(x: &mut Ctx) -> CmdResult<i32> {
    let Some(sess) = x.g.cs.profiling.jfr.take() else {
        return Err(CmdError::tr("commands.jfr.dump.failed", vec![lit("Not currently profiling")]));
    };
    let secs = (sess.start.elapsed().as_nanos() as f64 / 1e9).max(1e-6);
    let ticks = x.g.tick.saturating_sub(sess.start_tick);
    let tps = ticks as f64 / secs;
    let mspt = if sess.stats.samples > 0 {
        sess.stats.avg_mspt()
    } else if ticks > 0 {
        (secs * 1000.0) / ticks as f64
    } else {
        0.0
    };
    let end_chunks = total_loaded_chunks(x.g);
    let end_players = x.g.players.iter().flatten().count();
    let end_entities = x.g.entities.list.len();
    let level_name = Path::new(&x.g.shared.config.world_dir)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("world");
    let file_name = format!("server-{}-{}.jfr.json", timestamp_slug(), level_name);
    let file_path = debug_dir().join(&file_name);
    let payload = serde_json::json!({
        "profiler": "rine-native-jfr",
        "version": rine_protocol::VERSION_NAME,
        "os": std::env::consts::OS,
        "duration_secs": secs,
        "ticks": ticks,
        "sampled_ticks": sess.stats.samples,
        "average_tps": tps,
        "average_mspt": mspt,
        "peak_ms": sess.stats.peak_ms.max(x.g.peak_ms),
        "players": { "start": sess.start_players, "end": end_players, "max": sess.stats.max_players.max(end_players) },
        "loaded_chunks": { "start": sess.start_chunks, "end": end_chunks, "max": sess.stats.max_chunks.max(end_chunks) },
        "entities": { "start": sess.start_entities, "end": end_entities, "max": sess.stats.max_entities.max(end_entities) },
    });
    let json_bytes = serde_json::to_string_pretty(&payload).unwrap_or_default().into_bytes();
    let display_path = format!("debug/{file_name}");
    x.g.cs.profiling.last_jfr_dump = Some(file_path.clone());
    write_dump_off_tick(file_path, json_bytes);
    let file_text = Text::plain(display_path.clone())
        .underlined()
        .on_click(rine_protocol::text::click_copy(display_path))
        .on_hover(rine_protocol::text::hover_text(&Text::key("chat.copy.click")));
    x.success(Text::tr("commands.jfr.stopped", vec![file_text]), false);
    Ok(1)
}

#[cfg(test)]
mod tests {
    use crate::game::cmd::commands::summon;
    use crate::game::cmd::commands::world::adjust_spawn_location;
    use crate::game::cmd::exec;
    use crate::game::cmd::packs::for_each_zip_entry;
    use crate::game::cmd::source::Source;
    use rine_protocol::nbt::Tag;
    use rine_world::{ChunkPos, DimensionId};
    use std::sync::Arc;

    fn run_val(g: &mut crate::game::Game, src: Source, cmd: &str) -> (bool, i32) {
        let res = Arc::new(std::sync::Mutex::new((false, 0i32)));
        let res2 = res.clone();
        let mut s = src;
        s.callback = Some(Arc::new(move |_g, ok, v| {
            *res2.lock().unwrap() = (ok, v);
        }));
        let ch = g.cmds.parse(cmd, s.level).expect("parse cmd");
        exec::in_context(g, |g| exec::queue_command(g, Arc::from(cmd), ch, s, None));
        let out = *res.lock().unwrap();
        out
    }

    fn run_console(g: &mut crate::game::Game, cmd: &str) -> (bool, i32) {
        let s = Source::console(g);
        run_val(g, s, cmd)
    }

    #[test]
    fn debug_trace_perf_zip_waypoint_dim_and_spawn_clamping() {
        let mut g = crate::game::redstone::game_tests::setup("prof-waypoint-spawn");
        // 0. IEEE CRC32 standard check vector ("123456789" -> 0xCBF43926)
        assert_eq!(super::crc32_ieee(b"123456789"), 0xCBF4_3926);

        // 1. `/debug start` -> tick samples -> `/debug stop` writes profile-results-*.txt in server root `debug/`
        assert!(run_console(&mut g, "debug start").0);
        g.mspt = 12.5;
        g.tps = 20.0;
        g.peak_ms = 18.0;
        for _ in 0..20 {
            g.tick += 1;
            super::tick(&mut g);
        }
        assert!(run_console(&mut g, "debug stop").0);
        let dump = g.cs.profiling.last_debug_dump.clone().expect("debug dump path");
        assert!(dump.starts_with("debug"), "dump must live under server root debug/: {dump:?}");
        let dump_txt = std::fs::read_to_string(&dump).unwrap();
        assert!(dump_txt.contains("Tick span: 20"));
        assert!(dump_txt.contains("Sampled ticks: 20"));
        assert!(dump_txt.contains("12.50"));
        let _ = std::fs::remove_file(&dump);

        // 2. `/debug function` traces commands with TraceCallbacks into debug-trace-*.txt
        let dp_dir = crate::game::cmd::packs::datapacks_dir(&g.shared.config.world_dir).join("trace_pack");
        std::fs::create_dir_all(dp_dir.join("data/demo/function")).unwrap();
        std::fs::create_dir_all(dp_dir.join("data/demo/predicate")).unwrap();
        std::fs::write(dp_dir.join("pack.mcmeta"), r#"{"pack":{"description":"t","pack_format":121}}"#).unwrap();
        std::fs::write(dp_dir.join("data/demo/function/step.mcfunction"), "return 7\n").unwrap();
        std::fs::write(dp_dir.join("data/demo/predicate/is_rain.json"), r#"{"condition":"minecraft:weather_check","raining":true}"#).unwrap();
        crate::game::cmd::commands::function::reload(&mut g);
        let _ = run_console(&mut g, "debug function demo:step");
        let trace_path = g.cs.profiling.last_trace_dump.clone().expect("trace dump path");
        let trace_txt = std::fs::read_to_string(&trace_path).unwrap();
        assert!(trace_txt.contains("demo:step"));
        assert!(trace_txt.contains("[F] demo:step size=1"));
        assert!(trace_txt.contains("[C] return 7"));
        let _ = std::fs::remove_file(&trace_path);

        // 2b. Inline & named datapack predicates (`/execute if predicate` & `@e[predicate=...]`)
        g.cs.world.weather.rain_level = 0.0;
        assert!(!run_console(&mut g, r#"execute if predicate {condition:"minecraft:weather_check",raining:true}"#).0);
        assert!(!run_console(&mut g, "execute if predicate demo:is_rain").0);
        g.cs.world.weather.rain_level = 1.0;
        assert!(run_console(&mut g, r#"execute if predicate {condition:"minecraft:weather_check",raining:true}"#).0);
        assert!(run_console(&mut g, "execute if predicate demo:is_rain").0);
        let csrc = Source::console(&g);
        let _sheep = summon::create_entity(&mut g, &csrc, "minecraft:sheep", [0.0, 64.0, 0.0], &Tag::compound(), false).unwrap();
        assert!(run_console(&mut g, "execute if entity @e[type=sheep,predicate=demo:is_rain]").0);
        g.cs.world.weather.rain_level = 0.0;
        assert!(!run_console(&mut g, "execute if entity @e[type=sheep,predicate=demo:is_rain]").0);

        // 3. `/perf start` -> `/perf stop` writes readable `.zip` archive with valid IEEE CRC32
        assert!(run_console(&mut g, "perf start").0);
        for _ in 0..10 {
            g.tick += 1;
            super::tick(&mut g);
        }
        assert!(run_console(&mut g, "perf stop").0);
        let zip_path = g.cs.profiling.last_perf_zip.clone().expect("perf zip path");
        assert!(zip_path.starts_with("debug"), "perf zip must live under server root debug/: {zip_path:?}");
        let bytes = std::fs::read(&zip_path).unwrap();
        // Verify local file header CRC32 is non-zero
        let hdr_crc = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
        assert_ne!(hdr_crc, 0, "ZIP entry CRC32 must be computed, not 0");
        let mut names = Vec::new();
        for_each_zip_entry(&bytes, |name, _| {
            names.push(name.to_string());
            true
        });
        assert!(names.contains(&"system.txt".to_string()));
        assert!(names.contains(&"profiling.txt".to_string()));
        assert!(names.contains(&"metrics/ticking.csv".to_string()));
        let _ = std::fs::remove_file(&zip_path);

        // 3b. `/perf start` auto-stops after 200 ticks (10 seconds) via `profiling::tick`
        assert!(run_console(&mut g, "perf start").0);
        assert!(g.cs.profiling.perf.is_some());
        for _ in 0..super::PERF_AUTO_STOP_TICKS {
            g.tick += 1;
            super::tick(&mut g);
        }
        assert!(g.cs.profiling.perf.is_none(), "/perf must auto-stop at 200 ticks");
        if let Some(auto_zip) = g.cs.profiling.last_perf_zip.take() {
            let _ = std::fs::remove_file(auto_zip);
        }

        // 4. `/waypoint` in Nether + mob transmitter (per-Game state, no static Mutex)
        let mut nether_src = Source::console(&g);
        nether_src.dim = DimensionId::Nether.key().into();
        let _pig_eid = summon::create_entity(&mut g, &nether_src, "minecraft:pig", [10.0, 64.0, 10.0], &Tag::compound(), false).unwrap();
        let (ok_mod, _) = run_console(&mut g, "execute in minecraft:the_nether run waypoint modify @e[type=pig,limit=1] color red");
        assert!(ok_mod, "/waypoint modify on Nether mob must succeed");
        let (ok_list, count) = run_console(&mut g, "execute in minecraft:the_nether run waypoint list");
        assert!(ok_list && count == 1, "/waypoint list in Nether should list the mob transmitter");

        // 5. `adjust_spawn_location` clamps to WorldBorder & spreads within `respawn_radius`
        g.world.ensure_chunk(ChunkPos::new(10, 10), 0);
        g.cs.world.border.center = [160.0, 160.0];
        g.cs.world.border.size = 20.0;
        let clamped = adjust_spawn_location(&g, DimensionId::Overworld, [0, 64, 0], 10, 1);
        assert!(g.cs.world.border.is_within_bounds(clamped[0], clamped[2], 0.0, g.tick), "spawn must be clamped inside border");
    }
}
