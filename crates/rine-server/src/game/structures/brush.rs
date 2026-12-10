//! Vanilla 26.3 Archaeology brushing (`BrushItem`, `BrushableBlock`, `BrushableBlockEntity`).
//!
//! Hot-path lookups use a one-time `OnceLock<BrushLut>` with numeric block/state/item IDs
//! (zero string comparisons per tick) and sparse per-world `BrushState` storage.

use std::sync::OnceLock;

use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::{ChunkPos, DimensionId};

use crate::game::{blockent, entity, world::World, Game};
use crate::out;
use crate::stack::Stack;

use super::loot_table;

/// `BrushItem.USE_DURATION` (200 ticks = 10 seconds).
pub const BRUSH_USE_DURATION: u32 = 200;
/// `BrushableBlockEntity.BRUSH_COOLDOWN_TICKS`.
pub const BRUSH_COOLDOWN_TICKS: u64 = 10;
/// `BrushableBlockEntity.BRUSH_RESET_TICKS`.
pub const BRUSH_RESET_TICKS: u64 = 40;
/// `BrushableBlockEntity.checkReset` retraction step delay.
pub const BRUSH_RETRACTION_TICKS: u64 = 4;
/// `BrushableBlockEntity.REQUIRED_BRUSHES_TO_BREAK`.
pub const REQUIRED_BRUSHES_TO_BREAK: u8 = 10;
/// `BrushableBlock.TICK_DELAY`.
pub const BRUSH_BLOCK_TICK_DELAY: u32 = 2;
/// `LevelEvent.PARTICLES_AND_SOUND_BRUSH_BLOCK_COMPLETE`.
pub const LEVEL_EVENT_BRUSH_COMPLETE: i32 = 3008;
/// `SoundSource.BLOCKS` protocol category ordinal.
const SOUND_BLOCKS: i32 = 4;

/// Transient per-block brushing progress (vanilla `BrushableBlockEntity` runtime fields).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BrushState {
    brush_count: u8,
    resets_at: u64,
    cooldown_until: u64,
    hit_direction: Option<u8>,
}

struct BrushLut {
    suspicious_sand_block: u16,
    suspicious_gravel_block: u16,
    sand_default: u16,
    gravel_default: u16,
    sand_dusted: [u16; 4],
    gravel_dusted: [u16; 4],
    water_block: u16,
    lava_block: u16,
    brushable_be_type: u32,
}

fn lut() -> &'static BrushLut {
    static LUT: OnceLock<BrushLut> = OnceLock::new();
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let sand_def = b.default_state("minecraft:suspicious_sand");
        let gravel_def = b.default_state("minecraft:suspicious_gravel");
        let dusted_states = |base: u16| -> [u16; 4] {
            let mut out = [base; 4];
            for (i, val) in ["0", "1", "2", "3"].iter().enumerate() {
                out[i] = b.with_prop(base, "dusted", val).unwrap_or(base);
            }
            out
        };
        let brushable_be_type = d
            .registries
            .find("minecraft:block_entity_type")
            .and_then(|r| r.id("minecraft:brushable_block"))
            .unwrap_or(0);
        BrushLut {
            suspicious_sand_block: b.state(sand_def).block,
            suspicious_gravel_block: b.state(gravel_def).block,
            sand_default: b.default_state("minecraft:sand"),
            gravel_default: b.default_state("minecraft:gravel"),
            sand_dusted: dusted_states(sand_def),
            gravel_dusted: dusted_states(gravel_def),
            water_block: b.state(b.default_state("minecraft:water")).block,
            lava_block: b.state(b.default_state("minecraft:lava")).block,
            brushable_be_type,
        }
    })
}

/// Vanilla `BrushableBlockEntity.getCompletionState`: maps `brushCount` (0..=10) to `dusted` (0..=3).
#[inline]
pub const fn completion_state(brush_count: u8) -> u8 {
    if brush_count == 0 {
        0
    } else if brush_count < 3 {
        1
    } else if brush_count < 6 {
        2
    } else {
        3
    }
}

