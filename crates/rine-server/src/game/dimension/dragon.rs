//! Vanilla 26.3 Ender Dragon Fight (`EnderDragonFight.java`):
//! - End Exit Portal Podium (`EndPodiumFeature` at `(0, podium_y, 0)`)
//! - 10 Obsidian Spike End Crystals & crystal healing beams
//! - Ender Dragon spawn, Boss Bar (`entity.minecraft.ender_dragon`), death handling
//! - Exit portal activation, Dragon Egg placement, 12,000 / 500 XP drop, End Gateway ring (up to 20)
//! - 4-crystal dragon respawn around the Exit Portal rim

use crate::game::entity::{self, Ent, Kind};
use crate::game::explosion::{self, ExplosionKind};
use crate::game::player::Player;
use crate::game::world::World;
use crate::game::Game;
use crate::out;
use ahash::AHashSet;
use rine_protocol::text::Text;
use rine_protocol::{BlockPos, Writer};
use rine_world::gen::end::{end_spikes_for_seed, EndSpikeSpec};
use rine_world::{ChunkPos, DimensionId};
use std::sync::OnceLock;
use uuid::Uuid;

const C_BOSS_EVENT: i32 = 9;
const BOSS_OP_ADD: i32 = 0;
const BOSS_OP_REMOVE: i32 = 1;
const BOSS_OP_PROGRESS: i32 = 2;
const BOSS_COLOR_PINK: i32 = 0; // Vanilla `BossEvent.BossBarColor.PINK` for Ender Dragon!
const BOSS_OVERLAY_PROGRESS: i32 = 0;
const BOSS_FLAG_PLAY_MUSIC: u8 = 0x02;
const BOSS_FLAG_CREATE_WORLD_FOG: u8 = 0x04;
const ARENA_RADIUS_SQ: f64 = 192.0 * 192.0;
/// `LevelEvent.ANIMATION_END_GATEWAY_SPAWN = 3000`.
const LEVEL_EVENT_END_GATEWAY_SPAWN: i32 = 3000;
/// `LevelEvent.ANIMATION_DRAGON_SUMMON_ROAR = 3001`.
const LEVEL_EVENT_DRAGON_SUMMON_ROAR: i32 = 3001;
const SUMMON_BEAM_APEX: BlockPos = BlockPos { x: 0, y: 128, z: 0 };

/// Vanilla `DragonRespawnStage` state machine (`world/level/dimension/end/DragonRespawnStage.java`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragonRespawnStage {
    Start,
    PreparingToSummonPillars,
    SummoningPillars,
    SummoningDragon,
    End,
}

impl DragonRespawnStage {
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::PreparingToSummonPillars => "preparing_to_summon_pillars",
            Self::SummoningPillars => "summoning_pillars",
            Self::SummoningDragon => "summoning_dragon",
            Self::End => "end",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s {
            "start" => Some(Self::Start),
            "preparing_to_summon_pillars" => Some(Self::PreparingToSummonPillars),
            "summoning_pillars" => Some(Self::SummoningPillars),
            "summoning_dragon" => Some(Self::SummoningDragon),
            "end" => Some(Self::End),
            _ => None,
        }
    }
}

#[inline]
fn uuid_to_i32_4(u: Uuid) -> [i32; 4] {
    let b = u.as_bytes();
    [
        i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
        i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
    ]
}

#[inline]
fn uuid_from_i32_4(a: [i32; 4]) -> Uuid {
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&a[0].to_be_bytes());
    b[4..8].copy_from_slice(&a[1].to_be_bytes());
    b[8..12].copy_from_slice(&a[2].to_be_bytes());
    b[12..16].copy_from_slice(&a[3].to_be_bytes());
    Uuid::from_bytes(b)
}

struct DragonBlocks {
    air: u16,
    bedrock: u16,
    obsidian: u16,
    end_stone: u16,
    end_portal: u16,
    end_gateway: u16,
    dragon_egg: u16,
    fire: u16,
    wall_torch: [u16; 4], // N, S, W, E
    iron_bars: [u16; 16], // N=1, S=2, W=4, E=8
}

fn dblocks() -> &'static DragonBlocks {
    static CACHE: OnceLock<DragonBlocks> = OnceLock::new();
    CACHE.get_or_init(|| {
        let b = &rine_data::get().blocks;
        let dft = |n: &str| b.default_state(n);
        let st = |s: &str| b.parse_state(s).unwrap_or_else(|| dft("wall_torch"));
        let mut iron_bars = [dft("iron_bars"); 16];
        for (mask, slot) in iron_bars.iter_mut().enumerate() {
            let n = (mask & 1) != 0;
            let s = (mask & 2) != 0;
            let w = (mask & 4) != 0;
            let e = (mask & 8) != 0;
            let spec = format!("minecraft:iron_bars[east={e},north={n},south={s},waterlogged=false,west={w}]");
            if let Some(id) = b.parse_state(&spec) {
                *slot = id;
            }
        }
        DragonBlocks {
            air: dft("air"),
            bedrock: dft("bedrock"),
            obsidian: dft("obsidian"),
            end_stone: dft("end_stone"),
            end_portal: dft("end_portal"),
            end_gateway: dft("end_gateway"),
            dragon_egg: dft("dragon_egg"),
            fire: dft("fire"),
            wall_torch: [
                st("minecraft:wall_torch[facing=north]"),
                st("minecraft:wall_torch[facing=south]"),
                st("minecraft:wall_torch[facing=west]"),
                st("minecraft:wall_torch[facing=east]"),
            ],
            iron_bars,
        }
    })
}

