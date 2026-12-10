//! Player actions: middle-click pick (vanilla
//! `ServerGamePacketListenerImpl.tryPickItem`) and the F3+F4 game mode
//! switcher (`handleChangeGameMode`).

use super::blockent;
use super::entity::{Ent, Kind};
use super::player::Inventory;
use crate::components;
use crate::stack::Stack;
use super::{track, Game};
use crate::out;
use rine_protocol::nbt::Tag;
use rine_protocol::BlockPos;
use rine_world::ChunkPos;

/// Window-0 slot of the first hotbar slot (vanilla `items[0]`).
const HOTBAR: usize = 36;
/// Vanilla `Player.blockInteractionRange` (survival / creative) plus the 1.0
/// extra that `handlePickItemFromBlock` passes to `isWithinBlockInteractionRange`.
const BLOCK_REACH_SURVIVAL: f64 = 4.5 + 1.0;
const BLOCK_REACH_CREATIVE: f64 = 5.0 + 1.0;
/// Vanilla `entityInteractionRange` (3.0 survival, 5.0 creative) plus the 3.0
/// extra that `handlePickItemFromEntity` passes.
const ENTITY_REACH_SURVIVAL: f64 = 3.0 + 3.0;
const ENTITY_REACH_CREATIVE: f64 = 5.0 + 3.0;

// ---------------------------------------------------------------- pick item

/// Vanilla `Inventory.getSuitableHotbarSlot`: first empty hotbar slot scanning
/// from the selected one and wrapping; otherwise the selected slot. Rine has no
/// enchantment data, so vanilla's second loop always lands on `held`.
fn suitable_hotbar(inv: &Inventory, held: u8) -> u8 {
    for k in 0..9u8 {
        let idx = (held + k) % 9;
        if inv.slots[HOTBAR + idx as usize].is_empty() {
            return idx;
        }
    }
    held
}

/// Vanilla `Inventory.items` index (0..9 hotbar, 9..36 main) to window slot.
#[inline]
fn vanilla_slot(i: usize) -> usize {
    if i < 9 {
        HOTBAR + i
    } else {
        i
    }
}

/// Vanilla `Inventory.findSlotMatchingItem`: scans hotbar then main, never offhand or armor.
/// Matches item AND all data components (`ItemStack.isSameItemSameComponents`).
fn find_matching(inv: &Inventory, stack: &Stack) -> Option<usize> {
    (0..36).map(vanilla_slot).find(|&s| !inv.slots[s].is_empty() && inv.slots[s].same_kind(stack))
}

/// Core of `tryPickItem`. Updates `inv` and the selected hotbar index.
/// Returns `(new_held, inventory_changed)`.
///
/// Found in hotbar: just select it. Found in main: swap it into the suitable
/// hotbar slot and select that. Not found: creative puts the stack into the
/// suitable slot (moving the old occupant to the first free slot); survival
/// changes nothing.
pub fn pick_into(inv: &mut Inventory, held: u8, stack: Stack, creative: bool) -> (u8, bool) {
    if let Some(src) = find_matching(inv, &stack) {
        if src >= HOTBAR {
            return ((src - HOTBAR) as u8, false);
        }
        let target = suitable_hotbar(inv, held);
        inv.slots.swap(HOTBAR + target as usize, src);
        return (target, true);
    }
    if !creative {
        return (held, false);
    }
    let target = suitable_hotbar(inv, held);
    let dst = HOTBAR + target as usize;
    if !inv.slots[dst].is_empty() {
        // vanilla addAndPickItem: move the old stack to the first free slot in items order
        if let Some(free) = (0..36).map(vanilla_slot).find(|&s| inv.slots[s].is_empty()) {
            inv.slots[free] = std::mem::replace(&mut inv.slots[dst], Stack::EMPTY);
        }
    }
    inv.slots[dst] = stack;
    (target, true)
}

/// Apply a pick result to the player and resync the client: held slot always,
/// only the changed inventory slot(s) when it changed (vanilla `inventoryMenu.broadcastChanges`),
/// and equipment to trackers when the hand changed.
fn apply_pick(g: &mut Game, slot: usize, stack: Stack) {
    let Some(p) = g.player(slot) else { return };
    let creative = p.gamemode == 1;
    let before = p.inv.slots.clone();
    let (nh, changed) = pick_into(&mut p.inv, p.held, stack, creative);
    let held_changed = nh != p.held;
    p.held = nh;
    if changed {
        for i in 0..p.inv.slots.len() {
            if p.inv.slots[i] != before[i] {
                p.send_inventory_slot(i);
            }
        }
    }
    p.send(out::set_held_slot(nh as i32));
    if changed || held_changed {
        track::equipment_changed(g, slot);
    }
}

/// Serverbound `pick_item_from_block` (middle click / Ctrl+middle click on a block).
pub fn pick_block(g: &mut Game, slot: usize, pos: BlockPos, include_data: bool) {
    let Some(p) = g.player(slot) else { return };
    let creative = p.gamemode == 1;
    let reach = if creative { BLOCK_REACH_CREATIVE } else { BLOCK_REACH_SURVIVAL };
    let eye = p.eye();
    if dist2_to_block(eye, pos) > reach * reach {
        return;
    }
    if !g.world.is_loaded(pos.x, pos.z) {
        return;
    }
    let st = g.world.get_block(pos.x, pos.y, pos.z);
    let item = rine_data::get().blocks.state(st).item;
    if item == 0 {
        return;
    }
    let mut stack = Stack::new(item, 1);
    if creative && include_data {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let ch = g.world.chunks.get(&cp).map(|s| s.chunk.as_ref());
        let live = super::containers::block_items(pos);
        let timers = super::containers::furnace_timers(pos);
        blockent::add_block_data_to_item(ch, pos, st, live, timers, &mut stack);
    }
    apply_pick(g, slot, stack);
}

/// Serverbound `pick_item_from_entity` (middle click / Ctrl+middle click on an entity).
pub fn pick_entity(g: &mut Game, slot: usize, eid: i32, include_data: bool) {
    let Some(p) = g.player(slot) else { return };
    let creative = p.gamemode == 1;
    let reach = if creative { ENTITY_REACH_CREATIVE } else { ENTITY_REACH_SURVIVAL };
    let eye = p.eye();
    let Some(e) = g.entities.get(eid) else { return };
    let (mut stack, d2, is_framed_item) = if let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &e.kind {
        let (bmin, bmax) = f.bounding_box();
        let d2 = dist2_to_aabb(eye, bmin, bmax);
        let cn = g.ent_meta.get(&eid).and_then(|m| m.custom_name.as_ref()).map(|t| t.to_nbt());
        (f.pick_item(cn.as_ref()), d2, f.has_item())
    } else {
        let Some(s) = entity_pick_result(e) else { return };
        let m = e.mid();
        let d2 = (m[0] - eye[0]).powi(2) + (m[1] - eye[1]).powi(2) + (m[2] - eye[2]).powi(2);
        (s, d2, false)
    };
    let entity_name = e.info().name.clone();
    if d2 > reach * reach {
        return;
    }
    if creative && include_data && !is_framed_item {
        let mut nbt = super::cmd::commands::data::entity_nbt(g, eid);
        let c = components::ids();
        if let Some(custom_name) = nbt.get("CustomName").cloned() {
            stack.set_component_nbt(c.custom_name, custom_name);
        }
        if let Tag::Compound(fields) = &mut nbt {
            fields.retain(|(k, _)| {
                !matches!(
                    k.as_str(),
                    "Pos" | "Motion" | "Rotation" | "UUID" | "OnGround" | "fall_distance" | "PortalCooldown" | "Air" | "Fire" | "id" | "CustomName"
                )
            });
            let mut data = Tag::Compound(fields.clone());
            blockent::put(&mut data, "id", Tag::String(format!("minecraft:{entity_name}")));
            stack.set_component_nbt(c.entity_data, data);
        }
    }
    apply_pick(g, slot, stack);
}

/// Vanilla `Entity.getPickResult`: null for the base class (items, TNT,
/// falling blocks, projectiles), a spawn egg for mobs (`Mob.getPickResult`),
/// the placing item for armor stands, boats, minecarts, frames, paintings and
/// end crystals.
fn entity_pick_result(e: &Ent) -> Option<Stack> {
    let living = match e.kind {
        Kind::Mob(_) => true,
        Kind::Other { living } => living,
        _ => return None,
    };
    let name = e.info().name.as_str();
    let items = &rine_data::get().items;
    let item = if living && name != "armor_stand" {
        items.by_name(&format!("{name}_spawn_egg"))
    } else if name == "armor_stand"
        || name.ends_with("boat")
        || name.ends_with("raft")
        || name.ends_with("minecart")
        || matches!(name, "item_frame" | "glow_item_frame" | "painting" | "end_crystal")
    {
        items.by_name(name)
    } else {
        None
    };
    item.map(|i| Stack::new(i.id, 1))
}

