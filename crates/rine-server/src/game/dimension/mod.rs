//! Multi-dimension orchestration: vanilla 26.3 Overworld, Nether, and End
//! lifecycle, `C_LOGIN` / `C_RESPAWN` packets, cross-dimension player & entity
//! teleportation, portals, and the Ender Dragon fight.

pub mod dragon;
pub mod gateway;
pub mod portal;
#[cfg(test)]
mod portal_tests;
#[cfg(test)]
mod tests;

use super::Game;
use crate::out;
use bytes::BytesMut;
use rine_protocol::Writer;
use rine_world::{ChunkPos, DimensionId};

/// `ClientboundRespawnPacket.KEEP_ALL_DATA` (portal travel / End credits return)
pub const KEEP_ALL_DATA: u8 = 3;

/// Level event `SOUND_PORTAL_TRAVEL` (`LevelEvent.SOUND_PORTAL_TRAVEL = 1032`).
const LEVEL_EVENT_PORTAL_TRAVEL: i32 = 1032;

/// Pre-resolved per-dimension registry ids (`dimension_type`, `world_clock`, and datapack `WorldDimensions`).
#[derive(Clone, Debug)]
pub struct DimMeta {
    pub dim_type_ids: [u32; DimensionId::COUNT],
    pub clock_ids: [Vec<u32>; DimensionId::COUNT],
    pub hashed_seed: i64,
    pub world_dimensions: rine_world::dim::WorldDimensions,
}

impl DimMeta {
    pub fn new(world_seed: i64) -> Self {
        Self::with_dimensions(world_seed, rine_world::dim::WorldDimensions::default())
    }

    pub fn for_world(world_seed: i64, world_dir: &str) -> Self {
        Self::with_dimensions(world_seed, rine_world::dim::WorldDimensions::load_from_world(std::path::Path::new(world_dir)))
    }

    fn with_dimensions(world_seed: i64, world_dimensions: rine_world::dim::WorldDimensions) -> Self {
        let regs = &rine_data::get().registries;
        let dim_reg = regs.synced("minecraft:dimension_type");
        let clk_reg = regs.synced("minecraft:world_clock");
        let mut dim_type_ids = [0u32; DimensionId::COUNT];
        let mut clock_ids: [Vec<u32>; DimensionId::COUNT] = Default::default();
        for dim in DimensionId::ALL {
            let idx = dim.index();
            dim_type_ids[idx] = dim_reg.id(dim.dim_type_key()).unwrap_or(0);
            if let Some(ck) = dim.default_clock_key() {
                clock_ids[idx] = clk_reg.id(ck).into_iter().collect();
            }
        }
        Self {
            dim_type_ids,
            clock_ids,
            // Vanilla `BiomeManager.obfuscateSeed`: first 8 bytes (LE) of SHA-256(seed.to_le_bytes()).
            hashed_seed: rine_worldgen::overworld::biome::obfuscate_seed(world_seed),
            world_dimensions,
        }
    }

    /// Resolves a built-in or custom datapack `<ns>:<dim>` entry from `WorldDimensions`.
    #[inline]
    pub fn resolve_dimension(&self, key: &str) -> Option<(&rine_world::dim::LevelStem, &rine_world::dim::DimensionTypeDef)> {
        self.world_dimensions.get(key)
    }

    #[inline]
    pub fn dim_type_id(&self, dim: DimensionId) -> u32 {
        self.dim_type_ids[dim.index()]
    }

    #[inline]
    pub fn clocks(&self, dim: DimensionId) -> &[u32] {
        &self.clock_ids[dim.index()]
    }
}

/// Optional flags for `CommonPlayerSpawnInfo` (`previousGameType`, `isDebug`, `isFlat`, `lastDeathLocation`).
#[derive(Clone, Copy, Debug, Default)]
pub struct SpawnInfoFlags {
    pub previous_gamemode: Option<u8>,
    pub is_debug: bool,
    pub is_flat: bool,
    pub last_death_location: Option<(DimensionId, rine_protocol::BlockPos)>,
}

/// Extra flags for `ClientboundLoginPacket` (`isHardcore`, `reducedDebugInfo`, `showDeathScreen`, `doLimitedCrafting`).
#[derive(Clone, Copy, Debug)]
pub struct LoginFlags {
    pub is_hardcore: bool,
    pub reduced_debug_info: bool,
    pub show_death_screen: bool,
    pub do_limited_crafting: bool,
    pub enforces_secure_chat: bool,
    pub spawn: SpawnInfoFlags,
}

impl Default for LoginFlags {
    fn default() -> Self {
        Self {
            is_hardcore: false,
            reduced_debug_info: false,
            show_death_screen: true,
            do_limited_crafting: false,
            enforces_secure_chat: false,
            spawn: SpawnInfoFlags::default(),
        }
    }
}