/// Vanilla `EnderDragonFight` state owned by `Game`.
pub struct DragonFight {
    initialized: bool,
    loaded_from_disk: bool,
    pub needs_state_scanning: bool,
    pub dragon_killed: bool,
    pub previously_killed: bool,
    pub dragon_eid: Option<i32>,
    pub dragon_uuid: Option<Uuid>,
    pub podium_y: Option<i32>,
    pub respawn_stage: Option<DragonRespawnStage>,
    pub respawn_time: i32,
    respawn_crystals: Vec<i32>,
    saved_respawn_crystals: Vec<[i32; 4]>,
    nearest_crystal_eid: Option<i32>,
    gateways_remaining: Vec<u8>,
    boss_uuid: Uuid,
    boss_viewers: AHashSet<Uuid>,
    last_progress: f32,
    dragon_ticket_active: bool,
}

impl DragonFight {
    pub fn new(seed: i64) -> Self {
        // Vanilla `EnderDragonFight.<init>`: `Util.shuffle(0..20, RandomSource.createThreadLocalInstance(seed))` (Java LCG).
        use rine_worldgen::random::{Legacy, Rng};
        let mut gw: Vec<u8> = (0..20).collect();
        let mut rng = Legacy::new(seed);
        for i in (1..gw.len()).rev() {
            let j = rng.next_int_bound((i + 1) as i32) as usize;
            gw.swap(i, j);
        }
        Self {
            initialized: false,
            loaded_from_disk: false,
            needs_state_scanning: true,
            dragon_killed: false,
            previously_killed: false,
            dragon_eid: None,
            dragon_uuid: None,
            podium_y: None,
            respawn_stage: None,
            respawn_time: 0,
            respawn_crystals: Vec::new(),
            saved_respawn_crystals: Vec::new(),
            nearest_crystal_eid: None,
            gateways_remaining: gw,
            boss_uuid: Uuid::from_u128(0xE1DE_2D2A_601F_4F16_A1B2_C3D4_E5F6_0001),
            boss_viewers: AHashSet::new(),
            last_progress: 1.0,
            dragon_ticket_active: false,
        }
    }

    pub fn remove_player(&mut self, player: Option<&mut Player>) {
        let Some(p) = player else { return };
        if self.boss_viewers.remove(&p.uuid) {
            p.send(boss_remove_pkt(self.boss_uuid));
        }
    }

    #[inline]
    pub fn gateways_remaining(&self) -> usize {
        self.gateways_remaining.len()
    }
}

/// Applies persisted `dimensions/minecraft/the_end/data/minecraft/ender_dragon_fight.dat`.
pub fn apply_meta(fight: &mut DragonFight, meta: &rine_world::level::EnderDragonFightMeta) {
    fight.loaded_from_disk = true;
    fight.needs_state_scanning = meta.needs_state_scanning;
    fight.dragon_killed = meta.dragon_killed;
    fight.previously_killed = meta.previously_killed;
    fight.respawn_stage = meta.respawn_stage.as_deref().and_then(DragonRespawnStage::from_name);
    fight.respawn_time = meta.respawn_time.max(0);
    fight.dragon_uuid = meta.dragon_uuid.map(uuid_from_i32_4);
    fight.podium_y = meta.exit_portal_location.map(|(_, y, _)| y);
    if !meta.gateways.is_empty() || meta.previously_killed {
        fight.gateways_remaining = meta
            .gateways
            .iter()
            .filter_map(|&g| (0..20).contains(&g).then_some(g as u8))
            .collect();
    }
    fight.saved_respawn_crystals = meta.respawn_crystals.clone();
}

/// Snapshots live `DragonFight` state into vanilla 26.3 `EnderDragonFightMeta`.
pub fn to_meta(fight: &DragonFight, entities: &entity::Entities) -> rine_world::level::EnderDragonFightMeta {
    let dragon_uuid = fight
        .dragon_eid
        .and_then(|eid| entities.slot_of(eid))
        .map(|i| entities.list[i].uuid)
        .or(fight.dragon_uuid)
        .map(uuid_to_i32_4);
    let respawn_crystals = if !fight.respawn_crystals.is_empty() {
        fight
            .respawn_crystals
            .iter()
            .filter_map(|&eid| entities.slot_of(eid).map(|i| uuid_to_i32_4(entities.list[i].uuid)))
            .collect()
    } else {
        fight.saved_respawn_crystals.clone()
    };
    rine_world::level::EnderDragonFightMeta {
        needs_state_scanning: fight.needs_state_scanning,
        dragon_killed: fight.dragon_killed,
        previously_killed: fight.previously_killed,
        respawn_stage: fight.respawn_stage.map(|s| s.as_name().to_string()),
        respawn_time: fight.respawn_time,
        dragon_uuid,
        exit_portal_location: fight.podium_y.map(|y| (0, y, 0)),
        gateways: fight.gateways_remaining.iter().map(|&g| i32::from(g)).collect(),
        respawn_crystals,
    }
}

#[inline]
pub fn should_save(fight: &DragonFight) -> bool {
    fight.initialized
        || fight.loaded_from_disk
        || fight.dragon_killed
        || fight.previously_killed
        || fight.podium_y.is_some()
        || fight.respawn_stage.is_some()
}