#[inline]
fn dusted_state(block: u16, stage: u8) -> Option<u16> {
    let l = lut();
    let idx = (stage as usize).min(3);
    if block == l.suspicious_sand_block {
        Some(l.sand_dusted[idx])
    } else if block == l.suspicious_gravel_block {
        Some(l.gravel_dusted[idx])
    } else {
        None
    }
}

#[inline]
fn turns_into(block: u16) -> Option<u16> {
    let l = lut();
    if block == l.suspicious_sand_block {
        Some(l.sand_default)
    } else if block == l.suspicious_gravel_block {
        Some(l.gravel_default)
    } else {
        None
    }
}

#[inline]
fn brush_sound_for(block: u16) -> &'static str {
    let l = lut();
    if block == l.suspicious_sand_block {
        "minecraft:item.brush.brushing.sand"
    } else if block == l.suspicious_gravel_block {
        "minecraft:item.brush.brushing.gravel"
    } else {
        "minecraft:item.brush.brushing.generic"
    }
}

/// 3D voxel DDA raycast matching vanilla `ClipContext(OUTLINE, FLUID_NONE)` along a player's view vector.
/// Returns `(block_pos, hit_face, hit_location, block_state)` where `hit_face` is protocol/legacy Direction (0..=5).
pub fn raycast_block(world: &World, eye: [f64; 3], yaw: f32, pitch: f32, reach: f64) -> Option<(BlockPos, u8, [f64; 3], u16)> {
    let yr = (yaw as f64).to_radians();
    let pr = (pitch as f64).to_radians();
    let dx = -yr.sin() * pr.cos();
    let dy = -pr.sin();
    let dz = yr.cos() * pr.cos();

    let b = &rine_data::get().blocks;
    let l = lut();
    let is_hittable = |st: u16| -> bool {
        if b.is_air(st) {
            return false;
        }
        let blk = b.state(st).block;
        blk != l.water_block && blk != l.lava_block
    };

    let mut x = eye[0].floor() as i32;
    let mut y = eye[1].floor() as i32;
    let mut z = eye[2].floor() as i32;

    if !world.is_loaded(x, z) {
        return None;
    }
    let st0 = world.get_block(x, y, z);
    if is_hittable(st0) {
        let face = dominant_opposite_face(dx, dy, dz);
        return Some((BlockPos::new(x, y, z), face, eye, st0));
    }

    let step_x = if dx > 0.0 { 1 } else if dx < 0.0 { -1 } else { 0 };
    let step_y = if dy > 0.0 { 1 } else if dy < 0.0 { -1 } else { 0 };
    let step_z = if dz > 0.0 { 1 } else if dz < 0.0 { -1 } else { 0 };

    let t_delta_x = if step_x != 0 { (1.0 / dx).abs() } else { f64::INFINITY };
    let t_delta_y = if step_y != 0 { (1.0 / dy).abs() } else { f64::INFINITY };
    let t_delta_z = if step_z != 0 { (1.0 / dz).abs() } else { f64::INFINITY };

    let mut t_max_x = if step_x > 0 {
        ((x as f64 + 1.0) - eye[0]) * t_delta_x
    } else if step_x < 0 {
        (eye[0] - x as f64) * t_delta_x
    } else {
        f64::INFINITY
    };
    let mut t_max_y = if step_y > 0 {
        ((y as f64 + 1.0) - eye[1]) * t_delta_y
    } else if step_y < 0 {
        (eye[1] - y as f64) * t_delta_y
    } else {
        f64::INFINITY
    };
    let mut t_max_z = if step_z > 0 {
        ((z as f64 + 1.0) - eye[2]) * t_delta_z
    } else if step_z < 0 {
        (eye[2] - z as f64) * t_delta_z
    } else {
        f64::INFINITY
    };

    for _ in 0..32 {
        let (t, face) = if t_max_x <= t_max_y && t_max_x <= t_max_z {
            let t = t_max_x;
            t_max_x += t_delta_x;
            x += step_x;
            (t, if step_x > 0 { 4u8 } else { 5u8 }) // WEST=4, EAST=5
        } else if t_max_y <= t_max_z {
            let t = t_max_y;
            t_max_y += t_delta_y;
            y += step_y;
            (t, if step_y > 0 { 0u8 } else { 1u8 }) // DOWN=0, UP=1
        } else {
            let t = t_max_z;
            t_max_z += t_delta_z;
            z += step_z;
            (t, if step_z > 0 { 2u8 } else { 3u8 }) // NORTH=2, SOUTH=3
        };
        if t > reach {
            break;
        }
        if !world.is_loaded(x, z) {
            break;
        }
        let st = world.get_block(x, y, z);
        if is_hittable(st) {
            let hit = [eye[0] + dx * t, eye[1] + dy * t, eye[2] + dz * t];
            return Some((BlockPos::new(x, y, z), face, hit, st));
        }
    }
    None
}

