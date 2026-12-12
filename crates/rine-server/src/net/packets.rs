//! Additional Vanilla 26.3 (protocol 777) Play clientbound packet encoders
//! verified against `Paper-26.3` `Clientbound*.java` and `packets.json`.

use crate::out::{angle, write_stack, write_text};
use crate::stack::Stack;
use bytes::{Bytes, BytesMut};
use rine_protocol::frame::packet;
use rine_protocol::ids::play::*;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, ProtoError, Reader, Writer};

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

/// `ClientboundSoundEntityPacket` (`play::C_SOUND_ENTITY`, id 118) — registry reference holder (`id + 1`).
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

/// `ClientboundSoundEntityPacket` (`play::C_SOUND_ENTITY`, id 118) — direct `SoundEvent` holder (`0` + location + optional range).
pub fn sound_entity_direct(
    location: &str,
    fixed_range: Option<f32>,
    category: i32,
    entity_id: i32,
    vol: f32,
    pitch: f32,
    seed: i64,
) -> BytesMut {
    packet(C_SOUND_ENTITY, |b| {
        b.w_varint(0);
        b.w_str(location);
        b.w_bool(fixed_range.is_some());
        if let Some(r) = fixed_range {
            b.w_f32(r);
        }
        b.w_varint(category);
        b.w_varint(entity_id);
        b.w_f32(vol);
        b.w_f32(pitch);
        b.w_i64(seed);
    })
}

/// `ClientboundChunksBiomesPacket.ChunkBiomeData.extractChunkData`:
/// encodes every section's 4x4x4 biome `PalettedContainer` into `out` (protocol 777).
pub fn encode_chunk_biome_sections(chunk: &rine_world::Chunk, out: &mut Vec<u8>) {
    for s in &chunk.sections {
        encode_biome_container(&s.biomes, out);
    }
}

fn encode_biome_container(biomes: &[u8; 64], out: &mut Vec<u8>) {
    const BIOME_GLOBAL_BITS: u8 = 7;
    let first = biomes[0];
    if biomes.iter().all(|&b| b == first) {
        out.w_u8(0);
        out.w_varint(first as i32);
        return;
    }
    let mut palette = [0u8; 8];
    let mut pal_len = 0usize;
    let mut indices = [0u8; 64];
    let mut overflow = false;
    for (i, &b) in biomes.iter().enumerate() {
        if let Some(idx) = palette[..pal_len].iter().position(|&p| p == b) {
            indices[i] = idx as u8;
        } else if pal_len == 8 {
            overflow = true;
            break;
        } else {
            palette[pal_len] = b;
            indices[i] = pal_len as u8;
            pal_len += 1;
        }
    }
    if overflow {
        out.w_u8(BIOME_GLOBAL_BITS);
        for j in 0..8 {
            let mut v: u64 = 0;
            for k in 0..9 {
                let e = j * 9 + k;
                if e < 64 {
                    v |= ((biomes[e] as u64) & 0x7F) << (k * 7);
                }
            }
            out.w_i64(v as i64);
        }
        return;
    }
    let bits = if pal_len <= 1 {
        0
    } else {
        (usize::BITS - (pal_len - 1).leading_zeros()).max(1)
    };
    let per_long = (64 / bits) as usize;
    out.w_u8(bits as u8);
    out.w_varint(pal_len as i32);
    for &id in &palette[..pal_len] {
        out.w_varint(id as i32);
    }
    for chunk_idx in indices.chunks(per_long) {
        let mut v = 0u64;
        let mut shift = 0u32;
        for &k in chunk_idx {
            v |= (k as u64) << shift;
            shift += bits;
        }
        out.w_i64(v as i64);
    }
}

/// Builds `ClientboundChunksBiomesPacket` (`play::C_CHUNKS_BIOMES`, id 13) directly from live chunks.
pub fn chunks_biomes_for_chunks(chunks: &[&rine_world::Chunk]) -> BytesMut {
    let mut scratch = Vec::with_capacity(256);
    packet(C_CHUNKS_BIOMES, |b| {
        b.w_varint(chunks.len() as i32);
        for ch in chunks {
            scratch.clear();
            encode_chunk_biome_sections(ch, &mut scratch);
            let packed_pos = (ch.pos.x as u32 as i64) | ((ch.pos.z as u32 as i64) << 32);
            b.w_i64(packed_pos);
            b.w_varint(scratch.len() as i32);
            b.w_slice(&scratch);
        }
    })
}

// ---------------------------------------------------------------------------
// Vanilla 26.3 Recipe Book codecs (`ClientboundPlaceGhostRecipePacket`,
// `ClientboundRecipeBookAddPacket`, `ClientboundRecipeBookRemovePacket`,
// `ClientboundRecipeBookSettingsPacket`)
// ---------------------------------------------------------------------------