fn boss_add_pkt(uuid: Uuid, progress: f32) -> bytes::BytesMut {
    rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_ADD);
        out::write_text(b, &Text::key("entity.minecraft.ender_dragon"));
        b.w_f32(progress.clamp(0.0, 1.0));
        b.w_varint(BOSS_COLOR_PINK);
        b.w_varint(BOSS_OVERLAY_PROGRESS);
        b.w_u8(BOSS_FLAG_PLAY_MUSIC | BOSS_FLAG_CREATE_WORLD_FOG);
    })
}

fn boss_progress_pkt(uuid: Uuid, progress: f32) -> bytes::BytesMut {
    rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_PROGRESS);
        b.w_f32(progress.clamp(0.0, 1.0));
    })
}

fn boss_remove_pkt(uuid: Uuid) -> bytes::BytesMut {
    rine_protocol::frame::packet(C_BOSS_EVENT, |b| {
        b.w_uuid(uuid);
        b.w_varint(BOSS_OP_REMOVE);
    })
}

/// Vanilla `EndPodiumFeature.place(level, origin, active)` centered at `(0, origin_y, 0)`.
pub fn place_end_podium(w: &mut World, origin_y: i32, active: bool, tick: u64) {
    let db = dblocks();
    for cx in -1..=1 {
        for cz in -1..=1 {
            w.ensure_chunk(ChunkPos::new(cx, cz), tick);
        }
    }
    let oy = origin_y;
    for y in (oy - 1)..=(oy + 32) {
        for z in -4..=4i32 {
            for x in -4..=4i32 {
                let d2 = (x * x + (y - oy) * (y - oy) + z * z) as f64;
                let inside_rim = d2 < 2.5 * 2.5;
                if !inside_rim && d2 >= 3.5 * 3.5 {
                    continue;
                }
                let p = BlockPos::new(x, y, z);
                if y < oy {
                    if inside_rim {
                        w.set_block(p, db.bedrock);
                    } else {
                        w.set_block(p, db.end_stone);
                    }
                } else if y > oy {
                    w.set_block(p, db.air);
                } else if !inside_rim {
                    w.set_block(p, db.bedrock);
                } else if active {
                    w.set_block(p, db.end_portal);
                } else {
                    w.set_block(p, db.air);
                }
            }
        }
    }
    for dy in 0..4 {
        w.set_block(BlockPos::new(0, oy + dy, 0), db.bedrock);
    }
    w.set_block(BlockPos::new(0, oy + 2, -1), db.wall_torch[0]);
    w.set_block(BlockPos::new(0, oy + 2, 1), db.wall_torch[1]);
    w.set_block(BlockPos::new(-1, oy + 2, 0), db.wall_torch[2]);
    w.set_block(BlockPos::new(1, oy + 2, 0), db.wall_torch[3]);
}

/// Spawns an End Gateway structure encased in bedrock at `pos` (`EndGatewayFeature`).
pub(super) fn place_end_gateway_structure(w: &mut World, center: BlockPos, tick: u64) {
    let db = dblocks();
    for dx in -1..=1 {
        for dz in -1..=1 {
            w.ensure_chunk(ChunkPos::of_block(center.x + dx, center.z + dz), tick);
        }
    }
    for dy in -2..=2i32 {
        for dz in -1..=1i32 {
            for dx in -1..=1i32 {
                let p = BlockPos::new(center.x + dx, center.y + dy, center.z + dz);
                let is_center_xz = dx == 0 && dz == 0;
                let is_edge = dx.abs() == 1 && dz.abs() == 1;
                if is_center_xz && dy == 0 {
                    w.set_block(p, db.end_gateway);
                } else if dy == 0 {
                    w.set_block(p, db.air);
                } else if is_center_xz && dy.abs() == 2 {
                    w.set_block(p, db.bedrock);
                } else if dy.abs() == 1 && !is_edge && !is_center_xz {
                    w.set_block(p, db.bedrock);
                } else if dy.abs() == 1 && is_center_xz {
                    w.set_block(p, db.bedrock);
                } else {
                    w.set_block(p, db.air);
                }
            }
        }
    }
}

fn find_podium_y(w: &mut World, tick: u64) -> i32 {
    w.ensure_chunk(ChunkPos::new(0, 0), tick);
    for y in (40..120).rev() {
        if w.get_block(0, y, 0) != 0 {
            return y + 1;
        }
    }
    64
}

