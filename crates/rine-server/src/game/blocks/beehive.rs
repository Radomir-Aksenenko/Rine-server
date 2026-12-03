//! Vanilla `BeehiveBlock` & `BeehiveBlockEntity` (`Paper-26.3`).
//!
//! Pure domain logic: `bees` occupant list NBT codec (`entity_data`, `ticks_in_hive`,
//! `min_ticks_in_hive`), `honey_level` (0..=5), `CampfireBlock.isSmokeyPos` sedation check,
//! fire emergency check, daytime/weather exit gating, natural tree `bee_nest` population
//! (`BeehiveDecorator`: 2-3 bees), and sparse hive tracking.

use super::props::{geti, seti, Pr};
use super::{block_id, block_of, default_state, is_air, item_id, Rng};
use crate::game::redstone::data::{self, step};
use ahash::AHashSet;
use rine_data::blocks::flag;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::DimensionId;
use std::sync::OnceLock;

pub const MAX_OCCUPANTS: usize = 3;
pub const MAX_HONEY_LEVEL: i32 = 5;
pub const MIN_OCCUPATION_TICKS_NECTAR: i32 = 2400;
pub const MIN_OCCUPATION_TICKS_NECTARLESS: i32 = 600;

pub const SOUND_ENTER: &str = "minecraft:block.beehive.enter";
pub const SOUND_EXIT: &str = "minecraft:block.beehive.exit";
pub const SOUND_WORK: &str = "minecraft:block.beehive.work";
pub const SOUND_SHEAR: &str = "minecraft:block.beehive.shear";
pub const SOUND_DRIP: &str = "minecraft:block.beehive.drip";
pub const SOUND_BOTTLE_FILL: &str = "minecraft:item.bottle.fill";

struct T {
    beehive: u16,
    bee_nest: u16,
    fire: u16,
    soul_fire: u16,
    shears: u32,
    glass_bottle: u32,
    honeycomb: u32,
    honey_bottle: u32,
    bee_nest_default: u16,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| T {
        beehive: block_id("beehive"),
        bee_nest: block_id("bee_nest"),
        fire: block_id("fire"),
        soul_fire: block_id("soul_fire"),
        shears: item_id("shears"),
        glass_bottle: item_id("glass_bottle"),
        honeycomb: item_id("honeycomb"),
        honey_bottle: item_id("honey_bottle"),
        bee_nest_default: default_state("bee_nest"),
    })
}

#[inline]
pub fn is_beehive(st: u16) -> bool {
    let b = block_of(st);
    let t = t();
    b == t.beehive || b == t.bee_nest
}

#[inline]
pub fn is_bee_nest(st: u16) -> bool {
    block_of(st) == t().bee_nest
}

#[inline]
pub fn is_shears(item: u32) -> bool {
    item != 0 && item == t().shears
}

#[inline]
pub fn is_glass_bottle(item: u32) -> bool {
    item != 0 && item == t().glass_bottle
}

#[inline]
pub fn honeycomb_item() -> u32 {
    t().honeycomb
}

#[inline]
pub fn honey_bottle_item() -> u32 {
    t().honey_bottle
}

#[inline]
pub fn honey_level(st: u16) -> i32 {
    geti(st, Pr::HoneyLevel)
}

#[inline]
pub fn with_honey_level(st: u16, lvl: i32) -> u16 {
    seti(st, Pr::HoneyLevel, lvl.clamp(0, MAX_HONEY_LEVEL))
}

#[inline]
pub fn facing_dir(st: u16) -> u8 {
    data::get(st, data::P::Facing)
}

/// Vanilla `BeehiveBlockEntity.Occupant`.
#[derive(Clone, Debug, PartialEq)]
pub struct BeeOccupant {
    pub entity_data: Tag,
    pub ticks_in_hive: i32,
    pub min_ticks_in_hive: i32,
}

impl BeeOccupant {
    /// Vanilla `Occupant.create(ticksInHive)`.
    pub fn create(ticks_in_hive: i32) -> Self {
        let mut ed = Tag::compound();
        if let Tag::Compound(ref mut m) = ed {
            m.push(("id".into(), Tag::String("minecraft:bee".into())));
        }
        Self { entity_data: ed, ticks_in_hive, min_ticks_in_hive: MIN_OCCUPATION_TICKS_NECTARLESS }
    }

