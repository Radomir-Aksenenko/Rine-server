//! Vanilla 26.3 `BeaconBlock`, `BeaconBlockEntity`, `BeaconMenu`, and
//! `ServerboundSetBeaconPacket` mechanics.
//!
//! All block/item classification (beacon states, `BlockTags.BEACON_BASE_BLOCKS`,
//! `BeaconBeamBlock` stained glass / panes, sky-blocking opacity, and
//! `ItemTags.BEACON_PAYMENT_ITEMS`) is compiled once into flat O(1) lookup tables.
//! `Beacon::server_tick` performs zero heap allocations and zero string comparisons.

use crate::components::potion::{
    self, EFF_HASTE, EFF_JUMP_BOOST, EFF_REGENERATION, EFF_RESISTANCE, EFF_SPEED, EFF_STRENGTH,
};
use crate::game::blockent;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

/// `BeaconBlockEntity.MAX_LEVELS` / `LEVELS_NEEDED_FOR_SECONDARY`.
pub const MAX_LEVELS: i32 = 4;
pub const LEVELS_NEEDED_FOR_SECONDARY: i32 = 4;
/// `BeaconBlockEntity.BLOCKS_CHECK_PER_TICK`.
const BLOCKS_CHECK_PER_TICK: i32 = 10;
/// `BeaconMenu.DATA_COUNT`.
pub const DATA_COUNT: usize = 3;

struct BeaconLut {
    is_beacon_state: Vec<bool>,
    is_base_block_state: Vec<bool>,
    is_beam_block_state: Vec<bool>,
    blocks_beam_state: Vec<bool>,
    is_payment_item: Vec<bool>,
}

static LUT: OnceLock<BeaconLut> = OnceLock::new();

fn lut() -> &'static BeaconLut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let n_blocks = b.blocks.len();
        let n_states = b.states.len();

        let mut is_base_block = vec![false; n_blocks];
        if let Some(names) = d
            .registries
            .tags
            .get("minecraft:block")
            .and_then(|t| t.get("minecraft:beacon_base_blocks"))
        {
            for name in names {
                if let Some(bi) = b.block(name) {
                    is_base_block[bi.id as usize] = true;
                }
            }
        }

        let beacon_block_id = b.block("minecraft:beacon").map_or(u16::MAX, |bi| bi.id as u16);
        let bedrock_block_id = b.block("minecraft:bedrock").map_or(u16::MAX, |bi| bi.id as u16);

        let mut is_beam_block = vec![false; n_blocks];
        for (i, bi) in b.blocks.iter().enumerate() {
            let short = bi.name.strip_prefix("minecraft:").unwrap_or(bi.name.as_str());
            // Vanilla `BeaconBeamBlock` implementors: `BeaconBlock`, `StainedGlassBlock`, `StainedGlassPaneBlock`.
            if short == "beacon"
                || short.ends_with("_stained_glass")
                || short.ends_with("_stained_glass_pane")
            {
                is_beam_block[i] = true;
            }
        }

        let mut is_beacon_state = vec![false; n_states];
        let mut is_base_block_state = vec![false; n_states];
        let mut is_beam_block_state = vec![false; n_states];
        let mut blocks_beam_state = vec![false; n_states];
        for s in 0..n_states {
            let st = b.state(s as u16);
            let bid = st.block;
            is_beacon_state[s] = bid == beacon_block_id;
            is_base_block_state[s] = is_base_block.get(bid as usize).copied().unwrap_or(false);
            let beam = is_beam_block.get(bid as usize).copied().unwrap_or(false);
            is_beam_block_state[s] = beam;
            // `BeaconBlockEntity.tick`: `state.getLightDampening() >= 15 && !state.is(Blocks.BEDROCK)`
            blocks_beam_state[s] = !beam && st.light_block >= 15 && bid != bedrock_block_id;
        }

        let n_items = d.items.items.len();
        let mut is_payment_item = vec![false; n_items];
        if let Some(names) = d
            .registries
            .tags
            .get("minecraft:item")
            .and_then(|t| t.get("minecraft:beacon_payment_items"))
        {
            for name in names {
                let short = name.strip_prefix("minecraft:").unwrap_or(name.as_str());
                if let Some(id) = crate::game::items::id(short) {
                    if (id as usize) < n_items {
                        is_payment_item[id as usize] = true;
                    }
                }
            }
        }

        BeaconLut {
            is_beacon_state,
            is_base_block_state,
            is_beam_block_state,
            blocks_beam_state,
            is_payment_item,
        }
    })
}

