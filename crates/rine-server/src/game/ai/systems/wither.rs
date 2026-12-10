//! Vanilla 26.3 `WitherBoss` (`net.minecraft.world.entity.boss.wither.WitherBoss`),
//! `WitherSkull` (`WitherSkull.java`), and `ServerBossEvent` lifecycle.

use super::super::mobs::{next_f32, next_int, ROLE_UNDEAD};
use super::super::path_type::BlockLookup;
use super::super::sense::{dist_sq, has_line_of_sight, MobTarget, PlayerIndex};
use super::super::spatial::MobSpatialGrid;
use crate::out;
use ahash::{AHashMap, AHashSet};
use bytes::Bytes;
use rine_protocol::text::Text;
use rine_protocol::Writer;
use std::sync::OnceLock;
use uuid::Uuid;

/// Vanilla `WitherBoss.INVULNERABLE_TICKS` (220 ticks = 11 seconds).
pub const INVULNERABLE_TICKS: i32 = 220;
/// Vanilla `LevelEvent.SOUND_WITHER_BLOCK_BREAK`.
pub const LEVEL_EVENT_BLOCK_BREAK: i32 = 1022;
/// Vanilla `LevelEvent.SOUND_WITHER_BOSS_SPAWN`.
pub const LEVEL_EVENT_BOSS_SPAWN: i32 = 1023;
/// Vanilla `LevelEvent.SOUND_WITHER_BOSS_SHOOT`.
pub const LEVEL_EVENT_BOSS_SHOOT: i32 = 1024;

const C_BOSS_EVENT: i32 = 9;
const BOSS_OP_ADD: i32 = 0;
const BOSS_OP_REMOVE: i32 = 1;
const BOSS_OP_PROGRESS: i32 = 2;
const BOSS_OP_NAME: i32 = 3;
const BOSS_COLOR_PURPLE: i32 = 5;
const BOSS_OVERLAY_PROGRESS: i32 = 0;
const BOSS_FLAG_DARKEN_SCREEN: u8 = 0x01;

/// Per-Wither runtime state boxed on `MobState` (zero overhead on non-Wither mobs).
#[derive(Clone, Debug, Default)]
pub struct WitherState {
    /// `DATA_ID_INV` (index 19), saved as NBT `Invul`.
    pub invuln: i32,
    /// `DATA_TARGET_A/B/C` (indices 16, 17, 18): center, side 1, side 2 entity IDs.
    pub targets: [i32; 3],
    /// Next tick each side head (0 = head B, 1 = head C) updates targeting/firing.
    pub next_head_update: [u64; 2],
    /// Consecutive idle updates per side head; > 15 fires a blue skull on Normal/Hard.
    pub idle_head_updates: [i32; 2],
    /// Countdown (20 -> 0) after taking damage before breaking surrounding blocks.
    pub destroy_blocks_tick: i32,
    pub sent_invuln: i32,
    pub sent_targets: [i32; 3],
}

impl WitherState {
    /// Vanilla `WitherBoss.makeInvulnerable`.
    #[inline]
    pub fn make_invulnerable(&mut self, max_health: f32) -> f32 {
        self.invuln = INVULNERABLE_TICKS;
        max_health / 3.0
    }

    /// Vanilla `WitherBoss.isPowered`: half health or below enables Wither Armor.
    #[inline]
    pub fn is_powered(health: f32, max_health: f32) -> bool {
        health <= max_health * 0.5
    }

    /// Vanilla `WitherBoss.hurtServer` side effects: arm block breaking and nudge idle heads.
    #[inline]
    pub fn on_hurt(&mut self) {
        if self.destroy_blocks_tick <= 0 {
            self.destroy_blocks_tick = 20;
        }
        self.idle_head_updates[0] = self.idle_head_updates[0].saturating_add(3);
        self.idle_head_updates[1] = self.idle_head_updates[1].saturating_add(3);
    }

