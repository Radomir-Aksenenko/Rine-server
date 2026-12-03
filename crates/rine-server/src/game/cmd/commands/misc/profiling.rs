//! /debug (`DebugCommand`), /perf (`PerfCommand`), /jfr (`JfrCommand`).
//!
//! Profiling timers live on `Game.cs.profiling` (isolated per `Game` instance).
//! `/debug function` runs functions under `exec::Tracer` (`TraceCallbacks`) and
//! writes `debug/debug-trace-<ts>.txt`; `/debug stop` writes
//! `debug/profile-results-<ts>.txt`; `/perf stop` writes a `.zip` metrics bundle
//! under `debug/profiling/` and reports `commands.perf.reportSaved`.

use super::lit;
use crate::game::cmd::commands::function::resolve;
use crate::game::cmd::exec::{Action, Entry, Frame, FrameControl, Mods, Tracer};
use crate::game::cmd::feedback::{send_failure, send_success};
use crate::game::cmd::source::Source;
use crate::game::cmd::{Commands, Ctx};
use crate::game::Game;
use rine_command::args::misc::FunctionRef;
use rine_command::args::Arg;
use rine_command::{Chain, CmdError, CmdResult};
use rine_protocol::text::Text;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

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

#[derive(Clone, Copy)]
pub struct JfrSession {
    start: Instant,
    start_tick: u64,
    start_players: usize,
    start_chunks: usize,
    start_entities: usize,
}

#[derive(Default)]
pub struct State {
    debug: Option<Timer>,
    perf: Option<Timer>,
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
    let ms = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("{ms}")
}

fn debug_dir(g: &Game) -> PathBuf {
    Path::new(&g.shared.config.world_dir).join("debug")
}

fn debug_start(x: &mut Ctx) -> CmdResult<i32> {
    if x.g.cs.profiling.debug.is_some() {
        return Err(CmdError::key("commands.debug.alreadyRunning"));
    }
    x.g.cs.profiling.debug = Some(Timer { start: Instant::now(), tick: x.g.tick });
    x.success(Text::key("commands.debug.started"), true);
    Ok(0)
}

/// `DebugCommand.stop`: writes `debug/profile-results-<ts>.txt` and returns TPS (truncated).
fn debug_stop(x: &mut Ctx) -> CmdResult<i32> {
    let Some(t) = x.g.cs.profiling.debug.take() else {
        return Err(CmdError::key("commands.debug.notRunning"));
    };
    let (secs, ticks) = elapsed(t, x.g.tick);
    let tps = ticks as f64 / secs;
    let loaded_chunks = x.g.dim_world(rine_world::DimensionId::Overworld).chunks.len()
        + x.g.dim_world(rine_world::DimensionId::Nether).chunks.len()
        + x.g.dim_world(rine_world::DimensionId::End).chunks.len();
    let online_players = x.g.players.iter().flatten().count();
    let report = format!(
        "---- Minecraft Profiler Results ----\nTime span: {:.2} s\nTick span: {ticks} ticks\nAverage TPS: {tps:.2}\nOnline players: {online_players}\nLoaded chunks: {loaded_chunks}\n",
        secs
    );
    let dir = debug_dir(x.g);
    let file = dir.join(format!("profile-results-{}.txt", timestamp_slug()));
    if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&file, report).is_ok() {
        x.g.cs.profiling.last_debug_dump = Some(file);
    }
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
/// and writes `debug/debug-trace-<ts>.txt`.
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
    let dir = debug_dir(g);
    let out_path = dir.join(&output_name);
    if std::fs::create_dir_all(&dir).is_err() {
        send_failure(g, &source, &Text::key("commands.debug.function.traceFailed"));
        return;
    }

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
            if std::fs::write(&out_path, content).is_ok() {
                g.cs.profiling.last_trace_dump = Some(out_path);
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
            } else {
                send_failure(g, &report_src, &Text::key("commands.debug.function.traceFailed"));
            }
        })),
    });
}

fn perf_start(x: &mut Ctx) -> CmdResult<i32> {
    if x.g.cs.profiling.perf.is_some() {
        return Err(CmdError::key("commands.perf.alreadyRunning"));
    }
    x.g.cs.profiling.perf = Some(Timer { start: Instant::now(), tick: x.g.tick });
    x.success(Text::key("commands.perf.started"), false);
    Ok(0)
}

/// Minimal stored-entry ZIP writer for `/perf stop` (`FileZipper`).
fn write_stored_zip(path: &Path, entries: &[(&str, &[u8])]) -> std::io::Result<()> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let off = out.len() as u32;
        let nbytes = name.as_bytes();
        let sz = data.len() as u32;
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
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
        central.extend_from_slice(&0u32.to_le_bytes());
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
    std::fs::write(path, out)
}

