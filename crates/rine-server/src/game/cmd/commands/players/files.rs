//! JSON list files in the vanilla layout (`StoredUserList`) and the
//! `BanListEntry.DATE_FORMAT` date strings. Dates are written in UTC
//! (`+0000`); the server has no time zone database.

use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = (if z >= 0 { z } else { z - 146096 }) / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn split(epoch: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = epoch.div_euclid(86400);
    let rem = epoch.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// `yyyy-MM-dd HH:mm:ss Z` (UTC).
pub fn format_date(epoch: i64) -> String {
    let (y, m, d, h, mi, s) = split(epoch);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02} +0000")
}

/// `yyyy-MM-dd 'at' HH:mm:ss z` (the expiration line of the disconnect text).
pub fn format_expiry(epoch: i64) -> String {
    let (y, m, d, h, mi, s) = split(epoch);
    format!("{y:04}-{m:02}-{d:02} at {h:02}:{mi:02}:{s:02} UTC")
}

/// Parses `yyyy-MM-dd HH:mm:ss Z` into epoch seconds.
pub fn parse_date(s: &str) -> Option<i64> {
    let mut it = s.split_whitespace();
    let date = it.next()?;
    let time = it.next()?;
    let zone = it.next()?;
    let mut dp = date.split('-').map(|v| v.parse::<i64>().ok());
    let (y, m, d) = (dp.next()??, dp.next()??, dp.next()??);
    let mut tp = time.split(':').map(|v| v.parse::<i64>().ok());
    let (h, mi, sec) = (tp.next()??, tp.next()??, tp.next()??);
    let sign = match zone.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let zv: i64 = zone[1..].parse().ok()?;
    let off = sign * ((zv / 100) * 3600 + (zv % 100) * 60);
    Some(days_from_civil(y, m, d) * 86400 + h * 3600 + mi * 60 + sec - off)
}

/// Reads a vanilla list file. Missing file: empty. Unreadable JSON is moved
/// to `<file>.backup` (vanilla `StoredUserList.load`).
/// If a background write for `file` is still in-flight, flushes first so
/// `/whitelist reload` never observes stale pre-write disk contents.
pub fn read_list(file: &str) -> Vec<Value> {
    if let Some(w) = WRITER.get() {
        if w.has_pending_file(file) {
            w.flush();
        }
    }
    read_list_raw(file)
}

fn read_list_raw(file: &str) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    match serde_json::from_str::<Value>(&text) {
        Ok(Value::Array(v)) => v,
        Ok(_) => Vec::new(),
        Err(e) => {
            tracing::warn!("Unable to read file {file}, backing it up: {e}");
            let _ = std::fs::rename(file, format!("{file}.backup"));
            Vec::new()
        }
    }
}

/// Spawns an off-tick background read of a JSON list file for non-blocking reloads.
#[allow(dead_code)]
pub fn spawn_read_list(file: String) -> crossbeam_channel::Receiver<Vec<Value>> {
    let (tx, rx) = crossbeam_channel::bounded(1);
    let _ = std::thread::Builder::new()
        .name("admin-lists-read".into())
        .spawn(move || {
            let list = read_list(&file);
            let _ = tx.send(list);
        });
    rx
}

type SerializeJob = Box<dyn FnOnce() -> Option<String> + Send>;

struct BgWriter {
    pending: Mutex<HashMap<String, SerializeJob>>,
    in_flight: Mutex<HashMap<String, usize>>,
    dirty_gen: AtomicU64,
    saved_gen: AtomicU64,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
    done_cv: Condvar,
}

impl BgWriter {
    fn spawn() -> Arc<Self> {
        let arc = Arc::new(Self {
            pending: Mutex::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            dirty_gen: AtomicU64::new(0),
            saved_gen: AtomicU64::new(0),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
            done_cv: Condvar::new(),
        });
        let bg = Arc::clone(&arc);
        let _ = std::thread::Builder::new()
            .name("admin-lists-io".into())
            .spawn(move || bg.worker_loop());
        arc
    }

    fn has_pending_file(&self, file: &str) -> bool {
        self.pending.lock().contains_key(file) || self.in_flight.lock().contains_key(file)
    }

    fn enqueue(&self, file: String, job: SerializeJob) {
        *self.in_flight.lock().entry(file.clone()).or_insert(0) += 1;
        self.pending.lock().insert(file, job);
        self.dirty_gen.fetch_add(1, Ordering::Release);
        self.wake_cv.notify_one();
    }