    /// Vanilla `WitherBoss` boss bar progress (`0.0..=1.0`).
    #[inline]
    pub fn boss_progress(&self, health: f32, max_health: f32) -> f32 {
        if self.invuln > 0 {
            (1.0 - self.invuln as f32 / INVULNERABLE_TICKS as f32).clamp(0.0, 1.0)
        } else if max_health > 0.0 {
            (health / max_health).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

/// Output of one `WitherBoss` tick step, drained on main thread.
#[derive(Default)]
pub struct WitherTickOut {
    pub spawn_explode: Option<[f64; 3]>,
    pub spawn_sound: bool,
    pub break_blocks: bool,
    pub side_shots: [Option<([f64; 3], [f64; 3], bool)>; 2],
}

struct WitherLut {
    /// Indexed by block state id: `!is_air && !#minecraft:wither_immune`.
    can_destroy_state: Vec<bool>,
    /// Indexed by entity type id: `#minecraft:wither_friends`.
    wither_friend_ent: Vec<bool>,
    /// Indexed by block state id: `WitherRoseBlock.mayPlaceOn`.
    wither_rose_support: Vec<bool>,
}

static WITHER_LUT: OnceLock<WitherLut> = OnceLock::new();

fn lut() -> &'static WitherLut {
    WITHER_LUT.get_or_init(|| {
        let d = rine_data::get();
        let blocks = &d.blocks;

        let mut immune_blocks = vec![false; blocks.blocks.len()];
        if let Some(names) = d.registries.tags.get("minecraft:block").and_then(|t| t.get("minecraft:wither_immune")) {
            for name in names {
                if let Some(bi) = blocks.block(name) {
                    if let Some(slot) = immune_blocks.get_mut(bi.id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        let can_destroy_state = blocks
            .states
            .iter()
            .map(|st| {
                let is_air = (st.flags & rine_data::blocks::flag::AIR) != 0;
                !is_air && !immune_blocks.get(st.block as usize).copied().unwrap_or(false)
            })
            .collect();

        let mut dirt_blocks = vec![false; blocks.blocks.len()];
        if let Some(names) = d.registries.tags.get("minecraft:block").and_then(|t| t.get("minecraft:dirt")) {
            for name in names {
                if let Some(bi) = blocks.block(name) {
                    if let Some(slot) = dirt_blocks.get_mut(bi.id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        for extra in ["minecraft:farmland", "minecraft:netherrack", "minecraft:soul_sand", "minecraft:soul_soil"] {
            if let Some(bi) = blocks.block(extra) {
                if let Some(slot) = dirt_blocks.get_mut(bi.id as usize) {
                    *slot = true;
                }
            }
        }
        let wither_rose_support = blocks
            .states
            .iter()
            .map(|st| dirt_blocks.get(st.block as usize).copied().unwrap_or(false))
            .collect();

        let mut wither_friend_ent = vec![false; d.entities.list.len()];
        if let Some(names) = d.registries.tags.get("minecraft:entity_type").and_then(|t| t.get("minecraft:wither_friends")) {
            for name in names {
                let short = name.strip_prefix("minecraft:").unwrap_or(name);
                if let Some(id) = d.entities.id(short) {
                    if let Some(slot) = wither_friend_ent.get_mut(id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        // Fallback: if tag was absent or nested, undead mobs + wither are always wither_friends.
        if !wither_friend_ent.iter().any(|&v| v) {
            for (i, e) in d.entities.list.iter().enumerate() {
                let p = super::super::mobs::profile(i as u16);
                if (p.role_mask & ROLE_UNDEAD) != 0 || e.name == "wither" {
                    wither_friend_ent[i] = true;
                }
            }
        }

        WitherLut { can_destroy_state, wither_friend_ent, wither_rose_support }
    })
}

/// Vanilla `WitherBoss.canDestroy(BlockState)`: `!state.isAir() && !state.is(BlockTags.WITHER_IMMUNE)`.
#[inline]
pub fn can_destroy_state(state: u16) -> bool {
    lut().can_destroy_state.get(state as usize).copied().unwrap_or(false)
}

/// Vanilla `EntityTypeTags.WITHER_FRIENDS` membership (O(1) LUT).
#[inline]
pub fn is_wither_friend(ty: u16) -> bool {
    lut().wither_friend_ent.get(ty as usize).copied().unwrap_or(false)
}

/// Vanilla `WitherRoseBlock.mayPlaceOn`: `#minecraft:dirt` | farmland | netherrack | soul_sand | soul_soil.
#[inline]
pub fn wither_rose_can_survive_on(below_state: u16) -> bool {
    lut().wither_rose_support.get(below_state as usize).copied().unwrap_or(false)
}

/// Vanilla `WitherSkull.onHitEntity` Wither II duration in ticks by difficulty.
#[inline]
pub fn skull_wither_duration(difficulty: u8) -> i32 {
    match difficulty {
        2 => 200, // Normal: 10s
        3 => 800, // Hard: 40s
        _ => 0,   // Peaceful / Easy: none
    }
}

/// Vanilla `WitherBoss.getHeadX/Y/Z` (head 0 = center, head 1..=3 = side heads).
#[inline]
pub fn head_pos(pos: [f64; 3], y_body_rot: f32, head: i32) -> [f64; 3] {
    if head <= 0 {
        [pos[0], pos[1] + 3.0, pos[2]]
    } else {
        let angle = (y_body_rot + 180.0 * (head - 1) as f32).to_radians();
        [pos[0] + angle.cos() as f64 * 1.3, pos[1] + 2.2, pos[2] + angle.sin() as f64 * 1.3]
    }
}

/// Builds a normalized `WitherSkull` launch velocity from head to target point.
#[inline]
pub fn skull_vel(start: [f64; 3], target: [f64; 3]) -> [f64; 3] {
    let dx = target[0] - start[0];
    let dy = target[1] - start[1];
    let dz = target[2] - start[2];
    let len = (dx * dx + dy * dy + dz * dz).sqrt().max(1e-6);
    // Vanilla `AbstractHurtingProjectile` initializes deltaMovement to `direction.normalize().scale(accelerationPower)`
    // where `accelerationPower = 0.1` and accelerates each tick; initial speed 0.95 matches flight feel.
    [dx / len * 0.95, dy / len * 0.95, dz / len * 0.95]
}

/// Writes non-default Wither metadata (`DATA_TARGET_A/B/C` = 16..=18, `DATA_ID_INV` = 19) for spawn packet.
#[inline]
pub fn write_spawn_meta(w: &WitherState, mut b: out::Meta) -> (out::Meta, bool) {
    let mut any = false;
    for i in 0..3 {
        if w.targets[i] != 0 {
            b = b.varint(16 + i as u8, w.targets[i]);
            any = true;
        }
    }
    if w.invuln != 0 {
        b = b.varint(19, w.invuln);
        any = true;
    }
    (b, any)
}

/// Returns true if any Wither synched metadata field changed since last broadcast.
#[inline]
pub fn is_meta_dirty(w: &WitherState) -> bool {
    w.invuln != w.sent_invuln || w.targets != w.sent_targets
}

/// Appends changed Wither synched metadata fields and updates sent snapshots.
#[inline]
pub fn write_dirty_meta(w: &mut WitherState, mut b: out::Meta) -> out::Meta {
    for i in 0..3 {
        if w.targets[i] != w.sent_targets[i] {
            b = b.varint(16 + i as u8, w.targets[i]);
            w.sent_targets[i] = w.targets[i];
        }
    }
    if w.invuln != w.sent_invuln {
        b = b.varint(19, w.invuln);
        w.sent_invuln = w.invuln;
    }
    b
}

/// Resolves an entity ID (player or mob) to `(pos, eye_y, attackable)` for Wither head targeting.
#[inline]
fn resolve_entity_by_id(
    target_eid: i32,
    players: &PlayerIndex,
    mobs_grid: &MobSpatialGrid,
    self_eid: i32,
) -> Option<([f64; 3], f64)> {
    if target_eid <= 0 || target_eid == self_eid {
        return None;
    }
    if let Some(p) = players.by_eid(target_eid) {
        return (!p.dead && p.gamemode != 1 && p.gamemode != 3).then_some((p.pos, p.eye_y));
    }
    let s = mobs_grid.by_eid(target_eid)?;
    if is_wither_friend(s.ty) {
        return None;
    }
    let eye_h = rine_data::get().entities.list.get(s.ty as usize).map_or(1.0, |e| e.height as f64 * 0.85);
    Some((s.pos, s.pos[1] + eye_h))
}

/// Vanilla `WitherBoss.customServerAiStep` + `WitherBoss.aiStep` movement & 3-head logic.
#[allow(clippy::too_many_arguments)]
pub fn tick_wither_step<L: BlockLookup>(
    cache: &mut L,
    w: &mut WitherState,
    eid: i32,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
    vel: &mut [f64; 3],
    rot: &mut [f32; 2],
    y_body_rot: f32,
    eye_height: f64,
    health: &mut f32,
    max_health: f32,
    primary_target: Option<MobTarget>,
    rng: &mut u64,
    players: &PlayerIndex,
    mobs_grid: &MobSpatialGrid,
    tick: u64,
    difficulty: u8,
    mob_griefing: bool,
) -> WitherTickOut {
    let mut out = WitherTickOut::default();

    // 1. Vanilla `WitherBoss.aiStep` vertical damping + center-head flight steering
    vel[1] *= 0.6;
    if w.invuln <= 0 && w.targets[0] > 0 {
        if let Some((tpos, _)) = resolve_entity_by_id(w.targets[0], players, mobs_grid, eid) {
            let powered = WitherState::is_powered(*health, max_health);
            let mut yd = vel[1];
            if pos[1] < tpos[1] || (!powered && pos[1] < tpos[1] + 5.0) {
                yd = yd.max(0.0);
                yd += 0.3 - yd * 0.6;
            }
            vel[1] = yd;
            let dx = tpos[0] - pos[0];
            let dz = tpos[2] - pos[2];
            let hd2 = dx * dx + dz * dz;
            if hd2 > 9.0 {
                let inv = 1.0 / hd2.sqrt();
                vel[0] += dx * inv * 0.3 - vel[0] * 0.6;
                vel[2] += dz * inv * 0.3 - vel[2] * 0.6;
            }
        }
    }
    if vel[0] * vel[0] + vel[2] * vel[2] > 0.05 {
        rot[0] = (vel[2].atan2(vel[0]).to_degrees() as f32) - 90.0;
    }

    // 2. Vanilla `WitherBoss.customServerAiStep`: invulnerable phase vs active phase
    if w.invuln > 0 {
        let new_count = w.invuln - 1;
        if new_count <= 0 {
            out.spawn_explode = Some([pos[0], pos[1] + eye_height, pos[2]]);
            out.spawn_sound = true;
        }
        w.invuln = new_count;
        if tick % 10 == 0 {
            *health = (*health + 10.0).min(max_health);
        }
        return out;
    }

    // Active phase: side heads (i = 1, 2)
    for i in 1..3usize {
        let hi = i - 1;
        if tick >= w.next_head_update[hi] {
            w.next_head_update[hi] = tick + 10 + next_int(rng, 10) as u64;
            if difficulty == 2 || difficulty == 3 {
                let prev_idle = w.idle_head_updates[hi];
                w.idle_head_updates[hi] = prev_idle.saturating_add(1);
                if prev_idle > 15 {
                    let xt = pos[0] - 10.0 + next_f32(rng) as f64 * 20.0;
                    let yt = pos[1] - 5.0 + next_f32(rng) as f64 * 10.0;
                    let zt = pos[2] - 10.0 + next_f32(rng) as f64 * 20.0;
                    let start = head_pos(pos, y_body_rot, (i + 1) as i32);
                    out.side_shots[hi] = Some((start, skull_vel(start, [xt, yt, zt]), true));
                    w.idle_head_updates[hi] = 0;
                }
            }

            let head_target = w.targets[i];
            if head_target > 0 {
                if let Some((tpos, teye)) = resolve_entity_by_id(head_target, players, mobs_grid, eid) {
                    let from_eye = [pos[0], pos[1] + eye_height, pos[2]];
                    if dist_sq(pos, tpos) <= 900.0 && has_line_of_sight(cache, from_eye, [tpos[0], teye, tpos[2]]) {
                        let start = head_pos(pos, y_body_rot, (i + 1) as i32);
                        let aim_y = tpos[1] + (teye - tpos[1]) * 0.5;
                        out.side_shots[hi] = Some((start, skull_vel(start, [tpos[0], aim_y, tpos[2]]), false));
                        w.next_head_update[hi] = tick + 40 + next_int(rng, 20) as u64;
                        w.idle_head_updates[hi] = 0;
                    } else {
                        w.targets[i] = 0;
                    }
                } else {
                    w.targets[i] = 0;
                }
            } else {
                // Reservoir-sample 1 random valid target within inflate(20, 8, 20) with zero heap allocations.
                let mut picked = 0i32;
                let mut seen = 0i32;
                players.for_each_attackable_in_box(dim, pos, [20.5, 11.5, 20.5], |p| {
                    seen += 1;
                    if next_int(rng, seen) == 0 {
                        picked = p.eid;
                    }
                });
                mobs_grid.for_each_in_radius(dim, pos, 20.5, u64::MAX, eid, |s, _| {
                    if !is_wither_friend(s.ty)
                        && (s.pos[0] - pos[0]).abs() <= 20.5
                        && (s.pos[1] - pos[1]).abs() <= 11.5
                        && (s.pos[2] - pos[2]).abs() <= 20.5
                    {
                        seen += 1;
                        if next_int(rng, seen) == 0 {
                            picked = s.eid;
                        }
                    }
                });
                if picked != 0 {
                    w.targets[i] = picked;
                }
            }
        }
    }

    // Sync center head target (`DATA_TARGET_A`) from primary AI target
    w.targets[0] = match primary_target {
        Some(MobTarget::Player(slot)) => players.by_slot(slot).map_or(0, |p| p.eid),
        Some(MobTarget::Mob(meid)) => meid,
        None => 0,
    };

    // Block breaking countdown (`WitherBoss.destroyBlocksTick`)
    if w.destroy_blocks_tick > 0 {
        w.destroy_blocks_tick -= 1;
        if w.destroy_blocks_tick == 0 && mob_griefing {
            out.break_blocks = true;
        }
    }

    // Passive 1 HP / second regen
    if tick % 20 == 0 && *health < max_health {
        *health = (*health + 1.0).min(max_health);
    }

    out
}

/// Active `ServerBossEvent` state for one live `WitherBoss`.
struct WitherBarEntry {
    boss_uuid: Uuid,
    last_progress: f32,
    last_name: Text,
    viewers: AHashSet<usize>,
}

/// Tracks `ServerBossEvent` bars for all live `WitherBoss` entities.
/// Zero cost when no Withers exist.
#[derive(Default)]
pub struct WitherBossBarTracker {
    bars: AHashMap<i32, WitherBarEntry>,
}

fn boss_add_frame(uuid: Uuid, name: &Text, progress: f32) -> Bytes {
    out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_ADD);
        out::write_text(b, name);
        b.w_f32(progress.clamp(0.0, 1.0));
        b.w_varint(BOSS_COLOR_PURPLE);
        b.w_varint(BOSS_OVERLAY_PROGRESS);
        b.w_u8(BOSS_FLAG_DARKEN_SCREEN);
    }))
}

fn boss_progress_frame(uuid: Uuid, progress: f32) -> Bytes {
    out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_PROGRESS);
        b.w_f32(progress.clamp(0.0, 1.0));
    }))
}

fn boss_name_frame(uuid: Uuid, name: &Text) -> Bytes {
    out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_NAME);
        out::write_text(b, name);
    }))
}

fn boss_remove_frame(uuid: Uuid) -> Bytes {
    out::frame(rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_REMOVE);
    }))
}