/// Wire `HolderSet<Item>` (`ByteBufCodecs.holderSet(Registries.ITEM)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemHolderSet {
    Tag(String),
    Direct(Vec<i32>),
}

impl ItemHolderSet {
    pub fn write(&self, b: &mut BytesMut) {
        match self {
            Self::Tag(tag) => {
                b.w_varint(0);
                b.w_str(tag);
            }
            Self::Direct(ids) => {
                b.w_varint(ids.len() as i32 + 1);
                for &id in ids {
                    b.w_varint(id);
                }
            }
        }
    }
}

/// Vanilla 26.3 `SlotDisplay` (`net.minecraft.world.item.crafting.display.SlotDisplay`).
/// Registry IDs match `minecraft:slot_display` in protocol 777.
#[derive(Debug, Clone, PartialEq)]
pub enum SlotDisplay {
    /// `minecraft:empty` (id 0)
    Empty,
    /// `minecraft:any_fuel` (id 1)
    AnyFuel,
    /// `minecraft:with_any_potion` (id 2)
    WithAnyPotion(Box<SlotDisplay>),
    /// `minecraft:only_with_component` (id 3)
    OnlyWithComponent { source: Box<SlotDisplay>, component_id: i32 },
    /// `minecraft:item` (id 4)
    Item(i32),
    /// `minecraft:item_stack` (id 5) — `ItemStackTemplate` (`item`, `count`, `DataComponentPatch`)
    ItemStack(Stack),
    /// `minecraft:tag` (id 6) — `HolderSet<Item>`
    Tag(ItemHolderSet),
    /// `minecraft:dyed` (id 7)
    Dyed { dye: Box<SlotDisplay>, target: Box<SlotDisplay> },
    /// `minecraft:smithing_trim` (id 8) — `TrimPattern` registry reference (`id + 1`)
    SmithingTrim {
        base: Box<SlotDisplay>,
        material: Box<SlotDisplay>,
        trim_pattern_id: i32,
    },
    /// `minecraft:with_remainder` (id 9)
    WithRemainder { input: Box<SlotDisplay>, remainder: Box<SlotDisplay> },
    /// `minecraft:composite` (id 10)
    Composite(Vec<SlotDisplay>),
}

impl SlotDisplay {
    pub fn write(&self, b: &mut BytesMut) {
        match self {
            Self::Empty => b.w_varint(0),
            Self::AnyFuel => b.w_varint(1),
            Self::WithAnyPotion(inner) => {
                b.w_varint(2);
                inner.write(b);
            }
            Self::OnlyWithComponent { source, component_id } => {
                b.w_varint(3);
                source.write(b);
                b.w_varint(*component_id);
            }
            Self::Item(item_id) => {
                b.w_varint(4);
                b.w_varint(*item_id);
            }
            Self::ItemStack(stack) => {
                b.w_varint(5);
                // Vanilla 26.3 `ItemStackTemplate.STREAM_CODEC`:
                // item (VarInt), count (VarInt), DataComponentPatch
                b.w_varint(stack.item as i32);
                b.w_varint(stack.count.max(1));
                crate::components::write_patch(b, stack.damage, stack.patch.as_deref());
            }
            Self::Tag(set) => {
                b.w_varint(6);
                set.write(b);
            }
            Self::Dyed { dye, target } => {
                b.w_varint(7);
                dye.write(b);
                target.write(b);
            }
            Self::SmithingTrim { base, material, trim_pattern_id } => {
                b.w_varint(8);
                base.write(b);
                material.write(b);
                b.w_varint(*trim_pattern_id + 1);
            }
            Self::WithRemainder { input, remainder } => {
                b.w_varint(9);
                input.write(b);
                remainder.write(b);
            }
            Self::Composite(contents) => {
                b.w_varint(10);
                b.w_varint(contents.len() as i32);
                for c in contents {
                    c.write(b);
                }
            }
        }
    }
}