/// Called when a player enters The End: ensures the podium, spike crystals, and Ender Dragon exist.
pub fn on_player_enter_end(g: &mut Game) {
    if g.dragon_fight.initialized {
        return;
    }
    g.dragon_fight.initialized = true;
    g.dragon_fight.needs_state_scanning = false;
    let tick = g.tick;
    let py = g
        .dragon_fight
        .podium_y
        .unwrap_or_else(|| find_podium_y(g.dim_world_mut(DimensionId::End), tick));
    g.dragon_fight.podium_y = Some(py);

    // If persisted state says the dragon was already killed, keep the exit portal active and skip spawning.
    if g.dragon_fight.dragon_killed {
        return;
    }

    // Check if an ender_dragon is already alive in The End (preferring persisted `dragon_uuid`).
    let dragon_ty = rine_data::get().entities.by_name("ender_dragon").map_or(u16::MAX, |e| e.id as u16);
    let wanted_uuid = g.dragon_fight.dragon_uuid;
    let existing = g
        .entities
        .list
        .iter()
        .find(|e| !e.removed && e.dim == DimensionId::End && e.ty == dragon_ty && wanted_uuid.is_some_and(|u| u == e.uuid))
        .or_else(|| {
            g.entities
                .list
                .iter()
                .find(|e| !e.removed && e.dim == DimensionId::End && e.ty == dragon_ty)
        })
        .map(|e| (e.eid, e.uuid));
    if let Some((eid, uuid)) = existing {
        g.dragon_fight.dragon_eid = Some(eid);
        g.dragon_fight.dragon_uuid = Some(uuid);
        return;
    }

    // Build inactive Exit Portal Podium + spawn 10 spike End Crystals + spawn Ender Dragon.
    place_end_podium(g.dim_world_mut(DimensionId::End), py, false, tick);
    spawn_spike_crystals(g);
    let eid = spawn_ender_dragon(g);
    g.dragon_fight.dragon_eid = eid;
    g.dragon_fight.dragon_uuid = eid.and_then(|id| g.entities.slot_of(id)).map(|i| g.entities.list[i].uuid);
}

fn spawn_spike_crystals(g: &mut Game) {
    let Some(crystal_ty) = rine_data::get().entities.by_name("end_crystal").map(|e| e.id as u16) else { return };
    let spikes = end_spikes_for_seed(g.world_seed);
    let tick = g.tick;
    for sp in spikes {
        g.dim_world_mut(DimensionId::End).ensure_chunk(ChunkPos::of_block(sp.center_x, sp.center_z), tick);
        let pos = [sp.center_x as f64 + 0.5, (sp.height + 1) as f64, sp.center_z as f64 + 0.5];
        // Avoid duplicating an already-present crystal on this spike.
        let already = g.entities.list.iter().any(|e| {
            !e.removed
                && e.dim == DimensionId::End
                && e.ty == crystal_ty
                && (e.pos[0] - pos[0]).abs() < 1.5
                && (e.pos[2] - pos[2]).abs() < 1.5
        });
        if already {
            continue;
        }
        let eid = g.alloc_eid();
        let mut ent = Ent::new(
            eid,
            Uuid::new_v4(),
            crystal_ty,
            Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { show_bottom: true, beam_target: None }),
            pos,
            [0.0; 3],
        );
        ent.dim = DimensionId::End;
        g.entities.spawn(ent);
    }
}

fn spawn_ender_dragon(g: &mut Game) -> Option<i32> {
    let dragon_ty = rine_data::get().entities.by_name("ender_dragon")?.id as u16;
    let eid = entity::spawn_mob_in(g, DimensionId::End, dragon_ty, [0.0, 128.0, 0.0]);
    Some(eid)
}

/// Broadcasts a level event packet (encoded once) to all players in The End.
fn broadcast_end_level_event(g: &mut Game, event: i32, pos: BlockPos, data: i32) {
    let frame = out::frame(out::level_event(event, pos, data));
    for p in g.players.iter_mut().flatten() {
        if p.dim == DimensionId::End {
            p.out.push(frame.clone());
        }
    }
}

/// Sets `DATA_BEAM_TARGET` on a single `EndCrystal` and queues its metadata broadcast packet.
fn set_crystal_beam(g: &mut Game, eid: i32, target: Option<BlockPos>) {
    let Some(idx) = g.entities.slot_of(eid) else { return };
    let e = &mut g.entities.list[idx];
    if e.removed {
        return;
    }
    if let Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { beam_target, .. }) = &mut e.kind {
        if *beam_target != target {
            *beam_target = target;
            g.entities.extra.push((eid, entity::ai::misc_ent::encode_end_crystal_beam_meta(eid, target)));
        }
    }
}