/// Writes `CommonPlayerSpawnInfo` (vanilla 26.3 `CommonPlayerSpawnInfo.STREAM_CODEC`).
pub fn write_common_spawn_info(
    b: &mut BytesMut,
    meta: &DimMeta,
    dim: DimensionId,
    gamemode: u8,
    portal_cooldown: i32,
) {
    write_common_spawn_info_with(b, meta, dim, gamemode, portal_cooldown, SpawnInfoFlags::default());
}

/// Writes `CommonPlayerSpawnInfo` with explicit `SpawnInfoFlags` (`previousGameType`, `lastDeathLocation`, etc.).
pub fn write_common_spawn_info_with(
    b: &mut BytesMut,
    meta: &DimMeta,
    dim: DimensionId,
    gamemode: u8,
    portal_cooldown: i32,
    flags: SpawnInfoFlags,
) {
    b.w_varint(meta.dim_type_id(dim) as i32);
    b.w_str(dim.key());
    b.w_i64(meta.hashed_seed);
    b.w_varint(gamemode as i32);
    // Vanilla `GameType.OPTIONAL_STREAM_CODEC` (`ByteBufCodecs.OPTIONAL_VAR_INT`): None => 0, Some(id) => id + 1.
    b.w_varint(flags.previous_gamemode.map_or(0, |gm| gm as i32 + 1));
    b.w_bool(flags.is_debug);
    b.w_bool(flags.is_flat);
    match flags.last_death_location {
        Some((death_dim, pos)) => {
            b.w_bool(true);
            b.w_str(death_dim.key());
            b.w_pos(pos);
        }
        None => b.w_bool(false),
    }
    b.w_varint(portal_cooldown.max(0));
    b.w_varint(dim.sea_level());
}

/// Writes `ClientboundLoginPacket` listing all 3 vanilla dimensions and spawning into `dim`.
pub fn write_login_body(
    b: &mut BytesMut,
    meta: &DimMeta,
    eid: i32,
    dim: DimensionId,
    max_players: i32,
    view: i32,
    sim_dist: i32,
    gamemode: u8,
    portal_cooldown: i32,
    online_mode: bool,
) {
    write_login_body_with(b, meta, eid, dim, max_players, view, sim_dist, gamemode, portal_cooldown, online_mode, LoginFlags::default());
}

/// Writes `ClientboundLoginPacket` with full vanilla `LoginFlags` (`isHardcore`, gamerule flags, `SpawnInfoFlags`).
#[allow(clippy::too_many_arguments)]
pub fn write_login_body_with(
    b: &mut BytesMut,
    meta: &DimMeta,
    eid: i32,
    dim: DimensionId,
    max_players: i32,
    view: i32,
    sim_dist: i32,
    gamemode: u8,
    portal_cooldown: i32,
    online_mode: bool,
    flags: LoginFlags,
) {
    b.w_i32(eid);
    b.w_bool(flags.is_hardcore);
    let custom_keys = meta.world_dimensions.custom_keys();
    b.w_varint((DimensionId::COUNT + custom_keys.len()) as i32);
    for d in DimensionId::ALL {
        b.w_str(d.key());
    }
    for key in custom_keys {
        b.w_str(key);
    }
    b.w_varint(max_players);
    b.w_varint(view);
    b.w_varint(sim_dist);
    b.w_bool(flags.reduced_debug_info);
    b.w_bool(flags.show_death_screen);
    b.w_bool(flags.do_limited_crafting);
    write_common_spawn_info_with(b, meta, dim, gamemode, portal_cooldown, flags.spawn);
    b.w_bool(online_mode);
    b.w_bool(flags.enforces_secure_chat);
}

/// Builds `ClientboundRespawnPacket` (`CommonPlayerSpawnInfo` + `dataToKeep`).
pub fn respawn_packet(
    meta: &DimMeta,
    dim: DimensionId,
    gamemode: u8,
    portal_cooldown: i32,
    data_to_keep: u8,
) -> BytesMut {
    respawn_packet_with(meta, dim, gamemode, portal_cooldown, data_to_keep, SpawnInfoFlags::default())
}

/// Builds `ClientboundRespawnPacket` with explicit `SpawnInfoFlags`.
pub fn respawn_packet_with(
    meta: &DimMeta,
    dim: DimensionId,
    gamemode: u8,
    portal_cooldown: i32,
    data_to_keep: u8,
    flags: SpawnInfoFlags,
) -> BytesMut {
    rine_protocol::frame::packet(rine_protocol::ids::play::C_RESPAWN, |b| {
        write_common_spawn_info_with(b, meta, dim, gamemode, portal_cooldown, flags);
        b.w_i8(data_to_keep as i8);
    })
}

