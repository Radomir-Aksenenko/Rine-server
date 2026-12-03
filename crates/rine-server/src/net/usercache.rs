//! Vanilla `CachedUserNameToIdResolver` (`usercache.json`) username-to-UUID cache.
//!
//! Pure storage layer below `net` and `game`: maintains in-memory O(1) UUID and
//! case-insensitive name indices with MRU eviction (cap 1000) and 1-month
//! expiration, plus coalesced background disk persistence so game ticks never
//! perform synchronous file I/O or JSON serialization.

use ahash::AHashMap;
use parking_lot::{Condvar, Mutex};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// `Services.USERID_CACHE_FILE`.
pub const FILE_NAME: &str = "usercache.json";
/// `CachedUserNameToIdResolver.GAMEPROFILES_MRU_LIMIT`.
pub const MRU_LIMIT: usize = 1000;

#[derive(Clone, Debug)]
struct CacheEntry {
    uuid: Uuid,
    name: String,
    lower_name: String,
    expires_on: i64,
    last_access: u64,
}

#[derive(Serialize)]
#[allow(non_snake_case)]
struct WireEntry {
    uuid: String,
    name: String,
    expiresOn: String,
}

/// In-memory `CachedUserNameToIdResolver` state with flat indexed storage.
pub struct UserCache {
    entries: Vec<Option<CacheEntry>>,
    free: Vec<usize>,
    by_uuid: AHashMap<Uuid, usize>,
    by_name: AHashMap<String, usize>,
    op_count: u64,
}