/// Vanilla `EndSpikeFeature.placeSpike`: rebuilds obsidian cylinder, optional iron-bar cage,
/// bedrock cap, fire, and spawns a fresh `EndCrystal` with `invulnerable` and `beam_target`.
fn place_end_spike(g: &mut Game, spike: EndSpikeSpec, crystal_invulnerable: bool, crystal_beam: Option<BlockPos>) {
    let db = dblocks();
    let tick = g.tick;
    let r = spike.radius;
    let bound = r.max(2);
    let min_cx = (spike.center_x - bound) >> 4;
    let max_cx = (spike.center_x + bound) >> 4;
    let min_cz = (spike.center_z - bound) >> 4;
    let max_cz = (spike.center_z + bound) >> 4;
    {
        let w = g.dim_world_mut(DimensionId::End);
        for cz in min_cz..=max_cz {
            for cx in min_cx..=max_cx {
                w.ensure_chunk(ChunkPos::new(cx, cz), tick);
            }
        }
        let r2_plus_1 = r * r + 1;
        let max_y = (spike.height + 10).min(255);
        for wz in (spike.center_z - r)..=(spike.center_z + r) {
            let dz = wz - spike.center_z;
            for wx in (spike.center_x - r)..=(spike.center_x + r) {
                let dx = wx - spike.center_x;
                let inside = dx * dx + dz * dz <= r2_plus_1;
                for y in 0..=max_y {
                    if inside && y < spike.height {
                        w.set_block(BlockPos::new(wx, y, wz), db.obsidian);
                    } else if y > 65 {
                        w.set_block(BlockPos::new(wx, y, wz), db.air);
                    }
                }
            }
        }
        if spike.guarded {
            for dx in -2..=2i32 {
                for dz in -2..=2i32 {
                    for dy in 0..=3i32 {
                        let is_x = dx.abs() == 2;
                        let is_z = dz.abs() == 2;
                        let top = dy == 3;
                        if is_x || is_z || top {
                            let x_edge = dx == -2 || dx == 2 || top;
                            let z_edge = dz == -2 || dz == 2 || top;
                            let mut mask = 0usize;
                            if x_edge && dz != -2 { mask |= 1; }
                            if x_edge && dz != 2 { mask |= 2; }
                            if z_edge && dx != -2 { mask |= 4; }
                            if z_edge && dx != 2 { mask |= 8; }
                            w.set_block(BlockPos::new(spike.center_x + dx, spike.height + dy, spike.center_z + dz), db.iron_bars[mask]);
                        }
                    }
                }
            }
        }
        w.set_block(BlockPos::new(spike.center_x, spike.height, spike.center_z), db.bedrock);
        w.set_block(BlockPos::new(spike.center_x, spike.height + 1, spike.center_z), db.fire);
    }

    let Some(crystal_ty) = rine_data::get().entities.by_name("end_crystal").map(|e| e.id as u16) else { return };
    let eid = g.alloc_eid();
    let mut ent = Ent::new(
        eid,
        Uuid::new_v4(),
        crystal_ty,
        Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { show_bottom: true, beam_target: crystal_beam }),
        [spike.center_x as f64 + 0.5, (spike.height + 1) as f64, spike.center_z as f64 + 0.5],
        [0.0; 3],
    );
    ent.dim = DimensionId::End;
    g.entities.spawn(ent);
    g.ent_meta.entry(eid).or_default().invulnerable = crystal_invulnerable;
}

/// Vanilla `EnderDragonFight.resetSpikeCrystals`: clears `invulnerable` and `beamTarget`
/// on every `EndCrystal` inside each spike's top bounding box.
pub fn reset_spike_crystals(g: &mut Game) {
    let spikes = end_spikes_for_seed(g.world_seed);
    let mut to_clear: Vec<i32> = Vec::new();
    for e in &g.entities.list {
        if e.removed || e.dim != DimensionId::End {
            continue;
        }
        if !matches!(e.kind, Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { .. })) {
            continue;
        }
        let in_spike = spikes.iter().any(|sp| {
            let min_x = (sp.center_x - sp.radius) as f64;
            let max_x = (sp.center_x + sp.radius) as f64;
            let min_z = (sp.center_z - sp.radius) as f64;
            let max_z = (sp.center_z + sp.radius) as f64;
            e.pos[0] + 1.0 > min_x && e.pos[0] - 1.0 < max_x && e.pos[2] + 1.0 > min_z && e.pos[2] - 1.0 < max_z
        });
        if in_spike {
            to_clear.push(e.eid);
        }
    }
    for eid in to_clear {
        if let Some(m) = g.ent_meta.get_mut(&eid) {
            m.invulnerable = false;
        }
        set_crystal_beam(g, eid, None);
    }
}

/// Vanilla `EnderDragonFight.setRespawnStage`.
fn set_respawn_stage(g: &mut Game, stage: DragonRespawnStage) {
    g.dragon_fight.respawn_time = 0;
    if stage == DragonRespawnStage::End {
        g.dragon_fight.respawn_stage = None;
        g.dragon_fight.dragon_killed = false;
        g.dragon_fight.respawn_crystals.clear();
        g.dragon_fight.saved_respawn_crystals.clear();
        let eid = spawn_ender_dragon(g);
        g.dragon_fight.dragon_eid = eid;
        g.dragon_fight.dragon_uuid = eid.and_then(|id| g.entities.slot_of(id)).map(|i| g.entities.list[i].uuid);
        if let Some(dragon_ty) = rine_data::get().entities.id("ender_dragon") {
            g.check_summoned_entity_advancements(DimensionId::End, [0.0, 128.0, 0.0], 1024.0, dragon_ty as u16);
        }
    } else {
        g.dragon_fight.respawn_stage = Some(stage);
    }
}

/// Vanilla `EnderDragonFight.abortRespawnSequence`: cancels in-progress respawn, resets spike crystals,
/// and re-activates the Exit Portal.
fn abort_respawn_sequence(g: &mut Game) {
    g.dragon_fight.respawn_stage = None;
    g.dragon_fight.respawn_time = 0;
    g.dragon_fight.respawn_crystals.clear();
    reset_spike_crystals(g);
    let tick = g.tick;
    let py = g.dragon_fight.podium_y.unwrap_or_else(|| find_podium_y(g.dim_world_mut(DimensionId::End), tick));
    g.dragon_fight.podium_y = Some(py);
    place_end_podium(g.dim_world_mut(DimensionId::End), py, true, tick);
}

/// Vanilla `EnderDragonFight.onCrystalDestroyed`: aborts respawn if a respawn crystal was destroyed,
/// otherwise deals 10.0 damage to the dragon if it was healing from this crystal (`EnderDragon.onCrystalDestroyed`).
pub fn on_crystal_destroyed(g: &mut Game, eid: i32, _pos: [f64; 3]) {
    if g.dragon_fight.respawn_stage.is_some() && g.dragon_fight.respawn_crystals.contains(&eid) {
        abort_respawn_sequence(g);
        return;
    }
    if g.dragon_fight.nearest_crystal_eid == Some(eid) {
        g.dragon_fight.nearest_crystal_eid = None;
        if let Some(deid) = g.dragon_fight.dragon_eid {
            if let Some(idx) = g.entities.slot_of(deid) {
                let ent = &mut g.entities.list[idx];
                if !ent.removed && ent.dim == DimensionId::End {
                    if let Kind::Mob(m) = &mut ent.kind {
                        m.health = (m.health - 10.0).max(0.0);
                    }
                }
            }
        }
    }
}

