//! Vanilla 26.3 runtime implementations for:
//! - `BaseSpawner` / `SpawnerBlockEntity` (`SpawnPotentials`, `CustomSpawnRules`/light rules,
//!   full entity AABB collision check, multi-dimension support)
//! - `TrialSpawnerBlockEntity` (full 6-state machine, live `current_mobs` UUID tracking,
//!   `simultaneous_mobs` cap, `TrialOmen` -> `ominous`, `TrialSpawnerConfig`)
//! - `VaultBlockEntity` (full 4-state `VaultState` machine: `inactive`/`active`/`unlocking`/
//!   `ejecting`, player detection, `display_item` cycling, 20-tick stepped item ejection,
//!   sounds, and `ClientboundBlockEntityDataPacket` sync)

use crate::game::cmd::commands::summon;
use crate::game::cmd::source::Source;
use crate::game::structures::loot_table;
use crate::game::{blockent, entity, track, Game};
use crate::out;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};
use uuid::Uuid;

const SOUND_CAT_BLOCKS: i32 = 4;
const LEVEL_EVENT_MOB_SPAWN: i32 = 2004;
const LEVEL_EVENT_VAULT_ACTIVATE: i32 = 3015;
const LEVEL_EVENT_VAULT_DEACTIVATE: i32 = 3016;
const LEVEL_EVENT_VAULT_EJECT: i32 = 3017;

#[inline]
fn uuid_to_tag(u: Uuid) -> Tag {
    let v = u.as_u128();
    Tag::IntArray(vec![(v >> 96) as i32, (v >> 64) as i32, (v >> 32) as i32, v as i32])
}

#[inline]
fn tag_to_uuid(t: &Tag) -> Option<Uuid> {
    let Tag::IntArray(a) = t else { return None };
    if a.len() != 4 {
        return None;
    }
    let v = ((a[0] as u32 as u128) << 96)
        | ((a[1] as u32 as u128) << 64)
        | ((a[2] as u32 as u128) << 32)
        | (a[3] as u32 as u128);
    Some(Uuid::from_u128(v))
}

#[inline]
fn nbt_long(t: &Tag, k: &str) -> Option<i64> {
    match t.get(k)? {
        Tag::Long(v) => Some(*v),
        Tag::Int(v) => Some(i64::from(*v)),
        Tag::Short(v) => Some(i64::from(*v)),
        Tag::Byte(v) => Some(i64::from(*v)),
        _ => None,
    }
}

fn set_be_and_sync(g: &mut Game, dim: DimensionId, pos: BlockPos, nbt: Tag) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let tid = blockent::type_of_block(rine_data::get().blocks.block_of(st).id);
    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(tid) = tid {
            blockent::upsert_be(&mut slot.chunk, pos, tid, Some(nbt.clone()));
        } else if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
            be.nbt = Some(nbt.clone());
            slot.chunk.dirty = true;
        }
    }
    if let Some(tid) = tid {
        let pkt = out::frame(out::block_entity_data(pos, tid, &nbt));
        g.send_chunk_viewers_dim(dim, cp, &pkt);
    }
}

/// Checks AABB collision clearance for spawning an entity of `(width, height)` at `pos`.
pub fn no_collision_aabb(g: &Game, dim: DimensionId, pos: [f64; 3], width: f32, height: f32) -> bool {
    let hw = f64::from(width) * 0.5;
    let h = f64::from(height);
    let x0 = (pos[0] - hw).floor() as i32;
    let x1 = (pos[0] + hw - 1e-6).floor() as i32;
    let y0 = pos[1].floor() as i32;
    let y1 = (pos[1] + h - 1e-6).floor() as i32;
    let z0 = (pos[2] - hw).floor() as i32;
    let z1 = (pos[2] + hw - 1e-6).floor() as i32;
    let min_y = dim.min_y();
    let max_y = dim.max_y();
    if y0 < min_y || y1 > max_y {
        return false;
    }
    let w = g.dim_world(dim);
    let blocks = &rine_data::get().blocks;
    for y in y0..=y1 {
        for x in x0..=x1 {
            for z in z0..=z1 {
                let st = w.get_block(x, y, z);
                if !blocks.is_air(st) && !blocks.has(st, rine_data::blocks::flag::NO_COLLISION) {
                    return false;
                }
            }
        }
    }
    true
}

/// Reads block light & sky light at `pos` in `dim`.
fn light_levels_at(g: &Game, dim: DimensionId, pos: BlockPos) -> (u8, u8) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let Some(slot) = g.dim_world(dim).chunks.get(&cp) else { return (0, 0) };
    let c = &slot.chunk;
    let si = ((pos.y - c.min_y()) >> 4) as usize;
    let Some(sec) = c.sections.get(si) else { return (0, 0) };
    let i = rine_world::chunk::idx((pos.x & 15) as usize, (pos.y & 15) as usize, (pos.z & 15) as usize);
    let read_nib = |opt: &Option<std::sync::Arc<[u8; 2048]>>, def: u8| -> u8 {
        match opt {
            Some(arr) if (i >> 1) < arr.len() => (arr[i >> 1] >> ((i & 1) * 4)) & 15,
            _ => def,
        }
    };
    let bl = read_nib(&sec.block_light, 0);
    let sl = if c.dim.has_skylight() { read_nib(&sec.sky, 15) } else { 0 };
    (bl, sl)
}

fn check_inclusive_range(tag: &Tag, val: i32) -> bool {
    match tag {
        Tag::Int(v) => val == *v,
        Tag::Compound(_) => {
            let min = blockent::int_of(tag, "min_inclusive").unwrap_or(0);
            let max = blockent::int_of(tag, "max_inclusive").unwrap_or(15);
            val >= min && val <= max
        }
        Tag::List(l) if l.len() == 2 => {
            let min = match l[0] { Tag::Int(v) => v, _ => 0 };
            let max = match l[1] { Tag::Int(v) => v, _ => 15 };
            val >= min && val <= max
        }
        _ => true,
    }
}