#[inline]
fn dominant_opposite_face(dx: f64, dy: f64, dz: f64) -> u8 {
    let (ax, ay, az) = (dx.abs(), dy.abs(), dz.abs());
    if ay >= ax && ay >= az {
        if dy > 0.0 { 0 } else { 1 }
    } else if ax >= az {
        if dx > 0.0 { 4 } else { 5 }
    } else if dz > 0.0 {
        2
    } else {
        3
    }
}

/// Vanilla `BrushItem.useOn`: returns true if the player's view raycast currently hits a block within reach.
pub fn can_start_brushing(g: &Game, slot: usize) -> bool {
    let Some(p) = g.players.get(slot).and_then(|o| o.as_ref()) else { return false };
    if p.dead || p.gamemode == 3 {
        return false;
    }
    let reach = if p.gamemode == 1 { 5.0 } else { 4.5 };
    raycast_block(g.dim_world(p.dim), p.eye(), p.yaw, p.pitch, reach).is_some()
}

/// Vanilla `BrushItem.onUseTick`. Returns `true` to keep using the brush, `false` to release it.
pub fn on_use_tick(g: &mut Game, slot: usize, inv_slot: usize, elapsed: u64) -> bool {
    let Some((dim, eye, yaw, pitch, creative)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
        (p.dim, p.eye(), p.yaw, p.pitch, p.gamemode == 1)
    }) else {
        return false;
    };
    let reach = if creative { 5.0 } else { 4.5 };
    let Some((pos, face, _hit, state)) = raycast_block(g.dim_world(dim), eye, yaw, pitch, reach) else {
        return false;
    };

    // Vanilla: `timeElapsed = 200 - ticksRemaining + 1` == `elapsed + 1`; triggers when `timeElapsed % 10 == 5`.
    if (elapsed + 1) % 10 != 5 {
        return true;
    }

    let blk = rine_data::get().blocks.state(state).block;
    let sound = brush_sound_for(blk);
    let sound_pos = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];
    crate::game::track::sound_near_dim(g, dim, sound, SOUND_BLOCKS, sound_pos, 1.0, 1.0, Some(slot));

    let l = lut();
    if blk == l.suspicious_sand_block || blk == l.suspicious_gravel_block {
        if brush_block(g, dim, pos, state, face, Some(slot)) {
            crate::game::durability::wear(g, slot, inv_slot, 1);
        }
    }
    true
}