/// True when `state` is `minecraft:beacon`.
#[inline]
pub fn is_beacon_state(state: u16) -> bool {
    lut().is_beacon_state.get(state as usize).copied().unwrap_or(false)
}

/// True when `state` is in `BlockTags.BEACON_BASE_BLOCKS`.
#[inline]
pub fn is_base_block_state(state: u16) -> bool {
    lut().is_base_block_state.get(state as usize).copied().unwrap_or(false)
}

/// True when `state` implements `BeaconBeamBlock` (beacon, stained glass, stained glass pane).
#[inline]
pub fn is_beam_block_state(state: u16) -> bool {
    lut().is_beam_block_state.get(state as usize).copied().unwrap_or(false)
}

/// True when `state` blocks the beacon beam (`light_dampening >= 15 && !bedrock`).
#[inline]
pub fn blocks_beam_state(state: u16) -> bool {
    lut().blocks_beam_state.get(state as usize).copied().unwrap_or(false)
}

/// True when `item` is in `ItemTags.BEACON_PAYMENT_ITEMS`.
#[inline]
pub fn is_payment_item(item: u32) -> bool {
    lut().is_payment_item.get(item as usize).copied().unwrap_or(false)
}

/// `BeaconBlockEntity.getRequiredLevelsFor`: tier 1..=4, 0 for `None`, `i32::MAX` for invalid effects.
#[inline]
pub const fn required_levels(effect: Option<u8>) -> i32 {
    match effect {
        None => 0,
        Some(EFF_SPEED | EFF_HASTE) => 1,
        Some(EFF_RESISTANCE | EFF_JUMP_BOOST) => 2,
        Some(EFF_STRENGTH) => 3,
        Some(EFF_REGENERATION) => 4,
        Some(_) => i32::MAX,
    }
}

/// `BeaconBlockEntity.filterEffect`: retains only effects in `VALID_EFFECTS`.
#[inline]
pub const fn filter_effect(effect: Option<u8>) -> Option<u8> {
    match effect {
        Some(id) if required_levels(Some(id)) <= MAX_LEVELS => Some(id),
        _ => None,
    }
}

/// `BeaconBlockEntity.validateEffects(primary, secondary, levels)`.
#[inline]
pub const fn validate_effects(primary: Option<u8>, secondary: Option<u8>, levels: i32) -> bool {
    if secondary.is_some() && levels < LEVELS_NEEDED_FOR_SECONDARY {
        return false;
    }
    let primary_level = required_levels(primary);
    let secondary_level = required_levels(secondary);
    let same = match (primary, secondary) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    };
    primary_level <= levels
        && secondary_level <= levels
        && primary_level < LEVELS_NEEDED_FOR_SECONDARY
        && (secondary_level == 0 || secondary_level >= LEVELS_NEEDED_FOR_SECONDARY || same)
}

/// `BeaconMenu.encodeEffect`: `0` for none, `registry_id + 1` for an effect.
#[inline]
pub const fn encode_effect(effect: Option<u8>) -> i32 {
    match effect {
        None => 0,
        Some(id) => id as i32 + 1,
    }
}

/// `BeaconMenu.decodeEffect`: `0` -> `None`, `id > 0` -> `Some((id - 1) as u8)` if valid registry id.
#[inline]
pub const fn decode_effect(val: i32) -> Option<u8> {
    if val <= 0 {
        None
    } else {
        let idx = val - 1;
        if (idx as usize) < potion::MOB_EFFECTS.len() {
            Some(idx as u8)
        } else {
            None
        }
    }
}

/// `BeaconBlockEntity.applyEffects` duration formula: `(9 + levels * 2) * 20` ticks.
#[inline]
pub const fn effect_duration_ticks(levels: i32) -> i32 {
    (9 + levels * 2) * 20
}