/// Cross-dimension player transition matching vanilla `ServerPlayer.teleport` packet sequence.
/// Also handles same-dimension respawn when `force_respawn` is true (e.g. death respawn).
pub fn change_dimension(
    g: &mut Game,
    slot: usize,
    target_dim: DimensionId,
    pos: [f64; 3],
    yaw: f32,
    pitch: f32,
    data_to_keep: u8,
    play_portal_sound: bool,
    force_respawn: bool,
) {
    let Some((old_dim, eid, gm, prev_gm, last_death, op_level, old_loaded, portal_cd)) =
        g.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let old_loaded: Vec<ChunkPos> = p.loaded.iter().copied().collect();
            (p.dim, p.eid, p.gamemode, p.previous_gamemode, p.last_death_location, g.op_level_of(&p.name), old_loaded, p.portal_cooldown)
        })
    else {
        return;
    };

    if old_dim == target_dim && !force_respawn {
        if let Some(p) = g.player(slot) {
            p.fall_distance = 0.0;
            p.vel = [0.0; 3];
            p.teleport(pos[0], pos[1], pos[2], yaw, pitch);
            if play_portal_sound {
                p.send(out::level_event(
                    LEVEL_EVENT_PORTAL_TRAVEL,
                    rine_protocol::BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32),
                    0,
                ));
            }
        }
        return;
    }

    // 1. Remove player from old dimension's chunk viewers and despawn from old-dimension trackers.
    let tick = g.tick;
    let old_world = g.dim_world_mut(old_dim);
    for cp in &old_loaded {
        old_world.remove_viewer(*cp, slot, tick);
    }
    let rm_frame = out::frame(out::remove_entities(&[eid]));
    for (s, other) in g.players.iter_mut().enumerate() {
        let Some(o) = other.as_mut() else { continue };
        if s != slot && o.tracked.remove(&eid) {
            o.out.push(rm_frame.clone());
        }
    }

    // Remove End dragon boss bar when leaving The End.
    if old_dim == DimensionId::End && target_dim != DimensionId::End {
        g.dragon_fight.remove_player(g.players[slot].as_mut());
    }
    // Vanilla `Entity.removeAfterChangingDimensions` / `Leashable`: detach entities leashed to this player in `old_dim`.
    if let Some(player_uuid) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| p.uuid) {
        release_leashes_held_by_player(g, player_uuid, old_dim);
    }

    // 2. Ensure target destination chunk exists so the player lands safely on solid ground.
    let target_cp = ChunkPos::of_block(pos[0].floor() as i32, pos[2].floor() as i32);
    g.dim_world_mut(target_dim).ensure_chunk(target_cp, tick);

    // 3. Update player state and emit vanilla `ServerPlayer.teleport` packet sequence.
    let diff_frame = super::cmd::commands::world::difficulty_frame(g);
    let spawn_frame = super::cmd::commands::world::default_spawn_frame(g);
    let spawn_flags = SpawnInfoFlags {
        previous_gamemode: prev_gm,
        is_debug: g.world.generator.is_debug(),
        is_flat: g.world.generator.is_flat(),
        last_death_location: last_death,
    };
    let respawn_pkt = respawn_packet_with(&g.dim_meta, target_dim, gm, portal_cd, data_to_keep, spawn_flags);
    let (clk_time, clk_rate) = super::cmd::commands::world::dim_clock_state(g, target_dim);
    let time_pkt = out::set_time(g.tick as i64, clk_time, g.dim_meta.clocks(target_dim), clk_rate);
    let xp_snap = super::cmd::commands::experience::snapshot(g, eid);
    let xp_pkt = super::cmd::commands::experience::set_packet(xp_snap.0, xp_snap.1, xp_snap.2);

    if old_dim == DimensionId::Overworld && target_dim == DimensionId::Nether {
        if let Some(p) = g.player(slot) {
            p.entered_nether_pos = Some(p.pos);
        }
    }

    if let Some(p) = g.player(slot) {
        p.dim = target_dim;
        p.loaded.clear();
        p.queue.clear();
        p.stream_prev = None;
        p.stream_dirty = true;
        p.tracked.clear();
        p.vis_chunk = None;
        p.unacked = 0;
        p.max_unacked = 1;
        p.fall_distance = 0.0;
        p.vel = [0.0; 3];
        p.in_portal_this_tick = false;
        p.portal_entry = None;
        p.portal_ticks = 0;
        p.won_game = false;

        // Core respawn + difficulty + permissions
        p.send(respawn_pkt);
        p.send_frame(diff_frame);
        p.send(out::entity_event(eid, 24 + op_level as i8));

        // Position + waiting for chunks + chunk cache center
        p.teleport(pos[0], pos[1], pos[2], yaw, pitch);
        p.send(out::game_event(13, 0.0));
        let c = p.chunk();
        p.center = c;
        p.send(out::chunk_center(c.x, c.z));

        // Abilities, time, default spawn, health, XP, inventory, held slot
        let ab = p.abilities_packet();
        p.send(ab);
        p.send(time_pkt);
        p.send_frame(spawn_frame);
        p.send(out::set_health(p.health, p.food, p.saturation));
        p.send(xp_pkt);
        let inv = p.inventory_packet();
        p.send(inv);
        p.send(out::set_held_slot(p.held as i32));

        // Weather sync: dimensions with weather restore rain/thunder; Nether & End clear weather.
        if !super::cmd::commands::world::dim_can_have_weather(target_dim) {
            p.send(out::game_event(2, 0.0)); // ClientboundGameEventPacket.STOP_RAINING = 2
            p.send(out::game_event(7, 0.0)); // RAIN_LEVEL_CHANGE 0
            p.send(out::game_event(8, 0.0)); // THUNDER_LEVEL_CHANGE 0
        }

        if play_portal_sound {
            p.send(out::level_event(
                LEVEL_EVENT_PORTAL_TRAVEL,
                rine_protocol::BlockPos::new(pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32),
                0,
            ));
        }
    }

    // Re-sync weather (Overworld) and border and active effects.
    if target_dim == DimensionId::Overworld {
        super::cmd::commands::world::sync_weather_to(g, slot);
    }
    super::cmd::commands::world::sync_border_to(g, slot);
    super::cmd::commands::effect::resend_active(g, slot);
    super::track::equipment_changed(g, slot);
    super::track::flags_changed(g, slot);

    // Pre-request immediate 3x3 around destination so streaming starts on this very tick.
    let w = g.dim_world_mut(target_dim);
    for dx in -1..=1 {
        for dz in -1..=1 {
            w.request(ChunkPos::new(target_cp.x + dx, target_cp.z + dz));
        }
    }

    // Trigger changed_dimension + location advancements (`story/enter_the_nether`, `story/enter_the_end`, `nether/root`, `end/root`).
    if old_dim != target_dim {
        check_dimension_advancements(g, slot, old_dim, target_dim);
    }

    // If entering The End, initialize dragon fight state immediately.
    if target_dim == DimensionId::End {
        dragon::on_player_enter_end(g);
    }
}

