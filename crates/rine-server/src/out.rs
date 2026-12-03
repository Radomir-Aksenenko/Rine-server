//! Clientbound play packet builders. Each returns the raw `id + body`
//! payload; callers frame it once (`frame()`) and fan the Frame out.

use bytes::{Bytes, BytesMut};
use rine_protocol::frame::{encode_frame, encode_packet, packet};
use rine_protocol::ids::play::*;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, ProtoError, Reader, Writer};
use crate::stack::Stack;
use std::sync::atomic::{AtomicI32, Ordering};
use uuid::Uuid;

/// Server-wide compression threshold (set once at startup).
pub static THRESHOLD: AtomicI32 = AtomicI32::new(256);

#[inline]
pub fn frame(p: BytesMut) -> Bytes {
    encode_frame(&p, THRESHOLD.load(Ordering::Relaxed)).0
}

#[inline]
pub fn frame_packet(id: i32, f: impl FnOnce(&mut BytesMut)) -> Bytes {
    encode_packet(id, THRESHOLD.load(Ordering::Relaxed), f).0
}

pub fn write_text(b: &mut BytesMut, t: &Text) {
    t.write_network_nbt(b);
}

/// LpVec3 velocity encoding (docs/spec/03 section 1.6).
/// `LpVec3.read` (`net.minecraft.network.LpVec3`).
pub fn read_lpvec3(r: &mut Reader) -> Result<[f64; 3], ProtoError> {
    let lowest = r.u8()? as u64;
    if lowest == 0 {
        return Ok([0.0, 0.0, 0.0]);
    }
    let middle = r.u8()? as u64;
    let highest = (r.i32()? as u32) as u64;
    let buffer = (highest << 16) | (middle << 8) | lowest;
    let mut scale = lowest & 3;
    if (lowest & 4) == 4 {
        let extra = (r.varint()? as u32) as u64;
        scale |= extra << 2;
    }
    let unpack = |v: u64| ((v & 32767).min(32766) as f64) * 2.0 / 32766.0 - 1.0;
    let sf = scale as f64;
    Ok([unpack(buffer >> 3) * sf, unpack(buffer >> 18) * sf, unpack(buffer >> 33) * sf])
}

pub fn write_lpvec3(b: &mut BytesMut, x: f64, y: f64, z: f64) {
    const ABS_MAX: f64 = 1.7179869183E10;
    const ABS_MIN: f64 = 3.051944088384301E-5;
    let s = |v: f64| if v.is_nan() { 0.0 } else { v.clamp(-ABS_MAX, ABS_MAX) };
    let (x, y, z) = (s(x), s(y), s(z));
    let cb = x.abs().max(y.abs()).max(z.abs());
    if cb < ABS_MIN {
        b.w_u8(0);
        return;
    }
    let scale = cb.ceil() as i64;
    let partial = (scale & 3) != scale;
    let markers = if partial { (scale & 3) | 4 } else { scale };
    let q = |c: f64| -> i64 { ((c / scale as f64 * 0.5 + 0.5) * 32766.0).round() as i64 & 0x7FFF };
    let buf: i64 = markers | (q(x) << 3) | (q(y) << 18) | (q(z) << 33);
    b.w_u8(buf as u8);
    b.w_u8((buf >> 8) as u8);
    b.w_i32((buf >> 16) as i32);
    if partial {
        b.w_varint((scale >> 2) as i32);
    }
}

#[inline]
pub fn angle(deg: f32) -> u8 {
    ((deg * 256.0 / 360.0).floor() as i32) as u8
}

pub fn keep_alive(id: i64) -> BytesMut {
    packet(C_KEEP_ALIVE, |b| b.w_i64(id))
}

pub fn system_chat(t: &Text, overlay: bool) -> BytesMut {
    packet(C_SYSTEM_CHAT, |b| {
        write_text(b, t);
        b.w_bool(overlay);
    })
}

pub fn disconnect(t: &Text) -> BytesMut {
    packet(C_DISCONNECT, |b| write_text(b, t))
}

pub fn game_event(ev: u8, param: f32) -> BytesMut {
    packet(C_GAME_EVENT, |b| {
        b.w_u8(ev);
        b.w_f32(param);
    })
}

pub fn player_position(tp_id: i32, x: f64, y: f64, z: f64, yaw: f32, pitch: f32) -> BytesMut {
    packet(C_PLAYER_POSITION, |b| {
        b.w_varint(tp_id);
        b.w_f64(x);
        b.w_f64(y);
        b.w_f64(z);
        b.w_f64(0.0);
        b.w_f64(0.0);
        b.w_f64(0.0);
        b.w_f32(yaw);
        b.w_f32(pitch);
        b.w_i32(0);
    })
}

pub fn chunk_center(x: i32, z: i32) -> BytesMut {
    packet(C_SET_CHUNK_CACHE_CENTER, |b| {
        b.w_varint(x);
        b.w_varint(z);
    })
}

pub fn forget_chunk(x: i32, z: i32) -> BytesMut {
    packet(C_FORGET_LEVEL_CHUNK, |b| b.w_i64((x as u32 as i64) | ((z as u32 as i64) << 32)))
}

pub fn block_update(pos: BlockPos, state: u16) -> BytesMut {
    packet(C_BLOCK_UPDATE, |b| {
        b.w_pos(pos);
        b.w_varint(state as i32);
    })
}

pub fn section_pos(x: i32, y: i32, z: i32) -> i64 {
    ((x as i64 & 0x3FFFFF) << 42) | (y as i64 & 0xFFFFF) | ((z as i64 & 0x3FFFFF) << 20)
}

/// changes: (local index as (x<<8)|(z<<4)|y, state)
pub fn section_blocks(sx: i32, sy: i32, sz: i32, changes: &[(u16, u16)]) -> BytesMut {
    packet(C_SECTION_BLOCKS_UPDATE, |b| {
        b.w_i64(section_pos(sx, sy, sz));
        b.w_varint(changes.len() as i32);
        for &(rel, st) in changes {
            b.w_varlong(((st as i64) << 12) | rel as i64);
        }
    })
}

pub fn block_ack(seq: i32) -> BytesMut {
    packet(C_BLOCK_CHANGED_ACK, |b| b.w_varint(seq))
}

pub fn block_destruction(eid: i32, pos: BlockPos, progress: u8) -> BytesMut {
    packet(C_BLOCK_DESTRUCTION, |b| {
        b.w_varint(eid);
        b.w_pos(pos);
        b.w_u8(progress);
    })
}

pub fn level_event(ty: i32, pos: BlockPos, data: i32) -> BytesMut {
    packet(C_LEVEL_EVENT, |b| {
        b.w_i32(ty);
        b.w_pos(pos);
        b.w_i32(data);
        b.w_bool(false);
    })
}

pub fn level_event_global(ty: i32, pos: BlockPos, data: i32) -> BytesMut {
    packet(C_LEVEL_EVENT, |b| {
        b.w_i32(ty);
        b.w_pos(pos);
        b.w_i32(data);
        b.w_bool(true);
    })
}

/// `ClientboundOpenBookPacket`.
pub fn open_book(hand: i32) -> BytesMut {
    packet(C_OPEN_BOOK, |b| {
        b.w_varint(hand);
    })
}

#[allow(clippy::too_many_arguments)]
pub fn add_entity(eid: i32, uuid: Uuid, ty: u32, x: f64, y: f64, z: f64, vel: (f64, f64, f64), pitch: f32, yaw: f32, head: f32, data: i32) -> BytesMut {
    packet(C_ADD_ENTITY, |b| {
        b.w_varint(eid);
        b.w_uuid(uuid);
        b.w_varint(ty as i32);
        b.w_f64(x);
        b.w_f64(y);
        b.w_f64(z);
        write_lpvec3(b, vel.0, vel.1, vel.2);
        b.w_u8(angle(pitch));
        b.w_u8(angle(yaw));
        b.w_u8(angle(head));
        b.w_varint(data);
    })
}

