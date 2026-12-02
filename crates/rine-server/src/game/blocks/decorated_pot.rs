//! Vanilla 26.3 `DecoratedPotBlock` & `DecoratedPotBlockEntity`.
//!
//! Pure leaf module: 1-stack storage (`item` NBT), `sherds` (`PotDecorations`),
//! right-click single-item insertion, wobble block event (`EVENT_POT_WOBBLES = 1`),
//! comparator analog output, and hopper insert/extract helpers.

use crate::game::blockent;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// `DecoratedPotBlockEntity.EVENT_POT_WOBBLES`.
pub const EVENT_POT_WOBBLES: u8 = 1;
/// `DecoratedPotBlockEntity.WobbleStyle.POSITIVE.ordinal()`.
pub const WOBBLE_POSITIVE: u8 = 0;
/// `DecoratedPotBlockEntity.WobbleStyle.NEGATIVE.ordinal()`.
pub const WOBBLE_NEGATIVE: u8 = 1;

pub const SOUND_INSERT: &str = "minecraft:block.decorated_pot.insert";
pub const SOUND_INSERT_FAIL: &str = "minecraft:block.decorated_pot.insert_fail";
pub const SOUND_SHATTER: &str = "minecraft:block.decorated_pot.shatter";

struct Lut {
    block_id: u16,
    cracked_of: Vec<u16>,
    is_pot: Vec<bool>,
}

static LUT: OnceLock<Lut> = OnceLock::new();

fn lut() -> &'static Lut {
    LUT.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let n = b.states.len();
        let mut is_pot = vec![false; n];
        let mut cracked_of = vec![0u16; n];
        let mut block_id = u16::MAX;
        if let Some(bi) = b.block("minecraft:decorated_pot") {
            block_id = bi.id as u16;
            for s in bi.min_state..bi.min_state + bi.state_count {
                let st = s as u16;
                is_pot[s as usize] = true;
                cracked_of[s as usize] = b.with_prop(st, "cracked", "true").unwrap_or(st);
            }
        }
        Lut { block_id, cracked_of, is_pot }
    })
}

#[inline]
pub fn is_decorated_pot(state: u16) -> bool {
    lut().is_pot.get(state as usize).copied().unwrap_or(false)
}

#[inline]
pub fn block_id() -> u16 {
    lut().block_id
}

#[inline]
pub fn with_cracked(state: u16) -> u16 {
    let out = lut().cracked_of.get(state as usize).copied().unwrap_or(state);
    if out == 0 { state } else { out }
}

/// `DecoratedPotBlockEntity` data (1 stored item stack + optional sherds NBT list).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecoratedPot {
    pub item: Stack,
    pub sherds: Option<Tag>,
}