/// Vanilla 26.3 `Entity.getDimensionChangingDelay()` (`Entity.java:3705`, `Player.java:414`,
/// `VehicleEntity.java:139`, `Projectile.java:548`).
pub(crate) fn dimension_changing_delay(g: &Game, e: &super::entity::Ent) -> i32 {
    use super::entity::Kind;
    match &e.kind {
        Kind::Boat(_) | Kind::Minecart(_) => 10,
        Kind::Arrow { .. } | Kind::Throwable { .. } | Kind::HurtingProj { .. } | Kind::SpecialProj { .. } => 2,
        _ => {
            let first_is_player = g
                .entities
                .passengers
                .get(&e.eid)
                .and_then(|ps| ps.first().copied())
                .is_some_and(|peid| g.players.iter().flatten().any(|p| p.eid == peid));
            if first_is_player { 10 } else { 300 }
        }
    }
}

/// Vanilla 26.3 `Entity.canTeleport(from, to)` (`Entity.java:4450-4461`): blocks vehicles
/// carrying an uncredited `ServerPlayer` passenger from leaving The End via End Portal.
pub(crate) fn can_teleport_tree(g: &Game, root_eid: i32, from_dim: DimensionId, to_dim: DimensionId) -> bool {
    if from_dim != DimensionId::End || to_dim != DimensionId::Overworld {
        return true;
    }
    let mut stack = vec![root_eid];
    let mut i = 0;
    while i < stack.len() && stack.len() < 32 {
        let cur = stack[i];
        i += 1;
        if let Some(plist) = g.entities.passengers.get(&cur) {
            for &peid in plist {
                if g.players.iter().flatten().any(|p| p.eid == peid && !p.seen_credits) {
                    return false;
                }
                if !stack.contains(&peid) {
                    stack.push(peid);
                }
            }
        }
    }
    true
}

fn spawn_lead_drop(g: &mut Game, dim: DimensionId, pos: [f64; 3]) {
    if !g.rules.bool("entity_drops") {
        return;
    }
    static LEAD_ITEM: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    static ITEM_TY: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    let lead_id = *LEAD_ITEM.get_or_init(|| rine_data::get().items.by_name("lead").map_or(0, |i| i.id));
    let item_ty = *ITEM_TY.get_or_init(|| rine_data::get().entities.id("item").unwrap_or(0) as u16);
    if lead_id == 0 {
        return;
    }
    let eid = g.alloc_eid();
    let mut item = super::entity::Ent::new(
        eid,
        uuid::Uuid::new_v4(),
        item_ty,
        super::entity::Kind::Item { stack: crate::stack::Stack::new(lead_id, 1), pickup_delay: 10, health: 5 },
        [pos[0], pos[1] + 0.25, pos[2]],
        [0.0, 0.1, 0.0],
    );
    item.dim = dim;
    g.entities.spawn(item);
}

/// Detaches any Vanilla 26.3 `"leash"` / legacy `"Leash"` NBT on `eid`, emitting
/// `C_SET_ENTITY_LINK(eid, 0)` and dropping a `minecraft:lead` item in `old_dim`.
fn drop_entity_leash(g: &mut Game, eid: i32, old_dim: DimensionId, old_pos: [f64; 3]) {
    let mut was_leashed = false;
    if let Some(meta) = g.ent_meta.get_mut(&eid) {
        if let Some(rine_protocol::nbt::Tag::Compound(entries)) = meta.extra.as_mut() {
            let before = entries.len();
            entries.retain(|(k, _)| k != "leash" && k != "Leash");
            was_leashed = entries.len() != before;
        }
    }
    if was_leashed {
        let unlink = super::entity::ai::systems::riding::entity_link_frame(eid, 0);
        g.entities.extra.push((eid, unlink));
        spawn_lead_drop(g, old_dim, old_pos);
    }
}