/// Checks if 4 `end_crystal` entities sit on the 4 cardinal sides of the Exit Portal rim,
/// and if so starts the vanilla `DragonRespawnStage` sequence (`EnderDragonFight.tryRespawn` + `respawnDragon`).
pub fn try_respawn_dragon(g: &mut Game) -> bool {
    if !g.dragon_fight.dragon_killed || g.dragon_fight.respawn_stage.is_some() {
        return false;
    }
    let tick = g.tick;
    let py = match g.dragon_fight.podium_y {
        Some(y) => y,
        None => {
            let y = find_podium_y(g.dim_world_mut(DimensionId::End), tick);
            g.dragon_fight.podium_y = Some(y);
            y
        }
    };
    let Some(crystal_ty) = rine_data::get().entities.by_name("end_crystal").map(|e| e.id as u16) else { return false };
    // Vanilla `EnderDragonFight.tryRespawn`: `center = location.above(1)`, `new AABB(center.relative(dir, 3))`.
    let cardinals = [(0, py + 1, -3), (0, py + 1, 3), (-3, py + 1, 0), (3, py + 1, 0)];
    let mut matched = Vec::with_capacity(4);
    for (bx, by, bz) in cardinals {
        let min_x = bx as f64;
        let min_y = by as f64;
        let min_z = bz as f64;
        let mut found_any = false;
        for e in &g.entities.list {
            if e.removed || e.dim != DimensionId::End || e.ty != crystal_ty {
                continue;
            }
            // EndCrystal AABB is 2x2x2 centered horizontally: [x-1..x+1, y..y+2, z-1..z+1].
            if e.pos[0] + 1.0 > min_x && e.pos[0] - 1.0 < min_x + 1.0
                && e.pos[1] + 2.0 > min_y && e.pos[1] < min_y + 1.0
                && e.pos[2] + 1.0 > min_z && e.pos[2] - 1.0 < min_z + 1.0
            {
                if !matched.contains(&e.eid) {
                    matched.push(e.eid);
                }
                found_any = true;
            }
        }
        if !found_any {
            return false;
        }
    }
    g.dragon_fight.respawn_stage = Some(DragonRespawnStage::Start);
    g.dragon_fight.respawn_time = 0;
    g.dragon_fight.respawn_crystals = matched;
    place_end_podium(g.dim_world_mut(DimensionId::End), py, false, tick);
    true
}