/// `BeaconBlockEntity.applyEffects` range formula: `levels * 10 + 10` blocks.
#[inline]
pub const fn effect_range(levels: i32) -> f64 {
    (levels * 10 + 10) as f64
}

/// `BeaconBlockEntity.applyEffects` primary amplifier (`1` when level 4 and primary == secondary).
#[inline]
pub const fn primary_amplifier(levels: i32, primary: Option<u8>, secondary: Option<u8>) -> i32 {
    match (primary, secondary) {
        (Some(p), Some(s)) if levels >= LEVELS_NEEDED_FOR_SECONDARY && p == s => 1,
        _ => 0,
    }
}

/// `BeaconBlockEntity.applyEffects` secondary effect check.
#[inline]
pub const fn has_secondary_effect(levels: i32, primary: Option<u8>, secondary: Option<u8>) -> bool {
    match (primary, secondary) {
        (Some(p), Some(s)) => levels >= LEVELS_NEEDED_FOR_SECONDARY && p != s,
        _ => false,
    }
}

/// `BeaconBlockEntity.updateBase`: counts complete pyramid layers 1..=4 beneath `(x, y, z)`.
pub fn update_base(
    pos: BlockPos,
    min_y: i32,
    mut get_block: impl FnMut(i32, i32, i32) -> u16,
) -> i32 {
    let mut levels = 0;
    for step in 1..=MAX_LEVELS {
        let ly = pos.y - step;
        if ly < min_y {
            break;
        }
        let mut ok = true;
        'layer: for lx in (pos.x - step)..=(pos.x + step) {
            for lz in (pos.z - step)..=(pos.z + step) {
                if !is_base_block_state(get_block(lx, ly, lz)) {
                    ok = false;
                    break 'layer;
                }
            }
        }
        if !ok {
            break;
        }
        levels = step;
    }
    levels
}

/// Compact per-tick side effects returned by `Beacon::server_tick` (zero allocations).
#[derive(Clone, Copy, Debug, Default)]
pub struct BeaconTickOut {
    pub apply_effects: bool,
    pub play_ambient: bool,
    pub activated: bool,
    pub deactivated: bool,
    pub changed: bool,
    /// True when `C_BLOCK_ENTITY_DATA` should be broadcast to chunk viewers (levels or powers changed).
    pub sync_block_entity: bool,
    pub levels: i32,
    pub primary: Option<u8>,
    pub secondary: Option<u8>,
}

/// Changed `C_CONTAINER_SET_DATA` slots for open `BeaconMenu` viewers.
#[derive(Clone, Copy, Debug)]
pub struct ViewerDiff {
    pub data: [(i32, i32); DATA_COUNT],
    pub len: u8,
}

/// Live `BeaconBlockEntity` state (zero heap allocations).
#[derive(Clone, Debug)]
pub struct Beacon {
    levels: i32,
    last_check_y: i32,
    beam_clear: bool,
    checking_beam_clear: bool,
    primary_power: Option<u8>,
    secondary_power: Option<u8>,
    synced_levels: i32,
    synced_primary: Option<u8>,
    synced_secondary: Option<u8>,
    be_data_dirty: bool,
}

impl Default for Beacon {
    fn default() -> Self {
        Self::new()
    }
}

impl Beacon {
    #[inline]
    pub const fn new() -> Self {
        Self {
            levels: 0,
            last_check_y: i32::MIN,
            beam_clear: false,
            checking_beam_clear: false,
            primary_power: None,
            secondary_power: None,
            synced_levels: 0,
            synced_primary: None,
            synced_secondary: None,
            be_data_dirty: false,
        }
    }

    #[inline]
    pub const fn levels(&self) -> i32 {
        self.levels
    }

    #[inline]
    pub const fn beam_clear(&self) -> bool {
        self.beam_clear
    }

    #[inline]
    pub const fn primary_power(&self) -> Option<u8> {
        self.primary_power
    }

    #[inline]
    pub const fn secondary_power(&self) -> Option<u8> {
        self.secondary_power
    }