impl UserCache {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            free: Vec::new(),
            by_uuid: AHashMap::new(),
            by_name: AHashMap::new(),
            op_count: 0,
        }
    }

    /// Loads `usercache.json` from `path` (`CachedUserNameToIdResolver` constructor).
    pub fn open(path: &Path) -> Self {
        let mut cache = Self::new();
        match fs::read_to_string(path) {
            Ok(text) => cache.load_from_str(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("Failed to load profile cache {}: {e}", path.display()),
        }
        cache
    }

    #[inline]
    fn next_op(&mut self) -> u64 {
        self.op_count = self.op_count.saturating_add(1);
        self.op_count
    }

    /// `CachedUserNameToIdResolver.safeAdd`.
    fn safe_add(&mut self, uuid: Uuid, name: String, expires_on: i64) {
        let access = self.next_op();
        let lower = name.to_ascii_lowercase();
        if let Some(&slot) = self.by_uuid.get(&uuid) {
            if let Some(old) = self.entries.get(slot).and_then(|e| e.as_ref()) {
                if old.lower_name != lower && self.by_name.get(&old.lower_name) == Some(&slot) {
                    self.by_name.remove(&old.lower_name);
                }
            }
            if let Some(slot_ref) = self.entries.get_mut(slot) {
                *slot_ref = Some(CacheEntry {
                    uuid,
                    name,
                    lower_name: lower.clone(),
                    expires_on,
                    last_access: access,
                });
            }
            self.by_name.insert(lower, slot);
            return;
        }
        let entry = CacheEntry {
            uuid,
            name,
            lower_name: lower.clone(),
            expires_on,
            last_access: access,
        };
        let slot = if let Some(s) = self.free.pop() {
            self.entries[s] = Some(entry);
            s
        } else {
            let s = self.entries.len();
            self.entries.push(Some(entry));
            s
        };
        self.by_uuid.insert(uuid, slot);
        self.by_name.insert(lower, slot);
    }

    /// Parses vanilla `usercache.json` and inserts entries in reverse order so
    /// index 0 keeps the highest `last_access` (`Lists.reverse(this.load())`).
    pub fn load_from_str(&mut self, text: &str) {
        let parsed: serde_json::Value = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!("Failed to parse usercache.json: {e}");
                return;
            }
        };
        let Some(arr) = parsed.as_array() else {
            return;
        };
        for elem in arr.iter().rev() {
            if let Some((uuid, name, expires_on)) = parse_json_entry(elem) {
                self.safe_add(uuid, name, expires_on);
            }
        }
    }

    /// `CachedUserNameToIdResolver.add` with explicit timestamp (epoch seconds).
    pub fn add_at(&mut self, uuid: Uuid, name: &str, now_secs: i64) {
        let expires = add_one_month(now_secs);
        self.safe_add(uuid, name.to_string(), expires);
    }

    /// `CachedUserNameToIdResolver.get(UUID)`: bumps MRU without checking expiration.
    pub fn get_by_uuid(&mut self, uuid: Uuid) -> Option<String> {
        let &slot = self.by_uuid.get(&uuid)?;
        let access = self.next_op();
        let entry = self.entries.get_mut(slot)?.as_mut()?;
        entry.last_access = access;
        Some(entry.name.clone())
    }

    /// `PlayerList.placeNewPlayer`: looks up previous name by UUID, records the
    /// new `(uuid, name)`, and returns `Some(old_name)` if the player renamed
    /// (case-insensitive comparison, matching `equalsIgnoreCase(oldName)`).
    pub fn record_login_at(&mut self, uuid: Uuid, name: &str, now_secs: i64) -> Option<String> {
        let old = self.get_by_uuid(uuid);
        self.add_at(uuid, name, now_secs);
        old.filter(|prev| !prev.eq_ignore_ascii_case(name))
    }

    /// `CachedUserNameToIdResolver.get(String)`: checks cache, evicts expired
    /// entries, and falls back to `NameAndId.createOffline` when offline-user
    /// resolution is enabled. Returns `(result, mutated)`.
    pub fn get_by_name_at(
        &mut self,
        name: &str,
        now_secs: i64,
        resolve_offline: bool,
    ) -> (Option<(String, Uuid)>, bool) {
        let lower = name.to_ascii_lowercase();
        let mut mutated = false;
        if let Some(&slot) = self.by_name.get(&lower) {
            if let Some(entry) = self.entries.get(slot).and_then(|e| e.as_ref()) {
                if now_secs >= entry.expires_on {
                    let old_uuid = entry.uuid;
                    let old_lower = entry.lower_name.clone();
                    self.by_uuid.remove(&old_uuid);
                    self.by_name.remove(&old_lower);
                    self.entries[slot] = None;
                    self.free.push(slot);
                    mutated = true;
                } else {
                    let out = (entry.name.clone(), entry.uuid);
                    let access = self.next_op();
                    if let Some(e) = self.entries.get_mut(slot).and_then(|e| e.as_mut()) {
                        e.last_access = access;
                    }
                    return (Some(out), false);
                }
            }
        }
        if resolve_offline {
            let uuid = offline_uuid(name);
            self.add_at(uuid, name, now_secs);
            return (Some((name.to_string(), uuid)), true);
        }
        (None, mutated)
    }

    /// Returns top `MRU_LIMIT` entries sorted by `last_access` descending.
    fn snapshot_top_mru(&self) -> Vec<WireEntry> {
        let mut active: Vec<&CacheEntry> = self
            .by_uuid
            .values()
            .filter_map(|&slot| self.entries.get(slot).and_then(|e| e.as_ref()))
            .collect();
        active.sort_unstable_by(|a, b| {
            b.last_access
                .cmp(&a.last_access)
                .then_with(|| a.uuid.cmp(&b.uuid))
        });
        active.truncate(MRU_LIMIT);
        active
            .into_iter()
            .map(|e| WireEntry {
                uuid: e.uuid.to_string(),
                name: e.name.clone(),
                expiresOn: format_date(e.expires_on),
            })
            .collect()
    }

    /// Writes `usercache.json` synchronously to `path`.
    pub fn save_blocking(&self, path: &Path) {
        let items = self.snapshot_top_mru();
        write_wire_entries(path, &items);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.by_uuid.len()
    }
}

fn write_wire_entries(path: &Path, items: &[WireEntry]) {
    let text = match serde_json::to_string(items) {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("Failed to serialize {}: {e}", path.display());
            return;
        }
    };
    let tmp = path.with_extension("json.tmp");
    if fs::write(&tmp, &text).is_ok() {
        if fs::rename(&tmp, path).is_ok() {
            return;
        }
        let _ = fs::remove_file(&tmp);
    }
    if let Err(e) = fs::write(path, text) {
        tracing::warn!("Failed to save {}: {e}", path.display());
    }
}