/// Detaches all entities in `old_dim` whose `"leash"` NBT targets `holder_uuid`.
fn release_leashes_held_by_player(g: &mut Game, holder_uuid: uuid::Uuid, old_dim: DimensionId) {
    if g.ent_meta.is_empty() {
        return;
    }
    let mut to_drop: Vec<(i32, [f64; 3])> = Vec::new();
    for e in &g.entities.list {
        if e.removed || e.dim != old_dim {
            continue;
        }
        let Some(extra) = g.ent_meta.get(&e.eid).and_then(|m| m.extra.as_ref()) else { continue };
        let Some(tag) = extra.get("leash").or_else(|| extra.get("Leash")) else { continue };
        if super::entity::ai::systems::riding::LeashManager::parse_leash_nbt(tag) == Some(Ok(holder_uuid)) {
            to_drop.push((e.eid, e.pos));
        }
    }
    for (eid, pos) in to_drop {
        drop_entity_leash(g, eid, old_dim, pos);
    }
}

/// Moves a non-player entity (and recursively its full passenger tree — both mobs and players —
/// preserving relative offsets/rotations per Vanilla `Entity.teleportCrossDimension` /
/// `calculatePassengerTransition`, dropping leashes across dimensions, and applying Vanilla
/// `getDimensionChangingDelay`) cleanly into `target_dim` at `(pos, vel, rot)`.
pub fn teleport_entity_dimension(
    g: &mut Game,
    eid: i32,
    target_dim: DimensionId,
    pos: [f64; 3],
    vel: [f64; 3],
    rot: [f32; 2],
) {
    let Some(idx) = g.entities.slot_of(eid) else { return };
    let (old_dim, root_old_pos, root_old_rot) = {
        let root = &g.entities.list[idx];
        (root.dim, root.pos, root.rot)
    };
    let mut moved: Vec<i32> = vec![eid];
    let mut cursor = 0usize;
    while cursor < moved.len() && moved.len() < 32 {
        let cur = moved[cursor];
        cursor += 1;
        if let Some(plist) = g.entities.passengers.get(&cur) {
            for &peid in plist {
                if !moved.contains(&peid) {
                    moved.push(peid);
                }
            }
        }
    }

    // Snapshot relative offsets, rotation deltas, per-entity cooldown delays, and player slots.
    struct NodeMove {
        eid: i32,
        player_slot: Option<usize>,
        old_pos: [f64; 3],
        off: [f64; 3],
        drot: [f32; 2],
        delay: i32,
    }
    let mut nodes: Vec<NodeMove> = Vec::with_capacity(moved.len());
    for &meid in &moved {
        if let Some((slot, p)) = g
            .players
            .iter()
            .enumerate()
            .find_map(|(i, o)| o.as_ref().filter(|p| p.eid == meid).map(|p| (i, p)))
        {
            let off = [p.pos[0] - root_old_pos[0], p.pos[1] - root_old_pos[1], p.pos[2] - root_old_pos[2]];
            let drot = [p.yaw - root_old_rot[0], p.pitch - root_old_rot[1]];
            nodes.push(NodeMove { eid: meid, player_slot: Some(slot), old_pos: p.pos, off, drot, delay: 10 });
        } else if let Some(mi) = g.entities.slot_of(meid) {
            let e = &g.entities.list[mi];
            let off = [e.pos[0] - root_old_pos[0], e.pos[1] - root_old_pos[1], e.pos[2] - root_old_pos[2]];
            let drot = [e.rot[0] - root_old_rot[0], e.rot[1] - root_old_rot[1]];
            let delay = dimension_changing_delay(g, e);
            nodes.push(NodeMove { eid: meid, player_slot: None, old_pos: e.pos, off, drot, delay });
        }
    }

    if old_dim != target_dim {
        let non_player_eids: Vec<i32> = nodes.iter().filter(|n| n.player_slot.is_none()).map(|n| n.eid).collect();
        if !non_player_eids.is_empty() {
            let rm_frame = out::frame(out::remove_entities(&non_player_eids));
            for p in g.players.iter_mut().flatten() {
                let mut removed_any = false;
                for &meid in &non_player_eids {
                    if p.tracked.remove(&meid) {
                        removed_any = true;
                    }
                }
                if removed_any {
                    p.out.push(rm_frame.clone());
                }
            }
        }
        for n in &nodes {
            if n.player_slot.is_none() {
                drop_entity_leash(g, n.eid, old_dim, n.old_pos);
            }
        }
    }

    let cp = ChunkPos::of_block(pos[0].floor() as i32, pos[2].floor() as i32);
    let tick = g.tick;
    g.dim_world_mut(target_dim).ensure_chunk(cp, tick);

    for n in &nodes {
        let dst = [pos[0] + n.off[0], pos[1] + n.off[1], pos[2] + n.off[2]];
        let dst_rot = [rot[0] + n.drot[0], rot[1] + n.drot[1]];
        if let Some(slot) = n.player_slot {
            if old_dim != target_dim {
                if let Some(p) = g.player(slot) {
                    p.portal_cooldown = 10;
                }
                change_dimension(g, slot, target_dim, dst, dst_rot[0], dst_rot[1], KEEP_ALL_DATA, true, false);
                if let Some(p) = g.player(slot) {
                    p.vel = vel;
                    p.portal_cooldown = 10;
                }
            } else if let Some(p) = g.player(slot) {
                p.fall_distance = 0.0;
                p.vel = vel;
                p.portal_cooldown = 10;
                p.teleport(dst[0], dst[1], dst[2], dst_rot[0], dst_rot[1]);
            }
        } else if let Some(mi) = g.entities.slot_of(n.eid) {
            let e = &mut g.entities.list[mi];
            if e.eid == n.eid && !e.removed {
                e.dim = target_dim;
                e.pos = dst;
                e.sent_pos = dst;
                e.vel = vel;
                e.sent_vel = vel;
                e.rot = dst_rot;
                e.portal_cooldown = n.delay;
                g.entities.fresh.push(n.eid);
            }
        }
    }

    for &meid in &moved {
        if let Some(plist) = g.entities.passengers.get(&meid) {
            if !plist.is_empty() {
                let pkt = out::frame(rine_protocol::frame::packet(
                    rine_protocol::ids::play::C_SET_PASSENGERS,
                    |b| {
                        b.w_varint(meid);
                        b.w_varint(plist.len() as i32);
                        for &peid in plist {
                            b.w_varint(peid);
                        }
                    },
                ));
                g.entities.extra.push((meid, pkt));
            }
        }
    }
}

