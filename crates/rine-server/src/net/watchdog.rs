//! Vanilla `ServerWatchdog` (`net.minecraft.server.dedicated.ServerWatchdog`)
//! and `CrashReport` writer for stalled server ticks.
//!
//! Monitors a lock-free monotonic heartbeat updated each game tick. If a single
//! tick exceeds `max-tick-time` milliseconds (default 60_000 ms; `<= 0` disables),
//! writes a structured report under `crash-reports/crash-<timestamp>-server.txt`
//! and triggers the configured stall handler (setting `running = false` and
//! optionally terminating the process).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Lock-free tick heartbeat shared between the game thread and the watchdog thread.
pub struct WatchdogHeartbeat {
    epoch: Instant,
    last_beat_nanos: AtomicU64,
    tick_count: AtomicU64,
}

impl WatchdogHeartbeat {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            epoch: Instant::now(),
            last_beat_nanos: AtomicU64::new(0),
            tick_count: AtomicU64::new(0),
        })
    }

    /// Records that the game thread is alive at `tick` (hot path: 2 relaxed/release atomics, 0 allocs).
    #[inline]
    pub fn beat(&self, tick: u64) {
        let elapsed = self.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        self.tick_count.store(tick, Ordering::Relaxed);
        self.last_beat_nanos.store(elapsed, Ordering::Release);
    }

    /// Elapsed duration since the most recent tick heartbeat.
    #[inline]
    pub fn elapsed_since_beat(&self) -> Duration {
        let now = self.epoch.elapsed().as_nanos().min(u64::MAX as u128) as u64;
        let last = self.last_beat_nanos.load(Ordering::Acquire);
        Duration::from_nanos(now.saturating_sub(last))
    }

    #[inline]
    pub fn last_tick(&self) -> u64 {
        self.tick_count.load(Ordering::Relaxed)
    }
}

/// Configuration for [`spawn_watchdog`].
#[derive(Debug, Clone)]
pub struct WatchdogConfig {
    /// Vanilla `max-tick-time` in milliseconds (`<= 0` disables the watchdog).
    pub max_tick_time_ms: i64,
    /// Directory where crash reports are written (default `"crash-reports"`).
    pub crash_dir: PathBuf,
    /// Whether to call `std::process::exit(1)` after writing the crash report.
    /// Production dedicated server sets `true`; tests set `false`.
    pub exit_on_stall: bool,
}

impl WatchdogConfig {
    pub fn from_max_tick_time(max_tick_time_ms: i64, base_dir: &Path) -> Self {
        Self {
            max_tick_time_ms,
            crash_dir: base_dir.join("crash-reports"),
            exit_on_stall: true,
        }
    }
}

/// Snapshot of runtime statistics included in a watchdog crash report.
#[derive(Debug, Clone)]
pub struct WatchdogStats {
    pub server_version: String,
    pub online_players: usize,
    pub last_tick: u64,
    pub target_mspt: f32,
}

/// Active watchdog handle. Dropping does not block; call [`WatchdogHandle::join`] in tests.
pub struct WatchdogHandle {
    triggered: Arc<AtomicBool>,
    last_report_path: Arc<parking_lot::Mutex<Option<PathBuf>>>,
    thread: Option<JoinHandle<()>>,
}

impl WatchdogHandle {
    pub fn triggered(&self) -> bool {
        self.triggered.load(Ordering::Acquire)
    }

    pub fn last_report_path(&self) -> Option<PathBuf> {
        self.last_report_path.lock().clone()
    }