pub fn remove_entities(ids: &[i32]) -> BytesMut {
    packet(C_REMOVE_ENTITIES, |b| {
        b.w_varint(ids.len() as i32);
        for &i in ids {
            b.w_varint(i);
        }
    })
}

/// Relative move; returns None if the delta does not fit in i16.
pub fn move_entity(eid: i32, old: (f64, f64, f64), new: (f64, f64, f64), rot: Option<(f32, f32)>, on_ground: bool) -> Option<BytesMut> {
    let enc = |v: f64| (v * 4096.0).round() as i64;
    let dx = enc(new.0) - enc(old.0);
    let dy = enc(new.1) - enc(old.1);
    let dz = enc(new.2) - enc(old.2);
    let fits = |d: i64| (i16::MIN as i64..=i16::MAX as i64).contains(&d);
    if !(fits(dx) && fits(dy) && fits(dz)) {
        return None;
    }
    let id = if rot.is_some() { C_MOVE_ENTITY_POS_ROT } else { C_MOVE_ENTITY_POS };
    Some(packet(id, |b| {
        b.w_varint(eid);
        b.w_varint(on_ground as i32);
        b.w_i16(dx as i16);
        b.w_i16(dy as i16);
        b.w_i16(dz as i16);
        if let Some((yaw, pitch)) = rot {
            b.w_u8(angle(yaw));
            b.w_u8(angle(pitch));
        }
    }))
}

pub fn rotate_entity(eid: i32, yaw: f32, pitch: f32, on_ground: bool) -> BytesMut {
    packet(C_MOVE_ENTITY_ROT, |b| {
        b.w_varint(eid);
        b.w_bool(on_ground);
        b.w_u8(angle(yaw));
        b.w_u8(angle(pitch));
    })
}

pub fn position_sync(eid: i32, x: f64, y: f64, z: f64, yaw: f32, pitch: f32, on_ground: bool) -> BytesMut {
    packet(C_ENTITY_POSITION_SYNC, |b| {
        b.w_varint(eid);
        b.w_varint(0); // PositionPath LINEAR
        b.w_f64(x);
        b.w_f64(y);
        b.w_f64(z);
        b.w_f32(yaw);
        b.w_f32(pitch);
        b.w_bool(on_ground);
    })
}

pub fn head_rot(eid: i32, yaw: f32) -> BytesMut {
    packet(C_ROTATE_HEAD, |b| {
        b.w_varint(eid);
        b.w_u8(angle(yaw));
    })
}

pub fn entity_motion(eid: i32, vx: f64, vy: f64, vz: f64) -> BytesMut {
    packet(C_SET_ENTITY_MOTION, |b| {
        b.w_varint(eid);
        write_lpvec3(b, vx, vy, vz);
    })
}

pub fn frame_swing(eid: i32, hand: i32) -> Bytes {
    frame_packet(C_SWING_ANIMATION, |b| {
        b.w_varint(eid);
        b.w_varint(hand);
        b.w_varint(1); // WHACK
        b.w_varint(6);
    })
}

/// Clientbound animate: 1 = critical hit, 2 = magic critical hit (`ClientboundAnimatePacket`).
pub fn animate(eid: i32, action: u8) -> BytesMut {
    packet(C_ANIMATE, |b| {
        b.w_varint(eid);
        b.w_u8(action);
    })
}

pub fn entity_event(eid: i32, ev: i8) -> BytesMut {
    packet(C_ENTITY_EVENT, |b| {
        b.w_i32(eid);
        b.w_i8(ev);
    })
}

/// Entity metadata builder.
pub struct Meta(BytesMut);
impl Meta {
    pub fn new(eid: i32) -> Self {
        let mut b = BytesMut::with_capacity(32);
        b.w_varint(C_SET_ENTITY_DATA);
        b.w_varint(eid);
        Meta(b)
    }
    pub fn byte(mut self, idx: u8, v: u8) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(0);
        self.0.w_u8(v);
        self
    }
    pub fn varint(mut self, idx: u8, v: i32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(1);
        self.0.w_varint(v);
        self
    }
    pub fn varlong(mut self, idx: u8, v: i64) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(2);
        self.0.w_varlong(v);
        self
    }
    /// Registry/enum VarInt serializer (e.g. `CAT_VARIANT=21`, `COW_VARIANT=23`,
    /// `WOLF_VARIANT=25`, `FROG_VARIANT=27`, `PIG_VARIANT=28`, `CHICKEN_VARIANT=30`, `ARMADILLO_STATE=36`).
    pub fn typed_varint(mut self, idx: u8, serializer: i32, v: i32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(serializer);
        self.0.w_varint(v);
        self
    }
    /// `VILLAGER_DATA` (serializer 18): three VarInts `(villager_type, profession, level)`.
    pub fn villager_data(mut self, idx: u8, vtype: i32, prof: i32, level: i32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(18);
        self.0.w_varint(vtype);
        self.0.w_varint(prof);
        self.0.w_varint(level);
        self
    }
    /// `OPTIONAL_LIVING_ENTITY_REFERENCE` (serializer 13): bool + UUID.
    pub fn optional_uuid(mut self, idx: u8, u: Option<uuid::Uuid>) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(13);
        match u {
            Some(id) => {
                self.0.w_bool(true);
                self.0.w_uuid(id);
            }
            None => self.0.w_bool(false),
        }
        self
    }
    pub fn float(mut self, idx: u8, v: f32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(3);
        self.0.w_f32(v);
        self
    }
    pub fn boolean(mut self, idx: u8, v: bool) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(8);
        self.0.w_bool(v);
        self
    }
    /// `ROTATIONS` (serializer 9): three `f32` Euler angles `(x, y, z)`.
    pub fn rotations(mut self, idx: u8, rot: [f32; 3]) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(9);
        self.0.w_f32(rot[0]);
        self.0.w_f32(rot[1]);
        self.0.w_f32(rot[2]);
        self
    }
    /// `OPTIONAL_COMPONENT` (serializer 6).
    pub fn opt_text(mut self, idx: u8, t: Option<&rine_protocol::text::Text>) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(6);
        self.0.w_bool(t.is_some());
        if let Some(t) = t {
            t.write_network_nbt(&mut self.0);
        }
        self
    }
    pub fn pose(mut self, idx: u8, v: i32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(20);
        self.0.w_varint(v);
        self
    }
    pub fn block_state(mut self, idx: u8, v: u16) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(14);
        self.0.w_varint(v as i32);
        self
    }
    pub fn item(mut self, idx: u8, stack: &Stack) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(7);
        write_stack(&mut self.0, stack);
        self
    }
    pub fn humanoid_arm(mut self, idx: u8, v: i32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(42);
        self.0.w_varint(v);
        self
    }
    /// `OPTIONAL_BLOCK_POS` (serializer 11): presence flag, then the packed position.
    pub fn optional_block_pos(mut self, idx: u8, v: Option<rine_protocol::BlockPos>) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(11);
        match v {
            Some(p) => {
                self.0.w_bool(true);
                self.0.w_pos(p);
            }
            None => self.0.w_bool(false),
        }
        self
    }
    /// `OPTIONAL_UNSIGNED_INT` (serializer 19): VarInt `0` for empty, `v + 1` for present.
    pub fn optional_uint(mut self, idx: u8, v: Option<i32>) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(19);
        self.0.w_varint(v.map_or(0, |x| x + 1));
        self
    }
    /// `PARTICLE` (serializer 16) with `ColorParticleOption` (`i32` ARGB).
    pub fn particle_color(mut self, idx: u8, particle_type_id: i32, argb: i32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(16);
        self.0.w_varint(particle_type_id);
        self.0.w_i32(argb);
        self
    }
    /// `PARTICLE` (serializer 16) with `PowerParticleOption` (`f32` power).
    pub fn particle_power(mut self, idx: u8, particle_type_id: i32, power: f32) -> Self {
        self.0.w_u8(idx);
        self.0.w_varint(16);
        self.0.w_varint(particle_type_id);
        self.0.w_f32(power);
        self
    }
    pub fn finish(mut self) -> BytesMut {
        self.0.w_u8(0xFF);
        self.0
    }
}