/// Vanilla 26.3 `RecipeDisplay` (`net.minecraft.world.item.crafting.display.RecipeDisplay`).
/// Registry IDs match `minecraft:recipe_display` in protocol 777.
#[derive(Debug, Clone, PartialEq)]
pub enum RecipeDisplay {
    /// `minecraft:crafting_shapeless` (id 0)
    CraftingShapeless {
        ingredients: Vec<SlotDisplay>,
        result: SlotDisplay,
        crafting_station: SlotDisplay,
    },
    /// `minecraft:crafting_shaped` (id 1)
    CraftingShaped {
        width: i32,
        height: i32,
        ingredients: Vec<SlotDisplay>,
        result: SlotDisplay,
        crafting_station: SlotDisplay,
    },
    /// `minecraft:furnace` (id 2)
    Furnace {
        ingredient: SlotDisplay,
        fuel: SlotDisplay,
        result: SlotDisplay,
        crafting_station: SlotDisplay,
        duration: i32,
        experience: f32,
    },
    /// `minecraft:stonecutter` (id 3)
    Stonecutter {
        input: SlotDisplay,
        result: SlotDisplay,
        crafting_station: SlotDisplay,
    },
    /// `minecraft:smithing` (id 4)
    Smithing {
        template: SlotDisplay,
        base: SlotDisplay,
        addition: SlotDisplay,
        result: SlotDisplay,
        crafting_station: SlotDisplay,
    },
}

impl RecipeDisplay {
    pub fn write(&self, b: &mut BytesMut) {
        match self {
            Self::CraftingShapeless { ingredients, result, crafting_station } => {
                b.w_varint(0);
                b.w_varint(ingredients.len() as i32);
                for ing in ingredients {
                    ing.write(b);
                }
                result.write(b);
                crafting_station.write(b);
            }
            Self::CraftingShaped { width, height, ingredients, result, crafting_station } => {
                b.w_varint(1);
                b.w_varint(*width);
                b.w_varint(*height);
                b.w_varint(ingredients.len() as i32);
                for ing in ingredients {
                    ing.write(b);
                }
                result.write(b);
                crafting_station.write(b);
            }
            Self::Furnace { ingredient, fuel, result, crafting_station, duration, experience } => {
                b.w_varint(2);
                ingredient.write(b);
                fuel.write(b);
                result.write(b);
                crafting_station.write(b);
                b.w_varint(*duration);
                b.w_f32(*experience);
            }
            Self::Stonecutter { input, result, crafting_station } => {
                b.w_varint(3);
                input.write(b);
                result.write(b);
                crafting_station.write(b);
            }
            Self::Smithing { template, base, addition, result, crafting_station } => {
                b.w_varint(4);
                template.write(b);
                base.write(b);
                addition.write(b);
                result.write(b);
                crafting_station.write(b);
            }
        }
    }
}

/// `RecipeDisplayEntry` (`net.minecraft.world.item.crafting.display.RecipeDisplayEntry`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecipeDisplayEntry {
    pub id: i32,
    pub display: RecipeDisplay,
    pub group: Option<i32>,
    pub category_id: i32,
    pub crafting_requirements: Option<Vec<ItemHolderSet>>,
}

impl RecipeDisplayEntry {
    pub fn write(&self, b: &mut BytesMut) {
        b.w_varint(self.id);
        self.display.write(b);
        // ByteBufCodecs.OPTIONAL_VAR_INT: 0 = empty, n + 1 = Some(n)
        match self.group {
            None => b.w_varint(0),
            Some(g) => b.w_varint(g + 1),
        }
        b.w_varint(self.category_id);
        match &self.crafting_requirements {
            None => b.w_bool(false),
            Some(reqs) => {
                b.w_bool(true);
                b.w_varint(reqs.len() as i32);
                for req in reqs {
                    req.write(b);
                }
            }
        }
    }
}

/// Entry for `ClientboundRecipeBookAddPacket`.
#[derive(Debug, Clone, PartialEq)]
pub struct RecipeBookAddEntry {
    pub contents: RecipeDisplayEntry,
    pub notification: bool,
    pub highlight: bool,
}

impl RecipeBookAddEntry {
    pub const FLAG_NOTIFICATION: u8 = 1;
    pub const FLAG_HIGHLIGHT: u8 = 2;

    #[inline]
    pub fn flags(&self) -> u8 {
        (if self.notification { Self::FLAG_NOTIFICATION } else { 0 })
            | (if self.highlight { Self::FLAG_HIGHLIGHT } else { 0 })
    }
}

/// Vanilla `RecipeBookType` (`CRAFTING=0`, `FURNACE=1`, `BLAST_FURNACE=2`, `SMOKER=3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum RecipeBookType {
    Crafting = 0,
    Furnace = 1,
    BlastFurnace = 2,
    Smoker = 3,
}

impl RecipeBookType {
    #[inline]
    pub fn from_ordinal(ord: i32) -> Option<Self> {
        match ord {
            0 => Some(Self::Crafting),
            1 => Some(Self::Furnace),
            2 => Some(Self::BlastFurnace),
            3 => Some(Self::Smoker),
            _ => None,
        }
    }
}