    pub fn join(mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Spawns the background watchdog thread if `cfg.max_tick_time_ms > 0`.
/// Returns `None` when disabled (`max-tick-time <= 0`, matching vanilla `-1`).
pub fn spawn_watchdog(
    heartbeat: Arc<WatchdogHeartbeat>,
    running: Arc<AtomicBool>,
    cfg: WatchdogConfig,
    stats_fn: impl Fn() -> WatchdogStats + Send + 'static,
) -> Option<WatchdogHandle> {
    if cfg.max_tick_time_ms <= 0 {
        return None;
    }
    let max_tick = Duration::from_millis(cfg.max_tick_time_ms as u64);
    let triggered = Arc::new(AtomicBool::new(false));
    let last_report_path = Arc::new(parking_lot::Mutex::new(None));

    let trig_bg = triggered.clone();
    let path_bg = last_report_path.clone();
    let handle = thread::Builder::new()
        .name("Server Watchdog".into())
        .spawn(move || {
            let poll_cap = Duration::from_millis(50);
            while running.load(Ordering::Relaxed) {
                let elapsed = heartbeat.elapsed_since_beat();
                if elapsed > max_tick {
                    let stats = stats_fn();
                    tracing::error!(
                        "A single server tick took {:.2} seconds (should be max {:.2})",
                        elapsed.as_secs_f64(),
                        stats.target_mspt / 1000.0
                    );
                    tracing::error!("Considering it to be crashed, server will forcibly shutdown.");
                    let report = format_crash_report("Watching Server", elapsed, &stats);
                    match write_crash_report(&cfg.crash_dir, &report) {
                        Ok(path) => {
                            tracing::error!("This crash report has been saved to: {}", path.display());
                            *path_bg.lock() = Some(path);
                        }
                        Err(e) => {
                            tracing::error!("We were unable to save this crash report to disk: {e}");
                        }
                    }
                    trig_bg.store(true, Ordering::Release);
                    running.store(false, Ordering::Release);
                    if cfg.exit_on_stall {
                        std::process::exit(1);
                    }
                    return;
                }
                let remaining = max_tick.saturating_sub(elapsed);
                thread::sleep(remaining.min(poll_cap).max(Duration::from_millis(1)));
            }
        })
        .ok()?;

    Some(WatchdogHandle {
        triggered,
        last_report_path,
        thread: Some(handle),
    })
}

/// Formats a vanilla-style crash report (`CrashReport.getFriendlyReport`).
pub fn format_crash_report(title: &str, stall: Duration, stats: &WatchdogStats) -> String {
    let ts = format_filename_timestamp(SystemTime::now());
    let cpus = thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    format!(
        "---- Minecraft Crash Report ----\n\
         // Watching Server\n\n\
         Time: {ts}\n\
         Description: {title}\n\n\
         A single server tick took {:.2} seconds (should be max {:.2})\n\
         Considering it to be crashed, server will forcibly shutdown.\n\n\
         -- Performance stats --\n\
         Details:\n\
         \tLast Tick: {}\n\
         \tOnline Players: {}\n\
         \tTarget MSPT: {:.2} ms\n\n\
         -- System Details --\n\
         Details:\n\
         \tMinecraft Version: {}\n\
         \tServer Implementation: Rine (Rust)\n\
         \tOperating System: {} ({})\n\
         \tCPUs: {}\n",
        stall.as_secs_f64(),
        stats.target_mspt / 1000.0,
        stats.last_tick,
        stats.online_players,
        stats.target_mspt,
        stats.server_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
        cpus,
    )
}

/// Writes `report` to `<crash_dir>/crash-<YYYY-MM-DD_HH.MM.SS>-server.txt`.
pub fn write_crash_report(crash_dir: &Path, report: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(crash_dir)?;
    let ts = format_filename_timestamp(SystemTime::now());
    let path = crash_dir.join(format!("crash-{ts}-server.txt"));
    std::fs::write(&path, report)?;
    Ok(path)
}

/// Formats `SystemTime` as `YYYY-MM-DD_HH.MM.SS` UTC (matching `Util.getFilenameFormattedDateTime`).
pub fn format_filename_timestamp(now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs() as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    // Howard Hinnant civil-from-days algorithm (UTC proleptic Gregorian)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    format!("{year:04}-{m:02}-{d:02}_{hour:02}.{min:02}.{sec:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_triggers_and_writes_crash_report_on_stalled_tick() {
        let mut dir = std::env::temp_dir();
        dir.push(format!("rine_watchdog_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);

        let hb = WatchdogHeartbeat::new();
        hb.beat(42);
        let running = Arc::new(AtomicBool::new(true));
        let cfg = WatchdogConfig {
            max_tick_time_ms: 40,
            crash_dir: dir.clone(),
            exit_on_stall: false,
        };
        let hb_stats = hb.clone();
        let handle = spawn_watchdog(hb.clone(), running.clone(), cfg, move || WatchdogStats {
            server_version: rine_protocol::VERSION_NAME.into(),
            online_players: 3,
            last_tick: hb_stats.last_tick(),
            target_mspt: 50.0,
        })
        .expect("watchdog enabled");

        // Do not beat -> simulate stalled game thread exceeding 40 ms
        let deadline = Instant::now() + Duration::from_secs(2);
        while !handle.triggered() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(handle.triggered(), "watchdog must trigger on stalled tick");
        assert!(!running.load(Ordering::Acquire), "watchdog must stop running flag");

        let report_path = handle.last_report_path().expect("crash report path recorded");
        handle.join();

        let body = std::fs::read_to_string(&report_path).expect("crash report written to disk");
        assert!(body.contains("Watching Server"));
        assert!(body.contains("Last Tick: 42"));
        assert!(body.contains("Online Players: 3"));
        assert!(report_path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.starts_with("crash-") && n.ends_with("-server.txt")));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watchdog_disabled_when_max_tick_time_non_positive() {
        let hb = WatchdogHeartbeat::new();
        let running = Arc::new(AtomicBool::new(true));
        let cfg = WatchdogConfig {
            max_tick_time_ms: -1,
            crash_dir: std::env::temp_dir(),
            exit_on_stall: false,
        };
        assert!(spawn_watchdog(hb, running, cfg, || WatchdogStats {
            server_version: "26.3".into(),
            online_players: 0,
            last_tick: 0,
            target_mspt: 50.0,
        })
        .is_none());
    }
}