/// `PerfCommand.whenStopped` + `PerfCommand.saveResults`.
fn perf_stop(x: &mut Ctx) -> CmdResult<i32> {
    let Some(t) = x.g.cs.profiling.perf.take() else {
        return Err(CmdError::key("commands.perf.notRunning"));
    };
    let (secs, ticks) = elapsed(t, x.g.tick);
    let tps = ticks as f64 / secs;
    x.success(
        Text::tr(
            "commands.perf.stopped",
            vec![Text::plain(format!("{secs:.2}")), lit(ticks), Text::plain(format!("{tps:.2}"))],
        ),
        false,
    );
    let dir = debug_dir(x.g).join("profiling");
    let level_name = Path::new(&x.g.shared.config.world_dir)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("world");
    let zip_name = format!("{}-{}-{}.zip", timestamp_slug(), level_name, rine_protocol::VERSION_NAME);
    let zip_path = dir.join(&zip_name);
    let sys_txt = format!(
        "Server: Rine {}\nOS: {}\nTick: {}\nPlayers: {}\nChunks: {}\n",
        rine_protocol::VERSION_NAME,
        std::env::consts::OS,
        x.g.tick,
        x.g.players.iter().flatten().count(),
        x.g.dim_world(rine_world::DimensionId::Overworld).chunks.len()
            + x.g.dim_world(rine_world::DimensionId::Nether).chunks.len()
            + x.g.dim_world(rine_world::DimensionId::End).chunks.len()
    );
    let prof_txt = format!("Time span: {secs:.2} s\nTick span: {ticks}\nAverage TPS: {tps:.2}\n");
    if std::fs::create_dir_all(&dir).is_ok()
        && write_stored_zip(&zip_path, &[("system.txt", sys_txt.as_bytes()), ("profiling.txt", prof_txt.as_bytes())]).is_ok()
    {
        x.g.cs.profiling.last_perf_zip = Some(zip_path);
        x.success(Text::tr("commands.perf.reportSaved", vec![Text::plain(zip_name)]), false);
    } else {
        x.failure(Text::key("commands.perf.reportFailed"));
    }
    Ok(0)
}

/// `JfrCommand.startJfr`: starts Rine's native flight recorder metrics session.
fn jfr_start(x: &mut Ctx) -> CmdResult<i32> {
    if x.g.cs.profiling.jfr.is_some() {
        return Err(CmdError::key("commands.jfr.start.failed"));
    }
    let chunks = x.g.dim_world(rine_world::DimensionId::Overworld).chunks.len()
        + x.g.dim_world(rine_world::DimensionId::Nether).chunks.len()
        + x.g.dim_world(rine_world::DimensionId::End).chunks.len();
    x.g.cs.profiling.jfr = Some(JfrSession {
        start: Instant::now(),
        start_tick: x.g.tick,
        start_players: x.g.players.iter().flatten().count(),
        start_chunks: chunks,
        start_entities: x.g.entities.list.len(),
    });
    x.success(Text::key("commands.jfr.started"), false);
    Ok(1)
}

/// `JfrCommand.stopJfr`: dumps native flight recorder JSON metrics to
/// `debug/server-<ts>-<level>.jfr.json` and reports `commands.jfr.stopped`.
fn jfr_stop(x: &mut Ctx) -> CmdResult<i32> {
    let Some(sess) = x.g.cs.profiling.jfr.take() else {
        return Err(CmdError::tr("commands.jfr.dump.failed", vec![lit("Not currently profiling")]));
    };
    let secs = (sess.start.elapsed().as_nanos() as f64 / 1e9).max(1e-6);
    let ticks = x.g.tick.saturating_sub(sess.start_tick);
    let tps = ticks as f64 / secs;
    let mspt = if ticks > 0 { (secs * 1000.0) / ticks as f64 } else { 0.0 };
    let end_chunks = x.g.dim_world(rine_world::DimensionId::Overworld).chunks.len()
        + x.g.dim_world(rine_world::DimensionId::Nether).chunks.len()
        + x.g.dim_world(rine_world::DimensionId::End).chunks.len();
    let end_players = x.g.players.iter().flatten().count();
    let end_entities = x.g.entities.list.len();
    let level_name = Path::new(&x.g.shared.config.world_dir)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("world");
    let dir = debug_dir(x.g);
    let file_name = format!("server-{}-{}.jfr.json", timestamp_slug(), level_name);
    let file_path = dir.join(&file_name);
    let payload = serde_json::json!({
        "profiler": "rine-native-jfr",
        "version": rine_protocol::VERSION_NAME,
        "os": std::env::consts::OS,
        "duration_secs": secs,
        "ticks": ticks,
        "average_tps": tps,
        "average_mspt": mspt,
        "players": { "start": sess.start_players, "end": end_players },
        "loaded_chunks": { "start": sess.start_chunks, "end": end_chunks },
        "entities": { "start": sess.start_entities, "end": end_entities },
    });
    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| {
        std::fs::write(&file_path, serde_json::to_string_pretty(&payload).unwrap_or_default())
    }) {
        return Err(CmdError::tr("commands.jfr.dump.failed", vec![Text::plain(e.to_string())]));
    }
    let display_path = format!("debug/{file_name}");
    x.g.cs.profiling.last_jfr_dump = Some(file_path);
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
        // 1. `/debug start` -> `/debug stop` writes profile-results-*.txt
        assert!(run_console(&mut g, "debug start").0);
        g.tick += 20;
        assert!(run_console(&mut g, "debug stop").0);
        let dump = g.cs.profiling.last_debug_dump.clone().expect("debug dump path");
        assert!(std::fs::read_to_string(&dump).unwrap().contains("Tick span: 20"));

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

        // 3. `/perf start` -> `/perf stop` writes readable `.zip` archive
        assert!(run_console(&mut g, "perf start").0);
        g.tick += 10;
        assert!(run_console(&mut g, "perf stop").0);
        let zip_path = g.cs.profiling.last_perf_zip.clone().expect("perf zip path");
        let bytes = std::fs::read(&zip_path).unwrap();
        let mut names = Vec::new();
        for_each_zip_entry(&bytes, |name, _| {
            names.push(name.to_string());
            true
        });
        assert!(names.contains(&"system.txt".to_string()));
        assert!(names.contains(&"profiling.txt".to_string()));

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