/// Vanilla `BaseSpawner` light + difficulty + `CustomSpawnRules` check.
pub fn spawner_rules_ok(
    g: &Game,
    dim: DimensionId,
    pos: BlockPos,
    entity_name: &str,
    custom_rules: Option<&Tag>,
) -> bool {
    let short = entity_name.strip_prefix("minecraft:").unwrap_or(entity_name);
    let is_hostile = matches!(
        short,
        "zombie" | "skeleton" | "spider" | "cave_spider" | "creeper" | "enderman" | "witch"
            | "slime" | "magma_cube" | "blaze" | "ghast" | "wither_skeleton" | "stray" | "husk"
            | "drowned" | "phantom" | "silverfish" | "endermite" | "breeze" | "bogged" | "parched"
            | "zombified_piglin" | "piglin" | "piglin_brute" | "hoglin" | "zoglin" | "vindicator"
            | "evoker" | "pillager" | "ravager" | "vex" | "guardian" | "elder_guardian" | "shulker"
            | "warden" | "creaking"
    );
    if is_hostile && crate::game::cmd::commands::world::difficulty(g) == 0 {
        return false;
    }
    let (bl, sl) = light_levels_at(g, dim, pos);
    if let Some(rules) = custom_rules {
        if let Some(b_lim) = rules.get("block_light_limit") {
            if !check_inclusive_range(b_lim, i32::from(bl)) {
                return false;
            }
        }
        if let Some(s_lim) = rules.get("sky_light_limit") {
            if !check_inclusive_range(s_lim, i32::from(sl)) {
                return false;
            }
        }
        return true;
    }
    if short == "blaze" {
        return bl <= 11;
    }
    if short == "magma_cube" || short == "ghast" || short == "zombified_piglin" {
        return true;
    }
    if is_hostile {
        // Vanilla `Monster.isDarkEnoughToSpawn`: block light must be 0, and sky light must be <= 7 (in Overworld)
        // or darkened sky light <= 0 during daytime when exposed.
        if bl > 0 {
            return false;
        }
        if dim == DimensionId::Overworld {
            let darken = super::sky_darken(g.day_time, g.cs.world.weather.rain_level, g.cs.world.weather.thunder_level);
            let eff_sky = sl.saturating_sub(darken);
            if eff_sky > 7 {
                return false;
            }
        }
    }
    true
}

/// Weighted selection from Vanilla `SpawnPotentials` list.
fn pick_spawn_potential(nbt: &Tag, seed: u64) -> Option<Tag> {
    let Tag::List(list) = nbt.get("SpawnPotentials")? else { return None };
    if list.is_empty() {
        return None;
    }
    let mut total_weight = 0i64;
    for entry in list {
        let w = blockent::int_of(entry, "weight").unwrap_or(1).max(1) as i64;
        total_weight += w;
    }
    if total_weight <= 0 {
        return None;
    }
    let mut rng = super::Rng::new(seed);
    let mut roll = rng.next_int(total_weight as i32) as i64;
    for entry in list {
        let w = blockent::int_of(entry, "weight").unwrap_or(1).max(1) as i64;
        if roll < w {
            return entry.get("data").cloned();
        }
        roll -= w;
    }
    list.first().and_then(|e| e.get("data").cloned())
}

/// Vanilla 26.3 `BaseSpawner.serverTick` with `SpawnPotentials`, `CustomSpawnRules`/light rules,
/// entity AABB collision check, and full multi-dimension support.
pub fn tick_mob_spawner(g: &mut Game, dim: DimensionId, pos: BlockPos, players: &[[f64; 3]]) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let (cx, cy, cz) = (pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
    // Zero-alloc fast path: borrow BE NBT to check player range & delay before cloning.
    let delay = {
        let Some(slot) = g.dim_world(dim).chunks.get(&cp) else { return };
        let Some(be) = blockent::find(&slot.chunk, pos) else { return };
        let nbt_ref = be.nbt.as_ref();
        let req_range = nbt_ref.and_then(|t| blockent::int_of(t, "RequiredPlayerRange")).unwrap_or(16).max(1) as f64;
        let r2 = req_range * req_range;
        if !players.iter().any(|p| {
            let (dx, dy, dz) = (p[0] - cx, p[1] - cy, p[2] - cz);
            dx * dx + dy * dy + dz * dz <= r2
        }) {
            return;
        }
        nbt_ref.and_then(|t| blockent::int_of(t, "Delay")).unwrap_or(20)
    };
    if delay > 0 {
        if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
            if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
                let t = be.nbt.get_or_insert_with(Tag::compound);
                blockent::put(t, "Delay", Tag::Short((delay - 1) as i16));
            }
        }
        return;
    }
    let mut nbt = {
        let Some(slot) = g.dim_world(dim).chunks.get(&cp) else { return };
        let Some(be) = blockent::find(&slot.chunk, pos) else { return };
        be.nbt.clone().unwrap_or_else(Tag::compound)
    };

    let spawn_count = blockent::int_of(&nbt, "SpawnCount").unwrap_or(4).clamp(0, 16);
    let max_nearby = blockent::int_of(&nbt, "MaxNearbyEntities").unwrap_or(6).max(0) as usize;
    let spawn_range = blockent::int_of(&nbt, "SpawnRange").unwrap_or(4).clamp(1, 16) as f64;
    let min_delay = blockent::int_of(&nbt, "MinSpawnDelay").unwrap_or(200).max(1);
    let max_delay = blockent::int_of(&nbt, "MaxSpawnDelay").unwrap_or(800).max(min_delay);
    let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((pos.x as u64) << 16) ^ (pos.z as u64);

    if nbt.get("SpawnData").is_none() {
        if let Some(pot) = pick_spawn_potential(&nbt, seed) {
            blockent::put(&mut nbt, "SpawnData", pot);
        }
    }
    let spawn_data = nbt.get("SpawnData").cloned().unwrap_or_else(Tag::compound);
    let ent_nbt = spawn_data.get("entity").cloned().unwrap_or_else(Tag::compound);
    let custom_rules = spawn_data.get("custom_spawn_rules");
    let Some(Tag::String(ent_id)) = ent_nbt.get("id") else {
        reset_spawner(g, dim, pos, &mut nbt, min_delay, max_delay, seed);
        return;
    };
    let Some(type_info) = rine_data::get().entities.by_name(ent_id) else {
        reset_spawner(g, dim, pos, &mut nbt, min_delay, max_delay, seed);
        return;
    };
    let ty = type_info.id as u16;
    let mut nearby = g
        .entities
        .list
        .iter()
        .filter(|e| {
            !e.removed
                && e.dim == dim
                && e.ty == ty
                && (e.pos[0] - cx).abs() <= spawn_range + 0.5
                && (e.pos[1] - cy).abs() <= spawn_range + 0.5
                && (e.pos[2] - cz).abs() <= spawn_range + 0.5
        })
        .count();
    if nearby >= max_nearby {
        reset_spawner(g, dim, pos, &mut nbt, min_delay, max_delay, seed);
        return;
    }

    let mut spawned_any = false;
    let mut rng = super::Rng::new(seed ^ 0x517C_C1B7_2722_0A95);
    let mut src = Source::console(g);
    src.dim = dim.key();
    for _ in 0..spawn_count {
        if nearby >= max_nearby {
            break;
        }
        let r1 = rng.next_int(10000) as f64 / 10000.0;
        let r2 = rng.next_int(10000) as f64 / 10000.0;
        let r3 = rng.next_int(10000) as f64 / 10000.0;
        let r4 = rng.next_int(10000) as f64 / 10000.0;
        let sx = pos.x as f64 + (r1 - r2) * spawn_range + 0.5;
        let sy = (pos.y + rng.next_int(3) as i32 - 1) as f64;
        let sz = pos.z as f64 + (r3 - r4) * spawn_range + 0.5;
        let sbp = BlockPos::new(sx.floor() as i32, sy.floor() as i32, sz.floor() as i32);

        if !no_collision_aabb(g, dim, [sx, sy, sz], type_info.width, type_info.height) {
            continue;
        }
        if !spawner_rules_ok(g, dim, sbp, ent_id, custom_rules) {
            continue;
        }
        if summon::create_entity(g, &src, ent_id, [sx, sy, sz], &ent_nbt, true).is_ok() {
            spawned_any = true;
            nearby += 1;
            let f = out::frame(out::level_event(LEVEL_EVENT_MOB_SPAWN, pos, 0));
            g.send_chunk_viewers_dim(dim, cp, &f);
            super::sculk::emit_block_event(g, dim, super::sculk::GameEvent::EntityPlace, sbp, Default::default());
        }
    }

    if spawned_any {
        reset_spawner(g, dim, pos, &mut nbt, min_delay, max_delay, seed);
    }
}