    /// `BeaconBlockEntity.dataAccess` values `[levels, encoded_primary, encoded_secondary]`.
    #[inline]
    pub const fn data_values(&self) -> [i32; DATA_COUNT] {
        [
            self.levels,
            encode_effect(self.primary_power),
            encode_effect(self.secondary_power),
        ]
    }

    /// Applies validated primary/secondary powers (`BeaconBlockEntity.dataAccess.set(1/2)`).
    /// Returns `true` when `SoundEvents.BEACON_POWER_SELECT` should be played (`!beamSections.isEmpty()`).
    pub fn set_effects(&mut self, primary: Option<u8>, secondary: Option<u8>) -> bool {
        let play_select = self.beam_clear;
        let next_primary = filter_effect(primary);
        let next_secondary = filter_effect(secondary);
        if next_primary != self.primary_power || next_secondary != self.secondary_power {
            self.be_data_dirty = true;
        }
        self.primary_power = next_primary;
        self.secondary_power = next_secondary;
        play_select
    }

    /// Returns and clears the dirty flag indicating `C_BLOCK_ENTITY_DATA` should be broadcast.
    #[inline]
    pub fn take_be_data_dirty(&mut self) -> bool {
        std::mem::replace(&mut self.be_data_dirty, false)
    }

    /// Encodes `BeaconBlockEntity.getUpdateTag()` (`primary_effect`, `secondary_effect`, `Levels`).
    pub fn to_update_nbt(&self) -> Tag {
        let mut tag = Tag::compound();
        self.write_nbt(&mut tag);
        tag
    }

    /// Encodes `BeaconBlockEntity.getUpdatePacket()` (`C_BLOCK_ENTITY_DATA`).
    pub fn update_packet(&self, pos: BlockPos) -> Option<bytes::BytesMut> {
        let bid = rine_data::get().blocks.block("minecraft:beacon")?.id;
        let tid = blockent::type_of_block(bid)?;
        let tag = self.to_update_nbt();
        Some(crate::out::block_entity_data(pos, tid, &tag))
    }

    /// Returns any `ContainerData` slots that changed since the last sync.
    pub fn take_viewer_diff(&mut self) -> Option<ViewerDiff> {
        let mut data = [(0i32, 0i32); DATA_COUNT];
        let mut len = 0u8;
        if self.levels != self.synced_levels {
            data[len as usize] = (0, self.levels);
            len += 1;
            self.synced_levels = self.levels;
        }
        if self.primary_power != self.synced_primary {
            data[len as usize] = (1, encode_effect(self.primary_power));
            len += 1;
            self.synced_primary = self.primary_power;
        }
        if self.secondary_power != self.synced_secondary {
            data[len as usize] = (2, encode_effect(self.secondary_power));
            len += 1;
            self.synced_secondary = self.secondary_power;
        }
        (len > 0).then_some(ViewerDiff { data, len })
    }

    /// `BeaconBlockEntity.tick` server-side logic with exact vanilla timing and edge cases.
    pub fn server_tick(
        &mut self,
        pos: BlockPos,
        game_time: u64,
        min_y: i32,
        world_surface_y: i32,
        mut get_block: impl FnMut(i32, i32, i32) -> u16,
    ) -> BeaconTickOut {
        let mut out = BeaconTickOut::default();
        if self.last_check_y == i32::MIN {
            self.last_check_y = min_y - 1;
        }

        let mut check_y = if self.last_check_y < pos.y {
            self.checking_beam_clear = false;
            self.last_check_y = pos.y - 1;
            pos.y
        } else {
            self.last_check_y + 1
        };

        for _ in 0..BLOCKS_CHECK_PER_TICK {
            if check_y > world_surface_y {
                break;
            }
            let st = get_block(pos.x, check_y, pos.z);
            if is_beam_block_state(st) {
                self.checking_beam_clear = true;
            } else if !self.checking_beam_clear || blocks_beam_state(st) {
                self.checking_beam_clear = false;
                self.last_check_y = world_surface_y;
                break;
            }
            check_y += 1;
            self.last_check_y += 1;
        }

        let previous_levels = self.levels;
        if game_time.is_multiple_of(80) {
            if self.beam_clear {
                self.levels = update_base(pos, min_y, &mut get_block);
            }
            if self.levels > 0 && self.beam_clear {
                out.apply_effects = self.primary_power.is_some();
                out.play_ambient = true;
            }
        }

        if self.last_check_y >= world_surface_y {
            self.last_check_y = min_y - 1;
            let was_active = previous_levels > 0;
            self.beam_clear = self.checking_beam_clear;
            let is_active = self.levels > 0;
            if !was_active && is_active {
                out.activated = true;
            } else if was_active && !is_active {
                out.deactivated = true;
            }
        }

        out.changed = self.levels != previous_levels;
        out.sync_block_entity = out.changed || self.take_be_data_dirty();
        out.levels = self.levels;
        out.primary = self.primary_power;
        out.secondary = self.secondary_power;
        out
    }