/// Registry id of `minecraft:damage` in `minecraft:data_component_type`.
pub fn damage_component_id() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| rine_data::get().registries.id("minecraft:data_component_type", "minecraft:damage").expect("minecraft:damage component"))
}

/// ItemStack (OPTIONAL_STREAM_CODEC). Count, item id, then full `DataComponentPatch`.
pub fn write_stack(b: &mut BytesMut, s: &Stack) {
    if s.is_empty() {
        b.w_varint(0);
        return;
    }
    b.w_varint(s.count);
    b.w_varint(s.item as i32);
    crate::components::write_patch(b, s.damage, s.patch.as_deref());
}

fn write_stack_with(b: &mut BytesMut, s: &Stack, damage_id: u32) {
    if s.is_empty() {
        b.w_varint(0);
        return;
    }
    if s.patch.is_none() {
        b.w_varint(s.count);
        b.w_varint(s.item as i32);
        if s.damage > 0 {
            b.w_varint(1);
            b.w_varint(0);
            b.w_varint(damage_id as i32);
            b.w_varint(s.damage as i32);
        } else {
            b.w_varint(0);
            b.w_varint(0);
        }
        return;
    }
    write_stack(b, s);
}

/// `ClientboundBlockEntityDataPacket`: position, block entity type id, NBT tag.
pub fn block_entity_data(pos: BlockPos, type_id: u32, tag: &Tag) -> BytesMut {
    packet(C_BLOCK_ENTITY_DATA, |b| {
        b.w_pos(pos);
        b.w_varint(type_id as i32);
        tag.write_network(b);
    })
}

pub fn set_health(health: f32, food: i32, sat: f32) -> BytesMut {
    packet(C_SET_HEALTH, |b| {
        b.w_f32(health);
        b.w_varint(food);
        b.w_f32(sat);
    })
}

pub fn set_time(game_time: i64, day_time: i64, clock_ids: &[u32], rate: f32) -> BytesMut {
    packet(C_SET_TIME, |b| {
        b.w_i64(game_time);
        b.w_varint(clock_ids.len() as i32);
        for &id in clock_ids {
            b.w_varint(id as i32);
            b.w_varlong(day_time);
            b.w_f32(0.0);
            b.w_f32(rate);
        }
    })
}

pub fn abilities(flags: u8, fly_speed: f32, walk_speed: f32) -> BytesMut {
    packet(C_PLAYER_ABILITIES, |b| {
        b.w_u8(flags);
        b.w_f32(fly_speed);
        b.w_f32(walk_speed);
    })
}

pub fn tab_list(header: &Text, footer: &Text) -> BytesMut {
    packet(C_TAB_LIST, |b| {
        write_text(b, header);
        write_text(b, footer);
    })
}

pub fn action_bar(t: &Text) -> BytesMut {
    packet(C_SET_ACTION_BAR_TEXT, |b| write_text(b, t))
}

/// `ClientboundCooldownPacket` (26.3): cooldown group identifier + duration in ticks.
pub fn cooldown(group: &str, ticks: i32) -> BytesMut {
    packet(C_COOLDOWN, |b| {
        b.w_str(group);
        b.w_varint(ticks);
    })
}

/// `ClientboundPlayerCombatKillPacket` (26.3): shows the death screen with message.
pub fn combat_kill(player_eid: i32, msg: &Text) -> BytesMut {
    packet(C_PLAYER_COMBAT_KILL, |b| {
        b.w_varint(player_eid);
        write_text(b, msg);
    })
}

/// `ClientboundCommandSuggestionsPacket` (26.3): server-side tab completions.
pub fn command_suggestions(id: i32, start: i32, length: i32, matches: &[String]) -> BytesMut {
    packet(C_COMMAND_SUGGESTIONS, |b| {
        b.w_varint(id);
        b.w_varint(start);
        b.w_varint(length);
        b.w_varint(matches.len() as i32);
        for m in matches {
            b.w_str(m);
            b.w_bool(false);
        }
    })
}

/// `ClientboundLevelParticlesPacket` (26.3) with `RandomizationType.DEFAULT`.
pub fn level_particles(type_id: u32, force: bool, pos: [f64; 3], delta: [f32; 3], speed: f32, count: i32) -> BytesMut {
    packet(C_LEVEL_PARTICLES, |b| {
        b.w_varint(type_id as i32);
        b.w_bool(force);
        b.w_bool(false);
        b.w_f64(pos[0]);
        b.w_f64(pos[1]);
        b.w_f64(pos[2]);
        b.w_f32(delta[0]);
        b.w_f32(delta[1]);
        b.w_f32(delta[2]);
        b.w_f32(speed);
        b.w_f32(speed);
        b.w_f32(speed);
        b.w_varint(count);
        b.w_varint(0);
    })
}

/// `ClientboundLevelParticlesPacket` with `BlockParticleOption` (`ParticleTypes.BLOCK`).
pub fn level_particles_block(type_id: u32, block_state: u16, force: bool, pos: [f64; 3], delta: [f32; 3], speed: f32, count: i32) -> BytesMut {
    packet(C_LEVEL_PARTICLES, |b| {
        b.w_varint(type_id as i32);
        b.w_varint(block_state as i32);
        b.w_bool(force);
        b.w_bool(false);
        b.w_f64(pos[0]);
        b.w_f64(pos[1]);
        b.w_f64(pos[2]);
        b.w_f32(delta[0]);
        b.w_f32(delta[1]);
        b.w_f32(delta[2]);
        b.w_f32(speed);
        b.w_f32(speed);
        b.w_f32(speed);
        b.w_varint(count);
        b.w_varint(0);
    })
}

/// `ClientboundLevelParticlesPacket` with `VibrationParticleOption` (`ParticleTypes.VIBRATION`).
pub fn level_particles_vibration(
    type_id: u32,
    block_source_type_id: u32,
    dest: BlockPos,
    arrival_in_ticks: i32,
    origin: [f64; 3],
) -> BytesMut {
    packet(C_LEVEL_PARTICLES, |b| {
        b.w_varint(type_id as i32);
        b.w_varint(block_source_type_id as i32);
        b.w_pos(dest);
        b.w_varint(arrival_in_ticks);
        b.w_bool(false);
        b.w_bool(false);
        b.w_f64(origin[0]);
        b.w_f64(origin[1]);
        b.w_f64(origin[2]);
        b.w_f32(0.0);
        b.w_f32(0.0);
        b.w_f32(0.0);
        b.w_f32(0.0);
        b.w_f32(0.0);
        b.w_f32(0.0);
        b.w_varint(1);
        b.w_varint(0);
    })
}

pub fn info_remove(uuids: &[Uuid]) -> BytesMut {
    packet(C_PLAYER_INFO_REMOVE, |b| {
        b.w_varint(uuids.len() as i32);
        for u in uuids {
            b.w_uuid(*u);
        }
    })
}

pub struct InfoEntry<'a> {
    pub uuid: Uuid,
    pub name: &'a str,
    pub props: &'a [(String, String, Option<String>)],
    pub gamemode: i32,
    pub ping: i32,
}

/// Optional `RemoteChatSession.Data` payload for `C_PLAYER_INFO_UPDATE` `INITIALIZE_CHAT` (bit `0x02`).
#[derive(Clone, Copy)]
pub struct InfoChatSession<'a> {
    pub session_id: Uuid,
    pub expires_at: i64,
    pub pub_key_der: &'a [u8],
    pub key_sig: &'a [u8],
}

