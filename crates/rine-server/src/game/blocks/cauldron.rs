//! Cauldrons: `AbstractCauldronBlock.useItemOn` with the four dispatchers of
//! `CauldronInteractions` (EMPTY, WATER, LAVA, POWDER_SNOW): buckets, glass
//! bottles, water potions, dyed leather armor, banners, dyed shulker boxes,
//! and `LayeredCauldronBlock` / `LavaCauldronBlock` `entityInside` effects.
//!
//! Drips from stalactites are `misc.rs` (`cauldron_tick`), rain and snow are
//! `snow.rs` (`handle_precipitation`); both act on the same `Beh::Cauldron`.

use super::{ItemOp, Res, UseCtx, UseOut};
use super::props::{geti, seti, Pr};
use super::{block_id, block_of, default_state, item_id, Beh, Rng};
use crate::game::redstone::engine::{self, fl, Lvl, CAT_BLOCKS, UPDATE_LIMIT};
use crate::game::redstone::Rs;
use rine_data::blocks::flag;
use rine_protocol::BlockPos;
use std::sync::OnceLock;

struct T {
    cauldron: u16,
    water_cauldron: u16,
    lava_cauldron: u16,
    powder_cauldron: u16,
    /// `Blocks.CAULDRON.defaultBlockState()`.
    empty: u16,
    /// Water cauldron at level 3 (`WATER_CAULDRON` with `LEVEL` 3).
    water_full: u16,
    /// `Blocks.LAVA_CAULDRON.defaultBlockState()`.
    lava: u16,
    /// Powder snow cauldron at level 3.
    powder_full: u16,
    /// Water cauldron at level 1 (`WATER_CAULDRON` default state).
    water_one: u16,
    bucket: u32,
    water_bucket: u32,
    lava_bucket: u32,
    powder_bucket: u32,
    glass_bottle: u32,
    potion: u32,
    shulker_box: u32,
    dyeable: Vec<bool>,
    banner: Vec<bool>,
    dyed_shulker: Vec<bool>,
}

fn t() -> &'static T {
    static T_: OnceLock<T> = OnceLock::new();
    T_.get_or_init(|| {
        let d = rine_data::get();
        let n_items = d.items.items.len();
        let mut dyeable = vec![false; n_items];
        if let Some(members) = d
            .registries
            .tags
            .get("minecraft:item")
            .and_then(|m| m.get("minecraft:cauldron_can_remove_dye").or_else(|| m.get("minecraft:dyeable")))
        {
            for name in members {
                if let Some(id) = d.registries.reg("minecraft:item").id_with_default_ns(name) {
                    if let Some(slot) = dyeable.get_mut(id as usize) {
                        *slot = true;
                    }
                }
            }
        }
        let mut banner = vec![false; n_items];
        let mut dyed_shulker = vec![false; n_items];
        for it in &d.items.items {
            let short = it.name.strip_prefix("minecraft:").unwrap_or(&it.name);
            if short.ends_with("_banner") {
                if let Some(slot) = banner.get_mut(it.id as usize) {
                    *slot = true;
                }
            } else if short.ends_with("_shulker_box") && short != "shulker_box" {
                if let Some(slot) = dyed_shulker.get_mut(it.id as usize) {
                    *slot = true;
                }
            }
        }
        let water_def = default_state("water_cauldron");
        T {
            cauldron: block_id("cauldron"),
            water_cauldron: block_id("water_cauldron"),
            lava_cauldron: block_id("lava_cauldron"),
            powder_cauldron: block_id("powder_snow_cauldron"),
            empty: default_state("cauldron"),
            water_full: seti(water_def, Pr::Level, 3),
            water_one: seti(water_def, Pr::Level, 1),
            lava: default_state("lava_cauldron"),
            powder_full: seti(default_state("powder_snow_cauldron"), Pr::Level, 3),
            bucket: item_id("bucket"),
            water_bucket: item_id("water_bucket"),
            lava_bucket: item_id("lava_bucket"),
            powder_bucket: item_id("powder_snow_bucket"),
            glass_bottle: item_id("glass_bottle"),
            potion: item_id("potion"),
            shulker_box: item_id("shulker_box"),
            dyeable,
            banner,
            dyed_shulker,
        }
    })
}