impl DecoratedPot {
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let mut p = Self::default();
        let Some(tag) = nbt else { return p };
        if let Some(it) = tag.get("item").and_then(Stack::from_nbt) {
            p.item = it;
        }
        if let Some(s) = tag.get("sherds") {
            if matches!(s, Tag::List(l) if !l.is_empty()) {
                p.sherds = Some(s.clone());
            }
        }
        p
    }

    pub fn to_nbt(&self) -> Option<Tag> {
        let mut tag = Tag::compound();
        let mut any = false;
        if let Some(s) = &self.sherds {
            blockent::put(&mut tag, "sherds", s.clone());
            any = true;
        }
        if !self.item.is_empty() {
            blockent::put(&mut tag, "item", self.item.to_nbt());
            any = true;
        }
        any.then_some(tag)
    }

    /// Update tag for `ClientboundBlockEntityDataPacket`: only `sherds` (never leaks stored `item`).
    pub fn update_tag(&self) -> Tag {
        let mut tag = Tag::compound();
        if let Some(s) = &self.sherds {
            blockent::put(&mut tag, "sherds", s.clone());
        }
        tag
    }

    /// Vanilla `DecoratedPotBlock.useItemOn`: tries to insert 1 item from `held`.
    /// Returns `Some(pitch)` on success, `None` when full/incompatible/empty.
    pub fn try_insert_one(&mut self, held: &Stack) -> Option<f32> {
        if held.is_empty() {
            return None;
        }
        let max_stack = held.effective_max_stack();
        if self.item.is_empty() {
            self.item = held.with_count(1);
            let bend = self.item.count as f32 / max_stack.max(1) as f32;
            Some(0.7 + 0.5 * bend)
        } else if self.item.same_kind(held) && self.item.count < max_stack {
            self.item.count += 1;
            let bend = self.item.count as f32 / max_stack.max(1) as f32;
            Some(0.7 + 0.5 * bend)
        } else {
            None
        }
    }

    /// Hopper extraction: removes 1 item from the pot.
    pub fn take_one(&mut self) -> Option<Stack> {
        if self.item.is_empty() {
            return None;
        }
        let out = self.item.with_count(1);
        self.item.count -= 1;
        if self.item.count <= 0 {
            self.item = Stack::EMPTY;
        }
        Some(out)
    }

    /// Vanilla `AbstractContainerMenu.getRedstoneSignalFromContainer` for 1-slot container.
    #[inline]
    pub fn analog_signal(&self) -> u8 {
        if self.item.is_empty() {
            return 0;
        }
        let max_stack = self.item.effective_max_stack().max(1);
        let frac = (self.item.count as f32 / max_stack as f32).clamp(0.0, 1.0);
        (1.0 + frac * 14.0).floor().clamp(0.0, 15.0) as u8
    }

    /// Drops produced when shattered by a projectile (`DecoratedPotBlock.onProjectileHit`):
    /// 4 sherds (defaulting empty slots to `minecraft:brick`) + stored item if any.
    pub fn shatter_drops(&self) -> Vec<Stack> {
        let items = &rine_data::get().items;
        let brick_id = items.by_name("minecraft:brick").map_or(0, |i| i.id);
        let mut drops = Vec::with_capacity(5);
        let mut n = 0usize;
        if let Some(Tag::List(list)) = &self.sherds {
            for tag in list.iter().take(4) {
                let id = match tag {
                    Tag::String(s) => items.by_name(s).map_or(brick_id, |i| i.id),
                    _ => brick_id,
                };
                if id != 0 {
                    drops.push(Stack::new(id, 1));
                }
                n += 1;
            }
        }
        while n < 4 {
            if brick_id != 0 {
                drops.push(Stack::new(brick_id, 1));
            }
            n += 1;
        }
        if !self.item.is_empty() {
            drops.push(self.item.clone());
        }
        drops
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pot_insert_extract_comparator_and_shatter() {
        rine_data::init();
        let items = &rine_data::get().items;
        let emerald = items.by_name("emerald").unwrap().id;
        let sword = items.by_name("diamond_sword").unwrap().id;
        let sherd = "minecraft:arms_up_pottery_sherd";

        let mut pot = DecoratedPot {
            item: Stack::EMPTY,
            sherds: Some(Tag::List(vec![Tag::String(sherd.into())])),
        };
        assert_eq!(pot.analog_signal(), 0);

        let p1 = pot.try_insert_one(&Stack::new(emerald, 10)).expect("insert 1st emerald");
        assert!((p1 - (0.7 + 0.5 / 64.0)).abs() < 1e-4);
        assert_eq!(pot.analog_signal(), 1);

        // Incompatible item fails
        assert!(pot.try_insert_one(&Stack::new(sword, 1)).is_none());

        // Fill to 64 -> signal 15
        for _ in 0..63 {
            assert!(pot.try_insert_one(&Stack::new(emerald, 1)).is_some());
        }
        assert_eq!(pot.item.count, 64);
        assert_eq!(pot.analog_signal(), 15);
        assert!(pot.try_insert_one(&Stack::new(emerald, 1)).is_none());

        // NBT roundtrip
        let nbt = pot.to_nbt().expect("non-empty nbt");
        let restored = DecoratedPot::from_nbt(Some(&nbt));
        assert_eq!(restored, pot);

        // Hopper extract
        let taken = pot.take_one().expect("take one");
        assert_eq!(taken.item, emerald);
        assert_eq!(taken.count, 1);
        assert_eq!(pot.item.count, 63);

        // Shatter drops: 1 sherd + 3 bricks + stored emerald stack
        let drops = pot.shatter_drops();
        assert_eq!(drops.len(), 5);
        assert_eq!(drops[0].item, items.by_name(sherd).unwrap().id);
        assert_eq!(drops[4].item, emerald);
        assert_eq!(drops[4].count, 63);
    }
}