/// Places an `item_frame` or `glow_item_frame` on `pos` facing `face` (`HangingEntityItem.useOn`).
#[allow(clippy::too_many_arguments)]
pub fn place_item_frame(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    dim: rine_world::DimensionId,
    hty: u16,
    ent_name: &str,
    pos: BlockPos,
    face: u8,
    stack: &Stack,
) {
    let t = pos.relative(face);
    if !(dim.min_y()..=dim.max_y()).contains(&t.y) {
        return;
    }
    let is_glow = ent_name == "glow_item_frame";
    let (frame, center, rot) = super::entity::ai::misc_ent::ItemFrameState::place(is_glow, [t.x, t.y, t.z], face);
    let id = g.alloc_eid();
    let mut e = Ent::new(
        id,
        uuid::Uuid::new_v4(),
        hty,
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(Box::new(frame))),
        center,
        [0.0; 3],
    );
    e.dim = dim;
    e.rot = rot;
    e.spawn_data = i32::from(face);
    e.sent_pos = center;
    let mut meta = super::cmd::EntMeta::default();
    let c = components::ids();
    if let Some(cn) = stack.component_nbt(c.custom_name) {
        meta.custom_name = Some(super::cmd::select::text_from_tag(cn));
    }
    if let Some(ed @ Tag::Compound(fields)) = stack.component_nbt(c.entity_data) {
        let ed_id = ed.get_str("id").map(|s| s.strip_prefix("minecraft:").unwrap_or(s));
        if ed_id == Some(ent_name) {
            let mut merged = super::entity_data::save(&e, Some(&meta));
            for (k, v) in fields {
                if k != "id" {
                    merged.put(k, v.clone());
                }
            }
            super::entity_data::load(&mut e, &mut meta, &merged);
        }
    }
    let border = g.cs.world.border_of(dim).bounds_at(g.tick);
    let mut item_frames = std::mem::take(&mut g.entities.item_frames);
    let hanging = g.entities.list.iter().filter(|e| !e.removed).filter_map(|e| match &e.kind {
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) => { let (min, max) = f.bounding_box(); Some(super::entity::ai::misc_ent::HangingSnap { eid: e.eid, dim: e.dim, facing: f.facing(), is_painting: false, min, max }) }
        Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) => { let (min, max) = p.bounding_box(); Some(super::entity::ai::misc_ent::HangingSnap { eid: e.eid, dim: e.dim, facing: p.facing(), is_painting: true, min, max }) }
        _ => None,
    });
    let survives = {
        let snaps = item_frames.fill_snaps(hanging);
        if let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &e.kind {
            let w = g.dim_world(dim);
            f.survives_with(|x, y, z| w.get_block(x, y, z), border, snaps, id, dim)
        } else {
            false
        }
    };
    g.entities.item_frames = item_frames;
    if !survives {
        return;
    }
    let (snd, sound_pos, bp, has_signal) = if let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &e.kind {
        let bp = f.block_pos();
        (f.place_sound(), e.pos, BlockPos::new(bp[0], bp[1], bp[2]), f.analog_output() > 0)
    } else {
        return;
    };
    e.spawn_meta = super::entity_data::meta_frame(&e, &meta);
    g.entities.spawn(e);
    g.ent_meta.insert(id, meta);
    track::sound_near_dim(g, dim, snd, 6, sound_pos, 1.0, 1.0, None);
    g.consume_one_slot(slot, inv_slot);
    if has_signal {
        super::redstone::container_changed(g.dim_world_mut(dim), bp);
    }
}

/// Handles `S_INTERACT` on an `ItemFrame` / `GlowItemFrame` (`ItemFrame.interact`).
pub fn interact_item_frame(g: &mut Game, slot: usize, inv_slot: usize, eid: i32, eye: [f64; 3], reach: f64, stack: &Stack) {
    let Some(idx) = g.entities.slot_of(eid) else { return };
    let (dim, pos, bmin, bmax, bp) = {
        let e = &g.entities.list[idx];
        if e.removed {
            return;
        }
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &e.kind else { return };
        let (bmin, bmax) = f.bounding_box();
        (e.dim, e.pos, bmin, bmax, f.block_pos())
    };
    if dist2_to_aabb(eye, bmin, bmax) > reach * reach {
        return;
    }
    let mut meta_pkt = None;
    let out = {
        let e = &mut g.entities.list[idx];
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ItemFrame(f)) = &mut e.kind else { return };
        let res = f.interact(stack);
        match res {
            super::entity::ai::misc_ent::FrameInteractOut::Added { .. } => meta_pkt = Some(f.item_meta_frame(eid)),
            super::entity::ai::misc_ent::FrameInteractOut::Rotated { .. } => meta_pkt = Some(f.rotation_meta_frame(eid)),
            super::entity::ai::misc_ent::FrameInteractOut::Pass => {}
        }
        res
    };
    match out {
        super::entity::ai::misc_ent::FrameInteractOut::Pass => {}
        super::entity::ai::misc_ent::FrameInteractOut::Added { sound } => {
            if let Some(pkt) = meta_pkt {
                g.entities.extra.push((eid, pkt));
            }
            track::sound_near_dim(g, dim, sound, 6, pos, 1.0, 1.0, None);
            g.consume_one_slot(slot, inv_slot);
            super::redstone::container_changed(g.dim_world_mut(dim), BlockPos::new(bp[0], bp[1], bp[2]));
        }
        super::entity::ai::misc_ent::FrameInteractOut::Rotated { sound } => {
            if let Some(pkt) = meta_pkt {
                g.entities.extra.push((eid, pkt));
            }
            track::sound_near_dim(g, dim, sound, 6, pos, 1.0, 1.0, None);
            super::redstone::container_changed(g.dim_world_mut(dim), BlockPos::new(bp[0], bp[1], bp[2]));
        }
    }
}

/// Squared distance from `eye` to the closest point of an AABB.
fn dist2_to_aabb(eye: [f64; 3], min: [f64; 3], max: [f64; 3]) -> f64 {
    let mut d = 0.0;
    for i in 0..3 {
        let v = eye[i].clamp(min[i], max[i]);
        d += (eye[i] - v) * (eye[i] - v);
    }
    d
}

/// Places a `Painting` (`HangingEntityItem.useOn` + `Painting.create`).
#[allow(clippy::too_many_arguments)]
pub fn place_painting(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    dim: rine_world::DimensionId,
    ty: u16,
    clicked_pos: BlockPos,
    face: u8,
    stack: &Stack,
) {
    use super::entity::ai::misc_ent::{self, PaintingState, UtilityKind};
    if !(2..=5).contains(&face) {
        return;
    }
    let t = clicked_pos.relative(face);
    let bp = [t.x, t.y, t.z];
    let border = g.cs.world.border_of(dim).bounds_at(g.tick);
    if (bp[0] as f64) < border.0 || (bp[0] as f64 + 1.0) > border.1 || (bp[2] as f64) < border.2 || (bp[2] as f64 + 1.0) > border.3 {
        return;
    }
    let forced_variant = stack
        .component_nbt(crate::components::ids().painting_variant)
        .and_then(|tag| tag.as_str().and_then(misc_ent::painting_variant_id_by_name))
        .or_else(|| {
            stack
                .component_nbt(crate::components::ids().entity_data)
                .and_then(|ed| ed.get_str("variant"))
                .and_then(misc_ent::painting_variant_id_by_name)
        });
    let id = g.alloc_eid();
    let seed = g.tick ^ (id as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ ((bp[0] as u64) << 16) ^ ((bp[2] as u64) << 32);
    let mut item_frames = std::mem::take(&mut g.entities.item_frames);
    let created = {
        let hanging = g.entities.list.iter().filter(|e| !e.removed).filter_map(|e| match &e.kind {
            Kind::Utility(UtilityKind::ItemFrame(f)) => {
                let (min, max) = f.bounding_box();
                Some(misc_ent::HangingSnap { eid: e.eid, dim: e.dim, facing: f.facing(), is_painting: false, min, max })
            }
            Kind::Utility(UtilityKind::Painting(p)) => {
                let (min, max) = p.bounding_box();
                Some(misc_ent::HangingSnap { eid: e.eid, dim: e.dim, facing: p.facing(), is_painting: true, min, max })
            }
            _ => None,
        });
        let snaps = item_frames.fill_snaps(hanging);
        let w = g.dim_world(dim);
        PaintingState::create(bp, face, forced_variant, |x, y, z| w.get_block(x, y, z), border, snaps, id, dim, seed)
    };
    g.entities.item_frames = item_frames;
    let Some((pstate, center, rot)) = created else { return };
    let mut e = super::entity::Ent::new(id, uuid::Uuid::new_v4(), ty, Kind::Utility(UtilityKind::Painting(Box::new(pstate))), center, [0.0; 3]);
    e.dim = dim;
    e.rot = rot;
    e.spawn_data = i32::from(face);
    let mut meta = super::cmd::EntMeta::default();
    if let Some(cn) = stack.component_nbt(crate::components::ids().custom_name) {
        meta.custom_name = Some(super::cmd::select::text_from_tag(cn));
    }
    if let Some(ed) = stack.component_nbt(crate::components::ids().entity_data) {
        if let rine_protocol::nbt::Tag::Compound(fields) = ed {
            let mut merged = super::entity_data::save(&e, Some(&meta));
            for (k, v) in fields {
                if k != "id" {
                    merged.put(k, v.clone());
                }
            }
            super::entity_data::load(&mut e, &mut meta, &merged);
        }
    }
    e.spawn_meta = super::entity_data::meta_frame(&e, &meta);
    let sound_pos = e.pos;
    g.entities.spawn(e);
    g.ent_meta.insert(id, meta);
    track::sound_near_dim(g, dim, "minecraft:entity.painting.place", 6, sound_pos, 1.0, 1.0, None);
    g.consume_one_slot(slot, inv_slot);
}

/// Places an `ArmorStand` (`ArmorStandItem.useOn`).
#[allow(clippy::too_many_arguments)]
pub fn place_armor_stand(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    dim: rine_world::DimensionId,
    clicked: u16,
    clicked_pos: BlockPos,
    face: u8,
    player_yaw: f32,
    stack: &Stack,
) {
    use super::entity::ai::misc_ent::{self, ArmorStandState, UtilityKind};
    if face == 0 {
        return;
    }
    let b = &rine_data::get().blocks;
    let t = if b.has(clicked, rine_data::blocks::flag::REPLACEABLE) && !b.is_air(clicked) {
        clicked_pos
    } else {
        clicked_pos.relative(face)
    };
    let at = [t.x as f64 + 0.5, t.y as f64, t.z as f64 + 0.5];
    let bmin = [at[0] - 0.25, at[1], at[2] - 0.25];
    let bmax = [at[0] + 0.25, at[1] + 1.975, at[2] + 0.25];
    let border = g.cs.world.border_of(dim).bounds_at(g.tick);
    if bmin[0] < border.0 || bmax[0] > border.1 || bmin[2] < border.2 || bmax[2] > border.3 {
        return;
    }
    {
        let w = g.dim_world(dim);
        if misc_ent::has_block_collision(|x, y, z| w.get_block(x, y, z), bmin, bmax) {
            return;
        }
    }
    let ent_blocks = g.entities.list.iter().any(|e| {
        if e.removed || e.dim != dim {
            return false;
        }
        let (w, h) = e.size();
        if w <= 0.0 || h <= 0.0 {
            return false;
        }
        let hw = w * 0.5;
        misc_ent::aabb_intersects(bmin, bmax, [e.pos[0] - hw, e.pos[1], e.pos[2] - hw], [e.pos[0] + hw, e.pos[1] + h, e.pos[2] + hw])
    });
    if ent_blocks {
        return;
    }
    let player_blocks = g.players.iter().flatten().any(|p| {
        !p.dead
            && p.gamemode != 3
            && p.dim == dim
            && misc_ent::aabb_intersects(bmin, bmax, [p.pos[0] - 0.3, p.pos[1], p.pos[2] - 0.3], [p.pos[0] + 0.3, p.pos[1] + 1.8, p.pos[2] + 0.3])
    });
    if player_blocks {
        return;
    }
    let Some(ty) = rine_data::get().entities.id("armor_stand") else { return };
    // `ArmorStandItem.useOn`: Mth.floor((Mth.wrapDegrees(rot - 180.0F) + 22.5F) / 45.0F) * 45.0F
    let mut wrapped = (player_yaw - 180.0) % 360.0;
    if wrapped >= 180.0 {
        wrapped -= 360.0;
    }
    if wrapped < -180.0 {
        wrapped += 360.0;
    }
    let y_rot = ((wrapped + 22.5) / 45.0).floor() * 45.0;
    let id = g.alloc_eid();
    let mut e = super::entity::Ent::new(
        id,
        uuid::Uuid::new_v4(),
        ty as u16,
        Kind::Utility(UtilityKind::ArmorStand(Box::new(ArmorStandState::new()))),
        at,
        [0.0; 3],
    );
    e.dim = dim;
    e.rot = [y_rot, 0.0];
    let mut meta = super::cmd::EntMeta::default();
    if let Some(cn) = stack.component_nbt(crate::components::ids().custom_name) {
        meta.custom_name = Some(super::cmd::select::text_from_tag(cn));
    }
    if let Some(ed) = stack.component_nbt(crate::components::ids().entity_data) {
        if let rine_protocol::nbt::Tag::Compound(fields) = ed {
            let mut merged = super::entity_data::save(&e, Some(&meta));
            for (k, v) in fields {
                if k != "id" {
                    merged.put(k, v.clone());
                }
            }
            super::entity_data::load(&mut e, &mut meta, &merged);
        }
    }
    e.spawn_meta = super::entity_data::meta_frame(&e, &meta);
    g.entities.spawn(e);
    g.ent_meta.insert(id, meta);
    track::sound_near_dim(g, dim, "minecraft:entity.armor_stand.place", 4, at, 0.75, 0.8, None);
    g.consume_one_slot(slot, inv_slot);
}

/// Handles `S_INTERACT` on an `ArmorStand` (`ArmorStand.interact`).
#[allow(clippy::too_many_arguments)]
pub fn interact_armor_stand(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    eid: i32,
    eye: [f64; 3],
    reach: f64,
    location: [f64; 3],
    creative: bool,
) {
    let Some(idx) = g.entities.slot_of(eid) else { return };
    let (bmin, bmax) = {
        let e = &g.entities.list[idx];
        if e.removed {
            return;
        }
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) = &e.kind else { return };
        if stand.is_marker() {
            return;
        }
        let (w, h) = stand.dimensions();
        let hw = w * 0.5;
        ([e.pos[0] - hw, e.pos[1], e.pos[2] - hw], [e.pos[0] + hw, e.pos[1] + h, e.pos[2] + hw])
    };
    if dist2_to_aabb(eye, bmin, bmax) > reach * reach {
        return;
    }
    let Some(mut held) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.inv.slots[inv_slot].clone()) else {
        return;
    };
    let (changed, equip_pkt) = {
        let e = &mut g.entities.list[idx];
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) = &mut e.kind else { return };
        let ok = stand.interact(&mut held, location[1], creative);
        let pkt = if ok { stand.take_dirty_equipment_frame(eid) } else { None };
        (ok, pkt)
    };
    if !changed {
        return;
    }
    if let Some(pkt) = equip_pkt {
        g.entities.extra.push((eid, pkt));
    }
    if let Some(p) = g.player(slot) {
        p.inv.slots[inv_slot] = held;
        let f = p.inventory_packet();
        p.send(f);
    }
    track::equipment_changed(g, slot);
}