fn reset_spawner(g: &mut Game, dim: DimensionId, pos: BlockPos, nbt: &mut Tag, min_delay: i32, max_delay: i32, seed: u64) {
    let mut rng = super::Rng::new(seed ^ 0xA24B_AED4_963E_E407);
    let next = if max_delay <= min_delay {
        min_delay
    } else {
        min_delay + rng.next_int(max_delay - min_delay)
    };
    blockent::put(nbt, "Delay", Tag::Short(next as i16));
    if let Some(pot) = pick_spawn_potential(nbt, seed.wrapping_add(17)) {
        blockent::put(nbt, "SpawnData", pot);
    }
    set_be_and_sync(g, dim, pos, nbt.clone());
}

// ------------------------------------------------------------------ TrialSpawner

#[derive(Clone, Debug)]
struct TrialCfg {
    spawn_range: f64,
    total_mobs: f32,
    simultaneous_mobs: f32,
    total_added_per_player: f32,
    simultaneous_added_per_player: f32,
    ticks_between_spawn: i64,
    loot_table: String,
    spawn_potentials: Vec<(i32, Tag)>,
}

impl TrialCfg {
    fn from_nbt(nbt: &Tag, ominous: bool) -> Self {
        let key = if ominous { "ominous_config" } else { "normal_config" };
        let sub = nbt.get(key);
        let float_or = |k: &str, def: f32| -> f32 {
            sub.and_then(|s| s.get(k))
                .and_then(|t| match t {
                    Tag::Float(v) => Some(*v),
                    Tag::Double(v) => Some(*v as f32),
                    Tag::Int(v) => Some(*v as f32),
                    _ => None,
                })
                .unwrap_or(def)
        };
        let int_or = |k: &str, def: i32| sub.and_then(|s| blockent::int_of(s, k)).unwrap_or(def);

        let mut spawn_potentials = Vec::new();
        if let Some(Tag::List(list)) = sub.and_then(|s| s.get("spawn_potentials")) {
            for e in list {
                let w = blockent::int_of(e, "weight").unwrap_or(1).max(1);
                if let Some(data) = e.get("data").and_then(|d| d.get("entity")).cloned() {
                    spawn_potentials.push((w, data));
                }
            }
        }
        let default_loot = if ominous {
            "minecraft:spawners/ominous/trial_chamber/key"
        } else {
            "minecraft:spawners/trial_chamber/key"
        };
        let loot_table = sub
            .and_then(|s| s.get("loot_tables_to_eject"))
            .and_then(|l| match l {
                Tag::List(v) => v.first().and_then(|e| e.get_str("data")),
                _ => None,
            })
            .unwrap_or(default_loot)
            .to_string();

        Self {
            spawn_range: f64::from(int_or("spawn_range", 4).clamp(1, 16)),
            total_mobs: float_or("total_mobs", 6.0),
            simultaneous_mobs: float_or("simultaneous_mobs", if ominous { 3.0 } else { 2.0 }),
            total_added_per_player: float_or("total_mobs_added_per_player", 2.0),
            simultaneous_added_per_player: float_or("simultaneous_mobs_added_per_player", 1.0),
            ticks_between_spawn: i64::from(int_or("ticks_between_spawn", 40).max(1)),
            loot_table,
            spawn_potentials,
        }
    }

    fn target_total(&self, additional_players: usize) -> i32 {
        (self.total_mobs + self.total_added_per_player * additional_players as f32).floor().max(1.0) as i32
    }

    fn target_simultaneous(&self, additional_players: usize) -> usize {
        (self.simultaneous_mobs + self.simultaneous_added_per_player * additional_players as f32).floor().max(1.0) as usize
    }

    fn pick_mob(&self, nbt: &Tag, seed: u64) -> Tag {
        if !self.spawn_potentials.is_empty() {
            let total: i32 = self.spawn_potentials.iter().map(|(w, _)| *w).sum();
            let mut rng = super::Rng::new(seed);
            let mut roll = rng.next_int(total.max(1));
            for (w, data) in &self.spawn_potentials {
                if roll < *w {
                    return data.clone();
                }
                roll -= *w;
            }
        }
        if let Some(ent) = nbt.get("spawn_data").and_then(|s| s.get("entity")) {
            return ent.clone();
        }
        Tag::compound().with("id", Tag::String("minecraft:breeze".to_string()))
    }
}

fn read_uuid_list(nbt: &Tag, key: &str) -> Vec<Uuid> {
    let Some(Tag::List(list)) = nbt.get(key) else { return Vec::new() };
    list.iter().filter_map(tag_to_uuid).collect()
}

fn write_uuid_list(nbt: &mut Tag, key: &str, uuids: &[Uuid]) {
    let list: Vec<Tag> = uuids.iter().copied().map(uuid_to_tag).collect();
    blockent::put(nbt, key, Tag::List(list));
}