fn write_chat_session_data(
    b: &mut BytesMut,
    session_id: Uuid,
    expires_at: i64,
    pub_key_der: &[u8],
    key_sig: &[u8],
) {
    b.w_uuid(session_id);
    b.w_i64(expires_at);
    b.w_varint(pub_key_der.len() as i32);
    b.w_slice(pub_key_der);
    b.w_varint(key_sig.len() as i32);
    b.w_slice(key_sig);
}

/// `C_PLAYER_INFO_UPDATE` action bit `0x02` (`INITIALIZE_CHAT`) for a single player.
pub fn info_initialize_chat(
    uuid: Uuid,
    session_id: Uuid,
    expires_at: i64,
    pub_key_der: &[u8],
    key_sig: &[u8],
) -> BytesMut {
    packet(C_PLAYER_INFO_UPDATE, |b| {
        b.w_u8(0b0000_0010);
        b.w_varint(1);
        b.w_uuid(uuid);
        b.w_bool(true);
        write_chat_session_data(b, session_id, expires_at, pub_key_der, key_sig);
    })
}

/// `C_PLAYER_INFO_UPDATE` action bit `0x02` (`INITIALIZE_CHAT`) clearing a player's chat session.
pub fn info_clear_chat(uuid: Uuid) -> BytesMut {
    packet(C_PLAYER_INFO_UPDATE, |b| {
        b.w_u8(0b0000_0010);
        b.w_varint(1);
        b.w_uuid(uuid);
        b.w_bool(false);
    })
}

/// ADD_PLAYER | INITIALIZE_CHAT | UPDATE_GAME_MODE | UPDATE_LISTED | UPDATE_LATENCY
pub fn info_add_with_chat(entries: &[(InfoEntry<'_>, Option<InfoChatSession<'_>>)]) -> BytesMut {
    packet(C_PLAYER_INFO_UPDATE, |b| {
        b.w_u8(0b0001_1111);
        b.w_varint(entries.len() as i32);
        for (e, chat) in entries {
            b.w_uuid(e.uuid);
            b.w_str(e.name);
            b.w_varint(e.props.len() as i32);
            for (n, v, s) in e.props {
                b.w_str(n);
                b.w_str(v);
                b.w_bool(s.is_some());
                if let Some(s) = s {
                    b.w_str(s);
                }
            }
            match chat {
                Some(c) => {
                    b.w_bool(true);
                    write_chat_session_data(b, c.session_id, c.expires_at, c.pub_key_der, c.key_sig);
                }
                None => b.w_bool(false),
            }
            b.w_varint(e.gamemode);
            b.w_bool(true);
            b.w_varint(e.ping);
        }
    })
}

/// ADD_PLAYER | UPDATE_GAME_MODE | UPDATE_LISTED | UPDATE_LATENCY
pub fn info_add(entries: &[InfoEntry]) -> BytesMut {
    packet(C_PLAYER_INFO_UPDATE, |b| {
        b.w_u8(0b0001_1101);
        b.w_varint(entries.len() as i32);
        for e in entries {
            b.w_uuid(e.uuid);
            b.w_str(e.name);
            b.w_varint(e.props.len() as i32);
            for (n, v, s) in e.props {
                b.w_str(n);
                b.w_str(v);
                b.w_bool(s.is_some());
                if let Some(s) = s {
                    b.w_str(s);
                }
            }
            b.w_varint(e.gamemode);
            b.w_bool(true);
            b.w_varint(e.ping);
        }
    })
}

pub fn info_gamemode(uuid: Uuid, gm: i32) -> BytesMut {
    packet(C_PLAYER_INFO_UPDATE, |b| {
        b.w_u8(0b0000_0100);
        b.w_varint(1);
        b.w_uuid(uuid);
        b.w_varint(gm);
    })
}

pub fn info_latency(list: &[(Uuid, i32)]) -> BytesMut {
    packet(C_PLAYER_INFO_UPDATE, |b| {
        b.w_u8(0b0001_0000);
        b.w_varint(list.len() as i32);
        for (u, p) in list {
            b.w_uuid(*u);
            b.w_varint(*p);
        }
    })
}

pub fn set_held_slot(slot: i32) -> BytesMut {
    packet(C_SET_HELD_SLOT, |b| b.w_varint(slot))
}

/// Splits `C_CONTAINER_SET_CONTENT` into content + per-slot packets when the total
/// estimated wire size exceeds 4 MiB so containers holding many large nested items
/// never hit Minecraft's 8 MiB `CompressionDecoder.MAXIMUM_UNCOMPRESSED_LENGTH`.
const CONTENT_SPLIT_THRESHOLD: u64 = 4 * 1024 * 1024;
const SLOT_SPLIT_THRESHOLD: u32 = 32 * 1024;

pub fn container_content_packets(window: i32, state_id: i32, items: &[Stack], cursor: &Stack) -> Vec<BytesMut> {
    let total: u64 = items
        .iter()
        .map(|s| u64::from(s.estimated_wire_size()))
        .sum::<u64>()
        .saturating_add(u64::from(cursor.estimated_wire_size()));
    if total <= CONTENT_SPLIT_THRESHOLD {
        return vec![container_content(window, state_id, items, cursor)];
    }
    let dmg = damage_component_id();
    let mut split_slots: Vec<usize> = Vec::new();
    let split_cursor = cursor.estimated_wire_size() > SLOT_SPLIT_THRESHOLD;
    let base = packet(C_CONTAINER_SET_CONTENT, |b| {
        b.w_varint(window);
        b.w_varint(state_id);
        b.w_varint(items.len() as i32);
        for (i, s) in items.iter().enumerate() {
            if s.estimated_wire_size() > SLOT_SPLIT_THRESHOLD {
                split_slots.push(i);
                b.w_varint(0);
            } else {
                write_stack_with(b, s, dmg);
            }
        }
        if split_cursor {
            b.w_varint(0);
        } else {
            write_stack_with(b, cursor, dmg);
        }
    });
    let mut pkts = Vec::with_capacity(1 + split_slots.len() + usize::from(split_cursor));
    pkts.push(base);
    for i in split_slots {
        pkts.push(container_slot(window, state_id, i as i16, &items[i]));
    }
    if split_cursor {
        pkts.push(set_cursor_item(cursor));
    }
    pkts
}

pub fn set_cursor_item(item: &Stack) -> BytesMut {
    packet(C_SET_CURSOR_ITEM, |b| write_stack(b, item))
}

pub fn container_content(window: i32, state_id: i32, items: &[Stack], cursor: &Stack) -> BytesMut {
    let dmg = damage_component_id();
    packet(C_CONTAINER_SET_CONTENT, |b| {
        b.w_varint(window);
        b.w_varint(state_id);
        b.w_varint(items.len() as i32);
        for s in items {
            write_stack_with(b, s, dmg);
        }
        write_stack_with(b, cursor, dmg);
    })
}

pub fn container_slot(window: i32, state_id: i32, slot: i16, item: &Stack) -> BytesMut {
    packet(C_CONTAINER_SET_SLOT, |b| {
        b.w_varint(window);
        b.w_varint(state_id);
        b.w_i16(slot);
        write_stack(b, item);
    })
}

pub fn take_item(item_eid: i32, collector: i32, amount: i32) -> BytesMut {
    packet(C_TAKE_ITEM_ENTITY, |b| {
        b.w_varint(item_eid);
        b.w_varint(collector);
        b.w_varint(amount);
    })
}

/// Sound by registry id (holder reference => id + 1).
pub fn sound(sound_id: u32, category: i32, x: f64, y: f64, z: f64, vol: f32, pitch: f32, seed: i64) -> BytesMut {
    packet(C_SOUND, |b| {
        b.w_varint(sound_id as i32 + 1);
        b.w_varint(category);
        b.w_i32((x * 8.0) as i32);
        b.w_i32((y * 8.0) as i32);
        b.w_i32((z * 8.0) as i32);
        b.w_f32(vol);
        b.w_f32(pitch);
        b.w_i64(seed);
    })
}