/// Handles `S_ATTACK` on a `Painting` (`BlockAttachedEntity.hurtServer` + `Painting.dropItem`).
pub fn attack_painting(g: &mut Game, slot: usize, idx: usize, eye: [f64; 3]) {
    let (eid, dim, bmin, bmax, bp) = {
        let e = &g.entities.list[idx];
        if e.removed {
            return;
        }
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) = &e.kind else { return };
        let (bmin, bmax) = p.bounding_box();
        (e.eid, e.dim, bmin, bmax, p.block_pos())
    };
    let creative = g.player(slot).is_some_and(|p| p.gamemode == 1);
    let reach = if creative { 8.0 } else { 6.0 };
    if dist2_to_aabb(eye, bmin, bmax) > reach * reach {
        return;
    }
    let border = g.cs.world.border_of(dim).bounds_at(g.tick);
    if (bp[0] as f64) < border.0 || (bp[0] as f64 + 1.0) > border.1 || (bp[2] as f64) < border.2 || (bp[2] as f64 + 1.0) > border.3 {
        return;
    }
    if g.ent_meta.get(&eid).is_some_and(|m| m.invulnerable) && !creative {
        return;
    }
    let entity_drops = g.rules.bool("entity_drops");
    let custom_name = g.ent_meta.get(&eid).and_then(|m| m.custom_name.as_ref()).map(|t| t.to_nbt());
    let (drop, drop_pos, sound) = {
        let e = &mut g.entities.list[idx];
        e.removed = true;
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::Painting(p)) = &e.kind else { return };
        p.drop_result(creative, entity_drops, custom_name.as_ref())
    };
    g.entities.item_frames.unregister_painting();
    track::sound_near_dim(g, dim, sound, 6, drop_pos, 1.0, 1.0, None);
    if let Some(st) = drop {
        super::entity::spawn_item_in(g, dim, drop_pos, [0.0, 0.2, 0.0], st, 10);
    }
}

/// Handles `S_ATTACK` on an `ArmorStand` (`ArmorStand.hurtServer`).
pub fn attack_armor_stand(g: &mut Game, slot: usize, idx: usize, eye: [f64; 3]) {
    let (eid, dim, pos, w, h, marker) = {
        let e = &g.entities.list[idx];
        if e.removed {
            return;
        }
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) = &e.kind else { return };
        let (w, h) = stand.dimensions();
        (e.eid, e.dim, e.pos, w, h, stand.is_marker())
    };
    if marker {
        return;
    }
    let (creative, may_build) = g.player(slot).map_or((false, false), |p| (p.gamemode == 1, p.gamemode != 2 && p.gamemode != 3));
    let reach = if creative { 8.0 } else { 6.0 };
    let hw = w * 0.5;
    let bmin = [pos[0] - hw, pos[1], pos[2] - hw];
    let bmax = [pos[0] + hw, pos[1] + h, pos[2] + hw];
    if dist2_to_aabb(eye, bmin, bmax) > reach * reach {
        return;
    }
    let border = g.cs.world.border_of(dim).bounds_at(g.tick);
    if pos[0] < border.0 || pos[0] > border.1 || pos[2] < border.2 || pos[2] > border.3 {
        return;
    }
    let invulnerable = g.ent_meta.get(&eid).is_some_and(|m| m.invulnerable);
    let entity_drops = g.rules.bool("entity_drops");
    let custom_name = g.ent_meta.get(&eid).and_then(|m| m.custom_name.as_ref()).map(|t| t.to_nbt());
    let tick = g.tick;
    let outcome = {
        let e = &mut g.entities.list[idx];
        let Kind::Utility(super::entity::ai::misc_ent::UtilityKind::ArmorStand(stand)) = &mut e.kind else { return };
        let out = stand.hurt_by_player(tick, creative, may_build, invulnerable, entity_drops, custom_name.as_ref());
        if matches!(out, super::entity::ai::misc_ent::ArmorStandHurtOut::Broken { .. }) {
            e.removed = true;
        }
        out
    };
    match outcome {
        super::entity::ai::misc_ent::ArmorStandHurtOut::Ignored => {}
        super::entity::ai::misc_ent::ArmorStandHurtOut::Wobble => {
            let pkt = out::frame(out::entity_event(eid, 32));
            track::send_to_trackers(g, eid, &pkt);
        }
        super::entity::ai::misc_ent::ArmorStandHurtOut::Broken { stand_drop, equip_drops, show_particles } => {
            track::sound_near_dim(g, dim, "minecraft:entity.armor_stand.break", 6, pos, 1.0, 1.0, None);
            if show_particles {
                let ptype = rine_data::get().registries.id("minecraft:particle_type", "minecraft:block").unwrap_or(0);
                let planks = rine_data::get().blocks.default_state("oak_planks");
                let pkt = out::frame(out::level_particles_block(
                    ptype,
                    planks,
                    false,
                    [pos[0], pos[1] + h * (2.0 / 3.0), pos[2]],
                    [(w as f32) / 4.0, (h as f32) / 4.0, (w as f32) / 4.0],
                    0.05,
                    10,
                ));
                g.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new((pos[0].floor() as i32) >> 4, (pos[2].floor() as i32) >> 4), &pkt);
            }
            let base_drop = [pos[0].floor() + 0.5, pos[1].floor() + 0.5, pos[2].floor() + 0.5];
            if let Some(st) = stand_drop {
                super::entity::spawn_item_in(g, dim, base_drop, [0.0, 0.2, 0.0], st, 10);
            }
            let above_drop = [base_drop[0], base_drop[1] + 1.0, base_drop[2]];
            for st in equip_drops {
                super::entity::spawn_item_in(g, dim, above_drop, [0.0, 0.2, 0.0], st, 10);
            }
        }
    }
}