/// Per-tick dimension systems: chunk tickets, raids, End Gateway BEs, portals, and End Dragon Fight.
pub fn tick(g: &mut Game) {
    let raids_enabled = {
        static IDX: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
        match *IDX.get_or_init(|| super::cmd::rules::GameRules::index("raids")) {
            Some(i) => g.rules.bool_at(i),
            None => true,
        }
    };
    for dim in DimensionId::ALL {
        let w = g.dim_world_mut(dim);
        w.tick_raids(raids_enabled);
        let mut gw_events: Option<Vec<(bytes::Bytes, ChunkPos)>> = None;
        gateway::tick_world(w, |frame, cp| {
            gw_events.get_or_insert_with(Vec::new).push((frame, cp));
        });
        if let Some(events) = gw_events {
            for (frame, cp) in events {
                g.send_chunk_viewers_dim(dim, cp, &frame);
            }
        }
    }
    portal::tick(g);
    if !g.dim_world(DimensionId::End).is_dimension_idle_frozen() {
        dragon::tick(g);
    }
}

/// Polls finished chunk loads, entity spawns, and cross-chunk lighting across all 3 dimensions.
/// Instantiates live `World`s for all custom datapack dimensions (`data/<ns>/dimension/*.json`).
pub(super) fn init_custom_worlds(
    dim_meta: &DimMeta,
    world_seed: i64,
    cfg: &crate::config::Config,
    wopts: rine_world::gen::presets::WorldOptions,
    region_comp: rine_world::anvil::RegionCompression,
    overlay: Option<std::sync::Arc<rine_worldgen::datapack::WorldgenOverlay>>,
) -> ahash::AHashMap<String, super::world::World> {
    let mut custom_worlds = ahash::AHashMap::new();
    for key in dim_meta.world_dimensions.custom_keys() {
        if let Some((stem, dim_type)) = dim_meta.world_dimensions.get(key) {
            let mut cw = super::world::World::new_custom(
                world_seed,
                &cfg.world_dir,
                cfg.vanilla_vegetation,
                stem,
                dim_type,
                wopts,
                overlay.clone(),
            );
            cw.apply_server_io_config(region_comp, cfg.sync_chunk_writes, cfg.max_chained_neighbor_updates);
            custom_worlds.insert(key.to_owned(), cw);
        }
    }
    custom_worlds
}

pub fn poll_worlds(g: &mut Game) {
    let spawn_mobs = g.rules.bool("spawn_mobs");
    let tick = g.tick;
    let world_seed = g.world_seed;
    for dim in DimensionId::ALL {
        let loaded = g.dim_world_mut(dim).collect_loaded(tick);
        for &cp in &loaded {
            super::blocks::sculk::on_chunk_loaded(g, dim, cp);
            super::blockinv::chunk_loaded_in(g, dim, cp);
            super::plugins::emit_chunk_load(g.plugins.as_ref(), dim, cp.x, cp.z, false);
        }
        let (world, entities, next_eid, ent_meta) = match dim {
            DimensionId::Overworld => (&mut g.world, &mut g.entities, &mut g.next_eid, &mut g.ent_meta),
            DimensionId::Nether => (&mut g.extra_worlds[0], &mut g.entities, &mut g.next_eid, &mut g.ent_meta),
            DimensionId::End => (&mut g.extra_worlds[1], &mut g.entities, &mut g.next_eid, &mut g.ent_meta),
        };
        world.apply_loaded_entities(entities, next_eid, ent_meta, spawn_mobs, world_seed);
        let lit = g.dim_world_mut(dim).pump_light();
        for (frame, cp) in lit {
            g.send_chunk_viewers_dim(dim, cp, &frame);
        }
    }
    for cw in g.custom_worlds.values_mut() {
        let _ = cw.collect_loaded(tick);
        cw.apply_loaded_entities(&mut g.entities, &mut g.next_eid, &mut g.ent_meta, spawn_mobs, world_seed);
        let lit = cw.pump_light();
        send_custom_world_frames(cw, &mut g.players, lit);
    }
}