    /// Create an occupant with explicit nectar state (2400 ticks when carrying pollen, 600 otherwise).
    pub fn with_nectar(has_nectar: bool, ticks_in_hive: i32) -> Self {
        let mut ed = Tag::compound();
        if let Tag::Compound(ref mut m) = ed {
            m.push(("id".into(), Tag::String("minecraft:bee".into())));
            if has_nectar {
                m.push(("HasNectar".into(), Tag::Byte(1)));
            }
        }
        Self {
            entity_data: ed,
            ticks_in_hive,
            min_ticks_in_hive: if has_nectar { MIN_OCCUPATION_TICKS_NECTAR } else { MIN_OCCUPATION_TICKS_NECTARLESS },
        }
    }

    #[inline]
    pub fn has_nectar(&self) -> bool {
        self.entity_data.get_bool_or("HasNectar", false)
    }

    pub fn to_nbt(&self) -> Tag {
        Tag::compound()
            .with("entity_data", self.entity_data.clone())
            .with("ticks_in_hive", Tag::Int(self.ticks_in_hive))
            .with("min_ticks_in_hive", Tag::Int(self.min_ticks_in_hive))
    }

    pub fn from_nbt(tag: &Tag) -> Option<Self> {
        let ed = tag.get("entity_data").cloned().unwrap_or_else(|| {
            Tag::compound().with("id", Tag::String("minecraft:bee".into()))
        });
        let ticks_in_hive = tag.get_int_or("ticks_in_hive", 0);
        let min_ticks_in_hive = tag.get_int_or("min_ticks_in_hive", MIN_OCCUPATION_TICKS_NECTARLESS);
        Some(Self { entity_data: ed, ticks_in_hive, min_ticks_in_hive })
    }
}

/// Deserialized `BeehiveBlockEntity` state (`bees` list + optional `flower_pos`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BeehiveData {
    pub bees: Vec<BeeOccupant>,
    pub flower_pos: Option<BlockPos>,
}

impl BeehiveData {
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let mut out = Self::default();
        let Some(tag) = nbt else { return out };
        if let Some(Tag::List(list)) = tag.get("bees") {
            for entry in list {
                if let Some(occ) = BeeOccupant::from_nbt(entry) {
                    out.bees.push(occ);
                }
            }
        }
        if let Some(Tag::IntArray(arr)) = tag.get("flower_pos") {
            if arr.len() == 3 {
                out.flower_pos = Some(BlockPos::new(arr[0], arr[1], arr[2]));
            }
        }
        out
    }

    pub fn write_nbt(&self, tag: &mut Tag) {
        let list: Vec<Tag> = self.bees.iter().map(BeeOccupant::to_nbt).collect();
        crate::game::blockent::put(tag, "bees", Tag::List(list));
        if let Some(fp) = self.flower_pos {
            crate::game::blockent::put(tag, "flower_pos", Tag::IntArray(vec![fp.x, fp.y, fp.z]));
        } else {
            crate::game::blockent::remove_key(tag, "flower_pos");
        }
    }

    pub fn from_bees_list(tag: &Tag) -> Self {
        let mut out = Self::default();
        if let Tag::List(list) = tag {
            for entry in list {
                if let Some(occ) = BeeOccupant::from_nbt(entry) {
                    out.bees.push(occ);
                }
            }
        }
        out
    }

    pub fn bees_tag(&self) -> Tag {
        Tag::List(self.bees.iter().map(BeeOccupant::to_nbt).collect())
    }

    #[inline]
    pub fn is_full(&self) -> bool {
        self.bees.len() >= MAX_OCCUPANTS
    }

    /// Vanilla `BeehiveDecorator`: populate 2..=3 bees with random `ticks_in_hive` in `0..599`.
    pub fn populate_natural(rng: &mut Rng) -> Self {
        let count = 2 + rng.next_int(2) as usize;
        let mut bees = Vec::with_capacity(count);
        for _ in 0..count {
            bees.push(BeeOccupant::create(rng.next_int(599)));
        }
        Self { bees, flower_pos: None }
    }
}

/// Vanilla `CampfireBlock.isSmokeyPos`: lit campfire within 5 blocks below without solid obstruction.
pub fn is_sedated<F: Fn(BlockPos) -> u16>(get: F, pos: BlockPos) -> bool {
    let blocks = &rine_data::get().blocks;
    for dy in 1..=5 {
        let p = pos.offset(0, -dy, 0);
        let st = get(p);
        if super::campfire::is_campfire_state(st) && super::campfire::is_lit_state(st) {
            return true;
        }
        if !is_air(st) && !blocks.has(st, flag::NO_COLLISION) {
            let name = blocks.block_of(st).name.as_str();
            let short = name.strip_prefix("minecraft:").unwrap_or(name);
            let allows_smoke = short.ends_with("_carpet")
                || short.ends_with("_trapdoor")
                || short == "moss_carpet"
                || short == "pale_moss_carpet"
                || short == "iron_bars"
                || short == "copper_bars";
            if !allows_smoke {
                return false;
            }
        }
    }
    false
}