/// Squared distance from `eye` to the closest point of the unit block cube at `pos`.
fn dist2_to_block(eye: [f64; 3], pos: BlockPos) -> f64 {
    let c = [pos.x as f64, pos.y as f64, pos.z as f64];
    let mut d = 0.0;
    for i in 0..3 {
        let v = eye[i].clamp(c[i], c[i] + 1.0);
        d += (eye[i] - v) * (eye[i] - v);
    }
    d
}

// ----------------------------------------------------------- game mode switch

/// Serverbound `change_game_mode` (F3+F4). Vanilla requires permission level 2;
/// operators in rine are level 4, so `Player.op` is the check. The codec maps
/// unknown ids to survival (`GameType.BY_ID` with `OutOfBoundsStrategy.ZERO`).
pub fn change_game_mode(g: &mut Game, slot: usize, mode: i32) {
    let Some(p) = g.player(slot) else { return };
    let name = p.name.clone();
    if g.op_level_of(&name) < 2 {
        return;
    }
    let gm = if (0..=3).contains(&mode) { mode as u8 } else { 0 };
    super::cmd::commands::gamemode::set_self(g, slot, gm);
}

// --------------------------------------------------------- advancement hooks

impl Game {
    /// Applies completed advancements: chat announcements, XP/loot/recipes/function rewards, and packet flush.
    pub fn finish_advancements(&mut self, slot: usize, completed: Vec<crate::advancements::Completed>, show_toasts: bool) {
        let show_msgs = self.rules.bool("show_advancement_messages");
        let reg = crate::advancements::registry();
        let mut announcements = Vec::new();
        let mut reward_list: Vec<crate::advancements::AdvancementRewards> = Vec::new();

        let Some(pname) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.name.clone()) else {
            return;
        };
        for c in completed {
            if let Some(def) = reg.get(c.adv_idx) {
                if def.reward_xp > 0
                    || !def.reward_loot.is_empty()
                    || !def.reward_recipes.is_empty()
                    || def.reward_function.is_some()
                {
                    reward_list.push(crate::advancements::AdvancementRewards {
                        experience: def.reward_xp,
                        loot: def.reward_loot.clone(),
                        recipes: def.reward_recipes.clone(),
                        function: def.reward_function.clone(),
                    });
                }
                if c.announce && show_msgs {
                    announcements.push(def.announcement(rine_protocol::text::Text::plain(pname.clone())));
                }
            } else if c.xp_reward > 0 {
                reward_list.push(crate::advancements::AdvancementRewards {
                    experience: c.xp_reward,
                    ..Default::default()
                });
            }
        }
        for rw in &reward_list {
            self.grant_advancement_rewards(slot, rw);
        }
        if let Some(p) = self.player(slot) {
            if let Some(pkt) = p.advancements.flush_packet(show_toasts) {
                p.send(pkt);
            }
        }
        for msg in announcements {
            self.broadcast_msg(&msg);
        }
    }

    /// Vanilla `AdvancementRewards.grant`: awards experience, rolls loot tables into inventory/world,
    /// unlocks recipes (firing `recipe_unlocked`), and executes any reward datapack function at level 2.
    pub fn grant_advancement_rewards(&mut self, slot: usize, rewards: &crate::advancements::AdvancementRewards) {
        let Some((eid, dim, pos, name)) = self
            .players
            .get(slot)
            .and_then(|o| o.as_ref())
            .map(|p| (p.eid, p.dim, p.pos, p.name.clone()))
        else {
            return;
        };
        let tick = self.tick as i64;
        if rewards.experience > 0 {
            let (xp_pkt, _) = super::cmd::commands::experience::award_points_pure(self, eid, rewards.experience, tick);
            if let Some(p) = self.player(slot) {
                p.send(xp_pkt);
            }
        }

        // 1. Loot table rewards (`AdvancementRewards.grant`)
        if !rewards.loot.is_empty() {
            let luck = self.cs.effect.attr_value(eid, super::cmd::commands::effect::ATTR_LUCK) as f32;
            let packs = super::cmd::packs::enabled_dirs(
                &self.shared.config.world_dir,
                self.cs.world.primary_extras.data_packs.as_ref(),
            );
            let mut rng = self.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64) ^ 0xA0B1_C2D3;
            let ctx = crate::components::loot_cond::LootEvalCtx {
                luck,
                time_of_day: (self.tick as i64) % 24000,
                is_raining: self.cs.world.weather.raining,
                is_thundering: self.cs.world.weather.thundering,
                dimension: Some(dim.key()),
                pos: Some([pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32]),
                entity_name: Some(&name),
                ..Default::default()
            };
            let mut inv_changed = false;
            let mut any_picked = false;
            for table_id in &rewards.loot {
                let dp_compiled = load_datapack_loot_table(&packs, table_id);
                let cat = crate::components::loot_catalog::catalog();
                let Some(compiled) = dp_compiled.as_ref().or_else(|| cat.get(table_id)) else { continue };
                let lookup = |sub: &str| -> Option<&crate::components::loot_eval::CompiledTable> { cat.get(sub) };
                let stacks = super::loot::roll_compiled_table(compiled, &ctx, &mut rng, &lookup);
                for st in stacks {
                    let rem = if let Some(p) = self.player(slot) {
                        p.inv.add(st.clone())
                    } else {
                        st.count
                    };
                    if rem < st.count {
                        inv_changed = true;
                        any_picked = true;
                    }
                    if rem > 0 {
                        let drop_stack = st.with_count(rem);
                        super::entity::spawn_item_in(self, dim, pos, [0.0, 0.2, 0.0], drop_stack, 0);
                    }
                }
            }
            if any_picked {
                super::track::sound_near_dim(
                    self,
                    dim,
                    "minecraft:entity.item.pickup",
                    super::survival::SOUND_PLAYERS,
                    pos,
                    0.2,
                    1.5,
                    None,
                );
            }
            if inv_changed {
                if let Some(p) = self.player(slot) {
                    let pkt = p.inventory_packet();
                    p.send(pkt);
                }
            }
        }

        // 2. Recipe rewards (`ServerPlayer.awardRecipesByKey` -> `CriteriaTriggers.RECIPE_UNLOCKED`)
        if !rewards.recipes.is_empty() {
            let rec_keys: Vec<&str> = rewards.recipes.iter().map(String::as_str).collect();
            if let Some(p) = self.player(slot) {
                let (_added, pkt) = p.recipe_book.award_recipe_keys(&rec_keys, true);
                if let Some(frame) = pkt {
                    p.send(frame);
                }
            }
            for rec in &rewards.recipes {
                self.check_recipe_unlocked_advancements(slot, rec);
            }
        }

        // 3. Datapack function reward (`ServerFunctionManager.execute` with suppressed level-2 source)
        if let Some(fn_id) = &rewards.function {
            if self.cs.function.functions.is_empty() {
                super::cmd::commands::function::reload(self);
            }
            if let Some(cmd_fn) = self.cs.function.functions.get(fn_id).cloned() {
                if let Some(mut src) = super::cmd::source::Source::player(self, slot) {
                    src.silent = true;
                    src.level = 2;
                    if let Ok(inst) = cmd_fn.instantiate(self, None) {
                        super::cmd::exec::in_context(self, |g| super::cmd::exec::queue_function(g, inst, src, None));
                    }
                }
            }
        }
    }

    pub fn on_adv_join(&mut self, slot: usize) {
        let Some(p) = self.player(slot) else { return };
        p.advancements = crate::advancements::PlayerAdvancements::take_preloaded(p.uuid);
        p.stats = crate::stats::PlayerStats::take_preloaded(p.uuid);
        if let Some(pkt) = p.advancements.flush_packet(false) {
            p.send(pkt);
        }
    }

    pub fn save_all_advancements(&mut self, sync: bool) {
        let dir = self.shared.config.world_dir.clone();
        for p in self.players.iter_mut().flatten() {
            crate::advancements::save_for(&dir, p.uuid, &mut p.advancements, sync, false, |job| {
                super::world::spawn_background(job)
            });
        }
    }

    pub(super) fn flush_adv(&mut self, slot: usize, completed: Vec<crate::advancements::Completed>) {
        if !completed.is_empty() {
            self.finish_advancements(slot, completed, true);
        } else if let Some(p) = self.player(slot) {
            if let Some(pkt) = p.advancements.flush_packet(true) {
                p.send(pkt);
            }
        }
    }

    pub fn check_inventory_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let slots = p.inv.slots.clone();
        let c = p.advancements.on_inventory_changed(&slots);
        self.flush_adv(slot, c);
    }

    pub fn check_kill_advancements(&mut self, slot: usize, entity_type: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_kill_entity(entity_type);
        self.flush_adv(slot, c);
    }

    pub fn check_placed_block_advancements(&mut self, slot: usize, state: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_placed_block(state);
        self.flush_adv(slot, c);
    }

    pub fn check_consume_advancements(&mut self, slot: usize, item: u32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_consume_item(item);
        self.flush_adv(slot, c);
    }

    pub fn check_consume_stack_advancements(&mut self, slot: usize, stack: &Stack) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_consume_item_stack(stack);
        self.flush_adv(slot, c);
    }

    pub fn check_bucket_advancements(&mut self, slot: usize, item: u32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_filled_bucket(item);
        self.flush_adv(slot, c);
    }

    pub fn check_bucket_stack_advancements(&mut self, slot: usize, stack: &Stack) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_filled_bucket_stack(stack);
        self.flush_adv(slot, c);
    }

    pub fn check_kill_ctx_advancements(&mut self, slot: usize, _entity_type: u16, ctx: &crate::advancements::KillCtx) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_kill_entity_ctx(ctx);
        self.flush_adv(slot, c);
    }

    pub fn check_item_used_on_block_ctx_advancements(
        &mut self,
        slot: usize,
        block_state: u16,
        stack: &Stack,
        smokey: bool,
        biome_id: u16,
    ) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_item_used_on_block_ctx(block_state, stack, smokey, biome_id);
        self.flush_adv(slot, c);
    }

    pub fn check_allay_drop_item_on_block_advancements(
        &mut self,
        slot: usize,
        block_state: u16,
        stack: &Stack,
        smokey: bool,
        biome_id: u16,
    ) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_allay_drop_item_on_block(block_state, stack, smokey, biome_id);
        self.flush_adv(slot, c);
    }

    pub fn check_player_generates_container_loot_advancements(&mut self, slot: usize, loot_table: &str) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_player_generates_container_loot(loot_table);
        self.flush_adv(slot, c);
    }

    pub fn check_player_interacted_with_entity_advancements(&mut self, slot: usize, stack: &Stack, entity_ty: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_player_interacted_with_entity(stack, entity_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_player_sheared_equipment_advancements(&mut self, slot: usize, stack: &Stack, entity_ty: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_player_sheared_equipment(stack, entity_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_thrown_item_picked_up_by_entity_advancements(&mut self, slot: usize, stack: &Stack, entity_ty: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_thrown_item_picked_up_by_entity(stack, entity_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_thrown_item_picked_up_by_player_advancements(&mut self, slot: usize, stack: &Stack, thrower_ty: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_thrown_item_picked_up_by_player(stack, thrower_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_lightning_strike_advancements(&mut self, slot: usize, lightning_ty: u16, bystanders: &[u16]) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_lightning_strike_bystanders(lightning_ty, bystanders);
        self.flush_adv(slot, c);
    }

    pub fn check_trade_ctx_advancements(&mut self, slot: usize, player_y: f64, villager_ty: Option<u16>, item: Option<&Stack>) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_villager_trade_ctx(player_y, villager_ty, item);
        self.flush_adv(slot, c);
    }

    pub fn check_slept_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_slept_in_bed();
        if !c.is_empty() {
            self.finish_advancements(slot, c, true);
        }
    }

    pub fn check_totem_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_used_totem();
        if !c.is_empty() {
            self.finish_advancements(slot, c, true);
        }
    }

    pub fn check_bred_animals_advancements(&mut self, slot: usize, parent_ty: u16, partner_ty: u16, child_ty: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_bred_animals(parent_ty, partner_ty, child_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_tame_animal_advancements(&mut self, slot: usize, entity_ty: u16, variant: i32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_tame_animal(entity_ty, variant);
        self.flush_adv(slot, c);
    }

    pub fn check_fishing_advancements(&mut self, slot: usize, rod_item: u32, caught_item: u32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_fishing_rod_hooked(rod_item, caught_item);
        self.flush_adv(slot, c);
    }

    pub fn check_fishing_ctx_advancements(&mut self, slot: usize, rod: &Stack, item: &Stack, hooked_entity_ty: Option<u16>) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_fishing_rod_hooked_ctx(rod, item, hooked_entity_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_trade_advancements(&mut self, slot: usize, player_y: f64) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_villager_trade(player_y);
        self.flush_adv(slot, c);
    }
    pub fn check_enchanted_item_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_enchanted_item();
        self.flush_adv(slot, c);
    }
    pub fn check_brewed_potion_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_brewed_potion();
        self.flush_adv(slot, c);
    }
    pub fn check_construct_beacon_advancements(&mut self, slot: usize, levels: i32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_construct_beacon(levels);
        self.flush_adv(slot, c);
    }

    pub fn check_entity_killed_player_advancements(&mut self, slot: usize, attacker_ty: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_entity_killed_player(attacker_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_entity_hurt_player_advancements(&mut self, slot: usize, blocked: bool, is_projectile: bool) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_entity_hurt_player(blocked, is_projectile);
        self.flush_adv(slot, c);
    }

    pub fn check_player_hurt_entity_advancements(
        &mut self,
        slot: usize,
        direct_entity_ty: u16,
        is_projectile: bool,
        dealt: f32,
        is_mace_smash: bool,
    ) {
        self.check_player_hurt_entity_target_advancements(slot, None, direct_entity_ty, is_projectile, dealt, is_mace_smash);
    }

    pub fn check_player_hurt_entity_target_advancements(
        &mut self,
        slot: usize,
        target_entity_ty: Option<u16>,
        direct_entity_ty: u16,
        is_projectile: bool,
        dealt: f32,
        is_mace_smash: bool,
    ) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_player_hurt_entity_ctx(target_entity_ty, direct_entity_ty, is_projectile, dealt, is_mace_smash);
        self.flush_adv(slot, c);
    }

    pub fn check_started_riding_advancements(&mut self, slot: usize, vehicle_ty: u16) {
        let Some((dim_id, pos)) = self.players.get(slot).and_then(|o| o.as_ref()).filter(|p| p.gamemode != 3).map(|p| (p.dim as u8, p.pos)) else { return };
        let ctx = crate::advancements::PlayerLocationCtx {
            dim: dim_id,
            pos,
            vehicle_ty: Some(vehicle_ty),
            ..Default::default()
        };
        let completed = self.player(slot).map_or_else(Vec::new, |p| p.advancements.on_started_riding(&ctx));
        self.flush_adv(slot, completed);
    }

    pub fn check_proj_hurt_mob_advancements(&mut self, owner_eid: i32, target_ty: u16, kind: super::projectile::ArrowKind, dmg: f32) {
        if let Some(&slot) = self.by_eid.get(&owner_eid) {
            let ename = match kind {
                super::projectile::ArrowKind::Normal | super::projectile::ArrowKind::Tipped(_) => "arrow",
                super::projectile::ArrowKind::Spectral => "spectral_arrow",
                super::projectile::ArrowKind::Trident => "trident",
            };
            if let Some(ty) = rine_data::get().entities.id(ename) {
                self.check_player_hurt_entity_target_advancements(slot, Some(target_ty), ty as u16, true, dmg, false);
            }
        }
    }

    pub fn check_summoned_entity_advancements(&mut self, dim: rine_world::DimensionId, pos: [f64; 3], radius: f64, entity_ty: u16) {
        let slots: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter_map(|(i, o)| {
                let p = o.as_ref()?;
                if p.dead || p.gamemode == 3 || p.dim != dim {
                    return None;
                }
                let ok = (p.pos[0] - pos[0]).abs() <= radius
                    && (p.pos[1] - pos[1]).abs() <= radius
                    && (p.pos[2] - pos[2]).abs() <= radius;
                ok.then_some(i)
            })
            .collect();
        for slot in slots {
            if let Some(p) = self.player(slot) {
                let c = p.advancements.on_summoned_entity(entity_ty);
                self.flush_adv(slot, c);
            }
        }
    }

    pub fn check_effects_changed_advancements(&mut self, slot: usize, active_mask: u64) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_effects_changed(active_mask);
        self.flush_adv(slot, c);
    }

    pub fn check_effects_changed_ctx_advancements(
        &mut self,
        slot: usize,
        active_mask: u64,
        active_effects: &[(u16, i32, i32)],
        source_entity_ty: Option<u16>,
    ) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_effects_changed_ctx(active_mask, active_effects, source_entity_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_item_used_on_block_advancements(&mut self, slot: usize, block_state: u16, item: u32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_item_used_on_block(block_state, item);
        self.flush_adv(slot, c);
    }

    pub fn check_crafter_recipe_advancements(&mut self, pos: BlockPos, result_item: u32, ingredients: &[u32]) {
        self.check_crafter_recipe_advancements_in(rine_world::DimensionId::Overworld, pos, result_item, ingredients);
    }

    /// Vanilla `CrafterBlock.dispenseItem`: dimension-aware `crafter_recipe_crafted` trigger
    /// (`AABB.ofSize(centerPos, 17.0, 17.0, 17.0)` -> half-extent 8.5).
    pub fn check_crafter_recipe_advancements_in(
        &mut self,
        dim: rine_world::DimensionId,
        pos: BlockPos,
        result_item: u32,
        ingredients: &[u32],
    ) {
        let cx = pos.x as f64 + 0.5;
        let cy = pos.y as f64 + 0.5;
        let cz = pos.z as f64 + 0.5;
        for slot in 0..self.players.len() {
            let eligible = self.players[slot].as_ref().is_some_and(|p| {
                !p.dead
                    && p.gamemode != 3
                    && p.dim == dim
                    && (p.pos[0] - cx).abs() <= 8.5
                    && (p.pos[1] - cy).abs() <= 8.5
                    && (p.pos[2] - cz).abs() <= 8.5
            });
            if eligible {
                if let Some(p) = self.player(slot) {
                    let c = p.advancements.on_crafter_recipe_crafted(result_item, ingredients);
                    self.flush_adv(slot, c);
                }
            }
        }
    }

    pub fn check_recipe_crafted_advancements(&mut self, slot: usize, result_item: u32, ingredients: &[u32]) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_recipe_crafted(result_item, ingredients);
        self.flush_adv(slot, c);
    }

    pub fn check_spear_mobs_advancements(&mut self, slot: usize, count: i32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_spear_mobs(count);
        self.flush_adv(slot, c);
    }

    pub fn check_recipe_unlocked_advancements(&mut self, slot: usize, recipe_id: &str) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_recipe_unlocked(recipe_id);
        self.flush_adv(slot, c);
    }

    pub fn check_used_ender_eye_advancements(&mut self, slot: usize, distance_sq: f64) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_used_ender_eye(distance_sq);
        self.flush_adv(slot, c);
    }

    pub fn check_cured_zombie_villager_advancements(&mut self, slot: usize, zombie_ty: u16, villager_ty: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_cured_zombie_villager(zombie_ty, villager_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_item_durability_changed_advancements(&mut self, slot: usize, stack: &Stack, new_damage: i32, delta: i32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_item_durability_changed(stack, new_damage, delta);
        self.flush_adv(slot, c);
    }

    pub fn check_levitation_advancements(&mut self, slot: usize, start_pos: [f64; 3], cur_pos: [f64; 3], duration_ticks: i32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_levitation(start_pos, cur_pos, duration_ticks);
        self.flush_adv(slot, c);
    }

    pub fn check_nether_travel_advancements(&mut self, slot: usize, entered_pos: [f64; 3], exit_pos: [f64; 3]) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_nether_travel(entered_pos, exit_pos);
        self.flush_adv(slot, c);
    }

    pub fn check_fall_from_height_advancements(&mut self, slot: usize, dim: u8, start_pos: [f64; 3], end_pos: [f64; 3]) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_fall_from_height(dim, start_pos, end_pos);
        self.flush_adv(slot, c);
    }

    pub fn check_fall_after_explosion_advancements(
        &mut self,
        slot: usize,
        dim: u8,
        start_pos: [f64; 3],
        end_pos: [f64; 3],
        cause_ty: Option<u16>,
    ) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_fall_after_explosion(dim, start_pos, end_pos, cause_ty);
        self.flush_adv(slot, c);
    }

    pub fn check_shot_crossbow_advancements(&mut self, slot: usize, stack: &Stack) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_shot_crossbow(stack);
        self.flush_adv(slot, c);
    }

    pub fn check_using_item_advancements(&mut self, slot: usize, stack: &Stack) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_using_item(stack);
        self.flush_adv(slot, c);
    }

    pub fn check_slide_down_block_advancements(&mut self, slot: usize, block_state: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_slide_down_block(block_state);
        self.flush_adv(slot, c);
    }

    pub fn check_block_use_advancements(&mut self, slot: usize, block_state: u16, stack: &Stack, is_default: bool, smokey: bool, biome_id: u16) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let mut c = p.advancements.on_any_block_use(block_state, stack, smokey, biome_id);
        if is_default {
            c.extend(p.advancements.on_default_block_use(block_state, stack, smokey, biome_id));
        }
        self.flush_adv(slot, c);
    }

    pub fn check_killed_by_arrow_advancements(&mut self, slot: usize, victim_types: &[u16], weapon: Option<&Stack>) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_killed_by_arrow(victim_types, weapon);
        self.flush_adv(slot, c);
    }

    pub fn check_target_hit_advancements(&mut self, slot: usize, signal: i32, proj_ty: u16, player_pos: [f64; 3], target_pos: [f64; 3]) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_target_hit(signal, proj_ty, player_pos, target_pos);
        self.flush_adv(slot, c);
    }

    pub fn check_channeled_lightning_advancements(&mut self, slot: usize, victim_types: &[u16]) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_channeled_lightning(victim_types);
        self.flush_adv(slot, c);
    }

    /// Per-tick advancement evaluation (`ServerPlayer.tick` / `BlockState.entityInside`):
    /// checks `enter_block`, `slide_down_block`, and `tick` with zero heap allocation on idle ticks.
    pub fn tick_advancements_tick(&mut self) {
        let blocks = &rine_data::get().blocks;
        for slot in 0..self.players.len() {
            let Some((dim, pos, vel, on_ground)) = self
                .players
                .get(slot)
                .and_then(|o| o.as_ref())
                .filter(|p| !p.dead && p.gamemode != 3)
                .map(|p| (p.dim, p.pos, p.vel, p.on_ground))
            else {
                continue;
            };
            let (bx, by, bz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
            let w = self.dim_world(dim);
            let feet_st = w.get_block(bx, by, bz);
            let head_st = w.get_block(bx, by + 1, bz);
            let mut honey_slide = 0u16;
            if !on_ground && vel[1] < -0.05 {
                for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let ns = w.get_block(bx + dx, by, bz + dz);
                    if !blocks.is_air(ns) && blocks.block_of(ns).name == "minecraft:honey_block" {
                        honey_slide = ns;
                        break;
                    }
                }
            }
            let vehicle_in_lava = self
                .players
                .get(slot)
                .and_then(|o| o.as_ref())
                .and_then(|p| super::survival::anticheat::vehicle_of_eid(self, p.eid))
                .and_then(|veid| self.entities.get(veid))
                .is_some_and(|ve| {
                    let (vx, vy, vz) = (ve.pos[0].floor() as i32, ve.pos[1].floor() as i32, ve.pos[2].floor() as i32);
                    let vst = self.dim_world(ve.dim).get_block(vx, vy, vz);
                    blocks.has(vst, rine_data::blocks::flag::LAVA)
                });
            let mut completed = Vec::new();
            if let Some(p) = self.player(slot) {
                completed.extend(p.advancements.on_tick());
                if !blocks.is_air(feet_st) {
                    completed.extend(p.advancements.on_enter_block(feet_st));
                }
                if head_st != feet_st && !blocks.is_air(head_st) {
                    completed.extend(p.advancements.on_enter_block(head_st));
                }
                if honey_slide != 0 {
                    completed.extend(p.advancements.on_slide_down_block(honey_slide));
                }
                // Vanilla `ServerPlayer.trackEnteredOrExitedLavaOnVehicle` (`minecraft:ride_entity_in_lava`)
                if vehicle_in_lava {
                    if let Some(start) = p.entered_lava_vehicle_pos {
                        completed.extend(p.advancements.on_ride_entity_in_lava(dim as u8, start, pos));
                    } else {
                        p.entered_lava_vehicle_pos = Some(pos);
                    }
                } else {
                    p.entered_lava_vehicle_pos = None;
                }
            }
            if !completed.is_empty() {
                self.finish_advancements(slot, completed, true);
            } else if let Some(p) = self.player(slot) {
                if let Some(pkt) = p.advancements.flush_packet(true) {
                    p.send(pkt);
                }
            }
        }
    }

    pub fn tick_advancements_second(&mut self) {
        let blocks = &rine_data::get().blocks;
        for slot in 0..self.players.len() {
            let Some((eid, dim, pos, held)) = self
                .players
                .get(slot)
                .and_then(|o| o.as_ref())
                .filter(|p| !p.dead && p.gamemode != 3)
                .map(|p| (p.eid, p.dim, p.pos, p.held))
            else {
                continue;
            };
            let vehicle_eid = super::survival::anticheat::vehicle_of_eid(self, eid);
            let (bx, by, bz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
            let w = self.dim_world(dim);
            let feet_state = w.get_block(bx, by, bz);
            let stepping_on_state = w.get_block(bx, (pos[1] - 0.2).floor() as i32, bz);
            let fluid_state = if blocks.has(feet_state, rine_data::blocks::flag::WATER)
                || blocks.has(feet_state, rine_data::blocks::flag::LAVA)
            {
                feet_state
            } else {
                0
            };
            let mut smokey = false;
            for dy in 1..=5 {
                let bs = w.get_block(bx, by - dy, bz);
                let bname = blocks.block_of(bs).name.as_str();
                if (bname == "minecraft:campfire" || bname == "minecraft:soul_campfire")
                    && blocks.get_prop(bs, "lit") == Some("true")
                {
                    smokey = true;
                    break;
                }
                if blocks.has(bs, rine_data::blocks::flag::FULL_CUBE) && bname != "minecraft:hay_block" {
                    break;
                }
            }
            let (biome_id, chunk_structures) = w
                .chunks
                .get(&rine_world::ChunkPos::new(bx >> 4, bz >> 4))
                .map_or((0u16, Vec::new()), |c| {
                    let mut st: Vec<String> = Vec::new();
                    for (id, _) in &c.chunk.structures.starts {
                        if !st.contains(id) {
                            st.push(id.clone());
                        }
                    }
                    for (id, refs) in &c.chunk.structures.references {
                        if !refs.is_empty() && !st.contains(id) {
                            st.push(id.clone());
                        }
                    }
                    (c.chunk.biome_at(bx & 15, by, bz & 15) as u16, st)
                });
            let structure_refs: Vec<&str> = chunk_structures.iter().map(String::as_str).collect();
            let dim_id = dim.index() as u8;
            let vehicle_ty = vehicle_eid.and_then(|ve| self.entities.get(ve).map(|e| e.ty));
            let active_effs: Vec<(u16, i32, i32)> = self
                .cs
                .effect
                .active_effects(eid)
                .iter()
                .filter_map(|e| {
                    let id = rine_data::get().registries.find("minecraft:mob_effect")?.id_with_default_ns(&e.id)? as u16;
                    Some((id, e.amp, e.dur))
                })
                .collect();
            let equip_stacks: Option<[Stack; 6]> = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
                [
                    p.inv.slots[5].clone(),
                    p.inv.slots[6].clone(),
                    p.inv.slots[7].clone(),
                    p.inv.slots[8].clone(),
                    p.inv.hotbar(held).clone(),
                    p.inv.slots[45].clone(),
                ]
            });
            let mut completed = Vec::new();
            if let (Some(p), Some(eq)) = (self.player(slot), equip_stacks.as_ref()) {
                let ctx = crate::advancements::PlayerLocationCtx {
                    dim: dim_id,
                    pos,
                    biome_id,
                    feet_state,
                    stepping_on_state,
                    fluid_state,
                    smokey,
                    vehicle_ty,
                    structures: &structure_refs,
                    equipment: [Some(&eq[0]), Some(&eq[1]), Some(&eq[2]), Some(&eq[3]), Some(&eq[4]), Some(&eq[5])],
                    effects: &active_effs,
                };
                completed.extend(p.advancements.on_location_ctx(&ctx));
                completed.extend(p.advancements.on_tick_ctx(&ctx));
            }
            if !completed.is_empty() {
                self.finish_advancements(slot, completed, true);
            } else if let Some(p) = self.player(slot) {
                if let Some(pkt) = p.advancements.flush_packet(true) {
                    p.send(pkt);
                }
            }
        }
    }

    /// Vanilla `CarvedPumpkinBlock.trySpawnGolem` & `WitherSkullBlock.checkSpawn`.
    pub fn try_spawn_golem_at(&mut self, pos: BlockPos, placed: u16) {
        self.try_spawn_golem_at_dim(rine_world::DimensionId::Overworld, pos, placed);
    }

    pub fn try_spawn_golem_at_dim(&mut self, dim: rine_world::DimensionId, pos: BlockPos, placed: u16) {
        use crate::item_use::GolemSpawn as Gs;
        let Some(m) = crate::item_use::match_golem_pattern(pos, placed, |bp| self.dim_world(dim).get_block(bp.x, bp.y, bp.z)) else { return };
        if matches!(m, Gs::Wither { .. }) && (self.cs.world.difficulty == Some(0) || pos.y < dim.min_y()) { return; }
        let (ent_name, blocks, spawn_pos, chest, wither_yaw) = match m {
            Gs::SnowGolem { blocks, spawn_pos } => ("snow_golem", blocks, spawn_pos, None, None),
            Gs::IronGolem { blocks, spawn_pos } => ("iron_golem", blocks, spawn_pos, None, None),
            Gs::CopperGolem { blocks, spawn_pos, chest_pos, chest_state } => ("copper_golem", blocks, spawn_pos, Some((chest_pos, chest_state)), None),
            Gs::Wither { blocks, spawn_pos, forwards_x } => ("wither", blocks, spawn_pos, None, Some(if forwards_x { 0.0_f32 } else { 90.0_f32 })),
        };
        let is_wither = wither_yaw.is_some();
        for &bp in &blocks {
            let old = self.dim_world(dim).get_block(bp.x, bp.y, bp.z);
            self.dim_world_mut(dim).set_block(bp, 0);
            let f = out::frame(out::level_event(2001, bp, old as i32));
            self.send_chunk_viewers_dim(dim, rine_world::ChunkPos::new(bp.x >> 4, bp.z >> 4), &f);
        }
        if let Some((cp, cst)) = chest { self.dim_world_mut(dim).set_block(cp, cst); }
        let Some(ty) = rine_data::get().entities.id(ent_name) else { return };
        let y_off = if is_wither { 0.55 } else { 0.05 };
        let yaw = wither_yaw.unwrap_or(0.0);
        let spawn_xyz = [spawn_pos.x as f64 + 0.5, spawn_pos.y as f64 + y_off, spawn_pos.z as f64 + 0.5];
        let id = self.spawn_placed_entity_in(dim, ty as u16, spawn_xyz, yaw, 0);
        if is_wither {
            if let Some(i) = self.entities.slot_of(id) {
                if let super::entity::Kind::Mob(ref mut mob) = self.entities.list[i].kind {
                    mob.y_body_rot = yaw;
                    mob.wither_make_invulnerable();
                }
            }
        }
        for bp in blocks {
            super::redstone::placed_dim(self, dim, bp);
        }
        let radius = if is_wither { 50.0 } else { 5.0 };
        self.check_summoned_entity_advancements(dim, spawn_xyz, radius, ty as u16);
    }
}