/// Vanilla `BrushableBlockEntity.brush`: advances brushing progress, unpacks `LootTable` on first
/// brush, updates `dusted` blockstate & block entity sync packet, and completes at 10 brushes.
/// Returns `true` when brushing completes and the brush should take 1 durability damage.
pub fn brush_block(
    g: &mut Game,
    dim: DimensionId,
    pos: BlockPos,
    state: u16,
    face: u8,
    player_slot: Option<usize>,
) -> bool {
    let blk = rine_data::get().blocks.state(state).block;
    let Some(turns_into_state) = turns_into(blk) else {
        return false;
    };

    let game_time = g.tick;
    let mut bs = g.dim_world(dim).brush_state(pos).unwrap_or_default();
    if bs.hit_direction.is_none() {
        bs.hit_direction = Some(face);
    }
    bs.resets_at = game_time.saturating_add(BRUSH_RESET_TICKS);
    if game_time < bs.cooldown_until {
        g.dim_world_mut(dim).set_brush_state(pos, bs);
        return false;
    }
    bs.cooldown_until = game_time.saturating_add(BRUSH_COOLDOWN_TICKS);

    unpack_loot_table(g, player_slot, dim, pos);

    let prev_stage = completion_state(bs.brush_count);
    bs.brush_count = bs.brush_count.saturating_add(1);

    if bs.brush_count >= REQUIRED_BRUSHES_TO_BREAK {
        drop_content(g, player_slot, dim, pos, bs.hit_direction);
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let ev = out::frame(out::level_event(LEVEL_EVENT_BRUSH_COMPLETE, pos, state as i32));
        g.send_chunk_viewers_dim(dim, cp, &ev);
        g.dim_world_mut(dim).set_block(pos, turns_into_state);
        // Schedule falling check for the replacement sand/gravel block (`FallingBlock.onPlace`, delay 2).
        schedule_brush_tick(g, dim, pos, rine_data::get().blocks.state(turns_into_state).block);
        return true;
    }

    g.dim_world_mut(dim).set_brush_state(pos, bs);
    schedule_brush_tick(g, dim, pos, blk);

    let next_stage = completion_state(bs.brush_count);
    if prev_stage != next_stage {
        if let Some(next_st) = dusted_state(blk, next_stage) {
            g.dim_world_mut(dim).set_block(pos, next_st);
        }
        send_brushable_update(g, dim, pos, bs.hit_direction);
    }
    false
}

/// Vanilla `BrushableBlockEntity.checkReset`, invoked from `BrushableBlock.tick` (`falling::tick`).
/// Returns `(current_state, should_reschedule)`.
pub fn check_reset(g: &mut Game, dim: DimensionId, pos: BlockPos, state: u16) -> (u16, bool) {
    let Some(mut bs) = g.dim_world(dim).brush_state(pos) else {
        return (state, false);
    };
    let blk = rine_data::get().blocks.state(state).block;
    let mut cur_state = state;
    let game_time = g.tick;

    if bs.brush_count != 0 && game_time >= bs.resets_at {
        let prev_stage = completion_state(bs.brush_count);
        bs.brush_count = bs.brush_count.saturating_sub(2);
        let next_stage = completion_state(bs.brush_count);
        bs.resets_at = game_time.saturating_add(BRUSH_RETRACTION_TICKS);
        if prev_stage != next_stage {
            if let Some(next_st) = dusted_state(blk, next_stage) {
                g.dim_world_mut(dim).set_block(pos, next_st);
                cur_state = next_st;
            }
            let dir_for_client = if bs.brush_count == 0 { None } else { bs.hit_direction };
            send_brushable_update(g, dim, pos, dir_for_client);
        }
    }

    if bs.brush_count == 0 {
        g.dim_world_mut(dim).remove_brush_state(pos);
        (cur_state, false)
    } else {
        g.dim_world_mut(dim).set_brush_state(pos, bs);
        (cur_state, true)
    }
}