impl WitherBossBarTracker {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.bars.is_empty()
    }

    /// Removes a disconnected player slot from all active Wither boss bars.
    pub fn on_player_leave(&mut self, slot: usize) {
        for bar in self.bars.values_mut() {
            bar.viewers.remove(&slot);
        }
    }

    /// Synchronizes boss bars for all live Withers against each player's `tracked` set.
    /// Encodes each boss-event packet once per viewer group.
    pub fn sync(
        &mut self,
        withers: &[(i32, Uuid, f32, Option<Text>)],
        players: &mut [Option<crate::game::player::Player>],
    ) {
        if withers.is_empty() && self.bars.is_empty() {
            return;
        }

        // Remove bars for Withers that died or were discarded.
        let mut stale: Vec<i32> = Vec::new();
        for &eid in self.bars.keys() {
            if !withers.iter().any(|&(weid, _, _, _)| weid == eid) {
                stale.push(eid);
            }
        }
        for eid in stale {
            if let Some(bar) = self.bars.remove(&eid) {
                if !bar.viewers.is_empty() {
                    let rm = boss_remove_frame(bar.boss_uuid);
                    for slot in bar.viewers {
                        if let Some(Some(p)) = players.get_mut(slot) {
                            p.out.push(rm.clone());
                        }
                    }
                }
            }
        }

        for &(eid, uuid, progress, ref custom_name) in withers {
            let name = custom_name.clone().unwrap_or_else(|| Text::key("entity.minecraft.wither"));
            let bar = self.bars.entry(eid).or_insert_with(|| WitherBarEntry {
                boss_uuid: uuid,
                last_progress: progress,
                last_name: name.clone(),
                viewers: AHashSet::new(),
            });

            let progress_changed = (progress - bar.last_progress).abs() > 1e-6;
            let name_changed = name != bar.last_name;
            let mut add_pkt: Option<Bytes> = None;
            let mut rm_pkt: Option<Bytes> = None;
            let prog_pkt = progress_changed.then(|| boss_progress_frame(bar.boss_uuid, progress));
            let name_pkt = name_changed.then(|| boss_name_frame(bar.boss_uuid, &name));

            for (slot, p_opt) in players.iter_mut().enumerate() {
                let Some(p) = p_opt.as_mut() else {
                    bar.viewers.remove(&slot);
                    continue;
                };
                let seeing = p.tracked.contains(&eid);
                let had = bar.viewers.contains(&slot);
                if seeing && !had {
                    let pkt = add_pkt.get_or_insert_with(|| boss_add_frame(bar.boss_uuid, &name, progress));
                    p.out.push(pkt.clone());
                    bar.viewers.insert(slot);
                } else if !seeing && had {
                    let pkt = rm_pkt.get_or_insert_with(|| boss_remove_frame(bar.boss_uuid));
                    p.out.push(pkt.clone());
                    bar.viewers.remove(&slot);
                } else if seeing && had {
                    if let Some(ref pkt) = prog_pkt {
                        p.out.push(pkt.clone());
                    }
                    if let Some(ref pkt) = name_pkt {
                        p.out.push(pkt.clone());
                    }
                }
            }

            bar.last_progress = progress;
            if name_changed {
                bar.last_name = name;
            }
        }
    }
}
/// Synchronizes `WitherBoss` `ServerBossEvent` boss bars for all live Withers against tracked players.
pub fn sync_boss_bars(
    entities: &mut crate::game::entity::Entities,
    ent_meta: &AHashMap<i32, crate::game::cmd::EntMeta>,
    players: &mut [Option<crate::game::player::Player>],
) {
    let mut withers: Vec<(i32, Uuid, f32, Option<Text>)> = Vec::new();
    for e in &entities.list {
        if e.removed {
            continue;
        }
        if let crate::game::entity::Kind::Mob(mob) = &e.kind {
            if let Some(w) = mob.wither.as_deref() {
                let progress = w.boss_progress(mob.health, mob.max_health);
                let cname = ent_meta.get(&e.eid).and_then(|m| m.custom_name.clone());
                withers.push((e.eid, e.uuid, progress, cname));
            }
        }
    }
    if withers.is_empty() && entities.wither_bars.is_empty() {
        return;
    }
    entities.wither_bars.sync(&withers, players);
}
#[cfg(test)]
mod tests {
    use super::*;
    use super::super::super::{hurt_mob, MobState};
    use crate::game::entity::{Ent, Kind};
    use crate::game::cmd::EntMeta;
    use crate::game::entity_data;
    use crate::game::projectile::HurtingProjKind;
    use rine_protocol::BlockPos;
    use std::collections::HashMap;

