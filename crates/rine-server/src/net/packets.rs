//! Additional Vanilla 26.3 (protocol 777) Play clientbound packet encoders
//! verified against `Paper-26.3` `Clientbound*.java` and `packets.json`.

use crate::out::{angle, write_stack, write_text};
use crate::stack::Stack;
use bytes::{Bytes, BytesMut};
use rine_protocol::frame::packet;
use rine_protocol::ids::play::*;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, Writer};

/// `ClientboundCustomChatCompletionsPacket.Action` (`ADD=0`, `REMOVE=1`, `SET=2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ChatCompletionAction {
    Add = 0,
    Remove = 1,
    Set = 2,
}

/// `ClientboundCustomChatCompletionsPacket` (`play::C_CUSTOM_CHAT_COMPLETIONS`, id 23).
pub fn custom_chat_completions(action: ChatCompletionAction, entries: &[&str]) -> BytesMut {
    packet(C_CUSTOM_CHAT_COMPLETIONS, |b| {
        b.w_varint(action as i32);
        b.w_varint(entries.len() as i32);
        for &e in entries {
            b.w_str(e);
        }
    })
}

/// `ClientboundDeleteChatPacket` (`play::C_DELETE_CHAT`, id 31) using cached signature ID (`id + 1`).
pub fn delete_chat_packed(packed_id: i32) -> BytesMut {
    packet(C_DELETE_CHAT, |b| {
        b.w_varint(packed_id + 1);
    })
}

/// `ClientboundDeleteChatPacket` (`play::C_DELETE_CHAT`, id 31) using full 256-byte signature (`0` + bytes).
pub fn delete_chat_full(signature: &[u8; 256]) -> BytesMut {
    packet(C_DELETE_CHAT, |b| {
        b.w_varint(0);
        b.w_slice(signature);
    })
}

/// `ClientboundDebugSamplePacket` (`play::C_DEBUG_SAMPLE`, id 30).
/// `sample_type = 0` is `RemoteDebugSampleType.TICK_TIME` (F3+2 MSPT graph).
pub fn debug_sample(samples: &[i64], sample_type: i32) -> BytesMut {
    packet(C_DEBUG_SAMPLE, |b| {
        b.w_varint(samples.len() as i32);
        for &s in samples {
            b.w_i64(s);
        }
        b.w_varint(sample_type);
    })
}

/// `ClientboundBlockEventPacket` (`play::C_BLOCK_EVENT`, id 7).
pub fn block_event(pos: BlockPos, b0: u8, b1: u8, block_id: u16) -> BytesMut {
    packet(C_BLOCK_EVENT, |b| {
        b.w_pos(pos);
        b.w_u8(b0);
        b.w_u8(b1);
        b.w_varint(block_id as i32);
    })
}

/// `ClientboundAddTransientBlockPacket` (`play::C_ADD_TRANSIENT_BLOCK`, id 37).
pub fn add_transient_block(pos: BlockPos, block_state: u16) -> BytesMut {
    packet(C_ADD_TRANSIENT_BLOCK, |b| {
        b.w_pos(pos);
        b.w_varint(block_state as i32);
    })
}

/// `ClientboundGameTestHighlightPosPacket` (`play::C_GAME_TEST_HIGHLIGHT_POS`, id 41).
pub fn game_test_highlight_pos(absolute_pos: BlockPos, relative_pos: BlockPos) -> BytesMut {
    packet(C_GAME_TEST_HIGHLIGHT_POS, |b| {
        b.w_pos(absolute_pos);
        b.w_pos(relative_pos);
    })
}

/// `ClientboundLowDiskSpaceWarningPacket` (`play::C_LOW_DISK_SPACE_WARNING`, id 51).
pub fn low_disk_space_warning() -> BytesMut {
    packet(C_LOW_DISK_SPACE_WARNING, |_| {})
}