fn send_custom_world_frames(
    cw: &super::world::World,
    players: &mut [Option<super::player::Player>],
    frames: Vec<(bytes::Bytes, ChunkPos)>,
) {
    for (frame, cp) in frames {
        if let Some(slot) = cw.chunks.get(&cp) {
            for &v in &slot.viewers {
                if let Some(Some(p)) = players.get_mut(v) {
                    p.out.push(frame.clone());
                }
            }
        }
    }
}

/// Settles redstone events, neighbor updates, and drains block change packets for Nether, End, and custom dimensions.
pub fn settle_extra_worlds(g: &mut Game) {
    for dim in [DimensionId::Nether, DimensionId::End] {
        if g.dim_world(dim).has_settle_work() {
            super::redstone::process_dim(g, dim);
            super::neighbors::settle_dim(g, dim);
            super::redstone::process_dim(g, dim);
            let changes = g.dim_world_mut(dim).drain_changes();
            for (frame, cp) in changes {
                g.send_chunk_viewers_dim(dim, cp, &frame);
            }
        }
    }
    for cw in g.custom_worlds.values_mut() {
        if cw.has_settle_work() {
            cw.clear_custom_settle_queues();
            let changes = cw.drain_changes();
            send_custom_world_frames(cw, &mut g.players, changes);
        }
    }
}

/// Unloads idle chunks and queues entity snapshots for Nether and End, keeping per-dim forced chunks.
pub fn unload_extra_worlds(g: &mut Game) {
    let tick = g.tick;
    for (idx, dim) in [(0usize, DimensionId::Nether), (1usize, DimensionId::End)] {
        let forced = g.cs.world.forced.get(&dim);
        let unloaded = g.extra_worlds[idx].unload_idle(tick, |cp| {
            forced.is_some_and(|set| set.contains(&cp.pack()))
        });
        if !unloaded.is_empty() {
            if g.plugins.is_some() {
                for &cp in &unloaded {
                    super::plugins::emit_chunk_unload(g.plugins.as_ref(), dim, cp.x, cp.z);
                }
            }
            for (cp, tags) in super::entity_data::unload_chunk_entities_in(&mut g.entities, &g.ent_meta, dim, &unloaded) {
                g.extra_worlds[idx].queue_entity_save(cp, tags);
            }
        }
    }
    for cw in g.custom_worlds.values_mut() {
        let _ = cw.unload_idle(tick, |_| false);
    }
}

/// Snapshots entities and saves all dirty chunks across all 3 dimensions.
pub fn save_all_worlds(g: &mut Game) {
    for dim in DimensionId::ALL {
        let loaded_chunks: Vec<ChunkPos> = g.dim_world(dim).chunks.keys().copied().collect();
        for (cp, tags) in super::entity_data::snapshot_chunk_entities_in(&g.entities, &g.ent_meta, dim, loaded_chunks) {
            g.dim_world_mut(dim).queue_entity_save(cp, tags);
        }
        g.dim_world_mut(dim).save_all();
    }
    for cw in g.custom_worlds.values_mut() {
        cw.save_all();
    }
}

/// Vanilla `ServerChunkCache.tickSpawningChunk`: updates `chunk.inhabited_time` and
/// `chunk.last_update` across Overworld, Nether, and End using reusable scratch storage.
pub fn tick_chunk_times(g: &mut Game) {
    let game_time = g.tick as i64;
    let mut pc_vec = std::mem::take(&mut g.entities.spawn_near_scratch.pc_vec);
    for dim in DimensionId::ALL {
        pc_vec.clear();
        for p in g.players.iter().flatten() {
            if p.dim == dim && p.gamemode != 3 {
                let c = p.chunk();
                if !pc_vec.contains(&c) {
                    pc_vec.push(c);
                }
            }
        }
        g.dim_world_mut(dim).tick_inhabited_time(&pc_vec, game_time);
    }
    g.entities.spawn_near_scratch.pc_vec = pc_vec;
}