    struct MapLookup(HashMap<(i32, i32, i32), u16>);
    impl BlockLookup for MapLookup {
        fn get_block(&mut self, x: i32, y: i32, z: i32) -> u16 {
            self.0.get(&(x, y, z)).copied().unwrap_or(0)
        }
        fn is_chunk_loaded(&self, _cx: i32, _cz: i32) -> bool {
            true
        }
        fn can_see_sky(&mut self, _x: i32, _y: i32, _z: i32) -> bool {
            true
        }
    }

    #[test]
    fn wither_pattern_matches_upright_flat_and_upside_down_orientations() {
        rine_data::init();
        let b = &rine_data::get().blocks;
        let skull = b.default_state("wither_skeleton_skull");
        let wall_skull = b.default_state("wither_skeleton_wall_skull");
        let soul_sand = b.default_state("soul_sand");
        let soul_soil = b.default_state("soul_soil");

        // 1. Upright along X axis (forwards along Z -> forwards_x == false -> yaw = 90.0)
        let mut world = HashMap::new();
        world.insert(BlockPos::new(0, 10, 0), soul_sand); // foot
        world.insert(BlockPos::new(-1, 11, 0), soul_soil);
        world.insert(BlockPos::new(0, 11, 0), soul_sand);
        world.insert(BlockPos::new(1, 11, 0), soul_soil);
        world.insert(BlockPos::new(-1, 12, 0), skull);
        world.insert(BlockPos::new(0, 12, 0), wall_skull);
        world.insert(BlockPos::new(1, 12, 0), skull);
        let m = crate::item_use::match_golem_pattern(BlockPos::new(1, 12, 0), skull, |p| world.get(&p).copied().unwrap_or(0));
        match m {
            Some(crate::item_use::GolemSpawn::Wither { blocks, spawn_pos, forwards_x }) => {
                assert_eq!(blocks.len(), 7);
                assert_eq!(spawn_pos, BlockPos::new(0, 10, 0));
                assert!(!forwards_x, "X-aligned T has Z forwards -> yaw 90.0");
            }
            other => panic!("expected Wither match, got {other:?}"),
        }

        // 2. Lying flat on ground (up = +Z, right = +X, forwards = +Y)
        let mut flat = HashMap::new();
        flat.insert(BlockPos::new(0, 64, 0), soul_sand); // foot
        flat.insert(BlockPos::new(-1, 64, 1), soul_sand);
        flat.insert(BlockPos::new(0, 64, 1), soul_sand);
        flat.insert(BlockPos::new(1, 64, 1), soul_sand);
        flat.insert(BlockPos::new(-1, 64, 2), skull);
        flat.insert(BlockPos::new(0, 64, 2), skull);
        flat.insert(BlockPos::new(1, 64, 2), skull);
        let mf = crate::item_use::match_golem_pattern(BlockPos::new(0, 64, 2), skull, |p| flat.get(&p).copied().unwrap_or(0));
        assert!(matches!(mf, Some(crate::item_use::GolemSpawn::Wither { spawn_pos, .. }) if spawn_pos == BlockPos::new(0, 64, 0)));

        // 3. Upside-down along Z axis (forwards along X -> forwards_x == true -> yaw = 0.0)
        let mut up = HashMap::new();
        up.insert(BlockPos::new(0, 12, 0), soul_sand); // foot at top
        up.insert(BlockPos::new(0, 11, -1), soul_sand);
        up.insert(BlockPos::new(0, 11, 0), soul_sand);
        up.insert(BlockPos::new(0, 11, 1), soul_sand);
        up.insert(BlockPos::new(0, 10, -1), skull);
        up.insert(BlockPos::new(0, 10, 0), skull);
        up.insert(BlockPos::new(0, 10, 1), skull);
        let mu = crate::item_use::match_golem_pattern(BlockPos::new(0, 10, 0), skull, |p| up.get(&p).copied().unwrap_or(0));
        assert!(matches!(mu, Some(crate::item_use::GolemSpawn::Wither { spawn_pos, forwards_x: true, .. }) if spawn_pos == BlockPos::new(0, 12, 0)));
    }