pub fn classify(n: &str) -> Option<Beh> {
    Some(match n {
        "cauldron" | "water_cauldron" | "lava_cauldron" | "powder_snow_cauldron" => Beh::Cauldron,
        _ => return None,
    })
}

/// Which `CauldronInteractions` dispatcher a cauldron block uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Disp {
    Empty,
    Water,
    Lava,
    Powder,
}

fn disp_of(blk: u16) -> Option<Disp> {
    let t = t();
    Some(if blk == t.cauldron {
        Disp::Empty
    } else if blk == t.water_cauldron {
        Disp::Water
    } else if blk == t.lava_cauldron {
        Disp::Lava
    } else if blk == t.powder_cauldron {
        Disp::Powder
    } else {
        return None;
    })
}

#[derive(Clone, Copy)]
enum Act {
    /// `CauldronInteraction.fillBucket`: an empty bucket takes the content of
    /// the cauldron. `need_full`: only a level 3 cauldron gives its content.
    Fill { need_full: bool, item: u32, sound: &'static str },
    /// `CauldronInteractions.emptyBucket`: the bucket's content goes in.
    /// `under_water`: lava and powder snow do nothing with water above.
    Empty { state: u16, sound: &'static str, under_water: bool },
}

/// The dispatcher entry for the held item (`Dispatcher.get`, items only).
fn act(d: Disp, item: u32) -> Option<Act> {
    let t = t();
    if item == t.bucket {
        return match d {
            Disp::Water => Some(Act::Fill { need_full: true, item: t.water_bucket, sound: "item.bucket.fill" }),
            Disp::Lava => Some(Act::Fill { need_full: false, item: t.lava_bucket, sound: "item.bucket.fill_lava" }),
            Disp::Powder => Some(Act::Fill { need_full: true, item: t.powder_bucket, sound: "item.bucket.fill_powder_snow" }),
            Disp::Empty => None,
        };
    }
    // `addDefaultInteractions`, on every dispatcher
    if item == t.lava_bucket {
        Some(Act::Empty { state: t.lava, sound: "item.bucket.empty_lava", under_water: true })
    } else if item == t.water_bucket {
        Some(Act::Empty { state: t.water_full, sound: "item.bucket.empty", under_water: false })
    } else if item == t.powder_bucket {
        Some(Act::Empty { state: t.powder_full, sound: "item.bucket.empty_powder_snow", under_water: true })
    } else {
        None
    }
}

/// `CauldronInteractions.isUnderWater`: water in the block above.
fn water_above<L: Lvl>(l: &L, pos: BlockPos) -> bool {
    rine_data::get().blocks.has(l.get(pos.offset(0, 1, 0)), flag::WATER)
}

/// `level.setBlockAndUpdate` through `CraftEventFactory.handleCauldronLevelChangeEvent`.
fn set_all<L: Lvl>(rs: &mut Rs, l: &mut L, pos: BlockPos, st: u16) {
    engine::set_block(rs, l, pos, st, fl::ALL, UPDATE_LIMIT);
}

/// Step 1a (`useItemOn`) of a cauldron with a bucket in hand.
pub fn use_item_on<L: Lvl>(rs: &mut Rs, l: &mut L, st: u16, pos: BlockPos, ctx: &UseCtx, _rng: &mut Rng) -> Res {
    let t = t();
    let Some(d) = disp_of(block_of(st)) else { return Res::TryEmptyHand };
    let Some(a) = act(d, ctx.item) else { return Res::TryEmptyHand };
    match a {
        Act::Fill { need_full, item, sound } => {
            if need_full && geti(st, Pr::Level) != 3 {
                return Res::TryEmptyHand;
            }
            // fillBucket: the cauldron empties, the bucket is filled (ItemOp::Fill)
            set_all(rs, l, pos, t.empty);
            l.sound(sound, pos, 1.0, 1.0, CAT_BLOCKS, false);
            l.award_custom_stat(crate::stats::custom::USE_CAULDRON);
            Res::Done(UseOut { item: ItemOp::Fill(item), ..UseOut::default() })
        }
        Act::Empty { state, sound, under_water } => {
            // vanilla CONSUME: no change, no item change (see module docs for the swing)
            if under_water && water_above(l, pos) {
                return Res::Done(UseOut::default());
            }
            // emptyBucket never checks the current level: a full water cauldron
            // takes a water bucket again and only the sound and the item change
            set_all(rs, l, pos, state);
            l.sound(sound, pos, 1.0, 1.0, CAT_BLOCKS, false);
            l.award_custom_stat(crate::stats::custom::FILL_CAULDRON);
            Res::Done(UseOut { item: ItemOp::Fill(t.bucket), ..UseOut::default() })
        }
    }
}

#[inline]
fn is_water_potion(stack: &crate::stack::Stack) -> bool {
    static WATER_ID: OnceLock<Option<u16>> = OnceLock::new();
    let water_id = *WATER_ID.get_or_init(|| {
        rine_data::get().registries.id("minecraft:potion", "minecraft:water").map(|v| v as u16)
    });
    if let Some(wid) = water_id {
        if stack.potion_contents().0.potion == Some(wid) {
            return true;
        }
    }
    let cid = crate::components::ids().potion_contents;
    stack
        .component_nbt_cow(cid)
        .as_deref()
        .and_then(|tag| tag.get_str("potion"))
        .is_some_and(|p| p == "minecraft:water" || p == "water")
}

fn water_potion_stack(potion_id: u32) -> crate::stack::Stack {
    let mut s = crate::stack::Stack::new(potion_id, 1);
    s.set_component_nbt(
        crate::components::ids().potion_contents,
        rine_protocol::nbt::Tag::compound().with("potion", rine_protocol::nbt::Tag::String("minecraft:water".into())),
    );
    s
}

/// Vanilla `ItemUtils.createFilledResult` on player inventory slot `inv_slot`.
fn apply_filled_result(
    g: &mut crate::game::Game,
    slot: usize,
    inv_slot: usize,
    result: crate::stack::Stack,
    prevent_duplicates_in_creative: bool,
) {
    let mut drop_stack = None;
    if let Some(p) = g.player(slot) {
        if p.gamemode == 1 {
            if !prevent_duplicates_in_creative
                || !p.inv.slots.iter().any(|s| !s.is_empty() && s.same_kind(&result))
            {
                let left = p.inv.add(result.clone());
                if left > 0 {
                    drop_stack = Some(result.with_count(left));
                }
            }
        } else {
            let cur = &mut p.inv.slots[inv_slot];
            cur.count -= 1;
            if cur.count <= 0 {
                *cur = result;
            } else {
                let left = p.inv.add(result.clone());
                if left > 0 {
                    drop_stack = Some(result.with_count(left));
                }
            }
        }
        let inv = p.inventory_packet();
        p.send(inv);
    }
    crate::game::track::equipment_changed(g, slot);
    if let Some(s) = drop_stack {
        crate::game::entity::drop_from_player(g, slot, s, false);
    }
}

/// Lowers a water cauldron's fill level by 1 (to empty cauldron when level == 1).
fn lower_water_level(g: &mut crate::game::Game, dim: rine_world::DimensionId, pos: BlockPos, st: u16) {
    let t = t();
    let lvl = geti(st, Pr::Level);
    let next = if lvl <= 1 { t.empty } else { seti(st, Pr::Level, lvl - 1) };
    g.dim_world_mut(dim).set_block(pos, next);
    crate::game::redstone::container_changed(g.dim_world_mut(dim), pos);
}

/// Component-aware `CauldronInteractions` for water/potion bottles, dyed leather armor,
/// banners, and dyed shulker boxes. Returns `true` if handled.
pub fn interact_cauldron(
    g: &mut crate::game::Game,
    slot: usize,
    inv_slot: usize,
    pos: BlockPos,
    st: u16,
    stack: &crate::stack::Stack,
) -> bool {
    if stack.is_empty() {
        return false;
    }
    let Some(disp) = disp_of(block_of(st)) else { return false };
    let Some(dim) = g.player(slot).map(|p| p.dim) else { return false };
    let t = t();
    let at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

    // 1. Empty cauldron + water potion -> water cauldron level 1 + glass bottle
    if disp == Disp::Empty && stack.item == t.potion && is_water_potion(stack) {
        g.dim_world_mut(dim).set_block(pos, t.water_one);
        crate::game::redstone::container_changed(g.dim_world_mut(dim), pos);
        apply_filled_result(g, slot, inv_slot, crate::stack::Stack::new(t.glass_bottle, 1), true);
        g.award_custom_stat(slot, crate::stats::custom::USE_CAULDRON, 1);
        g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
        crate::game::track::sound_near_dim(g, dim, "minecraft:item.bottle.empty", CAT_BLOCKS, at, 1.0, 1.0, None);
        return true;
    }

    if disp != Disp::Water {
        return false;
    }

    // 2. Water cauldron + glass bottle -> lower level + water potion
    if stack.item == t.glass_bottle {
        lower_water_level(g, dim, pos, st);
        apply_filled_result(g, slot, inv_slot, water_potion_stack(t.potion), true);
        g.award_custom_stat(slot, crate::stats::custom::USE_CAULDRON, 1);
        g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
        crate::game::track::sound_near_dim(g, dim, "minecraft:item.bottle.fill", CAT_BLOCKS, at, 1.0, 1.0, None);
        return true;
    }

    // 3. Water cauldron (level < 3) + water potion -> level + 1 + glass bottle
    if stack.item == t.potion && is_water_potion(stack) {
        let lvl = geti(st, Pr::Level);
        if lvl >= 3 {
            return false;
        }
        g.dim_world_mut(dim).set_block(pos, seti(st, Pr::Level, lvl + 1));
        crate::game::redstone::container_changed(g.dim_world_mut(dim), pos);
        apply_filled_result(g, slot, inv_slot, crate::stack::Stack::new(t.glass_bottle, 1), true);
        g.award_custom_stat(slot, crate::stats::custom::USE_CAULDRON, 1);
        g.award_stat(slot, crate::stats::StatKey::used(stack.item), 1);
        crate::game::track::sound_near_dim(g, dim, "minecraft:item.bottle.empty", CAT_BLOCKS, at, 1.0, 1.0, None);
        return true;
    }

    let cids = crate::components::ids();

    // 4. Water cauldron + dyed item (`#cauldron_can_remove_dye` with `minecraft:dyed_color`)
    if t.dyeable.get(stack.item as usize).copied().unwrap_or(false) && stack.has_component(cids.dyed_color) {
        lower_water_level(g, dim, pos, st);
        if let Some(p) = g.player(slot) {
            if let Some(patch) = p.inv.slots[inv_slot].patch.as_mut() {
                std::sync::Arc::make_mut(patch).remove(cids.dyed_color);
                if patch.is_empty() {
                    p.inv.slots[inv_slot].patch = None;
                }
            }
            let inv = p.inventory_packet();
            p.send(inv);
        }
        crate::game::track::equipment_changed(g, slot);
        g.award_custom_stat(slot, crate::stats::custom::CLEAN_ARMOR, 1);
        return true;
    }

    // 5. Water cauldron + banner with non-empty `minecraft:banner_patterns`
    if t.banner.get(stack.item as usize).copied().unwrap_or(false) {
        if let Some(tag) = stack.component_nbt_cow(cids.banner_patterns) {
            if let rine_protocol::nbt::Tag::List(layers) = tag.as_ref() {
                if !layers.is_empty() {
                    let mut next_layers = layers.clone();
                    next_layers.pop();
                    let mut cleaned = stack.with_count(1);
                    if next_layers.is_empty() {
                        if let Some(patch) = cleaned.patch.as_mut() {
                            std::sync::Arc::make_mut(patch).remove(cids.banner_patterns);
                            if patch.is_empty() {
                                cleaned.patch = None;
                            }
                        }
                    } else {
                        cleaned.set_component_nbt(cids.banner_patterns, rine_protocol::nbt::Tag::List(next_layers));
                    }
                    lower_water_level(g, dim, pos, st);
                    apply_filled_result(g, slot, inv_slot, cleaned, false);
                    g.award_custom_stat(slot, crate::stats::custom::CLEAN_BANNER, 1);
                    return true;
                }
            }
        }
    }

    // 6. Water cauldron + dyed shulker box -> undyed `minecraft:shulker_box` preserving components
    if t.dyed_shulker.get(stack.item as usize).copied().unwrap_or(false) && t.shulker_box != 0 {
        let mut cleaned = stack.with_count(1);
        cleaned.item = t.shulker_box;
        lower_water_level(g, dim, pos, st);
        apply_filled_result(g, slot, inv_slot, cleaned, false);
        g.award_custom_stat(slot, crate::stats::custom::CLEAN_SHULKER_BOX, 1);
        return true;
    }

    false
}

/// Vanilla `LayeredCauldronBlock.entityInside` / `LavaCauldronBlock.entityInside` outcome.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InsideEffect {
    /// Burning entity is extinguished; cauldron transitions to `next_state`.
    /// For `powder_snow_cauldron`, melts into `water_cauldron` at `level - 1` (or empty).
    Extinguish { next_state: u16 },
    /// `LavaCauldronBlock`: clear freeze, ignite 15s (300t), deal 4.0 lava damage.
    Lava,
}

/// Check if an entity AABB `[emin, emax]` intersects the interior fluid volume of a cauldron at `pos`.
#[inline]
pub fn inside_effect(st: u16, pos: BlockPos, emin: [f64; 3], emax: [f64; 3]) -> Option<InsideEffect> {
    let disp = disp_of(block_of(st))?;
    let t = t();
    let (content_px, eff) = match disp {
        Disp::Empty => return None,
        Disp::Water => {
            let lvl = geti(st, Pr::Level);
            let next_state = if lvl <= 1 { t.empty } else { seti(st, Pr::Level, lvl - 1) };
            (6.0 + 3.0 * lvl as f64, InsideEffect::Extinguish { next_state })
        }
        Disp::Powder => {
            // `LayeredCauldronBlock.handleEntityOnFireInside`: powder snow melts into water at level - 1.
            let lvl = geti(st, Pr::Level);
            let next_state = if lvl <= 1 { t.empty } else { seti(t.water_one, Pr::Level, lvl - 1) };
            (6.0 + 3.0 * lvl as f64, InsideEffect::Extinguish { next_state })
        }
        Disp::Lava => (15.0, InsideEffect::Lava),
    };
    let bx = pos.x as f64;
    let by = pos.y as f64;
    let bz = pos.z as f64;
    if emin[0] < bx + 14.0 / 16.0
        && emax[0] > bx + 2.0 / 16.0
        && emin[2] < bz + 14.0 / 16.0
        && emax[2] > bz + 2.0 / 16.0
        && emin[1] < by + content_px / 16.0
        && emax[1] > by + 4.0 / 16.0
    {
        Some(eff)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::super::ItemOp;
    use super::super::testw::World as TW;
    use super::*;

    fn s(n: &str) -> u16 {
        default_state(n)
    }

    fn p(x: i32, y: i32, z: i32) -> BlockPos {
        BlockPos::new(x, y, z)
    }

    fn ctx(item: &str, creative: bool) -> UseCtx {
        UseCtx {
            item: item_id(item),
            count: 1,
            damage: 0,
            main_hand: true,
            creative,
            sneaking: false,
            face: 1,
            cursor: (0.5, 1.0, 0.5),
            yaw: 0.0,
            pos: [0.0; 3],
            can_eat: false,
            other: 0,
            sign: Default::default(),
            compost_override: -1,
            transformer_override: -1,
        }
    }

    fn use_on(w: &mut TW, pos: BlockPos, item: &str, creative: bool) -> Res {
        let mut rs = Rs::default();
        let mut rng = Rng::new(1);
        let st = w.get(pos);
        use_item_on(&mut rs, w, st, pos, &ctx(item, creative), &mut rng)
    }

    fn level(w: &TW, pos: BlockPos) -> i32 {
        geti(w.get(pos), Pr::Level)
    }

    #[test]
    fn water_bucket_fills_empty_cauldron_to_three() {
        let pos = p(0, 64, 0);
        let mut w = TW::new();
        w.put(pos, s("cauldron"));
        let r = use_on(&mut w, pos, "water_bucket", false);
        assert_eq!(block_of(w.get(pos)), t().water_cauldron);
        assert_eq!(level(&w, pos), 3);
        assert_eq!(r, Res::Done(UseOut { item: ItemOp::Fill(item_id("bucket")), ..UseOut::default() }));
        assert_eq!(w.sounds.last().map(|x| x.0.as_str()), Some("item.bucket.empty"));
    }

    #[test]
    fn empty_bucket_takes_only_a_full_water_cauldron() {
        let pos = p(0, 64, 0);
        let mut w = TW::new();
        w.put(pos, seti_level("water_cauldron", 2));
        assert_eq!(use_on(&mut w, pos, "bucket", false), Res::TryEmptyHand);
        assert_eq!(level(&w, pos), 2);

        w.put(pos, seti_level("water_cauldron", 3));
        let r = use_on(&mut w, pos, "bucket", false);
        assert_eq!(block_of(w.get(pos)), t().cauldron);
        assert_eq!(r, Res::Done(UseOut { item: ItemOp::Fill(item_id("water_bucket")), ..UseOut::default() }));
        assert_eq!(w.sounds.last().map(|x| x.0.as_str()), Some("item.bucket.fill"));
    }

    #[test]
    fn creative_bucket_still_changes_the_cauldron() {
        // the stack is kept in creative by the caller's ItemOp::Fill handling;
        // the block result does not depend on the game mode
        let pos = p(0, 64, 0);
        let mut w = TW::new();
        w.put(pos, seti_level("water_cauldron", 3));
        let r = use_on(&mut w, pos, "bucket", true);
        assert_eq!(block_of(w.get(pos)), t().cauldron);
        assert!(matches!(r, Res::Done(UseOut { item: ItemOp::Fill(_), .. })));
    }

    #[test]
    fn lava_bucket_on_water_cauldron_replaces_it() {
        let pos = p(0, 64, 0);
        let mut w = TW::new();
        w.put(pos, seti_level("water_cauldron", 1));
        use_on(&mut w, pos, "lava_bucket", false);
        assert_eq!(block_of(w.get(pos)), t().lava_cauldron);
    }

    #[test]
    fn lava_bucket_with_water_above_does_nothing() {
        let pos = p(0, 64, 0);
        let mut w = TW::new();
        w.put(pos, s("cauldron"));
        w.put(p(0, 65, 0), s("water"));
        let r = use_on(&mut w, pos, "lava_bucket", false);
        assert_eq!(block_of(w.get(pos)), t().cauldron);
        assert_eq!(r, Res::Done(UseOut::default()));
        assert!(w.sounds.is_empty());
    }

    #[test]
    fn lava_cauldron_gives_lava_and_powder_snow_cauldron_gives_powder() {
        let pos = p(0, 64, 0);
        let mut w = TW::new();
        w.put(pos, s("lava_cauldron"));
        let r = use_on(&mut w, pos, "bucket", false);
        assert_eq!(block_of(w.get(pos)), t().cauldron);
        assert_eq!(r, Res::Done(UseOut { item: ItemOp::Fill(item_id("lava_bucket")), ..UseOut::default() }));

        // a level 2 powder cauldron refuses the empty bucket
        w.put(pos, seti_level("powder_snow_cauldron", 2));
        assert_eq!(use_on(&mut w, pos, "bucket", false), Res::TryEmptyHand);
        w.put(pos, seti_level("powder_snow_cauldron", 3));
        use_on(&mut w, pos, "bucket", false);
        assert_eq!(block_of(w.get(pos)), t().cauldron);
    }

    #[test]
    fn unlisted_items_fall_through_to_empty_hand() {
        let pos = p(0, 64, 0);
        let mut w = TW::new();
        w.put(pos, s("cauldron"));
        assert_eq!(use_on(&mut w, pos, "stone", false), Res::TryEmptyHand);
        assert_eq!(block_of(w.get(pos)), t().cauldron);
    }

    fn seti_level(name: &str, lvl: i32) -> u16 {
        seti(s(name), Pr::Level, lvl)
    }
}
