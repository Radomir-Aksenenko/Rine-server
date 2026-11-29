//! Bridge between live `game::Player` state and the `crate::playerdata`
//! persistence snapshots.

use super::player::Player;
use super::Game;
use crate::game::cmd::commands::effect::Effect;
use crate::game::cmd::commands::world::Respawn;
use crate::playerdata::{EffectData, ItemData, PlayerData, RespawnData, SlotData, SLOTS, VERSION};
use crate::stack::Stack;

/// Snapshot of `p` on the game thread. `exhaustion`, XP and active effects come
/// from the survival/command subsystems.
pub fn capture(p: &Player, exhaustion: f32, xp: (i32, f32, i32), active_effects: &[Effect]) -> PlayerData {
    let slots = p
        .inv
        .slots
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.is_empty())
        .map(|(i, s)| SlotData { slot: i as u8, item: ItemData::of(s) })
        .collect();
    let effects = active_effects
        .iter()
        .map(|e| EffectData {
            id: e.id.clone(),
            amplifier: e.amp,
            duration: e.dur,
            ambient: e.ambient,
            show_particles: e.visible,
            show_icon: e.show_icon,
        })
        .collect();
    PlayerData {
        version: VERSION,
        respawn: p.respawn.map(|r| RespawnData {
            dimension: "minecraft:overworld".into(),
            pos: r.pos,
            yaw: r.yaw,
            pitch: r.pitch,
            forced: r.forced,
        }),
        pos: p.pos,
        yaw: p.yaw,
        pitch: p.pitch,
        gamemode: p.gamemode,
        health: p.health,
        food: p.food,
        saturation: p.saturation,
        exhaustion,
        held: p.held,
        slots,
        cursor: (!p.inv.cursor.is_empty()).then(|| ItemData::of(&p.inv.cursor)),
        ender: super::containers::ender_items(p.uuid)
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, s)| SlotData { slot: i as u8, item: ItemData::of(s) })
            .collect(),
        xp_level: xp.0,
        xp_progress: xp.1,
        xp_total: xp.2,
        absorption: p.absorption,
        fire_ticks: p.fire_ticks,
        effects,
    }
}

/// Puts saved state onto a freshly constructed player. The caller sends the
/// packets afterwards, so the client sees the restored inventory and position.
/// Health 0 (died offline) comes back as full health.
pub fn apply(p: &mut Player, d: &PlayerData) {
    // a player who logged out dead comes back at the spawn point (kept from Player::new)
    if d.health > 0.0 {
        p.pos = d.pos;
        p.sent_pos = d.pos;
        p.fall_distance = 0.0;
        p.yaw = d.yaw;
        p.pitch = d.pitch;
    }
    p.respawn = d.respawn.as_ref().map(|r| Respawn { pos: r.pos, yaw: r.yaw, pitch: r.pitch, forced: r.forced });
    p.gamemode = d.gamemode;
    p.health = if d.health > 0.0 { d.health.max(0.0) } else { 20.0 };
    p.absorption = d.absorption.max(0.0);
    p.fire_ticks = d.fire_ticks.max(0);
    p.food = d.food.clamp(0, 20);
    p.saturation = d.saturation.clamp(0.0, 20.0);
    p.held = d.held.min(8);
    for s in &d.slots {
        let i = s.slot as usize;
        if i >= SLOTS {
            continue;
        }
        match s.item.stack() {
            Some(st) => p.inv.slots[i] = st,
            None => tracing::warn!("playerdata {}: unknown item {}", p.name, s.item.id),
        }
    }
    p.inv.cursor = d.cursor.as_ref().and_then(|c| c.stack()).unwrap_or(Stack::EMPTY);
    let mut ender = vec![Stack::EMPTY; 27];
    for s in &d.ender {
        if let (Some(st), true) = (s.item.stack(), (s.slot as usize) < 27) {
            ender[s.slot as usize] = st;
        }
    }
    super::containers::set_ender(p.uuid, ender);
}

/// Saves one player. `exhaustion`, XP and active effects are captured synchronously.
pub fn save_player(world_dir: &str, p: &Player, exhaustion: f32, xp: (i32, f32, i32), active_effects: &[Effect], sync: bool) {
    let data = capture(p, exhaustion, xp, active_effects);
    if sync {
        crate::playerdata::store_sync(world_dir, p.uuid, data);
    } else {
        crate::playerdata::store_async(world_dir, p.uuid, data, |job| {
            super::world::spawn_background(job);
        });
    }
}

/// Saves every online player (periodic save and shutdown).
pub fn save_all(g: &Game, sync: bool) {
    let dir = &g.shared.config.world_dir;
    for p in g.players.iter().flatten() {
        let exh = super::survival::exhaustion_of(p.slot, p.eid);
        let xp = super::cmd::commands::experience::snapshot(p.eid);
        let fx = g.cs.effect.active_effects(p.eid);
        save_player(dir, p, exh, xp, fx, sync);
    }
}