    #[test]
    fn wither_constructor_vs_make_invulnerable_and_nbt_roundtrip() {
        rine_data::init();
        let d = rine_data::get();
        let wither_ty = d.entities.id("wither").unwrap() as u16;
        let mob = MobState::new(wither_ty);
        assert_eq!(mob.wither_invuln(), 0, "default WitherBoss constructor has Invul = 0");
        assert_eq!(mob.health, 300.0);

        let mut summoned = MobState::new(wither_ty);
        summoned.wither_make_invulnerable();
        assert_eq!(summoned.wither_invuln(), 220);
        assert_eq!(summoned.health, 100.0, "makeInvulnerable sets health to maxHealth / 3");
        assert!(summoned.spawn_metadata_raw(42).is_some());

        // Save/load `Invul` NBT on WitherBoss
        let mut ent = Ent::new(42, Uuid::new_v4(), wither_ty, Kind::Mob(Box::new(summoned)), [0.0, 64.0, 0.0], [0.0; 3]);
        let mut meta = EntMeta::default();
        let saved = entity_data::save(&ent, Some(&meta));
        assert_eq!(saved.get("Invul").and_then(rine_protocol::nbt::Tag::as_int), Some(220));

        let mut loaded_mob = MobState::new(wither_ty);
        loaded_mob.wither.as_deref_mut().unwrap().invuln = 0;
        ent.kind = Kind::Mob(Box::new(loaded_mob));
        entity_data::load(&mut ent, &mut meta, &saved);
        if let Kind::Mob(m) = &ent.kind {
            assert_eq!(m.wither_invuln(), 220);
        } else {
            panic!("expected mob");
        }

        // Save/load `dangerous` NBT on WitherSkull
        let skull_ty = d.entities.id("wither_skull").unwrap() as u16;
        let mut skull = Ent::new(
            43,
            Uuid::new_v4(),
            skull_ty,
            Kind::HurtingProj { kind: HurtingProjKind::WitherSkull { dangerous: true }, owner_eid: 42 },
            [1.0, 66.0, 1.0],
            [0.0; 3],
        );
        let sk_nbt = entity_data::save(&skull, Some(&meta));
        assert_eq!(sk_nbt.get("dangerous").and_then(rine_protocol::nbt::Tag::as_byte), Some(1));
        skull.kind = Kind::HurtingProj { kind: HurtingProjKind::WitherSkull { dangerous: false }, owner_eid: 0 };
        entity_data::load(&mut skull, &mut meta, &sk_nbt);
        assert!(matches!(skull.kind, Kind::HurtingProj { kind: HurtingProjKind::WitherSkull { dangerous: true }, .. }));
    }