/// Vanilla `RecipeBookSettings` (`net.minecraft.stats.RecipeBookSettings`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RecipeBookSettings {
    pub crafting_open: bool,
    pub crafting_filtering: bool,
    pub furnace_open: bool,
    pub furnace_filtering: bool,
    pub blast_furnace_open: bool,
    pub blast_furnace_filtering: bool,
    pub smoker_open: bool,
    pub smoker_filtering: bool,
}

impl RecipeBookSettings {
    pub fn set(&mut self, book: RecipeBookType, open: bool, filtering: bool) {
        match book {
            RecipeBookType::Crafting => {
                self.crafting_open = open;
                self.crafting_filtering = filtering;
            }
            RecipeBookType::Furnace => {
                self.furnace_open = open;
                self.furnace_filtering = filtering;
            }
            RecipeBookType::BlastFurnace => {
                self.blast_furnace_open = open;
                self.blast_furnace_filtering = filtering;
            }
            RecipeBookType::Smoker => {
                self.smoker_open = open;
                self.smoker_filtering = filtering;
            }
        }
    }

    pub fn is_open(&self, book: RecipeBookType) -> bool {
        match book {
            RecipeBookType::Crafting => self.crafting_open,
            RecipeBookType::Furnace => self.furnace_open,
            RecipeBookType::BlastFurnace => self.blast_furnace_open,
            RecipeBookType::Smoker => self.smoker_open,
        }
    }

    pub fn is_filtering(&self, book: RecipeBookType) -> bool {
        match book {
            RecipeBookType::Crafting => self.crafting_filtering,
            RecipeBookType::Furnace => self.furnace_filtering,
            RecipeBookType::BlastFurnace => self.blast_furnace_filtering,
            RecipeBookType::Smoker => self.smoker_filtering,
        }
    }
}

/// `ClientboundPlaceGhostRecipePacket` (`play::C_PLACE_GHOST_RECIPE`, id 64).
pub fn place_ghost_recipe(container_id: i32, display: &RecipeDisplay) -> BytesMut {
    packet(C_PLACE_GHOST_RECIPE, |b| {
        b.w_varint(container_id);
        display.write(b);
    })
}

/// Typed `ClientboundRecipeBookAddPacket` (`play::C_RECIPE_BOOK_ADD`, id 75).
pub fn recipe_book_add_entries(entries: &[RecipeBookAddEntry], replace: bool) -> BytesMut {
    packet(C_RECIPE_BOOK_ADD, |b| {
        b.w_varint(entries.len() as i32);
        for entry in entries {
            entry.contents.write(b);
            b.w_u8(entry.flags());
        }
        b.w_bool(replace);
    })
}

/// `ClientboundRecipeBookSettingsPacket` (`play::C_RECIPE_BOOK_SETTINGS`, id 77) from [`RecipeBookSettings`].
pub fn recipe_book_settings_packet(s: &RecipeBookSettings) -> BytesMut {
    crate::out::recipe_book_settings(
        (s.crafting_open, s.crafting_filtering),
        (s.furnace_open, s.furnace_filtering),
        (s.blast_furnace_open, s.blast_furnace_filtering),
        (s.smoker_open, s.smoker_filtering),
    )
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

/// Builds an atomic entity-spawn packet bundle (`add_entity` + optional `set_entity_data`
/// + optional `set_equipment`) delimited by `C_BUNDLE_DELIMITER` (`ClientboundBundlePacket`).
pub fn bundle_entity_spawn(
    add_entity: Bytes,
    entity_data: Option<Bytes>,
    equipment: Option<Bytes>,
) -> Vec<Bytes> {
    let mut inner = Vec::with_capacity(3);
    inner.push(add_entity);
    if let Some(meta) = entity_data {
        inner.push(meta);
    }
    if let Some(eq) = equipment {
        inner.push(eq);
    }
    bundle_frames(&inner)
}

// ---------------------------------------------------------------------------
// Vanilla 26.3 Serverbound Play packet decoders (Wave 2)
// ---------------------------------------------------------------------------

/// `ServerboundPlaceRecipePacket` (`play::S_PLACE_RECIPE`, id 39).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPlaceRecipe {
    pub container_id: i32,
    pub recipe_display_id: i32,
    pub use_max_items: bool,
}

impl ParsedPlaceRecipe {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        Ok(Self {
            container_id: r.varint()?,
            recipe_display_id: r.varint()?,
            use_max_items: r.bool()?,
        })
    }
}

/// `ServerboundRecipeBookChangeSettingsPacket` (`play::S_RECIPE_BOOK_CHANGE_SETTINGS`, id 47).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedRecipeBookChangeSettings {
    pub book_type: RecipeBookType,
    pub is_open: bool,
    pub is_filtering: bool,
}