fn parse_json_entry(elem: &serde_json::Value) -> Option<(Uuid, String, i64)> {
    let obj = elem.as_object()?;
    let uuid_str = obj.get("uuid")?.as_str()?;
    let uuid = Uuid::parse_str(uuid_str).ok()?;
    let name = obj.get("name")?.as_str()?.to_string();
    let expires_str = obj.get("expiresOn")?.as_str()?;
    let expires_on = parse_date(expires_str)?;
    Some((uuid, name, expires_on))
}

pub fn offline_uuid(name: &str) -> Uuid {
    use md5::{Digest, Md5};
    let mut h: [u8; 16] = Md5::digest(format!("OfflinePlayer:{name}").as_bytes()).into();
    h[6] = (h[6] & 0x0f) | 0x30;
    h[8] = (h[8] & 0x3f) | 0x80;
    Uuid::from_bytes(h)
}

#[inline]
pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn is_leap_year(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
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

fn split_utc(epoch: i64) -> (i64, i64, i64, i64, i64, i64) {
    let days = epoch.div_euclid(86400);
    let rem = epoch.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// Vanilla `Calendar.add(Calendar.MONTH, 1)` in UTC.
pub fn add_one_month(epoch: i64) -> i64 {
    let (y, m, d, h, mi, s) = split_utc(epoch);
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    let nd = d.min(days_in_month(ny, nm));
    days_from_civil(ny, nm, nd) * 86400 + h * 3600 + mi * 60 + s
}

/// Vanilla `SimpleDateFormat("yyyy-MM-dd HH:mm:ss Z", Locale.ROOT)` (UTC).
pub fn format_date(epoch: i64) -> String {
    let (y, m, d, h, mi, s) = split_utc(epoch);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}:{s:02} +0000")
}

/// Parses `yyyy-MM-dd HH:mm:ss Z` into epoch seconds.
pub fn parse_date(s: &str) -> Option<i64> {
    let mut it = s.split_whitespace();
    let date = it.next()?;
    let time = it.next()?;
    let zone = it.next()?;
    if it.next().is_some() {
        return None;
    }
    let mut dp = date.split('-');
    let y: i64 = dp.next()?.parse().ok()?;
    let m: i64 = dp.next()?.parse().ok()?;
    let d: i64 = dp.next()?.parse().ok()?;
    if dp.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let mut tp = time.split(':');
    let h: i64 = tp.next()?.parse().ok()?;
    let mi: i64 = tp.next()?.parse().ok()?;
    let sec: i64 = tp.next()?.parse().ok()?;
    if tp.next().is_some() || !(0..24).contains(&h) || !(0..60).contains(&mi) || !(0..60).contains(&sec) {
        return None;
    }
    if zone.len() != 5 {
        return None;
    }
    let sign = match zone.as_bytes()[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let zv: i64 = zone[1..].parse().ok()?;
    let off = sign * ((zv / 100) * 3600 + (zv % 100) * 60);
    Some(days_from_civil(y, m, d) * 86400 + h * 3600 + mi * 60 + sec - off)
}

// ---------------------------------------------------------------------------
// Global server singleton with coalesced background writer
// ---------------------------------------------------------------------------

struct GlobalUserCache {
    inner: Mutex<UserCache>,
    path: Option<PathBuf>,
    dirty_gen: AtomicU64,
    saved_gen: AtomicU64,
    wake_lock: Mutex<()>,
    wake_cv: Condvar,
}

impl GlobalUserCache {
    fn new_in_memory() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(UserCache::new()),
            path: None,
            dirty_gen: AtomicU64::new(0),
            saved_gen: AtomicU64::new(0),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
        })
    }

    fn new_persistent(path: PathBuf) -> Arc<Self> {
        let cache = UserCache::open(&path);
        let arc = Arc::new(Self {
            inner: Mutex::new(cache),
            path: Some(path),
            dirty_gen: AtomicU64::new(0),
            saved_gen: AtomicU64::new(0),
            wake_lock: Mutex::new(()),
            wake_cv: Condvar::new(),
        });
        let bg = Arc::clone(&arc);
        let _ = std::thread::Builder::new()
            .name("usercache-io".into())
            .spawn(move || bg.writer_loop());
        arc
    }

    #[inline]
    fn mark_dirty(&self) {
        if self.path.is_none() {
            return;
        }
        self.dirty_gen.fetch_add(1, Ordering::Release);
        self.wake_cv.notify_one();
    }

    fn add_profile(&self, uuid: Uuid, name: &str) {
        self.inner.lock().add_at(uuid, name, now_secs());
        self.mark_dirty();
    }

    fn record_login_profile(&self, uuid: Uuid, name: &str) -> Option<String> {
        let renamed = self.inner.lock().record_login_at(uuid, name, now_secs());
        self.mark_dirty();
        renamed
    }

    fn resolve_by_name(&self, name: &str, resolve_offline: bool) -> Option<(String, Uuid)> {
        let (res, mutated) = self
            .inner
            .lock()
            .get_by_name_at(name, now_secs(), resolve_offline);
        if mutated {
            self.mark_dirty();
        }
        res
    }

    fn resolve_by_uuid(&self, uuid: Uuid) -> Option<String> {
        self.inner.lock().get_by_uuid(uuid)
    }

    fn writer_loop(&self) {
        let Some(path) = &self.path else { return };
        loop {
            let mut guard = self.wake_lock.lock();
            while self.dirty_gen.load(Ordering::Acquire) == self.saved_gen.load(Ordering::Acquire) {
                self.wake_cv.wait(&mut guard);
            }
            drop(guard);
            let target = self.dirty_gen.load(Ordering::Acquire);
            let items = self.inner.lock().snapshot_top_mru();
            write_wire_entries(path, &items);
            self.saved_gen.store(target, Ordering::Release);
        }
    }

    fn flush(&self) {
        let Some(path) = &self.path else { return };
        let target = self.dirty_gen.load(Ordering::Acquire);
        if target != self.saved_gen.load(Ordering::Acquire) {
            let items = self.inner.lock().snapshot_top_mru();
            write_wire_entries(path, &items);
            self.saved_gen.store(target, Ordering::Release);
        }
    }
}