/// Loads and compiles a datapack loot table JSON (`data/<ns>/loot_table/<path>.json`) for advancement rewards.
fn load_datapack_loot_table(packs: &[std::path::PathBuf], id: &str) -> Option<crate::components::loot_eval::CompiledTable> {
    let (ns, path) = id.split_once(':').unwrap_or(("minecraft", id));
    for pack in packs.iter().rev() {
        let p = pack.join("data").join(ns).join("loot_table").join(format!("{path}.json"));
        if let Ok(text) = std::fs::read_to_string(&p) {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                return Some(crate::components::loot_eval::CompiledTable::parse(&val));
            }
        }
    }
    None
}

/// Handles `S_INTERACT` on Boats, Minecarts, and Cushions (furnace fuel, container open, or mount).
pub fn interact_vehicle(g: &mut Game, slot: usize, inv_slot: usize, eid: i32, eye: [f64; 3], reach: f64, stack: &Stack) -> bool {
    use super::entity::ai::misc_ent::UtilityKind;
    use super::entity::ai::vehicle::MinecartKind;
    let Some(idx) = g.entities.slot_of(eid) else { return false };
    let (epos, is_target) = {
        let e = &g.entities.list[idx];
        let ok = matches!(e.kind, Kind::Boat(_) | Kind::Minecart(_) | Kind::Utility(UtilityKind::Cushion(_)));
        (e.pos, ok)
    };
    if !is_target { return false; }
    let d2 = (epos[0] - eye[0]).powi(2) + (epos[1] - eye[1]).powi(2) + (epos[2] - eye[2]).powi(2);
    if d2 > reach * reach { return true; }
    let Some((peid, ppos, sneaking)) = g.player(slot).map(|p| (p.eid, p.pos, p.sneaking)) else { return true };
    match &mut g.entities.list[idx].kind {
        Kind::Minecart(mc) => match mc.kind {
            MinecartKind::Furnace => {
                if mc.add_coal_fuel(epos, ppos, stack.item) {
                    let pkt = mc.display_meta_frame(eid);
                    g.consume_one_slot(slot, inv_slot);
                    track::send_to_trackers(g, eid, &pkt);
                }
                return true;
            }
            MinecartKind::Chest => {
                super::containers::open_entity_container(g, slot, eid, 27, rine_protocol::text::Text::key("entity.minecraft.chest_minecart"));
                return true;
            }
            MinecartKind::Hopper => {
                super::containers::open_entity_container(g, slot, eid, 5, rine_protocol::text::Text::key("entity.minecraft.hopper_minecart"));
                return true;
            }
            _ => {}
        },
        Kind::Boat(b) if b.has_chest && sneaking => {
            super::containers::open_entity_container(g, slot, eid, 27, rine_protocol::text::Text::key("container.chestBoat"));
            return true;
        }
        _ => {}
    }
    let vty = g.entities.get(eid).map(|e| e.ty);
    let players = &g.players;
    let mounted = super::entity::ai::systems::effects::mount_entity(&mut g.entities, |id| players.iter().flatten().any(|p| p.eid == id), peid, eid);
    if mounted {
        if let Some(ty) = vty { g.check_started_riding_advancements(slot, ty); }
    }
    true
}