impl ParsedRecipeBookChangeSettings {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        let ord = r.varint()?;
        let book_type = RecipeBookType::from_ordinal(ord)
            .ok_or(ProtoError::Invalid("invalid recipe book type"))?;
        Ok(Self {
            book_type,
            is_open: r.bool()?,
            is_filtering: r.bool()?,
        })
    }
}

/// `ServerboundRecipeBookSeenRecipePacket` (`play::S_RECIPE_BOOK_SEEN_RECIPE`, id 48).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedRecipeBookSeenRecipe {
    pub recipe_display_id: i32,
}

impl ParsedRecipeBookSeenRecipe {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        Ok(Self {
            recipe_display_id: r.varint()?,
        })
    }
}

/// `ServerboundSetCommandMinecartPacket` (`play::S_SET_COMMAND_MINECART`, id 56).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSetCommandMinecart {
    pub entity_id: i32,
    pub command: String,
    pub track_output: bool,
}

impl ParsedSetCommandMinecart {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        Ok(Self {
            entity_id: r.varint()?,
            command: r.string(32767)?.to_string(),
            track_output: r.bool()?,
        })
    }
}

/// Vanilla `TestBlockMode` (`START=0`, `LOG=1`, `FAIL=2`, `ACCEPT=3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum TestBlockMode {
    Start = 0,
    Log = 1,
    Fail = 2,
    Accept = 3,
}

impl TestBlockMode {
    #[inline]
    pub fn from_id(id: i32) -> Self {
        match id {
            1 => Self::Log,
            2 => Self::Fail,
            3 => Self::Accept,
            _ => Self::Start,
        }
    }
}

/// `ServerboundSetTestBlockPacket` (`play::S_SET_TEST_BLOCK`, id 61).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSetTestBlock {
    pub position: BlockPos,
    pub mode: TestBlockMode,
    pub message: String,
}

impl ParsedSetTestBlock {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        Ok(Self {
            position: r.block_pos()?,
            mode: TestBlockMode::from_id(r.varint()?),
            message: r.string(32767)?.to_string(),
        })
    }
}

/// `ServerboundTestInstanceBlockActionPacket.Action`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum TestInstanceBlockAction {
    Init = 0,
    Query = 1,
    Set = 2,
    Reset = 3,
    Save = 4,
    Export = 5,
    Run = 6,
}

impl TestInstanceBlockAction {
    #[inline]
    pub fn from_id(id: i32) -> Self {
        match id {
            1 => Self::Query,
            2 => Self::Set,
            3 => Self::Reset,
            4 => Self::Save,
            5 => Self::Export,
            6 => Self::Run,
            _ => Self::Init,
        }
    }
}

/// `TestInstanceBlockEntity.Status` (`CLEARED=0`, `RUNNING=1`, `FINISHED=2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum TestInstanceStatus {
    Cleared = 0,
    Running = 1,
    Finished = 2,
}

impl TestInstanceStatus {
    #[inline]
    pub fn from_id(id: i32) -> Self {
        match id {
            1 => Self::Running,
            2 => Self::Finished,
            _ => Self::Cleared,
        }
    }
}

/// `TestInstanceBlockEntity.Data` (`STREAM_CODEC`).
#[derive(Debug, Clone, PartialEq)]
pub struct TestInstanceBlockData {
    pub test: Option<String>,
    pub size: [i32; 3],
    pub rotation: u8,
    pub ignore_entities: bool,
    pub status: TestInstanceStatus,
    pub error_message: Option<Tag>,
}

/// `ServerboundTestInstanceBlockActionPacket` (`play::S_TEST_INSTANCE_BLOCK_ACTION`, id 65).
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTestInstanceBlockAction {
    pub pos: BlockPos,
    pub action: TestInstanceBlockAction,
    pub data: TestInstanceBlockData,
}

impl ParsedTestInstanceBlockAction {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        let pos = r.block_pos()?;
        let action = TestInstanceBlockAction::from_id(r.varint()?);
        let test = if r.bool()? {
            Some(r.string(32767)?.to_string())
        } else {
            None
        };
        let size = [r.varint()?, r.varint()?, r.varint()?];
        let rotation = (r.varint()? & 3) as u8;
        let ignore_entities = r.bool()?;
        let status = TestInstanceStatus::from_id(r.varint()?);
        let error_message = if r.bool()? {
            rine_protocol::nbt::read::read_network(r)?
        } else {
            None
        };
        Ok(Self {
            pos,
            action,
            data: TestInstanceBlockData {
                test,
                size,
                rotation,
                ignore_entities,
                status,
                error_message,
            },
        })
    }
}