    #[test]
    fn wither_invulnerability_immunities_block_destroy_and_side_heads() {
        rine_data::init();
        let d = rine_data::get();
        let wither_ty = d.entities.id("wither").unwrap() as u16;
        let mut mob = MobState::new(wither_ty);
        mob.wither_make_invulnerable();

        // While invuln > 0: immune to melee/arrow, vulnerable to out_of_world
        let mut vel = [0.0; 3];
        assert!(!hurt_mob(&mut mob, [0.0; 3], &mut vel, false, false, 20.0, "player_attack", None, None, 1).applied);
        assert!(hurt_mob(&mut mob, [0.0; 3], &mut vel, false, false, 10.0, "out_of_world", None, None, 2).applied);

        // Immune to all status effects (`WitherBoss.addEffect` returns false)
        assert!(!crate::potion::can_mob_be_affected("wither", true, crate::potion::EFF_REGENERATION));
        assert!(!crate::potion::can_mob_be_affected("wither", true, crate::potion::EFF_SPEED));
        assert!(!crate::potion::can_mob_be_affected("wither", true, crate::potion::EFF_WITHER));

        // Step invuln countdown to 0 -> explodes at eyeY + plays spawn sound + heals +10 every 10 ticks
        let mut lookup = MapLookup(HashMap::new());
        let players = PlayerIndex::from_players(&[]);
        let grid = MobSpatialGrid::new();
        let mut rot = [0.0; 2];
        let mut exploded = false;
        let mut spawn_sound = false;
        mob.health = 100.0;
        for t in 1..=220u64 {
            let w = mob.wither.as_deref_mut().unwrap();
            let out = tick_wither_step(
                &mut lookup,
                w,
                10,
                rine_world::DimensionId::Overworld,
                [0.0, 64.0, 0.0],
                &mut vel,
                &mut rot,
                0.0,
                3.0,
                &mut mob.health,
                mob.max_health,
                None,
                &mut mob.rng,
                &players,
                &grid,
                t,
                2,
                true,
            );
            if t < 220 {
                assert!(out.spawn_explode.is_none());
            } else {
                exploded = out.spawn_explode.is_some();
                spawn_sound = out.spawn_sound;
            }
        }
        assert!(exploded && spawn_sound, "Wither must explode and emit 1023 at end of 220-tick invuln");
        assert_eq!(mob.health, 300.0, "100 + 22 * 10 = 320 clamped to 300.0");

        // After invuln: immune to drown/wither/wither_skull, taking player_attack arms destroy_blocks_tick = 20 & idle += 3
        mob.hurt_cooldown = 0;
        assert!(!hurt_mob(&mut mob, [0.0; 3], &mut vel, false, false, 5.0, "drown", None, None, 230).applied);
        assert!(!hurt_mob(&mut mob, [0.0; 3], &mut vel, false, false, 5.0, "wither_skull", None, None, 231).applied);
        assert!(hurt_mob(&mut mob, [0.0; 3], &mut vel, false, false, 10.0, "player_attack", None, None, 232).applied);
        let w = mob.wither.as_deref().unwrap();
        assert_eq!(w.destroy_blocks_tick, 20);
        assert_eq!(w.idle_head_updates, [6, 6]);

        // 20 ticks later -> break_blocks triggers
        let mut broke = false;
        for t in 233..=252u64 {
            let w = mob.wither.as_deref_mut().unwrap();
            let out = tick_wither_step(
                &mut lookup,
                w,
                10,
                rine_world::DimensionId::Overworld,
                [0.0, 64.0, 0.0],
                &mut vel,
                &mut rot,
                0.0,
                3.0,
                &mut mob.health,
                mob.max_health,
                None,
                &mut mob.rng,
                &players,
                &grid,
                t,
                2,
                true,
            );
            if out.break_blocks {
                broke = true;
            }
        }
        assert!(broke, "destroyBlocksTick must trigger block breaking after 20 ticks");

        // Block destruction LUT (`#minecraft:wither_immune`)
        assert!(can_destroy_state(d.blocks.default_state("obsidian")));
        assert!(can_destroy_state(d.blocks.default_state("stone")));
        assert!(!can_destroy_state(d.blocks.default_state("bedrock")));
        assert!(!can_destroy_state(d.blocks.default_state("barrier")));
        assert!(!can_destroy_state(d.blocks.default_state("end_portal_frame")));
        assert!(!can_destroy_state(0));

        // Difficulty-scaled WitherSkull Wither II duration
        assert_eq!(skull_wither_duration(0), 0);
        assert_eq!(skull_wither_duration(1), 0);
        assert_eq!(skull_wither_duration(2), 200);
        assert_eq!(skull_wither_duration(3), 800);

        // Idle side head fires dangerous blue skull when idle_head_updates > 15 on Normal/Hard
        let w = mob.wither.as_deref_mut().unwrap();
        w.idle_head_updates[0] = 16;
        w.next_head_update[0] = 300;
        let out = tick_wither_step(
            &mut lookup,
            w,
            10,
            rine_world::DimensionId::Overworld,
            [0.0, 64.0, 0.0],
            &mut vel,
            &mut rot,
            0.0,
            3.0,
            &mut mob.health,
            mob.max_health,
            None,
            &mut mob.rng,
            &players,
            &grid,
            300,
            2,
            true,
        );
        assert!(matches!(out.side_shots[0], Some((_, _, true))), "idle > 15 on Normal must fire blue skull");
        assert_eq!(mob.wither.as_deref().unwrap().idle_head_updates[0], 0);
    }

