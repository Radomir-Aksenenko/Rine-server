//! /stopwatch (`StopwatchCommand`, `Stopwatches`).
//!
//! Persisted in `data/minecraft/stopwatches.dat` (`Stopwatches.java`), storing
//! each stopwatch's accumulated elapsed milliseconds.

use crate::game::cmd::{lit, Commands, Ctx};
use crate::game::Game;
use rine_command::error::java_double;
use rine_command::{CmdError, CmdResult};
use rine_protocol::text::Text;
use std::collections::BTreeMap;

pub fn register(c: &mut Commands) {
    c.exec("stopwatch create id", create);
    c.exec("stopwatch query id", |x| query(x, 1.0));
    c.exec("stopwatch query id scale", query_scaled);
    c.exec("stopwatch restart id", restart);
    c.exec("stopwatch remove id", remove);
}

/// Vanilla `Stopwatch(long creationTime, long accumulatedElapsedTime)`.
#[derive(Clone, Copy, Debug)]
pub struct Stopwatch {
    pub creation_ms: i64,
    pub accumulated_ms: i64,
}

impl Stopwatch {
    #[inline]
    pub fn elapsed_ms(self, now_ms: i64) -> i64 {
        self.accumulated_ms.saturating_add(now_ms.saturating_sub(self.creation_ms))
    }
}

/// Stopwatches by id (`Stopwatches.java`).
#[derive(Default)]
pub struct State {
    pub watches: BTreeMap<String, Stopwatch>,
    pub dirty: bool,
}

impl State {
    /// `Stopwatches.pack`: maps each id to its current elapsed milliseconds.
    pub fn pack_saved(&self) -> BTreeMap<String, i64> {
        let now = now_ms();
        self.watches.iter().map(|(id, sw)| (id.clone(), sw.elapsed_ms(now))).collect()
    }

    /// `Stopwatches.unpack`: restores saved elapsed milliseconds against current wall time.
    pub fn load_saved(&mut self, saved: &BTreeMap<String, i64>) {
        self.watches.clear();
        let now = now_ms();
        for (id, &acc) in saved {
            self.watches.insert(id.clone(), Stopwatch { creation_ms: now, accumulated_ms: acc });
        }
        self.dirty = false;
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Elapsed seconds of a stopwatch (`Stopwatch.elapsedSeconds`), `None`
/// when it does not exist.
pub fn elapsed_seconds(g: &Game, id: &str) -> Option<f64> {
    let now = now_ms();
    g.cs.stopwatch.watches.get(id).map(|sw| sw.elapsed_ms(now) as f64 / 1000.0)
}

fn create(x: &mut Ctx) -> CmdResult<i32> {
    let id = x.id("id")?.to_string();
    if x.g.cs.stopwatch.watches.contains_key(&id) {
        return Err(CmdError::tr("commands.stopwatch.already_exists", vec![lit(&id)]));
    }
    x.g.cs.stopwatch.watches.insert(id.clone(), Stopwatch { creation_ms: now_ms(), accumulated_ms: 0 });
    x.g.cs.stopwatch.dirty = true;
    x.success(Text::tr("commands.stopwatch.create.success", vec![lit(&id)]), true);
    Ok(1)
}

fn query(x: &mut Ctx, scale: f64) -> CmdResult<i32> {
    let id = x.id("id")?.to_string();
    let Some(elapsed) = elapsed_seconds(x.g, &id) else {
        return Err(CmdError::tr("commands.stopwatch.does_not_exist", vec![lit(&id)]));
    };
    x.success(Text::tr("commands.stopwatch.query", vec![lit(&id), lit(java_double(elapsed))]), true);
    Ok((elapsed * scale) as i32)
}

fn query_scaled(x: &mut Ctx) -> CmdResult<i32> {
    let scale = x.double("scale")?;
    query(x, scale)
}

fn restart(x: &mut Ctx) -> CmdResult<i32> {
    let id = x.id("id")?.to_string();
    let Some(slot) = x.g.cs.stopwatch.watches.get_mut(&id) else {
        return Err(CmdError::tr("commands.stopwatch.does_not_exist", vec![lit(&id)]));
    };
    *slot = Stopwatch { creation_ms: now_ms(), accumulated_ms: 0 };
    x.g.cs.stopwatch.dirty = true;
    x.success(Text::tr("commands.stopwatch.restart.success", vec![lit(&id)]), true);
    Ok(1)
}

fn remove(x: &mut Ctx) -> CmdResult<i32> {
    let id = x.id("id")?.to_string();
    if x.g.cs.stopwatch.watches.remove(&id).is_none() {
        return Err(CmdError::tr("commands.stopwatch.does_not_exist", vec![lit(&id)]));
    }
    x.g.cs.stopwatch.dirty = true;
    x.success(Text::tr("commands.stopwatch.remove.success", vec![lit(&id)]), true);
    Ok(1)
}