/// Vanilla `BrushableBlockEntity.unpackLootTable`.
fn unpack_loot_table(g: &mut Game, player_slot: Option<usize>, dim: DimensionId, pos: BlockPos) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let table_and_seed = g.dim_world(dim).chunks.get(&cp).and_then(|s| blockent::find(&s.chunk, pos)).and_then(|be| {
        let nbt = be.nbt.as_ref()?;
        let Tag::String(table) = nbt.get("LootTable")? else { return None };
        let seed = match nbt.get("LootTableSeed") {
            Some(Tag::Long(v)) => *v,
            _ => 0,
        };
        Some((table.clone(), seed))
    });
    let Some((table_id, raw_seed)) = table_and_seed else {
        return;
    };
    let effective_seed = if raw_seed != 0 {
        raw_seed
    } else {
        (g.tick as i64).wrapping_mul(0x5DEECE66Du64 as i64)
            ^ (pos.x as i64).wrapping_mul(341_873_128_712)
            ^ (pos.z as i64).wrapping_mul(132_897_987_541)
    };
    let luck = player_slot
        .and_then(|s| g.players.get(s).and_then(|o| o.as_ref()).map(|p| p.eid))
        .map_or(0.0, |eid| g.cs.effect.attr_value(eid, crate::game::cmd::commands::core::effect::ATTR_LUCK) as f32);
    let origin = Some([pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5]);
    let rolled = loot_table::roll_items_with_luck_origin(&table_id, luck, origin, effective_seed).into_iter().next();

    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
            let tag = be.nbt.get_or_insert_with(Tag::compound);
            if let Tag::Compound(fields) = tag {
                fields.retain(|(k, _)| k != "LootTable" && k != "LootTableSeed" && k != "item");
                if let Some(st) = rolled.filter(|s| !s.is_empty()) {
                    fields.push(("item".to_string(), st.to_nbt()));
                }
            }
            slot.chunk.dirty = true;
        }
    }
    if let Some(ps) = player_slot {
        g.check_player_generates_container_loot_advancements(ps, &table_id);
    }
}

/// Vanilla `BrushableBlockEntity.dropContent`: spawns the stored item in the brushed face's adjacent block.
fn drop_content(g: &mut Game, player_slot: Option<usize>, dim: DimensionId, pos: BlockPos, hit_direction: Option<u8>) {
    unpack_loot_table(g, player_slot, dim, pos);
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let item = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .and_then(|be| be.nbt.as_ref())
        .and_then(|t| t.get("item"))
        .and_then(Stack::from_nbt)
        .filter(|s| !s.is_empty());
    let Some(stack) = item else {
        return;
    };

    // Clear stored item on the block entity (`this.item = ItemStack.EMPTY`).
    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        if let Some(be) = blockent::find_mut(&mut slot.chunk, pos) {
            if let Some(Tag::Compound(fields)) = be.nbt.as_mut() {
                fields.retain(|(k, _)| k != "item");
            }
            slot.chunk.dirty = true;
        }
    }

    // `EntityTypes.ITEM`: width = 0.25, height = 0.25 => center offset is (0.5, 0.5 + 0.125, 0.5).
    let drop_dir = hit_direction.unwrap_or(1); // Direction.UP
    let drop_pos = pos.relative(drop_dir);
    let xo = drop_pos.x as f64 + 0.5;
    let yo = drop_pos.y as f64 + 0.625;
    let zo = drop_pos.z as f64 + 0.5;
    let split = 10 + ((g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (pos.x as u64) ^ (pos.z as u64)) % 21) as i32;
    let drop_stack = stack.with_count(stack.count.min(split));
    entity::spawn_item_in(g, dim, [xo, yo, zo], [0.0, 0.0, 0.0], drop_stack, 10);
}

/// Vanilla `BrushableBlockEntity.getUpdateTag` + `ClientboundBlockEntityDataPacket`:
/// encodes once and sends to all viewers of the chunk.
fn send_brushable_update(g: &mut Game, dim: DimensionId, pos: BlockPos, hit_direction: Option<u8>) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let item_tag = g
        .dim_world(dim)
        .chunks
        .get(&cp)
        .and_then(|s| blockent::find(&s.chunk, pos))
        .and_then(|be| be.nbt.as_ref())
        .and_then(|t| t.get("item"))
        .cloned();
    let mut tag = Tag::compound();
    if let Some(dir) = hit_direction {
        blockent::put(&mut tag, "hit_direction", Tag::Byte(dir as i8));
    }
    if let Some(it) = item_tag {
        blockent::put(&mut tag, "item", it);
    }
    let tid = lut().brushable_be_type;
    let pkt = out::frame(out::block_entity_data(pos, tid, &tag));
    g.send_chunk_viewers_dim(dim, cp, &pkt);
}