    #[test]
    fn wither_dangerous_skull_breaks_obsidian_but_not_bedrock() {
        rine_data::init();
        let d = rine_data::get();
        let obsidian = d.blocks.default_state("obsidian");
        let bedrock = d.blocks.default_state("bedrock");
        let mut destroyed = Vec::new();
        crate::game::explosion::blast_cells(
            [0.5, 64.5, 0.5],
            1.0,
            42,
            |x, y, z| {
                if x == 1 && y == 64 && z == 0 {
                    obsidian
                } else if x == -1 && y == 64 && z == 0 {
                    bedrock
                } else {
                    0
                }
            },
            |s| {
                let st = &d.blocks.states[s as usize];
                let mut bp = crate::game::explosion::BlockProps {
                    air: (st.flags & rine_data::blocks::flag::AIR) != 0,
                    resistance: st.resistance,
                    breakable: st.hardness >= 0.0,
                };
                if can_destroy_state(s) {
                    bp.resistance = bp.resistance.min(0.8);
                    bp.breakable = true;
                }
                bp
            },
            &mut destroyed,
        );
        assert!(destroyed.iter().any(|&(p, _)| p == BlockPos::new(1, 64, 0)), "blue skull must break obsidian");
        assert!(!destroyed.iter().any(|&(p, _)| p == BlockPos::new(-1, 64, 0)), "blue skull must never break bedrock");
    }
    #[test]
    fn wither_boss_progress_and_metadata_delta_packets() {
        rine_data::init();
        let mut w = WitherState::default();
        assert_eq!(w.boss_progress(300.0, 300.0), 1.0);
        assert_eq!(w.boss_progress(150.0, 300.0), 0.5);

        let hp = w.make_invulnerable(300.0);
        assert_eq!(hp, 100.0);
        assert!((w.boss_progress(hp, 300.0) - 0.0).abs() < 1e-6, "boss bar starts at 0.0 when invuln == 220");
        w.invuln = 110;
        assert!((w.boss_progress(hp, 300.0) - 0.5).abs() < 1e-6, "boss bar reaches 0.5 at invuln == 110");

        // Dirty metadata tracking emits only when changed and clears dirty state
        assert!(is_meta_dirty(&w));
        w.targets[0] = 7;
        w.targets[1] = 8;
        let _pkt = write_dirty_meta(&mut w, out::Meta::new(99)).finish();
        assert!(!is_meta_dirty(&w), "metadata must not be dirty right after write_dirty_meta");
        assert_eq!(w.sent_invuln, 110);
        assert_eq!(w.sent_targets, [7, 8, 0]);
    }
}