/// Vanilla `BeehiveBlockEntity.isFireNearby`: any fire block in the 3x3x3 cube around `pos`.
pub fn is_fire_nearby<F: Fn(BlockPos) -> u16>(get: F, pos: BlockPos) -> bool {
    let t = t();
    for dy in -1..=1 {
        for dz in -1..=1 {
            for dx in -1..=1 {
                let b = block_of(get(pos.offset(dx, dy, dz)));
                if b == t.fire || b == t.soul_fire {
                    return true;
                }
            }
        }
    }
    false
}

/// Vanilla 26.3 `EnvironmentAttributes.BEES_STAY_IN_HIVE`: Overworld night (`12542..23460`) or rain; false in Nether/End.
#[inline]
pub fn bees_stay_in_hive(dim: DimensionId, day_time: i64, raining: bool) -> bool {
    rine_world::systems::timeline::EnvironmentAttributeSystem::sample_bool(
        dim,
        day_time,
        if raining { 1.0 } else { 0.0 },
        0.0,
        rine_world::systems::timeline::EnvironmentAttribute::BeesStayInHive,
    )
}

/// Spawn position for a bee exiting `pos` with state `st`.
pub fn release_pos<F: Fn(BlockPos) -> u16>(get: F, pos: BlockPos, st: u16) -> ([f64; 3], bool) {
    let facing = facing_dir(st);
    let (dx, dy, dz) = step(facing);
    let front = pos.offset(dx, dy, dz);
    let front_st = get(front);
    let blocked = !rine_data::get().blocks.has(front_st, flag::NO_COLLISION);
    let delta = if blocked { 0.0 } else { 0.55 + 0.35 };
    (
        [
            pos.x as f64 + 0.5 + delta * dx as f64,
            pos.y as f64 + 0.2,
            pos.z as f64 + 0.5 + delta * dz as f64,
        ],
        blocked,
    )
}

/// Sparse tracker for loaded beehives and bee nests across dimensions.
#[derive(Default)]
pub struct Tracker {
    entries: AHashSet<(DimensionId, BlockPos)>,
}

impl Tracker {
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn track(&mut self, dim: DimensionId, pos: BlockPos) {
        self.entries.insert((dim, pos));
    }

    #[inline]
    pub fn remove(&mut self, dim: DimensionId, pos: BlockPos) {
        self.entries.remove(&(dim, pos));
    }

    pub fn keys(&self) -> Vec<(DimensionId, BlockPos)> {
        self.entries.iter().copied().collect()
    }
}

/// Default `bee_nest` state (for tests/helpers).
#[inline]
pub fn bee_nest_default() -> u16 {
    t().bee_nest_default
}

#[cfg(test)]
mod tests {
    use super::super::testw::World as TW;
    use super::*;
    use crate::game::redstone::engine::Lvl;

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    #[test]
    fn beehive_nbt_sedation_fire_and_natural_population() {
        rine_data::init();
        let mut rng = Rng::new(9);
        let natural = BeehiveData::populate_natural(&mut rng);
        assert!((2..=3).contains(&natural.bees.len()));
        assert!(natural.bees.iter().all(|b| b.min_ticks_in_hive == 600 && (0..599).contains(&b.ticks_in_hive)));

        let mut tag = Tag::compound();
        natural.write_nbt(&mut tag);
        let decoded = BeehiveData::from_nbt(Some(&tag));
        assert_eq!(decoded, natural);

        // Campfire sedation within 5 blocks, blocked by solid stone
        let mut w = TW::new();
        let hive = p(0, 68, 0);
        w.put(hive, default_state("beehive"));
        assert!(!is_sedated(|q| w.get(q), hive));
        w.put(p(0, 64, 0), default_state("campfire")); // lit by default, dy=4
        assert!(is_sedated(|q| w.get(q), hive));
        w.put(p(0, 66, 0), default_state("stone")); // solid obstruction
        assert!(!is_sedated(|q| w.get(q), hive));
        w.put(p(0, 66, 0), default_state("white_carpet")); // carpet lets smoke through
        assert!(is_sedated(|q| w.get(q), hive));

        // Fire emergency detection
        assert!(!is_fire_nearby(|q| w.get(q), hive));
        w.put(hive.offset(1, 0, 0), default_state("fire"));
        assert!(is_fire_nearby(|q| w.get(q), hive));
    }
}