#[inline]
fn schedule_brush_tick(g: &mut Game, dim: DimensionId, pos: BlockPos, blk: u16) {
    let w = g.dim_world_mut(dim);
    if w.is_loaded(pos.x, pos.z) {
        let t = w.rs_time;
        w.redstone.schedule_at(pos, blk, t.saturating_add(BRUSH_BLOCK_TICK_DELAY as u64), 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::game::Game;
    use crate::net::{ClientInfo, NewPlayer, Out, Shared};
    use rine_world::chunk::{BlockEntity, Chunk};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering as AO};
    use std::sync::Arc;

    fn make_brush_game(tag: &str) -> (Game, usize, std::path::PathBuf, crossbeam_channel::Sender<bytes::BytesMut>) {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine_brush_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            vanilla_vegetation: false,
            generate_structures: false,
            view_distance: 2,
            ..Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(Shared {
            config,
            online: AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let running = Arc::new(AtomicBool::new(true));
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, running);
        let cp = ChunkPos::new(0, 0);
        let mut ch = Chunk::new(cp);
        let stone = rine_data::get().blocks.default_state("minecraft:stone");
        for x in 0..16 {
            for z in 0..16 {
                ch.set_raw(x, 63, z, stone);
            }
        }
        ch.finish_bulk();
        g.world.chunks.insert(
            cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(ch),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            },
        );
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let (in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        let bl = Arc::new(AtomicUsize::new(0));
        let bl2 = bl.clone();
        std::thread::spawn(move || {
            while let Some(o) = rx.blocking_recv() {
                if let Out::Batch(v) = o {
                    let n: usize = v.iter().map(|b| b.len()).sum();
                    bl2.fetch_sub(n, AO::Relaxed);
                }
            }
        });
        let _ = shared.new_players.send(NewPlayer {
            uuid: uuid::Uuid::new_v4(),
            name: format!("arch_{tag}"),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 4, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: bl,
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().next().unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.gamemode = 0; // survival
            p.pos = [2.5, 64.0, 2.5];
            p.yaw = 0.0; // looking +Z toward (2, 65, 4)
            p.pitch = 0.0;
        }
        (g, slot, dir, in_tx)
    }

    #[test]
    fn completion_state_matches_vanilla_thresholds() {
        let expected = [0, 1, 1, 2, 2, 2, 3, 3, 3, 3, 3];
        for (count, &stage) in expected.iter().enumerate() {
            assert_eq!(completion_state(count as u8), stage, "count={count}");
        }
    }

    #[test]
    fn raycast_dda_returns_exact_face_and_skips_air_and_water() {
        let (mut g, _slot, dir, _keep) = make_brush_game("dda");
        let b = &rine_data::get().blocks;
        let water = b.default_state("minecraft:water");
        let susp = b.default_state("minecraft:suspicious_sand");
        g.world.set_block(BlockPos::new(2, 65, 3), water);
        g.world.set_block(BlockPos::new(2, 65, 4), susp);

        // Looking +Z from (2.5, 65.62, 2.5) hits NORTH face (2) of (2, 65, 4), skipping water at (2, 65, 3)
        let hit = raycast_block(&g.world, [2.5, 65.62, 2.5], 0.0, 0.0, 4.5);
        let (pos, face, _, st) = hit.expect("should hit suspicious_sand through water");
        assert_eq!(pos, BlockPos::new(2, 65, 4));
        assert_eq!(face, 2, "entering from -Z must hit NORTH face (2)");
        assert_eq!(st, susp);

        // Looking straight down from (2.5, 65.62, 2.5) hits UP face (1) of stone floor at (2, 63, 2)
        let down = raycast_block(&g.world, [2.5, 65.62, 2.5], 0.0, 90.0, 4.5);
        let (pos2, face2, _, _) = down.expect("should hit floor");
        assert_eq!(pos2, BlockPos::new(2, 63, 2));
        assert_eq!(face2, 1, "entering from +Y must hit UP face (1)");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn brush_ten_step_progression_loot_unpack_drop_and_durability() {
        let (mut g, slot, dir, _keep) = make_brush_game("ten_step");
        let d = rine_data::get();
        let susp = d.blocks.default_state("minecraft:suspicious_sand");
        let sand = d.blocks.default_state("minecraft:sand");
        let brush_item = d.items.by_name("minecraft:brush").unwrap().id;
        let target = BlockPos::new(2, 65, 4);

        g.world.set_block(target, susp);
        let cp = ChunkPos::new(0, 0);
        let tid = lut().brushable_be_type;
        if let Some(cslot) = g.world.chunks.get_mut(&cp) {
            cslot.chunk.block_entities.retain(|e| !(e.x == 2 && e.y == 65 && e.z == 4));
            cslot.chunk.block_entities.push(BlockEntity {
                x: 2,
                y: 65,
                z: 4,
                type_id: tid,
                nbt: Some(
                    Tag::compound()
                        .with("LootTable", Tag::String("minecraft:archaeology/desert_pyramid".into()))
                        .with("LootTableSeed", Tag::Long(12345)),
                ),
            });
        }
        let inv_slot = 36usize;
        if let Some(p) = g.player(slot) {
            p.inv.slots[inv_slot] = Stack::new(brush_item, 1);
        }

        // Simulate BrushItem.onUseTick for elapsed = 0..=94
        let mut stages_seen = Vec::new();
        for elapsed in 0u64..=94 {
            g.tick = 100 + elapsed;
            let keep = on_use_tick(&mut g, slot, inv_slot, elapsed);
            assert!(keep);
            if (elapsed + 1) % 10 == 5 {
                let st = g.world.get_block(target.x, target.y, target.z);
                if st == sand {
                    stages_seen.push(255u8);
                } else {
                    let dusted = d.blocks.get_prop(st, "dusted").unwrap().parse::<u8>().unwrap();
                    stages_seen.push(dusted);
                }
            }
            // After first brush (elapsed == 4), LootTable must be unpacked into `item`
            if elapsed == 4 {
                let be = blockent::find(&g.world.chunks.get(&cp).unwrap().chunk, target).unwrap();
                let nbt = be.nbt.as_ref().unwrap();
                assert!(nbt.get("LootTable").is_none(), "LootTable must be cleared after first brush");
                assert!(nbt.get("item").is_some(), "unpacked item must be stored on block entity");
            }
        }

        // 10 brush hits at elapsed = 4, 14, 24, 34, 44, 54, 64, 74, 84, 94:
        // counts = 1, 2, 3, 4, 5, 6, 7, 8, 9, 10 => dusted = 1, 1, 2, 2, 2, 3, 3, 3, 3, sand(255)
        assert_eq!(stages_seen, vec![1, 1, 2, 2, 2, 3, 3, 3, 3, 255]);
        assert_eq!(g.world.get_block(target.x, target.y, target.z), sand);

        // Brush took 1 durability damage in survival mode
        assert_eq!(g.player(slot).unwrap().inv.slots[inv_slot].damage, 1);

        // Item entity spawned at NORTH neighbor (2, 65, 3) with exact center (2.5, 65.625, 3.5) and zero velocity
        let item_ent = g
            .entities
            .list
            .iter()
            .find(|e| matches!(e.kind, crate::game::entity::Kind::Item { .. }))
            .expect("archaeology item entity must spawn on completion");
        assert!((item_ent.pos[0] - 2.5).abs() < 1e-6);
        assert!((item_ent.pos[1] - 65.625).abs() < 1e-6);
        assert!((item_ent.pos[2] - 3.5).abs() < 1e-6);
        assert_eq!(item_ent.vel, [0.0, 0.0, 0.0]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_reset_retracts_after_40_ticks_and_steps_every_4_ticks() {
        let (mut g, _slot, dir, _keep) = make_brush_game("reset");
        let d = rine_data::get();
        let susp = d.blocks.default_state("minecraft:suspicious_gravel");
        let target = BlockPos::new(2, 65, 4);
        g.world.set_block(target, susp);

        // Brush 4 times (10 ticks apart) => brush_count = 4, dusted = 2, resets_at = 130 + 40 = 170
        for i in 0..4u64 {
            g.tick = 100 + i * 10;
            let st = g.world.get_block(target.x, target.y, target.z);
            assert!(!brush_block(&mut g, DimensionId::Overworld, target, st, 1, None));
        }
        let st_mid = g.world.get_block(target.x, target.y, target.z);
        assert_eq!(d.blocks.get_prop(st_mid, "dusted"), Some("2"));

        // 10-tick cooldown blocks brushing at tick 135 (< 140)
        g.tick = 135;
        assert!(!brush_block(&mut g, DimensionId::Overworld, target, st_mid, 1, None));
        assert_eq!(g.world.brush_state(target).unwrap().brush_count, 4);

        // Reset was refreshed to 135 + 40 = 175. At tick 174, no retraction yet, reschedule = true
        g.tick = 174;
        let (st_174, resched) = check_reset(&mut g, DimensionId::Overworld, target, st_mid);
        assert!(resched);
        assert_eq!(d.blocks.get_prop(st_174, "dusted"), Some("2"));

        // At tick 175, count 4 -> 2, dusted 2 -> 1, next reset = 179
        g.tick = 175;
        let (st_175, resched) = check_reset(&mut g, DimensionId::Overworld, target, st_174);
        assert!(resched);
        assert_eq!(d.blocks.get_prop(st_175, "dusted"), Some("1"));
        assert_eq!(g.world.brush_state(target).unwrap().brush_count, 2);

        // At tick 179, count 2 -> 0, dusted 1 -> 0, state cleared, reschedule = false
        g.tick = 179;
        let (st_179, resched) = check_reset(&mut g, DimensionId::Overworld, target, st_175);
        assert!(!resched);
        assert_eq!(d.blocks.get_prop(st_179, "dusted"), Some("0"));
        assert!(g.world.brush_state(target).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn armadillo_brush_drops_scute_and_wears_16_durability() {
        rine_data::init();
        let d = rine_data::get();
        let arm_ty = d.entities.id("armadillo").unwrap() as u16;
        let brush = Stack::new(d.items.by_name("minecraft:brush").unwrap().id, 1);
        let scute_id = d.items.by_name("minecraft:armadillo_scute").unwrap().id;
        let puuid = uuid::Uuid::new_v4();

        let mut adult = crate::game::entity::ai::MobState::new(arm_ty);
        let out = crate::game::entity::ai::interact_mob::interact_mob(&mut adult, "armadillo", puuid, &brush);
        assert!(out.handled && out.wear_tool && out.wear_amount == 16);
        assert_eq!(out.sound, Some("minecraft:entity.armadillo.brush"));
        assert_eq!(out.drop_items.len(), 1);
        assert_eq!(out.drop_items[0].item, scute_id);

        let mut baby = crate::game::entity::ai::MobState::new(arm_ty);
        baby.is_baby = true;
        let baby_out = crate::game::entity::ai::interact_mob::interact_mob(&mut baby, "armadillo", puuid, &brush);
        assert!(!baby_out.handled && baby_out.drop_items.is_empty());
    }
}
