//! Player right click on a block, in the order of
//! `ServerPlayerGameMode.useItemOn`:
//!
//! 1. unless the player sneaks with something in hand:
//!    `BlockState.useItemOn(stack)` (block reacts to the held item:
//!    cauldron with a bucket, candle on a cake, flower into a pot);
//!    on `TryEmptyHand` and the main hand, `BlockState.useWithoutItem`
//!    (bell, cake, composter, respawn anchor, dragon egg);
//! 2. otherwise `ItemStack.useOn` (hoe, shovel, axe, honeycomb, bone meal,
//!    flint and steel). `Pass` here falls through to block placement.
//!
//! Families answer with a `Res`. Effects on the player (the held stack,
//! extra items, food) are returned in `UseOut` and applied by the caller
//! (`redstone::blocks_use`), so families stay testable on `testw::World`.

use super::{Beh, Res, Rng, UseCtx};
use crate::game::redstone::engine::Lvl;
use crate::game::redstone::Rs;
use rine_protocol::BlockPos;

/// Step 1a: `BlockState.useItemOn` with the held stack.
pub fn use_item_on<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, ctx: &UseCtx, rng: &mut Rng) -> Res {
    match super::beh(st) {
        Beh::Composter | Beh::FlowerPot | Beh::Cake | Beh::Candle | Beh::CandleCake | Beh::RespawnAnchor | Beh::SweetBerry => {
            super::uses::use_item_on(rs, l, st, pos, ctx, rng)
        }
        super::Beh::Cauldron => super::cauldron::use_item_on(rs, l, st, pos, ctx, rng),
        Beh::Sign => super::signs::use_item_on(rs, l, st, pos, ctx, rng),
        _ => Res::TryEmptyHand,
    }
}

/// Step 1b: `BlockState.useWithoutItem` (main hand only).
pub fn use_without_item<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, ctx: &UseCtx, rng: &mut Rng) -> Res {
    match super::beh(st) {
        Beh::Bell | Beh::Composter | Beh::FlowerPot | Beh::Cake | Beh::CandleCake | Beh::RespawnAnchor | Beh::SweetBerry | Beh::GrowHead | Beh::GrowBody => {
            super::uses::use_without_item(rs, l, st, pos, ctx, rng)
        }
        super::Beh::Bed => super::bed::use_without_item(|q| l.get(q), st, pos),
        super::Beh::DragonEgg => {
            super::falling::dragon_teleport(rs, l, st, pos, rng);
            Res::swing()
        }
        Beh::Sign => super::signs::use_without_item(rs, l, st, pos, ctx, rng),
        _ => Res::Pass,
    }
}

/// Step 2: `ItemStack.useOn`, routed by the held item (`tools::use_on`).
pub fn item_use_on<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, ctx: &UseCtx, rng: &mut Rng) -> Res {
    super::tools::use_on(rs, l, st, pos, ctx, rng)
}