/// `ClientboundTestInstanceBlockStatus` (`play::C_TEST_INSTANCE_BLOCK_STATUS`, id 129).
pub fn test_instance_block_status(status: &Text, size: Option<[i32; 3]>) -> BytesMut {
    packet(C_TEST_INSTANCE_BLOCK_STATUS, |b| {
        write_text(b, status);
        b.w_bool(size.is_some());
        if let Some([sx, sy, sz]) = size {
            b.w_varint(sx);
            b.w_varint(sy);
            b.w_varint(sz);
        }
    })
}

/// `ClientboundMoveVehiclePacket` (`play::C_MOVE_VEHICLE`, id 58) — `PositionAndRotation.STREAM_CODEC`.
pub fn move_vehicle(x: f64, y: f64, z: f64, yaw: f32, pitch: f32) -> BytesMut {
    packet(C_MOVE_VEHICLE, |b| {
        b.w_f64(x);
        b.w_f64(y);
        b.w_f64(z);
        b.w_f32(yaw);
        b.w_f32(pitch);
    })
}

/// Vanilla `NewMinecartBehavior.MinecartStep`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MinecartStep {
    pub pos: [f64; 3],
    pub movement: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub weight: f32,
}

/// `ClientboundMoveMinecartPacket` (`play::C_MOVE_MINECART_ALONG_TRACK`, id 56).
pub fn move_minecart_along_track(entity_id: i32, steps: &[MinecartStep]) -> BytesMut {
    packet(C_MOVE_MINECART_ALONG_TRACK, |b| {
        b.w_varint(entity_id);
        b.w_varint(steps.len() as i32);
        for s in steps {
            b.w_f64(s.pos[0]);
            b.w_f64(s.pos[1]);
            b.w_f64(s.pos[2]);
            b.w_f64(s.movement[0]);
            b.w_f64(s.movement[1]);
            b.w_f64(s.movement[2]);
            b.w_u8(angle(s.yaw));
            b.w_u8(angle(s.pitch));
            b.w_f32(s.weight);
        }
    })
}

/// `ClientboundSoundEntityPacket` (`play::C_SOUND_ENTITY`, id 118).
pub fn sound_entity(sound_id: u32, category: i32, entity_id: i32, vol: f32, pitch: f32, seed: i64) -> BytesMut {
    packet(C_SOUND_ENTITY, |b| {
        b.w_varint(sound_id as i32 + 1);
        b.w_varint(category);
        b.w_varint(entity_id);
        b.w_f32(vol);
        b.w_f32(pitch);
        b.w_i64(seed);
    })
}

/// `ClientboundSetPlayerInventoryPacket` (`play::C_SET_PLAYER_INVENTORY`, id 110).
pub fn set_player_inventory(slot: i32, stack: &Stack) -> BytesMut {
    packet(C_SET_PLAYER_INVENTORY, |b| {
        b.w_varint(slot);
        write_stack(b, stack);
    })
}

/// `ClientboundTeleportEntityPacket` (`play::C_TELEPORT_ENTITY`, id 128).
pub fn teleport_entity(
    entity_id: i32,
    pos: [f64; 3],
    delta: [f64; 3],
    yaw: f32,
    pitch: f32,
    relatives_mask: i32,
    on_ground: bool,
) -> BytesMut {
    packet(C_TELEPORT_ENTITY, |b| {
        b.w_varint(entity_id);
        b.w_f64(pos[0]);
        b.w_f64(pos[1]);
        b.w_f64(pos[2]);
        b.w_f64(delta[0]);
        b.w_f64(delta[1]);
        b.w_f64(delta[2]);
        b.w_f32(yaw);
        b.w_f32(pitch);
        b.w_i32(relatives_mask);
        b.w_bool(on_ground);
    })
}

/// `ClientboundSetCameraPacket` (`play::C_SET_CAMERA`, id 95).
pub fn set_camera(entity_id: i32) -> BytesMut {
    packet(C_SET_CAMERA, |b| b.w_varint(entity_id))
}