fn check_dimension_advancements(g: &mut Game, slot: usize, old_dim: DimensionId, dim: DimensionId) {
    let Some((pos, gm)) = g.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.pos, p.gamemode)) else { return };
    if gm == 3 {
        return;
    }
    let (bx, by, bz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
    let biome_id = g.dim_world(dim).biome_at(bx, by, bz) as u16;
    let from_id = old_dim.index() as u8;
    let to_id = dim.index() as u8;
    let mut completed = Vec::new();
    if let Some(p) = g.player(slot) {
        completed.extend(p.advancements.on_changed_dimension(from_id, to_id));
        completed.extend(p.advancements.on_location(biome_id, to_id));
    }
    if !completed.is_empty() {
        g.finish_advancements(slot, completed, true);
    }
}

pub(super) fn cached_chunk_center(cache: &mut Option<(ChunkPos, i32, bytes::Bytes)>, c: ChunkPos, th: i32) -> bytes::Bytes {
    if let Some((cc, cth, f)) = cache {
        if *cc == c && *cth == th {
            return f.clone();
        }
    }
    let f = rine_protocol::frame::encode_packet(rine_protocol::ids::play::C_SET_CHUNK_CACHE_CENTER, th, |b| {
        b.w_varint(c.x);
        b.w_varint(c.z);
    })
    .0;
    *cache = Some((c, th, f.clone()));
    f
}

pub(super) fn chunk_batch_start_frame() -> bytes::Bytes {
    static CACHE: std::sync::OnceLock<[bytes::Bytes; 2]> = std::sync::OnceLock::new();
    let pair = CACHE.get_or_init(|| {
        let p = rine_protocol::frame::packet(rine_protocol::ids::play::C_CHUNK_BATCH_START, |_| {});
        [rine_protocol::frame::encode_frame(&p, -1).0, rine_protocol::frame::encode_frame(&p, 256).0]
    });
    let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    if th < 0 {
        pair[0].clone()
    } else if th >= 16 {
        pair[1].clone()
    } else {
        out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_CHUNK_BATCH_START, |_| {}))
    }
}

pub(super) fn chunk_batch_finished_frame(count: usize) -> bytes::Bytes {
    const MAX_CACHED: usize = 64;
    static CACHE: std::sync::OnceLock<[Vec<bytes::Bytes>; 2]> = std::sync::OnceLock::new();
    let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    if count <= MAX_CACHED && (th < 0 || th >= 16) {
        let pair = CACHE.get_or_init(|| {
            let build = |mode_th: i32| -> Vec<bytes::Bytes> {
                (0..=MAX_CACHED)
                    .map(|n| {
                        let p = rine_protocol::frame::packet(rine_protocol::ids::play::C_CHUNK_BATCH_FINISHED, |b| {
                            b.w_varint(n as i32);
                        });
                        rine_protocol::frame::encode_frame(&p, mode_th).0
                    })
                    .collect()
            };
            [build(-1), build(256)]
        });
        return pair[usize::from(th >= 0)][count].clone();
    }
    out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_CHUNK_BATCH_FINISHED, |b| {
        b.w_varint(count as i32);
    }))
}

pub(super) fn game_event_chunks_frame() -> bytes::Bytes {
    static CACHE: std::sync::OnceLock<[bytes::Bytes; 2]> = std::sync::OnceLock::new();
    let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    if th < 0 || th >= 16 {
        let pair = CACHE.get_or_init(|| {
            let p = out::game_event(13, 0.0);
            [rine_protocol::frame::encode_frame(&p, -1).0, rine_protocol::frame::encode_frame(&p, 256).0]
        });
        return pair[usize::from(th >= 0)].clone();
    }
    out::frame(out::game_event(13, 0.0))
}

pub(super) fn welcome_frame() -> bytes::Bytes {
    static CACHE: std::sync::OnceLock<[bytes::Bytes; 2]> = std::sync::OnceLock::new();
    let make = || {
        let welcome = rine_protocol::text::Text::plain("Добро пожаловать на ")
            .color("gray")
            .push(rine_protocol::text::Text::plain("Rine").color("gold").bold())
            .push(rine_protocol::text::Text::plain(". /help для списка команд").color("gray"));
        out::system_chat(&welcome, false)
    };
    let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    if th < 0 || th >= 256 {
        let pair = CACHE.get_or_init(|| {
            let p = make();
            [rine_protocol::frame::encode_frame(&p, -1).0, rine_protocol::frame::encode_frame(&p, 256).0]
        });
        return pair[usize::from(th >= 0)].clone();
    }
    out::frame(make())
}

/// Vanilla `PlayerList.placeNewPlayer` join broadcast (`multiplayer.player.joined`
/// or `multiplayer.player.joined.renamed` when the UUID's cached name changed).
pub(super) fn join_message(name: &str, prev_name: Option<String>) -> rine_protocol::text::Text {
    let display = rine_protocol::text::Text::plain(name.to_string()).insertion(name.to_string());
    match prev_name {
        Some(old) => rine_protocol::text::Text::tr("multiplayer.player.joined.renamed", vec![display, rine_protocol::text::Text::plain(old)]),
        None => rine_protocol::text::Text::tr("multiplayer.player.joined", vec![display]),
    }
    .color("yellow")
}