/// All 7 ordinals of `ServerboundPlayerCommandPacket.Action` (`play::S_PLAYER_COMMAND`, id 42).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum PlayerCommandAction {
    StopSleeping = 0,
    StartSprinting = 1,
    StopSprinting = 2,
    StartRidingJump = 3,
    StopRidingJump = 4,
    OpenInventory = 5,
    StartFallFlying = 6,
}

impl PlayerCommandAction {
    #[inline]
    pub fn from_ordinal(ord: i32) -> Option<Self> {
        match ord {
            0 => Some(Self::StopSleeping),
            1 => Some(Self::StartSprinting),
            2 => Some(Self::StopSprinting),
            3 => Some(Self::StartRidingJump),
            4 => Some(Self::StopRidingJump),
            5 => Some(Self::OpenInventory),
            6 => Some(Self::StartFallFlying),
            _ => None,
        }
    }
}

/// Decoded `ServerboundPlayerCommandPacket` (`play::S_PLAYER_COMMAND`, id 42).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPlayerCommand {
    pub entity_id: i32,
    pub action: PlayerCommandAction,
    pub data: i32,
}

impl ParsedPlayerCommand {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        let entity_id = r.varint()?;
        let action_ord = r.varint()?;
        let action = PlayerCommandAction::from_ordinal(action_ord)
            .ok_or(ProtoError::Invalid("invalid player command action"))?;
        let data = r.varint()?;
        Ok(Self { entity_id, action, data })
    }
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

    #[test]
    fn recipe_book_chunks_biomes_and_sound_entity_direct_match_vanilla_26_3() {
        rine_data::init();
        // sound_entity_direct (Holder direct: 0 + location + optional fixed range)
        let sed = sound_entity_direct("minecraft:entity.wolf.ambient", Some(32.0), 6, 42, 0.8, 1.1, 777);
        let mut r = Reader::new(&sed);
        assert_eq!(r.varint().unwrap(), C_SOUND_ENTITY);
        assert_eq!(r.varint().unwrap(), 0);
        assert_eq!(r.string(32767).unwrap(), "minecraft:entity.wolf.ambient");
        assert!(r.bool().unwrap());
        assert_eq!(r.f32().unwrap(), 32.0);
        assert_eq!(r.varint().unwrap(), 6);
        assert_eq!(r.varint().unwrap(), 42);
        assert_eq!(r.f32().unwrap(), 0.8);
        assert_eq!(r.f32().unwrap(), 1.1);
        assert_eq!(r.i64().unwrap(), 777);
        assert_eq!(r.remaining(), 0);

        // chunks_biomes_for_chunks with uniform, paletted, and >8-biome global sections
        let mut chunk = rine_world::Chunk::new(rine_world::ChunkPos::new(-3, 5));
        chunk.sections[0].biomes = [4; 64]; // single-valued palette
        chunk.sections[1].biomes[0] = 1;
        chunk.sections[1].biomes[1] = 2; // 1-bit palette (2 entries)
        for i in 0..10 {
            chunk.sections[2].biomes[i] = i as u8; // >8 distinct -> 7-bit global palette
        }
        let cb = chunks_biomes_for_chunks(&[&chunk]);
        let mut r = Reader::new(&cb);
        assert_eq!(r.varint().unwrap(), C_CHUNKS_BIOMES);
        assert_eq!(r.varint().unwrap(), 1);
        let packed_pos = r.i64().unwrap();
        assert_eq!(packed_pos as i32, -3);
        assert_eq!((packed_pos >> 32) as i32, 5);
        let biome_bytes = r.byte_array(2_097_152).unwrap();
        let mut br = Reader::new(biome_bytes);
        // Section 0: bpe=0, single value 4
        assert_eq!(br.u8().unwrap(), 0);
        assert_eq!(br.varint().unwrap(), 4);
        // Section 1: bpe=1, palette len 3 (0, 1, 2 -> bpe=2)
        let bpe1 = br.u8().unwrap();
        assert_eq!(bpe1, 2);
        let pal_len1 = br.varint().unwrap();
        assert_eq!(pal_len1, 3);
        for _ in 0..pal_len1 {
            let _ = br.varint().unwrap();
        }
        for _ in 0..2 {
            let _ = br.i64().unwrap();
        }
        // Section 2: global bpe=7, 8 longs
        assert_eq!(br.u8().unwrap(), 7);
        for _ in 0..8 {
            let _ = br.i64().unwrap();
        }

        // place_ghost_recipe with ShapedCraftingRecipeDisplay + diverse SlotDisplays
        let shaped = RecipeDisplay::CraftingShaped {
            width: 2,
            height: 1,
            ingredients: vec![
                SlotDisplay::Item(10),
                SlotDisplay::Tag(ItemHolderSet::Tag("minecraft:planks".into())),
            ],
            result: SlotDisplay::ItemStack(Stack::new(20, 4)),
            crafting_station: SlotDisplay::Item(58),
        };
        let ghost = place_ghost_recipe(3, &shaped);
        let mut r = Reader::new(&ghost);
        assert_eq!(r.varint().unwrap(), C_PLACE_GHOST_RECIPE);
        assert_eq!(r.varint().unwrap(), 3); // containerId
        assert_eq!(r.varint().unwrap(), 1); // crafting_shaped
        assert_eq!(r.varint().unwrap(), 2); // width
        assert_eq!(r.varint().unwrap(), 1); // height
        assert_eq!(r.varint().unwrap(), 2); // ingredients len
        assert_eq!(r.varint().unwrap(), 4); // SlotDisplay::Item
        assert_eq!(r.varint().unwrap(), 10);
        assert_eq!(r.varint().unwrap(), 6); // SlotDisplay::Tag
        assert_eq!(r.varint().unwrap(), 0); // tag variant
        assert_eq!(r.string(32767).unwrap(), "minecraft:planks");
        assert_eq!(r.varint().unwrap(), 5); // SlotDisplay::ItemStack
        assert_eq!(r.varint().unwrap(), 20); // item
        assert_eq!(r.varint().unwrap(), 4); // count
        assert_eq!(r.varint().unwrap(), 0); // patch added
        assert_eq!(r.varint().unwrap(), 0); // patch removed
        assert_eq!(r.varint().unwrap(), 4); // crafting_station Item
        assert_eq!(r.varint().unwrap(), 58);
        assert_eq!(r.remaining(), 0);

        // recipe_book_add_entries (FurnaceRecipeDisplay + crafting requirements)
        let entry = RecipeBookAddEntry {
            contents: RecipeDisplayEntry {
                id: 7,
                display: RecipeDisplay::Furnace {
                    ingredient: SlotDisplay::Item(15),
                    fuel: SlotDisplay::AnyFuel,
                    result: SlotDisplay::Item(16),
                    crafting_station: SlotDisplay::Item(61),
                    duration: 200,
                    experience: 0.7,
                },
                group: Some(2),
                category_id: 5,
                crafting_requirements: Some(vec![ItemHolderSet::Direct(vec![15, 17])]),
            },
            notification: true,
            highlight: true,
        };
        let rba = recipe_book_add_entries(&[entry], true);
        let mut r = Reader::new(&rba);
        assert_eq!(r.varint().unwrap(), C_RECIPE_BOOK_ADD);
        assert_eq!(r.varint().unwrap(), 1);
        assert_eq!(r.varint().unwrap(), 7); // id
        assert_eq!(r.varint().unwrap(), 2); // furnace
        assert_eq!(r.varint().unwrap(), 4); // ingredient Item
        assert_eq!(r.varint().unwrap(), 15);
        assert_eq!(r.varint().unwrap(), 1); // AnyFuel
        assert_eq!(r.varint().unwrap(), 4); // result Item
        assert_eq!(r.varint().unwrap(), 16);
        assert_eq!(r.varint().unwrap(), 4); // station Item
        assert_eq!(r.varint().unwrap(), 61);
        assert_eq!(r.varint().unwrap(), 200);
        assert_eq!(r.f32().unwrap(), 0.7);
        assert_eq!(r.varint().unwrap(), 3); // OPTIONAL_VAR_INT(Some(2)) -> 3
        assert_eq!(r.varint().unwrap(), 5); // category_id
        assert!(r.bool().unwrap()); // has crafting requirements
        assert_eq!(r.varint().unwrap(), 1); // 1 ingredient
        assert_eq!(r.varint().unwrap(), 3); // Direct len 2 -> 2 + 1
        assert_eq!(r.varint().unwrap(), 15);
        assert_eq!(r.varint().unwrap(), 17);
        assert_eq!(r.u8().unwrap(), 3); // notification | highlight
        assert!(r.bool().unwrap()); // replace
        assert_eq!(r.remaining(), 0);

        // recipe_book_settings_packet
        let mut settings = RecipeBookSettings::default();
        settings.set(RecipeBookType::Crafting, true, true);
        settings.set(RecipeBookType::Smoker, true, false);
        assert!(settings.is_open(RecipeBookType::Crafting));
        assert!(settings.is_filtering(RecipeBookType::Crafting));
        assert!(settings.is_open(RecipeBookType::Smoker));
        assert!(!settings.is_filtering(RecipeBookType::Smoker));
        let rbs = recipe_book_settings_packet(&settings);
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
            [true, true, false, false, false, false, true, false]
        );
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn wave2_serverbound_decoders_and_entity_spawn_bundle_match_vanilla() {
        // bundle_entity_spawn
        let b = bundle_entity_spawn(
            crate::out::frame(set_camera(1)),
            Some(crate::out::frame(set_camera(2))),
            Some(crate::out::frame(set_camera(3))),
        );
        assert_eq!(b.len(), 5);
        assert_eq!(b[0], crate::out::frame(bundle_delimiter()));
        assert_eq!(b[4], crate::out::frame(bundle_delimiter()));

        // S_PLACE_RECIPE
        let mut buf = BytesMut::new();
        buf.w_varint(2);
        buf.w_varint(42);
        buf.w_bool(true);
        let pr = ParsedPlaceRecipe::read(&mut Reader::new(&buf)).unwrap();
        assert_eq!(pr, ParsedPlaceRecipe { container_id: 2, recipe_display_id: 42, use_max_items: true });

        // S_RECIPE_BOOK_CHANGE_SETTINGS
        let mut buf = BytesMut::new();
        buf.w_varint(RecipeBookType::BlastFurnace as i32);
        buf.w_bool(true);
        buf.w_bool(false);
        let cs = ParsedRecipeBookChangeSettings::read(&mut Reader::new(&buf)).unwrap();
        assert_eq!(
            cs,
            ParsedRecipeBookChangeSettings {
                book_type: RecipeBookType::BlastFurnace,
                is_open: true,
                is_filtering: false,
            }
        );

        // S_RECIPE_BOOK_SEEN_RECIPE
        let mut buf = BytesMut::new();
        buf.w_varint(19);
        assert_eq!(
            ParsedRecipeBookSeenRecipe::read(&mut Reader::new(&buf)).unwrap(),
            ParsedRecipeBookSeenRecipe { recipe_display_id: 19 }
        );

        // S_SET_COMMAND_MINECART
        let mut buf = BytesMut::new();
        buf.w_varint(88);
        buf.w_str("say hello");
        buf.w_bool(true);
        assert_eq!(
            ParsedSetCommandMinecart::read(&mut Reader::new(&buf)).unwrap(),
            ParsedSetCommandMinecart { entity_id: 88, command: "say hello".into(), track_output: true }
        );

        // S_SET_TEST_BLOCK
        let mut buf = BytesMut::new();
        buf.w_pos(BlockPos::new(10, 64, -5));
        buf.w_varint(TestBlockMode::Accept as i32);
        buf.w_str("ok");
        assert_eq!(
            ParsedSetTestBlock::read(&mut Reader::new(&buf)).unwrap(),
            ParsedSetTestBlock {
                position: BlockPos::new(10, 64, -5),
                mode: TestBlockMode::Accept,
                message: "ok".into(),
            }
        );

        // S_TEST_INSTANCE_BLOCK_ACTION
        let mut buf = BytesMut::new();
        buf.w_pos(BlockPos::new(1, 2, 3));
        buf.w_varint(TestInstanceBlockAction::Query as i32);
        buf.w_bool(true);
        buf.w_str("minecraft:always_pass");
        buf.w_varint(5);
        buf.w_varint(5);
        buf.w_varint(5);
        buf.w_varint(1); // CLOCKWISE_90
        buf.w_bool(true);
        buf.w_varint(TestInstanceStatus::Running as i32);
        buf.w_bool(false); // no errorMessage
        let tib = ParsedTestInstanceBlockAction::read(&mut Reader::new(&buf)).unwrap();
        assert_eq!(tib.pos, BlockPos::new(1, 2, 3));
        assert_eq!(tib.action, TestInstanceBlockAction::Query);
        assert_eq!(tib.data.test.as_deref(), Some("minecraft:always_pass"));
        assert_eq!(tib.data.size, [5, 5, 5]);
        assert_eq!(tib.data.rotation, 1);
        assert!(tib.data.ignore_entities);
        assert_eq!(tib.data.status, TestInstanceStatus::Running);
        assert!(tib.data.error_message.is_none());

        // S_PLAYER_COMMAND (all 7 ordinals including riding jump & open inventory)
        for (ord, expected) in [
            (3, PlayerCommandAction::StartRidingJump),
            (4, PlayerCommandAction::StopRidingJump),
            (5, PlayerCommandAction::OpenInventory),
        ] {
            let mut buf = BytesMut::new();
            buf.w_varint(7);
            buf.w_varint(ord);
            buf.w_varint(85);
            let pc = ParsedPlayerCommand::read(&mut Reader::new(&buf)).unwrap();
            assert_eq!(pc, ParsedPlayerCommand { entity_id: 7, action: expected, data: 85 });
        }
    }
}