/// Explosion visual: center, radius, block count, optional knockback,
/// large particle, sound, no extra block particles.
pub fn explode(x: f64, y: f64, z: f64, radius: f32, blocks: i32, knock: Option<(f64, f64, f64)>, particle_id: u32, sound_id: u32) -> BytesMut {
    packet(C_EXPLODE, |b| {
        b.w_f64(x);
        b.w_f64(y);
        b.w_f64(z);
        b.w_f32(radius);
        b.w_i32(blocks);
        b.w_bool(knock.is_some());
        if let Some((kx, ky, kz)) = knock {
            b.w_f64(kx);
            b.w_f64(ky);
            b.w_f64(kz);
        }
        b.w_varint(particle_id as i32);
        b.w_varint(sound_id as i32 + 1);
        b.w_varint(0);
        b.w_bool(true);
    })
}

/// Encodes `ClientboundMapItemDataPacket` (vanilla 26.3).
pub fn map_item_data(
    map_id: i32,
    scale: u8,
    locked: bool,
    decorations: Option<&[(u32, i8, i8, i8, Option<Text>)]>,
    patch: Option<(u8, u8, u8, u8, &[u8])>,
) -> BytesMut {
    packet(C_MAP_ITEM_DATA, |b| {
        b.w_varint(map_id);
        b.w_u8(scale);
        b.w_bool(locked);
        b.w_bool(decorations.is_some());
        if let Some(decos) = decorations {
            b.w_varint(decos.len() as i32);
            for (ty, x, y, rot, name) in decos {
                b.w_varint(*ty as i32);
                b.w_i8(*x);
                b.w_i8(*y);
                b.w_i8(*rot & 15);
                b.w_bool(name.is_some());
                if let Some(t) = name {
                    write_text(b, t);
                }
            }
        }
        if let Some((start_x, start_y, width, height, colors)) = patch.filter(|p| p.2 > 0) {
            b.w_u8(width);
            b.w_u8(height);
            b.w_u8(start_x);
            b.w_u8(start_y);
            b.w_varint(colors.len() as i32);
            b.w_slice(colors);
        } else {
            b.w_u8(0);
        }
    })
}

pub fn nbt_text(s: &str) -> Tag {
    Tag::String(s.to_string())
}

// ---------------------------------------------------------------------------
// Vanilla 26.3 common / play / configuration wire encoders (protocol 777)
// ---------------------------------------------------------------------------

/// Vanilla `ServerLinks.KnownLinkType` ordinals (`net.minecraft.server.ServerLinks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum KnownLinkType {
    BugReport = 0,
    CommunityGuidelines = 1,
    Support = 2,
    Status = 3,
    Feedback = 4,
    Community = 5,
    Website = 6,
    Forums = 7,
    News = 8,
    Announcements = 9,
}

impl KnownLinkType {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "report_bug" | "bug_report" => Some(Self::BugReport),
            "community_guidelines" => Some(Self::CommunityGuidelines),
            "support" => Some(Self::Support),
            "status" => Some(Self::Status),
            "feedback" => Some(Self::Feedback),
            "community" => Some(Self::Community),
            "website" => Some(Self::Website),
            "forums" => Some(Self::Forums),
            "news" => Some(Self::News),
            "announcements" => Some(Self::Announcements),
            _ => None,
        }
    }
}

/// A single entry in `ClientboundServerLinksPacket` (`ServerLinks.UntrustedEntry`).
#[derive(Debug, Clone, PartialEq)]
pub enum ServerLinkKind {
    Known(KnownLinkType),
    Custom(Text),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServerLink {
    pub kind: ServerLinkKind,
    pub url: String,
}

impl ServerLink {
    pub fn known(ty: KnownLinkType, url: impl Into<String>) -> Self {
        Self { kind: ServerLinkKind::Known(ty), url: url.into() }
    }

