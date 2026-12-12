//! Windows and containers: player inventory (window 0, 2x2 crafting),
//! crafting table (3x3), chests / barrels and furnace / smoker / blast furnace.
//!
//! Clicks are applied on the server state with vanilla semantics
//! (`AbstractContainerMenu.doClick`). The client's changed-slot hashes are
//! parsed and ignored, so a client can only move items the server already
//! holds. Every click ends with a full content resync of the window
//! (vanilla does the same when the state id is stale); quick-craft
//! start/add stages send nothing.
//!
//! Open windows, chest and furnace contents and drag state live in one
//! process-wide table: `Game` and `Player` belong to other modules. Nothing is
//! persisted yet. Clicks are pure functions (`apply_click`), the table is only
//! locked around the wrappers and never while calling into block removal.

use super::entity;
use super::items;
use super::player::{max_stack, Inventory};
use crate::stack::Stack;
use super::Game;
use crate::out;
use ahash::AHashMap;
use bytes::BytesMut;
use rine_protocol::frame::packet;
use rine_protocol::ids::play::{C_CONTAINER_CLOSE, C_CONTAINER_SET_DATA, C_OPEN_SCREEN, C_SET_CURSOR_ITEM};
use rine_protocol::{BlockPos, ProtoError, Reader, Writer};
use rine_world::{ChunkPos, DimensionId};
use serde_json::Value;
use std::sync::{Mutex, MutexGuard, OnceLock};
use ahash::AHashSet;
use uuid::Uuid;
use super::blockinv;
use super::blocks::bookshelf::{self, Bookshelf};
use super::blocks::brewing::{self, BrewingStand};
use super::blocks::beacon::{self, Beacon};
use super::blocks::jukebox::{self, Jukebox};
use super::blocks::campfire::{self, Campfire};
use super::blocks::crafter::{self, Crafter};
use super::blocks::lectern::{self, Lectern};
use super::blocks::enchanting::{self, EnchantingState};
use super::blocks::{cartography, grindstone, loom, smithing};
use super::blocks::loom::LoomState;

/// Dimension-qualified block position key for all container block entities.
pub(super) type DimPos = (DimensionId, BlockPos);

/// Serverbound container_click. Must fully consume the packet body.
pub fn click(g: &mut Game, slot: usize, r: &mut Reader) -> Result<(), ProtoError> {
    let window = r.varint()?;
    let client_state = r.varint()?;
    let sslot = r.i16()? as i32;
    let button = r.i8()? as i32;
    let mode = r.varint()?;
    let n = r.varint()?;
    if !(0..=128).contains(&n) {
        return Err(ProtoError::Invalid("too many slots"));
    }
    let mut pred = ClientPred::default();
    for _ in 0..n {
        let idx = r.i16()?;
        parse_hashed(r)?;
        pred.mark_slot(idx);
    }
    let (cp, ci, cc) = parse_hashed(r)?;
    pred.carried_present = cp;
    pred.carried_item = ci;
    pred.carried_count = cc;

    let Some(creative) = g.player(slot).map(|p| p.gamemode == 1) else { return Ok(()) };
    let mut st = lock_state();
    sweep(&mut st, g);
    let inv_state = g.player(slot).map_or(0, |p| p.inv.state_id);
    let (lay, src, grid, expected, cur) = match st.open.get(&slot) {
        Some(o) => (o.lay, o.src, o.grid.clone(), o.window, o.state_id),
        None => (Lay::Inv, Src::None, [Stack::EMPTY; 9], 0, inv_state),
    };
    let lay = match (lay, src) {
        (Lay::Crafter(_), Src::One(dp)) => Lay::Crafter(st.crafters.get(&dp).map_or(0, Crafter::disabled_mask)),
        _ => lay,
    };
    if window != expected {
        resync(g, slot, &mut st);
        return Ok(());
    }
    if g.plugins.is_some() {
        let pname = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.name.clone());
        if let Some(pname) = pname {
            let is_virtual = matches!(src, Src::Virtual(_));
            let (item_name, item_count) = if sslot >= 0 && (sslot as usize) < lay.size() {
                if let Some(p_ref) = g.players.get(slot).and_then(|o| o.as_ref()) {
                    let cont = container_items(&st, lay, src, &grid);
                    let win = load(&p_ref.inv, lay, &cont);
                    let s = &win[sslot as usize];
                    if s.is_empty() {
                        ("minecraft:air".to_string(), 0)
                    } else {
                        (
                            rine_data::get().items.get(s.item).map(|i| i.name.clone()).unwrap_or_else(|| "minecraft:air".to_string()),
                            s.count,
                        )
                    }
                } else {
                    ("minecraft:air".to_string(), 0)
                }
            } else {
                ("minecraft:air".to_string(), 0)
            };
            if super::plugins::emit_inventory_click_rich(
                g.plugins.as_ref(),
                &pname,
                window,
                sslot as i16,
                button as i8,
                mode as u8,
                &item_name,
                item_count,
                is_virtual,
            ) {
                resync(g, slot, &mut st);
                return Ok(());
            }
        }
    }
    if matches!(lay, Lay::Merchant(_)) {
        click_merchant(g, slot, client_state, cur, sslot, button, mode, creative, &pred, st);
        return Ok(());
    }
    if lay == Lay::Anvil {
        click_anvil(g, slot, client_state, cur, sslot, button, mode, creative, &pred, st);
        return Ok(());
    }
    if lay == Lay::Enchanting {
        click_enchanting(g, slot, client_state, cur, sslot, button, mode, creative, &pred, st);
        return Ok(());
    }
    if lay == Lay::Grindstone {
        click_grindstone(g, slot, client_state, cur, sslot, button, mode, creative, &pred, st);
        return Ok(());
    }
    if lay == Lay::Smithing {
        click_smithing(g, slot, client_state, cur, sslot, button, mode, creative, &pred, st);
        return Ok(());
    }
    if lay == Lay::Loom {
        click_loom(g, slot, client_state, cur, sslot, button, mode, creative, &pred, st);
        return Ok(());
    }
    if lay == Lay::Cartography {
        click_cartography(g, slot, client_state, cur, sslot, button, mode, creative, &pred, st);
        return Ok(());
    }
    if lay == Lay::Lectern {
        resync(g, slot, &mut st);
        return Ok(());
    }
    // A stale state id is still applied (pipelined drag and double-click
    // packets depend on it); the full resync below corrects the client.
    let _ = client_state;
    let _ = cur;

    let container = container_items(&st, lay, src, &grid);
    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let (players, maps) = (&mut g.players, &mut g.maps);
    let Some(p) = players.get_mut(slot).and_then(|p| p.as_mut()) else { return Ok(()) };
    let mut win = load(&p.inv, lay, &container);
    if lay == Lay::Table && !map_extend_allowed(&win[0], maps) {
        win[0] = Stack::EMPTY;
    }
    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();
    apply_click(lay, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
    if lay == Lay::Table && !map_extend_allowed(&win[0], maps) {
        win[0] = Stack::EMPTY;
    }
    if (lay == Lay::Table || lay == Lay::Inv) && !fx.crafted.is_empty() {
        post_process_crafted_maps(lay, &mut win, &mut cursor, &mut fx, maps);
    }
    store_inv(&mut p.inv, lay, &win);
    p.inv.cursor = cursor;
    let after = container_of(lay, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }
    let visible = load(&p.inv, lay, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    let stonecut_input_changed = matches!(lay, Lay::Stonecutter(_))
        && after.first().map_or(0, |s| s.item) != container.first().map_or(0, |s| s.item);
    let stonecut_crafted = matches!(lay, Lay::Stonecutter(_))
        && sslot == 1
        && after.first().map_or(0, |s| s.count) < container.first().map_or(0, |s| s.count);
    let stonecut_pos = st.open.get(&slot).map(|o| (o.dim, o.pos));
    if stonecut_input_changed {
        if let Some(o) = st.open.get_mut(&slot) {
            o.lay = Lay::Stonecutter(-1);
        }
    }
    if !quick_craft_pending {
        let size = lay.size();
        let cursor_changed = p.inv.cursor != before_cursor;
        let offhand_changed = lay != Lay::Inv && visible[lay.offhand()] != before_win[lay.offhand()];
        let any_slot_changed = (0..size).any(|i| visible[i] != before_win[i]);
        // Fast delta sync (vanilla `AbstractContainerMenu.broadcastChanges`): when state_id
        // matches and the click actually changed slots/cursor, send changed slots plus any
        // client-predicted `changedSlots` so mispredictions never leave ghost/duped items.
        let use_delta = client_state == cur && !stonecut_input_changed && (any_slot_changed || cursor_changed || offhand_changed);
        if use_delta {
            let (win_id, state_id) = if lay == Lay::Inv {
                p.inv.state_id = bump(p.inv.state_id);
                (0, p.inv.state_id)
            } else {
                match st.open.get_mut(&slot) {
                    Some(o) => {
                        o.state_id = bump(o.state_id);
                        (o.window, o.state_id)
                    }
                    None => return Ok(()),
                }
            };
            let clicked = (sslot >= 0 && (sslot as usize) < size).then_some(sslot as usize);
            for i in 0..size {
                if visible[i] != before_win[i] || clicked == Some(i) || pred.touched(i) {
                    p.send(out::container_slot(win_id, state_id, i as i16, &visible[i]));
                }
            }
            if cursor_changed || !pred.carried_matches(&p.inv.cursor) {
                p.send(out::set_cursor_item(&p.inv.cursor));
            }
        } else if lay == Lay::Inv {
            p.send_inventory();
        } else {
            let pkts = match st.open.get_mut(&slot) {
                Some(o) => {
                    o.state_id = bump(o.state_id);
                    let mut v = visible;
                    if stonecut_input_changed && v.len() > 1 {
                        v[1] = Stack::EMPTY;
                    }
                    out::container_content_packets(o.window, o.state_id, &v[..o.lay.size()], &p.inv.cursor)
                }
                None => return Ok(()),
            };
            for pk in pkts {
                p.send(pk);
            }
        }
        if offhand_changed {
            p.inv.state_id = bump(p.inv.state_id);
            p.send(out::container_slot(0, p.inv.state_id, 45, &p.inv.slots[45]));
        }
        if stonecut_input_changed {
            p.send(data_pk(window, 0, -1));
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);
    for (res_item, ings, n) in &fx.crafted {
        g.check_recipe_crafted_advancements(slot, *res_item, &ings[..(*n as usize)]);
    }
    for &(res_item, count) in &fx.crafted_counts {
        if count > 0 {
            g.award_stat(slot, crate::stats::StatKey::crafted(res_item), count);
        }
    }

    match lay {
        Lay::Table => {
            if let Some(o) = st.open.get_mut(&slot) {
                o.grid.clone_from_slice(&after);
            }
        }
        Lay::Stonecutter(_) => {
            if let Some(o) = st.open.get_mut(&slot) {
                o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
                o.grid[1] = if stonecut_input_changed { Stack::EMPTY } else { after.get(1).cloned().unwrap_or(Stack::EMPTY) };
            }
        }
        Lay::Store { .. } | Lay::Mount { .. } => {
            if after != container {
                write_src(&mut st, src, &after);
                notify_viewers(g, &mut st, slot, src);
                for (cdim, p) in src_blocks(src) {
                    super::redstone::container_changed(g.dim_world_mut(cdim), p);
                }
            }
        }
        Lay::Furnace(_) => {
            let mut pop_xp = 0.0f32;
            let mut smelted_stat: Option<(u32, i32)> = None;
            if let Src::One(dp @ (fdim, pos)) = src {
                if let Some(f) = st.furnaces.get_mut(&dp) {
                    if after.len() >= 3 && container.len() >= 3 && after[2].count < container[2].count {
                        pop_xp = f.stored_xp;
                        f.stored_xp = 0.0;
                        smelted_stat = Some((container[2].item, container[2].count - after[2].count));
                    }
                    f.items.clone_from_slice(&after);
                    f.sent_items = f.items.clone();
                }
                if after != container {
                    st.dirty.insert(dp);
                    notify_viewers(g, &mut st, slot, src);
                    super::redstone::container_changed(g.dim_world_mut(fdim), pos);
                }
            }
            if let Some((item_id, cnt)) = smelted_stat {
                g.award_stat(slot, crate::stats::StatKey::crafted(item_id), cnt);
            }
            if pop_xp > 0.0 {
                let pinfo = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.pos));
                if let Some((pdim, ppos)) = pinfo {
                    let seed = g.tick ^ ((slot as u64) << 16);
                    let whole = pop_xp.floor() as i32;
                    let extra = if (entity::rand_f64(seed) as f32) < (pop_xp - whole as f32) { 1 } else { 0 };
                    g.entities.spawn_xp_orbs_in(&mut g.next_eid, pdim, ppos, whole + extra, seed);
                }
            }
        }
        Lay::Inv => {}
        Lay::Crafter(_) => {
            if after != container {
                if let Src::One(dp @ (cdim, pos)) = src {
                    let state = g.dim_world(cdim).get_block(pos.x, pos.y, pos.z);
                    let mask = {
                        let c = st.crafters.entry(dp).or_insert_with(|| Crafter::new(crafter::triggered_of(state)));
                        c.replace_items(&after);
                        c.disabled_mask()
                    };
                    if let Some(o) = st.open.get_mut(&slot) {
                        o.lay = Lay::Crafter(mask);
                    }
                    st.dirty.insert(dp);
                    notify_viewers(g, &mut st, slot, src);
                    super::redstone::container_changed(g.dim_world_mut(cdim), pos);
                }
            }
        }
        Lay::BrewingStand => {
            let mut took_potion = false;
            if after != container {
                for i in 0..3.min(container.len()).min(after.len()) {
                    if brewing::has_potion_contents(&container[i])
                        && (after[i].is_empty() || after[i].count < container[i].count || !after[i].same_kind(&container[i]))
                    {
                        took_potion = true;
                        break;
                    }
                }
                if let Src::One(dp @ (bdim, pos)) = src {
                    st.brewing_stands.entry(dp).or_default().replace_items(&after);
                    st.dirty.insert(dp);
                    notify_viewers(g, &mut st, slot, src);
                    super::redstone::container_changed(g.dim_world_mut(bdim), pos);
                }
            }
            if took_potion {
                g.check_brewed_potion_advancements(slot);
            }
        }
        Lay::Merchant(_) | Lay::Lectern | Lay::Anvil | Lay::Enchanting | Lay::Grindstone | Lay::Smithing | Lay::Loom | Lay::Cartography => {}
        Lay::Beacon => {
            if let Some(o) = st.open.get_mut(&slot) {
                o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
            }
        }
    }
    drop(st);
    if stonecut_crafted {
        if let Some(res) = container.get(1).filter(|s| !s.is_empty()) {
            let took = (container.first().map_or(0, |s| s.count) - after.first().map_or(0, |s| s.count)).max(1);
            g.award_stat(slot, crate::stats::StatKey::crafted(res.item), res.count * took);
        }
        if let Some((sdim, pos)) = stonecut_pos {
            super::track::sound_near_dim(
                g,
                sdim,
                "minecraft:ui.stonecutter.take_result",
                4,
                [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
                1.0,
                1.0,
                None,
            );
        }
    }
    for s in throws {
        entity::drop_from_player(g, slot, s, true);
    }
    if let Some(bs) = fx.sound {
        let tick = g.tick;
        if let Some((pos, pdim, seed)) = g.player(slot).map(|p| (p.pos, p.dim, tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (p.eid as u64))) {
            let (snd, vol, pitch) = match bs {
                crate::item_use::bundle::BundleSound::Insert => ("minecraft:item.bundle.insert", 0.8f32, 0.8 + super::entity::rand_f64(seed) as f32 * 0.4),
                crate::item_use::bundle::BundleSound::InsertFail => ("minecraft:item.bundle.insert_fail", 1.0, 1.0),
                crate::item_use::bundle::BundleSound::RemoveOne => ("minecraft:item.bundle.remove_one", 0.8, 0.8 + super::entity::rand_f64(seed) as f32 * 0.4),
            };
            super::track::sound_near_dim(g, pdim, snd, 7, pos, vol, pitch, Some(slot));
        }
    }
    Ok(())
}

/// The player is leaving. An open window closes (a table grid goes back to
/// the inventory), then the 2x2 grid and the cursor return to the inventory,
/// so the saved inventory is complete. Call it before the player is removed.
pub fn player_left(g: &mut Game, slot: usize) {
    {
        let mut st = lock_state();
        sweep(&mut st, g);
        st.drags.remove(&slot);
        if st.open.contains_key(&slot) {
            close_open(g, slot, &mut st, false);
        }
    }
    close_inventory(g, slot);
}

/// Client closed a window. Window 0 closes return the 2x2 grid and cursor.
pub fn close(g: &mut Game, slot: usize, window: i32) {
    let mut st = lock_state();
    sweep(&mut st, g);
    match st.open.get(&slot).map(|o| o.window) {
        Some(w) if w == window => close_open(g, slot, &mut st, false),
        Some(_) => {}
        None if window == 0 => close_inventory(g, slot),
        None => {}
    }
}

/// `BaseContainerBlockEntity.canOpen` + `RandomizableContainerBlockEntity.canOpen` for one block.
fn can_open_one(g: &Game, dim: DimensionId, pos: BlockPos, is_spectator: bool, main_hand: &Stack) -> bool {
    let Some(slot) = g.dim_world(dim).chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else {
        return true;
    };
    let Some(nbt) = super::blockent::find(&slot.chunk, pos).and_then(|be| be.nbt.as_ref()) else {
        return true;
    };
    if is_spectator && matches!(nbt.get("LootTable"), Some(rine_protocol::nbt::Tag::String(_))) {
        return false;
    }
    if is_spectator {
        return true;
    }
    let Some(lock) = nbt.get("lock").filter(|t| super::blockent::is_locked_tag(t)) else {
        return true;
    };
    super::cmd::commands::items::matches_item_filter_tag(lock, main_hand)
}

/// `BaseContainerBlockEntity.sendChestLockedNotifications`: actionbar message + locked sound.
fn send_locked_notifications(g: &mut Game, slot: usize, dim: DimensionId, at: [f64; 3], display_name: &rine_protocol::text::Text) {
    if let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) {
        p.send(out::action_bar(&rine_protocol::text::Text::tr("container.isLocked", vec![display_name.clone()])));
    }
    super::track::sound_near_dim(g, dim, "minecraft:block.chest.locked", 4, at, 1.0, 1.0, None);
}

/// Checks `BaseContainerBlockEntity.canOpen` / `ChestBlock.MENU_PROVIDER_COMBINER` before opening.
fn check_open_access(g: &mut Game, slot: usize, src: Src, display_name: &rine_protocol::text::Text) -> bool {
    let (allowed, notify_at) = {
        let Some(p) = g.player(slot) else { return false };
        let is_spectator = p.gamemode == 3;
        let main_hand = p.inv.hotbar(p.held);
        match src {
            Src::One((dim, pos)) => {
                let ok = can_open_one(g, dim, pos, is_spectator, &main_hand);
                (ok, (!ok && !is_spectator).then_some((dim, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5])))
            }
            Src::Two((dim, first), (dim2, second)) => {
                let ok = can_open_one(g, dim, first, is_spectator, &main_hand)
                    && can_open_one(g, dim2, second, is_spectator, &main_hand);
                let center = [
                    (first.x + second.x) as f64 * 0.5 + 0.5,
                    first.y as f64 + 0.5,
                    (first.z + second.z) as f64 * 0.5 + 0.5,
                ];
                (ok, (!ok && !is_spectator).then_some((dim, center)))
            }
            Src::None | Src::Ender(_) | Src::Entity(_) | Src::Virtual(_) => (true, None),
        }
    };
    if let Some((dim, at)) = notify_at {
        send_locked_notifications(g, slot, dim, at, display_name);
    }
    allowed
}

/// Vanilla `MenuType.GENERIC_9x1..9x6` registry name for a row count in `1..=6`.
pub fn generic_9x_menu(rows: u8) -> Option<&'static str> {
    match rows {
        1 => Some("minecraft:generic_9x1"),
        2 => Some("minecraft:generic_9x2"),
        3 => Some("minecraft:generic_9x3"),
        4 => Some("minecraft:generic_9x4"),
        5 => Some("minecraft:generic_9x5"),
        6 => Some("minecraft:generic_9x6"),
        _ => None,
    }
}

/// Opens a virtual `ChestMenu` (`generic_9x1`..`generic_9x6`, i.e. 9..=54 slots) for `slot`.
pub fn open_virtual_store(g: &mut Game, slot: usize, rows: u8, title: rine_protocol::text::Text, mut items: Vec<Stack>) -> bool {
    let Some(menu) = generic_9x_menu(rows) else { return false };
    let n = rows * 9;
    items.resize(n as usize, Stack::EMPTY);
    let Some((eid, dim, ppos)) = g.player(slot).map(|p| (p.eid, p.dim, p.pos)) else { return false };
    let mut st = lock_state();
    sweep(&mut st, g);
    if st.open.contains_key(&slot) {
        close_open_inner(g, slot, &mut st, false, false);
    }
    st.next_window = st.next_window % 100 + 1;
    let window = st.next_window;
    let lay = Lay::Store { n, shulker: false };
    let src = Src::Virtual(slot);
    st.virtual_stores.insert(slot, items);
    let menu_id = rine_data::get().registries.id("minecraft:menu", menu).unwrap_or(0) as i32;
    let pos = BlockPos::new(ppos[0].floor() as i32, ppos[1].floor() as i32, ppos[2].floor() as i32);
    let mut o = Open {
        eid,
        window,
        state_id: 0,
        lay,
        dim,
        pos,
        src,
        grid: [Stack::EMPTY; 9],
        anvil: AnvilState::default(),
        enchant: EnchantingState::default(),
        loom: LoomState::default(),
        last_sound_tick: u64::MAX,
    };
    let container = container_items(&st, lay, src, &o.grid);
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return false };
    p.send(packet(C_OPEN_SCREEN, |b| {
        b.w_varint(window);
        b.w_varint(menu_id);
        out::write_text(b, &title);
    }));
    let win = load(&p.inv, lay, &container);
    o.state_id = bump(0);
    for pk in out::container_content_packets(window, o.state_id, &win[..lay.size()], &p.inv.cursor) {
        p.send(pk);
    }
    st.open.insert(slot, o);
    true
}

/// Updates one slot in an open virtual plugin GUI (`Src::Virtual(slot)`) and sends `C_CONTAINER_SET_SLOT`.
pub fn set_virtual_slot(g: &mut Game, slot: usize, idx: usize, stack: Stack) -> bool {
    let mut st = lock_state();
    let Some(o) = st.open.get_mut(&slot) else { return false };
    if o.src != Src::Virtual(slot) {
        return false;
    }
    let (window, state_id) = {
        o.state_id = bump(o.state_id);
        (o.window, o.state_id)
    };
    let Some(vec) = st.virtual_stores.get_mut(&slot) else { return false };
    if idx >= vec.len() {
        return false;
    }
    vec[idx] = stack.clone();
    if let Some(p) = g.players.get_mut(slot).and_then(|o| o.as_mut()) {
        p.send(out::container_slot(window, state_id, idx as i16, &stack));
    }
    true
}

/// Closes an open virtual plugin GUI (`Src::Virtual(slot)`) and notifies the client.
pub fn close_virtual_store(g: &mut Game, slot: usize) {
    let mut st = lock_state();
    if st.open.get(&slot).is_some_and(|o| matches!(o.src, Src::Virtual(_))) {
        close_open_inner(g, slot, &mut st, true, false);
    }
}

/// Right-click on a block that opens a window. Return true if handled
/// (a blocked chest or shulker box consumes the click without opening).
pub fn open_block(g: &mut Game, slot: usize, pos: BlockPos, state: u16) -> bool {
    let Some(dim) = g.player(slot).map(|p| p.dim) else { return false };
    let Some(menu) = blockinv::menu_for(g, slot, dim, pos, state) else { return false };
    let blockinv::Menu { mut lay, title, menu, src } = match menu {
        blockinv::Opened::Blocked => return true,
        blockinv::Opened::Menu(m) => m,
    };
    if !check_open_access(g, slot, src, &title) {
        return true;
    }
    if g.plugins.is_some() {
        if let Some(pname) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.name.clone()) {
            let inv_sz = match lay { Lay::Store { n, .. } => n as usize, _ => 0 };
            if super::plugins::emit_inventory_open(g.plugins.as_ref(), &pname, &title.plain_string(), inv_sz) {
                return true;
            }
        }
    }
    let dp = (dim, pos);
    let spectator_open = g.player(slot).is_some_and(|p| p.gamemode == 3);
    if !spectator_open {
        if let Lay::Store { n, .. } = lay {
            let len = if matches!(src, Src::Two(..)) { n as usize / 2 } else { n as usize };
            for (ldim, lp) in src_blocks(src) {
                if let Some(unpacked) = super::structures::unpack_container_loot_in(g, ldim, lp, len, Some(slot)) {
                    let mut st_loot = lock_state();
                    st_loot.chests.insert((ldim, lp), unpacked);
                    st_loot.dirty.insert((ldim, lp));
                }
            }
        }
    }
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some(eid) = g.player(slot).map(|p| p.eid) else { return false };
    if st.open.contains_key(&slot) {
        close_open(g, slot, &mut st, false);
    }
    match lay {
        Lay::Store { n, .. } => {
            for p in src_blocks(src) {
                let len = if matches!(src, Src::Two(..)) { n as usize / 2 } else { n as usize };
                st.chests.entry(p).or_insert_with(|| vec![Stack::EMPTY; len]);
            }
            if let Src::Ender(u) = src {
                st.ender.entry(u).or_insert_with(|| vec![Stack::EMPTY; 27]);
            }
        }
        Lay::Furnace(fk) => {
            let f = st.furnaces.entry(dp).or_insert_with(|| Furnace::new(fk));
            if f.kind != fk {
                *f = Furnace::new(fk);
            }
        }
        Lay::Crafter(_) => {
            let c = st.crafters.entry(dp).or_insert_with(|| Crafter::new(crafter::triggered_of(state)));
            lay = Lay::Crafter(c.disabled_mask());
        }
        Lay::BrewingStand => {
            st.brewing_stands.entry(dp).or_default();
        }
        Lay::Beacon => {
            st.beacons.entry(dp).or_default();
        }
        _ => {}
    }
    st.next_window = st.next_window % 100 + 1;
    let window = st.next_window;
    let menu_id = rine_data::get().registries.id("minecraft:menu", menu).unwrap_or(0) as i32;
    let ench_seed = g.players.get(slot).and_then(|p| p.as_ref()).map_or(0, |p| p.enchantment_seed);
    let mut o = Open {
        eid,
        window,
        state_id: 0,
        lay,
        dim,
        pos,
        src,
        grid: [Stack::EMPTY; 9],
        anvil: AnvilState::new(g.tick, eid),
        enchant: EnchantingState::new(ench_seed),
        loom: LoomState::default(),
        last_sound_tick: u64::MAX,
    };
    let container = container_items(&st, lay, src, &o.grid);
    let lids = blockinv::lid_blocks(dp, src);
    let before: Vec<usize> = lids.iter().map(|b| openers(&st.open, *b)).collect();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return false };
    p.send(packet(C_OPEN_SCREEN, |b| {
        b.w_varint(window);
        b.w_varint(menu_id);
        out::write_text(b, &title);
    }));
    let win = load(&p.inv, lay, &container);
    o.state_id = bump(0);
    for pk in out::container_content_packets(window, o.state_id, &win[..lay.size()], &p.inv.cursor) {
        p.send(pk);
    }
    if let Lay::Furnace(_) = lay {
        if let Some(f) = st.furnaces.get(&dp) {
            for (id, v) in furnace_data(f).into_iter().enumerate() {
                p.send(data_pk(window, id as i32, v));
            }
        }
    } else if matches!(lay, Lay::Stonecutter(_)) {
        p.send(data_pk(window, 0, -1));
    } else if lay == Lay::Anvil {
        p.send(data_pk(window, 0, 0));
    } else if lay == Lay::Smithing {
        p.send(data_pk(window, 0, 0));
    } else if lay == Lay::Loom {
        p.send(data_pk(window, 0, -1));
    } else if lay == Lay::Enchanting {
        for (id, v) in o.enchant.data_slots() {
            p.send(data_pk(window, id, v));
        }
    } else if matches!(lay, Lay::Crafter(_)) {
        if let Some(c) = st.crafters.get(&dp) {
            for (id, v) in c.data_values().into_iter().enumerate() {
                p.send(data_pk(window, id as i32, v));
            }
        }
    } else if lay == Lay::BrewingStand {
        if let Some(bs) = st.brewing_stands.get(&dp) {
            for (id, v) in bs.data_values().into_iter().enumerate() {
                p.send(data_pk(window, id as i32, v));
            }
        }
    } else if lay == Lay::Beacon {
        if let Some(b) = st.beacons.get(&dp) {
            for (id, v) in b.data_values().into_iter().enumerate() {
                p.send(data_pk(window, id as i32, v));
            }
        }
    }
    // spectators look inside without moving the lid
    let spectator = p.gamemode == 3;
    let is_store = matches!(lay, Lay::Store { .. });
    st.open.insert(slot, o);
    let after: Vec<usize> = lids.iter().map(|b| openers(&st.open, *b)).collect();
    drop(st);
    if is_store && !spectator {
        for (i, &(ldim, b)) in lids.iter().enumerate() {
            blockinv::lid_in(g, ldim, b, before[i], after[i]);
        }
    }
    let block_short = {
        let name = &rine_data::get().blocks.block_of(state).name;
        name.strip_prefix("minecraft:").unwrap_or(name)
    };
    match lay {
        Lay::Anvil => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_ANVIL, 1),
        Lay::BrewingStand => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_BREWINGSTAND, 1),
        Lay::Grindstone => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_GRINDSTONE, 1),
        Lay::Smithing => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_SMITHING_TABLE, 1),
        Lay::Beacon => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_BEACON, 1),
        Lay::Loom => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_LOOM, 1),
        Lay::Cartography => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_CARTOGRAPHY_TABLE, 1),
        Lay::Table => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_CRAFTING_TABLE, 1),
        Lay::Stonecutter(_) => g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_STONECUTTER, 1),
        Lay::Furnace(_) => {
            let st_id = match block_short {
                "blast_furnace" => crate::stats::custom::INTERACT_WITH_BLAST_FURNACE,
                "smoker" => crate::stats::custom::INTERACT_WITH_SMOKER,
                _ => crate::stats::custom::INTERACT_WITH_FURNACE,
            };
            g.award_custom_stat(slot, st_id, 1);
        }
        Lay::Store { .. } => {
            if let Some(st_id) = match block_short {
                "ender_chest" => Some(crate::stats::custom::OPEN_ENDERCHEST),
                "trapped_chest" => Some(crate::stats::custom::TRIGGER_TRAPPED_CHEST),
                "barrel" => Some(crate::stats::custom::OPEN_BARREL),
                "hopper" => Some(crate::stats::custom::INSPECT_HOPPER),
                "dropper" => Some(crate::stats::custom::INSPECT_DROPPER),
                "dispenser" => Some(crate::stats::custom::INSPECT_DISPENSER),
                b if b.ends_with("shulker_box") => Some(crate::stats::custom::OPEN_SHULKER_BOX),
                b if b.ends_with("chest") => Some(crate::stats::custom::OPEN_CHEST),
                _ => None,
            } {
                g.award_custom_stat(slot, st_id, 1);
            }
        }
        _ => {}
    }
    super::redstone::viewers_changed(g.dim_world_mut(dim), pos);
    if let Src::Two(a, b) = src {
        let other = if a == dp { b } else { a };
        super::redstone::viewers_changed(g.dim_world_mut(other.0), other.1);
    }
    true
}

/// Right-click on a `ChiseledBookShelfBlock` (`useItemOn` + `useWithoutItem`).
/// Returns `true` when the click was consumed (insert, pickup, or empty-slot CONSUME).
pub fn interact_bookshelf(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    main_hand: bool,
    pos: BlockPos,
    state: u16,
    face: u8,
    cursor: (f32, f32, f32),
    stack: &Stack,
) -> bool {
    if !bookshelf::is_bookshelf_state(state) {
        return false;
    }
    let Some(hit_slot) = bookshelf::hit_slot(state, face, cursor) else {
        return false;
    };
    let Some((dim, creative)) = g.player(slot).map(|p| (p.dim, p.gamemode == 1)) else {
        return false;
    };
    let dp = (dim, pos);
    let occupied = bookshelf::slot_occupied(state, hit_slot);
    let sound_at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

    // `ChiseledBookShelfBlock.useItemOn`
    if !stack.is_empty() && bookshelf::is_bookshelf_book(stack.item) && !occupied {
        let mut st = lock_state();
        let bs = st.bookshelves.entry(dp).or_default();
        if let Some(sound) = bs.insert(hit_slot, stack) {
            let next_state = bs.sync_state(state);
            st.dirty.insert(dp);
            drop(st);
            if !creative {
                if let Some(p) = g.player(slot) {
                    let s = &mut p.inv.slots[inv_slot];
                    s.count -= 1;
                    if s.count <= 0 {
                        *s = Stack::EMPTY;
                    }
                    let sid = p.inv.state_id;
                    let it = p.inv.slots[inv_slot].clone();
                    p.send(out::container_slot(0, sid, inv_slot as i16, &it));
                }
                super::track::equipment_changed(g, slot);
            }
            if next_state != state {
                g.dim_world_mut(dim).set_block(pos, next_state);
            }
            super::track::sound_near_dim(g, dim, sound, 4, sound_at, 1.0, 1.0, None);
            super::redstone::container_changed(g.dim_world_mut(dim), pos);
            return true;
        }
        drop(st);
    }

    // `TRY_WITH_EMPTY_HAND` -> `ChiseledBookShelfBlock.useWithoutItem` (main hand only).
    if !main_hand {
        return false;
    }
    if !occupied {
        return true;
    }
    let mut st = lock_state();
    let bs = st.bookshelves.entry(dp).or_default();
    let (retrieved, sound) = bs.remove(hit_slot);
    let next_state = bs.sync_state(state);
    if !retrieved.is_empty() {
        st.dirty.insert(dp);
    }
    drop(st);
    if next_state != state {
        g.dim_world_mut(dim).set_block(pos, next_state);
    }
    super::track::sound_near_dim(g, dim, sound, 4, sound_at, 1.0, 1.0, None);
    if !retrieved.is_empty() {
        let left = if let Some(p) = g.player(slot) {
            let left = p.inv.add(retrieved.clone());
            let inv = p.inventory_packet();
            p.send(inv);
            left
        } else {
            0
        };
        super::track::equipment_changed(g, slot);
        if left > 0 {
            entity::drop_from_player(g, slot, retrieved.with_count(left), false);
        }
    }
    super::redstone::container_changed(g.dim_world_mut(dim), pos);
    true
}

/// Right-click on a `LecternBlock` (`useItemOn` + `useWithoutItem`).
pub fn interact_lectern(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    main_hand: bool,
    pos: BlockPos,
    state: u16,
    stack: &Stack,
) -> bool {
    if !lectern::is_lectern_state(state) {
        return false;
    }
    let Some((dim, creative, eid)) = g.player(slot).map(|p| (p.dim, p.gamemode == 1, p.eid)) else {
        return false;
    };
    let dp = (dim, pos);
    let sound_at = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

    if !lectern::has_book_state(state) {
        // `LecternBlock.useItemOn`: insert `#minecraft:lectern_books`
        if !stack.is_empty() && lectern::is_lectern_book(stack.item) {
            let book = stack.with_count(1);
            if !creative {
                if let Some(p) = g.player(slot) {
                    let s = &mut p.inv.slots[inv_slot];
                    s.count -= 1;
                    if s.count <= 0 {
                        *s = Stack::EMPTY;
                    }
                    let sid = p.inv.state_id;
                    let it = p.inv.slots[inv_slot].clone();
                    p.send(out::container_slot(0, sid, inv_slot as i16, &it));
                }
                super::track::equipment_changed(g, slot);
            }
            let mut st = lock_state();
            st.lecterns.entry(dp).or_default().set_book(book);
            st.dirty.insert(dp);
            drop(st);
            super::redstone::lectern_reset_book_state_dim(g, dim, pos, true);
            super::track::sound_near_dim(g, dim, lectern::SOUND_BOOK_PUT, 4, sound_at, 1.0, 1.0, None);
            return true;
        }
        // Empty lectern without a book: `useWithoutItem` returns `CONSUME` on main hand.
        return main_hand;
    }

    // `LecternBlock.useWithoutItem` -> `openScreen` (`LecternMenu`)
    if !main_hand {
        return false;
    }
    let mut st = lock_state();
    sweep(&mut st, g);
    if st.open.contains_key(&slot) {
        close_open(g, slot, &mut st, false);
    }
    let (book, page) = st.lecterns.get(&dp).map_or((Stack::EMPTY, 0), Lectern::menu_snapshot);
    st.next_window = st.next_window % 100 + 1;
    let window = st.next_window;
    let menu_id = rine_data::get().registries.id("minecraft:menu", "minecraft:lectern").unwrap_or(17) as i32;
    let state_id = bump(0);
    let o = Open {
        eid,
        window,
        state_id,
        lay: Lay::Lectern,
        dim,
        pos,
        src: Src::One(dp),
        grid: [Stack::EMPTY; 9],
        anvil: AnvilState::default(),
        enchant: EnchantingState::default(),
        loom: LoomState::default(),
        last_sound_tick: u64::MAX,
    };
    st.open.insert(slot, o);
    drop(st);

    if let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) {
        p.send(packet(C_OPEN_SCREEN, |b| {
            b.w_varint(window);
            b.w_varint(menu_id);
            out::write_text(b, &rine_protocol::text::Text::key("container.lectern"));
        }));
        for pk in out::container_content_packets(window, state_id, &[book], &p.inv.cursor) {
            p.send(pk);
        }
        p.send(data_pk(window, 0, page));
    }
    g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_LECTERN, 1);
    true
}

/// Handles `ServerboundContainerButtonClickPacket` for `LecternMenu.clickMenuButton`.
/// Returns `true` if `slot` has a `LecternMenu` open for `window`.
pub fn click_lectern_button(g: &mut Game, slot: usize, window: i32, button_id: i32) -> bool {
    let may_build = match g.player(slot) {
        Some(p) => p.gamemode == 0 || p.gamemode == 1,
        None => return false,
    };
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some(dp @ (dim, pos)) = st.open.get(&slot).and_then(|o| (o.window == window && o.lay == Lay::Lectern).then_some((o.dim, o.pos))) else {
        return false;
    };

    if button_id == lectern::BUTTON_TAKE_BOOK {
        if !may_build {
            return true;
        }
        let book = st.lecterns.get_mut(&dp).map_or(Stack::EMPTY, Lectern::take_book);
        st.lecterns.remove(&dp);
        st.dirty.insert(dp);
        for v in viewers_at(&st, dp) {
            close_open(g, v, &mut st, true);
        }
        drop(st);
        super::redstone::lectern_reset_book_state_dim(g, dim, pos, false);
        if !book.is_empty() {
            let left = if let Some(p) = g.player(slot) {
                let left = p.inv.add(book.clone());
                let inv = p.inventory_packet();
                p.send(inv);
                left
            } else {
                0
            };
            super::track::equipment_changed(g, slot);
            if left > 0 {
                entity::drop_from_player(g, slot, book.with_count(left), false);
            }
        }
        return true;
    }

    let cur_page = st.lecterns.get(&dp).map_or(0, Lectern::page);
    let target = if button_id >= lectern::BUTTON_PAGE_JUMP_START {
        button_id - lectern::BUTTON_PAGE_JUMP_START
    } else if button_id == lectern::BUTTON_PREV_PAGE {
        cur_page - 1
    } else if button_id == lectern::BUTTON_NEXT_PAGE {
        cur_page + 1
    } else {
        return true;
    };

    let changed = st.lecterns.get_mut(&dp).is_some_and(|l| l.set_page(target));
    if changed {
        let new_page = st.lecterns.get(&dp).map_or(0, Lectern::page);
        st.dirty.insert(dp);
        let viewers: Vec<(usize, i32)> = st
            .open
            .iter()
            .filter(|(_, o)| (o.dim, o.pos) == dp && o.lay == Lay::Lectern)
            .map(|(&s, o)| (s, o.window))
            .collect();
        drop(st);
        for (vs, vw) in viewers {
            if let Some(p) = g.player(vs) {
                p.send(data_pk(vw, 0, new_page));
            }
        }
        super::redstone::lectern_signal_page_change_dim(g, dim, pos);
    }
    true
}

/// Syncs `slot_0..5_occupied` on a chiseled bookshelf after a hopper or dropper mutation.
pub(super) fn sync_bookshelf_block(g: &mut Game, st: &State, dp: DimPos) {
    let (dim, pos) = dp;
    let Some(bs) = st.bookshelves.get(&dp) else { return };
    let cur = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let next = bs.sync_state(cur);
    if next != cur {
        g.dim_world_mut(dim).set_block(pos, next);
    }
}
fn apply_jukebox_action(g: &mut Game, dim: DimensionId, pos: BlockPos, act: jukebox::JukeboxAction) {
    let cur = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if jukebox::is_jukebox_state(cur) {
        let next = jukebox::state_with_record(act.has_record);
        if next != cur {
            g.dim_world_mut(dim).set_block(pos, next);
        }
    }
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    if let Some(song_id) = act.play_song_id {
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_PLAY_SONG, pos, song_id)));
    } else if act.stop_song {
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_STOP_SONG, pos, 0)));
    }
    if act.notify_neighbors {
        super::redstone::jukebox_changed(g.dim_world_mut(dim), pos);
    }
}

fn spawn_popped_disc(g: &mut Game, dim: DimensionId, pos: BlockPos, disc: Stack) {
    // Vanilla `JukeboxBlockEntity.popOutTheItem`: `Vec3.atLowerCornerWithOffset(pos, 0.5, 1.01, 0.5).offsetRandomXZ(random, 0.7F)`
    let seed = g.tick ^ ((pos.x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ ((pos.z as u64) << 17) ^ (pos.y as u64);
    let rx = (entity::rand_f64(seed) - 0.5) * 0.7;
    let rz = (entity::rand_f64(seed ^ 0x517C_C1B7_2722_0A95) - 0.5) * 0.7;
    let at = [pos.x as f64 + 0.5 + rx, pos.y as f64 + 1.01, pos.z as f64 + 0.5 + rz];
    entity::spawn_item_in(g, dim, at, [0.0, 0.0, 0.0], disc, 10);
}

/// Syncs `has_record`, song playback events, and redstone neighbors after a hopper or dropper mutation.
pub(super) fn sync_jukebox_block(g: &mut Game, st: &mut State, dp: DimPos) {
    let (dim, pos) = dp;
    let cur = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let Some((next_state, act)) = st.jukeboxes.get_mut(&dp).and_then(|jb| jb.reconcile_container_change(cur)) else { return };
    if let Some(next) = next_state {
        g.dim_world_mut(dim).set_block(pos, next);
    }
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    if let Some(song_id) = act.play_song_id {
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_PLAY_SONG, pos, song_id)));
    } else if act.stop_song {
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_STOP_SONG, pos, 0)));
    }
    if act.notify_neighbors {
        super::redstone::jukebox_changed(g.dim_world_mut(dim), pos);
    }
}

/// Right-click on a `JukeboxBlock` (`useItemOn` + `useWithoutItem` + `JukeboxPlayable.tryInsertIntoJukebox`).
pub fn interact_jukebox(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    _main_hand: bool,
    pos: BlockPos,
    state: u16,
    stack: &Stack,
) -> bool {
    if !jukebox::is_jukebox_state(state) {
        return false;
    }
    let Some((dim, creative)) = g.player(slot).map(|p| (p.dim, p.gamemode == 1)) else {
        return false;
    };
    let dp = (dim, pos);
    if jukebox::has_record_state(state) {
        let popped = {
            let mut st = lock_state();
            let res = st.jukeboxes.get_mut(&dp).and_then(Jukebox::pop_out);
            if res.is_some() {
                st.dirty.insert(dp);
            }
            res
        };
        if let Some((disc, act)) = popped {
            apply_jukebox_action(g, dim, pos, act);
            spawn_popped_disc(g, dim, pos, disc);
        } else {
            g.dim_world_mut(dim).set_block(pos, jukebox::state_with_record(false));
        }
        return true;
    }

    if stack.is_empty() || !jukebox::has_jukebox_playable(stack) {
        return false;
    }
    let inserted = stack.with_count(1);
    if !creative {
        if let Some(p) = g.player(slot) {
            let s = &mut p.inv.slots[inv_slot];
            s.count -= 1;
            if s.count <= 0 {
                *s = Stack::EMPTY;
            }
            let sid = p.inv.state_id;
            let it = p.inv.slots[inv_slot].clone();
            p.send(out::container_slot(0, sid, inv_slot as i16, &it));
        }
        super::track::equipment_changed(g, slot);
    }
    let act = {
        let mut st = lock_state();
        let act = st.jukeboxes.entry(dp).or_default().set_item(inserted);
        st.dirty.insert(dp);
        act
    };
    apply_jukebox_action(g, dim, pos, act);
    g.award_custom_stat(slot, crate::stats::custom::PLAY_RECORD, 1);
    true
}
fn sync_campfire_update(g: &mut Game, dim: DimensionId, pos: BlockPos, update_tag: &rine_protocol::nbt::Tag) {
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    if let Some(slot) = g.dim_world_mut(dim).chunks.get_mut(&cp) {
        let ch = &mut slot.chunk;
        let state = ch.get(pos.x & 15, pos.y, pos.z & 15);
        if let Some(ty) = super::blockent::type_of_block(rine_data::get().blocks.block_of(state).id) {
            if let Some(be) = super::blockent::find_mut(ch, pos) {
                let mut t = be.nbt.take().unwrap_or_else(rine_protocol::nbt::Tag::compound);
                if let Some(items) = update_tag.get("Items") {
                    super::blockent::put(&mut t, "Items", items.clone());
                }
                be.nbt = Some(t);
            } else {
                ch.block_entities.push(rine_world::chunk::BlockEntity {
                    x: (pos.x & 15) as u8,
                    y: pos.y as i16,
                    z: (pos.z & 15) as u8,
                    type_id: ty,
                    nbt: Some(update_tag.clone()),
                });
            }
            ch.dirty = true;
        }
    }
    let pkt = out::frame(out::block_entity_data(pos, campfire::be_type_id(), update_tag));
    g.send_chunk_viewers_dim(dim, cp, &pkt);
}

/// Right-click on a `CampfireBlock` (`CampfireBlock.useItemOn`).
pub fn interact_campfire(
    g: &mut Game,
    slot: usize,
    inv_slot: usize,
    _main_hand: bool,
    pos: BlockPos,
    state: u16,
    stack: &Stack,
) -> bool {
    if !campfire::is_campfire_state(state) {
        return false;
    }
    let Some((dim, creative)) = g.player(slot).map(|p| (p.dim, p.gamemode == 1)) else {
        return false;
    };
    let dp = (dim, pos);
    if !stack.is_empty() && campfire::is_cookable(stack.item) {
        let placed = {
            let mut st = lock_state();
            let cf = st.campfires.entry(dp).or_default();
            if cf.place_food(stack) {
                let upd = cf.update_tag();
                st.dirty.insert(dp);
                Some(upd)
            } else {
                None
            }
        };
        if let Some(update_tag) = placed {
            if !creative {
                if let Some(p) = g.player(slot) {
                    let s = &mut p.inv.slots[inv_slot];
                    s.count -= 1;
                    if s.count <= 0 {
                        *s = Stack::EMPTY;
                    }
                    let sid = p.inv.state_id;
                    let it = p.inv.slots[inv_slot].clone();
                    p.send(out::container_slot(0, sid, inv_slot as i16, &it));
                }
                super::track::equipment_changed(g, slot);
            }
            sync_campfire_update(g, dim, pos, &update_tag);
            let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, Some(state));
            super::blocks::sculk::emit_block_event(
                g,
                dim,
                super::blocks::sculk::GameEvent::BlockChange,
                pos,
                ev_ctx,
            );
            g.award_custom_stat(slot, crate::stats::custom::INTERACT_WITH_CAMPFIRE, 1);
        }
        // Vanilla returns `SUCCESS_SERVER` if placed, `CONSUME` if full (never falls through).
        return true;
    }
    if !stack.is_empty() && campfire::is_douse_item(stack.item) && campfire::is_lit_state(state) {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(campfire::LEVEL_EVENT_EXTINGUISH_FIRE, pos, 0)));
        let ev_ctx = super::blocks::sculk::EventContext::from_player(g, slot, Some(state));
        super::blocks::sculk::emit_block_event(
            g,
            dim,
            super::blocks::sculk::GameEvent::BlockChange,
            pos,
            ev_ctx,
        );
        g.dim_world_mut(dim).set_block(pos, campfire::state_with_lit(state, false));
        super::durability::wear(g, slot, inv_slot, 1);
        return true;
    }
    false
}

fn menu_entity_valid(g: &Game, o: &Open, meid: i32) -> bool {
    let Some(e) = g.entities.get(meid) else { return false };
    if e.removed || e.dim != o.dim {
        return false;
    }
    if let entity::Kind::Mob(m) = &e.kind {
        if m.dead || m.health <= 0.0 {
            return false;
        }
    }
    if let Some(&pslot) = g.by_eid.get(&o.eid) {
        if let Some(p) = g.players.get(pslot).and_then(|p| p.as_ref()) {
            let (dx, dy, dz) = (p.pos[0] - e.pos[0], p.pos[1] - e.pos[1], p.pos[2] - e.pos[2]);
            if dx * dx + dy * dy + dz * dz > 64.0 {
                return false;
            }
        }
    }
    true
}

/// Checks whether the block at `(o.dim, o.pos)` still matches the open menu's block type (`stillValid`).
fn menu_block_valid(g: &Game, o: &Open) -> bool {
    if let Src::Entity(meid) = o.src {
        return menu_entity_valid(g, o, meid);
    }
    let state = g.dim_world(o.dim).get_block(o.pos.x, o.pos.y, o.pos.z);
    let b = &rine_data::get().blocks;
    let short = b.block_of(state).name.strip_prefix("minecraft:").unwrap_or("");
    match o.lay {
        Lay::Table => short == "crafting_table",
        Lay::Stonecutter(_) => short == "stonecutter",
        Lay::Anvil => super::blocks::anvil::is_anvil_state(state),
        Lay::Enchanting => enchanting::is_enchanting_table_state(state),
        Lay::Grindstone => grindstone::is_grindstone_state(state),
        Lay::Smithing => smithing::is_smithing_table_state(state),
        Lay::Beacon => beacon::is_beacon_state(state),
        Lay::Loom => loom::is_loom_state(state),
        Lay::Cartography => cartography::is_cartography_table_state(state),
        Lay::Furnace(fk) => furnace_kind(state) == Some(fk),
        Lay::Crafter(_) => crafter::is_crafter_state(state),
        Lay::BrewingStand => brewing::is_brewing_stand_state(state),
        Lay::Lectern => lectern::is_lectern_state(state) && lectern::has_book_state(state),
        Lay::Store { shulker, .. } => match o.src {
            Src::Ender(_) => short == "ender_chest",
            Src::One(_) | Src::Two(..) => {
                if shulker {
                    short.ends_with("shulker_box")
                } else {
                    blockinv::store_size(short).is_some()
                }
            }
            Src::Virtual(_) | Src::None | Src::Entity(_) => true,
        },
        Lay::Inv | Lay::Merchant(_) | Lay::Mount { .. } => true,
    }
}

/// Called once per tick. Advances every container block entity across all dimensions.
pub fn tick(g: &mut Game, runs: bool) {
    let mut st = lock_state();
    // blocks whose block entity went away without a drop (/setblock, /fill) across all dimensions
    let mut removed_beacons: Vec<DimPos> = Vec::new();
    let mut removed_jukeboxes: Vec<DimPos> = Vec::new();
    for dim in DimensionId::ALL {
        let gone: Vec<BlockPos> = std::mem::take(&mut g.dim_world_mut(dim).be_removed);
        for p in gone {
            let dp = (dim, p);
            for v in viewers_at(&st, dp) {
                close_open(g, v, &mut st, true);
            }
            st.chests.remove(&dp);
            st.furnaces.remove(&dp);
            st.bookshelves.remove(&dp);
            st.crafters.remove(&dp);
            st.lecterns.remove(&dp);
            st.brewing_stands.remove(&dp);
            if st.beacons.remove(&dp).is_some() {
                removed_beacons.push(dp);
            }
            if st.jukeboxes.remove(&dp).is_some() {
                removed_jukeboxes.push(dp);
            }
            st.campfires.remove(&dp);
            st.active_crafters.retain(|x| *x != dp);
            if st.hoppers.remove(&dp).is_some() {
                st.hopper_order.retain(|h| *h != dp);
            }
            st.dirty.remove(&dp);
        }
    }
    for (dim, p) in removed_beacons {
        super::track::sound_near_dim(
            g,
            dim,
            "minecraft:block.beacon.deactivate",
            4,
            [p.x as f64 + 0.5, p.y as f64 + 0.5, p.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
    }
    for (dim, p) in removed_jukeboxes {
        let cp = ChunkPos::new(p.x >> 4, p.z >> 4);
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_STOP_SONG, p, 0)));
    }
    let lut = container_lut();
    let d_blocks = &rine_data::get().blocks;
    for dim in DimensionId::ALL {
        let added = std::mem::take(&mut g.dim_world_mut(dim).be_added);
        for p in added {
            let dp = (dim, p);
            let state = g.dim_world(dim).get_block(p.x, p.y, p.z);
            if d_blocks.state(state).block == lut.hopper_block {
                st.chests.entry(dp).or_insert_with(|| vec![Stack::EMPTY; 5]);
                blockinv::add_hopper(&mut st, dp, blockinv::Hopper { cooldown: -1, ticked: 0 });
            } else if crafter::is_crafter_state(state) && crafter::triggered_of(state) {
                st.crafters.entry(dp).or_insert_with(|| Crafter::new(true));
            } else if beacon::is_beacon_state(state) {
                st.beacons.entry(dp).or_default();
            } else if jukebox::is_jukebox_state(state) {
                let cp = ChunkPos::new(p.x >> 4, p.z >> 4);
                if let Some(nbt) = g.dim_world(dim).chunks.get(&cp).and_then(|s| super::blockent::find(&s.chunk, p)).and_then(|be| be.nbt.as_ref()) {
                    let jb = Jukebox::from_nbt(Some(nbt));
                    if !jb.is_default() {
                        st.jukeboxes.insert(dp, jb);
                    }
                }
            } else if campfire::is_campfire_state(state) {
                let cp = ChunkPos::new(p.x >> 4, p.z >> 4);
                if let Some(nbt) = g.dim_world(dim).chunks.get(&cp).and_then(|s| super::blockent::find(&s.chunk, p)).and_then(|be| be.nbt.as_ref()) {
                    let cf = Campfire::from_nbt(Some(nbt));
                    if !cf.is_default() {
                        st.campfires.insert(dp, cf);
                    }
                }
            }
        }
    }
    let mut changed = std::mem::take(&mut st.changed_buf);
    changed.clear();
    if runs {
        blockinv::tick_hoppers(g, &mut st, &mut changed);
    }
    changed.sort_unstable_by_key(|(d, p)| (*d as u8, p.x, p.y, p.z));
    changed.dedup();
    for &dp in &changed {
        sync_bookshelf_block(g, &st, dp);
        sync_jukebox_block(g, &mut st, dp);
        refresh_viewers(g, &mut st, dp);
    }
    for i in 0..changed.len() {
        let (cdim, cpos) = changed[i];
        super::redstone::container_changed(g.dim_world_mut(cdim), cpos);
    }
    changed.clear();
    st.changed_buf = changed;
    if runs {
        furnace_tick(g, &mut st);
        brewing_tick(g, &mut st);
        beacon_tick(g, &mut st);
        jukebox_tick(g, &mut st);
        campfire_tick(g, &mut st);
        crafter_tick(g, &mut st);
    }
    let invalid_merchants: Vec<usize> = st
        .open
        .iter()
        .filter_map(|(&pslot, o)| {
            let Src::Entity(meid) = o.src else { return None };
            let p = g.players.get(pslot).and_then(|x| x.as_ref())?;
            let Some(e) = g.entities.get(meid) else {
                return Some(pslot);
            };
            let alive = !e.removed
                && match &e.kind {
                    entity::Kind::Mob(m) => m.health > 0.0 && !m.dead,
                    _ => true,
                };
            let d2 = (p.pos[0] - e.pos[0]).powi(2) + (p.pos[1] - e.pos[1]).powi(2) + (p.pos[2] - e.pos[2]).powi(2);
            (!alive || p.dim != e.dim || d2 > 64.0).then_some(pslot)
        })
        .collect();
    for pslot in invalid_merchants {
        close_open(g, pslot, &mut st, true);
    }
    // `AbstractContainerMenu.stillValid`: block-backed menus close when the block breaks,
    // the player changes dimension, or moves further than 8 blocks (d^2 > 64) from the block center.
    let invalid_blocks: Vec<usize> = st
        .open
        .iter()
        .filter_map(|(&pslot, o)| {
            if matches!(o.src, Src::Entity(_) | Src::Virtual(_)) || o.lay == Lay::Inv {
                return None;
            }
            let p = g.players.get(pslot).and_then(|x| x.as_ref())?;
            if p.dim != o.dim {
                return Some(pslot);
            }
            let valid_block = menu_block_valid(g, o);
            let cx = o.pos.x as f64 + 0.5;
            let cy = o.pos.y as f64 + 0.5;
            let cz = o.pos.z as f64 + 0.5;
            let d2 = (p.pos[0] - cx).powi(2) + (p.pos[1] - cy).powi(2) + (p.pos[2] - cz).powi(2);
            (!valid_block || d2 > 64.0).then_some(pslot)
        })
        .collect();
    for pslot in invalid_blocks {
        close_open(g, pslot, &mut st, true);
    }
    blockinv::mark_dirty_game(&mut st, g);
}

#[inline]
fn be_chunk_ticking(w: &super::world::World, pos: BlockPos) -> bool {
    !w.is_dimension_idle_frozen() && w.is_chunk_block_ticking_cached(ChunkPos::new(pos.x >> 4, pos.z >> 4))
}

fn crafter_tick(g: &mut Game, st: &mut State) {
    if st.active_crafters.is_empty() {
        return;
    }
    let mut done = Vec::new();
    let mut keep = Vec::with_capacity(st.active_crafters.len());
    for &dp @ (dim, pos) in &st.active_crafters {
        if !be_chunk_ticking(g.dim_world(dim), pos) {
            keep.push(dp);
            continue;
        }
        let Some(c) = st.crafters.get_mut(&dp) else { continue };
        if c.tick_crafting() {
            done.push(dp);
            st.dirty.insert(dp);
        } else if c.is_crafting_active() {
            keep.push(dp);
        }
    }
    st.active_crafters = keep;
    for (dim, pos) in done {
        let cur = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        let next = crafter::with_crafting(cur, false);
        if next != cur {
            let w = g.dim_world_mut(dim);
            w.rs_mute = true;
            w.set_block(pos, next);
            w.rs_mute = false;
        }
    }
}

struct FurnaceUpdate {
    dp: DimPos,
    items: [(usize, Stack); 3],
    items_len: u8,
    data: [(i32, i32); 4],
    data_len: u8,
}

fn furnace_tick(g: &mut Game, st: &mut State) {
    if st.furnaces.is_empty() {
        return;
    }
    sweep(st, g);
    let lut = container_lut();
    let mut updates: Vec<FurnaceUpdate> = Vec::new();
    let mut lit: Vec<(DimPos, u16)> = Vec::new();
    let mut gone: Vec<DimPos> = Vec::new();
    let mut idle: Vec<DimPos> = Vec::new();
    let mut st_dirty: Vec<DimPos> = Vec::new();
    for (&dp @ (dim, pos), f) in st.furnaces.iter_mut() {
        if !be_chunk_ticking(g.dim_world(dim), pos) { continue; }
        let Some(slot) = g.dim_world(dim).chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        let cur = slot.chunk.get(pos.x & 15, pos.y, pos.z & 15);
        if lut.furnace_kind.get(cur as usize).copied().flatten() != Some(f.kind) {
            gone.push(dp);
            continue;
        }
        f.step();
        let want = f.burn_left > 0;
        let cur_lit = lut.furnace_lit.get(cur as usize).copied().unwrap_or(false);
        if cur_lit != want {
            let ns = lut.furnace_toggle_lit.get(cur as usize).copied().unwrap_or(cur);
            if ns != cur {
                lit.push((dp, ns));
            }
        }
        let mut items: [(usize, Stack); 3] = [(0, Stack::EMPTY), (0, Stack::EMPTY), (0, Stack::EMPTY)];
        let mut items_len = 0u8;
        for i in 0..3 {
            if f.items[i] != f.sent_items[i] {
                items[items_len as usize] = (i, f.items[i].clone());
                items_len += 1;
            }
        }
        let data = furnace_data(f);
        let mut data_changed = [(0i32, 0i32); 4];
        let mut data_len = 0u8;
        for i in 0..4 {
            if data[i] != f.sent_data[i] {
                data_changed[data_len as usize] = (i as i32, data[i]);
                data_len += 1;
            }
        }
        if items_len > 0 || data_len > 0 {
            st_dirty.push(dp);
            f.sent_items = f.items.clone();
            f.sent_data = data;
            updates.push(FurnaceUpdate { dp, items, items_len, data: data_changed, data_len });
        }
        if f.burn_left == 0 && f.stored_xp == 0.0 && f.items.iter().all(|s| s.is_empty()) {
            idle.push(dp);
        }
    }
    st.dirty.extend(st_dirty);
    for ((dim, pos), ns) in lit {
        g.dim_world_mut(dim).set_block(pos, ns);
    }
    for dp @ (dim, pos) in gone {
        for v in viewers_at(st, dp) {
            close_open(g, v, st, true);
        }
        if let Some(f) = st.furnaces.remove(&dp) {
            drop_at(g, dim, pos, &f.items);
        }
    }
    for dp in idle {
        if !st.open.values().any(|o| (o.dim, o.pos) == dp) {
            st.furnaces.remove(&dp);
        }
    }
    let has_open = !st.open.is_empty();
    for u in &updates {
        if u.items_len > 0 {
            super::redstone::container_changed(g.dim_world_mut(u.dp.0), u.dp.1);
        }
        if !has_open {
            continue;
        }
        for (slot, o) in st.open.iter_mut() {
            if (o.dim, o.pos) != u.dp || !matches!(o.lay, Lay::Furnace(_)) {
                continue;
            }
            let Some(p) = g.players.get_mut(*slot).and_then(|p| p.as_mut()) else { continue };
            for (i, s) in &u.items[..u.items_len as usize] {
                o.state_id = bump(o.state_id);
                p.send(out::container_slot(o.window, o.state_id, *i as i16, s));
            }
            for &(id, v) in &u.data[..u.data_len as usize] {
                p.send(data_pk(o.window, id, v));
            }
        }
    }
}
fn brewing_tick(g: &mut Game, st: &mut State) {
    if st.brewing_stands.is_empty() {
        return;
    }
    sweep(st, g);
    let mut updates: Vec<(DimPos, brewing::ViewerDiff)> = Vec::new();
    let mut state_updates: Vec<(DimPos, u16)> = Vec::new();
    let mut brewed_events: Vec<DimPos> = Vec::new();
    let mut rem_drops: Vec<(DimPos, Stack)> = Vec::new();
    let mut gone: Vec<DimPos> = Vec::new();
    let mut idle: Vec<DimPos> = Vec::new();
    let mut st_dirty: Vec<DimPos> = Vec::new();

    for (&dp @ (dim, pos), bs) in st.brewing_stands.iter_mut() {
        if !be_chunk_ticking(g.dim_world(dim), pos) { continue; }
        let Some(slot) = g.dim_world(dim).chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        let cur = slot.chunk.get(pos.x & 15, pos.y, pos.z & 15);
        if !brewing::is_brewing_stand_state(cur) {
            gone.push(dp);
            continue;
        }
        let out = bs.server_tick();
        if let Some(ns) = out.new_state {
            if ns != cur {
                state_updates.push((dp, ns));
            }
        }
        if out.brewed {
            brewed_events.push(dp);
        }
        for i in 0..out.drops_len as usize {
            rem_drops.push((dp, out.drops[i].clone()));
        }
        if out.changed {
            st_dirty.push(dp);
        }
        if let Some(diff) = bs.take_viewer_diff() {
            st_dirty.push(dp);
            updates.push((dp, diff));
        }
        if bs.is_default() {
            idle.push(dp);
        }
    }

    st.dirty.extend(st_dirty);
    for ((dim, pos), ns) in state_updates {
        // `BrewingStandBlockEntity.serverTick`: `level.setBlock(pos, state, Block.UPDATE_CLIENTS)`.
        let w = g.dim_world_mut(dim);
        w.rs_mute = true;
        w.set_block(pos, ns);
        w.rs_mute = false;
    }
    for (dim, pos) in brewed_events {
        let frame = out::frame(out::level_event(brewing::EV_BREW_SOUND, pos, 0));
        g.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &frame);
    }
    for ((dim, pos), stack) in rem_drops {
        drop_at(g, dim, pos, &[stack]);
    }
    for dp @ (dim, pos) in gone {
        for v in viewers_at(st, dp) {
            close_open(g, v, st, true);
        }
        if let Some(bs) = st.brewing_stands.remove(&dp) {
            drop_at(g, dim, pos, &bs.into_drops());
        }
    }
    for dp in idle {
        if !st.open.values().any(|o| (o.dim, o.pos) == dp) {
            st.brewing_stands.remove(&dp);
        }
    }
    let has_open = !st.open.is_empty();
    for (dp, diff) in &updates {
        if diff.items_len > 0 {
            super::redstone::container_changed(g.dim_world_mut(dp.0), dp.1);
        }
        if !has_open {
            continue;
        }
        for (slot, o) in st.open.iter_mut() {
            if (o.dim, o.pos) != *dp || o.lay != Lay::BrewingStand {
                continue;
            }
            let Some(p) = g.players.get_mut(*slot).and_then(|p| p.as_mut()) else { continue };
            for (i, s) in &diff.items[..diff.items_len as usize] {
                o.state_id = bump(o.state_id);
                p.send(out::container_slot(o.window, o.state_id, *i as i16, s));
            }
            for &(id, v) in &diff.data[..diff.data_len as usize] {
                p.send(data_pk(o.window, id, v));
            }
        }
    }
}

fn campfire_tick(g: &mut Game, st: &mut State) {
    if st.campfires.is_empty() {
        return;
    }
    let mut gone: Vec<DimPos> = Vec::new();
    let mut dirty: Vec<DimPos> = Vec::new();
    let mut completed: Vec<(DimPos, u16, rine_protocol::nbt::Tag, Vec<Stack>)> = Vec::new();
    let mut finished_buf: Vec<Stack> = Vec::new();

    for (&dp @ (dim, pos), cf) in st.campfires.iter_mut() {
        if !be_chunk_ticking(g.dim_world(dim), pos) { continue; }
        let Some(slot) = g.dim_world(dim).chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        let cur = slot.chunk.get(pos.x & 15, pos.y, pos.z & 15);
        if !campfire::is_campfire_state(cur) {
            gone.push(dp);
            continue;
        }
        if campfire::is_lit_state(cur) {
            finished_buf.clear();
            let out = cf.cook_tick(&mut finished_buf);
            if out.changed {
                dirty.push(dp);
            }
            if out.completed {
                completed.push((dp, cur, cf.update_tag(), std::mem::take(&mut finished_buf)));
            }
        } else if cf.cooldown_tick() {
            dirty.push(dp);
        }
    }

    st.dirty.extend(dirty);
    for dp in gone {
        st.campfires.remove(&dp);
    }
    for ((dim, pos), state, update_tag, drops) in completed {
        drop_at(g, dim, pos, &drops);
        sync_campfire_update(g, dim, pos, &update_tag);
        super::blocks::sculk::emit_block_event(
            g,
            dim,
            super::blocks::sculk::GameEvent::BlockChange,
            pos,
            super::blocks::sculk::EventContext::from_block(state),
        );
    }
}

fn jukebox_tick(g: &mut Game, st: &mut State) {
    if st.jukeboxes.is_empty() {
        return;
    }
    let mut gone: Vec<DimPos> = Vec::new();
    let mut stopped: Vec<DimPos> = Vec::new();
    let mut notes: Vec<DimPos> = Vec::new();
    let mut dirty: Vec<DimPos> = Vec::new();

    for (&dp @ (dim, pos), jb) in st.jukeboxes.iter_mut() {
        if !be_chunk_ticking(g.dim_world(dim), pos) { continue; }
        let Some(slot) = g.dim_world(dim).chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        let cur = slot.chunk.get(pos.x & 15, pos.y, pos.z & 15);
        if !jukebox::is_jukebox_state(cur) {
            gone.push(dp);
            continue;
        }
        // `JukeboxBlock.getTicker`: only ticks when `HAS_RECORD` is true.
        if !jukebox::has_record_state(cur) {
            continue;
        }
        let out = jb.server_tick();
        if out.stopped {
            stopped.push(dp);
        }
        if out.emit_note_particle {
            notes.push(dp);
        }
        if out.changed {
            dirty.push(dp);
        }
    }

    st.dirty.extend(dirty);
    for dp @ (dim, pos) in gone {
        if st.jukeboxes.remove(&dp).is_some() {
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_STOP_SONG, pos, 0)));
        }
    }
    for (dim, pos) in stopped {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_STOP_SONG, pos, 0)));
        super::redstone::jukebox_changed(g.dim_world_mut(dim), pos);
    }
    let note_pid = jukebox::note_particle_id();
    if note_pid != u32::MAX {
        for (dim, pos) in notes {
            // `JukeboxSongPlayer.spawnMusicParticles`: `random.nextInt(4) / 24.0F`
            let seed = g.tick ^ ((pos.x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)) ^ ((pos.z as u64) << 11) ^ (pos.y as u64);
            let color = ((entity::rand_f64(seed) * 4.0) as i32).clamp(0, 3) as f32 / 24.0;
            let pkt = out::frame(out::level_particles(
                note_pid,
                false,
                [pos.x as f64 + 0.5, pos.y as f64 + 1.2, pos.z as f64 + 0.5],
                [color, 0.0, 0.0],
                1.0,
                0,
            ));
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            g.send_chunk_viewers_dim(dim, cp, &pkt);
        }
    }
}

fn beacon_tick(g: &mut Game, st: &mut State) {
    if st.beacons.is_empty() {
        return;
    }
    sweep(st, g);
    let mut gone: Vec<DimPos> = Vec::new();
    let mut st_dirty: Vec<DimPos> = Vec::new();
    let mut effect_pulses: Vec<(DimPos, i32, Option<u8>, Option<u8>, i32)> = Vec::new();
    let mut ambient_sounds: Vec<DimPos> = Vec::new();
    let mut activated: Vec<(DimPos, i32)> = Vec::new();
    let mut deactivated: Vec<DimPos> = Vec::new();
    let mut viewer_diffs: Vec<(DimPos, beacon::ViewerDiff)> = Vec::new();
    let mut sync_beacons: Vec<(DimPos, Beacon)> = Vec::new();

    for (&dp @ (dim, pos), b) in st.beacons.iter_mut() {
        if !be_chunk_ticking(g.dim_world(dim), pos) { continue; }
        let w = g.dim_world(dim);
        let Some(slot) = w.chunks.get(&ChunkPos::new(pos.x >> 4, pos.z >> 4)) else { continue };
        let cur = slot.chunk.get(pos.x & 15, pos.y, pos.z & 15);
        if !beacon::is_beacon_state(cur) {
            gone.push(dp);
            continue;
        }
        let min_y = slot.chunk.min_y();
        let dim_height = slot.chunk.dim.height();
        let col = ((pos.z & 15) * 16 + (pos.x & 15)) as usize;
        let world_surface_y = (min_y + slot.chunk.world_surface[col] as i32).max(pos.y);
        let out = b.server_tick(pos, g.tick, min_y, world_surface_y, |x, y, z| w.get_block(x, y, z));
        if out.apply_effects {
            effect_pulses.push((dp, out.levels, out.primary, out.secondary, dim_height));
        }
        if out.play_ambient {
            ambient_sounds.push(dp);
        }
        if out.activated {
            activated.push((dp, out.levels));
        }
        if out.deactivated {
            deactivated.push(dp);
        }
        if out.changed {
            st_dirty.push(dp);
        }
        if out.changed || out.activated || out.deactivated {
            sync_beacons.push((dp, b.clone()));
        }
        if let Some(diff) = b.take_viewer_diff() {
            st_dirty.push(dp);
            viewer_diffs.push((dp, diff));
        }
    }

    st.dirty.extend(st_dirty);
    for dp in gone {
        for v in viewers_at(st, dp) {
            close_open(g, v, st, true);
        }
        if st.beacons.remove(&dp).is_some() {
            deactivated.push(dp);
        }
    }
    for ((dim, pos), levels, primary, secondary, dim_height) in effect_pulses {
        let range = beacon::effect_range(levels);
        let min = [pos.x as f64 - range, pos.y as f64 - range, pos.z as f64 - range];
        let max = [
            pos.x as f64 + 1.0 + range,
            pos.y as f64 + 1.0 + range + dim_height as f64,
            pos.z as f64 + 1.0 + range,
        ];
        let dur = beacon::effect_duration_ticks(levels);
        let amp = beacon::primary_amplifier(levels, primary, secondary);
        let has_sec = beacon::has_secondary_effect(levels, primary, secondary);
        let targets: Vec<i32> = g
            .players
            .iter()
            .filter_map(|opt| opt.as_ref())
            .filter(|p| {
                p.dim == dim
                    && !p.dead
                    && p.gamemode != 3
                    && p.pos[0] + 0.3 > min[0]
                    && p.pos[0] - 0.3 < max[0]
                    && p.pos[1] + 1.8 > min[1]
                    && p.pos[1] < max[1]
                    && p.pos[2] + 0.3 > min[2]
                    && p.pos[2] - 0.3 < max[2]
            })
            .map(|p| p.eid)
            .collect();
        for eid in targets {
            if let Some(pdef) = primary.and_then(|i| crate::components::potion::MOB_EFFECTS.get(i as usize)) {
                super::cmd::commands::effect::add_effect(
                    g,
                    eid,
                    super::cmd::commands::effect::Effect::new(pdef.id, dur, amp, true, true, true),
                );
            }
            if has_sec {
                if let Some(sdef) = secondary.and_then(|i| crate::components::potion::MOB_EFFECTS.get(i as usize)) {
                    super::cmd::commands::effect::add_effect(
                        g,
                        eid,
                        super::cmd::commands::effect::Effect::new(sdef.id, dur, 0, true, true, true),
                    );
                }
            }
        }
    }
    for (dp, b) in sync_beacons {
        beacon::broadcast_block_entity_data(g, dp.0, dp.1, &b);
    }
    for (dim, pos) in ambient_sounds {
        super::track::sound_near_dim(
            g,
            dim,
            "minecraft:block.beacon.ambient",
            4,
            [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
    }
    for ((dim, pos), levels) in activated {
        super::track::sound_near_dim(
            g,
            dim,
            "minecraft:block.beacon.activate",
            4,
            [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
        // `new AABB(x, y, z, x, y - 4, z).inflate(10.0, 5.0, 10.0)`
        let min = [pos.x as f64 - 10.0, pos.y as f64 - 9.0, pos.z as f64 - 10.0];
        let max = [pos.x as f64 + 10.0, pos.y as f64 + 5.0, pos.z as f64 + 10.0];
        let adv_slots: Vec<usize> = g
            .players
            .iter()
            .enumerate()
            .filter_map(|(ps, opt)| {
                let p = opt.as_ref()?;
                (p.dim == dim
                    && !p.dead
                    && p.gamemode != 3
                    && p.pos[0] + 0.3 > min[0]
                    && p.pos[0] - 0.3 < max[0]
                    && p.pos[1] + 1.8 > min[1]
                    && p.pos[1] < max[1]
                    && p.pos[2] + 0.3 > min[2]
                    && p.pos[2] - 0.3 < max[2])
                    .then_some(ps)
            })
            .collect();
        for ps in adv_slots {
            g.check_construct_beacon_advancements(ps, levels);
        }
    }
    for (dim, pos) in deactivated {
        super::track::sound_near_dim(
            g,
            dim,
            "minecraft:block.beacon.deactivate",
            4,
            [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
    }
    if !st.open.is_empty() {
        for (dp, diff) in &viewer_diffs {
            for (slot, o) in st.open.iter() {
                if (o.dim, o.pos) != *dp || o.lay != Lay::Beacon {
                    continue;
                }
                let Some(p) = g.players.get_mut(*slot).and_then(|p| p.as_mut()) else { continue };
                for &(id, v) in &diff.data[..diff.len as usize] {
                    p.send(data_pk(o.window, id, v));
                }
            }
        }
    }
}

/// Live beacon NBT summary for `/data get block`.
pub fn beacon_data(pos: BlockPos) -> Option<(i32, Option<&'static str>, Option<&'static str>)> {
    beacon_data_in(DimensionId::Overworld, pos)
}

pub fn beacon_data_in(dim: DimensionId, pos: BlockPos) -> Option<(i32, Option<&'static str>, Option<&'static str>)> {
    let st = lock_state();
    let b = st.beacons.get(&(dim, pos))?;
    let prim = b.primary_power().and_then(|i| crate::components::potion::MOB_EFFECTS.get(i as usize)).map(|d| d.id);
    let sec = b.secondary_power().and_then(|i| crate::components::potion::MOB_EFFECTS.get(i as usize)).map(|d| d.id);
    Some((b.levels(), prim, sec))
}

/// `ServerGamePacketListenerImpl.handleSetBeaconPacket` + `BeaconMenu.updateEffects`.
pub fn set_beacon(g: &mut Game, slot: usize, primary: Option<i32>, secondary: Option<i32>) {
    let Some((dim, ppos)) = g.player(slot).map(|p| (p.dim, p.pos)) else { return };
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some((dp @ (bdim, pos), window, has_payment)) = st
        .open
        .get(&slot)
        .and_then(|o| (o.lay == Lay::Beacon).then(|| ((o.dim, o.pos), o.window, !o.grid[0].is_empty())))
    else {
        return;
    };
    if dim != bdim {
        return;
    }
    let state = g.dim_world(bdim).get_block(pos.x, pos.y, pos.z);
    let d2 = (ppos[0] - (pos.x as f64 + 0.5)).powi(2)
        + (ppos[1] - (pos.y as f64 + 0.5)).powi(2)
        + (ppos[2] - (pos.z as f64 + 0.5)).powi(2);
    if !beacon::is_beacon_state(state) || d2 > 64.0 {
        return;
    }
    let decode_opt = |v: Option<i32>| -> Result<Option<u8>, ()> {
        match v {
            None => Ok(None),
            Some(id) if id >= 0 && (id as usize) < crate::components::potion::MOB_EFFECTS.len() => Ok(Some(id as u8)),
            Some(_) => Err(()),
        }
    };
    let (Ok(prim), Ok(sec)) = (decode_opt(primary), decode_opt(secondary)) else {
        drop(st);
        super::cmd::commands::players::disconnect(g, slot, &rine_protocol::text::Text::key("multiplayer.disconnect.generic"));
        return;
    };
    let levels = st.beacons.get(&dp).map_or(0, Beacon::levels);
    if !has_payment || !beacon::validate_effects(prim, sec, levels) {
        drop(st);
        super::cmd::commands::players::disconnect(g, slot, &rine_protocol::text::Text::key("multiplayer.disconnect.generic"));
        return;
    }
    let (play_select, diff, b_snap) = {
        let b = st.beacons.entry(dp).or_default();
        let play = b.set_effects(prim, sec);
        let diff = b.take_viewer_diff();
        (play, diff, b.clone())
    };
    let (new_sid, new_slot0) = if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0].count -= 1;
        if o.grid[0].count <= 0 {
            o.grid[0] = Stack::EMPTY;
        }
        o.state_id = bump(o.state_id);
        (o.state_id, o.grid[0].clone())
    } else {
        (0, Stack::EMPTY)
    };
    st.dirty.insert(dp);
    let viewer_windows: Vec<(usize, i32)> = st
        .open
        .iter()
        .filter_map(|(&ps, o)| ((o.dim, o.pos) == dp && o.lay == Lay::Beacon).then_some((ps, o.window)))
        .collect();
    drop(st);
    if let Some(p) = g.player(slot) {
        p.send(out::container_slot(window, new_sid, 0, &new_slot0));
    }
    if let Some(diff) = diff {
        for (ps, win) in viewer_windows {
            if let Some(p) = g.player(ps) {
                for &(id, v) in &diff.data[..diff.len as usize] {
                    p.send(data_pk(win, id, v));
                }
            }
        }
    }
    if play_select {
        super::track::sound_near_dim(
            g,
            bdim,
            "minecraft:block.beacon.power_select",
            4,
            [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
    }
    beacon::broadcast_block_entity_data(g, bdim, pos, &b_snap);
}

/// A block was removed in Overworld: drop its container contents and close open windows.
pub fn block_removed(g: &mut Game, pos: BlockPos, old_state: u16) {
    block_removed_in(g, DimensionId::Overworld, pos, old_state);
}

/// Dimension-aware container removal: drop contents (except shulker boxes) and close open windows.
pub fn block_removed_in(g: &mut Game, dim: DimensionId, pos: BlockPos, old_state: u16) {
    let dp = (dim, pos);
    let shulker = rine_data::get().blocks.block_of(old_state).name.ends_with("shulker_box");
    if !shulker {
        if let Some(unpacked) = super::structures::unpack_container_loot_in(g, dim, pos, 27, None) {
            let mut st_loot = lock_state();
            st_loot.chests.insert(dp, unpacked);
        }
    }
    let mut st = lock_state();
    for v in viewers_at(&st, dp) {
        close_open(g, v, &mut st, true);
    }
    let mut drops: Vec<Stack> = Vec::new();
    if let Some(items) = st.chests.remove(&dp) {
        if !shulker {
            drops.extend(items);
        }
    }
    let mut furnace_xp = 0.0f32;
    if let Some(f) = st.furnaces.remove(&dp) {
        drops.extend(f.items);
        furnace_xp = f.stored_xp;
    }
    if let Some(bs) = st.bookshelves.remove(&dp) {
        drops.extend(bs.items);
    }
    if let Some(c) = st.crafters.remove(&dp) {
        drops.extend(c.items().iter().cloned());
    }
    if let Some(bs) = st.brewing_stands.remove(&dp) {
        drops.extend(bs.into_drops());
    }
    if let Some(cf) = st.campfires.remove(&dp) {
        drops.extend(cf.into_drops());
    }
    let beacon_removed = st.beacons.remove(&dp).is_some();
    let lectern_drop = st.lecterns.remove(&dp).and_then(|l| l.drop_on_break(old_state));
    let jukebox_drop = st.jukeboxes.remove(&dp).and_then(|mut jb| jb.pop_out().map(|(d, _)| d));
    let was_jukebox = jukebox::is_jukebox_state(old_state);
    st.active_crafters.retain(|&p| p != dp);
    if st.hoppers.remove(&dp).is_some() {
        if let Some(i) = st.hopper_order.iter().position(|&p| p == dp) {
            st.hopper_order.remove(i);
        }
    }
    st.dirty.remove(&dp);
    drop(st);
    drop_at(g, dim, pos, &drops);
    if beacon_removed {
        // `BeaconBlockEntity.setRemoved`
        super::track::sound_near_dim(
            g,
            dim,
            "minecraft:block.beacon.deactivate",
            4,
            [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
    }
    if let Some(book) = lectern_drop {
        let (sx, sz) = lectern::facing_step(old_state);
        let at = [pos.x as f64 + 0.5 + 0.25 * sx, pos.y as f64 + 1.0, pos.z as f64 + 0.5 + 0.25 * sz];
        entity::spawn_item_in(g, dim, at, [0.0, 0.0, 0.0], book, 10);
    }
    if let Some(disc) = jukebox_drop {
        spawn_popped_disc(g, dim, pos, disc);
    }
    if was_jukebox {
        // `JukeboxBlockEntity.setRemoved`
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        g.send_chunk_viewers_dim(dim, cp, &out::frame(out::level_event(jukebox::LEVEL_EVENT_STOP_SONG, pos, 0)));
        super::redstone::jukebox_changed(g.dim_world_mut(dim), pos);
    }
    if furnace_xp > 0.0 {
        let seed = g.tick ^ ((pos.x as u64) << 20) ^ (pos.z as u64);
        let whole = furnace_xp.floor() as i32;
        let extra = if (entity::rand_f64(seed) as f32) < (furnace_xp - whole as f32) { 1 } else { 0 };
        g.entities.spawn_xp_orbs_in(&mut g.next_eid, dim, [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5], whole + extra, seed);
    }
    // `Containers.updateNeighboursAfterDestroy`
    super::redstone::container_changed(g.dim_world_mut(dim), pos);
}

// ------------------------------------------------------------------ state

/// Furnace flavour: block name and recipe table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fk {
    Furnace,
    Smoker,
    Blast,
}

/// Mount inventory kind (`HorseInventoryMenu` / `NautilusInventoryMenu` / `AbstractMountInventoryMenu`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountInvKind {
    Horse,
    Llama,
    Nautilus,
    HappyGhast,
}

/// Window layout. Slot numbers are the vanilla ones of each menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lay {
    /// Player inventory (window 0), 2x2 crafting.
    Inv,
    /// Crafting table, 3x3 grid.
    Table,
    /// A plain slot container of `n` slots (chest 27, double chest 54,
    /// dispenser / dropper 9, hopper 5); `shulker` rejects shulker boxes.
    Store { n: u8, shulker: bool },
    /// Mount inventory (`HorseInventoryMenu` / `NautilusInventoryMenu`): slot 0 saddle/harness,
    /// slot 1 armor/carpet, slots `2..2+columns*3` chest slots, followed by 36 player inv slots.
    Mount { columns: u8, kind: MountInvKind },
    Furnace(Fk),
    /// Stonecutter (`StonecutterMenu`): slot 0 input, slot 1 result, selected recipe index (`-1` none).
    Stonecutter(i32),
    /// Crafter (`CrafterMenu`): slots 0..9 grid, 9..45 inv, 45 non-interactive result. Low 9 bits = disabled slots.
    Crafter(u16),
    /// Villager / WanderingTrader (`MerchantMenu`): slots 0..2 payment, 2 sell result, 3..39 inv.
    Merchant(i32),
    /// Lectern (`LecternMenu`): single read-only book slot 0.
    Lectern,
    /// Anvil (`AnvilMenu`): slots 0..2 inputs, 2 result, 3..39 inv.
    Anvil,
    /// Enchanting table (`EnchantmentMenu`): slot 0 item, slot 1 lapis, 2..38 inv.
    Enchanting,
    /// Brewing stand (`BrewingStandMenu`): slots 0..3 bottles, 3 ingredient, 4 fuel, 5..41 inv.
    BrewingStand,
    /// Grindstone (`GrindstoneMenu`): slots 0..2 inputs, 2 result, 3..39 inv.
    Grindstone,
    /// Smithing table (`SmithingMenu`): slot 0 template, 1 base, 2 addition, 3 result, 4..40 inv.
    Smithing,
    /// Beacon (`BeaconMenu`): slot 0 payment item (max stack 1), 1..37 inv.
    Beacon,
    /// Loom (`LoomMenu`): slot 0 banner, 1 dye, 2 pattern, 3 result, 4..40 inv.
    Loom,
    /// Cartography table (`CartographyTableMenu`): slot 0 map, 1 additional, 2 result, 3..39 inv.
    Cartography,
}

impl Lay {
    /// Window slots (vanilla `slots.size()`).
    pub fn size(self) -> usize {
        match self {
            Lay::Inv | Lay::Table | Lay::Crafter(_) => 46,
            Lay::Store { n, .. } => n as usize + 36,
            Lay::Mount { columns, .. } => 2 + (columns as usize) * 3 + 36,
            Lay::Furnace(_) | Lay::Merchant(_) | Lay::Anvil | Lay::Grindstone | Lay::Cartography => 39,
            Lay::Smithing | Lay::Loom => 40,
            Lay::Stonecutter(_) | Lay::Enchanting => 38,
            Lay::BrewingStand => 41,
            Lay::Beacon => 37,
            Lay::Lectern => 1,
        }
    }
    /// Working array length: the window plus, for containers, an extra
    /// entry at `size()` holding the player's offhand.
    fn work_len(self) -> usize {
        self.size() + usize::from(self != Lay::Inv)
    }
    fn offhand(self) -> usize {
        if self == Lay::Inv {
            45
        } else {
            self.size()
        }
    }
    fn result(self) -> Option<usize> {
        match self {
            Lay::Inv | Lay::Table => Some(0),
            Lay::Furnace(_) | Lay::Merchant(_) | Lay::Anvil | Lay::Grindstone | Lay::Cartography => Some(2),
            Lay::Smithing | Lay::Loom => Some(3),
            Lay::Stonecutter(_) => Some(1),
            Lay::Crafter(_) => Some(45),
            Lay::Store { .. } | Lay::Mount { .. } | Lay::Lectern | Lay::Enchanting | Lay::BrewingStand | Lay::Beacon => None,
        }
    }
    fn craft(self) -> bool {
        matches!(self, Lay::Inv | Lay::Table | Lay::Stonecutter(_))
    }
    /// (first grid slot, grid width) of a crafting window.
    fn grid(self) -> Option<(usize, usize)> {
        match self {
            Lay::Inv => Some((1, 2)),
            Lay::Table => Some((1, 3)),
            _ => None,
        }
    }
    /// Window slot of the container's own slots (crafting grid, chest, furnace, stonecutter, crafter).
    fn container_offset(self) -> usize {
        usize::from(self == Lay::Table)
    }
    fn container_len(self) -> usize {
        match self {
            Lay::Inv => 0,
            Lay::Table | Lay::Crafter(_) => 9,
            Lay::Store { n, .. } => n as usize,
            Lay::Mount { columns, .. } => 2 + (columns as usize) * 3,
            Lay::Furnace(_) | Lay::Merchant(_) | Lay::Anvil | Lay::Grindstone | Lay::Cartography => 3,
            Lay::Smithing | Lay::Loom => 4,
            Lay::Stonecutter(_) | Lay::Enchanting => 2,
            Lay::BrewingStand => brewing::SLOTS,
            Lay::Lectern | Lay::Beacon => 1,
        }
    }
    /// Player inventory index -> window slot (None when not in this window).
    fn from_inv(self, i: usize) -> Option<usize> {
        match self {
            Lay::Inv => Some(i),
            Lay::Table => (9..=44).contains(&i).then(|| i + 1),
            Lay::Store { n, .. } => (9..=44).contains(&i).then(|| i - 9 + n as usize),
            Lay::Mount { columns, .. } => {
                let n = 2 + (columns as usize) * 3;
                (9..=44).contains(&i).then(|| i - 9 + n)
            }
            Lay::Furnace(_) | Lay::Merchant(_) | Lay::Anvil | Lay::Grindstone | Lay::Cartography => (9..=44).contains(&i).then(|| i - 6),
            Lay::Smithing | Lay::Loom => (9..=44).contains(&i).then(|| i - 5),
            Lay::Stonecutter(_) | Lay::Enchanting => (9..=44).contains(&i).then(|| i - 7),
            Lay::BrewingStand => (9..=44).contains(&i).then(|| i - 4),
            Lay::Beacon => (9..=44).contains(&i).then(|| i - 8),
            Lay::Crafter(_) => (9..=44).contains(&i).then_some(i),
            Lay::Lectern => None,
        }
    }
    /// Window slot -> player inventory index (None for container slots).
    fn to_inv(self, w: usize) -> Option<usize> {
        match self {
            Lay::Inv => Some(w),
            Lay::Table => (10..46).contains(&w).then(|| w - 1),
            Lay::Store { n, .. } => (n as usize..n as usize + 36).contains(&w).then(|| w - n as usize + 9),
            Lay::Mount { columns, .. } => {
                let n = 2 + (columns as usize) * 3;
                (n..n + 36).contains(&w).then(|| w - n + 9)
            }
            Lay::Furnace(_) | Lay::Merchant(_) | Lay::Anvil | Lay::Grindstone | Lay::Cartography => (3..39).contains(&w).then(|| w + 6),
            Lay::Smithing | Lay::Loom => (4..40).contains(&w).then(|| w + 5),
            Lay::Stonecutter(_) | Lay::Enchanting => (2..38).contains(&w).then(|| w + 7),
            Lay::BrewingStand => (5..41).contains(&w).then(|| w + 4),
            Lay::Beacon => (1..37).contains(&w).then(|| w + 8),
            Lay::Crafter(_) => (9..45).contains(&w).then_some(w),
            Lay::Lectern => None,
        }
    }
}

/// Applies `ServerboundContainerButtonClickPacket` for `StonecutterMenu.clickMenuButton`
/// without taking `&Game`. Returns `(window, selected_idx, state_id, visible_slots)`.
pub fn apply_button_click(slot: usize, window: i32, button_id: i32, inv: &Inventory) -> Option<(i32, i32, i32, Vec<Stack>)> {
    if button_id < 0 {
        return None;
    }
    let mut st = lock_state();
    let o = st.open.get_mut(&slot)?;
    if o.window != window || !matches!(o.lay, Lay::Stonecutter(_)) {
        return None;
    }
    let input = o.grid[0].clone();
    if input.is_empty() {
        return None;
    }
    let res = crate::stonecutter::recipe_at(input.item, button_id as usize)?;
    o.lay = Lay::Stonecutter(button_id);
    o.grid[1] = res;
    o.state_id = bump(o.state_id);
    let win = load(inv, o.lay, &o.grid[..2]);
    Some((o.window, button_id, o.state_id, win[..o.lay.size()].to_vec()))
}

struct ContainerLut {
    hopper_block: u16,
    bucket_id: u32,
    shulker_item: Vec<bool>,
    furnace_kind: Vec<Option<Fk>>,
    furnace_lit: Vec<bool>,
    furnace_toggle_lit: Vec<u16>,
}

static CONTAINER_LUT: OnceLock<ContainerLut> = OnceLock::new();

fn container_lut() -> &'static ContainerLut {
    CONTAINER_LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let n_states = b.states.len();
        let mut furnace_kind = vec![None; n_states];
        let mut furnace_lit = vec![false; n_states];
        let mut furnace_toggle_lit = vec![0u16; n_states];
        for s in 0..n_states {
            let st = s as u16;
            let fk = match b.block_of(st).name.as_str() {
                "minecraft:furnace" => Some(Fk::Furnace),
                "minecraft:smoker" => Some(Fk::Smoker),
                "minecraft:blast_furnace" => Some(Fk::Blast),
                _ => None,
            };
            furnace_kind[s] = fk;
            if fk.is_some() {
                let lit = b.get_prop(st, "lit") == Some("true");
                furnace_lit[s] = lit;
                furnace_toggle_lit[s] = b.with_prop(st, "lit", if lit { "false" } else { "true" }).unwrap_or(st);
            }
        }
        let hopper_block = b.block("minecraft:hopper").map_or(u16::MAX, |bi| bi.id as u16);
        let bucket_id = d.registries.id("minecraft:item", "minecraft:bucket").unwrap_or(0);
        let shulker_item = d.items.items.iter().map(|it| it.name.ends_with("shulker_box")).collect();
        ContainerLut {
            hopper_block,
            bucket_id,
            shulker_item,
            furnace_kind,
            furnace_lit,
            furnace_toggle_lit,
        }
    })
}

#[derive(Default)]
pub(super) struct State {
    next_window: i32,
    open: AHashMap<usize, Open>,
    drags: AHashMap<usize, Drag>,
    /// Slot containers by `(DimensionId, BlockPos)` (chest halves, barrels, shulker boxes,
    /// dispensers, droppers, hoppers). Loaded with their chunk.
    pub(super) chests: AHashMap<DimPos, Vec<Stack>>,
    pub(super) furnaces: AHashMap<DimPos, Furnace>,
    /// `ChiseledBookShelfBlockEntity` live state by `(DimensionId, BlockPos)`.
    pub(super) bookshelves: AHashMap<DimPos, Bookshelf>,
    /// `CrafterBlockEntity` live state by `(DimensionId, BlockPos)`.
    pub(super) crafters: AHashMap<DimPos, Crafter>,
    /// `LecternBlockEntity` live state by `(DimensionId, BlockPos)`.
    pub(super) lecterns: AHashMap<DimPos, Lectern>,
    /// `BrewingStandBlockEntity` live state by `(DimensionId, BlockPos)`.
    pub(super) brewing_stands: AHashMap<DimPos, BrewingStand>,
    /// `BeaconBlockEntity` live state by `(DimensionId, BlockPos)`.
    pub(super) beacons: AHashMap<DimPos, Beacon>,
    /// `JukeboxBlockEntity` live state by `(DimensionId, BlockPos)`.
    pub(super) jukeboxes: AHashMap<DimPos, Jukebox>,
    /// `CampfireBlockEntity` live state by `(DimensionId, BlockPos)`.
    pub(super) campfires: AHashMap<DimPos, Campfire>,
    /// Crafters currently counting down their 6-tick `crafting=true` animation.
    pub(super) active_crafters: Vec<DimPos>,
    /// Hopper cooldown / last tick, by `(DimensionId, BlockPos)`, ticked in `hopper_order`
    /// (load / placement order, like the level's block entity tickers).
    pub(super) hoppers: AHashMap<DimPos, super::blockinv::Hopper>,
    pub(super) hopper_order: Vec<DimPos>,
    pub(super) changed_buf: Vec<DimPos>,
    /// Ender chest contents per player.
    pub(super) ender: AHashMap<Uuid, Vec<Stack>>,
    /// Entity container & mount inventories (`chest_minecart`, `hopper_minecart`, `chest_boat`,
    /// `copper_golem`, `horse`/`donkey`/`mule`/`llama`/`nautilus`/`happy_ghast`) by entity id.
    pub(super) entity_stores: AHashMap<i32, Vec<Stack>>,
    /// Virtual generic_9x1..9x6 store contents per player slot.
    pub(super) virtual_stores: AHashMap<usize, Vec<Stack>>,
    /// Containers changed since their block entity NBT was last written.
    pub(super) dirty: AHashSet<DimPos>,
}

/// Where the container slots of an open window live.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Src {
    None,
    One(DimPos),
    /// Double chest: the first half (top rows), then the second.
    Two(DimPos, DimPos),
    Ender(Uuid),
    Entity(i32),
    /// Virtual store menu (`generic_9x1`..`generic_9x6`) owned by player slot.
    Virtual(usize),
}

impl Src {
    fn covers(self, p: DimPos) -> bool {
        match self {
            Src::One(a) => a == p,
            Src::Two(a, b) => a == p || b == p,
            _ => false,
        }
    }
    fn overlaps(self, o: Src) -> bool {
        match (self, o) {
            (Src::Ender(a), Src::Ender(b)) => a == b,
            (Src::Entity(a), Src::Entity(b)) => a == b,
            (Src::Virtual(a), Src::Virtual(b)) => a == b,
            (Src::One(a), x) | (x, Src::One(a)) => x.covers(a),
            (Src::Two(a, b), x) => x.covers(a) || x.covers(b),
            _ => false,
        }
    }
}

/// Per-open-window `AnvilMenu` state.
#[derive(Clone, Debug, Default)]
struct AnvilState {
    item_name: Option<String>,
    cost: i32,
    repair_item_count_cost: i32,
    only_renaming: bool,
    rng: u64,
}

impl AnvilState {
    fn new(tick: u64, eid: i32) -> Self {
        let seed = tick
            .wrapping_add(1)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15)
            ^ (eid as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        Self {
            rng: if seed == 0 { 0x2545_F491_4F6C_DD1D } else { seed },
            ..Self::default()
        }
    }

    #[inline]
    fn cost(&self) -> i32 {
        self.cost
    }

    #[inline]
    fn may_take(&self, xp_level: i32, creative: bool, has_result: bool) -> bool {
        (creative || xp_level >= self.cost) && self.cost > 0 && has_result
    }

    fn recompute(&mut self, input: &Stack, addition: &Stack, creative: bool) -> Stack {
        let res = super::blocks::anvil::compute_result(input, addition, self.item_name.as_deref(), creative);
        self.cost = res.cost;
        self.repair_item_count_cost = res.repair_item_count_cost;
        self.only_renaming = res.only_renaming;
        res.output
    }

    fn set_name(&mut self, validated: String, input: &Stack, addition: &Stack, creative: bool) -> Option<Stack> {
        if self.item_name.as_deref() == Some(validated.as_str()) {
            return None;
        }
        self.item_name = Some(validated);
        Some(self.recompute(input, addition, creative))
    }

    /// Consumes anvil inputs on take (`AnvilMenu.onTake`) and returns XP levels to deduct.
    fn consume_on_take(&mut self, input: &mut Stack, addition: &mut Stack, creative: bool) -> i32 {
        let deduct = if creative { 0 } else { self.cost };
        if self.repair_item_count_cost > 0 {
            if !addition.is_empty() && addition.count > self.repair_item_count_cost {
                addition.count -= self.repair_item_count_cost;
            } else {
                *addition = Stack::EMPTY;
            }
        } else if !self.only_renaming {
            *addition = Stack::EMPTY;
        }
        *input = Stack::EMPTY;
        self.cost = 0;
        self.repair_item_count_cost = 0;
        self.only_renaming = false;
        deduct
    }

    fn next_f32(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.rng = x;
        let bits = (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as u32;
        bits as f32 * (1.0 / ((1u32 << 24) as f32))
    }
}

/// A non-inventory window open by one player.
struct Open {
    eid: i32,
    window: i32,
    state_id: i32,
    lay: Lay,
    /// Dimension of the clicked block.
    dim: DimensionId,
    /// The clicked block (lid animation, distance checks).
    pos: BlockPos,
    src: Src,
    /// Crafting table grid (per player; chests and furnaces keep theirs in `State`).
    grid: [Stack; 9],
    anvil: AnvilState,
    enchant: EnchantingState,
    loom: LoomState,
    last_sound_tick: u64,
}

/// Furnace block entity state, keyed by block position.
pub(super) struct Furnace {
    pub(super) kind: Fk,
    pub(super) items: [Stack; 3],
    pub(super) burn_left: i32,
    pub(super) burn_total: i32,
    pub(super) cook: i32,
    pub(super) cook_total: i32,
    pub(super) stored_xp: f32,
    sent_items: [Stack; 3],
    sent_data: [i32; 4],
}

impl Furnace {
    pub(super) fn new(kind: Fk) -> Self {
        Furnace {
            kind,
            items: [Stack::EMPTY; 3],
            burn_left: 0,
            burn_total: 0,
            cook: 0,
            cook_total: 0,
            stored_xp: 0.0,
            sent_items: [Stack::EMPTY; 3],
            sent_data: [0; 4],
        }
    }

    fn step(&mut self) {
        let smelt = if self.items[0].is_empty() { None } else { smelt_for(self.kind, self.items[0].item) };
        let can = match smelt {
            Some(s) => {
                let out = &self.items[2];
                out.is_empty() || (out.same_kind(&s.result) && out.count + s.result.count <= out.effective_max_stack())
            }
            None => false,
        };
        if self.burn_left > 0 {
            self.burn_left -= 1;
        }
        if self.burn_left == 0 && can && !self.items[1].is_empty() {
            let fuel = self.items[1].item;
            let t = fuel_time_for_stack(&self.items[1]);
            if t > 0 {
                self.burn_left = t;
                self.burn_total = t;
                self.items[1].count -= 1;
                norm(&mut self.items[1]);
                if let Some(rem) = remainder(fuel) {
                    if self.items[1].is_empty() {
                        self.items[1] = Stack::new(rem, 1);
                    }
                }
            }
        }
        if self.burn_left > 0 && can {
            if let Some(s) = smelt {
                self.cook_total = s.time;
                self.cook += 1;
                if self.cook >= self.cook_total {
                    self.cook = 0;
                    self.items[0].count -= 1;
                    norm(&mut self.items[0]);
                    let out = &mut self.items[2];
                    if out.is_empty() {
                        *out = s.result.clone();
                    } else {
                        out.count += s.result.count;
                    }
                    self.stored_xp += s.xp;
                }
            }
        } else if self.cook > 0 {
            self.cook = (self.cook - 2).max(0);
        }
    }
}

/// Drag (quick craft) state of one player.
#[derive(Default, Clone, Debug)]
pub struct Drag {
    status: u8,
    ty: i32,
    slots: Vec<usize>,
}

/// Side effects of a click that the caller applies to the player and world.
#[derive(Default, Debug)]
pub struct Fx {
    /// Items for the player's inventory (overflow is dropped).
    pub give: Vec<Stack>,
    /// Items thrown into the world.
    pub throw: Vec<Stack>,
    /// Optional bundle interaction sound emitted from the player.
    pub sound: Option<crate::item_use::bundle::BundleSound>,
    /// Crafted `(result_item, non_empty_ingredient_items, count)` for `RecipeCraftedTrigger`.
    pub crafted: Vec<(u32, [u32; 9], u8)>,
    /// Crafted `(result_item, result_stack_count)` for `Stats.ITEM_CRAFTED`.
    pub crafted_counts: Vec<(u32, i32)>,
}

/// Comparator reading of a stored container (vanilla
/// `AbstractContainerMenu.getRedstoneSignalFromContainer`). None when the
/// position holds no stored container.
pub fn analog_signal(pos: BlockPos, state: u16) -> Option<u8> {
    analog_signal_in(DimensionId::Overworld, pos, state)
}

pub fn analog_signal_in(dim: DimensionId, pos: BlockPos, state: u16) -> Option<u8> {
    let dp = (dim, pos);
    let st = lock_state();
    if bookshelf::is_bookshelf_state(state) {
        return Some(st.bookshelves.get(&dp).map_or(0, Bookshelf::analog_signal));
    }
    if crafter::is_crafter_state(state) {
        return Some(st.crafters.get(&dp).map_or(0, Crafter::analog_signal));
    }
    if brewing::is_brewing_stand_state(state) {
        return Some(st.brewing_stands.get(&dp).map_or(0, BrewingStand::analog_signal));
    }
    if lectern::is_lectern_state(state) {
        return Some(if lectern::has_book_state(state) {
            st.lecterns.get(&dp).map_or(0, Lectern::analog_signal)
        } else {
            0
        });
    }
    if jukebox::is_jukebox_state(state) {
        return Some(st.jukeboxes.get(&dp).map_or(0, Jukebox::comparator_output));
    }
    if let Some(c) = st.chests.get(&dp) {
        if let Some(partner) = blockinv::chest_partner(pos, state) {
            if let Some(p) = st.chests.get(&(dim, partner)) {
                return Some(signal_of_pair(c, p));
            }
        }
        Some(signal_of(c))
    } else {
        st.furnaces.get(&dp).map(|f| signal_of(&f.items))
    }
}

/// `getRedstoneSignalFromContainer` for a list of slots.
pub fn signal_of(items: &[Stack]) -> u8 {
    signal_of_pair(items, &[])
}

/// Zero-allocation comparator signal across two container halves.
pub fn signal_of_pair(a: &[Stack], b: &[Stack]) -> u8 {
    let total = a.len() + b.len();
    if total == 0 {
        return 0;
    }
    let mut fullness = 0f32;
    let mut any = false;
    for s in a.iter().chain(b.iter()).filter(|s| !s.is_empty()) {
        any = true;
        fullness += s.count as f32 / s.effective_max_stack().max(1) as f32;
    }
    if !any {
        return 0;
    }
    fullness /= total as f32;
    (fullness * 14.0).floor() as u8 + 1
}

/// Players with the container at `pos` open (trapped chest output).
pub fn viewers_at_pos(pos: BlockPos) -> u8 {
    viewers_at_pos_in(DimensionId::Overworld, pos)
}

pub fn viewers_at_pos_in(dim: DimensionId, pos: BlockPos) -> u8 {
    let st = lock_state();
    openers(&st.open, (dim, pos)).min(255) as u8
}
/// Whether a jukebox at `pos` is currently playing a song (`JukeboxBlock.ownSignal`).
pub fn jukebox_playing(pos: BlockPos) -> bool {
    jukebox_playing_in(DimensionId::Overworld, pos)
}

pub fn jukebox_playing_in(dim: DimensionId, pos: BlockPos) -> bool {
    let st = lock_state();
    st.jukeboxes.get(&(dim, pos)).is_some_and(Jukebox::is_playing)
}

#[cfg(not(test))]
pub(super) fn lock_state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State::default())).lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(super) fn lock_state() -> MutexGuard<'static, State> {
    thread_local! {
        static STATE: &'static Mutex<State> = Box::leak(Box::new(Mutex::new(State::default())));
    }
    STATE.with(|m| m.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Players with a store window on the block at `dp` (both halves count
/// for a double chest; an ender chest counts at the clicked block).
fn openers(open: &AHashMap<usize, Open>, dp: DimPos) -> usize {
    open.values().filter(|o| matches!(o.lay, Lay::Store { .. }) && ((o.dim, o.pos) == dp || o.src.covers(dp))).count()
}

pub(super) fn is_shulker_box(item: u32) -> bool {
    container_lut().shulker_item.get(item as usize).copied().unwrap_or(false)
}

pub(super) fn is_fuel(item: u32) -> bool {
    fuel_time(item) > 0
}

#[inline]
/// Drops entries whose player slot no longer holds the same entity.
fn sweep(st: &mut State, g: &Game) {
    st.open.retain(|slot, o| g.players.get(*slot).and_then(|p| p.as_ref()).is_some_and(|p| p.eid == o.eid));
}

fn viewers_at(st: &State, dp: DimPos) -> Vec<usize> {
    st.open.iter().filter(|(_, o)| (o.dim, o.pos) == dp || o.src.covers(dp)).map(|(s, _)| *s).collect()
}

fn bump(s: i32) -> i32 {
    s.wrapping_add(1) & 0x7FFF
}

fn container_items(st: &State, lay: Lay, src: Src, grid: &[Stack; 9]) -> Vec<Stack> {
    match lay {
        Lay::Inv => Vec::new(),
        Lay::Table => grid.to_vec(),
        Lay::Stonecutter(_) | Lay::Enchanting => vec![grid[0].clone(), grid[1].clone()],
        Lay::Merchant(_) | Lay::Anvil | Lay::Grindstone | Lay::Cartography => vec![grid[0].clone(), grid[1].clone(), grid[2].clone()],
        Lay::Smithing | Lay::Loom => vec![grid[0].clone(), grid[1].clone(), grid[2].clone(), grid[3].clone()],
        Lay::Beacon => vec![grid[0].clone()],
        Lay::Store { n, .. } => read_src(st, src, n as usize),
        Lay::Mount { columns, .. } => read_src(st, src, 2 + (columns as usize) * 3),
        Lay::Furnace(_) => match src {
            Src::One(dp) => st.furnaces.get(&dp).map_or_else(|| vec![Stack::EMPTY; 3], |f| f.items.to_vec()),
            _ => vec![Stack::EMPTY; 3],
        },
        Lay::Crafter(_) => match src {
            Src::One(dp) => st.crafters.get(&dp).map_or_else(|| vec![Stack::EMPTY; crafter::SLOTS], |c| c.items().to_vec()),
            _ => vec![Stack::EMPTY; crafter::SLOTS],
        },
        Lay::BrewingStand => match src {
            Src::One(dp) => st.brewing_stands.get(&dp).map_or_else(|| vec![Stack::EMPTY; brewing::SLOTS], BrewingStand::to_slot_vec),
            _ => vec![Stack::EMPTY; brewing::SLOTS],
        },
        Lay::Lectern => match src {
            Src::One(dp) => vec![st.lecterns.get(&dp).map_or(Stack::EMPTY, |l| l.menu_snapshot().0)],
            _ => vec![Stack::EMPTY],
        },
    }
}

/// Slots of a store source (`n` = total window container slots).
pub(super) fn read_src(st: &State, src: Src, n: usize) -> Vec<Stack> {
    let part = |p: DimPos, len: usize| st.chests.get(&p).cloned().unwrap_or_else(|| vec![Stack::EMPTY; len]);
    let mut v = match src {
        Src::One(p) => part(p, n),
        Src::Two(a, b) => {
            let mut v = part(a, n / 2);
            v.resize(n / 2, Stack::EMPTY);
            v.extend(part(b, n / 2));
            v
        }
        Src::Ender(u) => st.ender.get(&u).cloned().unwrap_or_else(|| vec![Stack::EMPTY; 27]),
        Src::Entity(eid) => st.entity_stores.get(&eid).cloned().unwrap_or_else(|| vec![Stack::EMPTY; n]),
        Src::Virtual(pslot) => st.virtual_stores.get(&pslot).cloned().unwrap_or_else(|| vec![Stack::EMPTY; n]),
        Src::None => Vec::new(),
    };
    v.resize(n, Stack::EMPTY);
    v
}

/// Writes a store source back and marks its blocks dirty.
pub(super) fn write_src(st: &mut State, src: Src, items: &[Stack]) {
    match src {
        Src::One(p) => {
            st.chests.insert(p, items.to_vec());
            st.dirty.insert(p);
        }
        Src::Two(a, b) => {
            let h = items.len() / 2;
            st.chests.insert(a, items[..h].to_vec());
            st.chests.insert(b, items[h..].to_vec());
            st.dirty.insert(a);
            st.dirty.insert(b);
        }
        Src::Ender(u) => {
            st.ender.insert(u, items.to_vec());
        }
        Src::Entity(eid) => {
            st.entity_stores.insert(eid, items.to_vec());
        }
        Src::Virtual(pslot) => {
            st.virtual_stores.insert(pslot, items.to_vec());
        }
        Src::None => {}
    }
}

/// Working copy of a window: the inventory parts come from `inv`, the
/// container parts from `container`. Derived slots are recomputed.
fn load(inv: &Inventory, lay: Lay, container: &[Stack]) -> Vec<Stack> {
    let mut win = vec![Stack::EMPTY; lay.work_len()];
    if lay == Lay::Inv {
        win.clone_from_slice(&inv.slots);
    } else {
        for w in 0..lay.size() {
            if let Some(i) = lay.to_inv(w) {
                win[w] = inv.slots[i].clone();
            }
        }
        let off = lay.container_offset();
        win[off..off + container.len()].clone_from_slice(container);
        win[lay.offhand()] = inv.slots[45].clone();
    }
    refresh(lay, &mut win);
    win
}

fn store_inv(inv: &mut Inventory, lay: Lay, win: &[Stack]) {
    if lay == Lay::Inv {
        inv.slots.clone_from_slice(&win[..46]);
        return;
    }
    for w in 0..lay.size() {
        if let Some(i) = lay.to_inv(w) {
            inv.slots[i] = win[w].clone();
        }
    }
    inv.slots[45] = win[lay.offhand()].clone();
}

fn container_of(lay: Lay, win: &[Stack]) -> Vec<Stack> {
    if lay == Lay::Inv {
        return Vec::new();
    }
    let off = lay.container_offset();
    win[off..off + lay.container_len()].to_vec()
}

pub(super) fn resync(g: &mut Game, slot: usize, st: &mut State) {
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let open = st.open.get(&slot).map(|o| {
        let lay = match (o.lay, o.src) {
            (Lay::Crafter(_), Src::One(dp)) => Lay::Crafter(st.crafters.get(&dp).map_or(0, Crafter::disabled_mask)),
            _ => o.lay,
        };
        (lay, o.src, o.grid.clone(), o.window)
    });
    match open {
        None => p.send_inventory(),
        Some((lay, src, grid, window)) => {
            let container = container_items(st, lay, src, &grid);
            let win = load(&p.inv, lay, &container);
            let pkts = match st.open.get_mut(&slot) {
                Some(o) => {
                    o.lay = lay;
                    o.state_id = bump(o.state_id);
                    out::container_content_packets(window, o.state_id, &win[..lay.size()], &p.inv.cursor)
                }
                None => return,
            };
            for pk in pkts {
                p.send(pk);
            }
        }
    }
}

/// `ServerGamePacketListenerImpl.handleContainerSlotStateChanged` -> `CrafterBlockEntity.setSlotState`.
pub fn set_crafter_slot_state(g: &mut Game, slot: usize, container_id: i32, slot_id: i32, enabled: bool) {
    if !(0..crafter::SLOTS as i32).contains(&slot_id) {
        return;
    }
    if g.player(slot).is_none_or(|p| p.gamemode == 3) {
        return;
    }
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some(dp @ (dim, pos)) = st.open.get(&slot).and_then(|o| match (o.lay, o.src) {
        (Lay::Crafter(_), Src::One(p)) if o.window == container_id => Some(p),
        _ => None,
    }) else {
        return;
    };
    let Some(c) = st.crafters.get_mut(&dp) else { return };
    if !c.set_slot_state(slot_id as usize, enabled) {
        return;
    }
    let mask = c.disabled_mask();
    st.dirty.insert(dp);
    let val = i32::from(!enabled);
    for (vslot, o) in st.open.iter_mut() {
        if (o.dim, o.pos) == dp && matches!(o.lay, Lay::Crafter(_)) {
            o.lay = Lay::Crafter(mask);
            if let Some(p) = g.players.get_mut(*vslot).and_then(|p| p.as_mut()) {
                p.send(data_pk(o.window, slot_id, val));
            }
        }
    }
    drop(st);
    super::redstone::container_changed(g.dim_world_mut(dim), pos);
}

/// `CrafterBlock.setBlockEntityTriggered` -> syncs `ContainerData` slot 9 to open viewers.
pub(super) fn crafter_set_triggered_in(g: &mut Game, dim: DimensionId, pos: BlockPos, triggered: bool) {
    let dp = (dim, pos);
    let mut st = lock_state();
    let c = st.crafters.entry(dp).or_insert_with(|| Crafter::new(false));
    if !c.set_triggered(triggered) {
        return;
    }
    st.dirty.insert(dp);
    let val = i32::from(triggered);
    for (vslot, o) in st.open.iter() {
        if (o.dim, o.pos) == dp && matches!(o.lay, Lay::Crafter(_)) {
            if let Some(p) = g.players.get_mut(*vslot).and_then(|p| p.as_mut()) {
                p.send(data_pk(o.window, crafter::DATA_TRIGGERED, val));
            }
        }
    }
}

/// Resends the window of every other player looking at the same slots
/// (a double chest and one of its halves share theirs).
pub(super) fn notify_viewers(g: &mut Game, st: &mut State, acting: usize, src: Src) {
    let others: Vec<usize> = st.open.iter().filter(|(s, o)| **s != acting && o.src.overlaps(src)).map(|(s, _)| *s).collect();
    for s in others {
        resync(g, s, st);
    }
}

/// Block positions a source stores its slots in.
pub(super) fn src_blocks(src: Src) -> Vec<DimPos> {
    match src {
        Src::One(a) => vec![a],
        Src::Two(a, b) => vec![a, b],
        _ => Vec::new(),
    }
}

/// Every window showing slots stored at `dp` (hoppers and droppers changed it).
pub(super) fn refresh_viewers(g: &mut Game, st: &mut State, dp: DimPos) {
    let v: Vec<usize> = st.open.iter().filter(|(_, o)| o.src.covers(dp)).map(|(s, _)| *s).collect();
    for s in v {
        resync(g, s, st);
    }
}

/// Returns `items` and the cursor to the player's inventory. Overflow is
/// thrown on the ground. `extra` packets are sent after the inventory.
fn return_to_player(g: &mut Game, slot: usize, mut items: Vec<Stack>, extra: Vec<BytesMut>) {
    let mut drops = Vec::new();
    {
        let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
        let had_cursor = !p.inv.cursor.is_empty();
        items.push(std::mem::replace(&mut p.inv.cursor, Stack::EMPTY));
        for s in items {
            if s.is_empty() {
                continue;
            }
            let left = p.inv.add(s.clone());
            if left > 0 {
                drops.push(s.with_count(left));
            }
        }
        p.send_inventory();
        if had_cursor {
            p.send(cursor_pk(Stack::EMPTY));
        }
        for pk in extra {
            p.send(pk);
        }
    }
    super::track::equipment_changed(g, slot);
    for s in drops {
        entity::drop_from_player(g, slot, s, false);
    }
}

fn close_open(g: &mut Game, slot: usize, st: &mut State, notify: bool) {
    close_open_inner(g, slot, st, notify, true);
}

fn close_open_inner(g: &mut Game, slot: usize, st: &mut State, notify: bool, emit_plugin_close: bool) {
    let lids = st.open.get(&slot).map(|o| blockinv::lid_blocks((o.dim, o.pos), o.src)).unwrap_or_default();
    let before: Vec<usize> = lids.iter().map(|b| openers(&st.open, *b)).collect();
    let Some(o) = st.open.remove(&slot) else { return };
    if emit_plugin_close && g.plugins.is_some() {
        if let Some(pname) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.name.clone()) {
            super::plugins::emit_inventory_close(g.plugins.as_ref(), &pname, "");
        }
    }
    if let Src::Virtual(vslot) = o.src {
        st.virtual_stores.remove(&vslot);
    } else if let Lay::Store { .. } = o.lay {
        let spectator = g.player(slot).is_some_and(|p| p.gamemode == 3);
        if !spectator {
            for (i, &(ldim, b)) in lids.iter().enumerate() {
                let after = openers(&st.open, (ldim, b));
                blockinv::lid_in(g, ldim, b, before[i], after);
            }
        }
        super::redstone::viewers_changed(g.dim_world_mut(o.dim), o.pos);
        if let Src::Two(a, b) = o.src {
            let other = if a == (o.dim, o.pos) { b } else { a };
            super::redstone::viewers_changed(g.dim_world_mut(other.0), other.1);
        }
    }
    st.drags.remove(&slot);
    if matches!(o.lay, Lay::Merchant(_)) {
        if let Src::Entity(meid) = o.src {
            if let Some(si) = g.entities.slot_of(meid) {
                if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
                    if let Some(ms) = m.merchant.as_deref_mut() {
                        if ms.trading_player == Some(slot) {
                            ms.trading_player = None;
                        }
                    }
                }
            }
        }
    }
    let items = if o.lay == Lay::Table {
        o.grid.to_vec()
    } else if matches!(o.lay, Lay::Stonecutter(_)) {
        vec![o.grid[0].clone()]
    } else if matches!(o.lay, Lay::Merchant(_) | Lay::Anvil | Lay::Enchanting | Lay::Grindstone | Lay::Cartography) {
        vec![o.grid[0].clone(), o.grid[1].clone()]
    } else if matches!(o.lay, Lay::Smithing | Lay::Loom) {
        vec![o.grid[0].clone(), o.grid[1].clone(), o.grid[2].clone()]
    } else {
        Vec::new()
    };
    let beacon_drop = (o.lay == Lay::Beacon && !o.grid[0].is_empty()).then(|| o.grid[0].clone());
    let mut extra = Vec::new();
    if notify {
        let window = o.window;
        extra.push(packet(C_CONTAINER_CLOSE, |b| b.w_varint(window)));
    }
    return_to_player(g, slot, items, extra);
    if let Some(s) = beacon_drop {
        // `BeaconMenu.removed`: drops remaining payment item into the world.
        entity::drop_from_player(g, slot, s, false);
    }
}

fn close_inventory(g: &mut Game, slot: usize) {
    let back = {
        let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
        let mut back = Vec::new();
        for i in 1..5 {
            back.push(std::mem::replace(&mut p.inv.slots[i], Stack::EMPTY));
        }
        p.inv.slots[0] = Stack::EMPTY;
        back
    };
    return_to_player(g, slot, back, Vec::new());
}

fn drop_at(g: &mut Game, dim: DimensionId, pos: BlockPos, items: &[Stack]) {
    for s in items {
        crate::item_drops::for_each_container_drop(pos, s, |at, vel, chunk| {
            entity::spawn_item_in(g, dim, at, vel, chunk, 0);
        });
    }
}

fn furnace_kind(state: u16) -> Option<Fk> {
    container_lut().furnace_kind.get(state as usize).copied().flatten()
}

fn furnace_data(f: &Furnace) -> [i32; 4] {
    [f.burn_left, f.burn_total, f.cook, f.cook_total]
}

fn data_pk(window: i32, id: i32, value: i32) -> BytesMut {
    let v = value.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    packet(C_CONTAINER_SET_DATA, |b| {
        b.w_varint(window);
        b.w_i16(id as i16);
        b.w_i16(v);
    })
}

fn cursor_pk(s: Stack) -> BytesMut {
    packet(C_SET_CURSOR_ITEM, |b| out::write_stack(b, &s))
}

/// Stack-allocated summary of client-predicted `changedSlots` and `carriedItem`
/// from `ServerboundContainerClickPacket` (zero heap allocation in tick).
#[derive(Default)]
struct ClientPred {
    slots_lo: u64,
    slots_hi: u64,
    carried_present: bool,
    carried_item: u32,
    carried_count: i32,
}

impl ClientPred {
    #[inline]
    fn mark_slot(&mut self, idx: i16) {
        if idx >= 0 && idx < 64 {
            self.slots_lo |= 1u64 << (idx as u32);
        } else if idx >= 64 && idx < 128 {
            self.slots_hi |= 1u64 << ((idx - 64) as u32);
        }
    }

    #[inline]
    fn touched(&self, idx: usize) -> bool {
        if idx < 64 {
            (self.slots_lo & (1u64 << idx)) != 0
        } else if idx < 128 {
            (self.slots_hi & (1u64 << (idx - 64))) != 0
        } else {
            false
        }
    }

    #[inline]
    fn carried_matches(&self, s: &Stack) -> bool {
        if s.is_empty() {
            !self.carried_present
        } else {
            self.carried_present && self.carried_item == s.item && self.carried_count == s.count
        }
    }
}

/// Parses a `HashedStack` and returns `(present, item_id, count)`.
fn parse_hashed(r: &mut Reader) -> Result<(bool, u32, i32), ProtoError> {
    if !r.bool()? {
        return Ok((false, 0, 0));
    }
    let item = r.varint()? as u32;
    let count = r.varint()?;
    let added = r.varint()?;
    if !(0..=256).contains(&added) {
        return Err(ProtoError::Invalid("hashed components"));
    }
    for _ in 0..added {
        r.varint()?;
        r.i32()?;
    }
    let removed = r.varint()?;
    if !(0..=256).contains(&removed) {
        return Err(ProtoError::Invalid("hashed components"));
    }
    for _ in 0..removed {
        r.varint()?;
    }
    Ok((true, item, count))
}

/// Sends delta or full container sync for a workstation click, always correcting
/// client-predicted slots/cursor and offhand swaps (`AbstractContainerMenu.broadcastChanges`).
#[allow(clippy::too_many_arguments)]
fn sync_window_click(
    p: &mut super::Player,
    o: &mut Open,
    window: i32,
    lay: Lay,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    before_win: &[Stack],
    visible: &[Stack],
    before_cursor: &Stack,
    pred: &ClientPred,
) {
    let size = lay.size();
    let cursor_changed = p.inv.cursor != *before_cursor;
    let offhand_changed = lay != Lay::Inv && visible[lay.offhand()] != before_win[lay.offhand()];
    let any_slot_changed = (0..size).any(|i| visible[i] != before_win[i]);
    let use_delta = client_state == cur_state && (any_slot_changed || cursor_changed || offhand_changed);
    o.state_id = bump(o.state_id);
    if use_delta {
        let clicked = (sslot >= 0 && (sslot as usize) < size).then_some(sslot as usize);
        for i in 0..size {
            if visible[i] != before_win[i] || clicked == Some(i) || pred.touched(i) {
                p.send(out::container_slot(window, o.state_id, i as i16, &visible[i]));
            }
        }
        if cursor_changed || !pred.carried_matches(&p.inv.cursor) {
            p.send(out::set_cursor_item(&p.inv.cursor));
        }
    } else {
        for pk in out::container_content_packets(window, o.state_id, &visible[..size], &p.inv.cursor) {
            p.send(pk);
        }
    }
    if offhand_changed {
        p.inv.state_id = bump(p.inv.state_id);
        p.send(out::container_slot(0, p.inv.state_id, 45, &p.inv.slots[45]));
    }
}

// ----------------------------------------------------------- item helpers

fn item_name(item: u32) -> &'static str {
    items::info(item).map_or("", |i| i.name.as_str())
}

fn item_id(name: &str) -> Option<u32> {
    rine_data::get().registries.id("minecraft:item", name)
}

fn norm(s: &mut Stack) {
    if s.item == 0 || s.count <= 0 {
        *s = Stack::EMPTY;
    }
}

/// Armor slot (5 head, 6 chest, 7 legs, 8 feet) an item fits, by name.
fn armor_slot(item: u32) -> Option<usize> {
    let n = item_name(item);
    if n.ends_with("_helmet") || n.ends_with("carved_pumpkin") || n.ends_with("_skull") || n.ends_with("_head") {
        Some(5)
    } else if n.ends_with("_chestplate") || n.ends_with("elytra") {
        Some(6)
    } else if n.ends_with("_leggings") {
        Some(7)
    } else if n.ends_with("_boots") {
        Some(8)
    } else {
        None
    }
}

fn offhand_item(item: u32) -> bool {
    item_name(item) == "minecraft:shield"
}

/// Crafting remainder (`Item.getCraftingRemainder`): buckets, glass bottles.
fn remainder(item: u32) -> Option<u32> {
    static REM: OnceLock<Vec<u32>> = OnceLock::new();
    let t = REM.get_or_init(|| {
        let items = &rine_data::get().items.items;
        let bucket = item_id("minecraft:bucket").unwrap_or(0);
        let bottle = item_id("minecraft:glass_bottle").unwrap_or(0);
        items
            .iter()
            .map(|it| {
                let n = it.name.as_str();
                if n.ends_with("_bucket") {
                    bucket
                } else if n == "minecraft:dragon_breath" || n == "minecraft:honey_bottle" {
                    bottle
                } else {
                    0
                }
            })
            .collect()
    });
    t.get(item as usize).copied().filter(|&id| id != 0)
}

fn fuel_of(name: &str) -> i32 {
    let short = name.strip_prefix("minecraft:").unwrap_or(name);
    match short {
        "lava_bucket" => 20000,
        "coal_block" => 16000,
        "dried_kelp_block" => 4001,
        "blaze_rod" => 2400,
        "coal" | "charcoal" => 1600,
        "stick" => 100,
        "bamboo" => 50,
        s if s.ends_with("_boat") => 1200,
        s if s.starts_with("wooden_") => 200,
        s if s.ends_with("_sapling") || s.ends_with("_wool") => 100,
        s if s.ends_with("_carpet") => 67,
        s if s.ends_with("_planks")
            || s.ends_with("_log")
            || s.ends_with("_wood")
            || s.ends_with("_fence")
            || s.ends_with("_fence_gate")
            || s.ends_with("_banner") =>
        {
            300
        }
        _ => 0,
    }
}

fn fuel_time(item: u32) -> i32 {
    static FUEL: OnceLock<Vec<i32>> = OnceLock::new();
    let t = FUEL.get_or_init(|| rine_data::get().items.items.iter().map(|i| fuel_of(&i.name)).collect());
    t.get(item as usize).copied().unwrap_or(0)
}

#[inline]
pub(super) fn fuel_time_for_stack(stack: &Stack) -> i32 {
    use crate::components::item_behavior::ComponentOverride;
    match stack.cooking_fuel() {
        ComponentOverride::Removed => 0,
        ComponentOverride::Custom((burn, _)) => burn.max(0),
        ComponentOverride::Default => fuel_time(stack.item),
    }
}

fn may_place(lay: Lay, w: usize, item: u32) -> bool {
    if lay.result() == Some(w) {
        return false;
    }
    match lay {
        Lay::Inv if (5..=8).contains(&w) => armor_slot(item) == Some(w),
        Lay::Furnace(_) if w == 1 => fuel_time(item) > 0 || (item != 0 && item == container_lut().bucket_id),
        Lay::Store { shulker: true, .. } if w < 27 => !is_shulker_box(item),
        Lay::Mount { kind, .. } if w == 0 => {
            let n = rine_data::get().items.get(item).map_or("", |i| i.name.as_str());
            match kind {
                MountInvKind::Horse | MountInvKind::Nautilus => n == "minecraft:saddle",
                MountInvKind::HappyGhast => n.ends_with("_harness"),
                MountInvKind::Llama => false,
            }
        }
        Lay::Mount { kind, .. } if w == 1 => {
            let n = rine_data::get().items.get(item).map_or("", |i| i.name.as_str());
            match kind {
                MountInvKind::Horse => n.ends_with("_horse_armor"),
                MountInvKind::Llama => n.ends_with("_carpet"),
                MountInvKind::Nautilus => n.ends_with("_nautilus_armor"),
                MountInvKind::HappyGhast => false,
            }
        }
        Lay::Crafter(mask) if w < crafter::SLOTS => (mask & (1 << w)) == 0,
        Lay::Enchanting if w == 1 => enchanting::is_lapis(item),
        Lay::BrewingStand if w < 3 => brewing::is_potion_input(item),
        Lay::BrewingStand if w == brewing::INGREDIENT_SLOT => brewing::is_reagent(item),
        Lay::BrewingStand if w == brewing::FUEL_SLOT => brewing::is_fuel_item(item),
        Lay::Smithing if w < 3 => smithing::may_place_slot(w, item),
        Lay::Beacon if w == 0 => beacon::is_payment_item(item),
        _ => true,
    }
}

/// Armor slot (5 head, 6 chest, 7 legs, 8 feet) using `minecraft:equippable` override if present.
fn equippable_armor_slot(stack: &Stack) -> Option<usize> {
    use crate::components::item_behavior::{equippable_override, ComponentOverride};
    match equippable_override(stack.patch.as_deref()) {
        ComponentOverride::Removed => None,
        ComponentOverride::Custom(eq) => eq.player_slot.filter(|&s| (5..=8).contains(&s)),
        ComponentOverride::Default => armor_slot(stack.item),
    }
}

#[inline]
fn has_creative_slot_lock(stack: &Stack) -> bool {
    stack.has_component(crate::components::ids().creative_slot_lock)
}

#[inline]
fn may_place_stack(lay: Lay, w: usize, stack: &Stack) -> bool {
    if lay.result() == Some(w) {
        return false;
    }
    if lay == Lay::Inv && (5..=8).contains(&w) {
        return equippable_armor_slot(stack) == Some(w);
    }
    if matches!(lay, Lay::Furnace(_)) && w == 1 {
        return fuel_time_for_stack(stack) > 0 || (stack.item != 0 && stack.item == container_lut().bucket_id);
    }
    if lay == Lay::BrewingStand && w == brewing::FUEL_SLOT {
        return brewing::is_fuel_stack(stack);
    }
    if lay == Lay::Grindstone && w < 2 {
        return grindstone::may_place_input(stack);
    }
    if lay == Lay::Loom && w < 3 {
        return loom::may_place_slot(w, stack);
    }
    if lay == Lay::Cartography && w == 0 {
        return cartography::may_place_map(stack);
    }
    if lay == Lay::Cartography && w == 1 {
        return cartography::may_place_additional(stack.item);
    }
    may_place(lay, w, stack.item)
}

#[inline]
fn may_pickup(lay: Lay, w: usize, stack: &Stack, creative: bool) -> bool {
    if matches!(lay, Lay::Crafter(_)) && w == 45 {
        return false;
    }
    if !stack.is_empty() && has_creative_slot_lock(stack) {
        return false;
    }
    if lay == Lay::Inv && (5..=8).contains(&w) && !creative && !stack.is_empty() && crate::item_use::has_binding_curse(stack) {
        return false;
    }
    true
}

fn max_for(lay: Lay, w: usize, item: u32) -> i32 {
    if (lay == Lay::Inv && (5..=8).contains(&w))
        || (matches!(lay, Lay::Furnace(_)) && w == 1 && item != 0 && item == container_lut().bucket_id)
        || (lay == Lay::Enchanting && w == 0)
        || (lay == Lay::BrewingStand && w < 3)
        || (lay == Lay::Beacon && w == 0)
    {
        1
    } else {
        max_stack(item)
    }
}

#[inline]
fn max_for_stack(lay: Lay, w: usize, stack: &Stack) -> i32 {
    if (lay == Lay::Inv && (5..=8).contains(&w))
        || (matches!(lay, Lay::Furnace(_)) && w == 1 && stack.item != 0 && stack.item == container_lut().bucket_id)
        || (lay == Lay::Enchanting && w == 0)
        || (lay == Lay::BrewingStand && w < 3)
        || (lay == Lay::Beacon && w == 0)
    {
        1
    } else {
        stack.effective_max_stack()
    }
}

// --------------------------------------------------------------- recipes

#[derive(Debug)]
struct Recipe {
    result: Stack,
    pat: Pat,
}

#[derive(Debug)]
enum Pat {
    /// Trimmed pattern; `None` cells must be empty, `Some` cells list the accepted items.
    Shaped { w: usize, h: usize, cells: Vec<Option<Vec<u32>>> },
    Shapeless(Vec<Vec<u32>>),
}

/// Accepts a recipe ingredient: "minecraft:x", "#minecraft:tag", a list, or {"item": ...}.
fn resolve(v: &Value) -> Option<Vec<u32>> {
    let mut out = Vec::new();
    collect_items(v, &mut out)?;
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

fn collect_items(v: &Value, out: &mut Vec<u32>) -> Option<()> {
    match v {
        Value::String(s) => match s.strip_prefix('#') {
            Some(tag) => {
                let names = rine_data::get().registries.tags.get("minecraft:item")?.get(tag)?;
                out.extend(names.iter().filter_map(|n| item_id(n)));
            }
            None => out.push(item_id(s)?),
        },
        Value::Array(a) => {
            for x in a {
                collect_items(x, out)?;
            }
        }
        Value::Object(o) => collect_items(o.get("item")?, out)?,
        _ => return None,
    }
    Some(())
}

fn json_to_tag(v: &Value) -> rine_protocol::nbt::Tag {
    use rine_protocol::nbt::Tag;
    match v {
        Value::Null => Tag::Byte(0),
        Value::Bool(b) => Tag::Byte(if *b { 1 } else { 0 }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                if (i32::MIN as i64..=i32::MAX as i64).contains(&i) {
                    Tag::Int(i as i32)
                } else {
                    Tag::Long(i)
                }
            } else {
                Tag::Double(n.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(s) => Tag::String(s.clone()),
        Value::Array(a) => Tag::List(a.iter().map(json_to_tag).collect()),
        Value::Object(m) => Tag::Compound(m.iter().map(|(k, v)| (k.clone(), json_to_tag(v))).collect()),
    }
}

/// Result stack, including optional `result.components` (`ItemStackTemplate.CODEC`).
fn parse_result(v: &Value) -> Option<Stack> {
    let item = item_id(v.get("id")?.as_str()?)?;
    let n = v.get("count").and_then(Value::as_i64).unwrap_or(1) as i32;
    let mut s = Stack::new(item, n);
    if s.is_empty() {
        return None;
    }
    if let Some(comp) = v.get("components") {
        let tag = json_to_tag(comp);
        let (damage, patch) = crate::components::patch_from_nbt(&tag);
        s.damage = damage;
        s.patch = patch.map(std::sync::Arc::new);
    }
    Some(s)
}

fn shaped_pattern(r: &Value) -> Option<Pat> {
    let mut keys: AHashMap<char, Vec<u32>> = AHashMap::new();
    for (k, v) in r.get("key")?.as_object()? {
        let c = k.chars().next()?;
        keys.insert(c, resolve(v)?);
    }
    let rows: Vec<Vec<char>> = r.get("pattern")?.as_array()?.iter().map(|x| x.as_str().unwrap_or("").chars().collect()).collect();
    let (mut r0, mut r1, mut c0, mut c1) = (usize::MAX, 0usize, usize::MAX, 0usize);
    for (i, row) in rows.iter().enumerate() {
        for (j, &ch) in row.iter().enumerate() {
            if ch != ' ' {
                r0 = r0.min(i);
                r1 = r1.max(i);
                c0 = c0.min(j);
                c1 = c1.max(j);
            }
        }
    }
    if r0 == usize::MAX {
        return None;
    }
    let (w, h) = (c1 - c0 + 1, r1 - r0 + 1);
    let mut cells = Vec::with_capacity(w * h);
    for row in rows.iter().take(r1 + 1).skip(r0) {
        for j in c0..=c1 {
            let ch = row.get(j).copied().unwrap_or(' ');
            cells.push(if ch == ' ' { None } else { Some(keys.get(&ch)?.clone()) });
        }
    }
    Some(Pat::Shaped { w, h, cells })
}

fn build_recipe(r: &Value) -> Option<Recipe> {
    let result = parse_result(r.get("result")?)?;
    let pat = match r.get("type")?.as_str()? {
        "minecraft:crafting_shaped" => shaped_pattern(r)?,
        "minecraft:crafting_shapeless" => Pat::Shapeless(r.get("ingredients")?.as_array()?.iter().map(resolve).collect::<Option<Vec<_>>>()?),
        _ => return None,
    };
    if let Pat::Shapeless(v) = &pat {
        if v.is_empty() || v.len() > 9 {
            return None;
        }
    }
    Some(Recipe { result, pat })
}

fn recipes() -> &'static [Recipe] {
    static RECIPES: OnceLock<Vec<Recipe>> = OnceLock::new();
    RECIPES.get_or_init(|| {
        let Ok(root) = serde_json::from_str::<Value>(rine_data::raw::RECIPES) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(map) = root.as_object() {
            for (_, r) in map {
                if let Some(rec) = build_recipe(r) {
                    out.push(rec);
                }
            }
        }
        out
    })
}

/// Result of a 2x2 or 3x3 grid (row-major, `grid.len() == width * width`).
pub fn craft_result(width: usize, grid: &[Stack]) -> Stack {
    let (mut r0, mut r1, mut c0, mut c1) = (usize::MAX, 0usize, usize::MAX, 0usize);
    let mut items: Vec<u32> = Vec::new();
    for (i, s) in grid.iter().enumerate() {
        if s.is_empty() {
            continue;
        }
        let (r, c) = (i / width, i % width);
        r0 = r0.min(r);
        r1 = r1.max(r);
        c0 = c0.min(c);
        c1 = c1.max(c);
        items.push(s.item);
    }
    if items.is_empty() {
        return Stack::EMPTY;
    }
    let (bw, bh) = (c1 - c0 + 1, r1 - r0 + 1);
    for rec in recipes() {
        match &rec.pat {
            Pat::Shaped { w, h, cells } => {
                if *w != bw || *h != bh {
                    continue;
                }
                if shaped_ok(grid, width, (r0, c0), (*w, *h), cells, false) || shaped_ok(grid, width, (r0, c0), (*w, *h), cells, true) {
                    return rec.result.clone();
                }
            }
            Pat::Shapeless(ings) => {
                if ings.len() == items.len() && assign(ings, &items, &mut vec![false; items.len()], 0) {
                    return rec.result.clone();
                }
            }
        }
    }
    match_special_grid(width, grid).map_or(Stack::EMPTY, |(res, _)| res)
}

#[inline]
fn match_special_grid(width: usize, grid: &[Stack]) -> Option<(Stack, Option<usize>)> {
    let len = grid.len().min(9);
    let mut tpls = [const { crate::components::ItemTemplate { item: 0, count: 0, damage: 0, patch: None } }; 9];
    for i in 0..len {
        let s = &grid[i];
        if !s.is_empty() {
            tpls[i] = crate::components::ItemTemplate {
                item: s.item,
                count: s.count,
                damage: s.damage,
                patch: s.patch.clone(),
            };
        }
    }
    let m = crate::components::crafting::match_special(width, &tpls[..len])?;
    let res = Stack {
        item: m.result.item,
        count: m.result.count,
        damage: m.result.damage,
        patch: m.result.patch,
    };
    Some((res, m.book_clone_source))
}

fn shaped_ok(grid: &[Stack], width: usize, origin: (usize, usize), size: (usize, usize), cells: &[Option<Vec<u32>>], mirror: bool) -> bool {
    let (w, h) = size;
    for i in 0..h {
        for j in 0..w {
            let jj = if mirror { w - 1 - j } else { j };
            let g = &grid[(origin.0 + i) * width + origin.1 + j];
            match &cells[i * w + jj] {
                None => {
                    if !g.is_empty() {
                        return false;
                    }
                }
                Some(list) => {
                    if g.is_empty() || !list.contains(&g.item) {
                        return false;
                    }
                }
            }
        }
    }
    true
}

/// Matches each shapeless ingredient to a distinct grid item (backtracking).
fn assign(ings: &[Vec<u32>], items: &[u32], used: &mut [bool], k: usize) -> bool {
    if k == ings.len() {
        return true;
    }
    for (i, &it) in items.iter().enumerate() {
        if !used[i] && ings[k].contains(&it) {
            used[i] = true;
            if assign(ings, items, used, k + 1) {
                return true;
            }
            used[i] = false;
        }
    }
    false
}

struct Smelt {
    result: Stack,
    time: i32,
    xp: f32,
}

#[derive(Default)]
struct Smelting {
    furnace: AHashMap<u32, Smelt>,
    blast: AHashMap<u32, Smelt>,
    smoker: AHashMap<u32, Smelt>,
}

fn smelting() -> &'static Smelting {
    static S: OnceLock<Smelting> = OnceLock::new();
    S.get_or_init(|| {
        let Ok(root) = serde_json::from_str::<Value>(rine_data::raw::RECIPES) else {
            return Smelting::default();
        };
        let mut s = Smelting::default();
        let Some(map) = root.as_object() else { return s };
        for (_, r) in map {
            let (table, halve) = match r.get("type").and_then(Value::as_str).unwrap_or("") {
                "minecraft:smelting" => (&mut s.furnace, false),
                "minecraft:blasting" => (&mut s.blast, true),
                "minecraft:smoking" => (&mut s.smoker, true),
                _ => continue,
            };
            let (Some(ing), Some(result)) = (resolve(&r["ingredient"]), parse_result(&r["result"])) else { continue };
            let mut t = r.get("cookingtime").and_then(Value::as_i64).unwrap_or(200) as i32;
            if halve {
                t = (t + 1) / 2;
            }
            let t = t.max(1);
            let xp = r.get("experience").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            for id in ing {
                table.entry(id).or_insert_with(|| Smelt { result: result.clone(), time: t, xp });
            }
        }
        s
    })
}

fn smelt_for(kind: Fk, item: u32) -> Option<&'static Smelt> {
    let s = smelting();
    match kind {
        Fk::Furnace => s.furnace.get(&item),
        Fk::Blast => s.blast.get(&item),
        Fk::Smoker => s.smoker.get(&item),
    }
}

// ----------------------------------------------------------- click logic

/// Applies one click to a window. `win` has `lay.work_len()` entries.
/// Pure: side effects are returned in `fx`.
#[allow(clippy::too_many_arguments)]
pub fn apply_click(lay: Lay, win: &mut [Stack], cursor: &mut Stack, drag: &mut Drag, slot: i32, button: i32, mode: i32, creative: bool, fx: &mut Fx) {
    if mode == 5 {
        quick_craft(lay, win, cursor, drag, slot, button, creative, fx);
    } else if drag.status != 0 {
        *drag = Drag::default();
    } else {
        let w = (slot >= 0 && (slot as usize) < lay.size()).then_some(slot as usize);
        match mode {
            0 | 1 if button == 0 || button == 1 => {
                if slot == -999 {
                    if !cursor.is_empty() {
                        if button == 0 {
                            fx.throw.push(std::mem::replace(cursor, Stack::EMPTY));
                        } else {
                            fx.throw.push(cursor.with_count(1));
                            cursor.count -= 1;
                            norm(cursor);
                        }
                    }
                } else if let Some(w) = w {
                    if mode == 1 {
                        quick_move(lay, win, w, creative, fx);
                    } else {
                        pickup(lay, win, cursor, w, button == 0, creative, fx);
                    }
                }
            }
            2 => {
                if let Some(w) = w {
                    swap(lay, win, w, button, creative, fx);
                }
            }
            3 => {
                if let Some(w) = w {
                    if creative && cursor.is_empty() && !win[w].is_empty() {
                        *cursor = win[w].with_count(win[w].effective_max_stack());
                    }
                }
            }
            4 => {
                if let Some(w) = w {
                    if cursor.is_empty() {
                        throw_slot(lay, win, w, button, creative, fx);
                    }
                }
            }
            6 => {
                if let Some(w) = w {
                    pickup_all(lay, win, cursor, w, button == 0, creative);
                }
            }
            _ => {}
        }
    }
    refresh(lay, win);
}

fn can_replace(s: &Stack, c: &Stack) -> bool {
    s.is_empty() || (s.same_kind(c) && s.count <= c.effective_max_stack())
}

fn pickup(lay: Lay, win: &mut [Stack], cursor: &mut Stack, w: usize, primary: bool, creative: bool, fx: &mut Fx) {
    let slot_item = win[w].item;
    let is_res = lay.result() == Some(w);
    let can_pick = may_pickup(lay, w, &win[w], creative);
    let may_place_cur = may_place_stack(lay, w, &win[w]);
    let outcome = crate::item_use::bundle::try_click_override(
        &mut win[w],
        cursor,
        primary,
        can_pick,
        may_place_cur,
        is_res,
        |stack| may_place_stack(lay, w, stack),
        |item| max_for(lay, w, item),
    );
    if outcome.handled {
        if outcome.consumed_result && lay.craft() {
            if win[0].is_empty() && slot_item != 0 && lay.grid().is_some() {
                win[0] = Stack::new(slot_item, 1);
            }
            consume_craft(lay, win, fx);
        }
        fx.sound = outcome.sound;
        return;
    }
    if lay.craft() && is_res {
        // `AbstractContainerMenu.doClick` + `ResultContainer.removeItem` (`ContainerHelper.takeItem`):
        // both left-click and right-click on an empty cursor take the full result stack.
        let r = win[w].clone();
        if r.is_empty() || !can_pick {
            return;
        }
        if cursor.is_empty() {
            *cursor = r;
        } else if cursor.same_kind(&r) && cursor.count + r.count <= cursor.effective_max_stack() {
            cursor.count += r.count;
        } else {
            return;
        }
        consume_craft(lay, win, fx);
        return;
    }
    let clicked = win[w].clone();
    if clicked.is_empty() {
        if !cursor.is_empty() && may_place_stack(lay, w, cursor) {
            let want = if primary { cursor.count } else { 1 };
            let n = want.min(max_for_stack(lay, w, cursor));
            win[w] = cursor.with_count(n);
            cursor.count -= n;
            norm(cursor);
        }
    } else if !can_pick {
        return;
    } else if cursor.is_empty() {
        let amount = if primary { clicked.count } else { (clicked.count + 1) / 2 };
        *cursor = clicked.with_count(amount);
        win[w].count -= amount;
        norm(&mut win[w]);
    } else if may_place_stack(lay, w, cursor) {
        if clicked.same_kind(cursor) {
            let amount = if primary { cursor.count } else { 1 };
            let room = max_for_stack(lay, w, &clicked) - clicked.count;
            let n = amount.min(room).min(cursor.count).max(0);
            win[w].count += n;
            cursor.count -= n;
            norm(cursor);
        } else if cursor.count <= max_for_stack(lay, w, cursor) {
            std::mem::swap(&mut win[w], cursor);
        }
    } else if clicked.same_kind(cursor) {
        let room = cursor.effective_max_stack() - cursor.count;
        let n = clicked.count.min(room).max(0);
        cursor.count += n;
        win[w].count -= n;
        norm(&mut win[w]);
    }
}

/// Shift-click (`doClick` QUICK_MOVE with each menu's `quickMoveStack`).
fn quick_move(lay: Lay, win: &mut [Stack], w: usize, creative: bool, fx: &mut Fx) {
    if win[w].is_empty() || !may_pickup(lay, w, &win[w], creative) {
        return;
    }
    if lay.craft() && lay.result() == Some(w) {
        // Vanilla repeats while the result keeps its item: craft as many as fit.
        for _ in 0..64 {
            let before = win[w].clone();
            if before.is_empty() {
                break;
            }
            let mut tmp = win.to_vec();
            let mut s = tmp[w].clone();
            if !route(lay, &mut tmp, w, &mut s) || !s.is_empty() {
                break;
            }
            tmp[w] = Stack::EMPTY;
            consume(lay, &mut tmp, fx);
            refresh(lay, &mut tmp);
            win.clone_from_slice(&tmp);
            if win[w].item != before.item {
                break;
            }
        }
        return;
    }
    let mut s = win[w].clone();
    if route(lay, win, w, &mut s) {
        win[w] = s;
        norm(&mut win[w]);
    }
}

/// Destinations of a shift-click, in vanilla order. Returns false when nothing moved.
fn route(lay: Lay, win: &mut [Stack], w: usize, s: &mut Stack) -> bool {
    match lay {
        Lay::Inv => {
            if w == 0 {
                return mv(lay, win, s, 9, 45, true);
            }
            if (1..=8).contains(&w) {
                return mv(lay, win, s, 9, 45, false);
            }
            if let Some(a) = equippable_armor_slot(s) {
                if win[a].is_empty() {
                    return mv(lay, win, s, a, a + 1, false);
                }
            }
            if offhand_item(s.item) && win[45].is_empty() {
                return mv(lay, win, s, 45, 46, false);
            }
            if (9..36).contains(&w) {
                return mv(lay, win, s, 36, 45, false);
            }
            if (36..45).contains(&w) {
                return mv(lay, win, s, 9, 36, false);
            }
            mv(lay, win, s, 9, 45, false)
        }
        Lay::Table => {
            if w == 0 {
                return mv(lay, win, s, 10, 46, true);
            }
            if (10..46).contains(&w) {
                if mv(lay, win, s, 1, 10, false) {
                    return true;
                }
                if w < 37 {
                    return mv(lay, win, s, 37, 46, false);
                }
                return mv(lay, win, s, 10, 37, false);
            }
            mv(lay, win, s, 10, 46, false)
        }
        Lay::Store { n, .. } => {
            let n = n as usize;
            if w < n {
                mv(lay, win, s, n, n + 36, true)
            } else {
                mv(lay, win, s, 0, n, false)
            }
        }
        Lay::Mount { columns, .. } => {
            let n = 2 + (columns as usize) * 3;
            if w < n {
                mv(lay, win, s, n, n + 36, true)
            } else {
                // Vanilla `AbstractMountInventoryMenu.quickMoveStack`: try saddle(0), armor(1), then chest(2..n).
                if may_place(lay, 0, s.item) && win[0].is_empty() && mv(lay, win, s, 0, 1, false) {
                    return true;
                }
                if may_place(lay, 1, s.item) && win[1].is_empty() && mv(lay, win, s, 1, 2, false) {
                    return true;
                }
                if n > 2 {
                    mv(lay, win, s, 2, n, false)
                } else {
                    false
                }
            }
        }
        Lay::Furnace(fk) => {
            if w == 2 {
                return mv(lay, win, s, 3, 39, true);
            }
            if w < 2 {
                return mv(lay, win, s, 3, 39, false);
            }
            if smelt_for(fk, s.item).is_some() {
                return mv(lay, win, s, 0, 1, false);
            }
            if fuel_time_for_stack(s) > 0 {
                return mv(lay, win, s, 1, 2, false);
            }
            if (3..30).contains(&w) {
                return mv(lay, win, s, 30, 39, false);
            }
            if (30..39).contains(&w) {
                return mv(lay, win, s, 3, 30, false);
            }
            false
        }
        Lay::Stonecutter(_) => {
            if w == 1 {
                return mv(lay, win, s, 2, 38, true);
            }
            if w == 0 {
                return mv(lay, win, s, 2, 38, false);
            }
            if crate::stonecutter::has_recipes(s.item) && mv(lay, win, s, 0, 1, false) {
                return true;
            }
            if (2..29).contains(&w) {
                return mv(lay, win, s, 29, 38, false);
            }
            if (29..38).contains(&w) {
                return mv(lay, win, s, 2, 29, false);
            }
            false
        }
        Lay::Crafter(_) => {
            if w < 9 {
                mv(lay, win, s, 9, 45, true)
            } else {
                mv(lay, win, s, 0, 9, false)
            }
        }
        Lay::Merchant(_) => {
            if w == 0 || w == 1 {
                mv(lay, win, s, 3, 39, false)
            } else if (3..30).contains(&w) {
                mv(lay, win, s, 30, 39, false)
            } else if (30..39).contains(&w) {
                mv(lay, win, s, 3, 30, false)
            } else {
                false
            }
        }
        Lay::Anvil => {
            // `ItemCombinerMenu.quickMoveStack`: `AnvilMenu` inherits `canMoveIntoInputSlots() == true`,
            // so inventory shift-clicks only try slots `0..2` and return EMPTY when full.
            if w == 0 || w == 1 {
                mv(lay, win, s, 3, 39, false)
            } else if (3..39).contains(&w) {
                mv(lay, win, s, 0, 2, false)
            } else {
                false
            }
        }
        Lay::Lectern => false,
        Lay::BrewingStand => {
            if w < brewing::SLOTS {
                mv(lay, win, s, 5, 41, true)
            } else if brewing::is_fuel_stack(s) {
                mv(lay, win, s, 4, 5, false) || (brewing::is_reagent(s.item) && mv(lay, win, s, 3, 4, false))
            } else if brewing::is_reagent(s.item) {
                mv(lay, win, s, 3, 4, false)
            } else if brewing::is_potion_input(s.item) {
                mv(lay, win, s, 0, 3, false)
            } else if (5..32).contains(&w) {
                mv(lay, win, s, 32, 41, false)
            } else if (32..41).contains(&w) {
                mv(lay, win, s, 5, 32, false)
            } else {
                mv(lay, win, s, 5, 41, false)
            }
        }
        Lay::Enchanting => {
            if w == 0 || w == 1 {
                mv(lay, win, s, 2, 38, true)
            } else if (2..38).contains(&w) {
                if enchanting::is_lapis(s.item) {
                    mv(lay, win, s, 1, 2, true)
                } else if win[0].is_empty() && may_place(lay, 0, s.item) {
                    win[0] = s.with_count(1);
                    s.count -= 1;
                    if s.count <= 0 {
                        *s = Stack::EMPTY;
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            }
        }
        Lay::Grindstone => {
            if w == 0 || w == 1 {
                mv(lay, win, s, 3, 39, false)
            } else if (3..39).contains(&w) {
                if !win[0].is_empty() && !win[1].is_empty() {
                    if (3..30).contains(&w) {
                        mv(lay, win, s, 30, 39, false)
                    } else {
                        mv(lay, win, s, 3, 30, false)
                    }
                } else {
                    mv(lay, win, s, 0, 2, false)
                }
            } else {
                false
            }
        }
        Lay::Smithing => {
            if w < 3 {
                mv(lay, win, s, 4, 40, false)
            } else if (4..40).contains(&w) {
                let can_move_in = (smithing::may_place_slot(0, s.item) && win[0].is_empty())
                    || (smithing::may_place_slot(1, s.item) && win[1].is_empty())
                    || (smithing::may_place_slot(2, s.item) && win[2].is_empty());
                if can_move_in {
                    mv(lay, win, s, 0, 3, false)
                } else if (4..31).contains(&w) {
                    mv(lay, win, s, 31, 40, false)
                } else {
                    mv(lay, win, s, 4, 31, false)
                }
            } else {
                false
            }
        }
        Lay::Loom => {
            if w < 3 {
                mv(lay, win, s, 4, 40, false)
            } else if (4..40).contains(&w) {
                if loom::is_banner_item(s.item) {
                    mv(lay, win, s, 0, 1, false)
                } else if loom::is_dye_item(s) {
                    mv(lay, win, s, 1, 2, false)
                } else if loom::is_pattern_item(s) {
                    mv(lay, win, s, 2, 3, false)
                } else if (4..31).contains(&w) {
                    mv(lay, win, s, 31, 40, false)
                } else {
                    mv(lay, win, s, 4, 31, false)
                }
            } else {
                false
            }
        }
        Lay::Cartography => {
            if w < 2 {
                mv(lay, win, s, 3, 39, false)
            } else if (3..39).contains(&w) {
                if cartography::may_place_map(s) {
                    mv(lay, win, s, 0, 1, false)
                } else if cartography::may_place_additional(s.item) {
                    mv(lay, win, s, 1, 2, false)
                } else if (3..30).contains(&w) {
                    mv(lay, win, s, 30, 39, false)
                } else {
                    mv(lay, win, s, 3, 30, false)
                }
            } else {
                false
            }
        }
        Lay::Beacon => {
            // `BeaconMenu.quickMoveStack`
            if w == 0 {
                mv(lay, win, s, 1, 37, true)
            } else if win[0].is_empty() && may_place(lay, 0, s.item) && s.count == 1 {
                mv(lay, win, s, 0, 1, false)
            } else if (1..28).contains(&w) {
                mv(lay, win, s, 28, 37, false)
            } else if (28..37).contains(&w) {
                mv(lay, win, s, 1, 28, false)
            } else {
                mv(lay, win, s, 1, 37, false)
            }
        }
    }
}

/// `moveItemStackTo`: merge into matching stacks first, then fill empty slots.
fn mv(lay: Lay, win: &mut [Stack], s: &mut Stack, start: usize, end: usize, back: bool) -> bool {
    if s.is_empty() {
        return false;
    }
    let order: Vec<usize> = if back { (start..end).rev().collect() } else { (start..end).collect() };
    let mut moved = false;
    for &i in &order {
        if s.is_empty() {
            break;
        }
        if !win[i].is_empty() && win[i].same_kind(s) {
            let room = max_for_stack(lay, i, s) - win[i].count;
            let n = room.min(s.count).max(0);
            if n > 0 {
                win[i].count += n;
                s.count -= n;
                moved = true;
            }
        }
    }
    for &i in &order {
        if s.is_empty() {
            break;
        }
        if win[i].is_empty() && may_place_stack(lay, i, s) {
            let n = max_for_stack(lay, i, s).min(s.count);
            win[i] = s.with_count(n);
            s.count -= n;
            moved = true;
        }
    }
    norm(s);
    moved
}

/// Number-key swap with hotbar slot `button` (0..8) or offhand (40).
fn swap(lay: Lay, win: &mut [Stack], w: usize, button: i32, creative: bool, fx: &mut Fx) {
    let src = match button {
        0..=8 => match lay.from_inv(36 + button as usize) {
            Some(i) => i,
            None => return,
        },
        40 => lay.offhand(),
        _ => return,
    };
    if src == w {
        return;
    }
    let (source, target) = (win[src].clone(), win[w].clone());
    if source.is_empty() && target.is_empty() {
        return;
    }
    if !source.is_empty() && has_creative_slot_lock(&source) {
        return;
    }
    if source.is_empty() {
        if !may_pickup(lay, w, &target, creative) {
            return;
        }
        if lay.craft() && lay.result() == Some(w) {
            win[src] = target;
            consume_craft(lay, win, fx);
            return;
        }
        win[src] = target;
        win[w] = Stack::EMPTY;
        return;
    }
    if target.is_empty() {
        if may_place_stack(lay, w, &source) {
            let max = max_for_stack(lay, w, &source);
            if source.count > max {
                win[w] = source.with_count(max);
                win[src].count -= max;
            } else {
                win[w] = source;
                win[src] = Stack::EMPTY;
            }
        }
        return;
    }
    if may_pickup(lay, w, &target, creative) && may_place_stack(lay, w, &source) {
        let max = max_for_stack(lay, w, &source);
        if source.count > max {
            win[w] = source.with_count(max);
            win[src].count -= max;
            fx.give.push(target);
        } else {
            win[src] = target;
            win[w] = source;
        }
    }
}

fn throw_slot(lay: Lay, win: &mut [Stack], w: usize, button: i32, creative: bool, fx: &mut Fx) {
    if win[w].is_empty() || !may_pickup(lay, w, &win[w], creative) {
        return;
    }
    let s = win[w].clone();
    if lay.craft() && lay.result() == Some(w) {
        // `AbstractContainerMenu.doClick` THROW + `ResultContainer.removeItem`:
        // Q (`button == 0`) drops the full result stack for 1 craft; Ctrl+Q (`button == 1`)
        // loops crafting & dropping while the output item keeps matching.
        let first_item = s.item;
        fx.throw.push(s);
        consume_craft(lay, win, fx);
        if button == 1 {
            for _ in 0..99 {
                if win[w].is_empty() || win[w].item != first_item || !may_pickup(lay, w, &win[w], creative) {
                    break;
                }
                fx.throw.push(win[w].clone());
                consume_craft(lay, win, fx);
            }
        }
        return;
    }
    let n = if button == 0 { 1 } else { s.count };
    win[w].count -= n;
    norm(&mut win[w]);
    fx.throw.push(s.with_count(n));
}

/// Double-click: gathers matching items into the cursor (crafting results and merchant slots excluded).
fn pickup_all(lay: Lay, win: &mut [Stack], cursor: &mut Stack, w: usize, first: bool, creative: bool) {
    if matches!(lay, Lay::Merchant(_)) || cursor.is_empty() || (!win[w].is_empty() && may_pickup(lay, w, &win[w], creative)) {
        return;
    }
    let max = cursor.effective_max_stack();
    let order: Vec<usize> = if first { (0..lay.size()).collect() } else { (0..lay.size()).rev().collect() };
    for pass in 0..2 {
        for &i in &order {
            if cursor.count >= max {
                return;
            }
            if lay.result() == Some(i) || !may_pickup(lay, i, &win[i], creative) {
                continue;
            }
            let t = &win[i];
            if t.is_empty() || !t.same_kind(cursor) {
                continue;
            }
            if pass == 0 && t.count == t.effective_max_stack() {
                continue;
            }
            let n = t.count.min(max - cursor.count);
            cursor.count += n;
            win[i].count -= n;
            norm(&mut win[i]);
        }
    }
}

/// Drag (QUICK_CRAFT): header 0 start, 1 add slot, 2 end. Type 0 left
/// (split evenly), 1 right (one each), 2 creative clone.
#[allow(clippy::too_many_arguments)]
fn quick_craft(lay: Lay, win: &mut [Stack], cursor: &mut Stack, drag: &mut Drag, slot: i32, button: i32, creative: bool, fx: &mut Fx) {
    let header = button & 3;
    let ty = (button >> 2) & 3;
    let expected = drag.status as i32;
    if (expected != 1 || header != 2) && expected != header {
        *drag = Drag::default();
        return;
    }
    if cursor.is_empty() {
        *drag = Drag::default();
        return;
    }
    match header {
        0 => {
            if ty == 0 || ty == 1 || (ty == 2 && creative) {
                drag.status = 1;
                drag.ty = ty;
                drag.slots.clear();
            } else {
                *drag = Drag::default();
            }
        }
        1 => {
            if slot >= 0 && (slot as usize) < lay.size() {
                let w = slot as usize;
                if can_replace(&win[w], cursor)
                    && may_place_stack(lay, w, cursor)
                    && (drag.ty == 2 || cursor.count > drag.slots.len() as i32)
                    && !drag.slots.contains(&w)
                {
                    drag.slots.push(w);
                }
            }
        }
        2 => {
            let slots = std::mem::take(&mut drag.slots);
            let ty = drag.ty;
            *drag = Drag::default();
            if slots.is_empty() || (ty == 2 && !creative) {
                return;
            }
            if slots.len() == 1 {
                if ty == 0 || ty == 1 {
                    pickup(lay, win, cursor, slots[0], ty == 0, creative, fx);
                }
                return;
            }
            let source = cursor.clone();
            let mut remaining = cursor.count;
            let mut dragged: Vec<(usize, Stack)> = Vec::new();
            for &w in &slots {
                if can_replace(&win[w], cursor) && may_place_stack(lay, w, cursor) && (ty == 2 || cursor.count >= slots.len() as i32) {
                    let carry = if win[w].is_empty() { 0 } else { win[w].count };
                    let max_size = source.effective_max_stack().min(max_for_stack(lay, w, &source));
                    let place = match ty {
                        0 => source.count / slots.len() as i32,
                        1 => 1,
                        _ => source.effective_max_stack(),
                    };
                    let new_count = (place + carry).min(max_size);
                    if new_count > carry {
                        remaining -= new_count - carry;
                        dragged.push((w, source.with_count(new_count)));
                    }
                }
            }
            for (w, s) in dragged {
                win[w] = s;
            }
            if ty != 2 {
                cursor.count = remaining;
                norm(cursor);
            }
        }
        _ => *drag = Drag::default(),
    }
}

/// Crafting: the grid items of one craft are consumed; buckets are left behind.
fn consume(lay: Lay, win: &mut [Stack], fx: &mut Fx) {
    if matches!(lay, Lay::Stonecutter(_)) {
        if !win[0].is_empty() {
            win[0].count -= 1;
            norm(&mut win[0]);
        }
        return;
    }
    let Some((first, width)) = lay.grid() else { return };
    let book_clone_src = match_special_grid(width, &win[first..first + width * width])
        .and_then(|(_, src)| src)
        .map(|rel| (first + rel, win[first + rel].with_count(1)));
    for i in first..first + width * width {
        if win[i].is_empty() {
            continue;
        }
        let item = win[i].item;
        win[i].count -= 1;
        norm(&mut win[i]);
        let rem_stack = if let Some(rem) = remainder(item) {
            Some(Stack::new(rem, 1))
        } else if let Some((src_idx, ref src_book)) = book_clone_src {
            (src_idx == i).then(|| src_book.clone())
        } else {
            None
        };
        if let Some(rem) = rem_stack {
            if win[i].is_empty() {
                win[i] = rem;
            } else {
                fx.give.push(rem);
            }
        }
    }
}

fn consume_craft(lay: Lay, win: &mut [Stack], fx: &mut Fx) {
    if !win[0].is_empty() {
        if let Some((first, width)) = lay.grid() {
            let mut ings = [0u32; 9];
            let mut n = 0u8;
            for i in first..first + width * width {
                if !win[i].is_empty() && (n as usize) < 9 {
                    ings[n as usize] = win[i].item;
                    n += 1;
                }
            }
            fx.crafted.push((win[0].item, ings, n));
            fx.crafted_counts.push((win[0].item, win[0].count));
        }
    }
    consume(lay, win, fx);
    refresh(lay, win);
}

/// Recomputes the crafting/stonecutting result slot.
fn refresh(lay: Lay, win: &mut [Stack]) {
    if matches!(lay, Lay::Crafter(_)) {
        win[45] = craft_result(3, &win[0..9]);
        return;
    }
    if let Lay::Stonecutter(sel) = lay {
        win[1] = if win[0].is_empty() || sel < 0 {
            Stack::EMPTY
        } else {
            crate::stonecutter::recipe_at(win[0].item, sel as usize).unwrap_or(Stack::EMPTY)
        };
        return;
    }
    let Some((first, width)) = lay.grid() else { return };
    win[0] = craft_result(width, &win[first..first + width * width]);
}

fn hero_amp_for(g: &Game, player_eid: i32) -> Option<u8> {
    g.cs.effect
        .active_effects(player_eid)
        .iter()
        .find(|e| e.id.ends_with("hero_of_the_village"))
        .map(|e| e.amp.clamp(0, 255) as u8)
}

/// Opens a `MerchantMenu` for player `slot` trading with villager / wandering trader `meid`.
pub fn open_merchant(g: &mut Game, slot: usize, meid: i32) -> bool {
    let Some((peid, puuid)) = g.player(slot).map(|p| (p.eid, p.uuid)) else { return false };
    let hero_amp = hero_amp_for(g, peid);
    let custom_name = g.ent_meta.get(&meid).and_then(|em| em.custom_name.clone());

    let Some(si) = g.entities.slot_of(meid) else { return false };
    let (dim, pos) = {
        let e = &g.entities.list[si];
        if e.removed {
            return false;
        }
        (e.dim, e.pos)
    };
    let (offers_snap, level, xp, show_progress, can_restock, title) = {
        let world = match dim {
            rine_world::DimensionId::Overworld => &g.world,
            rine_world::DimensionId::Nether => &g.extra_worlds[0],
            rine_world::DimensionId::End => &g.extra_worlds[1],
        };
        let e = &mut g.entities.list[si];
        let entity::Kind::Mob(mob) = &mut e.kind else { return false };
        if mob.is_baby || mob.health <= 0.0 || mob.dead {
            return false;
        }
        let Some(m) = mob.merchant.as_deref_mut() else { return false };
        if m.trading_player.is_some() {
            return false;
        }
        crate::trading::ensure_offers(m, &mut mob.rng, Some(&|q| world.locate_structure_2d(pos, q)));
        if m.offers.as_ref().is_none_or(Vec::is_empty) {
            return false;
        }
        crate::trading::update_special_prices(m, puuid, hero_amp);
        m.trading_player = Some(slot);
        let title = custom_name.unwrap_or_else(|| {
            if m.is_wandering_trader {
                rine_protocol::text::Text::key("entity.minecraft.wandering_trader")
            } else if m.data.prof != crate::trading::PROF_NONE {
                rine_protocol::text::Text::key(crate::trading::profession_display_key(m.data.prof))
            } else {
                rine_protocol::text::Text::key("entity.minecraft.villager")
            }
        });
        let offers_snap = m.offers.clone().unwrap_or_default();
        (offers_snap, m.data.level, m.villager_xp, !m.is_wandering_trader, !m.is_wandering_trader, title)
    };

    let mut st = lock_state();
    sweep(&mut st, g);
    if st.open.contains_key(&slot) {
        close_open(g, slot, &mut st, false);
    }
    st.next_window = st.next_window % 100 + 1;
    let window = st.next_window;
    let menu_id = rine_data::get().registries.id("minecraft:menu", "minecraft:merchant").unwrap_or(19) as i32;
    let lay = Lay::Merchant(0);
    let pdim = g.player(slot).map_or(DimensionId::Overworld, |p| p.dim);
    let o = Open {
        eid: peid,
        window,
        state_id: bump(0),
        lay,
        dim: pdim,
        pos: BlockPos::new(0, 0, 0),
        src: Src::Entity(meid),
        grid: [Stack::EMPTY; 9],
        anvil: AnvilState::default(),
        enchant: EnchantingState::default(),
        loom: LoomState::default(),
        last_sound_tick: u64::MAX,
    };
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return false };
    p.send(packet(C_OPEN_SCREEN, |b| {
        b.w_varint(window);
        b.w_varint(menu_id);
        out::write_text(b, &title);
    }));
    let empty_container = [Stack::EMPTY, Stack::EMPTY, Stack::EMPTY];
    let win = load(&p.inv, lay, &empty_container);
    for pk in out::container_content_packets(window, o.state_id, &win[..lay.size()], &p.inv.cursor) {
        p.send(pk);
    }
    p.send(crate::trading::encode_merchant_offers(window, &offers_snap, level, xp, show_progress, can_restock));
    st.open.insert(slot, o);
    drop(st);
    g.award_custom_stat(slot, crate::stats::custom::TALKED_TO_VILLAGER, 1);
    true
}

/// Resends updated `C_MERCHANT_OFFERS` (e.g. after daytime restock or reputation change) to active customer.
pub fn refresh_merchant_offers(g: &mut Game, meid: i32) {
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some((&slot, o)) = st.open.iter().find(|(_, o)| o.src == Src::Entity(meid) && matches!(o.lay, Lay::Merchant(_))) else {
        return;
    };
    let hint = match o.lay {
        Lay::Merchant(h) => h,
        _ => 0,
    };
    let window = o.window;
    let grid0 = o.grid[0].clone();
    let grid1 = o.grid[1].clone();
    let old_sell = o.grid[2].clone();
    let Some((peid, puuid)) = g.player(slot).map(|p| (p.eid, p.uuid)) else { return };
    let hero_amp = hero_amp_for(g, peid);
    let Some(si) = g.entities.slot_of(meid) else { return };
    let Some((offers_snap, level, xp, show_progress, can_restock)) = (match &mut g.entities.list[si].kind {
        entity::Kind::Mob(mob) => mob.merchant.as_deref_mut().map(|m| {
            crate::trading::update_special_prices(m, puuid, hero_amp);
            (m.offers.clone().unwrap_or_default(), m.data.level, m.villager_xp, !m.is_wandering_trader, !m.is_wandering_trader)
        }),
        _ => None,
    }) else {
        return;
    };
    let (_, new_sell, _) = crate::trading::compute_sell_item(&offers_snap, &grid0, &grid1, hint);
    let state_id = if new_sell != old_sell {
        if let Some(o) = st.open.get_mut(&slot) {
            o.grid[2] = new_sell.clone();
            o.state_id = bump(o.state_id);
            Some(o.state_id)
        } else {
            None
        }
    } else {
        None
    };
    drop(st);
    if let Some(p) = g.player(slot) {
        p.send(crate::trading::encode_merchant_offers(window, &offers_snap, level, xp, show_progress, can_restock));
        if let Some(sid) = state_id {
            p.send(out::container_slot(window, sid, 2, &new_sell));
        }
    }
}

fn pull_payment_from_inv(inv: &mut Inventory, dst: &mut Stack, cost: &crate::trading::ItemCost) {
    let max = max_stack(cost.item);
    for i in 9..45 {
        let slot_stack = &mut inv.slots[i];
        if slot_stack.is_empty() {
            continue;
        }
        if dst.is_empty() {
            if !cost.test(slot_stack) {
                continue;
            }
            let take = slot_stack.count.min(max);
            *dst = slot_stack.with_count(take);
            slot_stack.count -= take;
            if slot_stack.count <= 0 {
                *slot_stack = Stack::EMPTY;
            }
        } else if dst.same_kind(slot_stack) && dst.count < max {
            let take = slot_stack.count.min(max - dst.count);
            dst.count += take;
            slot_stack.count -= take;
            if slot_stack.count <= 0 {
                *slot_stack = Stack::EMPTY;
            }
        }
        if dst.count >= max {
            break;
        }
    }
}

/// Vanilla `ServerGamePacketListenerImpl.handleSelectTrade` -> `MerchantMenu.setSelectionHint` + `tryMoveItems`.
pub fn select_trade(g: &mut Game, slot: usize, selection: i32) {
    if selection < 0 {
        return;
    }
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some((window, meid, old_g0, old_g1)) = st.open.get(&slot).and_then(|o| match (o.lay, o.src) {
        (Lay::Merchant(_), Src::Entity(eid)) => Some((o.window, eid, o.grid[0].clone(), o.grid[1].clone())),
        _ => None,
    }) else {
        return;
    };
    let Some(offers) = g.entities.get(meid).and_then(|e| match &e.kind {
        entity::Kind::Mob(mob) => mob.merchant.as_deref().and_then(|m| m.offers.clone()),
        _ => None,
    }) else {
        return;
    };

    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut g0 = old_g0;
    let mut g1 = old_g1;
    if !g0.is_empty() {
        let left = p.inv.add(g0.clone());
        g0 = if left > 0 { g0.with_count(left) } else { Stack::EMPTY };
    }
    if !g1.is_empty() {
        let left = p.inv.add(g1.clone());
        g1 = if left > 0 { g1.with_count(left) } else { Stack::EMPTY };
    }
    if g0.is_empty() && g1.is_empty() {
        if let Some(offer) = offers.get(selection as usize) {
            pull_payment_from_inv(&mut p.inv, &mut g0, &offer.cost_a);
            if let Some(cb) = &offer.cost_b {
                pull_payment_from_inv(&mut p.inv, &mut g1, cb);
            }
        }
    }
    let (_, g2, _) = crate::trading::compute_sell_item(&offers, &g0, &g1, selection);
    let lay = Lay::Merchant(selection);
    let container = [g0.clone(), g1.clone(), g2.clone()];
    let win = load(&p.inv, lay, &container);
    let Some(o) = st.open.get_mut(&slot) else { return };
    o.lay = lay;
    o.grid[0] = g0;
    o.grid[1] = g1;
    o.grid[2] = g2;
    o.state_id = bump(o.state_id);
    for pk in out::container_content_packets(window, o.state_id, &win[..lay.size()], &p.inv.cursor) {
        p.send(pk);
    }
    drop(st);
    super::track::equipment_changed(g, slot);
}

#[allow(clippy::too_many_arguments)]
fn click_merchant(
    g: &mut Game,
    slot: usize,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    button: i32,
    mode: i32,
    creative: bool,
    pred: &ClientPred,
    mut st: MutexGuard<'static, State>,
) {
    let Some((lay, hint, meid, container, window)) = st.open.get(&slot).and_then(|o| match (o.lay, o.src) {
        (Lay::Merchant(h), Src::Entity(id)) => Some((o.lay, h, id, vec![o.grid[0].clone(), o.grid[1].clone(), o.grid[2].clone()], o.window)),
        _ => None,
    }) else {
        return;
    };
    let Some(si) = g.entities.slot_of(meid) else {
        close_open(g, slot, &mut st, true);
        return;
    };
    let (mdim, mpos, is_wt, mut offers_work) = {
        let e = &g.entities.list[si];
        let entity::Kind::Mob(mob) = &e.kind else { return };
        let Some(m) = mob.merchant.as_deref() else { return };
        (e.dim, e.pos, m.is_wandering_trader, m.offers.clone().unwrap_or_default())
    };
    let Some((peid, puuid)) = g.player(slot).map(|p| (p.eid, p.uuid)) else { return };
    let hero_amp = hero_amp_for(g, peid);
    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut win = load(&p.inv, lay, &container);
    win[2] = crate::trading::compute_sell_item(&offers_work, &win[0], &win[1], hint).1;
    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();

    let mut executed_trades: Vec<usize> = Vec::new();
    let is_result_trade = sslot == 2 && matches!(mode, 0 | 1 | 2 | 4) && !win[2].is_empty();
    if is_result_trade {
        drag = Drag::default();
        let run_one = |win: &mut Vec<Stack>, offers: &mut Vec<crate::trading::MerchantOffer>| -> Option<(usize, Stack)> {
            let (oidx, rev) = crate::trading::get_recipe_or_swapped(offers, &win[0], &win[1], hint)?;
            if offers[oidx].is_out_of_stock() {
                return None;
            }
            let res = offers[oidx].result.clone();
            if res.is_empty() {
                return None;
            }
            let mut a = win[0].clone();
            let mut b = win[1].clone();
            let paid = if rev { offers[oidx].take(&mut b, &mut a) } else { offers[oidx].take(&mut a, &mut b) };
            if !paid {
                return None;
            }
            win[0] = a;
            win[1] = b;
            offers[oidx].uses += 1;
            win[2] = crate::trading::compute_sell_item(offers, &win[0], &win[1], hint).1;
            Some((oidx, res))
        };
        match mode {
            0 if button == 0 || button == 1 => {
                let res = &win[2];
                let fits = cursor.is_empty() || (cursor.same_kind(res) && cursor.count + res.count <= res.effective_max_stack());
                if fits {
                    if let Some((oidx, res)) = run_one(&mut win, &mut offers_work) {
                        if cursor.is_empty() {
                            cursor = res;
                        } else {
                            cursor.count += res.count;
                        }
                        executed_trades.push(oidx);
                    }
                }
            }
            1 if button == 0 || button == 1 => {
                let first_res = win[2].clone();
                for _ in 0..64 {
                    if win[2].is_empty() || !win[2].same_kind(&first_res) {
                        break;
                    }
                    let mut tmp = win.clone();
                    let mut moving = win[2].clone();
                    if !mv(lay, &mut tmp, &mut moving, 3, 39, true) || !moving.is_empty() {
                        break;
                    }
                    if let Some((oidx, _)) = run_one(&mut tmp, &mut offers_work) {
                        win = tmp;
                        executed_trades.push(oidx);
                    } else {
                        break;
                    }
                }
            }
            2 => {
                let dst = match button {
                    0..=8 => lay.from_inv(36 + button as usize),
                    40 => Some(lay.offhand()),
                    _ => None,
                };
                if let Some(d) = dst.filter(|&d| win[d].is_empty()) {
                    if let Some((oidx, res)) = run_one(&mut win, &mut offers_work) {
                        win[d] = res;
                        executed_trades.push(oidx);
                    }
                }
            }
            4 => {
                if cursor.is_empty() {
                    if let Some((oidx, res)) = run_one(&mut win, &mut offers_work) {
                        fx.throw.push(res);
                        executed_trades.push(oidx);
                    }
                }
            }
            _ => {}
        }
    } else {
        apply_click(lay, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
        win[2] = crate::trading::compute_sell_item(&offers_work, &win[0], &win[1], hint).1;
    }

    store_inv(&mut p.inv, lay, &win);
    p.inv.cursor = cursor;
    let after = container_of(lay, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }
    let visible = load(&p.inv, lay, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    if !quick_craft_pending {
        if let Some(o) = st.open.get_mut(&slot) {
            sync_window_click(p, o, window, lay, client_state, cur_state, sslot, &before_win, &visible, &before_cursor, pred);
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
        o.grid[1] = after.get(1).cloned().unwrap_or(Stack::EMPTY);
        o.grid[2] = after.get(2).cloned().unwrap_or(Stack::EMPTY);
    }
    drop(st);

    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);

    if !executed_trades.is_empty() {
        let trade_count = executed_trades.len() as i32;
        let last_traded_stack = executed_trades
            .last()
            .and_then(|&oi| offers_work.get(oi))
            .map(|o| o.result.clone());
        let mut total_pop_xp = 0i32;
        let mut leveled_up = false;
        let (offers_snap, level, xp, show_progress, can_restock, meta_pkt, xp_seed, mty) = {
            let world = match mdim {
                rine_world::DimensionId::Overworld => &g.world,
                rine_world::DimensionId::Nether => &g.extra_worlds[0],
                rine_world::DimensionId::End => &g.extra_worlds[1],
            };
            let e = &mut g.entities.list[si];
            let mty = e.ty;
            let entity::Kind::Mob(mob) = &mut e.kind else { return };
            let mut pkt = None;
            let mut snap = Vec::new();
            let mut lvl = 1;
            let mut vxp = 0;
            let mut sp = false;
            let mut cr = false;
            if let Some(m) = mob.merchant.as_deref_mut() {
                for oidx in executed_trades {
                    let tout = crate::trading::apply_trade(m, oidx, puuid, &mut mob.rng, Some(&|q| world.locate_structure_2d(mpos, q)));
                    total_pop_xp += tout.pop_xp;
                    leveled_up |= tout.leveled_up;
                }
                crate::trading::update_special_prices(m, puuid, hero_amp);
                snap = m.offers.clone().unwrap_or_default();
                lvl = m.data.level;
                vxp = m.villager_xp;
                sp = !m.is_wandering_trader;
                cr = !m.is_wandering_trader;
            }
            if leveled_up {
                mob.active_effects.get_or_insert_with(Default::default).add(crate::potion::EFF_REGENERATION, 200, 0);
                let (b, wrote) = mob.write_variant_metadata(out::Meta::new(meid), false);
                if wrote {
                    mob.sent_variant_hash = mob.variant_meta_hash();
                    pkt = Some(out::frame(b.finish()));
                }
            }
            (snap, lvl, vxp, sp, cr, pkt, mob.rng, mty)
        };
        if total_pop_xp > 0 {
            g.entities.spawn_xp_orbs_in(&mut g.next_eid, mdim, mpos, total_pop_xp, xp_seed);
        }
        let snd = if is_wt { "minecraft:entity.wandering_trader.yes" } else { "minecraft:entity.villager.yes" };
        super::track::sound_near_dim(g, mdim, snd, 7, mpos, 1.0, 1.0, None);
        if let Some(pkt) = meta_pkt {
            super::track::send_to_trackers(g, meid, &pkt);
        }
        if let Some(p) = g.player(slot) {
            p.send(crate::trading::encode_merchant_offers(window, &offers_snap, level, xp, show_progress, can_restock));
        }
        let py = g.players.get(slot).and_then(|o| o.as_ref()).map_or(0.0, |p| p.pos[1]);
        g.award_custom_stat(slot, crate::stats::custom::TRADED_WITH_VILLAGER, trade_count);
        g.check_trade_ctx_advancements(slot, py, Some(mty), last_traded_stack.as_ref());
    }

    for s in throws {
        entity::drop_from_player(g, slot, s, true);
    }
    if let Some(bs) = fx.sound {
        let tick = g.tick;
        if let Some((pos, pdim, seed)) = g.player(slot).map(|p| (p.pos, p.dim, tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (p.eid as u64))) {
            let (snd, vol, pitch) = match bs {
                crate::item_use::bundle::BundleSound::Insert => ("minecraft:item.bundle.insert", 0.8f32, 0.8 + super::entity::rand_f64(seed) as f32 * 0.4),
                crate::item_use::bundle::BundleSound::InsertFail => ("minecraft:item.bundle.insert_fail", 1.0, 1.0),
                crate::item_use::bundle::BundleSound::RemoveOne => ("minecraft:item.bundle.remove_one", 0.8, 0.8 + super::entity::rand_f64(seed) as f32 * 0.4),
            };
            super::track::sound_near_dim(g, pdim, snd, 7, pos, vol, pitch, Some(slot));
        }
    }
}

/// `EnchantmentMenu` click handler (`AbstractContainerMenu.doClick` + `EnchantmentMenu.slotsChanged`).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn click_enchanting(
    g: &mut Game,
    slot: usize,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    button: i32,
    mode: i32,
    creative: bool,
    pred: &ClientPred,
    mut st: MutexGuard<'static, State>,
) {
    let Some((table_pos, window, container, mut ench_st)) = st.open.get(&slot).and_then(|o| {
        (o.lay == Lay::Enchanting).then(|| (o.pos, o.window, vec![o.grid[0].clone(), o.grid[1].clone()], o.enchant))
    }) else {
        return;
    };
    let Some(dim) = g.player(slot).map(|p| p.dim) else { return };
    if !enchanting::is_enchanting_table_state(g.dim_world(dim).get_block(table_pos.x, table_pos.y, table_pos.z)) {
        close_open(g, slot, &mut st, true);
        return;
    }
    let bookcases = {
        let w = g.dim_world(dim);
        enchanting::count_bookshelves(table_pos, |x, y, z| w.get_block(x, y, z))
    };

    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut win = load(&p.inv, Lay::Enchanting, &container);
    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();

    apply_click(Lay::Enchanting, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
    store_inv(&mut p.inv, Lay::Enchanting, &win);
    p.inv.cursor = cursor;
    let after = container_of(Lay::Enchanting, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }

    let item_slot = after.first().cloned().unwrap_or(Stack::EMPTY);
    let lapis_slot = after.get(1).cloned().unwrap_or(Stack::EMPTY);
    let item_changed = item_slot != container[0];
    if item_changed {
        ench_st.recompute(&item_slot, bookcases);
    }

    let visible = load(&p.inv, Lay::Enchanting, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    if !quick_craft_pending {
        if let Some(o) = st.open.get_mut(&slot) {
            sync_window_click(p, o, window, Lay::Enchanting, client_state, cur_state, sslot, &before_win, &visible, &before_cursor, pred);
            for (id, v) in ench_st.data_slots() {
                p.send(data_pk(window, id, v));
            }
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = item_slot;
        o.grid[1] = lapis_slot;
        o.enchant = ench_st;
    }
    drop(st);
    for t in throws {
        entity::drop_from_player(g, slot, t, false);
    }
    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);
}

/// Handles `ServerboundContainerButtonClickPacket` for `EnchantmentMenu.clickMenuButton`.
/// Returns `true` if `slot` has an `EnchantmentMenu` open for `window`.
pub fn click_enchanting_button(g: &mut Game, slot: usize, window: i32, button_id: i32) -> bool {
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some((table_pos, mut item, mut lapis, mut ench_st)) = st.open.get(&slot).and_then(|o| {
        (o.window == window && o.lay == Lay::Enchanting)
            .then(|| (o.pos, o.grid[0].clone(), o.grid[1].clone(), o.enchant))
    }) else {
        return false;
    };
    let Some((peid, dim, creative)) = g.player(slot).map(|p| (p.eid, p.dim, p.gamemode == 1)) else {
        return true;
    };
    if !enchanting::is_enchanting_table_state(g.dim_world(dim).get_block(table_pos.x, table_pos.y, table_pos.z)) {
        close_open(g, slot, &mut st, true);
        return true;
    }
    if !(0..3).contains(&button_id) {
        return true;
    }
    let xp_level = super::cmd::commands::experience::level_of(g, peid);
    let bookcases = {
        let w = g.dim_world(dim);
        enchanting::count_bookshelves(table_pos, |x, y, z| w.get_block(x, y, z))
    };
    let new_seed = g.players.get_mut(slot).and_then(|p| p.as_mut()).map_or(1, |p| p.reroll_enchantment_seed());
    let Some(xp_cost) = ench_st.perform_enchant(
        &mut item,
        &mut lapis,
        button_id as usize,
        xp_level,
        creative,
        new_seed,
        bookcases,
    ) else {
        // Restore seed if the enchant was rejected.
        if let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) {
            p.enchantment_seed = ench_st.seed();
        }
        return true;
    };

    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = item.clone();
        o.grid[1] = lapis.clone();
        o.enchant = ench_st;
        o.state_id = bump(o.state_id);
        let state_id = o.state_id;
        if let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) {
            p.send(out::container_slot(window, state_id, 0, &item));
            p.send(out::container_slot(window, state_id, 1, &lapis));
            for (id, v) in ench_st.data_slots() {
                p.send(data_pk(window, id, v));
            }
        }
    }
    drop(st);

    // `Player.onEnchantmentPerformed` + `Stats.ENCHANT_ITEM` + `CriteriaTriggers.ENCHANTED_ITEM` + sound.
    super::cmd::commands::experience::give_levels(g, slot, -xp_cost);
    g.award_custom_stat(slot, crate::stats::custom::ENCHANT_ITEM, 1);
    g.check_enchanted_item_advancements(slot);
    let pitch = 0.9_f32 + ((g.tick as u32).wrapping_mul(1_664_525).wrapping_add(1_013_904_223) as f32 / u32::MAX as f32) * 0.1_f32;
    let at = [table_pos.x as f64 + 0.5, table_pos.y as f64 + 0.5, table_pos.z as f64 + 0.5];
    super::track::sound_near_dim(g, dim, "minecraft:block.enchantment_table.use", 4, at, 1.0, pitch, None);
    true
}
/// `ServerGamePacketListenerImpl.handleRenameItem` -> `AnvilMenu.setItemName`.
pub fn rename_item(g: &mut Game, slot: usize, name: &str) {
    let Some(validated) = super::blocks::anvil::validate_name(name) else {
        return;
    };
    let Some((creative, dim, ppos)) = g.player(slot).map(|p| (p.gamemode == 1, p.dim, p.pos)) else {
        return;
    };
    let mut st = lock_state();
    sweep(&mut st, g);
    let Some(o) = st.open.get_mut(&slot) else { return };
    if o.lay != Lay::Anvil {
        return;
    }
    let state = g.dim_world(dim).get_block(o.pos.x, o.pos.y, o.pos.z);
    let cx = o.pos.x as f64 + 0.5;
    let cy = o.pos.y as f64 + 0.5;
    let cz = o.pos.z as f64 + 0.5;
    let d2 = (ppos[0] - cx).powi(2) + (ppos[1] - cy).powi(2) + (ppos[2] - cz).powi(2);
    if !super::blocks::anvil::is_anvil_state(state) || d2 > 64.0 {
        return;
    }
    let Some(out_stack) = o.anvil.set_name(validated, &o.grid[0], &o.grid[1], creative) else {
        return;
    };
    o.grid[2] = out_stack.clone();
    o.state_id = bump(o.state_id);
    let win_id = o.window;
    let sid = o.state_id;
    let cost = o.anvil.cost();
    drop(st);
    if let Some(p) = g.player(slot) {
        p.send(out::container_slot(win_id, sid, 2, &out_stack));
        p.send(data_pk(win_id, 0, cost));
    }
}

/// Apply vanilla `AnvilMenu.onTake` block damage (12% chance) and level event.
fn apply_anvil_use_effect(g: &mut Game, dim: rine_world::DimensionId, pos: BlockPos, creative: bool, roll: f32) {
    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
    if !creative && super::blocks::anvil::is_anvil_state(state) && roll < 0.12 {
        match super::blocks::anvil::damage_anvil_state(state) {
            None => {
                g.dim_world_mut(dim).set_block(pos, 0);
                let ev = out::frame(out::level_event(super::blocks::anvil::SOUND_ANVIL_BROKEN, pos, 0));
                g.send_chunk_viewers_dim(dim, cp, &ev);
                let mut st = lock_state();
                let to_close: Vec<usize> = st
                    .open
                    .iter()
                    .filter(|(_, o)| o.lay == Lay::Anvil && o.dim == dim && o.pos == pos)
                    .map(|(&ps, _)| ps)
                    .collect();
                for ps in to_close {
                    close_open(g, ps, &mut st, true);
                }
            }
            Some(next) => {
                g.dim_world_mut(dim).set_block(pos, next);
                let ev = out::frame(out::level_event(super::blocks::anvil::SOUND_ANVIL_USED, pos, 0));
                g.send_chunk_viewers_dim(dim, cp, &ev);
            }
        }
    } else {
        let ev = out::frame(out::level_event(super::blocks::anvil::SOUND_ANVIL_USED, pos, 0));
        g.send_chunk_viewers_dim(dim, cp, &ev);
    }
}

/// `AnvilMenu` click handler (`ItemCombinerMenu` + `AnvilMenu.onTake`).
#[allow(clippy::too_many_arguments)]
fn click_anvil(
    g: &mut Game,
    slot: usize,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    button: i32,
    mode: i32,
    creative: bool,
    pred: &ClientPred,
    mut st: MutexGuard<'static, State>,
) {
    let Some((anvil_pos, window, container, mut anvil_st)) = st.open.get(&slot).and_then(|o| {
        (o.lay == Lay::Anvil).then(|| {
            (
                o.pos,
                o.window,
                vec![o.grid[0].clone(), o.grid[1].clone(), o.grid[2].clone()],
                o.anvil.clone(),
            )
        })
    }) else {
        return;
    };
    let Some((peid, dim)) = g.player(slot).map(|p| (p.eid, p.dim)) else { return };
    if !super::blocks::anvil::is_anvil_state(g.dim_world(dim).get_block(anvil_pos.x, anvil_pos.y, anvil_pos.z)) {
        close_open(g, slot, &mut st, true);
        return;
    }
    let xp_level = super::cmd::commands::experience::level_of(g, peid);
    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut win = load(&p.inv, Lay::Anvil, &container);
    win[2] = anvil_st.recompute(&win[0], &win[1], creative);

    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();

    let mut took = false;
    let mut deduct_levels = 0i32;
    let may_take = anvil_st.may_take(xp_level, creative, !win[2].is_empty());
    let is_result_click = sslot == 2 && matches!(mode, 0 | 1 | 2 | 4);
    if is_result_click {
        drag = Drag::default();
        if may_take {
            let res_item = win[2].clone();
            match mode {
                0 if button == 0 || button == 1 => {
                    let fits = cursor.is_empty()
                        || (cursor.same_kind(&res_item) && cursor.count + res_item.count <= res_item.effective_max_stack());
                    if fits {
                        if cursor.is_empty() {
                            cursor = res_item;
                        } else {
                            cursor.count += res_item.count;
                        }
                        took = true;
                    }
                }
                1 if button == 0 || button == 1 => {
                    let mut moving = res_item.clone();
                    if mv(Lay::Anvil, &mut win, &mut moving, 3, 39, true) {
                        if !moving.is_empty() {
                            fx.throw.push(moving);
                        }
                        took = true;
                    }
                }
                2 => {
                    let dst = match button {
                        0..=8 => Lay::Anvil.from_inv(36 + button as usize),
                        40 => Some(Lay::Anvil.offhand()),
                        _ => None,
                    };
                    if let Some(d) = dst.filter(|&d| win[d].is_empty()) {
                        win[d] = res_item;
                        took = true;
                    }
                }
                4 if cursor.is_empty() && (button == 0 || button == 1) => {
                    fx.throw.push(res_item);
                    took = true;
                }
                _ => {}
            }
            if took {
                let (left, right) = win.split_at_mut(1);
                deduct_levels = anvil_st.consume_on_take(&mut left[0], &mut right[0], creative);
                win[2] = Stack::EMPTY;
            }
        }
    } else {
        apply_click(Lay::Anvil, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
        win[2] = anvil_st.recompute(&win[0], &win[1], creative);
    }

    store_inv(&mut p.inv, Lay::Anvil, &win);
    p.inv.cursor = cursor;
    let after = container_of(Lay::Anvil, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }
    let visible = load(&p.inv, Lay::Anvil, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    if !quick_craft_pending {
        if let Some(o) = st.open.get_mut(&slot) {
            sync_window_click(p, o, window, Lay::Anvil, client_state, cur_state, sslot, &before_win, &visible, &before_cursor, pred);
            p.send(data_pk(window, 0, anvil_st.cost()));
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    let dmg_roll = if took { anvil_st.next_f32() } else { 1.0 };
    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
        o.grid[1] = after.get(1).cloned().unwrap_or(Stack::EMPTY);
        o.grid[2] = after.get(2).cloned().unwrap_or(Stack::EMPTY);
        o.anvil = anvil_st;
    }
    drop(st);

    if deduct_levels > 0 {
        super::cmd::commands::experience::give_levels(g, slot, -deduct_levels);
    }
    if took {
        apply_anvil_use_effect(g, dim, anvil_pos, creative, dmg_roll);
    }
    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);
    for s in throws {
        entity::drop_from_player(g, slot, s, true);
    }
}

/// `GrindstoneMenu` click handler (`GrindstoneMenu.onTake` + `createResult`).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn click_grindstone(
    g: &mut Game,
    slot: usize,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    button: i32,
    mode: i32,
    creative: bool,
    pred: &ClientPred,
    mut st: MutexGuard<'static, State>,
) {
    let Some((grind_pos, window, container)) = st.open.get(&slot).and_then(|o| {
        (o.lay == Lay::Grindstone).then(|| (o.pos, o.window, vec![o.grid[0].clone(), o.grid[1].clone(), o.grid[2].clone()]))
    }) else {
        return;
    };
    let Some((peid, dim)) = g.player(slot).map(|p| (p.eid, p.dim)) else { return };
    if !grindstone::is_grindstone_state(g.dim_world(dim).get_block(grind_pos.x, grind_pos.y, grind_pos.z)) {
        close_open(g, slot, &mut st, true);
        return;
    }
    let rng_seed = g.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(peid as u64);
    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut win = load(&p.inv, Lay::Grindstone, &container);
    win[2] = grindstone::compute_result(&win[0], &win[1]);

    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();

    let mut took = false;
    let mut xp_drop = 0i32;
    let is_result_click = sslot == 2 && matches!(mode, 0 | 1 | 2 | 4);
    if is_result_click {
        drag = Drag::default();
        if !win[2].is_empty() {
            let res_item = win[2].clone();
            match mode {
                0 if button == 0 || button == 1 => {
                    let fits = cursor.is_empty()
                        || (cursor.same_kind(&res_item) && cursor.count + res_item.count <= res_item.effective_max_stack());
                    if fits {
                        if cursor.is_empty() {
                            cursor = res_item;
                        } else {
                            cursor.count += res_item.count;
                        }
                        took = true;
                    }
                }
                1 if button == 0 || button == 1 => {
                    let mut moving = res_item.clone();
                    if mv(Lay::Grindstone, &mut win, &mut moving, 3, 39, true) {
                        if !moving.is_empty() {
                            fx.throw.push(moving);
                        }
                        took = true;
                    }
                }
                2 => {
                    let dst = match button {
                        0..=8 => Lay::Grindstone.from_inv(36 + button as usize),
                        40 => Some(Lay::Grindstone.offhand()),
                        _ => None,
                    };
                    if let Some(d) = dst.filter(|&d| win[d].is_empty()) {
                        win[d] = res_item;
                        took = true;
                    }
                }
                4 if cursor.is_empty() && (button == 0 || button == 1) => {
                    fx.throw.push(res_item);
                    took = true;
                }
                _ => {}
            }
            if took {
                xp_drop = grindstone::compute_xp_drop(&win[0], &win[1], rng_seed);
                win[0] = Stack::EMPTY;
                win[1] = Stack::EMPTY;
                win[2] = Stack::EMPTY;
            }
        }
    } else {
        apply_click(Lay::Grindstone, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
        win[2] = grindstone::compute_result(&win[0], &win[1]);
    }

    store_inv(&mut p.inv, Lay::Grindstone, &win);
    p.inv.cursor = cursor;
    let after = container_of(Lay::Grindstone, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }
    let visible = load(&p.inv, Lay::Grindstone, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    if !quick_craft_pending {
        if let Some(o) = st.open.get_mut(&slot) {
            sync_window_click(p, o, window, Lay::Grindstone, client_state, cur_state, sslot, &before_win, &visible, &before_cursor, pred);
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
        o.grid[1] = after.get(1).cloned().unwrap_or(Stack::EMPTY);
        o.grid[2] = after.get(2).cloned().unwrap_or(Stack::EMPTY);
    }
    drop(st);

    if took {
        if xp_drop > 0 {
            let center = [grind_pos.x as f64 + 0.5, grind_pos.y as f64 + 0.5, grind_pos.z as f64 + 0.5];
            g.entities.spawn_xp_orbs_in(&mut g.next_eid, dim, center, xp_drop, rng_seed ^ 0x6D2B_79F5);
        }
        let cp = ChunkPos::new(grind_pos.x >> 4, grind_pos.z >> 4);
        let ev = out::frame(out::level_event(grindstone::SOUND_GRINDSTONE_USED, grind_pos, 0));
        g.send_chunk_viewers_dim(dim, cp, &ev);
    }
    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);
    for s in throws {
        entity::drop_from_player(g, slot, s, true);
    }
}

/// `SmithingMenu` click handler (`ItemCombinerMenu` + `SmithingMenu.onTake`).
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn click_smithing(
    g: &mut Game,
    slot: usize,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    button: i32,
    mode: i32,
    creative: bool,
    pred: &ClientPred,
    mut st: MutexGuard<'static, State>,
) {
    let Some((smith_pos, window, container)) = st.open.get(&slot).and_then(|o| {
        (o.lay == Lay::Smithing).then(|| {
            (
                o.pos,
                o.window,
                vec![o.grid[0].clone(), o.grid[1].clone(), o.grid[2].clone(), o.grid[3].clone()],
            )
        })
    }) else {
        return;
    };
    let Some(dim) = g.player(slot).map(|p| p.dim) else { return };
    if !smithing::is_smithing_table_state(g.dim_world(dim).get_block(smith_pos.x, smith_pos.y, smith_pos.z)) {
        close_open(g, slot, &mut st, true);
        return;
    }
    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut win = load(&p.inv, Lay::Smithing, &container);
    win[3] = smithing::compute_result(&win[0], &win[1], &win[2]);

    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();

    let mut took = false;
    let is_result_click = sslot == 3 && matches!(mode, 0 | 1 | 2 | 4);
    if is_result_click {
        drag = Drag::default();
        if !win[3].is_empty() {
            let res_item = win[3].clone();
            match mode {
                0 if button == 0 || button == 1 => {
                    let fits = cursor.is_empty()
                        || (cursor.same_kind(&res_item) && cursor.count + res_item.count <= res_item.effective_max_stack());
                    if fits {
                        if cursor.is_empty() {
                            cursor = res_item;
                        } else {
                            cursor.count += res_item.count;
                        }
                        took = true;
                    }
                }
                1 if button == 0 || button == 1 => {
                    let mut moving = res_item.clone();
                    if mv(Lay::Smithing, &mut win, &mut moving, 4, 40, true) {
                        if !moving.is_empty() {
                            fx.throw.push(moving);
                        }
                        took = true;
                    }
                }
                2 => {
                    let dst = match button {
                        0..=8 => Lay::Smithing.from_inv(36 + button as usize),
                        40 => Some(Lay::Smithing.offhand()),
                        _ => None,
                    };
                    if let Some(d) = dst.filter(|&d| win[d].is_empty()) {
                        win[d] = res_item;
                        took = true;
                    }
                }
                4 if cursor.is_empty() && (button == 0 || button == 1) => {
                    fx.throw.push(res_item);
                    took = true;
                }
                _ => {}
            }
            if took {
                for i in 0..3 {
                    if !win[i].is_empty() {
                        win[i].count -= 1;
                        norm(&mut win[i]);
                    }
                }
                win[3] = smithing::compute_result(&win[0], &win[1], &win[2]);
            }
        }
    } else {
        apply_click(Lay::Smithing, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
        win[3] = smithing::compute_result(&win[0], &win[1], &win[2]);
    }

    let recipe_error = i32::from(smithing::has_recipe_error(&win[0], &win[1], &win[2], &win[3]));
    store_inv(&mut p.inv, Lay::Smithing, &win);
    p.inv.cursor = cursor;
    let after = container_of(Lay::Smithing, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }
    let visible = load(&p.inv, Lay::Smithing, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    if !quick_craft_pending {
        if let Some(o) = st.open.get_mut(&slot) {
            sync_window_click(p, o, window, Lay::Smithing, client_state, cur_state, sslot, &before_win, &visible, &before_cursor, pred);
            p.send(data_pk(window, 0, recipe_error));
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
        o.grid[1] = after.get(1).cloned().unwrap_or(Stack::EMPTY);
        o.grid[2] = after.get(2).cloned().unwrap_or(Stack::EMPTY);
        o.grid[3] = after.get(3).cloned().unwrap_or(Stack::EMPTY);
    }
    drop(st);

    if took {
        let cp = ChunkPos::new(smith_pos.x >> 4, smith_pos.z >> 4);
        let ev = out::frame(out::level_event(smithing::SOUND_SMITHING_TABLE_USED, smith_pos, 0));
        g.send_chunk_viewers_dim(dim, cp, &ev);
    }
    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);
    for s in throws {
        entity::drop_from_player(g, slot, s, true);
    }
}
/// `ServerboundContainerButtonClickPacket` for `LoomMenu.clickMenuButton`.
pub fn click_loom_button(g: &mut Game, slot: usize, window: i32, button_id: i32) -> bool {
    let mut st = lock_state();
    let Some(o) = st.open.get_mut(&slot) else { return false };
    if o.lay != Lay::Loom || o.window != window {
        return false;
    }
    let banner = o.grid[0].clone();
    let dye = o.grid[1].clone();
    let Some(result) = o.loom.click_button(button_id, &banner, &dye) else {
        return true;
    };
    o.grid[3] = result;
    o.state_id = bump(o.state_id);
    let sel = o.loom.selected;
    let state_id = o.state_id;
    let res_clone = o.grid[3].clone();
    drop(st);
    if let Some(p) = g.player(slot) {
        p.send(data_pk(window, 0, sel));
        p.send(out::container_slot(window, state_id, 3, &res_clone));
    }
    true
}

/// Vanilla `LoomMenu` click handler.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn click_loom(
    g: &mut Game,
    slot: usize,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    button: i32,
    mode: i32,
    creative: bool,
    pred: &ClientPred,
    mut st: MutexGuard<'static, State>,
) {
    let Some((loom_pos, window, container, mut loom_state, last_sound)) = st.open.get(&slot).and_then(|o| {
        (o.lay == Lay::Loom).then(|| {
            (
                o.pos,
                o.window,
                vec![o.grid[0].clone(), o.grid[1].clone(), o.grid[2].clone(), o.grid[3].clone()],
                o.loom.clone(),
                o.last_sound_tick,
            )
        })
    }) else {
        return;
    };
    let Some(dim) = g.player(slot).map(|p| p.dim) else { return };
    if !loom::is_loom_state(g.dim_world(dim).get_block(loom_pos.x, loom_pos.y, loom_pos.z)) {
        close_open(g, slot, &mut st, true);
        return;
    }
    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut win = load(&p.inv, Lay::Loom, &container);

    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();

    let mut took = false;
    let is_result_click = sslot == 3 && matches!(mode, 0 | 1 | 2 | 4);
    if is_result_click {
        drag = Drag::default();
        if !win[3].is_empty() {
            let res_item = win[3].clone();
            match mode {
                0 if button == 0 || button == 1 => {
                    let fits = cursor.is_empty()
                        || (cursor.same_kind(&res_item) && cursor.count + res_item.count <= res_item.effective_max_stack());
                    if fits {
                        if cursor.is_empty() {
                            cursor = res_item;
                        } else {
                            cursor.count += res_item.count;
                        }
                        took = true;
                    }
                }
                1 if button == 0 || button == 1 => {
                    let mut moving = res_item.clone();
                    if mv(Lay::Loom, &mut win, &mut moving, 4, 40, true) {
                        if !moving.is_empty() {
                            fx.throw.push(moving);
                        }
                        took = true;
                    }
                }
                2 => {
                    let dst = match button {
                        0..=8 => Lay::Loom.from_inv(36 + button as usize),
                        40 => Some(Lay::Loom.offhand()),
                        _ => None,
                    };
                    if let Some(d) = dst.filter(|&d| win[d].is_empty()) {
                        win[d] = res_item;
                        took = true;
                    }
                }
                4 if cursor.is_empty() && (button == 0 || button == 1) => {
                    fx.throw.push(res_item);
                    took = true;
                }
                _ => {}
            }
            if took {
                // `LoomMenu.resultSlot.onTake`: remove 1 banner and 1 dye; pattern is preserved.
                for i in 0..2 {
                    if !win[i].is_empty() {
                        win[i].count -= 1;
                        norm(&mut win[i]);
                    }
                }
                if win[0].is_empty() || win[1].is_empty() {
                    loom_state.selected = -1;
                }
                win[3] = loom_state.slots_changed(&win[0], &win[1], &win[2]);
            }
        }
    } else {
        apply_click(Lay::Loom, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
        win[3] = loom_state.slots_changed(&win[0], &win[1], &win[2]);
    }

    let sel = loom_state.selected;
    store_inv(&mut p.inv, Lay::Loom, &win);
    p.inv.cursor = cursor;
    let after = container_of(Lay::Loom, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }
    let visible = load(&p.inv, Lay::Loom, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    if !quick_craft_pending {
        if let Some(o) = st.open.get_mut(&slot) {
            sync_window_click(p, o, window, Lay::Loom, client_state, cur_state, sslot, &before_win, &visible, &before_cursor, pred);
            p.send(data_pk(window, 0, sel));
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    let play_sound = took && last_sound != g.tick;
    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
        o.grid[1] = after.get(1).cloned().unwrap_or(Stack::EMPTY);
        o.grid[2] = after.get(2).cloned().unwrap_or(Stack::EMPTY);
        o.grid[3] = after.get(3).cloned().unwrap_or(Stack::EMPTY);
        o.loom = loom_state;
        if play_sound {
            o.last_sound_tick = g.tick;
        }
    }
    drop(st);

    if play_sound {
        super::track::sound_near_dim(
            g,
            dim,
            "minecraft:ui.loom.take_result",
            4,
            [loom_pos.x as f64 + 0.5, loom_pos.y as f64 + 0.5, loom_pos.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
    }
    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);
    for s in throws {
        entity::drop_from_player(g, slot, s, true);
    }
}

/// Vanilla `CartographyTableMenu` click handler.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn click_cartography(
    g: &mut Game,
    slot: usize,
    client_state: i32,
    cur_state: i32,
    sslot: i32,
    button: i32,
    mode: i32,
    creative: bool,
    pred: &ClientPred,
    mut st: MutexGuard<'static, State>,
) {
    let Some((table_pos, window, container, last_sound)) = st.open.get(&slot).and_then(|o| {
        (o.lay == Lay::Cartography).then(|| {
            (
                o.pos,
                o.window,
                vec![o.grid[0].clone(), o.grid[1].clone(), o.grid[2].clone()],
                o.last_sound_tick,
            )
        })
    }) else {
        return;
    };
    let Some(dim) = g.player(slot).map(|p| p.dim) else { return };
    if !cartography::is_cartography_table_state(g.dim_world(dim).get_block(table_pos.x, table_pos.y, table_pos.z)) {
        close_open(g, slot, &mut st, true);
        return;
    }
    let mut drag = st.drags.remove(&slot).unwrap_or_default();
    let mut fx = Fx::default();
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
    let mut win = load(&p.inv, Lay::Cartography, &container);
    win[2] = cartography::compute_result(&win[0], &win[1], &g.maps);

    let before_win = win.clone();
    let before_cursor = p.inv.cursor.clone();
    let mut cursor = p.inv.cursor.clone();

    let mut took = false;
    let is_result_click = sslot == 2 && matches!(mode, 0 | 1 | 2 | 4);
    if is_result_click {
        drag = Drag::default();
        if !win[2].is_empty() {
            let mut res_item = win[2].clone();
            match mode {
                0 if button == 0 || button == 1 => {
                    let fits = cursor.is_empty()
                        || (res_item.component_nbt(crate::components::ids().map_post_processing).is_none()
                            && cursor.same_kind(&res_item)
                            && cursor.count + res_item.count <= res_item.effective_max_stack());
                    if fits {
                        cartography::on_crafted_post_process(&mut res_item, &mut g.maps);
                        if cursor.is_empty() {
                            cursor = res_item;
                        } else {
                            cursor.count += res_item.count;
                        }
                        took = true;
                    }
                }
                1 if button == 0 || button == 1 => {
                    let mut preview = res_item.clone();
                    let mut test_win = win.clone();
                    if mv(Lay::Cartography, &mut test_win, &mut preview, 3, 39, true) {
                        cartography::on_crafted_post_process(&mut res_item, &mut g.maps);
                        let mut moving = res_item;
                        if mv(Lay::Cartography, &mut win, &mut moving, 3, 39, true) {
                            if !moving.is_empty() {
                                fx.throw.push(moving);
                            }
                            took = true;
                        }
                    }
                }
                2 => {
                    let dst = match button {
                        0..=8 => Lay::Cartography.from_inv(36 + button as usize),
                        40 => Some(Lay::Cartography.offhand()),
                        _ => None,
                    };
                    if let Some(d) = dst.filter(|&d| win[d].is_empty()) {
                        cartography::on_crafted_post_process(&mut res_item, &mut g.maps);
                        win[d] = res_item;
                        took = true;
                    }
                }
                4 if cursor.is_empty() && (button == 0 || button == 1) => {
                    cartography::on_crafted_post_process(&mut res_item, &mut g.maps);
                    fx.throw.push(res_item);
                    took = true;
                }
                _ => {}
            }
            if took {
                for i in 0..2 {
                    if !win[i].is_empty() {
                        win[i].count -= 1;
                        norm(&mut win[i]);
                    }
                }
                win[2] = cartography::compute_result(&win[0], &win[1], &g.maps);
            }
        }
    } else {
        apply_click(Lay::Cartography, &mut win, &mut cursor, &mut drag, sslot, button, mode, creative, &mut fx);
        win[2] = cartography::compute_result(&win[0], &win[1], &g.maps);
    }

    store_inv(&mut p.inv, Lay::Cartography, &win);
    p.inv.cursor = cursor;
    let after = container_of(Lay::Cartography, &win);
    let mut throws = std::mem::take(&mut fx.throw);
    for s in fx.give {
        let left = p.inv.add(s.clone());
        if left > 0 {
            throws.push(s.with_count(left));
        }
    }
    let visible = load(&p.inv, Lay::Cartography, &after);
    let quick_craft_pending = mode == 5 && (button & 3) != 2;
    if !quick_craft_pending {
        if let Some(o) = st.open.get_mut(&slot) {
            sync_window_click(p, o, window, Lay::Cartography, client_state, cur_state, sslot, &before_win, &visible, &before_cursor, pred);
        }
    }
    if drag.status != 0 {
        st.drags.insert(slot, drag);
    }
    let play_sound = took && last_sound != g.tick;
    if let Some(o) = st.open.get_mut(&slot) {
        o.grid[0] = after.first().cloned().unwrap_or(Stack::EMPTY);
        o.grid[1] = after.get(1).cloned().unwrap_or(Stack::EMPTY);
        o.grid[2] = after.get(2).cloned().unwrap_or(Stack::EMPTY);
        if play_sound {
            o.last_sound_tick = g.tick;
        }
    }
    drop(st);

    if play_sound {
        super::track::sound_near_dim(
            g,
            dim,
            "minecraft:ui.cartography_table.take_result",
            4,
            [table_pos.x as f64 + 0.5, table_pos.y as f64 + 0.5, table_pos.z as f64 + 0.5],
            1.0,
            1.0,
            None,
        );
    }
    super::track::equipment_changed(g, slot);
    g.check_inventory_advancements(slot);
    for s in throws {
        entity::drop_from_player(g, slot, s, true);
    }
}

// ------------------------------------------------------------------ tests

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: &str) -> u32 {
        items::id(n).unwrap_or_else(|| panic!("no item {n}"))
    }

    fn st(n: &str, c: i32) -> Stack {
        Stack::new(id(n), c)
    }

    fn init() {
        rine_data::init();
    }

    fn inv() -> Vec<Stack> {
        vec![Stack::EMPTY; 46]
    }

    fn run(win: &mut [Stack], cursor: &mut Stack, slot: i32, button: i32, mode: i32) -> Fx {
        let mut fx = Fx::default();
        let mut drag = Drag::default();
        apply_click(Lay::Inv, win, cursor, &mut drag, slot, button, mode, false, &mut fx);
        fx
    }

    #[test]
    fn four_planks_make_crafting_table() {
        init();
        let p = st("minecraft:oak_planks", 1);
        let r = craft_result(2, &[p.clone(), p.clone(), p.clone(), p]);
        assert_eq!(r.item, id("minecraft:crafting_table"));
        assert_eq!(r.count, 1);
    }

    #[test]
    fn one_log_makes_four_planks() {
        init();
        let r = craft_result(2, &[st("minecraft:oak_log", 1), Stack::EMPTY, Stack::EMPTY, Stack::EMPTY]);
        assert_eq!(r.item, id("minecraft:oak_planks"));
        assert_eq!(r.count, 4);
    }

    #[test]
    fn two_planks_vertical_make_sticks() {
        init();
        let p = st("minecraft:oak_planks", 1);
        let r = craft_result(2, &[p.clone(), Stack::EMPTY, p, Stack::EMPTY]);
        assert_eq!(r.item, id("minecraft:stick"));
        assert_eq!(r.count, 4);
    }

    #[test]
    fn wooden_pickaxe_in_3x3() {
        init();
        let p = st("minecraft:oak_planks", 1);
        let s = st("minecraft:stick", 1);
        let grid = [p.clone(), p.clone(), p, Stack::EMPTY, s.clone(), Stack::EMPTY, Stack::EMPTY, s, Stack::EMPTY];
        let r = craft_result(3, &grid);
        assert_eq!(r.item, id("minecraft:wooden_pickaxe"));
        assert_eq!(r.count, 1);
    }

    #[test]
    fn asymmetric_recipe_matches_mirrored() {
        init();
        // Wooden axe: "##", "#|", " |" (stick column on the right of the head).
        // Its mirror image must match as well.
        let p = || st("minecraft:oak_planks", 1);
        let s = || st("minecraft:stick", 1);
        let normal = [p(), p(), Stack::EMPTY, p(), s(), Stack::EMPTY, Stack::EMPTY, s(), Stack::EMPTY];
        let mirrored = [Stack::EMPTY, p(), p(), Stack::EMPTY, s(), p(), Stack::EMPTY, s(), Stack::EMPTY];
        assert_eq!(craft_result(3, &normal).item, id("minecraft:wooden_axe"));
        assert_eq!(craft_result(3, &mirrored).item, id("minecraft:wooden_axe"));
    }

    #[test]
    fn furnace_smelts_raw_iron() {
        init();
        let s = smelt_for(Fk::Furnace, id("minecraft:raw_iron")).expect("raw_iron smelting");
        assert_eq!(s.result.item, id("minecraft:iron_ingot"));
        assert_eq!(s.time, 200);
    }

    #[test]
    fn stonecutter_craft_and_shift_craft() {
        init();
        let stone = id("minecraft:stone");
        let slab = id("minecraft:stone_slab");
        let recipes = crate::stonecutter::recipes_for(stone);
        let slab_idx = recipes.iter().position(|r| r.item == slab && r.count == 2).expect("stone -> 2x stone_slab");
        let lay = Lay::Stonecutter(slab_idx as i32);
        let mut win = vec![Stack::EMPTY; lay.work_len()];
        win[0] = Stack::new(stone, 5);
        refresh(lay, &mut win);
        assert_eq!(win[1], Stack::new(slab, 2));

        // Normal pickup crafts 1 stone -> 2 stone_slabs on cursor
        let mut cur = Stack::EMPTY;
        let mut drag = Drag::default();
        let mut fx = Fx::default();
        apply_click(lay, &mut win, &mut cur, &mut drag, 1, 0, 0, false, &mut fx);
        assert_eq!(cur, Stack::new(slab, 2));
        assert_eq!(win[0], Stack::new(stone, 4));
        assert_eq!(win[1], Stack::new(slab, 2));

        // Shift-click crafts remaining 4 stone -> 8 stone_slabs into inventory
        apply_click(lay, &mut win, &mut cur, &mut drag, 1, 0, 1, false, &mut fx);
        assert!(win[0].is_empty());
        assert!(win[1].is_empty());
        let total_slabs: i32 = win[2..38].iter().filter(|s| s.item == slab).map(|s| s.count).sum();
        assert_eq!(total_slabs, 8);
    }

    #[test]
    fn left_click_places_then_merges_then_swaps() {
        init();
        let stone = id("minecraft:stone");
        let dirt = id("minecraft:dirt");
        let mut win = inv();
        let mut cur = Stack::new(stone, 5);
        run(&mut win, &mut cur, 9, 0, 0);
        assert_eq!(win[9], Stack::new(stone, 5));
        assert!(cur.is_empty());

        let mut cur = Stack::new(stone, 10);
        run(&mut win, &mut cur, 9, 0, 0);
        assert_eq!(win[9], Stack::new(stone, 15));
        assert!(cur.is_empty());

        let mut cur = Stack::new(dirt, 3);
        win[9] = Stack::new(stone, 2);
        run(&mut win, &mut cur, 9, 0, 0);
        assert_eq!(win[9], Stack::new(dirt, 3));
        assert_eq!(cur, Stack::new(stone, 2));
    }

    #[test]
    fn right_click_places_one_and_splits_half() {
        init();
        let stone = id("minecraft:stone");
        let mut win = inv();
        let mut cur = Stack::new(stone, 5);
        run(&mut win, &mut cur, 10, 1, 0);
        assert_eq!(win[10], Stack::new(stone, 1));
        assert_eq!(cur, Stack::new(stone, 4));

        let mut win = inv();
        win[10] = Stack::new(stone, 5);
        let mut cur = Stack::EMPTY;
        run(&mut win, &mut cur, 10, 1, 0);
        assert_eq!(cur, Stack::new(stone, 3));
        assert_eq!(win[10], Stack::new(stone, 2));
    }

    #[test]
    fn shift_click_hotbar_moves_to_main() {
        init();
        let stone = id("minecraft:stone");
        let mut win = inv();
        win[36] = Stack::new(stone, 10);
        let mut cur = Stack::EMPTY;
        run(&mut win, &mut cur, 36, 0, 1);
        assert_eq!(win[9], Stack::new(stone, 10));
        assert!(win[36].is_empty());
    }

    #[test]
    fn shift_click_helmet_goes_to_head_slot() {
        init();
        let helmet = id("minecraft:iron_helmet");
        let mut win = inv();
        win[9] = Stack::new(helmet, 1);
        let mut cur = Stack::EMPTY;
        run(&mut win, &mut cur, 9, 0, 1);
        assert_eq!(win[5], Stack::new(helmet, 1));
        assert!(win[9].is_empty());
    }

    #[test]
    fn drag_split_evenly_with_left_drag() {
        init();
        let stone = id("minecraft:stone");
        let mut win = inv();
        let mut cur = Stack::new(stone, 6);
        let mut drag = Drag::default();
        let mut fx = Fx::default();
        // start (type 0 left, header 0), add 9, add 10, end (header 2)
        for (slot, button) in [(-999, 0), (9, 1), (10, 1), (-999, 2)] {
            apply_click(Lay::Inv, &mut win, &mut cur, &mut drag, slot, button, 5, false, &mut fx);
        }
        assert_eq!(win[9], Stack::new(stone, 3));
        assert_eq!(win[10], Stack::new(stone, 3));
        assert!(cur.is_empty());
        assert_eq!(drag.status, 0);
    }

    #[test]
    fn shift_click_result_crafts_table_and_consumes_grid() {
        init();
        let p = st("minecraft:oak_planks", 1);
        let mut win = inv();
        for i in 1..5 {
            win[i] = p.clone();
        }
        refresh(Lay::Inv, &mut win);
        assert_eq!(win[0].item, id("minecraft:crafting_table"));
        let mut cur = Stack::EMPTY;
        run(&mut win, &mut cur, 0, 0, 1);
        assert!(win[1..5].iter().all(|s| s.is_empty()));
        assert!(win[0].is_empty());
        let table: i32 = win[9..45].iter().filter(|s| s.item == id("minecraft:crafting_table")).map(|s| s.count).sum();
        assert_eq!(table, 1);
    }

    #[test]
    fn furnace_fuel_times() {
        init();
        assert_eq!(fuel_time(id("minecraft:coal")), 1600);
        assert_eq!(fuel_time(id("minecraft:lava_bucket")), 20000);
        assert_eq!(fuel_time(id("minecraft:stone")), 0);
    }

    #[test]
    fn container_lut_and_signal_pair_parity() {
        init();
        let d = rine_data::get();
        let lut = container_lut();
        let furnace = d.blocks.default_state("minecraft:furnace");
        let furnace_lit = d.blocks.with_prop(furnace, "lit", "true").unwrap();
        assert_eq!(furnace_kind(furnace), Some(Fk::Furnace));
        assert!(!lut.furnace_lit[furnace as usize]);
        assert!(lut.furnace_lit[furnace_lit as usize]);
        assert_eq!(lut.furnace_toggle_lit[furnace as usize], furnace_lit);
        assert_eq!(lut.furnace_toggle_lit[furnace_lit as usize], furnace);
        assert!(is_shulker_box(id("minecraft:shulker_box")));
        assert!(is_shulker_box(id("minecraft:red_shulker_box")));
        assert!(!is_shulker_box(id("minecraft:stone")));

        let mut a = vec![Stack::EMPTY; 27];
        let mut b = vec![Stack::EMPTY; 27];
        a[0] = Stack::new(id("minecraft:stone"), 64);
        b[3] = Stack::new(id("minecraft:ender_pearl"), 8);
        let mut combined = a.clone();
        combined.extend_from_slice(&b);
        assert_eq!(signal_of_pair(&a, &b), signal_of(&combined));
    }

    #[test]
    fn crafter_menu_preview_non_interactive_result_and_disabled_slot() {
        init();
        let planks = id("minecraft:oak_planks");
        let chest = id("minecraft:chest");
        // Disable center slot 4 (mask = 1 << 4), fill outer 8 slots with planks -> chest preview in slot 45.
        let lay = Lay::Crafter(1 << 4);
        let mut grid = vec![Stack::new(planks, 1); 9];
        grid[4] = Stack::EMPTY;
        let mut inv = Inventory::default();
        inv.slots[36] = Stack::new(planks, 4);
        let mut win = load(&inv, lay, &grid);
        assert_eq!(win[45].item, chest, "slot 45 must preview chest");

        // Slot 45 is NonInteractiveResultSlot: click, shift-click, swap, throw, pickup_all must all do nothing.
        let mut cur = Stack::EMPTY;
        let mut drag = Drag::default();
        let mut fx = Fx::default();
        apply_click(lay, &mut win, &mut cur, &mut drag, 45, 0, 0, false, &mut fx);
        assert!(cur.is_empty());
        assert_eq!(win[45].item, chest);
        apply_click(lay, &mut win, &mut cur, &mut drag, 45, 0, 1, false, &mut fx);
        assert!(win[9..45].iter().all(|s| s.item != chest));
        apply_click(lay, &mut win, &mut cur, &mut drag, 45, 0, 2, false, &mut fx);
        assert!(win[36].item != chest);
        apply_click(lay, &mut win, &mut cur, &mut drag, 45, 0, 4, false, &mut fx);
        assert!(fx.throw.is_empty());
        cur = Stack::new(chest, 1);
        apply_click(lay, &mut win, &mut cur, &mut drag, 10, 0, 6, false, &mut fx);
        assert_eq!(cur.count, 1, "pickup_all must never take from NonInteractiveResultSlot 45");

        // Disabled slot 4 must reject placement from cursor.
        cur = Stack::new(planks, 1);
        apply_click(lay, &mut win, &mut cur, &mut drag, 4, 0, 0, false, &mut fx);
        assert!(win[4].is_empty());
        assert_eq!(cur.count, 1);
    }

    #[ignore]
    #[test]
    fn bench_furnace_tick_500() {
        init();
        let dir = std::env::temp_dir().join(format!("rine-furn-bench-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let cfg = crate::config::Config {
            world_dir: dir.to_string_lossy().into_owned(),
            plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
            ..crate::config::Config::default()
        };
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
        let shared = std::sync::Arc::new(crate::net::Shared {
            config: cfg,
            online: std::sync::atomic::AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        let mut g = Game::new(shared, new_rx, wake_rx, std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)));
        for cx in 0..4 {
            for cz in 0..4 {
                g.world.request(ChunkPos::new(cx, cz));
            }
        }
        while g.world.chunks.len() < 16 {
            let t = g.tick;
            g.world.collect_loaded(t);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let fstate = rine_data::get().blocks.default_state("minecraft:furnace");
        let iron = id("minecraft:raw_iron");
        let coal = id("minecraft:coal");
        let mut st = State::default();
        for i in 0..500 {
            let p = BlockPos::new((i % 64) as i32, 64 + ((i / 64) as i32) * 2, ((i / 8) % 64) as i32);
            g.world.set_block(p, fstate);
            let mut f = Furnace::new(Fk::Furnace);
            f.items[0] = Stack::new(iron, 64);
            f.items[1] = Stack::new(coal, 64);
            st.furnaces.insert((DimensionId::Overworld, p), f);
        }
        let t0 = std::time::Instant::now();
        for _ in 0..200 {
            furnace_tick(&mut g, &mut st);
        }
        let dt = t0.elapsed();
        println!("furnace_tick 500 x 200 ticks: {dt:?} (active={})", st.furnaces.len());
    }
}

/// Ender chest contents of a player (27 slots).
pub fn ender_items(uuid: Uuid) -> Vec<Stack> {
    lock_state().ender.get(&uuid).cloned().unwrap_or_else(|| vec![Stack::EMPTY; 27])
}

pub fn set_ender(uuid: Uuid, items: Vec<Stack>) {
    lock_state().ender.insert(uuid, items);
}

/// Returns a copy of an entity container/mount inventory (`chest_minecart`, `hopper_minecart`,
/// `chest_boat`, `copper_golem`, `horse`/`donkey`/`mule`/`llama`/`nautilus`/`happy_ghast`).
pub fn entity_store_items(eid: i32, default_len: usize) -> Vec<Stack> {
    lock_state()
        .entity_stores
        .get(&eid)
        .cloned()
        .unwrap_or_else(|| vec![Stack::EMPTY; default_len])
}

/// Vanilla 26.3 Copper Golem `TransportItemsBetweenContainers`:
/// finds nearest copper chest and regular chest within 16 blocks and runs `sort_item_between_chests`.
pub fn copper_golem_sort_near(
    world: &mut super::world::World,
    entities: &mut entity::Entities,
    eid: i32,
    dim: rine_world::DimensionId,
    pos: [f64; 3],
) -> bool {
    let st = lock_state();
    let blocks = &rine_data::get().blocks;
    let mut copper_dp: Option<(DimPos, f64)> = None;
    let mut target_dp: Option<(DimPos, f64)> = None;
    for &dp in st.chests.keys() {
        if dp.0 != dim {
            continue;
        }
        let dx = (dp.1.x as f64 + 0.5) - pos[0];
        let dy = (dp.1.y as f64 + 0.5) - pos[1];
        let dz = (dp.1.z as f64 + 0.5) - pos[2];
        let d2 = dx * dx + dy * dy + dz * dz;
        if d2 > 256.0 {
            continue;
        }
        let bst = world.get_block(dp.1.x, dp.1.y, dp.1.z);
        if bst == 0 {
            continue;
        }
        let bname = blocks.block_of(bst).name.as_str();
        if bname.contains("copper_chest") {
            if copper_dp.is_none_or(|(_, bd)| d2 < bd) {
                copper_dp = Some((dp, d2));
            }
        } else if matches!(bname, "minecraft:chest" | "minecraft:trapped_chest" | "minecraft:barrel") {
            if target_dp.is_none_or(|(_, bd)| d2 < bd) {
                target_dp = Some((dp, d2));
            }
        }
    }
    let (Some((cdp, _)), Some((tdp, _))) = (copper_dp, target_dp) else { return false };
    let mut c_items = st.chests.get(&cdp).cloned().unwrap_or_default();
    let mut t_items = st.chests.get(&tdp).cloned().unwrap_or_default();
    drop(st);
    let moved = entities.slot_of(eid).is_some_and(|si| match &mut entities.list[si].kind {
        entity::Kind::Mob(m) => m.behavior.copper_golem_sort_chests(&mut c_items, &mut t_items),
        _ => false,
    });
    if moved {
        let mut st = lock_state();
        st.chests.insert(cdp, c_items);
        st.chests.insert(tdp, t_items);
        st.dirty.insert(cdp);
        st.dirty.insert(tdp);
        drop(st);
        super::redstone::container_changed(world, cdp.1);
        super::redstone::container_changed(world, tdp.1);
    }
    moved
}

/// Replaces an entity container/mount inventory (e.g. on entity load from chunk NBT).
pub fn set_entity_store_items(eid: i32, items: Vec<Stack>) {
    lock_state().entity_stores.insert(eid, items);
}

/// Removes and returns an entity's stored items (e.g. when a chest_minecart/chest_boat/mount dies).
/// Closes any open screens viewing entity `eid` and removes + returns its stored items.
pub fn close_and_remove_entity_store(g: &mut Game, eid: i32) -> Vec<Stack> {
    let mut st = lock_state();
    let viewers: Vec<usize> = st
        .open
        .iter()
        .filter_map(|(&pslot, o)| (o.src == Src::Entity(eid)).then_some(pslot))
        .collect();
    for pslot in viewers {
        close_open(g, pslot, &mut st, true);
    }
    st.entity_stores.remove(&eid).unwrap_or_default()
}

/// Opens a mount inventory (`HorseInventoryMenu` / `NautilusInventoryMenu` / `C_MOUNT_SCREEN_OPEN`,
/// packet ID 37) for `mount_eid`.
pub fn open_mount_inventory(
    g: &mut Game,
    slot: usize,
    mount_eid: i32,
    columns: u8,
    kind: MountInvKind,
) -> Option<i32> {
    let Some((eid, dim, ppos)) = g
        .players
        .get(slot)
        .and_then(|p| p.as_ref())
        .map(|p| (p.eid, p.dim, p.pos))
    else {
        return None;
    };
    let n = 2 + (columns as usize) * 3;
    let mut st = lock_state();
    sweep(&mut st, g);
    if st.open.contains_key(&slot) {
        close_open(g, slot, &mut st, false);
    }
    st.next_window = st.next_window % 100 + 1;
    let window = st.next_window;
    let lay = Lay::Mount { columns, kind };
    let src = Src::Entity(mount_eid);
    st.entity_stores
        .entry(mount_eid)
        .or_insert_with(|| vec![Stack::EMPTY; n]);
    let pos = BlockPos::new(ppos[0].floor() as i32, ppos[1].floor() as i32, ppos[2].floor() as i32);
    let mut o = Open {
        eid,
        window,
        state_id: 0,
        lay,
        dim,
        pos,
        src,
        grid: [Stack::EMPTY; 9],
        anvil: AnvilState::default(),
        enchant: EnchantingState::default(),
        loom: LoomState::default(),
        last_sound_tick: u64::MAX,
    };
    let container = container_items(&st, lay, src, &o.grid);
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else {
        return None;
    };
    p.send(packet(rine_protocol::ids::play::C_MOUNT_SCREEN_OPEN, |b| {
        b.w_varint(window);
        b.w_varint(columns as i32);
        b.w_i32(mount_eid);
    }));
    let win = load(&p.inv, lay, &container);
    o.state_id = bump(0);
    for pk in out::container_content_packets(window, o.state_id, &win[..lay.size()], &p.inv.cursor) {
        p.send(pk);
    }
    st.open.insert(slot, o);
    Some(window)
}

/// Opens a container menu backed by an entity (`chest_minecart` / `chest_boat` = 27 slots,
/// `hopper_minecart` = 5 slots, `copper_golem` = 9 slots).
pub fn open_entity_container(
    g: &mut Game,
    slot: usize,
    entity_eid: i32,
    size: u8,
    title: rine_protocol::text::Text,
) -> Option<i32> {
    let menu = match size {
        5 => "minecraft:hopper",
        9 => "minecraft:generic_9x1",
        18 => "minecraft:generic_9x2",
        27 => "minecraft:generic_9x3",
        36 => "minecraft:generic_9x4",
        45 => "minecraft:generic_9x5",
        54 => "minecraft:generic_9x6",
        _ => return None,
    };
    let Some((eid, dim, ppos)) = g
        .players
        .get(slot)
        .and_then(|p| p.as_ref())
        .map(|p| (p.eid, p.dim, p.pos))
    else {
        return None;
    };
    let mut st = lock_state();
    sweep(&mut st, g);
    if st.open.contains_key(&slot) {
        close_open(g, slot, &mut st, false);
    }
    st.next_window = st.next_window % 100 + 1;
    let window = st.next_window;
    let lay = Lay::Store { n: size, shulker: false };
    let src = Src::Entity(entity_eid);
    st.entity_stores
        .entry(entity_eid)
        .or_insert_with(|| vec![Stack::EMPTY; size as usize]);
    let menu_id = rine_data::get().registries.id("minecraft:menu", menu).unwrap_or(0) as i32;
    let pos = BlockPos::new(ppos[0].floor() as i32, ppos[1].floor() as i32, ppos[2].floor() as i32);
    let mut o = Open {
        eid,
        window,
        state_id: 0,
        lay,
        dim,
        pos,
        src,
        grid: [Stack::EMPTY; 9],
        anvil: AnvilState::default(),
        enchant: EnchantingState::default(),
        loom: LoomState::default(),
        last_sound_tick: u64::MAX,
    };
    let container = container_items(&st, lay, src, &o.grid);
    let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else {
        return None;
    };
    p.send(packet(C_OPEN_SCREEN, |b| {
        b.w_varint(window);
        b.w_varint(menu_id);
        out::write_text(b, &title);
    }));
    let win = load(&p.inv, lay, &container);
    o.state_id = bump(0);
    for pk in out::container_content_packets(window, o.state_id, &win[..lay.size()], &p.inv.cursor) {
        p.send(pk);
    }
    st.open.insert(slot, o);
    Some(window)
}

fn run_place_recipe_stacks(
    display_id: u32,
    grid_w: usize,
    grid_h: usize,
    use_max_items: bool,
    inv_slice: &mut [Stack],
    grid_slice: &mut [Stack],
) -> bool {
    let mut inv_tpl: Vec<crate::components::ItemTemplate> =
        inv_slice.iter().map(super::loot::stack_to_template).collect();
    let mut grid_tpl: Vec<crate::components::ItemTemplate> =
        grid_slice.iter().map(super::loot::stack_to_template).collect();
    if !crate::components::recipe_book::place_recipe_into_grid(
        display_id,
        grid_w,
        grid_h,
        use_max_items,
        &mut inv_tpl,
        &mut grid_tpl,
    ) {
        return false;
    }
    for (dst, src) in inv_slice.iter_mut().zip(inv_tpl) {
        *dst = super::loot::template_to_stack(src);
    }
    for (dst, src) in grid_slice.iter_mut().zip(grid_tpl) {
        *dst = super::loot::template_to_stack(src);
    }
    true
}

fn map_extend_allowed(stack: &Stack, maps: &cartography::MapStorage) -> bool {
    let c = crate::components::ids();
    if stack.component_nbt(c.map_post_processing) != Some(&rine_protocol::nbt::Tag::Int(cartography::MAP_POST_SCALE)) {
        return true;
    }
    let Some(id) = cartography::map_id_of(stack) else {
        return false;
    };
    maps.get(id).is_some_and(|d| !d.locked && d.scale < cartography::MAX_MAP_SCALE)
}

fn post_process_crafted_maps(
    lay: Lay,
    win: &mut [Stack],
    cursor: &mut Stack,
    fx: &mut Fx,
    maps: &mut cartography::MapStorage,
) {
    let c = crate::components::ids();
    let has_pp = |s: &Stack| !s.is_empty() && s.component_nbt(c.map_post_processing).is_some();
    if has_pp(cursor) {
        cartography::on_crafted_post_process(cursor, maps);
    }
    for s in &mut fx.throw {
        if has_pp(s) {
            cartography::on_crafted_post_process(s, maps);
        }
    }
    for s in &mut fx.give {
        if has_pp(s) {
            cartography::on_crafted_post_process(s, maps);
        }
    }
    let inv_range = match lay {
        Lay::Table => 10..46,
        Lay::Inv => 9..45,
        _ => return,
    };
    for i in inv_range {
        if has_pp(&win[i]) {
            if win[i].count > 1 {
                let extra = win[i].count - 1;
                let base = win[i].with_count(1);
                win[i].count = 1;
                cartography::on_crafted_post_process(&mut win[i], maps);
                for _ in 0..extra {
                    let mut dup = base.clone();
                    cartography::on_crafted_post_process(&mut dup, maps);
                    fx.give.push(dup);
                }
            } else {
                cartography::on_crafted_post_process(&mut win[i], maps);
            }
        }
    }
    let off = lay.offhand();
    if off < win.len() && has_pp(&win[off]) {
        cartography::on_crafted_post_process(&mut win[off], maps);
    }
}

fn send_ghost_recipe_if_compatible(p: &mut super::player::Player, window: i32, display_id: u32, furnace: bool) {
    let cat = crate::components::recipe_book::catalog();
    let Some(entry) = cat.get(display_id) else {
        return;
    };
    let is_furnace = matches!(entry.kind(), crate::components::recipe_book::RecipeDisplayKind::Furnace { .. });
    if is_furnace == furnace {
        p.send(entry.encode_ghost_recipe_packet(window, cat.crafting_table_id()));
    }
}

/// Handles `ServerboundPlaceRecipePacket` (`S_PLACE_RECIPE`) via Vanilla `ServerPlaceRecipe`:
/// transfers 1 or max stacks of recipe ingredients from player inventory into the 2x2 inventory
/// grid (`window == 0`), 3x3 crafting table (`Lay::Table`), or Furnace input slot (`Lay::Furnace`).
/// Sends `ClientboundPlaceGhostRecipePacket` when ingredients are missing.
pub fn place_recipe(
    g: &mut Game,
    slot: usize,
    window: i32,
    display_id: u32,
    use_max_items: bool,
) -> bool {
    if window == 0 {
        let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else {
            return false;
        };
        let mut grid = [
            p.inv.slots[1].clone(),
            p.inv.slots[2].clone(),
            p.inv.slots[3].clone(),
            p.inv.slots[4].clone(),
        ];
        if !run_place_recipe_stacks(display_id, 2, 2, use_max_items, &mut p.inv.slots[9..45], &mut grid) {
            send_ghost_recipe_if_compatible(p, window, display_id, false);
            return false;
        }
        for i in 0..4 {
            p.inv.slots[1 + i] = grid[i].clone();
        }
        p.inv.slots[0] = craft_result(2, &p.inv.slots[1..5]);
        p.inv.state_id = bump(p.inv.state_id);
        let pkt = p.inventory_packet();
        p.send(pkt);
        return true;
    }

    let mut st = lock_state();
    let Some((lay, src)) = st.open.get(&slot).filter(|o| o.window == window).map(|o| (o.lay, o.src)) else {
        return false;
    };
    match lay {
        Lay::Table => {
            let mut grid = st.open.get(&slot).map(|o| o.grid.clone()).unwrap_or([Stack::EMPTY; 9]);
            let placed = {
                let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else {
                    return false;
                };
                if run_place_recipe_stacks(display_id, 3, 3, use_max_items, &mut p.inv.slots[9..45], &mut grid) {
                    true
                } else {
                    send_ghost_recipe_if_compatible(p, window, display_id, false);
                    false
                }
            };
            if !placed {
                return false;
            }
            let Some(o) = st.open.get_mut(&slot) else { return false };
            o.grid = grid;
            o.state_id = bump(o.state_id);
            let sid = o.state_id;
            let container = o.grid.to_vec();
            let (players, maps) = (&mut g.players, &g.maps);
            let Some(p) = players.get_mut(slot).and_then(|p| p.as_mut()) else {
                return false;
            };
            let mut win = load(&p.inv, Lay::Table, &container);
            win[0] = craft_result(3, &container);
            if !map_extend_allowed(&win[0], maps) {
                win[0] = Stack::EMPTY;
            }
            for pk in out::container_content_packets(window, sid, &win[..Lay::Table.size()], &p.inv.cursor) {
                p.send(pk);
            }
            true
        }
        Lay::Furnace(_) => {
            let Src::One(dp) = src else { return false };
            let mut input = [st.furnaces.get(&dp).map_or(Stack::EMPTY, |f| f.items[0].clone())];
            let placed = {
                let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else {
                    return false;
                };
                if run_place_recipe_stacks(display_id, 1, 1, use_max_items, &mut p.inv.slots[9..45], &mut input) {
                    true
                } else {
                    send_ghost_recipe_if_compatible(p, window, display_id, true);
                    false
                }
            };
            if !placed {
                return false;
            }
            if let Some(f) = st.furnaces.get_mut(&dp) {
                f.items[0] = input[0].clone();
                f.sent_items[0] = f.items[0].clone();
            }
            st.dirty.insert(dp);
            let container = container_items(&st, lay, src, &[Stack::EMPTY; 9]);
            let Some(o) = st.open.get_mut(&slot) else { return false };
            o.state_id = bump(o.state_id);
            let sid = o.state_id;
            if let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) {
                let win = load(&p.inv, lay, &container);
                for pk in out::container_content_packets(window, sid, &win[..lay.size()], &p.inv.cursor) {
                    p.send(pk);
                }
            }
            notify_viewers(g, &mut st, slot, src);
            true
        }
        _ => false,
    }
}

/// Slot contents of the container block at `pos` (`None` when it holds
/// none), for `/data`, `/item` and `/loot`.
/// `CrafterBlock.dispenseFrom` + `CrafterBlock.dispenseItem`.
pub(super) fn dispense_crafter_in(g: &mut Game, dim: DimensionId, pos: BlockPos, state: u16, dir_id: u8) {
    let dp = (dim, pos);
    let mut st = lock_state();
    let items = {
        let cr = st.crafters.entry(dp).or_insert_with(|| Crafter::new(crafter::triggered_of(state)));
        cr.items().clone()
    };
    let (mut result, remainders) = craft_3x3_remainders(&items);
    if result.is_empty() || !map_extend_allowed(&result, &g.maps) {
        drop(st);
        let ev = out::frame(out::level_event(crafter::SOUND_FAIL, pos, 0));
        g.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &ev);
        return;
    }
    cartography::on_crafted_post_process(&mut result, &mut g.maps);
    if let Some(cr) = st.crafters.get_mut(&dp) {
        cr.start_crafting();
    }
    if !st.active_crafters.contains(&dp) {
        st.active_crafters.push(dp);
    }
    let mut ing_items = [0u32; 9];
    let mut ing_n = 0usize;
    for s in &items {
        if !s.is_empty() && ing_n < 9 {
            ing_items[ing_n] = s.item;
            ing_n += 1;
        }
    }
    let crafted_item = result.item;
    let next_state = crafter::with_crafting(state, true);
    let mut changed = vec![dp];
    let dispensed_to_world = dispense_crafter_item(g, &mut st, dim, pos, dir_id, result, &mut changed);
    for rem in remainders {
        if !rem.is_empty() {
            dispense_crafter_item(g, &mut st, dim, pos, dir_id, rem, &mut changed);
        }
    }
    if let Some(cr) = st.crafters.get_mut(&dp) {
        cr.consume_craft_inputs();
    }
    st.dirty.insert(dp);
    changed.sort_unstable_by_key(|(d, p)| (*d as u8, p.x, p.y, p.z));
    changed.dedup();
    for &p in &changed {
        sync_bookshelf_block(g, &st, p);
        refresh_viewers(g, &mut st, p);
    }
    drop(st);
    if dispensed_to_world {
        g.check_crafter_recipe_advancements_in(dim, pos, crafted_item, &ing_items[..ing_n]);
    }
    if next_state != state {
        let w = g.dim_world_mut(dim);
        w.rs_mute = true;
        w.set_block(pos, next_state);
        w.rs_mute = false;
    }
    for (cdim, p) in changed {
        super::redstone::container_changed(g.dim_world_mut(cdim), p);
    }
}

fn dispense_crafter_item(g: &mut Game, st: &mut State, dim: DimensionId, pos: BlockPos, dir_id: u8, item: Stack, changed: &mut Vec<DimPos>) -> bool {
    let f = match dir_id {
        0 => [0, -1, 0],
        1 => [0, 1, 0],
        2 => [0, 0, -1],
        3 => [0, 0, 1],
        4 => [-1, 0, 0],
        _ => [1, 0, 0],
    };
    let remaining = blockinv::insert_into_facing(g, st, dim, pos, f, item, changed);
    if !remaining.is_empty() {
        blockinv::spawn_dispensed_item(g, dim, pos, f, remaining);
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let snd = out::frame(out::level_event(crafter::SOUND_CRAFT, pos, 0));
        g.send_chunk_viewers_dim(dim, cp, &snd);
        let smoke = out::frame(out::level_event(crafter::PARTICLES_WHITE_SMOKE, pos, dir_id as i32));
        g.send_chunk_viewers_dim(dim, cp, &smoke);
        return true;
    }
    false
}

pub(super) fn craft_3x3_remainders(grid: &[Stack; 9]) -> (Stack, [Stack; 9]) {
    let result = craft_result(3, grid);
    let mut rem = [Stack::EMPTY; 9];
    if !result.is_empty() {
        let book_src = match_special_grid(3, grid).and_then(|(_, src)| src);
        for (i, s) in grid.iter().enumerate() {
            if !s.is_empty() {
                if let Some(id) = remainder(s.item) {
                    rem[i] = Stack::new(id, 1);
                } else if book_src == Some(i) {
                    rem[i] = s.with_count(1);
                }
            }
        }
    }
    (result, rem)
}

#[cfg(test)]
pub fn block_items(pos: BlockPos) -> Option<Vec<Stack>> {
    block_items_in(DimensionId::Overworld, pos)
}

pub fn block_items_in(dim: DimensionId, pos: BlockPos) -> Option<Vec<Stack>> {
    let dp = (dim, pos);
    let st = lock_state();
    if let Some(c) = st.chests.get(&dp) {
        return Some(c.clone());
    }
    if let Some(bs) = st.bookshelves.get(&dp) {
        return Some(bs.items.to_vec());
    }
    if let Some(cr) = st.crafters.get(&dp) {
        return Some(cr.items().to_vec());
    }
    st.furnaces.get(&dp).map(|f| f.items.to_vec())
}

#[cfg(test)]
/// Replaces the slots of the container block at `pos` in Overworld.
pub fn set_block_items(g: &mut Game, pos: BlockPos, items: Vec<Stack>) {
    set_block_items_in(g, DimensionId::Overworld, pos, items);
}

/// Dimension-aware replacement of container block slots (`/data merge block`, `/item`, placement).
pub fn set_block_items_in(g: &mut Game, dim: DimensionId, pos: BlockPos, items: Vec<Stack>) {
    let dp = (dim, pos);
    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    let mut st = lock_state();
    if bookshelf::is_bookshelf_state(state) {
        let bs = st.bookshelves.entry(dp).or_default();
        bs.replace_all(&items);
        let next = bs.sync_state(state);
        st.dirty.insert(dp);
        drop(st);
        if next != state {
            g.dim_world_mut(dim).set_block(pos, next);
        }
        super::redstone::container_changed(g.dim_world_mut(dim), pos);
        return;
    }
    if campfire::is_campfire_state(state) {
        let cf = st.campfires.entry(dp).or_default();
        cf.replace_items(&items);
        let update_tag = cf.update_tag();
        st.dirty.insert(dp);
        drop(st);
        sync_campfire_update(g, dim, pos, &update_tag);
        return;
    }
    if crafter::is_crafter_state(state) {
        let cr = st.crafters.entry(dp).or_insert_with(|| Crafter::new(crafter::triggered_of(state)));
        cr.replace_items(&items);
        let mask = cr.disabled_mask();
        for o in st.open.values_mut() {
            if (o.dim, o.pos) == dp && matches!(o.lay, Lay::Crafter(_)) {
                o.lay = Lay::Crafter(mask);
            }
        }
    } else if let Some(fk) = furnace_kind(state) {
        let f = st.furnaces.entry(dp).or_insert_with(|| Furnace::new(fk));
        for i in 0..3 {
            f.items[i] = items.get(i).cloned().unwrap_or(Stack::EMPTY);
        }
    } else {
        st.chests.insert(dp, items);
    }
    st.dirty.insert(dp);
    refresh_viewers(g, &mut st, dp);
    drop(st);
    super::redstone::container_changed(g.dim_world_mut(dim), pos);
}

/// Live Crafter state `(disabled_slots, triggered, crafting_ticks_remaining)` for `/data get block`.
pub fn crafter_data_in(dim: DimensionId, pos: BlockPos) -> Option<(Vec<i32>, i32, i32)> {
    let st = lock_state();
    let cr = st.crafters.get(&(dim, pos))?;
    let mut disabled = Vec::new();
    for i in 0..crafter::SLOTS {
        if cr.is_slot_disabled(i) {
            disabled.push(i as i32);
        }
    }
    Some((disabled, i32::from(cr.is_triggered()), cr.crafting_ticks()))
}

/// Applies `/data merge block` NBT fields onto a live Crafter block entity.
pub fn set_crafter_data_in(g: &mut Game, dim: DimensionId, pos: BlockPos, nbt: &rine_protocol::nbt::Tag) {
    let dp = (dim, pos);
    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !crafter::is_crafter_state(state) {
        return;
    }
    let cr = Crafter::from_nbt(Some(nbt), crafter::triggered_of(state));
    let active = cr.is_crafting_active();
    let mask = cr.disabled_mask();
    let trig = cr.is_triggered();
    let mut st = lock_state();
    st.crafters.insert(dp, cr);
    if active && !st.active_crafters.contains(&dp) {
        st.active_crafters.push(dp);
    } else if !active {
        st.active_crafters.retain(|&p| p != dp);
    }
    st.dirty.insert(dp);
    for (vslot, o) in st.open.iter_mut() {
        if (o.dim, o.pos) == dp && matches!(o.lay, Lay::Crafter(_)) {
            o.lay = Lay::Crafter(mask);
            if let Some(p) = g.players.get_mut(*vslot).and_then(|p| p.as_mut()) {
                for i in 0..crafter::SLOTS {
                    p.send(data_pk(o.window, i as i32, i32::from((mask >> i) & 1 != 0)));
                }
                p.send(data_pk(o.window, crafter::DATA_TRIGGERED, i32::from(trig)));
            }
        }
    }
    refresh_viewers(g, &mut st, dp);
    drop(st);
    super::redstone::container_changed(g.dim_world_mut(dim), pos);
}

/// Live Lectern `(book_nbt, page)` for `/data get block`.
pub fn lectern_data_in(dim: DimensionId, pos: BlockPos) -> Option<(Option<rine_protocol::nbt::Tag>, i32)> {
    lock_state().lecterns.get(&(dim, pos)).map(Lectern::book_nbt)
}

/// Applies `/data merge block` NBT fields onto a live Lectern block entity.
pub fn set_lectern_data_in(g: &mut Game, dim: DimensionId, pos: BlockPos, nbt: &rine_protocol::nbt::Tag) {
    let dp = (dim, pos);
    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !lectern::is_lectern_state(state) {
        return;
    }
    let l = Lectern::from_nbt(Some(nbt));
    let has_book = l.has_book();
    let new_page = l.page();
    let mut st = lock_state();
    if l.is_default() {
        st.lecterns.remove(&dp);
    } else {
        st.lecterns.insert(dp, l);
    }
    st.dirty.insert(dp);
    if !has_book {
        for v in viewers_at(&st, dp) {
            close_open(g, v, &mut st, true);
        }
    } else {
        for (vslot, o) in st.open.iter() {
            if (o.dim, o.pos) == dp && o.lay == Lay::Lectern {
                if let Some(p) = g.players.get_mut(*vslot).and_then(|p| p.as_mut()) {
                    p.send(data_pk(o.window, 0, new_page));
                }
            }
        }
        refresh_viewers(g, &mut st, dp);
    }
    drop(st);
    super::redstone::lectern_reset_book_state_dim(g, dim, pos, has_book);
}

/// Live `last_interacted_slot` of a chiseled bookshelf (`None` if untouched).
pub fn bookshelf_last_slot(pos: BlockPos) -> Option<i32> {
    bookshelf_last_slot_in(DimensionId::Overworld, pos)
}

pub fn bookshelf_last_slot_in(dim: DimensionId, pos: BlockPos) -> Option<i32> {
    lock_state().bookshelves.get(&(dim, pos)).map(|b| b.last_interacted_slot)
}

/// Sets `last_interacted_slot` on a chiseled bookshelf (`/data merge block`).
pub fn set_bookshelf_last_slot_in(g: &mut Game, dim: DimensionId, pos: BlockPos, slot: i32) {
    let dp = (dim, pos);
    let state = g.dim_world(dim).get_block(pos.x, pos.y, pos.z);
    if !bookshelf::is_bookshelf_state(state) {
        return;
    }
    let mut st = lock_state();
    let bs = st.bookshelves.entry(dp).or_default();
    bs.last_interacted_slot = slot;
    st.dirty.insert(dp);
    drop(st);
    super::redstone::container_changed(g.dim_world_mut(dim), pos);
}

/// Live furnace timers `(lit_time_remaining, lit_total_time, cooking_time_spent, cooking_total_time)`.
pub fn furnace_timers_in(dim: DimensionId, pos: BlockPos) -> Option<(i32, i32, i32, i32)> {
    let st = lock_state();
    st.furnaces.get(&(dim, pos)).map(|f| (f.burn_left, f.burn_total, f.cook, f.cook_total))
}

/// Loads furnace timers when a furnace is placed with `minecraft:block_entity_data`.
pub fn set_furnace_timers_in(dim: DimensionId, pos: BlockPos, state: u16, burn_left: i32, burn_total: i32, cook: i32, cook_total: i32) {
    let Some(fk) = furnace_kind(state) else { return };
    let dp = (dim, pos);
    let mut st = lock_state();
    let f = st.furnaces.entry(dp).or_insert_with(|| Furnace::new(fk));
    f.burn_left = burn_left;
    f.burn_total = burn_total;
    f.cook = cook;
    f.cook_total = cook_total;
    st.dirty.insert(dp);
}

/// Handles `ServerboundSelectBundleItemPacket`: toggles `selected_item` on a bundle in `slot_id`.
pub fn select_bundle_item(g: &mut Game, slot: usize, slot_id: i32, selected_idx: i32) {
    if slot_id < 0 {
        return;
    }
    let mut st = lock_state();
    sweep(&mut st, g);
    let idx = slot_id as usize;
    let Some(o) = st.open.get_mut(&slot) else {
        if idx < 46 {
            if let Some(p) = g.player(slot) {
                crate::item_use::bundle::toggle_selected(&mut p.inv.slots[idx], selected_idx);
            }
        }
        return;
    };
    if idx >= o.lay.size() {
        return;
    }
    if let Some(inv_idx) = o.lay.to_inv(idx) {
        if let Some(p) = g.player(slot) {
            crate::item_use::bundle::toggle_selected(&mut p.inv.slots[inv_idx], selected_idx);
        }
        return;
    }
    let off = o.lay.container_offset();
    let clen = o.lay.container_len();
    if idx < off || idx >= off + clen {
        return;
    }
    let ci = idx - off;
    match o.lay {
        Lay::Table => {
            if let Some(s) = o.grid.get_mut(ci) {
                crate::item_use::bundle::toggle_selected(s, selected_idx);
            }
        }
        Lay::Stonecutter(_) => {
            if ci == 0 {
                crate::item_use::bundle::toggle_selected(&mut o.grid[0], selected_idx);
            }
        }
        Lay::Store { .. } | Lay::Mount { .. } => match o.src {
            Src::One(pos) => {
                if let Some(vec) = st.chests.get_mut(&pos) {
                    if let Some(s) = vec.get_mut(ci) {
                        crate::item_use::bundle::toggle_selected(s, selected_idx);
                    }
                }
            }
            Src::Two(a, b) => {
                let ha = st.chests.get(&a).map_or(27, |v| v.len());
                let (pos, sub) = if ci < ha { (a, ci) } else { (b, ci - ha) };
                if let Some(vec) = st.chests.get_mut(&pos) {
                    if let Some(s) = vec.get_mut(sub) {
                        crate::item_use::bundle::toggle_selected(s, selected_idx);
                    }
                }
            }
            Src::Ender(u) => {
                if let Some(vec) = st.ender.get_mut(&u) {
                    if let Some(s) = vec.get_mut(ci) {
                        crate::item_use::bundle::toggle_selected(s, selected_idx);
                    }
                }
            }
            Src::Entity(eid) => {
                if let Some(vec) = st.entity_stores.get_mut(&eid) {
                    if let Some(s) = vec.get_mut(ci) {
                        crate::item_use::bundle::toggle_selected(s, selected_idx);
                    }
                }
            }
            Src::Virtual(vslot) => {
                if let Some(vec) = st.virtual_stores.get_mut(&vslot) {
                    if let Some(s) = vec.get_mut(ci) {
                        crate::item_use::bundle::toggle_selected(s, selected_idx);
                    }
                }
            }
            Src::None => {}
        },
        Lay::Furnace(_) => {
            if let Src::One(pos) = o.src {
                if let Some(f) = st.furnaces.get_mut(&pos) {
                    if let Some(s) = f.items.get_mut(ci) {
                        crate::item_use::bundle::toggle_selected(s, selected_idx);
                    }
                }
            }
        }
        Lay::Crafter(_) => {
            if let Src::One(pos) = o.src {
                if let Some(c) = st.crafters.get_mut(&pos) {
                    if ci < crafter::SLOTS {
                        let mut s = c.items()[ci].clone();
                        crate::item_use::bundle::toggle_selected(&mut s, selected_idx);
                        c.set_slot(ci, s);
                    }
                }
            }
        }
        Lay::Inv | Lay::Lectern | Lay::BrewingStand | Lay::Beacon => {}
        Lay::Merchant(_) | Lay::Anvil | Lay::Enchanting | Lay::Grindstone | Lay::Cartography => {
            if ci < 2 {
                crate::item_use::bundle::toggle_selected(&mut o.grid[ci], selected_idx);
            }
        }
        Lay::Smithing | Lay::Loom => {
            if ci < 3 {
                crate::item_use::bundle::toggle_selected(&mut o.grid[ci], selected_idx);
            }
        }
    }
}

#[cfg(test)]
mod bundle_tests {
    use super::*;

    #[test]
    fn bundle_container_click_insert_select_remove_and_result_guard() {
        rine_data::init();
        let bundle_id = items::id("minecraft:bundle").unwrap();
        let dirt_id = items::id("minecraft:dirt").unwrap();
        let shulker_id = items::id("minecraft:shulker_box").unwrap();
        let planks_id = items::id("minecraft:oak_planks").unwrap();
        let stick_id = items::id("minecraft:stick").unwrap();

        let mut win = vec![Stack::EMPTY; Lay::Inv.work_len()];
        win[9] = Stack::new(dirt_id, 10);
        win[10] = Stack::new(shulker_id, 1);
        win[11] = Stack::new(stick_id, 4);
        let mut cursor = Stack::new(bundle_id, 1);
        let mut drag = Drag::default();
        let mut fx = Fx::default();

        // Primary click bundle-on-cursor onto dirt -> inserts all 10 dirt
        apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 9, 0, 0, false, &mut fx);
        assert!(win[9].is_empty());
        assert_eq!(fx.sound, Some(crate::item_use::bundle::BundleSound::Insert));
        assert_eq!(crate::item_use::bundle::fullness(&cursor), 10.0 / 64.0);

        // Primary click bundle-on-cursor onto shulker box -> rejected with InsertFail
        fx.sound = None;
        apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 10, 0, 0, false, &mut fx);
        assert_eq!(win[10].count, 1);
        assert_eq!(fx.sound, Some(crate::item_use::bundle::BundleSound::InsertFail));

        // Put sticks into bundle, place bundle in slot 12, then right-click empty-handed to extract top item
        apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 11, 0, 0, false, &mut fx);
        apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 12, 0, 0, false, &mut fx);
        assert!(cursor.is_empty());

        // Select index 1 (dirt) on bundle in slot 12, then right-click with empty cursor -> extracts dirt
        crate::item_use::bundle::toggle_selected(&mut win[12], 1);
        fx.sound = None;
        apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 12, 1, 0, false, &mut fx);
        assert_eq!(cursor.item, dirt_id);
        assert_eq!(cursor.count, 10);
        assert_eq!(fx.sound, Some(crate::item_use::bundle::BundleSound::RemoveOne));

        // Craft 4 sticks from 2 planks in 2x2 grid (slots 1, 3 -> result slot 0) directly into bundle
        win[1] = Stack::new(planks_id, 1);
        win[3] = Stack::new(planks_id, 1);
        refresh(Lay::Inv, &mut win);
        assert_eq!(win[0].item, stick_id);
        assert_eq!(win[0].count, 4);

        // Pick up bundle from slot 12 onto cursor, click result slot 0 -> consumes craft into bundle
        cursor = Stack::EMPTY;
        apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 12, 0, 0, false, &mut fx);
        assert_eq!(cursor.item, bundle_id);
        apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 0, 0, 0, false, &mut fx);
        assert!(win[1].is_empty() && win[3].is_empty(), "craft ingredients must be consumed");
        let list = cursor.item_list_stacks(crate::components::ids().bundle_contents).unwrap();
        assert_eq!(list[0].item, stick_id);
        assert_eq!(list[0].count, 8);
    }

    #[test]
    fn container_locks_enforce_item_predicate_double_chest_spectator_and_notifications() {
        use rine_protocol::ids::play::{C_OPEN_SCREEN, C_SET_ACTION_BAR_TEXT, C_SOUND};
        use rine_protocol::nbt::Tag;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        let mut g = crate::game::redstone::game_tests::setup("container-locks");
        let o = BlockPos::new(g.spawn[0] as i32 - 4, 200, g.spawn[2] as i32 - 4);
        let st_of = |spec: &str| -> u16 {
            let b = &rine_data::get().blocks;
            let (name, rest) = spec.split_once('[').unwrap_or((spec, ""));
            let mut s = b.block(name).unwrap().default_state as u16;
            for kv in rest.trim_end_matches(']').split(',').filter(|s| !s.is_empty()) {
                let (k, v) = kv.split_once('=').unwrap();
                s = b.with_prop(s, k, v).unwrap();
            }
            s
        };
        let put_be_tag = |g: &mut Game, pos: BlockPos, key: &str, val: Tag| {
            let state = g.world.get_block(pos.x, pos.y, pos.z);
            let bid = rine_data::get().blocks.block_of(state).id;
            let ty = crate::game::blockent::type_of_block(bid).unwrap();
            let cs = g.world.chunks.get_mut(&ChunkPos::new(pos.x >> 4, pos.z >> 4)).unwrap();
            if crate::game::blockent::find(&cs.chunk, pos).is_none() {
                cs.chunk.block_entities.push(rine_world::chunk::BlockEntity {
                    x: (pos.x & 15) as u8,
                    y: pos.y as i16,
                    z: (pos.z & 15) as u8,
                    type_id: ty,
                    nbt: Some(Tag::compound()),
                });
            }
            let be = crate::game::blockent::find_mut(&mut cs.chunk, pos).unwrap();
            let mut nbt = be.nbt.take().unwrap_or_else(Tag::compound);
            crate::game::blockent::put(&mut nbt, key, val);
            be.nbt = Some(nbt);
        };

        g.world.set_block(o, st_of("chest[facing=north,type=single]"));
        let lock_tag = Tag::compound()
            .with("items", Tag::String("minecraft:tripwire_hook".into()))
            .with("components", Tag::compound().with("minecraft:custom_name", Tag::String("Key".into())));
        put_be_tag(&mut g, o, "lock", lock_tag.clone());

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("LockTester"),
            name: "LockTester".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "LockTester").unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
        }
        g.do_tick();
        while rx.try_recv().is_ok() {}

        let drain_ids = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>| -> Vec<i32> {
            let th = crate::out::THRESHOLD.load(Ordering::Relaxed);
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(th);
            let mut ids = Vec::new();
            while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(payload)) = dec.next() {
                        let mut r = rine_protocol::Reader::new(&payload);
                        if let Ok(id) = r.varint() {
                            ids.push(id);
                        }
                    }
                }
            }
            ids
        };

        let st_o = g.world.get_block(o.x, o.y, o.z);
        // 1. Empty hand: denied, actionbar + locked sound sent, no open screen.
        assert!(open_block(&mut g, slot, o, st_o));
        assert_eq!(viewers_at_pos(o), 0);
        g.do_tick();
        let ids = drain_ids(&mut rx);
        assert!(ids.contains(&C_SET_ACTION_BAR_TEXT), "expected container.isLocked overlay");
        assert!(ids.contains(&C_SOUND), "expected block.chest.locked sound");
        assert!(!ids.contains(&C_OPEN_SCREEN), "locked chest must not open");

        // 2. Wrong item (tripwire_hook without custom_name): still denied.
        let hook_id = item_id("minecraft:tripwire_hook").unwrap();
        if let Some(p) = g.player(slot) {
            p.inv.slots[36 + p.held as usize] = Stack::new(hook_id, 1);
        }
        assert!(open_block(&mut g, slot, o, st_o));
        assert_eq!(viewers_at_pos(o), 0);
        g.do_tick();
        let _ = drain_ids(&mut rx);

        // 3. Matching key (custom_name as compound {text:"Key"} matches string "Key"): opens.
        let mut key = Stack::new(hook_id, 1);
        key.set_component_nbt(crate::components::ids().custom_name, Tag::compound().with("text", Tag::String("Key".into())));
        if let Some(p) = g.player(slot) {
            p.inv.slots[36 + p.held as usize] = key.clone();
        }
        assert!(open_block(&mut g, slot, o, st_o));
        assert_eq!(viewers_at_pos(o), 1);
        g.do_tick();
        let ids = drain_ids(&mut rx);
        assert!(ids.contains(&C_OPEN_SCREEN), "matching key must open locked chest");
        player_left(&mut g, slot);
        g.do_tick();
        let _ = drain_ids(&mut rx);

        // 4. Spectator bypasses lock even with empty hand.
        if let Some(p) = g.player(slot) {
            p.inv.slots[36 + p.held as usize] = Stack::EMPTY;
            p.gamemode = 3;
        }
        assert!(open_block(&mut g, slot, o, st_o));
        assert_eq!(viewers_at_pos(o), 1);
        player_left(&mut g, slot);
        if let Some(p) = g.player(slot) {
            p.gamemode = 0;
        }
        g.do_tick();
        let _ = drain_ids(&mut rx);

        // 5. Double chest: locking ONLY the right half still blocks opening via the unlocked left half.
        let d_left = o.offset(4, 0, 0);
        let d_right = d_left.offset(1, 0, 0);
        g.world.set_block(d_left, st_of("chest[facing=north,type=left]"));
        g.world.set_block(d_right, st_of("chest[facing=north,type=right]"));
        put_be_tag(&mut g, d_right, "lock", lock_tag);
        let st_dl = g.world.get_block(d_left.x, d_left.y, d_left.z);
        assert!(open_block(&mut g, slot, d_left, st_dl));
        assert_eq!(viewers_at_pos(d_left), 0);
        assert_eq!(viewers_at_pos(d_right), 0);
        g.do_tick();
        let ids = drain_ids(&mut rx);
        assert!(ids.contains(&C_SET_ACTION_BAR_TEXT));
        assert!(!ids.contains(&C_OPEN_SCREEN));

        if let Some(p) = g.player(slot) {
            p.inv.slots[36 + p.held as usize] = key;
        }
        assert!(open_block(&mut g, slot, d_left, st_dl));
        assert_eq!(viewers_at_pos(d_left), 1);
        assert_eq!(viewers_at_pos(d_right), 1);
        player_left(&mut g, slot);
        g.do_tick();
        let _ = drain_ids(&mut rx);

        // 6. Spectator cannot open ungenerated LootTable container, and receives no locked notification.
        let loot_pos = o.offset(0, 0, 4);
        g.world.set_block(loot_pos, st_of("chest[facing=north,type=single]"));
        put_be_tag(&mut g, loot_pos, "LootTable", Tag::String("minecraft:chests/simple_dungeon".into()));
        if let Some(p) = g.player(slot) {
            p.gamemode = 3;
        }
        let st_loot = g.world.get_block(loot_pos.x, loot_pos.y, loot_pos.z);
        assert!(open_block(&mut g, slot, loot_pos, st_loot));
        assert_eq!(viewers_at_pos(loot_pos), 0);
        g.do_tick();
        let ids = drain_ids(&mut rx);
        assert!(!ids.contains(&C_OPEN_SCREEN));
        assert!(!ids.contains(&C_SET_ACTION_BAR_TEXT));

        // 7. Empty lock compound `{}` (`LockCode.NO_LOCK`) is unlocked and not exported to `minecraft:lock`.
        let empty_pos = o.offset(0, 0, 6);
        let barrel_st = st_of("barrel[facing=up,open=false]");
        g.world.set_block(empty_pos, barrel_st);
        put_be_tag(&mut g, empty_pos, "lock", Tag::compound());
        {
            let cs = g.world.chunks.get(&ChunkPos::new(empty_pos.x >> 4, empty_pos.z >> 4)).unwrap();
            let mut picked = Stack::new(item_id("minecraft:barrel").unwrap(), 1);
            crate::game::blockent::add_block_data_to_item(Some(&cs.chunk), empty_pos, barrel_st, None, None, &mut picked);
            assert!(picked.component_nbt(crate::components::ids().lock).is_none());
        }
        if let Some(p) = g.player(slot) {
            p.gamemode = 0;
            p.inv.slots[36 + p.held as usize] = Stack::EMPTY;
        }
        assert!(open_block(&mut g, slot, empty_pos, barrel_st));
        assert_eq!(viewers_at_pos(empty_pos), 1);
        player_left(&mut g, slot);
    }

    #[test]
    fn lectern_and_books_end_to_end() {
        use rine_protocol::ids::play::{C_CONTAINER_CLOSE, C_CONTAINER_SET_DATA, C_LEVEL_EVENT, C_OPEN_BOOK, C_OPEN_SCREEN};
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        let mut g = crate::game::redstone::game_tests::setup("lectern-books");
        let o = BlockPos::new(g.spawn[0] as i32 - 4, 200, g.spawn[2] as i32 - 4);
        let lectern_empty = rine_data::get().blocks.default_state("minecraft:lectern");
        g.world.set_block(o, lectern_empty);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Reader"),
            name: "Reader".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Reader").unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
        }
        let target_cp = ChunkPos::of_block(o.x, o.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if g.player(slot).is_some_and(|p| p.loaded.contains(&target_cp)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        while rx.try_recv().is_ok() {}

        let drain_packets = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>| -> Vec<(i32, Vec<u8>)> {
            let th = crate::out::THRESHOLD.load(Ordering::Relaxed);
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(th);
            let mut out = Vec::new();
            while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(pkt)) = dec.next() {
                        let mut pr = rine_protocol::Reader::new(&pkt);
                        if let Ok(id) = pr.varint() {
                            out.push((id, pkt[pkt.len() - pr.remaining()..].to_vec()));
                        }
                    }
                }
            }
            out
        };

        // 1. Give writable_book, edit pages, then sign into written_book via handle_edit_book.
        let writable_id = items::id("minecraft:writable_book").unwrap();
        let written_id = items::id("minecraft:written_book").unwrap();
        if let Some(p) = g.player(slot) {
            p.inv.slots[36] = Stack::new(writable_id, 1);
            p.held = 0;
        }
        crate::game::handle::handle_edit_book(&mut g, slot, 0, &["P1".into(), "P2".into(), "P3".into()], None);
        assert_eq!(g.player(slot).unwrap().inv.slots[36].item, writable_id);
        assert_eq!(lectern::book_page_count(&g.player(slot).unwrap().inv.slots[36]), 3);

        crate::game::handle::handle_edit_book(&mut g, slot, 0, &["P1".into(), "P2".into(), "P3".into()], Some("Guide"));
        let signed = g.player(slot).unwrap().inv.slots[36].clone();
        assert_eq!(signed.item, written_id);
        assert_eq!(lectern::book_page_count(&signed), 3);

        // 2. Right-click written_book in air -> sends C_OPEN_BOOK(0).
        crate::game::survival::use_item(&mut g, slot, 0, 1);
        g.do_tick();
        let pks = drain_packets(&mut rx);
        assert!(pks.iter().any(|(id, body)| *id == C_OPEN_BOOK && body.first() == Some(&0)));

        // 3. Right-click empty lectern with written_book -> inserts book, sets has_book=true, signal=1.
        let cur_st = g.world.get_block(o.x, o.y, o.z);
        assert!(interact_lectern(&mut g, slot, 36, true, o, cur_st, &signed));
        assert!(g.player(slot).unwrap().inv.slots[36].is_empty());
        let st_with_book = g.world.get_block(o.x, o.y, o.z);
        assert!(lectern::has_book_state(st_with_book));
        assert!(!lectern::powered_state(st_with_book));
        assert_eq!(analog_signal(o, st_with_book), Some(1));

        // 4. Right-click lectern with book -> opens LecternMenu (C_OPEN_SCREEN + C_CONTAINER_SET_DATA(0, 0)).
        assert!(interact_lectern(&mut g, slot, 36, true, o, st_with_book, &Stack::EMPTY));
        g.do_tick();
        let pks = drain_packets(&mut rx);
        let win_id = pks
            .iter()
            .find_map(|(id, body)| (*id == C_OPEN_SCREEN).then(|| rine_protocol::Reader::new(body).varint().ok()).flatten())
            .expect("C_OPEN_SCREEN received");
        assert!(pks.iter().any(|(id, _)| *id == C_CONTAINER_SET_DATA));

        // 5. Next page (button 2) -> page=1, signal=8, powered=true, SOUND_PAGE_TURN(1043), unpowers after 2 ticks.
        assert!(click_lectern_button(&mut g, slot, win_id, lectern::BUTTON_NEXT_PAGE));
        let st_powered = g.world.get_block(o.x, o.y, o.z);
        assert!(lectern::powered_state(st_powered));
        assert_eq!(analog_signal(o, st_powered), Some(8));
        g.do_tick();
        let pks = drain_packets(&mut rx);
        assert!(pks.iter().any(|(id, _)| *id == C_LEVEL_EVENT));
        assert!(lectern::powered_state(g.world.get_block(o.x, o.y, o.z)), "still powered after 1 tick");
        g.do_tick();
        assert!(!lectern::powered_state(g.world.get_block(o.x, o.y, o.z)), "unpowered after 2 ticks");

        // 6. Jump to page 2 (button 102) -> signal=15.
        assert!(click_lectern_button(&mut g, slot, win_id, lectern::BUTTON_PAGE_JUMP_START + 2));
        assert_eq!(analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(15));

        // 7. Take book (button 3) -> closes menu, resets has_book=false, returns book to player, signal=0.
        assert!(click_lectern_button(&mut g, slot, win_id, lectern::BUTTON_TAKE_BOOK));
        g.do_tick();
        let pks = drain_packets(&mut rx);
        assert!(pks.iter().any(|(id, _)| *id == C_CONTAINER_CLOSE));
        let st_after = g.world.get_block(o.x, o.y, o.z);
        assert!(!lectern::has_book_state(st_after));
        assert!(!lectern::powered_state(st_after));
        assert_eq!(analog_signal(o, st_after), Some(0));
        assert!(g.player(slot).unwrap().inv.slots.iter().any(|s| s.item == written_id));

        player_left(&mut g, slot);
    }

    #[test]
    fn anvil_end_to_end() {
        use rine_protocol::ids::play::{C_CONTAINER_CLOSE, C_CONTAINER_SET_DATA, C_LEVEL_EVENT, C_OPEN_SCREEN};
        use rine_protocol::nbt::Tag;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::sync::Arc;

        let mut g = crate::game::redstone::game_tests::setup("anvil-e2e");
        let o = BlockPos::new(g.spawn[0] as i32 - 6, 200, g.spawn[2] as i32 - 6);
        let b = &rine_data::get().blocks;

        // 1. Placement facing: looking south (yaw=0) -> clockwise is west.
        let default_anvil = b.default_state("minecraft:anvil");
        let placed = crate::game::place::placement_state(&g, default_anvil, o, 1, (0.5, 1.0, 0.5), 0.0, 0.0)
            .expect("anvil placement");
        g.world.set_block(o.offset(0, -1, 0), b.default_state("minecraft:stone"));
        assert_eq!(b.get_prop(placed, "facing"), Some("west"));
        g.world.set_block(o, placed);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Smith"),
            name: "Smith".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Smith").unwrap().slot;
        let eid = g.player(slot).unwrap().eid;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
            p.gamemode = 0;
        }
        let target_cp = ChunkPos::of_block(o.x, o.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if g.player(slot).is_some_and(|p| p.loaded.contains(&target_cp)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        while rx.try_recv().is_ok() {}

        let drain_packets = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>| -> Vec<(i32, Vec<u8>)> {
            let th = crate::out::THRESHOLD.load(Ordering::Relaxed);
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(th);
            let mut out = Vec::new();
            while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(pkt)) = dec.next() {
                        let mut pr = rine_protocol::Reader::new(&pkt);
                        if let Ok(id) = pr.varint() {
                            out.push((id, pkt[pkt.len() - pr.remaining()..].to_vec()));
                        }
                    }
                }
            }
            out
        };

        let make_click = |window: i32, state_id: i32, sslot: i16, button: i8, mode: i32| -> Vec<u8> {
            use rine_protocol::Writer;
            let mut buf = bytes::BytesMut::new();
            buf.w_varint(window);
            buf.w_varint(state_id);
            buf.w_i16(sslot);
            buf.w_i8(button);
            buf.w_varint(mode);
            buf.w_varint(0);
            buf.w_bool(false);
            buf.to_vec()
        };

        // 2. Give damaged diamond sword + 5 diamonds, open anvil -> C_OPEN_SCREEN + INTERACT_WITH_ANVIL.
        let sword_id = rine_data::get().items.by_name("minecraft:diamond_sword").unwrap().id;
        let diamond_id = rine_data::get().items.by_name("minecraft:diamond").unwrap().id;
        if let Some(p) = g.player(slot) {
            p.inv.slots[36] = Stack::damaged(sword_id, 1, 900);
            p.inv.slots[37] = Stack::new(diamond_id, 5);
        }
        assert!(open_block(&mut g, slot, o, placed));
        assert_eq!(
            g.player(slot)
                .unwrap()
                .stats
                .get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_ANVIL)),
            1
        );
        g.do_tick();
        let pks = drain_packets(&mut rx);
        let win_id = pks
            .iter()
            .find_map(|(id, body)| (*id == C_OPEN_SCREEN).then(|| rine_protocol::Reader::new(body).varint().ok()).flatten())
            .expect("C_OPEN_SCREEN received");
        assert!(pks.iter().any(|(id, _)| *id == C_CONTAINER_SET_DATA));

        // 3. Shift-click sword (slot 30 = inv 36) and diamonds (slot 31 = inv 37) into anvil inputs, then rename.
        let raw1 = make_click(win_id, 1, 30, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&raw1)).unwrap();
        let raw2 = make_click(win_id, 2, 31, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&raw2)).unwrap();
        rename_item(&mut g, slot, "Stormbreaker");

        // 4. Insufficient XP (level 2 < cost 4) blocks taking the result.
        crate::game::cmd::commands::experience::give_levels(&mut g, slot, 2);
        let raw_denied = make_click(win_id, 4, 2, 0, 0);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&raw_denied)).unwrap();
        assert!(g.player(slot).unwrap().inv.cursor.is_empty());
        assert_eq!(crate::game::cmd::commands::experience::level_of(&g, eid), 2);

        // 5. Grant +8 levels (total 10), take result -> deducts 4 levels (6 left), consumes 3 diamonds (2 left).
        crate::game::cmd::commands::experience::give_levels(&mut g, slot, 8);
        let raw_take = make_click(win_id, 5, 2, 0, 0);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&raw_take)).unwrap();
        assert_eq!(crate::game::cmd::commands::experience::level_of(&g, eid), 6);
        let taken = g.player(slot).unwrap().inv.cursor.clone();
        assert_eq!(taken.item, sword_id);
        assert_eq!(taken.damage, 0);
        assert_eq!(
            taken.component_nbt(crate::components::ids().custom_name),
            Some(&Tag::String("Stormbreaker".to_string()))
        );
        assert_eq!(
            taken.component_nbt(crate::components::ids().repair_cost),
            Some(&Tag::Int(1))
        );
        {
            let st = lock_state();
            let open = st.open.get(&slot).expect("anvil still open");
            assert!(open.grid[0].is_empty());
            assert_eq!(open.grid[1].item, diamond_id);
            assert_eq!(open.grid[1].count, 2);
        }

        // 6. Anvil damage progression on roll < 0.12: anvil -> chipped -> damaged -> air + closes menu.
        g.world.set_block(o, placed);
        let dim = g.player(slot).unwrap().dim;
        apply_anvil_use_effect(&mut g, dim, o, false, 0.05);
        assert_eq!(b.block_of(g.world.get_block(o.x, o.y, o.z)).name, "minecraft:chipped_anvil");
        assert_eq!(b.get_prop(g.world.get_block(o.x, o.y, o.z), "facing"), Some("west"));
        apply_anvil_use_effect(&mut g, dim, o, false, 0.05);
        assert_eq!(b.block_of(g.world.get_block(o.x, o.y, o.z)).name, "minecraft:damaged_anvil");
        g.do_tick();
        let _ = drain_packets(&mut rx);
        apply_anvil_use_effect(&mut g, dim, o, false, 0.05);
        assert_eq!(g.world.get_block(o.x, o.y, o.z), 0);
        g.do_tick();
        let pks = drain_packets(&mut rx);
        assert!(pks.iter().any(|(id, _)| *id == C_LEVEL_EVENT));
        assert!(pks.iter().any(|(id, _)| *id == C_CONTAINER_CLOSE));
        assert!(lock_state().open.get(&slot).is_none());
        // Remaining 2 diamonds returned to player inventory on close.
        assert!(g.player(slot).unwrap().inv.slots.iter().any(|s| s.item == diamond_id && s.count == 2));

        player_left(&mut g, slot);
    }

    #[test]
    fn enchanting_table_menu_end_to_end_vanilla_parity() {
        use rine_protocol::ids::play::{C_CONTAINER_CLOSE, C_CONTAINER_SET_DATA, C_OPEN_SCREEN, C_SOUND};
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        };

        let mut g = crate::game::redstone::game_tests::setup("enchant-e2e");
        let o = BlockPos::new(g.spawn[0] as i32 - 8, 200, g.spawn[2] as i32 - 8);
        let b = &rine_data::get().blocks;
        let table_state = b.default_state("minecraft:enchanting_table");
        let shelf_state = b.default_state("minecraft:bookshelf");
        let sword_id = items::id("minecraft:diamond_sword").unwrap();
        let lapis_id = items::id("minecraft:lapis_lazuli").unwrap();
        let dirt_id = items::id("minecraft:dirt").unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Enchanter"),
            name: "Enchanter".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Enchanter").unwrap().slot;
        let eid = g.player(slot).unwrap().eid;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
            p.gamemode = 0;
            p.enchantment_seed = 0x1234_5678;
        }
        let target_cp = ChunkPos::of_block(o.x, o.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if g.player(slot).is_some_and(|p| p.loaded.contains(&target_cp)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        // Place enchanting table and 15 bookshelves around it (with air in between).
        g.world.set_block(o, table_state);
        let mut placed_shelves = 0;
        for &(dx, dy, dz) in &crate::game::blocks::enchanting::BOOKSHELF_OFFSETS {
            if placed_shelves < 15 {
                g.world.set_block(BlockPos::new(o.x + dx, o.y + dy, o.z + dz), shelf_state);
                g.world.set_block(BlockPos::new(o.x + dx / 2, o.y + dy, o.z + dz / 2), 0);
                placed_shelves += 1;
            }
        }
        crate::game::cmd::commands::experience::give_levels(&mut g, slot, 30);
        if let Some(p) = g.player(slot) {
            p.inv.slots[36] = Stack::new(sword_id, 1);
            p.inv.slots[37] = Stack::new(lapis_id, 5);
            p.inv.slots[38] = Stack::new(dirt_id, 4);
        }
        g.do_tick();
        while rx.try_recv().is_ok() {}

        let drain_packets = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>| -> Vec<(i32, Vec<u8>)> {
            let th = crate::out::THRESHOLD.load(Ordering::Relaxed);
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(th);
            let mut out = Vec::new();
            while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(pkt)) = dec.next() {
                        let mut pr = rine_protocol::Reader::new(&pkt);
                        if let Ok(id) = pr.varint() {
                            out.push((id, pkt[pkt.len() - pr.remaining()..].to_vec()));
                        }
                    }
                }
            }
            out
        };

        let make_click = |window: i32, state_id: i32, sslot: i16, button: i8, mode: i32| -> Vec<u8> {
            use rine_protocol::Writer;
            let mut buf = bytes::BytesMut::new();
            buf.w_varint(window);
            buf.w_varint(state_id);
            buf.w_i16(sslot);
            buf.w_i8(button);
            buf.w_varint(mode);
            buf.w_varint(0);
            buf.w_bool(false);
            buf.to_vec()
        };

        // 1. Open enchanting table -> C_OPEN_SCREEN + 10 C_CONTAINER_SET_DATA (slot 3 = low 16 bits of seed).
        assert!(open_block(&mut g, slot, o, table_state));
        let (window, state_id) = {
            let st = lock_state();
            let op = st.open.get(&slot).expect("enchanting window open");
            assert_eq!(op.lay, Lay::Enchanting);
            (op.window, op.state_id)
        };
        g.do_tick();
        let pks = drain_packets(&mut rx);
        assert!(pks.iter().any(|(id, _)| *id == C_OPEN_SCREEN));
        let mut seed_data = None;
        for (id, body) in &pks {
            if *id == C_CONTAINER_SET_DATA {
                let mut pr = rine_protocol::Reader::new(body);
                let _w = pr.varint().unwrap();
                let k = pr.i16().unwrap();
                let v = pr.i16().unwrap();
                if k == 3 {
                    seed_data = Some(v);
                }
            }
        }
        assert_eq!(seed_data, Some(0x5678_i16), "enchantment seed truncated to low 16 bits like Java writeShort");

        // 2. Shift-click sword (hotbar 0 -> window slot 29) into slot 0, lapis (slot 30) into slot 1.
        let pkt = make_click(window, state_id, 29, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        let state_id = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(window, state_id, 30, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();

        let (cost2, clue2) = {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert_eq!(op.grid[0].item, sword_id);
            assert_eq!(op.grid[1].item, lapis_id);
            assert_eq!(op.grid[1].count, 5);
            (op.enchant.costs()[2], op.enchant.enchant_clue()[2])
        };
        assert_eq!(cost2, 30, "15 bookshelves yield level 30 offer");
        assert!(clue2 >= 0);

        // 3. Click button 2 (level 30 enchant).
        g.do_tick();
        let _ = drain_packets(&mut rx);
        assert!(click_enchanting_button(&mut g, slot, window, 2));
        g.do_tick();
        let pks = drain_packets(&mut rx);

        // Verify enchantments applied, lapis consumed (-3), XP level -3 (30 -> 27), seed rerolled,
        // stat + advancement awarded, and sound played.
        {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert!(op.grid[0].has_component(crate::components::ids().enchantments));
            assert_eq!(op.grid[1].count, 2);
            assert_eq!(op.enchant.costs(), [0, 0, 0]);
        }
        assert_eq!(crate::game::cmd::commands::experience::level_of(&g, eid), 27);
        let p = g.player(slot).unwrap();
        assert_ne!(p.enchantment_seed, 0x1234_5678);
        assert_eq!(p.stats.get(crate::stats::StatKey::custom(crate::stats::custom::ENCHANT_ITEM)), 1);
        let ench_adv = crate::advancements::registry().by_id("minecraft:story/enchant_item").unwrap();
        assert!(p.advancements.is_done(ench_adv));
        assert!(pks.iter().any(|(id, _)| *id == C_SOUND));

        // 4. Breaking the enchanting table closes the menu on tick and returns items to player.
        g.world.set_block(o, 0);
        g.do_tick();
        let pks = drain_packets(&mut rx);
        assert!(pks.iter().any(|(id, _)| *id == C_CONTAINER_CLOSE));
        assert!(lock_state().open.get(&slot).is_none());
        let p = g.player(slot).unwrap();
        assert!(p.inv.slots.iter().any(|s| s.item == sword_id && s.has_component(crate::components::ids().enchantments)));
        assert!(p.inv.slots.iter().any(|s| s.item == lapis_id && s.count == 2));

        player_left(&mut g, slot);
    }

    #[test]
    fn brewing_stand_menu_tick_packets_stat_advancement_and_comparator() {
        use rine_protocol::ids::play::C_LEVEL_EVENT;
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        };

        let mut g = crate::game::redstone::game_tests::setup("brewing-e2e");
        let o = BlockPos::new(g.spawn[0] as i32 + 11, 200, g.spawn[2] as i32 - 7);
        let d = rine_data::get();
        let stand_state = d.blocks.default_state("minecraft:brewing_stand");
        let potion_id = items::id("minecraft:potion").unwrap();
        let wart_id = items::id("minecraft:nether_wart").unwrap();
        let blaze_id = items::id("minecraft:blaze_powder").unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Brewer"),
            name: "Brewer".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Brewer").unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
            p.gamemode = 0;
        }
        let target_cp = ChunkPos::of_block(o.x, o.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if g.player(slot).is_some_and(|p| p.loaded.contains(&target_cp)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        g.world.set_block(o, stand_state);
        let water_potion = brewing::make_potion_stack(potion_id, crate::components::potion::POTION_WATER);
        if let Some(p) = g.player(slot) {
            p.inv.slots[36] = water_potion;
            p.inv.slots[37] = Stack::new(wart_id, 1);
            p.inv.slots[38] = Stack::new(blaze_id, 1);
        }
        g.do_tick();
        while rx.try_recv().is_ok() {}

        let drain_packets = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>| -> Vec<(i32, Vec<u8>)> {
            let th = crate::out::THRESHOLD.load(Ordering::Relaxed);
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(th);
            let mut out = Vec::new();
            while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(pkt)) = dec.next() {
                        let mut pr = rine_protocol::Reader::new(&pkt);
                        if let Ok(id) = pr.varint() {
                            out.push((id, pkt[pkt.len() - pr.remaining()..].to_vec()));
                        }
                    }
                }
            }
            out
        };
        let make_click = |window: i32, state_id: i32, sslot: i16, button: i8, mode: i32| -> Vec<u8> {
            use rine_protocol::Writer;
            let mut buf = bytes::BytesMut::new();
            buf.w_varint(window);
            buf.w_varint(state_id);
            buf.w_i16(sslot);
            buf.w_i8(button);
            buf.w_varint(mode);
            buf.w_varint(0);
            buf.w_bool(false);
            buf.to_vec()
        };

        // 1. Open brewing stand -> C_OPEN_SCREEN + INTERACT_WITH_BREWINGSTAND stat.
        assert!(open_block(&mut g, slot, o, stand_state));
        let (window, state_id) = {
            let st = lock_state();
            let op = st.open.get(&slot).expect("brewing stand window open");
            assert_eq!(op.lay, Lay::BrewingStand);
            (op.window, op.state_id)
        };
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_BREWINGSTAND)),
            1
        );

        // 2. Shift-click water potion (hotbar 0 -> window slot 32), nether wart (33), blaze powder (34).
        let pkt = make_click(window, state_id, 32, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        let state_id = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(window, state_id, 33, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        let state_id = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(window, state_id, 34, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();

        // Comparator signal is non-zero once items are placed.
        assert!(analog_signal(o, stand_state).unwrap_or(0) > 0);

        // 3. Tick 1 starts brewing, syncs has_bottle_0=true, and consumes blaze powder.
        g.do_tick();
        let live_state = g.world.get_block(o.x, o.y, o.z);
        assert_eq!(d.blocks.get_prop(live_state, "has_bottle_0"), Some("true"));
        assert_eq!(d.blocks.get_prop(live_state, "has_bottle_1"), Some("false"));
        let _ = drain_packets(&mut rx);

        // 4. Tick 400 more times to complete brewing -> C_LEVEL_EVENT 1035 and awkward potion in slot 0.
        let mut saw_brew_sound = false;
        for _ in 0..400 {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            for (id, body) in drain_packets(&mut rx) {
                if id == C_LEVEL_EVENT {
                    let mut pr = rine_protocol::Reader::new(&body);
                    if pr.i32().ok() == Some(brewing::EV_BREW_SOUND) {
                        saw_brew_sound = true;
                    }
                }
            }
        }
        assert!(saw_brew_sound, "completed brew must broadcast LevelEvent.SOUND_BREWING_STAND_BREW (1035)");
        {
            let st = lock_state();
            let bs = st.brewing_stands.get(&(DimensionId::Overworld, o)).expect("brewing stand tracked");
            let tag = bs.slot(0).unwrap().patch.as_ref().unwrap().get_nbt(crate::components::ids().potion_contents).unwrap();
            assert_eq!(tag.get_str("potion"), Some("minecraft:awkward"));
            assert!(bs.slot(brewing::INGREDIENT_SLOT).unwrap().is_empty());
        }

        // 5. Shift-click brewed potion out of slot 0 -> triggers minecraft:nether/brew_potion advancement.
        let state_id = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(window, state_id, 0, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        let brew_adv = crate::advancements::registry().by_id("minecraft:nether/brew_potion").unwrap();
        assert!(g.player(slot).unwrap().advancements.is_done(brew_adv));

        player_left(&mut g, slot);
        block_removed(&mut g, o, live_state);
    }

    #[test]
    fn grindstone_menu_disenchants_spawns_xp_and_plays_sound() {
        use rine_protocol::ids::play::C_LEVEL_EVENT;
        use rine_protocol::nbt::Tag;
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        };
        let drain_packets = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>| -> Vec<(i32, Vec<u8>)> {
            let th = crate::out::THRESHOLD.load(Ordering::Relaxed);
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(th);
            let mut out = Vec::new();
            while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(pkt)) = dec.next() {
                        let mut pr = rine_protocol::Reader::new(&pkt);
                        if let Ok(id) = pr.varint() {
                            out.push((id, pkt[pkt.len() - pr.remaining()..].to_vec()));
                        }
                    }
                }
            }
            out
        };

        let mut g = crate::game::redstone::game_tests::setup("grindstone-e2e");
        let o = BlockPos::new(g.spawn[0] as i32 + 9, 200, g.spawn[2] as i32 - 5);
        let grind_state = rine_data::get().blocks.default_state("minecraft:grindstone");
        let sword_id = items::id("minecraft:diamond_sword").unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Grinder"),
            name: "Grinder".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Grinder").unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
            p.gamemode = 0;
            let mut sword = Stack::damaged(sword_id, 1, 20);
            sword.set_component_nbt(
                crate::components::ids().enchantments,
                Tag::compound()
                    .with("minecraft:sharpness", Tag::Int(3))
                    .with("minecraft:vanishing_curse", Tag::Int(1)),
            );
            p.inv.slots[36] = sword;
        }
        let target_cp = ChunkPos::of_block(o.x, o.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if g.player(slot).is_some_and(|p| p.loaded.contains(&target_cp)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        g.world.set_block(o, grind_state);

        let make_click = |window: i32, state_id: i32, sslot: i16, button: i8, mode: i32| -> Vec<u8> {
            let mut buf = bytes::BytesMut::new();
            buf.w_varint(window);
            buf.w_varint(state_id);
            buf.w_i16(sslot);
            buf.w_i8(button);
            buf.w_varint(mode);
            buf.w_varint(0);
            buf.w_bool(false);
            buf.to_vec()
        };

        assert!(open_block(&mut g, slot, o, grind_state));
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_GRINDSTONE)),
            1
        );
        let (window, state_id) = {
            let st = lock_state();
            let op = st.open.get(&slot).expect("grindstone open");
            assert_eq!(op.lay, Lay::Grindstone);
            (op.window, op.state_id)
        };
        g.do_tick();
        let _ = drain_packets(&mut rx);

        // Shift-click enchanted sword from hotbar 0 (window slot 30) into grindstone slot 0.
        let pkt = make_click(window, state_id, 30, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        let state_id = {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert!(!op.grid[2].is_empty(), "grindstone result computed");
            op.state_id
        };

        // Shift-click result slot 2 to take disenchanted sword -> spawns XP orb + plays SOUND_GRINDSTONE_USED.
        let xp_ty = crate::game::entity_data::ids().experience_orb;
        let orbs_before = g.entities.list.iter().filter(|e| e.ty == xp_ty).count();
        let pkt = make_click(window, state_id, 2, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        g.do_tick();
        let pks = drain_packets(&mut rx);

        let orbs_after = g.entities.list.iter().filter(|e| e.ty == xp_ty).count();
        assert!(orbs_after > orbs_before, "disenchanting must spawn XP orb(s)");
        let mut saw_sound = false;
        for (pid, body) in &pks {
            if *pid == C_LEVEL_EVENT {
                let mut pr = rine_protocol::Reader::new(body);
                if pr.i32().ok() == Some(grindstone::SOUND_GRINDSTONE_USED) {
                    saw_sound = true;
                }
            }
        }
        assert!(saw_sound, "taking grindstone result must broadcast SOUND_GRINDSTONE_USED (1042)");

        let c = crate::components::ids();
        let p = g.player(slot).unwrap();
        let out_sword = p.inv.slots.iter().find(|s| s.item == sword_id).expect("sword returned");
        let enchs = out_sword.component_nbt(c.enchantments).expect("curse preserved");
        assert_eq!(enchs.get_int_or("minecraft:vanishing_curse", 0), 1);
        assert_eq!(enchs.get_int_or("minecraft:sharpness", 0), 0);
        assert_eq!(out_sword.component_nbt(c.repair_cost).and_then(Tag::as_int), Some(1));

        player_left(&mut g, slot);
    }

    #[test]
    fn smithing_menu_upgrades_trims_and_sets_recipe_error() {
        use rine_protocol::ids::play::C_LEVEL_EVENT;
        use rine_protocol::nbt::Tag;
        use std::sync::{
            atomic::{AtomicBool, AtomicUsize, Ordering},
            Arc,
        };
        let drain_packets = |rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::net::Out>| -> Vec<(i32, Vec<u8>)> {
            let th = crate::out::THRESHOLD.load(Ordering::Relaxed);
            let mut dec = rine_protocol::frame::FrameDecoder::default();
            dec.set_compression(th);
            let mut out = Vec::new();
            while let Ok(crate::net::Out::Batch(frames)) = rx.try_recv() {
                for f in frames {
                    dec.feed(&f);
                    while let Ok(Some(pkt)) = dec.next() {
                        let mut pr = rine_protocol::Reader::new(&pkt);
                        if let Ok(id) = pr.varint() {
                            out.push((id, pkt[pkt.len() - pr.remaining()..].to_vec()));
                        }
                    }
                }
            }
            out
        };

        let mut g = crate::game::redstone::game_tests::setup("smithing-e2e");
        let o = BlockPos::new(g.spawn[0] as i32 + 13, 200, g.spawn[2] as i32 - 9);
        let smith_state = rine_data::get().blocks.default_state("minecraft:smithing_table");
        let tpl_id = items::id("minecraft:netherite_upgrade_smithing_template").unwrap();
        let dia_chest = items::id("minecraft:diamond_chestplate").unwrap();
        let neth_chest = items::id("minecraft:netherite_chestplate").unwrap();
        let neth_ingot = items::id("minecraft:netherite_ingot").unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Smither"),
            name: "Smither".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Smither").unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
            p.gamemode = 0;
            p.inv.slots[36] = Stack::new(tpl_id, 2);
            let mut chest = Stack::damaged(dia_chest, 1, 15);
            chest.set_component_nbt(
                crate::components::ids().enchantments,
                Tag::compound().with("minecraft:protection", Tag::Int(4)),
            );
            p.inv.slots[37] = chest;
            p.inv.slots[38] = Stack::new(neth_ingot, 2);
        }
        let target_cp = ChunkPos::of_block(o.x, o.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if g.player(slot).is_some_and(|p| p.loaded.contains(&target_cp)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        g.world.set_block(o, smith_state);

        let make_click = |window: i32, state_id: i32, sslot: i16, button: i8, mode: i32| -> Vec<u8> {
            let mut buf = bytes::BytesMut::new();
            buf.w_varint(window);
            buf.w_varint(state_id);
            buf.w_i16(sslot);
            buf.w_i8(button);
            buf.w_varint(mode);
            buf.w_varint(0);
            buf.w_bool(false);
            buf.to_vec()
        };

        assert!(open_block(&mut g, slot, o, smith_state));
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_SMITHING_TABLE)),
            1
        );
        let window = {
            let st = lock_state();
            let op = st.open.get(&slot).expect("smithing open");
            assert_eq!(op.lay, Lay::Smithing);
            op.window
        };
        g.do_tick();
        let _ = drain_packets(&mut rx);

        // Shift-click template (31), diamond chestplate (32), netherite ingot (33) into slots 0, 1, 2.
        for sslot in [31i16, 32, 33] {
            let state_id = lock_state().open.get(&slot).unwrap().state_id;
            let pkt = make_click(window, state_id, sslot, 0, 1);
            click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        }
        {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert_eq!(op.grid[3].item, neth_chest);
            assert_eq!(op.grid[3].damage, 15);
        }

        // Shift-click result slot 3 -> consumes 1 of each input + broadcasts SOUND_SMITHING_TABLE_USED.
        let state_id = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(window, state_id, 3, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        g.do_tick();
        let pks = drain_packets(&mut rx);

        let mut saw_sound = false;
        for (pid, body) in &pks {
            if *pid == C_LEVEL_EVENT {
                let mut pr = rine_protocol::Reader::new(body);
                if pr.i32().ok() == Some(smithing::SOUND_SMITHING_TABLE_USED) {
                    saw_sound = true;
                }
            }
        }
        assert!(saw_sound, "taking smithing result must broadcast SOUND_SMITHING_TABLE_USED (1044)");

        {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert_eq!(op.grid[0].count, 1, "template shrunk from 2 to 1");
            assert!(op.grid[1].is_empty(), "base consumed");
            assert_eq!(op.grid[2].count, 1, "addition shrunk from 2 to 1");
        }
        let upgraded = g
            .player(slot)
            .unwrap()
            .inv
            .slots
            .iter()
            .find(|s| s.item == neth_chest)
            .expect("netherite chestplate in inventory");
        assert_eq!(upgraded.damage, 15);
        assert_eq!(
            upgraded.component_nbt(crate::components::ids().enchantments).unwrap().get_int_or("minecraft:protection", 0),
            4
        );

        // Put netherite chestplate (invalid base for netherite upgrade) into slot 1 -> hasRecipeError = 1!
        let neth_slot = g
            .player(slot)
            .unwrap()
            .inv
            .slots
            .iter()
            .position(|s| s.item == neth_chest)
            .unwrap();
        let win_slot = Lay::Smithing.from_inv(neth_slot).unwrap() as i16;
        let state_id = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(window, state_id, win_slot, 0, 1);
        click(&mut g, slot, &mut rine_protocol::Reader::new(&pkt)).unwrap();
        g.do_tick();
        let pks = drain_packets(&mut rx);
        let mut saw_err = false;
        for (pid, body) in &pks {
            if *pid == C_CONTAINER_SET_DATA {
                let mut pr = rine_protocol::Reader::new(body);
                let _w = pr.varint().unwrap();
                let k = pr.i16().unwrap();
                let v = pr.i16().unwrap();
                if k == 0 && v == 1 {
                    saw_err = true;
                }
            }
        }
        assert!(saw_err, "invalid 3-slot combination must send hasRecipeError=1 data slot");

        player_left(&mut g, slot);
    }
}

#[cfg(test)]
mod beacon_tests {
    use super::*;
    use crate::components::potion::{EFF_HASTE, EFF_REGENERATION, EFF_SPEED};
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    #[test]
    fn beacon_pyramid_menu_effects_advancements_and_validation() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("beacon-e2e");
        // Unique high-Y position with clear sky above
        let o = BlockPos::new(g.spawn[0] as i32 + 21, 210, g.spawn[2] as i32 + 19);
        let d = &rine_data::get().blocks;
        let beacon_st = d.default_state("minecraft:beacon");
        let iron_st = d.default_state("minecraft:iron_block");
        let air_st = d.default_state("minecraft:air");
        let emerald_id = items::id("minecraft:emerald").unwrap();
        let dirt_id = items::id("minecraft:dirt").unwrap();

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Beaconer"),
            name: "Beaconer".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 3, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Beaconer").unwrap().slot;
        let eid = g.player(slot).unwrap().eid;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.0];
            p.gamemode = 0;
            // Hotbar slot 0 (inv 36) = 1 emerald (count 1 for shift-click into payment slot)
            p.inv.slots[36] = Stack::new(emerald_id, 1);
            // Hotbar slot 1 (inv 37) = 2 emeralds (count > 1 must NOT shift-click into slot 0)
            p.inv.slots[37] = Stack::new(emerald_id, 2);
            // Hotbar slot 2 (inv 38) = 1 dirt (non-payment must be rejected in slot 0)
            p.inv.slots[38] = Stack::new(dirt_id, 1);
        }

        // Wait for chunks covering the 9x9 pyramid around `o` to load
        let needed_chunks: Vec<ChunkPos> = [
            ChunkPos::of_block(o.x - 4, o.z - 4),
            ChunkPos::of_block(o.x + 4, o.z - 4),
            ChunkPos::of_block(o.x - 4, o.z + 4),
            ChunkPos::of_block(o.x + 4, o.z + 4),
        ]
        .into_iter()
        .collect();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if needed_chunks.iter().all(|cp| g.world.chunks.contains_key(cp)) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        // Build full 4-level iron pyramid beneath `o` and place beacon at `o`
        for step in 1..=4 {
            for lx in (o.x - step)..=(o.x + step) {
                for lz in (o.z - step)..=(o.z + step) {
                    g.world.set_block(BlockPos::new(lx, o.y - step, lz), iron_st);
                }
            }
        }
        g.world.set_block(o, beacon_st);

        // Tick until g.tick crosses a multiple of 80 after sky check finishes
        for _ in 0..85 {
            g.do_tick();
            if beacon_data(o).is_some_and(|(lvl, _, _)| lvl == 4) {
                break;
            }
        }
        assert_eq!(beacon_data(o), Some((4, None, None)), "4-level pyramid must activate to level 4");

        // Verify CONSTRUCT_BEACON advancements unlocked for nearby player
        let adv_reg = crate::advancements::registry();
        let create_idx = adv_reg.by_id("minecraft:nether/create_beacon").unwrap();
        let full_idx = adv_reg.by_id("minecraft:nether/create_full_beacon").unwrap();
        let p = g.player(slot).unwrap();
        assert!(p.advancements.is_done(create_idx), "create_beacon advancement");
        assert!(p.advancements.is_done(full_idx), "create_full_beacon advancement");

        // Open BeaconMenu and verify stat + layout
        assert!(open_block(&mut g, slot, o, beacon_st));
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_BEACON)),
            1
        );
        let (window, state_id) = {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert_eq!(op.lay, Lay::Beacon);
            (op.window, op.state_id)
        };

        let make_click = |window: i32, state_id: i32, sslot: i16, button: i8, mode: i32| -> Vec<u8> {
            let mut buf = bytes::BytesMut::new();
            buf.w_varint(window);
            buf.w_varint(state_id);
            buf.w_i16(sslot);
            buf.w_i8(button);
            buf.w_varint(mode);
            buf.w_varint(0);
            buf.w_bool(false);
            buf.to_vec()
        };

        // Shift-click 2 emeralds (hotbar slot 1 -> window slot 29): must NOT move into slot 0
        let w29 = Lay::Beacon.from_inv(37).unwrap() as i16;
        let pkt = make_click(window, state_id, w29, 0, 1);
        click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        assert!(lock_state().open.get(&slot).unwrap().grid[0].is_empty(), "stack of 2 must not quick-move into payment slot");

        // Shift-click 1 emerald (hotbar slot 0 -> window slot 28): MUST move into slot 0
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        let w28 = Lay::Beacon.from_inv(36).unwrap() as i16;
        let pkt = make_click(window, sid, w28, 0, 1);
        click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        assert_eq!(lock_state().open.get(&slot).unwrap().grid[0].item, emerald_id);

        // Select Haste (primary) + Regeneration (secondary) at level 4
        set_beacon(&mut g, slot, Some(EFF_HASTE as i32), Some(EFF_REGENERATION as i32));
        assert!(lock_state().open.get(&slot).unwrap().grid[0].is_empty(), "payment emerald must be consumed");
        assert_eq!(
            beacon_data(o),
            Some((4, Some("minecraft:haste"), Some("minecraft:regeneration")))
        );

        // Advance to next 80-tick pulse -> player receives ambient Haste I + Regeneration I (340 ticks)
        for _ in 0..80 {
            g.do_tick();
        }
        let active = g.cs.effect.active_effects(eid);
        let haste = active.iter().find(|e| e.id == "minecraft:haste").expect("haste applied by beacon");
        assert_eq!(haste.amp, 0);
        assert!(haste.ambient && haste.visible && haste.show_icon);
        assert!(haste.dur >= 260 && haste.dur <= 340, "haste dur={}", haste.dur);
        let regen = active.iter().find(|e| e.id == "minecraft:regeneration").expect("regeneration applied by beacon");
        assert_eq!(regen.amp, 0);
        assert!(regen.ambient);

        // Sending set_beacon without payment item must disconnect the player (vanilla ServerGamePacketListenerImpl)
        assert!(g.player(slot).unwrap().kick.is_none());
        set_beacon(&mut g, slot, Some(EFF_SPEED as i32), None);
        assert!(g.player(slot).is_none(), "missing payment must disconnect player");

        // Clean up beacon and player
        g.world.set_block(o, air_st);
        block_removed(&mut g, o, beacon_st);
        player_left(&mut g, slot);
    }

    #[test]
    fn loom_and_cartography_end_to_end() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("loom-carto-e2e");
        let loom_pos = BlockPos::new(g.spawn[0] as i32 + 5, 100, g.spawn[2] as i32 + 5);
        let carto_pos = BlockPos::new(g.spawn[0] as i32 + 6, 100, g.spawn[2] as i32 + 5);
        let d = &rine_data::get().blocks;
        let loom_st = d.default_state("minecraft:loom");
        let carto_st = d.default_state("minecraft:cartography_table");

        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Weaver"),
            name: "Weaver".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Weaver").unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [loom_pos.x as f64 + 0.5, loom_pos.y as f64, loom_pos.z as f64 + 2.0];
            p.gamemode = 0;
            let mk = |n: &str, c: i32| Stack::new(items::id(n).unwrap(), c);
            p.inv.slots[36] = mk("minecraft:white_banner", 2);
            p.inv.slots[37] = mk("minecraft:blue_dye", 3);
            p.inv.slots[38] = mk("minecraft:flower_banner_pattern", 1);
            p.inv.slots[39] = mk("minecraft:map", 2);
            p.inv.slots[40] = mk("minecraft:paper", 2);
            p.inv.slots[41] = mk("minecraft:glass_pane", 1);
        }

        // Wait for chunk containing loom_pos and carto_pos
        let cp = ChunkPos::of_block(loom_pos.x, loom_pos.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) { p.unacked = 0; }
            g.do_tick();
            if g.world.chunks.contains_key(&cp) { break; }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        g.world.set_block(loom_pos, loom_st);
        g.world.set_block(carto_pos, carto_st);

        let make_click = |window: i32, state_id: i32, sslot: i16, button: i8, mode: i32| -> Vec<u8> {
            let mut buf = bytes::BytesMut::new();
            buf.w_varint(window);
            buf.w_varint(state_id);
            buf.w_i16(sslot);
            buf.w_i8(button);
            buf.w_varint(mode);
            buf.w_varint(0);
            buf.w_bool(false);
            buf.to_vec()
        };

        // --- 1. LoomMenu ---
        assert!(open_block(&mut g, slot, loom_pos, loom_st));
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_LOOM)),
            1
        );
        let window = lock_state().open.get(&slot).unwrap().window;
        // Shift-click banner (inv 36), dye (inv 37), and flower pattern (inv 38) into Loom slots 0, 1, 2
        for inv_i in [36usize, 37, 38] {
            let sid = lock_state().open.get(&slot).unwrap().state_id;
            let ws = Lay::Loom.from_inv(inv_i).unwrap() as i16;
            let pkt = make_click(window, sid, ws, 0, 1);
            click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        }
        // Flower pattern has 1 entry -> auto-selected index 0 and result is ready in slot 3
        {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert_eq!(op.loom.selected, 0);
            assert!(!op.grid[3].is_empty(), "loom result must populate automatically for single pattern");
        }
        // Take result via shift-click on slot 3: consumes 1 banner + 1 dye, preserves pattern item
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(window, sid, 3, 0, 1);
        click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        {
            let st = lock_state();
            let op = st.open.get(&slot).unwrap();
            assert_eq!(op.grid[0].count, 1, "1 banner consumed");
            assert_eq!(op.grid[1].count, 2, "1 dye consumed");
            assert_eq!(op.grid[2].count, 1, "banner pattern item must NOT be consumed");
        }
        let crafted_banner = g.player(slot).unwrap().inv.slots[9..45]
            .iter()
            .find(|s| s.component_nbt(crate::components::ids().banner_patterns).is_some())
            .cloned()
            .expect("crafted patterned banner in inventory");
        assert_eq!(crafted_banner.count, 1);
        close(&mut g, slot, window);

        // --- 2. EmptyMapItem -> filled_map ---
        if let Some(p) = g.player(slot) {
            p.held = 3; // hotbar slot 3 = inv 39 (2 empty maps)
        }
        crate::game::survival::use_item(&mut g, slot, 0, 1);
        let filled_slot = g.player(slot).unwrap().inv.slots[9..45]
            .iter()
            .position(|s| s.item == cartography::filled_map_item_id())
            .expect("filled_map created from EmptyMapItem")
            + 9;
        let orig_map_id = cartography::map_id_of(&g.player(slot).unwrap().inv.slots[filled_slot]).unwrap();
        assert_eq!(g.maps.get(orig_map_id).unwrap().scale, 0);

        // --- 3. CartographyTableMenu: scale map with paper ---
        assert!(open_block(&mut g, slot, carto_pos, carto_st));
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::INTERACT_WITH_CARTOGRAPHY_TABLE)),
            1
        );
        let cwin = lock_state().open.get(&slot).unwrap().window;
        // Shift-click filled_map and paper (inv 40) into slots 0 and 1
        for inv_i in [filled_slot, 40] {
            let sid = lock_state().open.get(&slot).unwrap().state_id;
            let ws = Lay::Cartography.from_inv(inv_i).unwrap() as i16;
            let pkt = make_click(cwin, sid, ws, 0, 1);
            click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        }
        // Result slot 2 has MAP_POST_PROCESSING = SCALE (1)
        assert_eq!(
            lock_state().open.get(&slot).unwrap().grid[2].component_nbt(crate::components::ids().map_post_processing),
            Some(&rine_protocol::nbt::Tag::Int(cartography::MAP_POST_SCALE))
        );
        // Take result (slot 2) -> creates new map_id at scale 1, clears MAP_POST_PROCESSING
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click(cwin, sid, 2, 0, 1);
        click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        let scaled_stack = g.player(slot).unwrap().inv.slots[9..45]
            .iter()
            .find(|s| s.item == cartography::filled_map_item_id() && cartography::map_id_of(s) != Some(orig_map_id))
            .cloned()
            .expect("scaled filled_map in inventory");
        let scaled_id = cartography::map_id_of(&scaled_stack).unwrap();
        assert!(scaled_stack.component_nbt(crate::components::ids().map_post_processing).is_none());
        assert_eq!(g.maps.get(scaled_id).unwrap().scale, 1);



        close(&mut g, slot, cwin);
        player_left(&mut g, slot);
    }

    fn setup_audit_player(tag: &str, name: &str) -> (Game, usize, BlockPos) {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup(tag);
        let origin = BlockPos::new(g.spawn[0] as i32 + 12, 180, g.spawn[2] as i32 + 12);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid(name),
            name: name.into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: tx,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == name).unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [origin.x as f64 + 0.5, origin.y as f64, origin.z as f64 + 2.0];
            p.gamemode = 0;
        }
        let cp = ChunkPos::of_block(origin.x, origin.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) {
                p.unacked = 0;
            }
            g.do_tick();
            if g.world.chunks.contains_key(&cp) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        (g, slot, origin)
    }

    fn make_click_pkt(window: i32, state_id: i32, sslot: i16, button: i8, mode: i32) -> Vec<u8> {
        make_click_with_pred(window, state_id, sslot, button, mode, &[], None)
    }

    fn make_click_with_pred(
        window: i32,
        state_id: i32,
        sslot: i16,
        button: i8,
        mode: i32,
        changed: &[(i16, Option<(u32, i32)>)],
        carried: Option<(u32, i32)>,
    ) -> Vec<u8> {
        let mut w = BytesMut::new();
        w.w_varint(window);
        w.w_varint(state_id);
        w.w_i16(sslot);
        w.w_i8(button);
        w.w_varint(mode);
        w.w_varint(changed.len() as i32);
        for &(idx, stack) in changed {
            w.w_i16(idx);
            match stack {
                None => w.w_bool(false),
                Some((item, count)) => {
                    w.w_bool(true);
                    w.w_varint(item as i32);
                    w.w_varint(count);
                    w.w_varint(0);
                    w.w_varint(0);
                }
            }
        }
        match carried {
            None => w.w_bool(false),
            Some((item, count)) => {
                w.w_bool(true);
                w.w_varint(item as i32);
                w.w_varint(count);
                w.w_varint(0);
                w.w_varint(0);
            }
        }
        w.to_vec()
    }

    fn collect_slot_packets(g: &mut Game, slot: usize) -> Vec<(i32, i16, u32, i32)> {
        let mut out = Vec::new();
        let Some(p) = g.players.get_mut(slot).and_then(|p| p.as_mut()) else { return out };
        let mut dec = rine_protocol::frame::FrameDecoder::default();
        dec.set_compression(crate::out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed));
        for frame in p.out.drain(..) {
            dec.feed(&frame);
            while let Ok(Some(payload)) = dec.next() {
                let mut r = Reader::new(&payload);
                let Ok(pid) = r.varint() else { continue };
                if pid == rine_protocol::ids::play::C_CONTAINER_SET_SLOT {
                    let Ok(win) = r.varint() else { continue };
                    let Ok(_sid) = r.varint() else { continue };
                    let Ok(sidx) = r.i16() else { continue };
                    let Ok(cnt) = r.varint() else { continue };
                    let item = if cnt > 0 { r.varint().unwrap_or(0) as u32 } else { 0 };
                    out.push((win, sidx, item, cnt));
                }
            }
        }
        out
    }

    #[test]
    fn brewing_stand_shift_click_reagent_syncs_mispredicted_slot() {
        let (mut g, slot, pos) = setup_audit_player("brewing-shift-sync", "BrewerSync");
        let stand_st = rine_data::get().blocks.block("minecraft:brewing_stand").unwrap().default_state as u16;
        g.world.set_block(pos, stand_st);

        let wart = items::id("nether_wart").unwrap();
        let blaze = items::id("blaze_powder").unwrap();
        let bottle = items::id("glass_bottle").unwrap();
        if let Some(p) = g.player(slot) {
            p.inv.slots.fill(Stack::EMPTY);
            p.inv.slots[9] = Stack::new(wart, 16);   // BrewingStand slot 5 (main inv)
            p.inv.slots[10] = Stack::new(blaze, 10); // BrewingStand slot 6
            p.inv.slots[11] = Stack::new(bottle, 3); // BrewingStand slot 7
        }

        assert!(open_block(&mut g, slot, pos, stand_st));
        let window = lock_state().open.get(&slot).unwrap().window;
        collect_slot_packets(&mut g, slot);

        // Simulate a client that mispredicted shift-click on slot 5 -> hotbar slot 32
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click_with_pred(
            window,
            sid,
            5,
            0,
            1,
            &[(5, None), (32, Some((wart, 16)))],
            None,
        );
        click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();

        let slot_pkts = collect_slot_packets(&mut g, slot);
        assert!(slot_pkts.iter().any(|&(w, s, it, c)| w == window && s == 3 && it == wart && c == 16), "must sync ingredient slot 3; got {:?}", slot_pkts);
        assert!(slot_pkts.iter().any(|&(w, s, _, c)| w == window && s == 5 && c == 0), "must sync emptied source slot 5");
        assert!(slot_pkts.iter().any(|&(w, s, _, c)| w == window && s == 32 && c == 0), "must clear mispredicted client slot 32 to prevent visual dupe; got {:?}", slot_pkts);

        // Verify strict item conservation on server
        {
            let st = lock_state();
            let bs = st.brewing_stands.get(&(DimensionId::Overworld, pos)).unwrap().to_slot_vec();
            assert_eq!(bs[3], Stack::new(wart, 16));
        }
        assert!(g.player(slot).unwrap().inv.slots[9].is_empty());
        assert!(g.player(slot).unwrap().inv.slots[36].is_empty());

        // Shift-click blaze_powder -> goes to fuel slot 4 first
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click_pkt(window, sid, 6, 0, 1);
        click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        assert_eq!(lock_state().brewing_stands.get(&(DimensionId::Overworld, pos)).unwrap().to_slot_vec()[4], Stack::new(blaze, 10));

        // Shift-click 3 glass bottles -> fills bottle slots 0, 1, 2 with 1 each
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        let pkt = make_click_pkt(window, sid, 7, 0, 1);
        click(&mut g, slot, &mut Reader::new(&pkt)).unwrap();
        {
            let bs = lock_state().brewing_stands.get(&(DimensionId::Overworld, pos)).unwrap().to_slot_vec();
            assert_eq!(bs[0], Stack::new(bottle, 1));
            assert_eq!(bs[1], Stack::new(bottle, 1));
            assert_eq!(bs[2], Stack::new(bottle, 1));
        }

        close(&mut g, slot, window);
        player_left(&mut g, slot);
    }

    #[test]
    fn workstation_dupe_and_desync_audit_all_seven() {
        let (mut g, slot, origin) = setup_audit_player("workstation-audit", "Auditor");

        let sword = items::id("diamond_sword").unwrap();
        let book = items::id("book").unwrap();
        let stone = items::id("stone").unwrap();
        let emerald = items::id("emerald").unwrap();
        let plank = items::id("oak_planks").unwrap();

        // --- 1. Anvil: full inputs shift-click does NOT swap inv<->hotbar; THROW with cursor is no-op ---
        let anvil_pos = origin;
        let anvil_st = rine_data::get().blocks.block("minecraft:anvil").unwrap().default_state as u16;
        g.world.set_block(anvil_pos, anvil_st);
        if let Some(p) = g.player(slot) {
            p.inv.slots[9] = Stack::new(sword, 1);
            p.inv.slots[10] = Stack::new(stone, 4);
            p.inv.slots[11] = Stack::new(plank, 8);
            p.gamemode = 1; // creative so anvil cost is always affordable
        }
        assert!(open_block(&mut g, slot, anvil_pos, anvil_st));
        let awin = lock_state().open.get(&slot).unwrap().window;
        // Shift-click sword into slot 0, stone into slot 1
        for ws in [3i16, 4] {
            let sid = lock_state().open.get(&slot).unwrap().state_id;
            click(&mut g, slot, &mut Reader::new(&make_click_pkt(awin, sid, ws, 0, 1))).unwrap();
        }
        // Both anvil inputs full: shift-clicking slot 5 (inv[11] plank x8) must NOT move to hotbar
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(awin, sid, 5, 0, 1))).unwrap();
        assert_eq!(g.player(slot).unwrap().inv.slots[11], Stack::new(plank, 8), "Anvil full inputs must not shift-move inv->hotbar");
        // Remove stone from slot 1 so renaming slot 0 produces a valid result in slot 2
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(awin, sid, 1, 0, 1))).unwrap();
        // Rename sword so result slot 2 is populated, put item on cursor, then attempt THROW on slot 2
        rename_item(&mut g, slot, "Excalibur");
        assert!(!lock_state().open.get(&slot).unwrap().grid[2].is_empty());
        g.player(slot).unwrap().inv.cursor = Stack::new(plank, 1);
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(awin, sid, 2, 0, 4))).unwrap();
        assert!(!lock_state().open.get(&slot).unwrap().grid[0].is_empty(), "THROW on anvil result with non-empty cursor must be no-op");
        g.player(slot).unwrap().inv.cursor = Stack::EMPTY;
        close(&mut g, slot, awin);
        // Verify items returned without dupe
        let total_swords: i32 = g.player(slot).unwrap().inv.slots.iter().filter(|s| s.item == sword).map(|s| s.count).sum();
        assert_eq!(total_swords, 1);

        // --- 2. EnchantmentMenu: SWAP stack > 1 into max_stack=1 slot 0 syncs fx.give slot ---
        let ench_pos = BlockPos::new(origin.x + 1, origin.y, origin.z);
        let ench_st = rine_data::get().blocks.block("minecraft:enchanting_table").unwrap().default_state as u16;
        g.world.set_block(ench_pos, ench_st);
        if let Some(p) = g.player(slot) {
            p.inv.slots.fill(Stack::EMPTY);
            p.inv.slots[9] = Stack::new(sword, 1);
            p.inv.slots[36] = Stack::new(book, 16); // hotbar 0
        }
        assert!(open_block(&mut g, slot, ench_pos, ench_st));
        let ewin = lock_state().open.get(&slot).unwrap().window;
        // Shift-click sword (slot 2) into enchanting slot 0
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(ewin, sid, 2, 0, 1))).unwrap();
        collect_slot_packets(&mut g, slot);
        // SWAP hotbar 0 (16 books) into slot 0 (1 sword): 1 book goes to slot 0, 15 stay in hotbar 0, sword returned to inv via fx.give
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(ewin, sid, 0, 0, 2))).unwrap();
        let pkts = collect_slot_packets(&mut g, slot);
        assert!(pkts.iter().any(|&(w, _, it, c)| w == ewin && it == sword && c == 1), "fx.give sword must be synced to client");
        close(&mut g, slot, ewin);
        let total_books: i32 = g.player(slot).unwrap().inv.slots.iter().filter(|s| s.item == book).map(|s| s.count).sum();
        let total_swords: i32 = g.player(slot).unwrap().inv.slots.iter().filter(|s| s.item == sword).map(|s| s.count).sum();
        assert_eq!(total_books, 16);
        assert_eq!(total_swords, 1);

        // --- 3. Grindstone & Smithing: THROW with non-empty cursor is no-op; PICKUP_ALL skips result ---
        let gs_pos = BlockPos::new(origin.x + 2, origin.y, origin.z);
        let gs_st = rine_data::get().blocks.block("minecraft:grindstone").unwrap().default_state as u16;
        g.world.set_block(gs_pos, gs_st);
        if let Some(p) = g.player(slot) {
            p.inv.slots.fill(Stack::EMPTY);
            p.inv.slots[9] = Stack::new(sword, 1);
            p.inv.slots[10] = Stack::new(sword, 1);
        }
        assert!(open_block(&mut g, slot, gs_pos, gs_st));
        let gwin = lock_state().open.get(&slot).unwrap().window;
        for ws in [3i16, 4] {
            let sid = lock_state().open.get(&slot).unwrap().state_id;
            click(&mut g, slot, &mut Reader::new(&make_click_pkt(gwin, sid, ws, 0, 1))).unwrap();
        }
        assert!(!lock_state().open.get(&slot).unwrap().grid[2].is_empty());
        g.player(slot).unwrap().inv.cursor = Stack::new(stone, 1);
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(gwin, sid, 2, 0, 4))).unwrap();
        assert!(!lock_state().open.get(&slot).unwrap().grid[0].is_empty(), "Grindstone THROW with cursor must be no-op");
        g.player(slot).unwrap().inv.cursor = Stack::EMPTY;
        close(&mut g, slot, gwin);

        // --- 4. Beacon: offhand SWAP (button=40) syncs window 0 slot 45 ---
        let b_pos = BlockPos::new(origin.x + 3, origin.y, origin.z);
        let b_st = rine_data::get().blocks.block("minecraft:beacon").unwrap().default_state as u16;
        g.world.set_block(b_pos, b_st);
        if let Some(p) = g.player(slot) {
            p.inv.slots.fill(Stack::EMPTY);
            p.inv.slots[45] = Stack::new(emerald, 1);
        }
        assert!(open_block(&mut g, slot, b_pos, b_st));
        let bwin = lock_state().open.get(&slot).unwrap().window;
        collect_slot_packets(&mut g, slot);
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(bwin, sid, 0, 40, 2))).unwrap();
        let pkts = collect_slot_packets(&mut g, slot);
        assert!(pkts.iter().any(|&(w, s, _, c)| w == 0 && s == 45 && c == 0), "Beacon offhand SWAP must sync player offhand slot 45");
        assert_eq!(lock_state().open.get(&slot).unwrap().grid[0], Stack::new(emerald, 1));
        close(&mut g, slot, bwin);

        // --- 5. Crafter: non-interactive result slot 45 rejects all clicks; be_removed closes open menu ---
        let cr_pos = BlockPos::new(origin.x + 4, origin.y, origin.z);
        let cr_st = rine_data::get().blocks.block("minecraft:crafter").unwrap().default_state as u16;
        g.world.set_block(cr_pos, cr_st);
        if let Some(p) = g.player(slot) {
            p.inv.slots.fill(Stack::EMPTY);
            p.inv.slots[9] = Stack::new(plank, 4);
        }
        assert!(open_block(&mut g, slot, cr_pos, cr_st));
        let cwin = lock_state().open.get(&slot).unwrap().window;
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(cwin, sid, 9, 0, 1))).unwrap();
        // Attempt PICKUP / QUICK_MOVE / THROW on Crafter result slot 45 -> must not yield items
        for mode in [0, 1, 4] {
            let sid = lock_state().open.get(&slot).unwrap().state_id;
            click(&mut g, slot, &mut Reader::new(&make_click_pkt(cwin, sid, 45, 0, mode))).unwrap();
        }
        assert!(g.player(slot).unwrap().inv.cursor.is_empty());
        // Removing block entity via /setblock (be_removed) must close the open Crafter menu
        g.world.be_removed.push(cr_pos);
        tick(&mut g, false);
        assert!(!lock_state().open.contains_key(&slot), "be_removed must close open Crafter menu");

        // --- 6. Smithing: result slot rejects placement & THROW with cursor ---
        let sm_pos = BlockPos::new(origin.x + 5, origin.y, origin.z);
        let sm_st = rine_data::get().blocks.block("minecraft:smithing_table").unwrap().default_state as u16;
        g.world.set_block(sm_pos, sm_st);
        let tmpl = items::id("netherite_upgrade_smithing_template").unwrap();
        let ingot = items::id("netherite_ingot").unwrap();
        if let Some(p) = g.player(slot) {
            p.inv.slots.fill(Stack::EMPTY);
            p.inv.slots[9] = Stack::new(tmpl, 1);
            p.inv.slots[10] = Stack::new(sword, 1);
            p.inv.slots[11] = Stack::new(ingot, 1);
        }
        assert!(open_block(&mut g, slot, sm_pos, sm_st));
        let swin = lock_state().open.get(&slot).unwrap().window;
        for ws in [4i16, 5, 6] {
            let sid = lock_state().open.get(&slot).unwrap().state_id;
            click(&mut g, slot, &mut Reader::new(&make_click_pkt(swin, sid, ws, 0, 1))).unwrap();
        }
        assert!(!lock_state().open.get(&slot).unwrap().grid[3].is_empty());
        g.player(slot).unwrap().inv.cursor = Stack::new(stone, 1);
        let sid = lock_state().open.get(&slot).unwrap().state_id;
        click(&mut g, slot, &mut Reader::new(&make_click_pkt(swin, sid, 3, 0, 4))).unwrap();
        assert!(!lock_state().open.get(&slot).unwrap().grid[0].is_empty(), "Smithing THROW with cursor must be no-op");
        g.player(slot).unwrap().inv.cursor = Stack::EMPTY;
        close(&mut g, slot, swin);

        player_left(&mut g, slot);
    }

    #[test]
    fn container_audit_bundle_drag_furnace_shulker_and_merchant_regressions() {
        rine_data::init();
        let mut g = crate::game::redstone::game_tests::setup("audit-reg");
        let origin = BlockPos::new(g.spawn[0] as i32 + 20, 212, g.spawn[2] as i32 + 20);
        let (tx1, _rx1) = tokio::sync::mpsc::unbounded_channel();
        let (_in_tx1, in_rx1) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("Auditor"),
            name: "Auditor".into(),
            properties: Vec::new(),
            info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx1,
            outbound: tx1,
            alive: Arc::new(AtomicBool::new(true)),
            backlog: Arc::new(AtomicUsize::new(0)),
            saved: None,
        });
        g.do_tick();
        let slot = g.players.iter().flatten().find(|p| p.name == "Auditor").unwrap().slot;
        if let Some(p) = g.player(slot) {
            p.pos = [origin.x as f64 + 0.5, origin.y as f64, origin.z as f64 + 2.0];
            p.gamemode = 0;
        }
        let cp = ChunkPos::of_block(origin.x, origin.z);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if let Some(p) = g.player(slot) { p.unacked = 0; }
            g.do_tick();
            if g.world.chunks.contains_key(&cp) { break; }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }

        let stone = items::id("stone").unwrap();
        let plank = items::id("oak_planks").unwrap();
        let log = items::id("oak_log").unwrap();
        let bucket = items::id("bucket").unwrap();
        let shulker = items::id("shulker_box").unwrap();
        let bundle_id = items::id("bundle").unwrap();
        let emerald = items::id("emerald").unwrap();
        let book_id = items::id("written_book").unwrap();

        // 1. Bundle right-click on empty restricted Grindstone / Loom / Cartography slots must reject stone and conserve bundle contents.
        for lay in [Lay::Grindstone, Lay::Loom, Lay::Cartography] {
            let mut win = vec![Stack::EMPTY; lay.work_len()];
            let mut cursor = Stack::new(bundle_id, 1);
            let mut s5 = Stack::new(stone, 5);
            assert_eq!(crate::item_use::bundle::try_insert(&mut cursor, &mut s5), 5);
            let mut drag = Drag::default();
            let mut fx = Fx::default();
            apply_click(lay, &mut win, &mut cursor, &mut drag, 0, 1, 0, false, &mut fx);
            assert!(win[0].is_empty(), "{lay:?} slot 0 must reject stone from bundle right-click");
            let popped = crate::item_use::bundle::remove_one(&mut cursor).expect("stone must remain inside bundle");
            assert_eq!(popped.item, stone);
            assert_eq!(popped.count, 5);
        }

        // 2. Shulker-inside-shulker blocked across PICKUP, QUICK_MOVE, SWAP (hotbar & offhand 40), and QUICK_CRAFT drag.
        {
            let lay = Lay::Store { n: 27, shulker: true };
            let mut win = vec![Stack::EMPTY; lay.work_len()];
            win[27] = Stack::new(shulker, 1); // player inv slot 0
            win[54] = Stack::new(shulker, 1); // hotbar 0 (27 + 27 = 54)
            win[lay.offhand()] = Stack::new(shulker, 1);
            let mut cursor = Stack::new(shulker, 1);
            let mut drag = Drag::default();
            let mut fx = Fx::default();
            // PICKUP into slot 0
            apply_click(lay, &mut win, &mut cursor, &mut drag, 0, 0, 0, false, &mut fx);
            assert!(win[0].is_empty(), "PICKUP shulker into shulker must fail");
            assert_eq!(cursor.item, shulker);
            // QUICK_MOVE from player inv slot 27
            cursor = Stack::EMPTY;
            apply_click(lay, &mut win, &mut cursor, &mut drag, 27, 0, 1, false, &mut fx);
            assert!(win[0..27].iter().all(Stack::is_empty), "QUICK_MOVE shulker into shulker must fail");
            assert_eq!(win[27].item, shulker);
            // SWAP hotbar 0 and offhand 40 into slot 0
            apply_click(lay, &mut win, &mut cursor, &mut drag, 0, 0, 2, false, &mut fx);
            assert!(win[0].is_empty(), "SWAP hotbar shulker into shulker must fail");
            apply_click(lay, &mut win, &mut cursor, &mut drag, 0, 40, 2, false, &mut fx);
            assert!(win[0].is_empty(), "SWAP offhand shulker into shulker must fail");
            // QUICK_CRAFT drag across slots 0 and 1
            cursor = Stack::new(shulker, 2);
            apply_click(lay, &mut win, &mut cursor, &mut drag, -999, 0, 5, false, &mut fx);
            apply_click(lay, &mut win, &mut cursor, &mut drag, 0, 1, 5, false, &mut fx);
            apply_click(lay, &mut win, &mut cursor, &mut drag, 1, 1, 5, false, &mut fx);
            apply_click(lay, &mut win, &mut cursor, &mut drag, -999, 2, 5, false, &mut fx);
            assert!(win[0].is_empty() && win[1].is_empty(), "QUICK_CRAFT drag shulker into shulker must fail");
            assert_eq!(cursor.count, 2);
        }

        // 3. Creative-clone QUICK_CRAFT drag (ty=2) started in creative then ended in survival must NOT dupe items.
        {
            let mut win = vec![Stack::EMPTY; Lay::Inv.work_len()];
            let mut cursor = Stack::new(emerald, 1);
            let mut drag = Drag::default();
            let mut fx = Fx::default();
            // Header 0 (ty=2 -> button = 2<<2 | 0 = 8) in creative
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, -999, 8, 5, true, &mut fx);
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 9, 9, 5, true, &mut fx);
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 10, 9, 5, true, &mut fx);
            // Switched to survival before header 2 (button = 2<<2 | 2 = 10)
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, -999, 10, 5, false, &mut fx);
            assert!(win[9].is_empty() && win[10].is_empty(), "creative clone drag ended in survival must not dupe");
            assert_eq!(cursor.count, 1);
        }

        // 4. Crafting result taken into a bundle records fx.crafted and consumes grid input exactly once.
        {
            let mut win = vec![Stack::EMPTY; Lay::Inv.work_len()];
            win[1] = Stack::new(log, 1);
            refresh(Lay::Inv, &mut win);
            assert_eq!(win[0].item, plank);
            assert_eq!(win[0].count, 4);
            let mut cursor = Stack::new(bundle_id, 1);
            let mut drag = Drag::default();
            let mut fx = Fx::default();
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 0, 0, 0, false, &mut fx);
            assert!(win[1].is_empty(), "craft input must be consumed");
            assert_eq!(fx.crafted.len(), 1, "bundle take from crafting result must record fx.crafted");
            assert_eq!(fx.crafted[0].0, plank);
            let popped = crate::item_use::bundle::remove_one(&mut cursor).unwrap();
            assert_eq!((popped.item, popped.count), (plank, 4));
        }

        // 5. FurnaceFuelSlot accepts empty bucket (max stack 1) and furnace_tick preserves stored_xp when empty.
        {
            let lay = Lay::Furnace(Fk::Furnace);
            let mut win = vec![Stack::EMPTY; lay.work_len()];
            let mut cursor = Stack::new(bucket, 4);
            let mut drag = Drag::default();
            let mut fx = Fx::default();
            apply_click(lay, &mut win, &mut cursor, &mut drag, 1, 0, 0, false, &mut fx);
            assert_eq!(win[1], Stack::new(bucket, 1), "empty bucket must be placeable in furnace fuel slot with max stack 1");
            assert_eq!(cursor, Stack::new(bucket, 3), "remaining buckets must stay on cursor");

            let f_pos = BlockPos::new(origin.x + 1, origin.y, origin.z);
            let f_st = rine_data::get().blocks.block("minecraft:furnace").unwrap().default_state as u16;
            g.world.set_block(f_pos, f_st);
            {
                let mut st = lock_state();
                let mut f = Furnace::new(Fk::Furnace);
                f.stored_xp = 3.5;
                st.furnaces.insert((DimensionId::Overworld, f_pos), f);
            }
            tick(&mut g, true);
            assert!(
                lock_state()
                    .furnaces
                    .get(&(DimensionId::Overworld, f_pos))
                    .is_some_and(|f| (f.stored_xp - 3.5).abs() < 1e-5),
                "empty furnace with stored_xp must not be evicted on furnace_tick"
            );
            block_removed(&mut g, f_pos, f_st);
        }

        // 6. Merchant: offhand SWAP (button=40) syncs window 0 slot 45, and entity removal closes menu & returns payment items.
        {
            let v_ty = rine_data::get().entities.id("villager").unwrap() as u16;
            let meid = entity::spawn_mob(&mut g, v_ty, [origin.x as f64 + 1.5, origin.y as f64, origin.z as f64 + 1.5]);
            if let Some(si) = g.entities.slot_of(meid) {
                if let entity::Kind::Mob(m) = &mut g.entities.list[si].kind {
                    let ms = m.merchant.get_or_insert_with(|| Box::new(crate::trading::MerchantState::new_villager(0)));
                    ms.offers = Some(vec![crate::trading::MerchantOffer::new(
                        crate::trading::ItemCost::new(emerald, 1),
                        None,
                        Stack::new(stone, 4),
                        12,
                        2,
                        0.05,
                    )]);
                }
            }
            if let Some(p) = g.player(slot) {
                p.inv.slots.fill(Stack::EMPTY);
                p.inv.slots[45] = Stack::new(emerald, 3);
            }
            assert!(open_merchant(&mut g, slot, meid));
            let mwin = lock_state().open.get(&slot).unwrap().window;
            collect_slot_packets(&mut g, slot);
            let sid = lock_state().open.get(&slot).unwrap().state_id;
            // SWAP offhand (button=40) into merchant payment slot 0
            click(&mut g, slot, &mut Reader::new(&make_click_pkt(mwin, sid, 0, 40, 2))).unwrap();
            let pkts = collect_slot_packets(&mut g, slot);
            assert!(
                pkts.iter().any(|&(w, s, _, c)| w == 0 && s == 45 && c == 0),
                "Merchant offhand SWAP must sync player offhand slot 45"
            );
            assert_eq!(lock_state().open.get(&slot).unwrap().grid[0], Stack::new(emerald, 3));

            // Remove merchant entity completely from g.entities -> tick must close menu & return all 3 emeralds!
            if let Some(si) = g.entities.slot_of(meid) {
                g.entities.list[si].removed = true;
            }
            // Clear pending outbound before do_tick (setup_audit_player drops rx) and keep player alive.
            if let Some(p) = g.player(slot) {
                p.out.clear();
            }
            g.do_tick();
            assert!(g.entities.get(meid).is_none(), "removed merchant must be pruned from g.entities");
            assert!(!lock_state().open.contains_key(&slot), "removed merchant entity must close open MerchantMenu in tick");
            let total_emeralds: i32 = g.player(slot).unwrap().inv.slots.iter().filter(|s| s.item == emerald).map(|s| s.count).sum();
            assert_eq!(total_emeralds, 3, "payment emeralds must be returned cleanly without loss or duplication");
        }

        // 7. Lectern: 2 viewers open LecternMenu, first takes book, second cannot dupe it.
        {
            if let Some(p) = g.player(slot) {
                p.out.clear();
            }
            let (tx2, _rx2) = tokio::sync::mpsc::unbounded_channel();
            let (_in_tx2, in_rx2) = crossbeam_channel::unbounded();
            let _ = g.shared.new_players.send(crate::net::NewPlayer {
                uuid: crate::net::offline_uuid("Reader2"),
                name: "Reader2".into(),
                properties: Vec::new(),
                info: crate::net::ClientInfo { view_distance: 2, ..Default::default() },
                addr: "127.0.0.1:2".parse().unwrap(),
                inbound: in_rx2,
                outbound: tx2,
                alive: Arc::new(AtomicBool::new(true)),
                backlog: Arc::new(AtomicUsize::new(0)),
                saved: None,
            });
            g.do_tick();
            let slot2 = g.players.iter().flatten().find(|p| p.name == "Reader2").unwrap().slot;
            let l_pos = BlockPos::new(origin.x + 2, origin.y, origin.z);
            let l_st = rine_data::get().blocks.block("minecraft:lectern").unwrap().default_state as u16;
            let l_with_book = rine_data::get().blocks.with_prop(l_st, "has_book", "true").unwrap_or(l_st);
            g.world.set_block(l_pos, l_with_book);
            {
                let mut st = lock_state();
                let mut lec = Lectern::new();
                lec.set_book(Stack::new(book_id, 1));
                st.lecterns.insert((DimensionId::Overworld, l_pos), lec);
            }
            if let Some(p) = g.player(slot) { p.inv.slots.fill(Stack::EMPTY); }
            if let Some(p) = g.player(slot2) { p.inv.slots.fill(Stack::EMPTY); }
            assert!(interact_lectern(&mut g, slot, 36, true, l_pos, l_with_book, &Stack::EMPTY));
            assert!(interact_lectern(&mut g, slot2, 36, true, l_pos, l_with_book, &Stack::EMPTY));
            let w1 = lock_state().open.get(&slot).unwrap().window;
            let w2 = lock_state().open.get(&slot2).unwrap().window;
            assert!(click_lectern_button(&mut g, slot, w1, lectern::BUTTON_TAKE_BOOK));
            assert!(!click_lectern_button(&mut g, slot2, w2, lectern::BUTTON_TAKE_BOOK), "second viewer must not take book after first");
            let b1: i32 = g.player(slot).unwrap().inv.slots.iter().filter(|s| s.item == book_id).map(|s| s.count).sum();
            let b2: i32 = g.player(slot2).unwrap().inv.slots.iter().filter(|s| s.item == book_id).map(|s| s.count).sum();
            assert_eq!(b1 + b2, 1, "lectern book must never be duplicated across 2 viewers");
            player_left(&mut g, slot2);
        }

        // 8. Hopper partial item-entity suck: sets cooldown=8, marks chunk dirty, conserves items.
        {
            let h_pos = BlockPos::new(origin.x + 4, origin.y, origin.z);
            let h_st = rine_data::get().blocks.block("minecraft:hopper").unwrap().default_state as u16;
            let h_st = rine_data::get().blocks.with_prop(h_st, "facing", "down").unwrap_or(h_st);
            let h_st = rine_data::get().blocks.with_prop(h_st, "enabled", "true").unwrap_or(h_st);
            g.world.set_block(h_pos.offset(0, 1, 0), 0);
            g.world.set_block(h_pos, h_st);
            set_block_items(
                &mut g,
                h_pos,
                vec![
                    Stack::new(stone, 64),
                    Stack::new(stone, 64),
                    Stack::new(stone, 64),
                    Stack::new(stone, 64),
                    Stack::new(stone, 63),
                ],
            );
            let h_cp = ChunkPos::new(h_pos.x >> 4, h_pos.z >> 4);
            g.do_tick();
            if let Some(ch) = g.world.chunks.get_mut(&h_cp) {
                ch.chunk.dirty = false;
            }
            entity::spawn_item(&mut g, [h_pos.x as f64 + 0.5, h_pos.y as f64 + 1.0, h_pos.z as f64 + 0.5], [0.0; 3], Stack::new(stone, 10), 0);
            g.do_tick();
            let after = block_items(h_pos).unwrap();
            assert_eq!(after[4].count, 64, "hopper must have sucked 1 stone into slot 4");
            let ground_count: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
                entity::Kind::Item { stack, .. } if !e.removed && stack.item == stone => Some(stack.count),
                _ => None,
            }).sum();
            assert_eq!(ground_count, 9, "remaining 9 stones must stay on ground (zero dupe/loss)");
            let cooldown = lock_state().hoppers.get(&(DimensionId::Overworld, h_pos)).map(|h| h.cooldown).unwrap_or(-1);
            assert_eq!(cooldown, 8, "partial item-entity suck must set hopper transfer cooldown to 8");
            assert!(g.world.chunks.get(&h_cp).is_some_and(|ch| ch.chunk.dirty), "partial item-entity suck must mark chunk dirty");
            block_removed(&mut g, h_pos, h_st);
        }

        // 9. Crafting result right-click takes full stack; Q drops full craft; Ctrl+Q loops crafts.
        {
            let log = rine_data::get().items.by_name("minecraft:oak_log").unwrap().id;
            let planks = rine_data::get().items.by_name("minecraft:oak_planks").unwrap().id;
            let mut win = vec![Stack::EMPTY; Lay::Inv.work_len()];
            win[1] = Stack::new(log, 3);
            refresh(Lay::Inv, &mut win);
            assert_eq!((win[0].item, win[0].count), (planks, 4));

            // Right-click (button=1) with empty cursor takes full 4 planks, not 2
            let mut cursor = Stack::EMPTY;
            let mut drag = Drag::default();
            let mut fx = Fx::default();
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 0, 1, 0, false, &mut fx);
            assert_eq!((cursor.item, cursor.count), (planks, 4), "right-click on result takes full stack");
            assert_eq!(win[1].count, 2);

            // Q (mode=4, button=0) drops full 4 planks for 1 craft
            cursor = Stack::EMPTY;
            fx = Fx::default();
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 0, 0, 4, false, &mut fx);
            assert_eq!(fx.throw.len(), 1);
            assert_eq!((fx.throw[0].item, fx.throw[0].count), (planks, 4));
            assert_eq!(win[1].count, 1);

            // Ctrl+Q (mode=4, button=1) loops crafting & dropping all remaining crafts
            win[1] = Stack::new(log, 3);
            refresh(Lay::Inv, &mut win);
            fx = Fx::default();
            apply_click(Lay::Inv, &mut win, &mut cursor, &mut drag, 0, 1, 4, false, &mut fx);
            assert_eq!(fx.throw.len(), 3);
            assert!(fx.throw.iter().all(|s| s.item == planks && s.count == 4));
            assert!(win[1].is_empty());
        }

        // 10. Crafting table map extending post-processes map_post_processing -> new scaled map id.
        {
            let orig = cartography::create_map_stack(&mut g.maps, 0, 0, 0, true, false, DimensionId::Overworld);
            let orig_id = cartography::map_id_of(&orig).unwrap();
            let paper = Stack::new(rine_data::get().items.by_name("minecraft:paper").unwrap().id, 1);
            let mut win = vec![Stack::EMPTY; Lay::Table.work_len()];
            for i in 1..=9 {
                win[i] = if i == 5 { orig.clone() } else { paper.clone() };
            }
            refresh(Lay::Table, &mut win);
            assert!(map_extend_allowed(&win[0], &g.maps));
            let mut cursor = Stack::EMPTY;
            let mut drag = Drag::default();
            let mut fx = Fx::default();
            apply_click(Lay::Table, &mut win, &mut cursor, &mut drag, 0, 0, 0, false, &mut fx);
            post_process_crafted_maps(Lay::Table, &mut win, &mut cursor, &mut fx, &mut g.maps);
            let new_id = cartography::map_id_of(&cursor).expect("post-processed map id");
            assert_ne!(new_id, orig_id);
            assert_eq!(g.maps.get(new_id).unwrap().scale, 1);
            assert!(cursor.component_nbt(crate::components::ids().map_post_processing).is_none());
        }

        player_left(&mut g, slot);
    }
}