/// Advances the vanilla `DragonRespawnStage` state machine by one tick (`DragonRespawnStage.java`).
fn tick_respawn_stage(g: &mut Game) {
    let Some(stage) = g.dragon_fight.respawn_stage else { return };
    let live: Vec<i32> = g
        .dragon_fight
        .respawn_crystals
        .iter()
        .copied()
        .filter(|&eid| g.entities.slot_of(eid).is_some_and(|i| !g.entities.list[i].removed && g.entities.list[i].dim == DimensionId::End))
        .collect();
    if live.is_empty() {
        abort_respawn_sequence(g);
        return;
    }
    // Vanilla `this.respawnStage.tick(..., this.respawnTime++)`: pass pre-increment `time`.
    let time = g.dragon_fight.respawn_time;
    g.dragon_fight.respawn_time = time.saturating_add(1);

    match stage {
        DragonRespawnStage::Start => {
            for &eid in &live {
                set_crystal_beam(g, eid, Some(SUMMON_BEAM_APEX));
            }
            set_respawn_stage(g, DragonRespawnStage::PreparingToSummonPillars);
        }
        DragonRespawnStage::PreparingToSummonPillars => {
            if time < 100 {
                if time == 0 || time == 50 || time == 51 || time == 52 || time >= 95 {
                    broadcast_end_level_event(g, LEVEL_EVENT_DRAGON_SUMMON_ROAR, SUMMON_BEAM_APEX, 0);
                }
            } else {
                set_respawn_stage(g, DragonRespawnStage::SummoningPillars);
            }
        }
        DragonRespawnStage::SummoningPillars => {
            let start_of_beam = time % 40 == 0;
            let end_of_beam = time % 40 == 39;
            if start_of_beam || end_of_beam {
                let spikes = end_spikes_for_seed(g.world_seed);
                let index = (time / 40) as usize;
                if index < spikes.len() {
                    let spike = spikes[index];
                    if start_of_beam {
                        let target = BlockPos::new(spike.center_x, spike.height + 1, spike.center_z);
                        for &eid in &live {
                            set_crystal_beam(g, eid, Some(target));
                        }
                    } else {
                        // Vanilla `DragonRespawnStage.SUMMONING_PILLARS`: clear 21x21x21 cube, explode 5.0 (BLOCK), rebuild spike.
                        let db = dblocks();
                        let tick = g.tick;
                        let min_x = spike.center_x - 10;
                        let max_x = spike.center_x + 10;
                        let min_y = (spike.height - 10).max(0);
                        let max_y = (spike.height + 10).min(255);
                        let min_z = spike.center_z - 10;
                        let max_z = spike.center_z + 10;
                        {
                            let w = g.dim_world_mut(DimensionId::End);
                            for cz in (min_z >> 4)..=(max_z >> 4) {
                                for cx in (min_x >> 4)..=(max_x >> 4) {
                                    w.ensure_chunk(ChunkPos::new(cx, cz), tick);
                                }
                            }
                            for y in min_y..=max_y {
                                for z in min_z..=max_z {
                                    for x in min_x..=max_x {
                                        if w.get_block(x, y, z) != db.air {
                                            w.set_block(BlockPos::new(x, y, z), db.air);
                                        }
                                    }
                                }
                            }
                        }
                        explosion::explode_batch_kind(
                            g,
                            DimensionId::End,
                            vec![[spike.center_x as f64 + 0.5, spike.height as f64, spike.center_z as f64 + 0.5]],
                            5.0,
                            false,
                            ExplosionKind::Block,
                        );
                        place_end_spike(g, spike, true, Some(SUMMON_BEAM_APEX));
                    }
                } else if start_of_beam {
                    set_respawn_stage(g, DragonRespawnStage::SummoningDragon);
                }
            }
        }
        DragonRespawnStage::SummoningDragon => {
            if time >= 100 {
                set_respawn_stage(g, DragonRespawnStage::End);
                reset_spike_crystals(g);
                let mut blast_centers = Vec::with_capacity(live.len());
                for &eid in &live {
                    set_crystal_beam(g, eid, None);
                    if let Some(idx) = g.entities.slot_of(eid) {
                        let e = &mut g.entities.list[idx];
                        if !e.removed {
                            blast_centers.push(e.pos);
                            e.removed = true;
                        }
                    }
                }
                if !blast_centers.is_empty() {
                    explosion::explode_batch_kind(g, DimensionId::End, blast_centers, 6.0, false, ExplosionKind::None);
                }
            } else if time >= 80 {
                broadcast_end_level_event(g, LEVEL_EVENT_DRAGON_SUMMON_ROAR, SUMMON_BEAM_APEX, 0);
            } else if time == 0 {
                for &eid in &live {
                    set_crystal_beam(g, eid, Some(SUMMON_BEAM_APEX));
                }
            } else if time < 5 {
                broadcast_end_level_event(g, LEVEL_EVENT_DRAGON_SUMMON_ROAR, SUMMON_BEAM_APEX, 0);
            }
        }
        DragonRespawnStage::End => {}
    }
}

/// Vanilla `EndCrystal.tick`: in The End, sets fire at the crystal's block position if it is air.
fn ignite_end_crystals(g: &mut Game) {
    let db = dblocks();
    for idx in 0..g.entities.list.len() {
        let e = &g.entities.list[idx];
        if e.removed || e.dim != DimensionId::End {
            continue;
        }
        if !matches!(e.kind, Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { .. })) {
            continue;
        }
        let bx = e.pos[0].floor() as i32;
        let by = e.pos[1].floor() as i32;
        let bz = e.pos[2].floor() as i32;
        let w = g.dim_world_mut(DimensionId::End);
        if w.is_loaded(bx, bz) && w.get_block(bx, by, bz) == db.air {
            w.set_block(BlockPos::new(bx, by, bz), db.fire);
        }
    }
}