    pub fn custom(label: Text, url: impl Into<String>) -> Self {
        Self { kind: ServerLinkKind::Custom(label), url: url.into() }
    }
}

/// Writes `ServerLinks.UNTRUSTED_LINKS_STREAM_CODEC` body (shared by config & play).
pub fn write_server_links_body(b: &mut BytesMut, links: &[ServerLink]) {
    b.w_varint(links.len() as i32);
    for link in links {
        match &link.kind {
            ServerLinkKind::Known(ty) => {
                b.w_bool(true); // Either::Left(KnownLinkType)
                b.w_varint(*ty as i32);
            }
            ServerLinkKind::Custom(text) => {
                b.w_bool(false); // Either::Right(Component)
                write_text(b, text);
            }
        }
        b.w_str(&link.url);
    }
}

/// Maximum cookie payload size (`ClientboundStoreCookiePacket.MAX_PAYLOAD_SIZE`).
pub const MAX_COOKIE_PAYLOAD: usize = 5120;

/// `ClientboundCookieRequestPacket` (`login::C_COOKIE_REQUEST`, id 5).
pub fn login_cookie_request(key: &str) -> BytesMut {
    packet(rine_protocol::ids::login::C_COOKIE_REQUEST, |b| b.w_str(key))
}

/// `ClientboundCookieRequestPacket` (`config::C_COOKIE_REQUEST`, id 0).
pub fn config_cookie_request(key: &str) -> BytesMut {
    packet(rine_protocol::ids::config::C_COOKIE_REQUEST, |b| b.w_str(key))
}

/// `ClientboundCookieRequestPacket` (`play::C_COOKIE_REQUEST`, id 21).
pub fn cookie_request(key: &str) -> BytesMut {
    packet(C_COOKIE_REQUEST, |b| b.w_str(key))
}

/// `ClientboundStoreCookiePacket` (`config::C_STORE_COOKIE`, id 11).
pub fn config_store_cookie(key: &str, payload: &[u8]) -> BytesMut {
    let slice = &payload[..payload.len().min(MAX_COOKIE_PAYLOAD)];
    packet(rine_protocol::ids::config::C_STORE_COOKIE, |b| {
        b.w_str(key);
        b.w_varint(slice.len() as i32);
        b.w_slice(slice);
    })
}

/// `ClientboundStoreCookiePacket` (`play::C_STORE_COOKIE`, id 122).
pub fn store_cookie(key: &str, payload: &[u8]) -> BytesMut {
    let slice = &payload[..payload.len().min(MAX_COOKIE_PAYLOAD)];
    packet(C_STORE_COOKIE, |b| {
        b.w_str(key);
        b.w_varint(slice.len() as i32);
        b.w_slice(slice);
    })
}

/// `ClientboundPingPacket` (`config::C_PING`, id 5).
pub fn config_ping(id: i32) -> BytesMut {
    packet(rine_protocol::ids::config::C_PING, |b| b.w_i32(id))
}

/// `ClientboundPingPacket` (`play::C_PING`, id 62).
pub fn ping(id: i32) -> BytesMut {
    packet(C_PING, |b| b.w_i32(id))
}

/// `ClientboundCustomReportDetailsPacket` (`config::C_CUSTOM_REPORT_DETAILS`, id 16).
pub fn config_custom_report_details(details: &[(&str, &str)]) -> BytesMut {
    let n = details.len().min(32);
    packet(rine_protocol::ids::config::C_CUSTOM_REPORT_DETAILS, |b| {
        b.w_varint(n as i32);
        for &(k, v) in &details[..n] {
            b.w_str(k);
            b.w_str(v);
        }
    })
}

/// `ClientboundCustomReportDetailsPacket` (`play::C_CUSTOM_REPORT_DETAILS`, id 139).
pub fn custom_report_details(details: &[(&str, &str)]) -> BytesMut {
    let n = details.len().min(32);
    packet(C_CUSTOM_REPORT_DETAILS, |b| {
        b.w_varint(n as i32);
        for &(k, v) in &details[..n] {
            b.w_str(k);
            b.w_str(v);
        }
    })
}

/// `ClientboundServerLinksPacket` (`config::C_SERVER_LINKS`, id 17).
pub fn config_server_links(links: &[ServerLink]) -> BytesMut {
    packet(rine_protocol::ids::config::C_SERVER_LINKS, |b| write_server_links_body(b, links))
}

/// `ClientboundServerLinksPacket` (`play::C_SERVER_LINKS`, id 140).
pub fn server_links(links: &[ServerLink]) -> BytesMut {
    packet(C_SERVER_LINKS, |b| write_server_links_body(b, links))
}

/// `ClientboundTransferPacket` (`config::C_TRANSFER`, id 12).
pub fn config_transfer(host: &str, port: i32) -> BytesMut {
    packet(rine_protocol::ids::config::C_TRANSFER, |b| {
        b.w_str(host);
        b.w_varint(port);
    })
}

/// `ClientboundTransferPacket` (`play::C_TRANSFER`, id 132).
pub fn transfer(host: &str, port: i32) -> BytesMut {
    packet(C_TRANSFER, |b| {
        b.w_str(host);
        b.w_varint(port);
    })
}

/// `ClientboundStartConfigurationPacket` (`play::C_START_CONFIGURATION`, id 120).
pub fn start_configuration() -> BytesMut {
    packet(C_START_CONFIGURATION, |_| {})
}

/// `ClientboundResetChatPacket` (`config::C_RESET_CHAT`, id 6).
pub fn reset_chat() -> BytesMut {
    packet(rine_protocol::ids::config::C_RESET_CHAT, |_| {})
}

/// `ClientboundCustomPayloadPacket` (`config::C_CUSTOM_PAYLOAD`, id 1).
pub fn config_custom_payload(channel: &str, data: &[u8]) -> BytesMut {
    packet(rine_protocol::ids::config::C_CUSTOM_PAYLOAD, |b| {
        b.w_str(channel);
        b.w_slice(data);
    })
}

/// `ClientboundCustomPayloadPacket` (`play::C_CUSTOM_PAYLOAD`, id 24).
pub fn custom_payload(channel: &str, data: &[u8]) -> BytesMut {
    packet(C_CUSTOM_PAYLOAD, |b| {
        b.w_str(channel);
        b.w_slice(data);
    })
}

/// `ClientboundResourcePackPopPacket` (`config::C_RESOURCE_PACK_POP`, id 8).
pub fn config_resource_pack_pop(id: Option<Uuid>) -> BytesMut {
    packet(rine_protocol::ids::config::C_RESOURCE_PACK_POP, |b| {
        b.w_bool(id.is_some());
        if let Some(u) = id {
            b.w_uuid(u);
        }
    })
}

/// `ClientboundResourcePackPopPacket` (`play::C_RESOURCE_PACK_POP`, id 81).
pub fn resource_pack_pop(id: Option<Uuid>) -> BytesMut {
    packet(C_RESOURCE_PACK_POP, |b| {
        b.w_bool(id.is_some());
        if let Some(u) = id {
            b.w_uuid(u);
        }
    })
}

/// `ClientboundResourcePackPushPacket` (`config::C_RESOURCE_PACK_PUSH`, id 9).
pub fn config_resource_pack_push(
    id: Uuid,
    url: &str,
    hash: &str,
    required: bool,
    prompt: Option<&Text>,
) -> BytesMut {
    packet(rine_protocol::ids::config::C_RESOURCE_PACK_PUSH, |b| {
        b.w_uuid(id);
        b.w_str(url);
        b.w_str(hash);
        b.w_bool(required);
        b.w_bool(prompt.is_some());
        if let Some(p) = prompt {
            write_text(b, p);
        }
    })
}

/// `ClientboundResourcePackPushPacket` (`play::C_RESOURCE_PACK_PUSH`, id 82).
pub fn resource_pack_push(
    id: Uuid,
    url: &str,
    hash: &str,
    required: bool,
    prompt: Option<&Text>,
) -> BytesMut {
    packet(C_RESOURCE_PACK_PUSH, |b| {
        b.w_uuid(id);
        b.w_str(url);
        b.w_str(hash);
        b.w_bool(required);
        b.w_bool(prompt.is_some());
        if let Some(p) = prompt {
            write_text(b, p);
        }
    })
}

/// `ClientboundUpdateTagsPacket` (`play::C_UPDATE_TAGS`, id 137).
pub fn update_tags(tags_payload: &[u8]) -> BytesMut {
    packet(C_UPDATE_TAGS, |b| b.w_slice(tags_payload))
}

/// `ClientboundGameRuleValuesPacket` (`play::C_GAME_RULE_VALUES`, id 40).
pub fn game_rule_values(values: &[(&str, &str)]) -> BytesMut {
    packet(C_GAME_RULE_VALUES, |b| {
        b.w_varint(values.len() as i32);
        for &(rule_key, value) in values {
            b.w_str(rule_key);
            b.w_str(value);
        }
    })
}

/// `ClientboundTagQueryPacket` (`play::C_TAG_QUERY`, id 126).
pub fn tag_query(transaction_id: i32, tag: Option<&Tag>) -> BytesMut {
    packet(C_TAG_QUERY, |b| {
        b.w_varint(transaction_id);
        match tag {
            Some(t) => t.write_network(b),
            None => b.w_u8(rine_protocol::nbt::END),
        }
    })
}

/// `ClientboundPlayerCombatEnterPacket` (`play::C_PLAYER_COMBAT_ENTER`, id 68).
pub fn player_combat_enter() -> BytesMut {
    packet(C_PLAYER_COMBAT_ENTER, |_| {})
}

/// `ClientboundPlayerCombatEndPacket` (`play::C_PLAYER_COMBAT_END`, id 67).
pub fn player_combat_end(duration_ticks: i32) -> BytesMut {
    packet(C_PLAYER_COMBAT_END, |b| b.w_varint(duration_ticks))
}

/// `ClientboundRecipeBookAddPacket` (`play::C_RECIPE_BOOK_ADD`, id 75).
/// Each entry tuple is `(encoded_recipe_display_entry_bytes, flags)` where
/// `flags` uses bit 0 = notification, bit 1 = highlight.
pub fn recipe_book_add(entries: &[(&[u8], u8)], replace: bool) -> BytesMut {
    packet(C_RECIPE_BOOK_ADD, |b| {
        b.w_varint(entries.len() as i32);
        for &(display_entry, flags) in entries {
            b.w_slice(display_entry);
            b.w_u8(flags);
        }
        b.w_bool(replace);
    })
}

/// `ClientboundRecipeBookRemovePacket` (`play::C_RECIPE_BOOK_REMOVE`, id 76).
pub fn recipe_book_remove(display_ids: &[i32]) -> BytesMut {
    packet(C_RECIPE_BOOK_REMOVE, |b| {
        b.w_varint(display_ids.len() as i32);
        for &id in display_ids {
            b.w_varint(id);
        }
    })
}

/// `ClientboundRecipeBookSettingsPacket` (`play::C_RECIPE_BOOK_SETTINGS`, id 77).
/// Each tuple is `(open, filtering)` for `(crafting, furnace, blast_furnace, smoker)`.
pub fn recipe_book_settings(
    crafting: (bool, bool),
    furnace: (bool, bool),
    blast_furnace: (bool, bool),
    smoker: (bool, bool),
) -> BytesMut {
    packet(C_RECIPE_BOOK_SETTINGS, |b| {
        b.w_bool(crafting.0);
        b.w_bool(crafting.1);
        b.w_bool(furnace.0);
        b.w_bool(furnace.1);
        b.w_bool(blast_furnace.0);
        b.w_bool(blast_furnace.1);
        b.w_bool(smoker.0);
        b.w_bool(smoker.1);
    })
}

/// `ClientboundSetEntityLinkPacket` (`play::C_SET_ENTITY_LINK`, id 102).
/// `dest_id = 0` detaches the leash.
pub fn set_entity_link(source_id: i32, dest_id: i32) -> BytesMut {
    packet(C_SET_ENTITY_LINK, |b| {
        b.w_i32(source_id);
        b.w_i32(dest_id);
    })
}

/// `ClientboundMountScreenOpenPacket` (`play::C_MOUNT_SCREEN_OPEN`, id 42).
pub fn mount_screen_open(container_id: i32, inventory_columns: i32, entity_id: i32) -> BytesMut {
    packet(C_MOUNT_SCREEN_OPEN, |b| {
        b.w_varint(container_id);
        b.w_varint(inventory_columns);
        b.w_i32(entity_id);
    })
}

/// `ClientboundHurtAnimationPacket` (`play::C_HURT_ANIMATION`, id 43).
pub fn hurt_animation(entity_id: i32, yaw: f32) -> BytesMut {
    packet(C_HURT_ANIMATION, |b| {
        b.w_varint(entity_id);
        b.w_f32(yaw);
    })
}

/// `ClientboundChunksBiomesPacket` (`play::C_CHUNKS_BIOMES`, id 13).
/// Each item is `(chunk_x, chunk_z, serialized_biome_sections)`.
pub fn chunks_biomes(chunks: &[(i32, i32, &[u8])]) -> BytesMut {
    packet(C_CHUNKS_BIOMES, |b| {
        b.w_varint(chunks.len() as i32);
        for &(cx, cz, biome_buf) in chunks {
            b.w_i64((cx as u32 as i64) | ((cz as u32 as i64) << 32));
            b.w_varint(biome_buf.len() as i32);
            b.w_slice(biome_buf);
        }
    })
}

/// `ClientboundProjectilePowerPacket` (`play::C_PROJECTILE_POWER`, id 138).
pub fn projectile_power(entity_id: i32, acceleration_power: f64) -> BytesMut {
    packet(C_PROJECTILE_POWER, |b| {
        b.w_varint(entity_id);
        b.w_f64(acceleration_power);
    })
}

/// `ClientboundTickingStepPacket` (`play::C_TICKING_STEP`, id 131).
pub fn ticking_step(steps: i32) -> BytesMut {
    packet(C_TICKING_STEP, |b| b.w_varint(steps))
}

/// Maximum payload size for login custom query / answer (`ClientboundCustomQueryPacket.MAX_PAYLOAD_SIZE`).
pub const MAX_CUSTOM_QUERY_PAYLOAD: usize = 1_048_576;

/// `ClientboundCustomQueryPacket` (`login::C_CUSTOM_QUERY`, id 4).
pub fn login_custom_query(transaction_id: i32, channel: &str, data: &[u8]) -> BytesMut {
    let slice = &data[..data.len().min(MAX_CUSTOM_QUERY_PAYLOAD)];
    packet(rine_protocol::ids::login::C_CUSTOM_QUERY, |b| {
        b.w_varint(transaction_id);
        b.w_str(channel);
        b.w_slice(slice);
    })
}

/// `ClientboundPostEffectsPacket` (`config::C_POST_EFFECTS`, id 10).
pub fn config_post_effects(effects: &[&str]) -> BytesMut {
    packet(rine_protocol::ids::config::C_POST_EFFECTS, |b| {
        b.w_varint(effects.len() as i32);
        for &e in effects {
            b.w_str(e);
        }
    })
}

/// `ClientboundPostEffectsPacket` (`play::C_POST_EFFECTS`, id 83).
pub fn post_effects(effects: &[&str]) -> BytesMut {
    packet(C_POST_EFFECTS, |b| {
        b.w_varint(effects.len() as i32);
        for &e in effects {
            b.w_str(e);
        }
    })
}

/// `ClientboundUpdateEnabledFeaturesPacket` (`config::C_UPDATE_ENABLED_FEATURES`, id 13).
pub fn config_update_enabled_features(features: &[String]) -> BytesMut {
    packet(rine_protocol::ids::config::C_UPDATE_ENABLED_FEATURES, |b| {
        b.w_varint(features.len() as i32);
        for f in features {
            b.w_str(f);
        }
    })
}

/// `ClientboundClearDialogPacket` (`config::C_CLEAR_DIALOG`, id 18).
pub fn config_clear_dialog() -> BytesMut {
    packet(rine_protocol::ids::config::C_CLEAR_DIALOG, |_| {})
}

/// `ClientboundClearDialogPacket` (`play::C_CLEAR_DIALOG`, id 142).
pub fn clear_dialog() -> BytesMut {
    packet(C_CLEAR_DIALOG, |_| {})
}

/// `ClientboundShowDialogPacket` in configuration (`config::C_SHOW_DIALOG`, id 19).
/// Uses `Dialog.CONTEXT_FREE_STREAM_CODEC`: direct network NBT tag without holder prefix.
pub fn config_show_dialog(dialog: &Tag) -> BytesMut {
    packet(rine_protocol::ids::config::C_SHOW_DIALOG, |b| dialog.write_network(b))
}

/// `ClientboundShowDialogPacket` in play (`play::C_SHOW_DIALOG`, id 143) with an inline `Dialog`.
pub fn show_dialog_inline(dialog: &Tag) -> BytesMut {
    packet(C_SHOW_DIALOG, |b| {
        b.w_varint(0);
        dialog.write_network(b);
    })
}

/// `ClientboundShowDialogPacket` in play (`play::C_SHOW_DIALOG`, id 143) referencing a synced registry entry.
pub fn show_dialog_ref(registry_id: u32) -> BytesMut {
    packet(C_SHOW_DIALOG, |b| b.w_varint(registry_id as i32 + 1))
}

/// Decodes `ServerboundCustomClickActionPacket` (shared by configuration & play).
/// Wire format: `Identifier` + `lengthPrefixed(65536)` containing `optionalTagCodec(NbtAccounter(32768, 16))`.
pub fn read_custom_click_action(r: &mut Reader) -> Result<(String, Option<Tag>), ProtoError> {
    let id = r.string(32767)?.to_string();
    let payload_bytes = r.byte_array(65_536)?;
    let mut sub = Reader::new(payload_bytes);
    let mut acc = rine_protocol::nbt::Accounter::with_limits(32_768, 16);
    let tag = rine_protocol::nbt::read::read_network_with(&mut sub, &mut acc)?;
    Ok((id, tag))
}

#[allow(unused_imports)]
pub use crate::net::packets::{
    add_transient_block, block_event, bundle_delimiter, bundle_frames, custom_chat_completions,
    debug_sample, delete_chat_full, delete_chat_packed, game_test_highlight_pos,
    low_disk_space_warning, move_minecart_along_track, move_vehicle, player_chat, set_camera,
    set_player_inventory, sound_entity, teleport_entity, test_instance_block_status,
    ChatCompletionAction, FilterMask, MinecartStep, PackedSignature,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_encoding_matches_item_stack_patch_layout() {
        let mut b = BytesMut::new();
        write_stack_with(&mut b, &Stack::damaged(7, 1, 5), 3);
        assert_eq!(&b[..], &[1, 7, 1, 0, 3, 5]);

        let mut b = BytesMut::new();
        write_stack_with(&mut b, &Stack::new(7, 3), 3);
        assert_eq!(&b[..], &[3, 7, 0, 0]);

        let mut b = BytesMut::new();
        write_stack_with(&mut b, &Stack::EMPTY, 3);
        assert_eq!(&b[..], &[0]);
    }

    #[test]
    fn damage_component_is_registry_entry_three() {
        rine_data::init();
        assert_eq!(damage_component_id(), 3);
    }

    #[test]
    fn new_26_3_wire_encoders_match_vanilla_codecs() {
        // cookie_request + store_cookie
        let req = cookie_request("minecraft:session");
        let mut r = Reader::new(&req);
        assert_eq!(r.varint().unwrap(), C_COOKIE_REQUEST);
        assert_eq!(r.string(32767).unwrap(), "minecraft:session");

        let st = store_cookie("rinesrv:token", b"abc");
        let mut r = Reader::new(&st);
        assert_eq!(r.varint().unwrap(), C_STORE_COOKIE);
        assert_eq!(r.string(32767).unwrap(), "rinesrv:token");
        assert_eq!(r.byte_array(5120).unwrap(), b"abc");

        // ping (i32)
        let pg = ping(0x01020304);
        let mut r = Reader::new(&pg);
        assert_eq!(r.varint().unwrap(), C_PING);
        assert_eq!(r.i32().unwrap(), 0x01020304);

        // server_links (Known + Custom)
        let links = [
            ServerLink::known(KnownLinkType::Support, "https://example.com/support"),
            ServerLink::custom(Text::plain("Wiki").color("gold"), "https://example.com/wiki"),
        ];
        let sl = server_links(&links);
        let mut r = Reader::new(&sl);
        assert_eq!(r.varint().unwrap(), C_SERVER_LINKS);
        assert_eq!(r.varint().unwrap(), 2);
        assert!(r.bool().unwrap());
        assert_eq!(r.varint().unwrap(), KnownLinkType::Support as i32);
        assert_eq!(r.string(32767).unwrap(), "https://example.com/support");
        assert!(!r.bool().unwrap());
        let _label_tag = rine_protocol::nbt::read::read_network(&mut r).unwrap().expect("custom link label");
        assert_eq!(r.string(32767).unwrap(), "https://example.com/wiki");

        // game_rule_values + tag_query + ticking_step
        let gr = game_rule_values(&[("minecraft:do_daylight_cycle", "false")]);
        let mut r = Reader::new(&gr);
        assert_eq!(r.varint().unwrap(), C_GAME_RULE_VALUES);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.string(32767).unwrap(), "minecraft:do_daylight_cycle");
        assert_eq!(r.string(32767).unwrap(), "false");

        let tq = tag_query(7, None);
        let mut r = Reader::new(&tq);
        assert_eq!(r.varint().unwrap(), C_TAG_QUERY);
        assert_eq!(r.varint().unwrap(), 7);
        assert_eq!(r.u8().unwrap(), 0);

        let ts = ticking_step(15);
        let mut r = Reader::new(&ts);
        assert_eq!(r.varint().unwrap(), C_TICKING_STEP);
        assert_eq!(r.varint().unwrap(), 15);

        // combat enter/end, entity_link, mount_screen_open, hurt_animation, projectile_power, chunks_biomes
        assert_eq!(Reader::new(&player_combat_enter()).varint().unwrap(), C_PLAYER_COMBAT_ENTER);
        let ce = player_combat_end(42);
        let mut r = Reader::new(&ce);
        assert_eq!(r.varint().unwrap(), C_PLAYER_COMBAT_END);
        assert_eq!(r.varint().unwrap(), 42);

        let el = set_entity_link(10, 20);
        let mut r = Reader::new(&el);
        assert_eq!(r.varint().unwrap(), C_SET_ENTITY_LINK);
        assert_eq!(r.i32().unwrap(), 10);
        assert_eq!(r.i32().unwrap(), 20);

        let ms = mount_screen_open(3, 5, 99);
        let mut r = Reader::new(&ms);
        assert_eq!(r.varint().unwrap(), C_MOUNT_SCREEN_OPEN);
        assert_eq!(r.varint().unwrap(), 3);
        assert_eq!(r.varint().unwrap(), 5);
        assert_eq!(r.i32().unwrap(), 99);

        let ha = hurt_animation(12, 90.0);
        let mut r = Reader::new(&ha);
        assert_eq!(r.varint().unwrap(), C_HURT_ANIMATION);
        assert_eq!(r.varint().unwrap(), 12);
        assert_eq!(r.f32().unwrap(), 90.0);

        let pp = projectile_power(55, 0.1);
        let mut r = Reader::new(&pp);
        assert_eq!(r.varint().unwrap(), C_PROJECTILE_POWER);
        assert_eq!(r.varint().unwrap(), 55);
        assert_eq!(r.f64().unwrap(), 0.1);

        let cb = chunks_biomes(&[(-1, 2, &[1, 2, 3])]);
        let mut r = Reader::new(&cb);
        assert_eq!(r.varint().unwrap(), C_CHUNKS_BIOMES);
        assert_eq!(r.varint().unwrap(), 1);
        let packed = r.i64().unwrap();
        assert_eq!(packed as i32, -1);
        assert_eq!((packed >> 32) as i32, 2);
        assert_eq!(r.byte_array(1024).unwrap(), &[1, 2, 3]);

        // recipe_book_settings (8 bools) + recipe_book_remove
        let rbs = recipe_book_settings((true, false), (false, true), (true, true), (false, false));
        let mut r = Reader::new(&rbs);
        assert_eq!(r.varint().unwrap(), C_RECIPE_BOOK_SETTINGS);
        assert_eq!(
            [
                r.bool().unwrap(),
                r.bool().unwrap(),
                r.bool().unwrap(),
                r.bool().unwrap(),
                r.bool().unwrap(),
                r.bool().unwrap(),
                r.bool().unwrap(),
                r.bool().unwrap(),
            ],
            [true, false, false, true, true, true, false, false]
        );
    }