    /// `BeaconBlockEntity.loadAdditional`: vanilla filters effects against `VALID_EFFECTS`
    /// and does not restore `Levels` (recomputed on the next 80-tick boundary).
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let mut b = Self::new();
        let Some(t) = nbt else { return b };
        b.primary_power = load_effect_tag(t, "primary_effect");
        b.secondary_power = load_effect_tag(t, "secondary_effect");
        b.synced_primary = b.primary_power;
        b.synced_secondary = b.secondary_power;
        b
    }

    /// `BeaconBlockEntity.saveAdditional`: writes `primary_effect`, `secondary_effect`, and `Levels`.
    pub fn write_nbt(&self, t: &mut Tag) {
        if let Some(id) = self.primary_power.and_then(|i| potion::MOB_EFFECTS.get(i as usize)) {
            blockent::put(t, "primary_effect", Tag::String(id.id.to_string()));
        } else if let Tag::Compound(fields) = t {
            fields.retain(|(k, _)| k != "primary_effect");
        }
        if let Some(id) = self.secondary_power.and_then(|i| potion::MOB_EFFECTS.get(i as usize)) {
            blockent::put(t, "secondary_effect", Tag::String(id.id.to_string()));
        } else if let Tag::Compound(fields) = t {
            fields.retain(|(k, _)| k != "secondary_effect");
        }
        blockent::put(t, "Levels", Tag::Int(self.levels));
    }
}

fn load_effect_tag(t: &Tag, key: &str) -> Option<u8> {
    let Tag::String(s) = t.get(key)? else { return None };
    let id = potion::effect_id_from_str(s)?;
    filter_effect(Some(id))
}