static GLOBAL: OnceLock<Arc<GlobalUserCache>> = OnceLock::new();

#[inline]
fn global() -> &'static Arc<GlobalUserCache> {
    GLOBAL.get_or_init(GlobalUserCache::new_in_memory)
}

/// Initializes the global `usercache.json` store and its background writer.
/// Call once at server startup (`DedicatedServer` + `Services`).
pub fn init(path: PathBuf) {
    let _ = GLOBAL.set(GlobalUserCache::new_persistent(path));
}

/// Records a player profile in `usercache.json` and schedules background save.
pub fn add(uuid: Uuid, name: &str) {
    global().add_profile(uuid, name);
}

/// `PlayerList.placeNewPlayer`: records login and returns `Some(old_name)` if
/// the player joined under a different name than previously cached for `uuid`.
pub fn record_login(uuid: Uuid, name: &str) -> Option<String> {
    global().record_login_profile(uuid, name)
}

/// `CachedUserNameToIdResolver.get(String)`: resolves a player profile by name
/// (case-insensitive), evicting expired entries and optionally creating offline
/// profiles when `resolve_offline` is enabled.
pub fn get_by_name(name: &str, resolve_offline: bool) -> Option<(String, Uuid)> {
    global().resolve_by_name(name, resolve_offline)
}

/// Resolves a cached username by UUID from `usercache.json`.
pub fn get_by_uuid(uuid: Uuid) -> Option<String> {
    global().resolve_by_uuid(uuid)
}

