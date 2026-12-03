//! Vanilla 26.3 `TheEndGatewayBlockEntity` (`Age`, `exit_portal`, `ExactTeleport`,
//! `teleportCooldown`, 40-tick / 2400-tick purple beam `C_BLOCK_EVENT` action=1).

use crate::game::world::World;
use crate::out;
use bytes::Bytes;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::ChunkPos;
use std::sync::OnceLock;

/// Vanilla 26.3 `TheEndGatewayBlockEntity` persisted NBT payload (`Age`, `exit_portal`, `ExactTeleport`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EndGatewayData {
    pub age: i64,
    pub exit_portal: Option<BlockPos>,
    pub exact_teleport: bool,
}

#[inline]
pub(crate) fn gateway_be_type() -> u32 {
    static ID: OnceLock<u32> = OnceLock::new();
    *ID.get_or_init(|| {
        rine_data::get()
            .registries
            .find("minecraft:block_entity_type")
            .and_then(|r| r.id("minecraft:end_gateway"))
            .unwrap_or(u32::MAX)
    })
}

#[inline]
fn gateway_block_id() -> u16 {
    static ID: OnceLock<u16> = OnceLock::new();
    *ID.get_or_init(|| {
        rine_data::get()
            .blocks
            .block("minecraft:end_gateway")
            .map_or(0, |b| b.id as u16)
    })
}

/// Reads `TheEndGatewayBlockEntity` NBT fields (`Age`, `exit_portal`, `ExactTeleport`) at `pos`.
pub fn read_be(w: &World, pos: BlockPos) -> Option<EndGatewayData> {
    let cp = ChunkPos::of_block(pos.x, pos.z);
    let slot = w.chunks.get(&cp)?;
    let (lx, lz) = ((pos.x & 15) as u8, (pos.z & 15) as u8);
    let be = slot.chunk.block_entities.iter().find(|e| e.x == lx && e.z == lz && e.y as i32 == pos.y)?;
    let mut data = EndGatewayData::default();
    if let Some(nbt) = &be.nbt {
        if let Some(Tag::Long(age)) = nbt.get("Age") {
            data.age = *age;
        }
        if let Some(Tag::Byte(ex)) = nbt.get("ExactTeleport") {
            data.exact_teleport = *ex != 0;
        } else if let Some(Tag::Int(ex)) = nbt.get("ExactTeleport") {
            data.exact_teleport = *ex != 0;
        }
        match nbt.get("exit_portal").or_else(|| nbt.get("ExitPortal")) {
            Some(Tag::IntArray(a)) if a.len() >= 3 => {
                data.exit_portal = Some(BlockPos::new(a[0], a[1], a[2]));
            }
            Some(Tag::Compound(_)) => {
                let c = nbt.get("exit_portal").or_else(|| nbt.get("ExitPortal"))?;
                if let (Some(Tag::Int(x)), Some(Tag::Int(y)), Some(Tag::Int(z))) = (c.get("X"), c.get("Y"), c.get("Z")) {
                    data.exit_portal = Some(BlockPos::new(*x, *y, *z));
                }
            }
            _ => {}
        }
    }
    Some(data)
}

/// Writes `TheEndGatewayBlockEntity` NBT fields (`Age`, `exit_portal`, `ExactTeleport`) at `pos`.
pub fn write_be(w: &mut World, pos: BlockPos, data: EndGatewayData) {
    let cp = ChunkPos::of_block(pos.x, pos.z);
    let Some(slot) = w.chunks.get_mut(&cp) else { return };
    let (lx, lz) = ((pos.x & 15) as u8, (pos.z & 15) as u8);
    let mut tag = Tag::compound().with("Age", Tag::Long(data.age));
    if let Some(exit) = data.exit_portal {
        tag = tag.with("exit_portal", Tag::IntArray(vec![exit.x, exit.y, exit.z]));
    }
    if data.exact_teleport {
        tag = tag.with("ExactTeleport", Tag::Byte(1));
    }
    if let Some(be) = slot.chunk.block_entities.iter_mut().find(|e| e.x == lx && e.z == lz && e.y as i32 == pos.y) {
        be.nbt = Some(tag);
    } else {
        let gw_type = gateway_be_type();
        if gw_type == u32::MAX {
            return;
        }
        slot.chunk.block_entities.push(rine_world::chunk::BlockEntity {
            x: lx,
            y: pos.y as i16,
            z: lz,
            type_id: gw_type,
            nbt: Some(tag),
        });
    }
    slot.chunk.dirty = true;
    w.register_end_gateway(pos);
}

#[inline]
fn beam_frame(pos: BlockPos) -> (Bytes, ChunkPos) {
    let frame = out::frame(out::block_event(pos, 1, 0, gateway_block_id()));
    (frame, ChunkPos::of_block(pos.x, pos.z))
}

/// Vanilla `TheEndGatewayBlockEntity.triggerCooldown`: sets 40-tick cooldown and returns the
/// encoded `C_BLOCK_EVENT` (purple beam, action=1, param=0) frame for chunk viewers.
pub fn trigger_cooldown(w: &mut World, pos: BlockPos) -> (Bytes, ChunkPos) {
    w.set_end_gateway_cooldown(pos, 40);
    beam_frame(pos)
}

/// Advances `TheEndGatewayBlockEntity.portalTick` (`Age++`, pre-tick `isCoolingDown` check,
/// `teleportCooldown--`, 2400t beam event). Zero work and zero allocations when no gateways are loaded.
pub fn tick_world(w: &mut World, mut emit: impl FnMut(Bytes, ChunkPos)) {
    w.tick_end_gateways(|pos| {
        let (frame, cp) = beam_frame(pos);
        emit(frame, cp);
    });
}