/// Vanilla 26.3 `TrialSpawnerState.tickAndGetNext` full state machine:
/// `inactive` -> `waiting_for_players` -> `active` (tracks live `current_mobs` + `simultaneous_mobs`
/// + `TrialOmen` -> `ominous`) -> `waiting_for_reward_ejection` (40t) -> `ejecting_reward` (30t/player)
/// -> `cooldown` (36000t).
pub fn tick_trial_spawner(g: &mut Game, dim: DimensionId, pos: BlockPos, spawn_mobs_rule: bool) {
    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;
    let cur_state = b.get_prop(st, "trial_spawner_state").unwrap_or("inactive").to_string();
    let mut ominous = b.get_prop(st, "ominous") == Some("true");
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let (cx, cy, cz) = (pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);

    let mut nbt = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .and_then(|be| be.nbt.clone())
        .unwrap_or_else(Tag::compound);

    let req_range = blockent::int_of(&nbt, "required_player_range").unwrap_or(14).max(1) as f64;
    let r2 = req_range * req_range;
    let target_cooldown = i64::from(blockent::int_of(&nbt, "target_cooldown_length").unwrap_or(36000).max(1));
    let can_spawn = spawn_mobs_rule && crate::game::cmd::commands::world::difficulty(g) > 0;
    let now = g.tick as i64;
    let at = [cx, cy, cz];

    // Vanilla `TrialSpawnerData.tryDetectPlayers`: only detect nearby players in
    // `waiting_for_players` / `active` (never while `ejecting_reward` drains `detected` or in `cooldown`).
    let mut detected = read_uuid_list(&nbt, "registered_players");
    let mut nearby_has_trial_omen = false;
    let mut newly_detected = false;
    let mut bad_omen_slots: Vec<usize> = Vec::new();
    if matches!(cur_state.as_str(), "waiting_for_players" | "active") {
        for (pslot, p_opt) in g.players.iter().enumerate() {
            let Some(p) = p_opt else { continue };
            if p.dim != dim || p.dead || matches!(p.gamemode, 1 | 3) {
                continue;
            }
            let (dx, dy, dz) = (p.pos[0] - cx, p.pos[1] - cy, p.pos[2] - cz);
            if dx * dx + dy * dy + dz * dz <= r2 {
                if !detected.contains(&p.uuid) {
                    detected.push(p.uuid);
                    newly_detected = true;
                }
                let active = g.cs.effect.active_effects(p.eid);
                if active.iter().any(|e| e.id == "minecraft:trial_omen") {
                    nearby_has_trial_omen = true;
                } else if active.iter().any(|e| e.id == "minecraft:bad_omen") {
                    bad_omen_slots.push(pslot);
                    nearby_has_trial_omen = true;
                }
            }
        }
        for pslot in bad_omen_slots {
            crate::game::survival::anticheat::mechanics::convert_bad_omen_to_trial_omen(g, pslot, dim, pos);
        }
    }

    // Prune dead / removed mobs from `current_mobs`
    let mut current_mobs = read_uuid_list(&nbt, "current_mobs");
    let prev_mobs_len = current_mobs.len();
    current_mobs.retain(|u| {
        g.entities.list.iter().any(|e| {
            !e.removed && e.uuid == *u && !matches!(&e.kind, entity::Kind::Mob(m) if m.dead)
        })
    });
    let mut dirty = newly_detected || current_mobs.len() != prev_mobs_len;

    // Transition to ominous if a nearby player has `trial_omen`
    if !ominous && nearby_has_trial_omen && matches!(cur_state.as_str(), "waiting_for_players" | "active") {
        ominous = true;
        if let Some(next_st) = b.with_prop(st, "ominous", "true") {
            g.dim_world_mut(dim).set_block(pos, next_st);
        }
        track::sound_near_dim(g, dim, "minecraft:block.trial_spawner.ominous_activate", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
        dirty = true;
    }

    let cfg = TrialCfg::from_nbt(&nbt, ominous);
    let additional_players = detected.len().saturating_sub(1);
    let mut next_state = cur_state.as_str();

    match cur_state.as_str() {
        "inactive" => {
            next_state = "waiting_for_players";
            dirty = true;
        }
        "waiting_for_players" => {
            if !can_spawn {
                detected.clear();
                dirty = true;
            } else if !detected.is_empty() {
                track::sound_near_dim(g, dim, "minecraft:block.trial_spawner.detect_player", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
                blockent::put(&mut nbt, "total_mobs_spawned", Tag::Int(0));
                blockent::put(&mut nbt, "next_mob_spawns_at", Tag::Long(now));
                next_state = "active";
                dirty = true;
            }
        }
        "active" => {
            if !can_spawn {
                detected.clear();
                next_state = "waiting_for_players";
                dirty = true;
            } else {
                let spawned = blockent::int_of(&nbt, "total_mobs_spawned").unwrap_or(0);
                let target_total = cfg.target_total(additional_players);
                let max_sim = cfg.target_simultaneous(additional_players);
                let next_at = nbt_long(&nbt, "next_mob_spawns_at").unwrap_or(0);
                if spawned >= target_total {
                    if current_mobs.is_empty() {
                        blockent::put(&mut nbt, "cooldown_ends_at", Tag::Long(now + target_cooldown));
                        blockent::put(&mut nbt, "total_mobs_spawned", Tag::Int(0));
                        blockent::put(&mut nbt, "next_mob_spawns_at", Tag::Long(now + 40));
                        next_state = "waiting_for_reward_ejection";
                        dirty = true;
                    }
                } else if current_mobs.len() < max_sim && now >= next_at {
                    let seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((pos.x as u64) << 12) ^ (spawned as u64);
                    let ent_nbt = cfg.pick_mob(&nbt, seed);
                    let ent_id = ent_nbt.get_str("id").unwrap_or("minecraft:breeze").to_string();
                    if let Some(tinfo) = rine_data::get().entities.by_name(&ent_id) {
                        let mut rng = super::Rng::new(seed ^ 0xD1B5_4A32_D192_ED03);
                        let mut src = Source::console(g);
                        src.dim = dim.key();
                        for _ in 0..8 {
                            let sx = cx + ((rng.next_int(1000) as f64 / 500.0) - 1.0) * cfg.spawn_range;
                            let sy = (pos.y + rng.next_int(3) as i32 - 1) as f64;
                            let sz = cz + ((rng.next_int(1000) as f64 / 500.0) - 1.0) * cfg.spawn_range;
                            if !no_collision_aabb(g, dim, [sx, sy, sz], tinfo.width, tinfo.height) {
                                continue;
                            }
                            if let Ok(eid) = summon::create_entity(g, &src, &ent_id, [sx, sy, sz], &ent_nbt, true) {
                                if let Some(u) = g.entities.get(eid).map(|e| e.uuid) {
                                    current_mobs.push(u);
                                }
                                blockent::put(&mut nbt, "total_mobs_spawned", Tag::Int(spawned + 1));
                                blockent::put(&mut nbt, "next_mob_spawns_at", Tag::Long(now + cfg.ticks_between_spawn));
                                track::sound_near_dim(g, dim, "minecraft:block.trial_spawner.spawn_mob", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
                                dirty = true;
                                break;
                            }
                        }
                    }
                }
            }
        }
        "waiting_for_reward_ejection" => {
            let ready_at = nbt_long(&nbt, "next_mob_spawns_at").unwrap_or(0);
            if now >= ready_at {
                track::sound_near_dim(g, dim, "minecraft:block.trial_spawner.open_shutter", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
                blockent::put(&mut nbt, "next_mob_spawns_at", Tag::Long(now));
                next_state = "ejecting_reward";
                dirty = true;
            }
        }
        "ejecting_reward" => {
            let eject_at = nbt_long(&nbt, "next_mob_spawns_at").unwrap_or(0);
            if now >= eject_at {
                if detected.is_empty() {
                    track::sound_near_dim(g, dim, "minecraft:block.trial_spawner.close_shutter", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
                    next_state = "cooldown";
                    dirty = true;
                } else {
                    detected.remove(0);
                    let rng_seed = g.tick ^ (pos.x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
                    let mut drops = loot_table::roll_items(&cfg.loot_table, rng_seed as i64);
                    if drops.is_empty() {
                        let key_name = if ominous { "minecraft:ominous_trial_key" } else { "minecraft:trial_key" };
                        if let Some(it) = rine_data::get().items.by_name(key_name) {
                            drops.push(Stack::new(it.id, 1));
                        }
                    }
                    for item in drops {
                        entity::spawn_item_in(g, dim, [cx, pos.y as f64 + 1.1, cz], [0.0, 0.25, 0.0], item, 10);
                    }
                    track::sound_near_dim(g, dim, "minecraft:block.trial_spawner.eject_item", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
                    blockent::put(&mut nbt, "next_mob_spawns_at", Tag::Long(now + 30));
                    dirty = true;
                }
            }
        }
        "cooldown" => {
            let ends_at = nbt_long(&nbt, "cooldown_ends_at").unwrap_or(0);
            if now >= ends_at {
                detected.clear();
                current_mobs.clear();
                if ominous {
                    let cur = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
                    if let Some(ns) = b.with_prop(cur, "ominous", "false") {
                        g.dim_world_mut(dim).set_block(pos, ns);
                    }
                }
                next_state = "waiting_for_players";
                dirty = true;
            }
        }
        _ => {}
    }

    if next_state != cur_state {
        let cur = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        if let Some(ns) = b.with_prop(cur, "trial_spawner_state", next_state) {
            g.dim_world_mut(dim).set_block(pos, ns);
        }
    }
    if dirty {
        write_uuid_list(&mut nbt, "registered_players", &detected);
        write_uuid_list(&mut nbt, "current_mobs", &current_mobs);
        set_be_and_sync(g, dim, pos, nbt);
    }
}

// ------------------------------------------------------------------ Vault (`VaultState`)

fn find_vault_connected(
    g: &Game,
    dim: DimensionId,
    cx: f64,
    cy: f64,
    cz: f64,
    range: f64,
    rewarded: &[Uuid],
) -> Vec<Uuid> {
    let r2 = range * range;
    g.players
        .iter()
        .flatten()
        .filter(|p| {
            p.dim == dim
                && !p.dead
                && p.gamemode != 3
                && !rewarded.contains(&p.uuid)
                && {
                    let (dx, dy, dz) = (p.pos[0] - cx, p.pos[1] - cy, p.pos[2] - cz);
                    dx * dx + dy * dy + dz * dz <= r2
                }
        })
        .map(|p| p.uuid)
        .collect()
}

/// Vanilla 26.3 `VaultBlockEntity.Server.tick`: full 4-state `VaultState` machine
/// (`inactive` <-> `active` -> `unlocking` (20t) -> `ejecting` (20t per item) -> `active`/`inactive`).
pub fn tick_vault(g: &mut Game, dim: DimensionId, pos: BlockPos) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let now = g.tick as i64;
    // Zero-alloc fast path (19/20 ticks): borrow BE NBT to check `state_updating_resumes_at` first.
    {
        let resumes_at = g
            .dim_world(dim)
            .chunks
            .get(&cp)
            .and_then(|s| blockent::find(&s.chunk, pos))
            .and_then(|be| be.nbt.as_ref())
            .and_then(|n| n.get("server_data"))
            .and_then(|sd| nbt_long(sd, "state_updating_resumes_at"))
            .unwrap_or(0);
        if now < resumes_at {
            return;
        }
    }

    let st = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let b = &rine_data::get().blocks;
    let cur_state = b.get_prop(st, "vault_state").unwrap_or("inactive").to_string();
    let ominous = b.get_prop(st, "ominous") == Some("true");
    let (cx, cy, cz) = (pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5);
    let at = [cx, cy, cz];

    let mut nbt = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .and_then(|be| be.nbt.clone())
        .unwrap_or_else(Tag::compound);

    let mut server_data = nbt.get("server_data").cloned().unwrap_or_else(Tag::compound);
    let mut shared_data = nbt.get("shared_data").cloned().unwrap_or_else(Tag::compound);

    let config = nbt.get("config").cloned().unwrap_or_else(Tag::compound);
    let act_range = match config.get("activation_range") {
        Some(Tag::Double(v)) => *v,
        Some(Tag::Float(v)) => f64::from(*v),
        _ => 4.0,
    };
    let deact_range = match config.get("deactivation_range") {
        Some(Tag::Double(v)) => *v,
        Some(Tag::Float(v)) => f64::from(*v),
        _ => 4.5,
    };
    let loot_name = config
        .get_str("loot_table")
        .unwrap_or(if ominous { "minecraft:chests/trial_chambers/reward_ominous" } else { "minecraft:chests/trial_chambers/reward" })
        .to_string();

    let rewarded = read_uuid_list(&server_data, "rewarded_players");

    let mut next_state = cur_state.as_str();
    let mut changed = false;

    match cur_state.as_str() {
        "inactive" => {
            let conn = find_vault_connected(g, dim, cx, cy, cz, act_range, &rewarded);
            write_uuid_list(&mut shared_data, "connected_players", &conn);
            blockent::put(&mut server_data, "state_updating_resumes_at", Tag::Long(now + 20));
            if !conn.is_empty() {
                next_state = "active";
                // Cycle initial display item from loot table
                let seed = g.tick ^ ((pos.x as u64) << 16);
                let preview = loot_table::roll_items(&loot_name, seed as i64);
                if let Some(first) = preview.first() {
                    blockent::put(&mut shared_data, "display_item", first.to_nbt());
                }
                let ev = out::frame(out::level_event(LEVEL_EVENT_VAULT_ACTIVATE, pos, i32::from(ominous)));
                g.send_chunk_viewers_dim(dim, cp, &ev);
                changed = true;
            }
        }
        "active" => {
            let conn = find_vault_connected(g, dim, cx, cy, cz, deact_range, &rewarded);
            write_uuid_list(&mut shared_data, "connected_players", &conn);
            blockent::put(&mut server_data, "state_updating_resumes_at", Tag::Long(now + 20));
            if conn.is_empty() {
                next_state = "inactive";
                blockent::remove_key(&mut shared_data, "display_item");
                let ev = out::frame(out::level_event(LEVEL_EVENT_VAULT_DEACTIVATE, pos, i32::from(ominous)));
                g.send_chunk_viewers_dim(dim, cp, &ev);
                changed = true;
            } else {
                // Cycle display item every 20 ticks
                let seed = g.tick ^ ((pos.z as u64) << 16);
                let preview = loot_table::roll_items(&loot_name, seed as i64);
                if let Some(first) = preview.first() {
                    blockent::put(&mut shared_data, "display_item", first.to_nbt());
                    changed = true;
                }
            }
        }
        "unlocking" => {
            blockent::put(&mut server_data, "state_updating_resumes_at", Tag::Long(now + 20));
            track::sound_near_dim(g, dim, "minecraft:block.vault.open_shutter", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
            next_state = "ejecting";
            changed = true;
        }
        "ejecting" => {
            let mut queue: Vec<Stack> = match server_data.get("items_to_eject") {
                Some(Tag::List(l)) => l.iter().filter_map(Stack::from_nbt).filter(|s| !s.is_empty()).collect(),
                _ => Vec::new(),
            };
            let total_to_eject = blockent::int_of(&server_data, "total_ejections_needed").unwrap_or(queue.len() as i32).max(1);
            if queue.is_empty() {
                track::sound_near_dim(g, dim, "minecraft:block.vault.close_shutter", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
                blockent::put(&mut server_data, "total_ejections_needed", Tag::Int(0));
                let conn = find_vault_connected(g, dim, cx, cy, cz, deact_range, &rewarded);
                write_uuid_list(&mut shared_data, "connected_players", &conn);
                blockent::put(&mut server_data, "state_updating_resumes_at", Tag::Long(now + 20));
                if conn.is_empty() {
                    next_state = "inactive";
                    blockent::remove_key(&mut shared_data, "display_item");
                    let ev = out::frame(out::level_event(LEVEL_EVENT_VAULT_DEACTIVATE, pos, i32::from(ominous)));
                    g.send_chunk_viewers_dim(dim, cp, &ev);
                } else {
                    next_state = "active";
                }
                changed = true;
            } else {
                let item = queue.remove(0);
                let done = (total_to_eject - queue.len() as i32).max(0);
                let progress = (done as f32 / total_to_eject as f32).clamp(0.0, 1.0);
                entity::spawn_item_in(g, dim, [cx, pos.y as f64 + 1.2, cz], [0.0, 0.25, 0.0], item, 10);
                let ev = out::frame(out::level_event(LEVEL_EVENT_VAULT_EJECT, pos, 0));
                g.send_chunk_viewers_dim(dim, cp, &ev);
                track::sound_near_dim(g, dim, "minecraft:block.vault.eject_item", SOUND_CAT_BLOCKS, at, 1.0, 0.8 + 0.4 * progress, None);
                if let Some(next_disp) = queue.first() {
                    blockent::put(&mut shared_data, "display_item", next_disp.to_nbt());
                } else {
                    blockent::remove_key(&mut shared_data, "display_item");
                }
                let q_tags: Vec<Tag> = queue.iter().map(Stack::to_nbt).collect();
                blockent::put(&mut server_data, "items_to_eject", Tag::List(q_tags));
                blockent::put(&mut server_data, "state_updating_resumes_at", Tag::Long(now + 20));
                changed = true;
            }
        }
        _ => {}
    }

    if next_state != cur_state {
        if let Some(ns) = b.with_prop(st, "vault_state", next_state) {
            g.dim_world_mut(dim).set_block(pos, ns);
        }
        changed = true;
    }
    if changed {
        blockent::put(&mut nbt, "server_data", server_data);
        blockent::put(&mut nbt, "shared_data", shared_data);
        set_be_and_sync(g, dim, pos, nbt);
    }
}

/// Vanilla 26.3 `VaultBlockEntity.Server.tryInsertKey`: validates key, queues loot into
/// `server_data.items_to_eject`, adds player UUID to `rewarded_players`, transitions to
/// `unlocking`, plays `block.vault.insert_item`, and sends `ClientboundBlockEntityDataPacket`.
pub fn try_unlock_vault(
    g: &mut Game,
    slot_idx: usize,
    inv_slot: usize,
    pos: BlockPos,
    state: u16,
    stack: &Stack,
) -> bool {
    let b = &rine_data::get().blocks;
    if b.block_of(state).name != "minecraft:vault" {
        return false;
    }
    let Some((dim, player_uuid, creative)) = g
        .players
        .get(slot_idx)
        .and_then(|o| o.as_ref())
        .map(|p| (p.dim, p.uuid, p.gamemode == 1))
    else {
        return false;
    };
    let ominous = b.get_prop(state, "ominous") == Some("true");
    let needed_key = if ominous { "minecraft:ominous_trial_key" } else { "minecraft:trial_key" };
    let held_name = rine_data::get().items.get(stack.item).map(|i| i.name.as_str()).unwrap_or("");
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    if held_name != needed_key {
        track::sound_near_dim(g, dim, "minecraft:block.vault.insert_item_fail", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);
        return false;
    }
    let cur_state = b.get_prop(state, "vault_state").unwrap_or("inactive");
    // Vanilla `VaultBlockEntity.java:273` (`canEjectReward`): vault must be `active` ONLY.
    if cur_state != "active" {
        return false;
    }

    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let mut nbt = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .and_then(|be| be.nbt.clone())
        .unwrap_or_else(Tag::compound);
    let mut server_data = nbt.get("server_data").cloned().unwrap_or_else(Tag::compound);
    let mut shared_data = nbt.get("shared_data").cloned().unwrap_or_else(Tag::compound);
    let mut rewarded = read_uuid_list(&server_data, "rewarded_players");
    if rewarded.contains(&player_uuid) {
        track::sound_near_dim(
            g,
            dim,
            "minecraft:block.vault.reject_rewarded_player",
            SOUND_CAT_BLOCKS,
            at,
            1.0,
            1.0,
            None,
        );
        return false;
    }
    rewarded.push(player_uuid);
    write_uuid_list(&mut server_data, "rewarded_players", &rewarded);

    let loot_name = nbt
        .get("config")
        .and_then(|c| c.get_str("loot_table"))
        .unwrap_or(if ominous { "minecraft:chests/trial_chambers/reward_ominous" } else { "minecraft:chests/trial_chambers/reward" })
        .to_string();
    let seed = g.tick ^ (pos.x as u64).wrapping_mul(0x517C_C1B7_2722_0A95) ^ (pos.z as u64);
    let mut rewards = loot_table::roll_items(&loot_name, seed as i64);
    if rewards.is_empty() {
        if let Some(it) = rine_data::get().items.by_name("minecraft:emerald") {
            rewards.push(Stack::new(it.id, 2));
        }
    }
    if let Some(first) = rewards.first() {
        blockent::put(&mut shared_data, "display_item", first.to_nbt());
    }
    let total = rewards.len() as i32;
    let q_tags: Vec<Tag> = rewards.iter().map(Stack::to_nbt).collect();
    blockent::put(&mut server_data, "items_to_eject", Tag::List(q_tags));
    blockent::put(&mut server_data, "total_ejections_needed", Tag::Int(total));
    blockent::put(&mut server_data, "state_updating_resumes_at", Tag::Long(g.tick as i64 + 20));
    blockent::put(&mut nbt, "server_data", server_data);
    blockent::put(&mut nbt, "shared_data", shared_data);

    if let Some(ns) = b.with_prop(state, "vault_state", "unlocking") {
        g.dim_world_mut(dim).set_block(pos, ns);
    }
    set_be_and_sync(g, dim, pos, nbt);
    track::sound_near_dim(g, dim, "minecraft:block.vault.insert_item", SOUND_CAT_BLOCKS, at, 1.0, 1.0, None);

    if !creative {
        if let Some(p) = g.player(slot_idx) {
            p.inv.slots[inv_slot].count -= 1;
            if p.inv.slots[inv_slot].count <= 0 {
                p.inv.slots[inv_slot] = Stack::EMPTY;
            }
            let sid = p.inv.state_id;
            let cur = p.inv.slots[inv_slot].clone();
            p.send(out::container_slot(0, sid, inv_slot as i16, &cur));
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_test_light(g: &mut Game, pos: BlockPos, block_val: Option<u8>, sky_val: Option<u8>) {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        if let Some(slot) = g.world.chunks.get_mut(&cp) {
            let min_y = slot.chunk.min_y();
            let si = ((pos.y - min_y) >> 4) as usize;
            if let Some(sec) = slot.chunk.sections.get_mut(si) {
                let i = rine_world::chunk::idx((pos.x & 15) as usize, (pos.y & 15) as usize, (pos.z & 15) as usize);
                let shift = (i & 1) * 4;
                if let Some(bv) = block_val {
                    let arr = std::sync::Arc::make_mut(
                        sec.block_light.get_or_insert_with(|| std::sync::Arc::new([0u8; 2048])),
                    );
                    arr[i >> 1] = (arr[i >> 1] & !(0x0F << shift)) | ((bv & 15) << shift);
                }
                if let Some(sv) = sky_val {
                    let arr = std::sync::Arc::make_mut(
                        sec.sky.get_or_insert_with(|| std::sync::Arc::new([0xFFu8; 2048])),
                    );
                    arr[i >> 1] = (arr[i >> 1] & !(0x0F << shift)) | ((sv & 15) << shift);
                }
            }
        }
    }

    #[test]
    fn mob_spawner_respects_light_and_spawn_potentials() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("spawner_rules");
        let pos = crate::game::redstone::game_tests::origin(&g).offset(0, 1, 0);
        // Bright block light blocks zombie spawn
        set_test_light(&mut g, pos, Some(10), None);
        assert!(!spawner_rules_ok(&g, DimensionId::Overworld, pos, "minecraft:zombie", None));
        // Dark block light + dark sky allows zombie spawn
        set_test_light(&mut g, pos, Some(0), Some(0));
        assert!(spawner_rules_ok(&g, DimensionId::Overworld, pos, "minecraft:zombie", None));
        // CustomSpawnRules can allow light up to 15
        let custom = Tag::compound().with("block_light_limit", Tag::compound().with("min_inclusive", Tag::Int(0)).with("max_inclusive", Tag::Int(15)));
        set_test_light(&mut g, pos, Some(12), None);
        assert!(spawner_rules_ok(&g, DimensionId::Overworld, pos, "minecraft:zombie", Some(&custom)));

        // Weighted SpawnPotentials picks valid entry
        let nbt = Tag::compound().with(
            "SpawnPotentials",
            Tag::List(vec![
                Tag::compound().with("weight", Tag::Int(1)).with("data", Tag::compound().with("entity", Tag::compound().with("id", Tag::String("minecraft:skeleton".into())))),
            ]),
        );
        let picked = pick_spawn_potential(&nbt, 42).unwrap();
        assert_eq!(picked.get("entity").and_then(|e| e.get_str("id")), Some("minecraft:skeleton"));
    }

    #[test]
    fn vault_full_state_machine_transitions_and_stepped_ejection() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("vault_sm");
        let dim = DimensionId::Overworld;
        let b = &rine_data::get().blocks;
        let vpos = crate::game::redstone::game_tests::origin(&g).offset(2, 1, 2);
        let vst = b.parse_state("minecraft:vault[facing=north,ominous=false,vault_state=inactive]").unwrap();
        g.world.set_block(vpos, vst);

        // Add survival player next to vault with a trial_key
        let key_id = rine_data::get().items.by_name("minecraft:trial_key").unwrap().id;
        let pslot = crate::game::redstone::game_tests::add_test_player(
            &mut g,
            "VaultTester",
            [vpos.x as f64 + 0.5, vpos.y as f64, vpos.z as f64 + 1.5],
        );
        {
            let pl = g.player(pslot).unwrap();
            pl.gamemode = 0;
            pl.inv.slots[36] = Stack::new(key_id, 1);
        }

        // Inactive vault must reject key insertion (`VaultBlockEntity.canEjectReward`)
        assert!(!try_unlock_vault(&mut g, pslot, 36, vpos, vst, &Stack::new(key_id, 1)));

        // Tick 1: inactive -> active (player detected)
        g.tick = 1;
        tick_vault(&mut g, dim, vpos);
        let cur = g.world.get_block(vpos.x, vpos.y, vpos.z);
        assert_eq!(b.get_prop(cur, "vault_state"), Some("active"));

        // Insert trial_key -> unlocking
        assert!(try_unlock_vault(&mut g, pslot, 36, vpos, cur, &Stack::new(key_id, 1)));
        let cur = g.world.get_block(vpos.x, vpos.y, vpos.z);
        assert_eq!(b.get_prop(cur, "vault_state"), Some("unlocking"));

        // Advance 20 ticks -> ejecting
        g.tick += 20;
        tick_vault(&mut g, dim, vpos);
        let cur = g.world.get_block(vpos.x, vpos.y, vpos.z);
        assert_eq!(b.get_prop(cur, "vault_state"), Some("ejecting"));

        // Step ejection until queue empties -> returns to inactive (player already rewarded)
        let before_items = g.entities.list.len();
        for _ in 0..20 {
            g.tick += 20;
            tick_vault(&mut g, dim, vpos);
            let st = g.world.get_block(vpos.x, vpos.y, vpos.z);
            if b.get_prop(st, "vault_state") == Some("inactive") {
                break;
            }
        }
        assert!(g.entities.list.len() > before_items, "vault must eject reward items");
        assert_eq!(b.get_prop(g.world.get_block(vpos.x, vpos.y, vpos.z), "vault_state"), Some("inactive"));
    }

    #[test]
    fn trial_spawner_waits_for_mobs_to_die_before_ejecting_reward() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("trial_sm");
        let dim = DimensionId::Overworld;
        let b = &rine_data::get().blocks;
        let tpos = crate::game::redstone::game_tests::origin(&g).offset(4, 1, 4);
        let tst = b.parse_state("minecraft:trial_spawner[ominous=false,trial_spawner_state=waiting_for_players]").unwrap();
        g.world.set_block(tpos, tst);
        // Set small config: total_mobs=1, simultaneous_mobs=1
        let cfg = Tag::compound()
            .with("total_mobs", Tag::Float(1.0))
            .with("simultaneous_mobs", Tag::Float(1.0))
            .with("ticks_between_spawn", Tag::Int(1));
        set_be_and_sync(&mut g, dim, tpos, Tag::compound().with("normal_config", cfg));

        let pslot = crate::game::redstone::game_tests::add_test_player(
            &mut g,
            "TrialTester",
            [tpos.x as f64 + 0.5, tpos.y as f64, tpos.z as f64 + 2.5],
        );
        g.player(pslot).unwrap().gamemode = 0;

        // Detect player -> active
        g.tick = 10;
        tick_trial_spawner(&mut g, dim, tpos, true);
        assert_eq!(b.get_prop(g.world.get_block(tpos.x, tpos.y, tpos.z), "trial_spawner_state"), Some("active"));

        // Spawn 1 mob
        g.tick = 11;
        tick_trial_spawner(&mut g, dim, tpos, true);
        // While mob is alive, MUST remain active (not ejecting!)
        g.tick = 15;
        tick_trial_spawner(&mut g, dim, tpos, true);
        assert_eq!(b.get_prop(g.world.get_block(tpos.x, tpos.y, tpos.z), "trial_spawner_state"), Some("active"));

        // Kill all spawned mobs -> waiting_for_reward_ejection -> ejecting_reward -> cooldown
        for e in &mut g.entities.list {
            if let entity::Kind::Mob(m) = &mut e.kind {
                m.dead = true;
            }
        }
        g.tick = 16;
        tick_trial_spawner(&mut g, dim, tpos, true);
        assert_eq!(b.get_prop(g.world.get_block(tpos.x, tpos.y, tpos.z), "trial_spawner_state"), Some("waiting_for_reward_ejection"));

        g.tick += 40;
        tick_trial_spawner(&mut g, dim, tpos, true);
        assert_eq!(b.get_prop(g.world.get_block(tpos.x, tpos.y, tpos.z), "trial_spawner_state"), Some("ejecting_reward"));

        g.tick += 1;
        tick_trial_spawner(&mut g, dim, tpos, true);
        g.tick += 30;
        tick_trial_spawner(&mut g, dim, tpos, true);
        assert_eq!(b.get_prop(g.world.get_block(tpos.x, tpos.y, tpos.z), "trial_spawner_state"), Some("cooldown"));
    }

    #[test]
    fn tick_spawners_runs_vault_when_spawner_blocks_disabled_and_beyond_40_blocks() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("vault_no_40_cap");
        let dim = DimensionId::Overworld;
        let b = &rine_data::get().blocks;
        let vpos = crate::game::redstone::game_tests::origin(&g).offset(2, 1, 2);
        let vst = b.parse_state("minecraft:vault[ominous=false,vault_state=unlocking]").unwrap();
        g.world.set_block(vpos, vst);
        let server_data = Tag::compound()
            .with("state_updating_resumes_at", Tag::Long(20))
            .with(
                "items_to_eject",
                Tag::List(vec![Tag::compound()
                    .with("id", Tag::String("minecraft:emerald".into()))
                    .with("count", Tag::Int(1))]),
            );
        set_be_and_sync(&mut g, dim, vpos, Tag::compound().with("server_data", server_data));

        // Disable spawner_blocks_work AND place player 80 blocks away: Vault must still advance!
        g.rules.set(crate::game::cmd::rules::IDX_SPAWNER_BLOCKS_WORK, crate::game::cmd::rules::Value::Bool(false));
        let _ = crate::game::redstone::game_tests::add_test_player(
            &mut g,
            "FarViewer",
            [vpos.x as f64 + 80.5, vpos.y as f64, vpos.z as f64 + 0.5],
        );
        g.tick = 20;
        crate::game::structures::spawner::tick_spawners(&mut g);
        assert_eq!(
            b.get_prop(g.world.get_block(vpos.x, vpos.y, vpos.z), "vault_state"),
            Some("ejecting")
        );
    }
}