/// Flushes any pending `usercache.json` changes synchronously on server shutdown.
pub fn flush() {
    if let Some(g) = GLOBAL.get() {
        g.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_roundtrip_and_month_addition_match_java_calendar() {
        // 2026-01-31 15:30:45 +0000 -> +1 month clamps to 2026-02-28 15:30:45 +0000
        let jan31 = parse_date("2026-01-31 15:30:45 +0000").expect("valid date");
        assert_eq!(format_date(jan31), "2026-01-31 15:30:45 +0000");
        assert_eq!(format_date(add_one_month(jan31)), "2026-02-28 15:30:45 +0000");

        // Leap year: 2028-01-31 -> 2028-02-29
        let leap_jan31 = parse_date("2028-01-31 08:00:00 +0000").expect("valid date");
        assert_eq!(format_date(add_one_month(leap_jan31)), "2028-02-29 08:00:00 +0000");

        // Year rollover: 2026-12-15 -> 2027-01-15
        let dec15 = parse_date("2026-12-15 23:59:59 +0000").expect("valid date");
        assert_eq!(format_date(add_one_month(dec15)), "2027-01-15 23:59:59 +0000");

        // Timezone offset parsing (+0300 is 3 hours ahead of UTC)
        let tz = parse_date("2026-06-01 15:00:00 +0300").expect("valid tz");
        assert_eq!(format_date(tz), "2026-06-01 12:00:00 +0000");
    }

    #[test]
    fn login_rename_detection_and_expiration_eviction() {
        let mut cache = UserCache::new();
        let id = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
        let t0 = parse_date("2026-06-01 12:00:00 +0000").expect("t0");

        // First login: not renamed
        assert_eq!(cache.record_login_at(id, "Steve", t0), None);
        // Same name with different casing: equalsIgnoreCase -> not renamed
        assert_eq!(cache.record_login_at(id, "steve", t0 + 10), None);
        // Renamed to Alex: returns previous cached name
        assert_eq!(cache.record_login_at(id, "Alex", t0 + 20), Some("steve".to_string()));

        // Case-insensitive lookup before expiration succeeds
        let (found, mutated) = cache.get_by_name_at("ALEX", t0 + 100, false);
        assert_eq!(found, Some(("Alex".to_string(), id)));
        assert!(!mutated);

        // Old name was replaced on rename
        let (old_found, _) = cache.get_by_name_at("steve", t0 + 100, false);
        assert_eq!(old_found, None);

        // Lookup at or after expiration evicts entry and marks mutated
        let expired_t = add_one_month(t0 + 20);
        let (after_exp, mutated) = cache.get_by_name_at("alex", expired_t, false);
        assert_eq!(after_exp, None);
        assert!(mutated);
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn offline_fallback_creates_and_caches_offline_uuid() {
        let mut cache = UserCache::new();
        let t0 = parse_date("2026-06-01 12:00:00 +0000").expect("t0");
        let (res, mutated) = cache.get_by_name_at("Notch", t0, true);
        let expected_uuid = offline_uuid("Notch");
        assert_eq!(res, Some(("Notch".to_string(), expected_uuid)));
        assert!(mutated);
        assert_eq!(cache.get_by_uuid(expected_uuid), Some("Notch".to_string()));
    }

    #[test]
    fn mru_order_cap_and_disk_roundtrip() {
        let mut path = std::env::temp_dir();
        path.push(format!("rine_usercache_test_{}.json", std::process::id()));
        let _ = fs::remove_file(&path);

        let t0 = parse_date("2026-06-01 12:00:00 +0000").expect("t0");
        let mut cache = UserCache::new();
        for i in 0..(MRU_LIMIT + 25) {
            let uuid = Uuid::from_u128(i as u128 + 1);
            cache.add_at(uuid, &format!("Player{i}"), t0);
        }
        // Touch Player0 so it becomes the most recently used entry despite being added first
        let p0 = Uuid::from_u128(1);
        assert_eq!(cache.get_by_uuid(p0), Some("Player0".to_string()));

        cache.save_blocking(&path);
        let raw = fs::read_to_string(&path).expect("saved usercache.json");
        let arr: Vec<serde_json::Value> = serde_json::from_str(&raw).expect("valid json");
        assert_eq!(arr.len(), MRU_LIMIT);
        assert_eq!(arr[0].get("name").and_then(|v| v.as_str()), Some("Player0"));
        assert_eq!(
            arr[0].get("expiresOn").and_then(|v| v.as_str()),
            Some("2026-07-01 12:00:00 +0000")
        );

        // Reload and verify MRU order is preserved via reverse-order loading
        let mut reloaded = UserCache::open(&path);
        assert_eq!(reloaded.len(), MRU_LIMIT);
        assert_eq!(reloaded.get_by_uuid(p0), Some("Player0".to_string()));
        // Player1..Player25 were evicted because they were oldest
        assert_eq!(reloaded.get_by_uuid(Uuid::from_u128(2)), None);

        let _ = fs::remove_file(&path);
    }
}