    #[test]
    fn info_initialize_chat_and_info_add_with_chat_match_vanilla_wire_format() {
        let player_id = Uuid::new_v4();
        let sess_id = Uuid::new_v4();
        let expires = 1_800_000_000_000i64;
        let pub_der = [0x30u8, 0x82, 0x01, 0x22];
        let sig = [0xABu8; 8];

        let pkt = info_initialize_chat(player_id, sess_id, expires, &pub_der, &sig);
        let mut r = Reader::new(&pkt);
        assert_eq!(r.varint().unwrap(), C_PLAYER_INFO_UPDATE);
        assert_eq!(r.u8().unwrap(), 0x02);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.uuid().unwrap(), player_id);
        assert!(r.bool().unwrap());
        assert_eq!(r.uuid().unwrap(), sess_id);
        assert_eq!(r.i64().unwrap(), expires);
        assert_eq!(r.byte_array(512).unwrap(), &pub_der);
        assert_eq!(r.byte_array(4096).unwrap(), &sig);
        assert_eq!(r.remaining(), 0);

        let entry = InfoEntry { uuid: player_id, name: "Alex", props: &[], gamemode: 0, ping: 15 };
        let chat = InfoChatSession { session_id: sess_id, expires_at: expires, pub_key_der: &pub_der, key_sig: &sig };
        let add_pkt = info_add_with_chat(&[(entry, Some(chat))]);
        let mut r = Reader::new(&add_pkt);
        assert_eq!(r.varint().unwrap(), C_PLAYER_INFO_UPDATE);
        assert_eq!(r.u8().unwrap(), 0b0001_1111);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.uuid().unwrap(), player_id);
        assert_eq!(r.string(16).unwrap(), "Alex");
        assert_eq!(r.varint().unwrap(), 0); // props
        assert!(r.bool().unwrap()); // has chat session
        assert_eq!(r.uuid().unwrap(), sess_id);
        assert_eq!(r.i64().unwrap(), expires);
        assert_eq!(r.byte_array(512).unwrap(), &pub_der);
        assert_eq!(r.byte_array(4096).unwrap(), &sig);
        assert_eq!(r.varint().unwrap(), 0); // gamemode
        assert!(r.bool().unwrap()); // listed
        assert_eq!(r.varint().unwrap(), 15); // ping
        assert_eq!(r.remaining(), 0);
    }
}