/// Packed signature entry in `ClientboundPlayerChatPacket` (`MessageSignature.Packed`).
#[derive(Debug, Clone, Copy)]
pub enum PackedSignature<'a> {
    Cached(i32),
    Full(&'a [u8; 256]),
}

/// Vanilla `FilterMask` (`PASS_THROUGH=0`, `FULLY_FILTERED=1`, `PARTIALLY_FILTERED=2`).
#[derive(Debug, Clone, Copy)]
pub enum FilterMask<'a> {
    PassThrough,
    FullyFiltered,
    PartiallyFiltered(&'a [u64]),
}

/// `ClientboundPlayerChatPacket` (`play::C_PLAYER_CHAT`, id 66) matching Vanilla 26.3.
#[allow(clippy::too_many_arguments)]
pub fn player_chat(
    global_index: i32,
    sender: uuid::Uuid,
    index: i32,
    signature: Option<&[u8; 256]>,
    content: &str,
    timestamp_ms: i64,
    salt: i64,
    last_seen: &[PackedSignature<'_>],
    unsigned_content: Option<&Text>,
    filter_mask: FilterMask<'_>,
    chat_type_registry_id: u32,
    sender_name: &Text,
    target_name: Option<&Text>,
) -> BytesMut {
    packet(C_PLAYER_CHAT, |b| {
        b.w_varint(global_index);
        b.w_uuid(sender);
        b.w_varint(index);
        b.w_bool(signature.is_some());
        if let Some(sig) = signature {
            b.w_slice(sig);
        }
        // SignedMessageBody.Packed
        b.w_str(content);
        b.w_i64(timestamp_ms);
        b.w_i64(salt);
        let n = last_seen.len().min(20);
        b.w_varint(n as i32);
        for entry in &last_seen[..n] {
            match *entry {
                PackedSignature::Cached(id) => b.w_varint(id + 1),
                PackedSignature::Full(sig) => {
                    b.w_varint(0);
                    b.w_slice(sig);
                }
            }
        }
        // Optional unsignedContent
        b.w_bool(unsigned_content.is_some());
        if let Some(uc) = unsigned_content {
            write_text(b, uc);
        }
        // FilterMask
        match filter_mask {
            FilterMask::PassThrough => b.w_varint(0),
            FilterMask::FullyFiltered => b.w_varint(1),
            FilterMask::PartiallyFiltered(words) => {
                b.w_varint(2);
                b.w_varint(words.len() as i32);
                for &w in words {
                    b.w_i64(w as i64);
                }
            }
        }
        // ChatType.Bound (Holder<ChatType> reference = id + 1, name, optional targetName)
        b.w_varint(chat_type_registry_id as i32 + 1);
        write_text(b, sender_name);
        b.w_bool(target_name.is_some());
        if let Some(tn) = target_name {
            write_text(b, tn);
        }
    })
}

/// `ClientboundBundleDelimiterPacket` (`play::C_BUNDLE_DELIMITER`, id 0).
pub fn bundle_delimiter() -> BytesMut {
    packet(C_BUNDLE_DELIMITER, |_| {})
}

/// Wraps a non-empty sequence of pre-framed packets in leading & trailing
/// `C_BUNDLE_DELIMITER` frames so the client applies them atomically in one tick.
pub fn bundle_frames(frames: &[Bytes]) -> Vec<Bytes> {
    if frames.is_empty() {
        return Vec::new();
    }
    let delim = crate::out::frame(bundle_delimiter());
    let mut out = Vec::with_capacity(frames.len() + 2);
    out.push(delim.clone());
    out.extend_from_slice(frames);
    out.push(delim);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::Reader;

    #[test]
    fn play_26_3_extra_encoders_match_vanilla_codecs() {
        // custom_chat_completions
        let cc = custom_chat_completions(ChatCompletionAction::Add, &["alpha", "beta"]);
        let mut r = Reader::new(&cc);
        assert_eq!(r.varint().unwrap(), C_CUSTOM_CHAT_COMPLETIONS);
        assert_eq!(r.varint().unwrap(), 0);
        assert_eq!(r.varint().unwrap(), 2);
        assert_eq!(r.string(32767).unwrap(), "alpha");
        assert_eq!(r.string(32767).unwrap(), "beta");

        // delete_chat (packed + full)
        let dcp = delete_chat_packed(5);
        let mut r = Reader::new(&dcp);
        assert_eq!(r.varint().unwrap(), C_DELETE_CHAT);
        assert_eq!(r.varint().unwrap(), 6);

        let full_sig = [0xABu8; 256];
        let dcf = delete_chat_full(&full_sig);
        let mut r = Reader::new(&dcf);
        assert_eq!(r.varint().unwrap(), C_DELETE_CHAT);
        assert_eq!(r.varint().unwrap(), 0);
        assert_eq!(r.bytes(256).unwrap(), &full_sig);

        // debug_sample
        let ds = debug_sample(&[1_000_000, 2_000_000], 0);
        let mut r = Reader::new(&ds);
        assert_eq!(r.varint().unwrap(), C_DEBUG_SAMPLE);
        assert_eq!(r.varint().unwrap(), 2);
        assert_eq!(r.i64().unwrap(), 1_000_000);
        assert_eq!(r.i64().unwrap(), 2_000_000);
        assert_eq!(r.varint().unwrap(), 0);

        // add_transient_block + game_test_highlight_pos + low_disk_space_warning + test_instance_block_status
        let atb = add_transient_block(BlockPos::new(1, 64, -2), 10);
        let mut r = Reader::new(&atb);
        assert_eq!(r.varint().unwrap(), C_ADD_TRANSIENT_BLOCK);
        assert_eq!(r.block_pos().unwrap(), BlockPos::new(1, 64, -2));
        assert_eq!(r.varint().unwrap(), 10);

        let gth = game_test_highlight_pos(BlockPos::new(10, 20, 30), BlockPos::new(1, 2, 3));
        let mut r = Reader::new(&gth);
        assert_eq!(r.varint().unwrap(), C_GAME_TEST_HIGHLIGHT_POS);
        assert_eq!(r.block_pos().unwrap(), BlockPos::new(10, 20, 30));
        assert_eq!(r.block_pos().unwrap(), BlockPos::new(1, 2, 3));

        let lds = low_disk_space_warning();
        let mut r = Reader::new(&lds);
        assert_eq!(r.varint().unwrap(), C_LOW_DISK_SPACE_WARNING);
        assert_eq!(r.remaining(), 0);

        let tib = test_instance_block_status(&Text::plain("running"), Some([5, 6, 7]));
        let mut r = Reader::new(&tib);
        assert_eq!(r.varint().unwrap(), C_TEST_INSTANCE_BLOCK_STATUS);
        assert!(rine_protocol::nbt::read::read_network(&mut r).unwrap().is_some());
        assert!(r.bool().unwrap());
        assert_eq!([r.varint().unwrap(), r.varint().unwrap(), r.varint().unwrap()], [5, 6, 7]);

        // move_vehicle + move_minecart_along_track + sound_entity + set_player_inventory + teleport_entity + set_camera
        let mv = move_vehicle(1.5, 64.0, -3.5, 90.0, 15.0);
        let mut r = Reader::new(&mv);
        assert_eq!(r.varint().unwrap(), C_MOVE_VEHICLE);
        assert_eq!((r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()), (1.5, 64.0, -3.5));
        assert_eq!((r.f32().unwrap(), r.f32().unwrap()), (90.0, 15.0));

        let mm = move_minecart_along_track(
            77,
            &[MinecartStep {
                pos: [1.0, 2.0, 3.0],
                movement: [0.1, 0.0, 0.0],
                yaw: 180.0,
                pitch: 0.0,
                weight: 1.0,
            }],
        );
        let mut r = Reader::new(&mm);
        assert_eq!(r.varint().unwrap(), C_MOVE_MINECART_ALONG_TRACK);
        assert_eq!(r.varint().unwrap(), 77);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!([r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()], [1.0, 2.0, 3.0]);
        assert_eq!([r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()], [0.1, 0.0, 0.0]);
        assert_eq!(r.u8().unwrap(), angle(180.0));
        assert_eq!(r.u8().unwrap(), 0);
        assert_eq!(r.f32().unwrap(), 1.0);

        let se = sound_entity(12, 4, 88, 1.0, 1.2, 999);
        let mut r = Reader::new(&se);
        assert_eq!(r.varint().unwrap(), C_SOUND_ENTITY);
        assert_eq!(r.varint().unwrap(), 13);
        assert_eq!(r.varint().unwrap(), 4);
        assert_eq!(r.varint().unwrap(), 88);
        assert_eq!(r.f32().unwrap(), 1.0);
        assert_eq!(r.f32().unwrap(), 1.2);
        assert_eq!(r.i64().unwrap(), 999);

        let spi = set_player_inventory(9, &Stack::EMPTY);
        let mut r = Reader::new(&spi);
        assert_eq!(r.varint().unwrap(), C_SET_PLAYER_INVENTORY);
        assert_eq!(r.varint().unwrap(), 9);
        assert_eq!(r.varint().unwrap(), 0);

        let te = teleport_entity(5, [1.0, 2.0, 3.0], [0.0, 0.5, 0.0], 45.0, -10.0, 0, true);
        let mut r = Reader::new(&te);
        assert_eq!(r.varint().unwrap(), C_TELEPORT_ENTITY);
        assert_eq!(r.varint().unwrap(), 5);
        assert_eq!([r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()], [1.0, 2.0, 3.0]);
        assert_eq!([r.f64().unwrap(), r.f64().unwrap(), r.f64().unwrap()], [0.0, 0.5, 0.0]);
        assert_eq!((r.f32().unwrap(), r.f32().unwrap()), (45.0, -10.0));
        assert_eq!(r.i32().unwrap(), 0);
        assert!(r.bool().unwrap());

        let sc = set_camera(42);
        let mut r = Reader::new(&sc);
        assert_eq!(r.varint().unwrap(), C_SET_CAMERA);
        assert_eq!(r.varint().unwrap(), 42);

        // bundle_frames wraps with leading & trailing bundle delimiters
        let wrapped = bundle_frames(&[crate::out::frame(set_camera(1)), crate::out::frame(set_camera(2))]);
        assert_eq!(wrapped.len(), 4);
        assert_eq!(wrapped[0], crate::out::frame(bundle_delimiter()));
        assert_eq!(wrapped[3], crate::out::frame(bundle_delimiter()));

        // player_chat (26.3 ClientboundPlayerChatPacket)
        let sender = uuid::Uuid::new_v4();
        let pc = player_chat(
            1,
            sender,
            0,
            Some(&full_sig),
            "hello world",
            1_700_000_000_000,
            12345,
            &[PackedSignature::Cached(2)],
            None,
            FilterMask::PassThrough,
            0,
            &Text::plain("Steve"),
            None,
        );
        let mut r = Reader::new(&pc);
        assert_eq!(r.varint().unwrap(), C_PLAYER_CHAT);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.uuid().unwrap(), sender);
        assert_eq!(r.varint().unwrap(), 0);
        assert!(r.bool().unwrap());
        assert_eq!(r.bytes(256).unwrap(), &full_sig);
        assert_eq!(r.string(256).unwrap(), "hello world");
        assert_eq!(r.i64().unwrap(), 1_700_000_000_000);
        assert_eq!(r.i64().unwrap(), 12345);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.varint().unwrap(), 3); // cached id 2 -> 2 + 1
        assert!(!r.bool().unwrap()); // unsignedContent absent
        assert_eq!(r.varint().unwrap(), 0); // PASS_THROUGH
        assert_eq!(r.varint().unwrap(), 1); // chat_type 0 -> 0 + 1
        assert!(rine_protocol::nbt::read::read_network(&mut r).unwrap().is_some());
        assert!(!r.bool().unwrap()); // targetName absent
    }
}