/// Persists `beacon` into chunk BE NBT and broadcasts `C_BLOCK_ENTITY_DATA` to chunk viewers
/// (`BeaconBlockEntity.getUpdatePacket()` / `setChanged()`).
pub fn broadcast_block_entity_data(
    g: &mut crate::game::Game,
    dim: rine_world::DimensionId,
    pos: BlockPos,
    beacon: &Beacon,
) {
    let Some(bid) = rine_data::get().blocks.block("minecraft:beacon").map(|b| b.id) else { return };
    let Some(tid) = blockent::type_of_block(bid) else { return };
    let cp = rine_world::ChunkPos::new(pos.x >> 4, pos.z >> 4);
    let nbt = if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        let mut tag = blockent::find(&slot.chunk, pos)
            .and_then(|be| be.nbt.clone())
            .unwrap_or_else(Tag::compound);
        beacon.write_nbt(&mut tag);
        blockent::upsert_be(&mut slot.chunk, pos, tid, Some(tag.clone()));
        tag
    } else {
        beacon.to_update_nbt()
    };
    let pkt = crate::out::frame(crate::out::block_entity_data(pos, tid, &nbt));
    g.send_chunk_viewers_dim(dim, cp, &pkt);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::potion::{EFF_POISON, EFF_SLOWNESS};

    #[test]
    fn validate_effects_matches_vanilla_tiers() {
        // Level 0: only (None, None) is valid
        assert!(validate_effects(None, None, 0));
        assert!(!validate_effects(Some(EFF_SPEED), None, 0));
        assert!(!validate_effects(None, Some(EFF_REGENERATION), 0));

        // Level 1: Speed or Haste only, no secondary
        assert!(validate_effects(Some(EFF_SPEED), None, 1));
        assert!(validate_effects(Some(EFF_HASTE), None, 1));
        assert!(!validate_effects(Some(EFF_RESISTANCE), None, 1));
        assert!(!validate_effects(Some(EFF_SPEED), Some(EFF_SPEED), 1));

        // Level 2: adds Resistance and Jump Boost
        assert!(validate_effects(Some(EFF_RESISTANCE), None, 2));
        assert!(validate_effects(Some(EFF_JUMP_BOOST), None, 2));
        assert!(!validate_effects(Some(EFF_STRENGTH), None, 2));

        // Level 3: adds Strength, still no Regeneration or secondary
        assert!(validate_effects(Some(EFF_STRENGTH), None, 3));
        assert!(!validate_effects(Some(EFF_REGENERATION), None, 3));
        assert!(!validate_effects(Some(EFF_STRENGTH), Some(EFF_STRENGTH), 3));

        // Level 4: primary cannot be Regeneration; secondary can be Regeneration or equal to primary
        assert!(!validate_effects(Some(EFF_REGENERATION), None, 4));
        assert!(validate_effects(None, Some(EFF_REGENERATION), 4));
        assert!(validate_effects(Some(EFF_SPEED), Some(EFF_REGENERATION), 4));
        assert!(validate_effects(Some(EFF_SPEED), Some(EFF_SPEED), 4));
        assert!(!validate_effects(Some(EFF_SPEED), Some(EFF_HASTE), 4));

        // Non-beacon effects rejected
        assert!(!validate_effects(Some(EFF_POISON), None, 4));
        assert!(!validate_effects(Some(EFF_SPEED), Some(EFF_SLOWNESS), 4));
    }

    #[test]
    fn encode_decode_effect_roundtrip() {
        assert_eq!(encode_effect(None), 0);
        assert_eq!(decode_effect(0), None);
        assert_eq!(encode_effect(Some(EFF_SPEED)), 1);
        assert_eq!(decode_effect(1), Some(EFF_SPEED));
        assert_eq!(encode_effect(Some(EFF_REGENERATION)), 10);
        assert_eq!(decode_effect(10), Some(EFF_REGENERATION));
    }

    #[test]
    fn nbt_roundtrip_filters_invalid_effects() {
        let mut b = Beacon::new();
        b.set_effects(Some(EFF_HASTE), Some(EFF_REGENERATION));
        let mut tag = Tag::compound();
        b.write_nbt(&mut tag);
        assert_eq!(tag.get("primary_effect"), Some(&Tag::String("minecraft:haste".into())));
        assert_eq!(tag.get("secondary_effect"), Some(&Tag::String("minecraft:regeneration".into())));
        assert_eq!(tag.get("Levels"), Some(&Tag::Int(0)));

        let loaded = Beacon::from_nbt(Some(&tag));
        assert_eq!(loaded.primary_power(), Some(EFF_HASTE));
        assert_eq!(loaded.secondary_power(), Some(EFF_REGENERATION));

        // Vanilla loadEffect filters non-beacon effects to None
        let bad = Tag::compound()
            .with("primary_effect", Tag::String("minecraft:poison".into()))
            .with("secondary_effect", Tag::String("minecraft:speed".into()));
        let loaded_bad = Beacon::from_nbt(Some(&bad));
        assert_eq!(loaded_bad.primary_power(), None);
        assert_eq!(loaded_bad.secondary_power(), Some(EFF_SPEED));
    }

    #[test]
    fn pyramid_levels_and_sky_beam_check() {
        rine_data::init();
        let d = &rine_data::get().blocks;
        let air = d.default_state("minecraft:air");
        let beacon_st = d.default_state("minecraft:beacon");
        let iron_st = d.default_state("minecraft:iron_block");
        let stone_st = d.default_state("minecraft:stone");
        let bedrock_st = d.default_state("minecraft:bedrock");
        let glass_st = d.default_state("minecraft:red_stained_glass");

        let pos = BlockPos::new(0, 64, 0);
        // Full 4-level pyramid (iron blocks on layers y=63..=60)
        let get_pyramid = |x: i32, y: i32, z: i32| -> u16 {
            if x == 0 && y == 64 && z == 0 {
                return beacon_st;
            }
            if x == 0 && y == 65 && z == 0 {
                return glass_st; // stained glass passes beam
            }
            if x == 0 && y == 66 && z == 0 {
                return bedrock_st; // bedrock passes beam (Nether roof!)
            }
            let dy = 64 - y;
            if (1..=4).contains(&dy) && x.abs() <= dy && z.abs() <= dy {
                return iron_st;
            }
            air
        };

        assert_eq!(update_base(pos, -64, get_pyramid), 4);

        let mut b = Beacon::new();
        b.set_effects(Some(EFF_SPEED), Some(EFF_SPEED));
        // Tick 1: scans y=64..=66, finishes scan -> beam_clear becomes true
        let o1 = b.server_tick(pos, 1, -64, 66, get_pyramid);
        assert!(b.beam_clear());
        assert!(!o1.activated);
        // Tick 80: computes levels=4, activates, applies effects, plays ambient
        let o80 = b.server_tick(pos, 80, -64, 66, get_pyramid);
        assert_eq!(b.levels(), 4);
        assert!(o80.activated);
        assert!(o80.apply_effects);
        assert!(o80.play_ambient);
        assert_eq!(effect_duration_ticks(4), 340);
        assert_eq!(effect_range(4), 50.0);
        assert_eq!(primary_amplifier(4, Some(EFF_SPEED), Some(EFF_SPEED)), 1);

        // Blocking sky with stone clears beam_clear
        let get_blocked = |x: i32, y: i32, z: i32| -> u16 {
            if x == 0 && y == 65 && z == 0 {
                return stone_st;
            }
            get_pyramid(x, y, z)
        };
        let _ = b.server_tick(pos, 81, -64, 66, get_blocked);
        assert!(!b.beam_clear());
        let o160 = b.server_tick(pos, 160, -64, 66, get_blocked);
        assert!(!o160.apply_effects);
        assert!(!o160.play_ambient);
    }

    #[test]
    fn set_effects_marks_dirty_and_broadcasts_block_entity_data() {
        rine_data::init();
        let mut b = Beacon::new();
        assert!(!b.take_be_data_dirty());
        b.set_effects(Some(EFF_SPEED), Some(EFF_REGENERATION));
        assert!(b.take_be_data_dirty());
        assert!(!b.take_be_data_dirty());
        // Setting identical effects does not re-dirty
        b.set_effects(Some(EFF_SPEED), Some(EFF_REGENERATION));
        assert!(!b.take_be_data_dirty());
        // Changing effect triggers sync_block_entity on server_tick and builds C_BLOCK_ENTITY_DATA
        b.set_effects(Some(EFF_HASTE), Some(EFF_REGENERATION));
        let pos = BlockPos::new(0, 64, 0);
        let pkt = b.update_packet(pos).expect("beacon update packet");
        assert!(!pkt.is_empty());
        let tick_out = b.server_tick(pos, 1, -64, 65, |_, _, _| 0);
        assert!(tick_out.sync_block_entity);

        // broadcast_block_entity_data persists NBT to chunk BE
        let mut g = crate::game::redstone::game_tests::setup("beacon_be_sync");
        let bpos = crate::game::redstone::game_tests::origin(&g).offset(2, 1, 2);
        g.world.set_block(bpos, rine_data::get().blocks.default_state("minecraft:beacon"));
        broadcast_block_entity_data(&mut g, rine_world::DimensionId::Overworld, bpos, &b);
        let cp = rine_world::ChunkPos::new(bpos.x >> 4, bpos.z >> 4);
        let ch = &g.world.chunks.get(&cp).unwrap().chunk;
        let be = blockent::find(ch, bpos).expect("beacon BE persisted");
        assert_eq!(be.nbt.as_ref().and_then(|t| t.get_str("primary_effect")), Some("minecraft:haste"));
    }
}