/// Handles `S_ATTACK` on Boats and Minecarts (`VehicleEntity.hurtServer`).
pub fn attack_vehicle(g: &mut Game, slot: usize, eid: i32) -> bool {
    let Some(idx) = g.entities.slot_of(eid) else { return false };
    let (dim, pos, ty, is_vehicle) = {
        let e = &g.entities.list[idx];
        if e.removed { return false; }
        (e.dim, e.pos, e.ty, matches!(e.kind, Kind::Boat(_) | Kind::Minecart(_)))
    };
    if !is_vehicle { return false; }
    let Some((eye, creative, spectator)) = g.player(slot).map(|p| (p.eye(), p.gamemode == 1, p.gamemode == 3)) else { return true };
    if spectator { return true; }
    let reach = if creative { 8.0 } else { 6.0 };
    if (pos[0] - eye[0]).powi(2) + (pos[1] - eye[1]).powi(2) + (pos[2] - eye[2]).powi(2) > reach * reach { return true; }
    let entity_drops = g.rules.bool("entity_drops");
    let ent_name = rine_data::get().entities.get(ty as u32).map_or("", |e| e.name.as_str());
    let out = {
        let e = &mut g.entities.list[idx];
        let (mut dmg_acc, mut hdir) = match &e.kind {
            Kind::Boat(b) => (b.damage, b.hurt_dir.clamp(-1, 1) as i8),
            Kind::Minecart(mc) => (mc.damage, 1i8),
            _ => return false,
        };
        let res = super::entity::ai::systems::riding::hurt_vehicle(eid, ent_name, &mut dmg_acc, &mut hdir, 4.0, creative, entity_drops);
        match &mut e.kind {
            Kind::Boat(b) => { b.damage = dmg_acc; b.hurt_dir = i32::from(hdir); b.hurt_time = 10; }
            Kind::Minecart(mc) => { mc.damage = dmg_acc; }
            _ => {}
        }
        if res.destroyed { e.removed = true; }
        res
    };
    track::send_to_trackers(g, eid, &out.meta_frame);
    if out.destroyed {
        if let Some(st) = out.drop_item {
            super::entity::spawn_item_in(g, dim, [pos[0], pos[1] + 0.25, pos[2]], [0.0, 0.2, 0.0], st, 10);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inv_with(entries: &[(usize, u32, i32)]) -> Inventory {
        let mut inv = Inventory::default();
        for &(s, item, n) in entries {
            inv.slots[s] = Stack::new(item, n);
        }
        inv
    }

    #[test]
    fn hotbar_hit_only_selects() {
        let mut inv = inv_with(&[(38, 7, 3)]);
        let before = inv.slots.clone();
        let (held, changed) = pick_into(&mut inv, 0, Stack::new(7, 1), true);
        assert_eq!((held, changed), (2, false));
        assert_eq!(inv.slots, before);
    }

    #[test]
    fn main_hit_moves_into_suitable_hotbar_slot() {
        // held slot 0 is occupied, slot 1 is empty: the main stack goes to hotbar 1
        let mut inv = inv_with(&[(36, 5, 1), (20, 7, 9)]);
        let (held, changed) = pick_into(&mut inv, 0, Stack::new(7, 1), false);
        assert_eq!((held, changed), (1, true));
        assert_eq!(inv.slots[37], Stack::new(7, 9));
        assert_eq!(inv.slots[20], Stack::EMPTY);
        assert_eq!(inv.slots[36], Stack::new(5, 1));
    }

    #[test]
    fn creative_miss_with_full_hotbar_replaces_selected_and_moves_old_item() {
        let mut entries: Vec<(usize, u32, i32)> = (0..9).map(|i| (36 + i, 100 + i as u32, 1)).collect();
        entries.push((10, 0, 0));
        let mut inv = inv_with(&entries[..9]);
        let (held, changed) = pick_into(&mut inv, 4, Stack::new(55, 1), true);
        assert_eq!((held, changed), (4, true));
        assert_eq!(inv.slots[40], Stack::new(55, 1));
        // old selected item goes to the first empty slot in vanilla order: main 9
        assert_eq!(inv.slots[9], Stack::new(104, 1));
    }

    #[test]
    fn survival_miss_changes_nothing() {
        let mut inv = inv_with(&[(36, 5, 1)]);
        let before = inv.slots.clone();
        let (held, changed) = pick_into(&mut inv, 3, Stack::new(9, 1), false);
        assert_eq!((held, changed), (3, false));
        assert_eq!(inv.slots, before);
    }

    #[test]
    fn pick_into_distinguishes_container_components() {
        rine_data::init();
        let barrel = rine_data::get().items.by_name("barrel").unwrap().id;
        let diamond = rine_data::get().items.by_name("diamond").unwrap().id;
        let c = components::ids();
        let mut inv = inv_with(&[(36, barrel, 1)]);
        let mut filled = Stack::new(barrel, 1);
        filled.set_component_nbt(c.container, Stack::container_tag(&[Stack::new(diamond, 5)]));
        let (held, changed) = pick_into(&mut inv, 0, filled.clone(), true);
        // Must not select the empty barrel in slot 0; places filled barrel in empty hotbar slot 1.
        assert_eq!((held, changed), (1, true));
        assert_eq!(inv.slots[37], filled);
        assert_eq!(inv.slots[36], Stack::new(barrel, 1));
    }

    #[test]
    fn armor_stand_and_painting_live_game_integration() {
        use std::sync::{atomic::{AtomicBool, AtomicUsize}, Arc};
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-dec-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        let config = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = Arc::new(crate::net::Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, Arc::new(AtomicBool::new(true)));
        let stone = rine_data::get().blocks.default_state("stone");
        for cx in -1..=1 {
            for cz in -1..=1 {
                let cp = rine_world::ChunkPos::new(cx, cz);
                let mut c = rine_world::Chunk::new(cp);
                for x in 0..16 { for z in 0..16 { c.set_raw(x, 63, z, stone); } }
                c.finish_bulk();
                g.world.chunks.insert(cp, super::super::world::ChunkSlot { chunk: Box::new(c), frame: None, forget_frame: None, viewers: Vec::new(), idle_since: 0, uid: 1 });
            }
        }
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = shared.new_players.send(crate::net::NewPlayer {
            uuid: uuid::Uuid::new_v4(),
            name: "Tester".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 8, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let pslot = g.players.iter().flatten().next().unwrap().slot;
        while g.tick < 20 {
            g.do_tick();
        }
        let items = &rine_data::get().items;
        let painting_item = items.by_name("painting").unwrap().id;
        let stand_item = items.by_name("armor_stand").unwrap().id;
        let chest_item = items.by_name("diamond_chestplate").unwrap().id;

        for x in 4..=5 {
            for y in 65..=66 {
                crate::game::redstone::set_block(&mut g, BlockPos::new(x, y, 0), stone);
            }
        }
        for x in 3..=7 {
            for y in 65..=68 {
                for z in 1..=4 {
                    crate::game::redstone::set_block(&mut g, BlockPos::new(x, y, z), 0);
                }
            }
        }
        if let Some(p) = g.player(pslot) {
            p.pos = [4.5, 65.0, 2.5];
            p.gamemode = 0;
            p.held = 0;
            p.inv.slots[36] = Stack::new(painting_item, 2);
            p.inv.slots[37] = Stack::new(stand_item, 2);
            p.inv.slots[38] = Stack::new(chest_item, 1);
        }

        // 1. Place Painting on south face (3) of (4, 65, 0) -> 2x2 placeable variant
        assert!(g.use_special_item_on(pslot, 36, BlockPos::new(4, 65, 0), 3, (0.5, 0.5, 1.0), &Stack::new(painting_item, 2), false));
        assert_eq!(g.player(pslot).unwrap().inv.slots[36].count, 1);
        let paint_eid = g.entities.list.iter().find_map(|e| {
            (!e.removed && matches!(e.kind, Kind::Utility(super::super::entity::ai::misc_ent::UtilityKind::Painting(_)))).then_some(e.eid)
        }).expect("painting spawned");
        if let Some(Kind::Utility(super::super::entity::ai::misc_ent::UtilityKind::Painting(p))) = g.entities.get(paint_eid).map(|e| &e.kind) {
            let info = super::super::entity::ai::misc_ent::painting_variant_info(p.variant());
            assert_eq!((info.width, info.height), (2, 2));
            assert_eq!(p.facing(), 3);
        }

        // Break wall block -> after 100 ticks painting detaches & drops painting item
        if let Some(p) = g.player(pslot) {
            p.pos = [12.5, 65.0, 2.5];
        }
        crate::game::redstone::set_block(&mut g, BlockPos::new(5, 66, 0), 0);
        for _ in 0..101 {
            g.do_tick();
        }
        assert!(g.entities.get(paint_eid).is_none(), "unsupported painting must detach after 100 ticks");
        assert!(g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == painting_item)));

        // 2. Place ArmorStand on floor at (6, 65, 2)
        crate::game::redstone::set_block(&mut g, BlockPos::new(6, 64, 2), stone);
        if let Some(p) = g.player(pslot) {
            p.pos = [6.5, 65.0, 4.0];
            p.held = 1;
        }
        assert!(g.use_special_item_on(pslot, 37, BlockPos::new(6, 64, 2), 1, (0.5, 1.0, 0.5), &Stack::new(stand_item, 2), false));
        assert_eq!(g.player(pslot).unwrap().inv.slots[37].count, 1);
        let stand_eid = g.entities.list.iter().find_map(|e| {
            (!e.removed && matches!(e.kind, Kind::Utility(super::super::entity::ai::misc_ent::UtilityKind::ArmorStand(_)))).then_some(e.eid)
        }).expect("armor stand spawned");

        // 3. Equip & unequip chestplate via interact_entity
        if let Some(p) = g.player(pslot) {
            p.held = 2;
        }
        g.interact_entity(pslot, stand_eid, 0, [0.0, 1.1, 0.0]);
        assert!(g.player(pslot).unwrap().inv.slots[38].is_empty());
        g.interact_entity(pslot, stand_eid, 0, [0.0, 1.1, 0.0]);
        assert_eq!(g.player(pslot).unwrap().inv.slots[38].item, chest_item);

        // 4. Survival 2-hit break: wobble on hit 1, break + drop armor_stand on hit 2 within 5 ticks
        crate::game::interact::attack(&mut g, pslot, stand_eid);
        assert!(g.entities.get(stand_eid).is_some_and(|e| !e.removed), "first hit wobbles");
        g.do_tick();
        crate::game::interact::attack(&mut g, pslot, stand_eid);
        assert!(g.entities.get(stand_eid).is_none_or(|e| e.removed), "second hit within 5 ticks breaks");
        assert!(g.entities.list.iter().any(|e| !e.removed && matches!(&e.kind, Kind::Item { stack, .. } if stack.item == stand_item)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch3_crafter_nether_per_tick_enter_block_and_rewards() {
        rine_data::init();
        let dir = std::env::temp_dir().join(format!("rine-b3-adv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let dp_base = dir.join("datapacks").join("test_rewards");
        let _ = std::fs::create_dir_all(dp_base.join("data/test/loot_table"));
        let _ = std::fs::create_dir_all(dp_base.join("data/test/function"));
        std::fs::write(
            dp_base.join("pack.mcmeta"),
            r#"{"pack":{"pack_format":61,"description":"test"}}"#,
        )
        .unwrap();
        std::fs::write(
            dp_base.join("data/test/loot_table/bonus.json"),
            r#"{"pools":[{"rolls":1,"entries":[{"type":"minecraft:item","name":"minecraft:diamond"}]}]}"#,
        )
        .unwrap();
        std::fs::write(
            dp_base.join("data/test/function/grant_fn.mcfunction"),
            "scoreboard objectives add adv_fn_ran dummy\nscoreboard players set @s adv_fn_ran 42\n",
        )
        .unwrap();

        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..Default::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared.clone(), new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("adv_tester"),
            name: "adv_tester".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            backlog: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().position(Option::is_some).unwrap();
        g.player(slot).unwrap().gamemode = 0;

        // 1. L136: crafter_recipe_crafted works in The Nether (not hardcoded Overworld)
        let crafter_item = rine_data::get().items.by_name("crafter").unwrap().id;
        let crafter_adv = crate::advancements::registry().by_id("minecraft:adventure/crafters_crafting_crafters").unwrap();
        {
            let p = g.player(slot).unwrap();
            p.dim = rine_world::DimensionId::Nether;
            p.pos = [4.5, 64.0, 4.5];
        }
        g.check_crafter_recipe_advancements_in(
            rine_world::DimensionId::Nether,
            BlockPos::new(5, 64, 5),
            crafter_item,
            &[],
        );
        assert!(
            g.players[slot].as_ref().unwrap().advancements.is_done(crafter_adv),
            "crafter_recipe_crafted must trigger in Nether"
        );

        // 2. L135: tick_advancements_tick catches a 2-tick enter_block touch (nether_portal / water)
        {
            let p = g.player(slot).unwrap();
            p.dim = rine_world::DimensionId::Overworld;
            p.pos = [4.5, 64.0, 4.5];
        }
        let cp = rine_world::ChunkPos::new(0, 0);
        let mut c = rine_world::Chunk::new(cp);
        let honey = rine_data::get().blocks.default_state("minecraft:honey_block");
        c.set_raw(5, 64, 4, honey);
        c.finish_bulk();
        g.world.chunks.insert(
            cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(c),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            },
        );
        {
            let p = g.player(slot).unwrap();
            p.on_ground = false;
            p.vel = [0.0, -0.2, 0.0];
        }
        g.tick_advancements_tick();
        let honey_adv = crate::advancements::registry().by_id("minecraft:adventure/honey_block_slide").unwrap();
        assert!(
            g.players[slot].as_ref().unwrap().advancements.is_done(honey_adv),
            "per-tick advancement check must catch brief honey_block slide"
        );

        // 3. L132: AdvancementRewards (loot + recipes + function)
        let rw = crate::advancements::AdvancementRewards {
            experience: 10,
            loot: vec!["test:bonus".to_string()],
            recipes: vec!["minecraft:crafting_table".to_string()],
            function: Some("test:grant_fn".to_string()),
        };
        g.grant_advancement_rewards(slot, &rw);
        let diamond_id = rine_data::get().items.by_name("diamond").unwrap().id;
        let has_diamond = g.players[slot]
            .as_ref()
            .unwrap()
            .inv
            .slots
            .iter()
            .any(|s| !s.is_empty() && s.item == diamond_id);
        assert!(has_diamond, "AdvancementRewards.loot must roll and add diamond to player inventory");
        let score = super::super::cmd::commands::scoreboard::score(&g, "adv_tester", "adv_fn_ran");
        assert_eq!(score, Some(42), "AdvancementRewards.function must execute datapack function as player");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