/// Per-tick End Dragon Fight update: Boss Bar sync, dragon chunk ticket, crystal healing, dragon death -> exit portal + egg + gateway.
pub fn tick(g: &mut Game) {
    let any_in_end = g.players.iter().flatten().any(|p| p.dim == DimensionId::End);
    let fight_active = any_in_end && (!g.dragon_fight.dragon_killed || g.dragon_fight.respawn_stage.is_some());
    if fight_active != g.dragon_fight.dragon_ticket_active {
        g.dragon_fight.dragon_ticket_active = fight_active;
        g.dim_world_mut(DimensionId::End).set_dragon_ticket(ChunkPos::new(0, 0), fight_active);
    }
    if !any_in_end && g.dragon_fight.boss_viewers.is_empty() {
        return;
    }
    if any_in_end && !g.dragon_fight.initialized {
        on_player_enter_end(g);
    }

    if any_in_end {
        ignite_end_crystals(g);
        if g.dragon_fight.respawn_stage.is_some() {
            tick_respawn_stage(g);
        }
    }

    // Check alive dragon status & crystal healing every 10 ticks.
    let mut dragon_hp_ratio: Option<f32> = None;
    let mut dragon_just_died_at: Option<[f64; 3]> = None;

    if let Some(deid) = g.dragon_fight.dragon_eid {
        if let Some(idx) = g.entities.slot_of(deid) {
            let ent = &g.entities.list[idx];
            if !ent.removed && ent.dim == DimensionId::End {
                if let Kind::Mob(m) = &ent.kind {
                    if m.health > 0.0 {
                        let dpos = ent.pos;
                        dragon_hp_ratio = Some((m.health / m.max_health.max(1.0)).clamp(0.0, 1.0));
                        // Track nearest EndCrystal within 32 blocks (`EnderDragon.checkCrystals`) and heal +1 HP every 10 ticks.
                        if g.tick % 10 == 0 {
                            let mut nearest: Option<(i32, f64)> = None;
                            for c in &g.entities.list {
                                if c.removed || c.dim != DimensionId::End {
                                    continue;
                                }
                                if !matches!(c.kind, Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { .. })) {
                                    continue;
                                }
                                let dx = c.pos[0] - dpos[0];
                                let dy = c.pos[1] - dpos[1];
                                let dz = c.pos[2] - dpos[2];
                                let d2 = dx * dx + dy * dy + dz * dz;
                                if d2 <= 32.0 * 32.0 && nearest.is_none_or(|(_, bd2)| d2 < bd2) {
                                    nearest = Some((c.eid, d2));
                                }
                            }
                            g.dragon_fight.nearest_crystal_eid = nearest.map(|(eid, _)| eid);
                            if nearest.is_some() && m.health < m.max_health {
                                if let Kind::Mob(mm) = &mut g.entities.list[idx].kind {
                                    mm.health = (mm.health + 1.0).min(mm.max_health);
                                    dragon_hp_ratio = Some((mm.health / mm.max_health.max(1.0)).clamp(0.0, 1.0));
                                }
                            }
                        }
                    } else {
                        dragon_just_died_at = Some(ent.pos);
                    }
                }
            } else {
                dragon_just_died_at = Some(ent.pos);
            }
        } else {
            dragon_just_died_at = Some([0.0, 75.0, 0.0]);
        }
    }

    if let Some(death_pos) = dragon_just_died_at {
        on_dragon_killed(g, death_pos);
    }

    // Sync Boss Bar to players within 192 blocks of `(0, 0)` in The End.
    let active = dragon_hp_ratio.is_some() && !g.dragon_fight.dragon_killed;
    let progress = dragon_hp_ratio.unwrap_or(0.0);
    let progress_changed = (progress - g.dragon_fight.last_progress).abs() > 0.002;
    let boss_uuid = g.dragon_fight.boss_uuid;

    if !active {
        if !g.dragon_fight.boss_viewers.is_empty() {
            let rm = out::frame(boss_remove_pkt(boss_uuid));
            for p in g.players.iter_mut().flatten() {
                if g.dragon_fight.boss_viewers.remove(&p.uuid) {
                    p.out.push(rm.clone());
                }
            }
            g.dragon_fight.boss_viewers.clear();
        }
        return;
    }

    if progress_changed {
        g.dragon_fight.last_progress = progress;
    }
    let add_frame = out::frame(boss_add_pkt(boss_uuid, progress));
    let prog_frame = progress_changed.then(|| out::frame(boss_progress_pkt(boss_uuid, progress)));
    let rm_frame = out::frame(boss_remove_pkt(boss_uuid));

    let mut present = AHashSet::new();
    for p in g.players.iter_mut().flatten() {
        let in_arena = p.dim == DimensionId::End && (p.pos[0] * p.pos[0] + p.pos[2] * p.pos[2]) <= ARENA_RADIUS_SQ;
        if in_arena {
            present.insert(p.uuid);
            if g.dragon_fight.boss_viewers.insert(p.uuid) {
                p.out.push(add_frame.clone());
            } else if let Some(pf) = &prog_frame {
                p.out.push(pf.clone());
            }
        } else if g.dragon_fight.boss_viewers.remove(&p.uuid) {
            p.out.push(rm_frame.clone());
        }
    }
    g.dragon_fight.boss_viewers.retain(|u| present.contains(u));
}

fn on_dragon_killed(g: &mut Game, death_pos: [f64; 3]) {
    g.dragon_fight.dragon_eid = None;
    g.dragon_fight.dragon_uuid = None;
    g.dragon_fight.dragon_killed = true;
    let first_kill = !g.dragon_fight.previously_killed;
    g.dragon_fight.previously_killed = true;

    let tick = g.tick;
    let py = g.dragon_fight.podium_y.unwrap_or_else(|| find_podium_y(g.dim_world_mut(DimensionId::End), tick));
    g.dragon_fight.podium_y = Some(py);

    // 1. Activate Exit Portal Podium!
    place_end_podium(g.dim_world_mut(DimensionId::End), py, true, tick);

    // 2. Place Dragon Egg on top of the podium pillar on first kill.
    if first_kill {
        let db = dblocks();
        g.dim_world_mut(DimensionId::End).set_block(BlockPos::new(0, py + 4, 0), db.dragon_egg);
    }

    // 3. Spawn XP orbs: 12,000 XP on first kill, 500 XP on subsequent kills (`EnderDragon.tickDeath`).
    let xp = if first_kill { 12_000 } else { 500 };
    g.entities.spawn_xp_orbs_in(&mut g.next_eid, DimensionId::End, death_pos, xp, g.tick ^ 0xD2A6_01);

    // 4. Spawn an End Gateway on the 96-block radius ring (up to 20 gateways) + `ANIMATION_END_GATEWAY_SPAWN` (3000).
    if let Some(idx) = g.dragon_fight.gateways_remaining.pop() {
        let angle = 2.0 * (-std::f64::consts::PI + 0.157_079_632_679_489_66 * (idx as f64));
        let gx = (96.0 * angle.cos()).floor() as i32;
        let gz = (96.0 * angle.sin()).floor() as i32;
        let gw_pos = BlockPos::new(gx, 75, gz);
        broadcast_end_level_event(g, LEVEL_EVENT_END_GATEWAY_SPAWN, gw_pos, 0);
        place_end_gateway_structure(g.dim_world_mut(DimensionId::End), gw_pos, tick);
    }
}