    fn worker_loop(&self) {
        loop {
            let mut guard = self.wake_lock.lock();
            while self.dirty_gen.load(Ordering::Acquire) == self.saved_gen.load(Ordering::Acquire) {
                self.wake_cv.wait(&mut guard);
            }
            drop(guard);
            let target = self.dirty_gen.load(Ordering::Acquire);
            let batch: Vec<(String, SerializeJob)> = {
                let mut map = self.pending.lock();
                map.drain().collect()
            };
            for (file, job) in batch {
                if let Some(text) = job() {
                    write_atomic(&file, &text);
                }
                let mut fl = self.in_flight.lock();
                if let Some(cnt) = fl.get_mut(&file) {
                    *cnt = cnt.saturating_sub(1);
                    if *cnt == 0 {
                        fl.remove(&file);
                    }
                }
            }
            self.saved_gen.store(target, Ordering::Release);
            let _g = self.wake_lock.lock();
            self.done_cv.notify_all();
        }
    }

    fn flush(&self) {
        let target = self.dirty_gen.load(Ordering::Acquire);
        let mut guard = self.wake_lock.lock();
        while self.saved_gen.load(Ordering::Acquire) < target {
            self.done_cv.wait(&mut guard);
        }
    }
}

static WRITER: OnceLock<Arc<BgWriter>> = OnceLock::new();

#[inline]
fn writer() -> &'static Arc<BgWriter> {
    WRITER.get_or_init(BgWriter::spawn)
}

fn write_atomic(file: &str, text: &str) {
    let path = Path::new(file);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, text).is_ok() {
        if std::fs::rename(&tmp, path).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&tmp);
    }
    if let Err(e) = std::fs::write(path, text) {
        tracing::warn!("Could not save {file}: {e}");
    }
}

/// Schedules an asynchronous pretty-JSON list write off the game tick
/// (Gson layout: 2 spaces, `"k": v`). Serialization and file I/O run on the
/// background `admin-lists-io` thread.
pub fn write_list<T: Serialize + Send + 'static>(file: &str, items: Vec<T>) {
    let path = file.to_string();
    let path_for_log = path.clone();
    writer().enqueue(
        path,
        Box::new(move || match serde_json::to_string_pretty(&items) {
            Ok(text) => Some(text),
            Err(e) => {
                tracing::warn!("Could not serialise {path_for_log}: {e}");
                None
            }
        }),
    );
}

/// Schedules an asynchronous `ops.txt` write off the game tick.
pub fn write_ops_txt(file: &str, ops: Vec<String>) {
    let path = file.to_string();
    writer().enqueue(
        path,
        Box::new(move || {
            let mut t = String::from("# operators, one nickname per line\n");
            for o in ops {
                t.push_str(&o);
                t.push('\n');
            }
            Some(t)
        }),
    );
}

/// Blocks until all queued admin-list background writes have finished.
pub fn flush() {
    if let Some(w) = WRITER.get() {
        w.flush();
    }
}

/// `JsonObject.get(key).getAsString()` when present.
pub fn str_field(o: &Value, key: &str) -> Option<String> {
    o.get(key).and_then(|v| v.as_str()).map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize)]
    struct Entry {
        name: String,
    }

    #[test]
    fn off_tick_write_list_is_visible_to_read_list_and_backs_up_corrupt_json() {
        let dir = std::env::temp_dir().join(format!("rine-admin-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let wl = dir.join("whitelist.json");
        let wl_s = wl.to_string_lossy().into_owned();
        write_list(&wl_s, vec![Entry { name: "Alex".into() }]);
        // `read_list` flushes any pending write for `wl_s` automatically
        let rows = read_list(&wl_s);
        assert_eq!(rows.len(), 1);
        assert_eq!(str_field(&rows[0], "name").as_deref(), Some("Alex"));

        let ops_txt = dir.join("ops.txt");
        write_ops_txt(&ops_txt.to_string_lossy(), vec!["Steve".into()]);
        flush();
        assert!(std::fs::read_to_string(&ops_txt).unwrap().contains("Steve"));

        let corrupt = dir.join("bad.json");
        std::fs::write(&corrupt, "{not valid json").unwrap();
        assert!(read_list(&corrupt.to_string_lossy()).is_empty());
        assert!(dir.join("bad.json.backup").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
