use crate::net::{ClientInfo, NewPlayer, Out};
use crate::stack::Stack;
use ahash::AHashSet;
use bytes::{Bytes, BytesMut};
use rine_protocol::BlockPos;
use rine_world::ChunkPos;
use std::collections::VecDeque;
use std::time::Instant;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

/// A block being mined in survival (vanilla `destroyPos`, `destroyProgressStart`,
/// `destroyDirection` and `lastSentState`).
#[derive(Clone, Copy, Debug)]
pub struct Dig {
    pub pos: BlockPos,
    /// Server tick when the dig started.
    pub start: u64,
    /// Face the client is mining (Direction ordinal), sent as level event data.
    pub dir: u8,
    /// Breaking stage last sent to viewers (-1 = none sent yet).
    pub stage: i32,
}

/// Player inventory in window-0 slot numbering:
/// 0 craft result, 1-4 craft grid, 5-8 armor, 9-35 main, 36-44 hotbar, 45 offhand.
pub struct Inventory {
    pub slots: [Stack; 46],
    pub cursor: Stack,
    pub state_id: i32,
}

impl Default for Inventory {
    fn default() -> Self {
        Self { slots: [Stack::EMPTY; 46], cursor: Stack::EMPTY, state_id: 0 }
    }
}

impl Inventory {
    pub fn hotbar(&self, held: u8) -> Stack {
        self.slots[36 + held as usize].clone()
    }
    /// Add a stack, filling existing matching stacks first (hotbar, then main).
    /// Returns the leftover count. The wear of `stack` is kept on every
    /// stack it creates.
    pub fn add(&mut self, stack: Stack) -> i32 {
        if stack.is_empty() {
            return 0;
        }
        let max = stack.effective_max_stack();
        const ADD_ORDER: [usize; 36] = [
            36, 37, 38, 39, 40, 41, 42, 43, 44,
            9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32, 33, 34, 35,
        ];
        let mut count = stack.count;
        for &i in &ADD_ORDER {
            let s = &mut self.slots[i];
            if s.same_kind(&stack) && s.count < max {
                let n = (max - s.count).min(count);
                s.count += n;
                count -= n;
                if count == 0 {
                    return 0;
                }
            }
        }
        for &i in &ADD_ORDER {
            if self.slots[i].is_empty() {
                let n = max.min(count);
                self.slots[i] = stack.with_count(n);
                count -= n;
                if count == 0 {
                    return 0;
                }
            }
        }
        count
    }
}

pub fn max_stack(item: u32) -> i32 {
    crate::game::items::info(item).map(|i| i.max_stack).unwrap_or(64)
}

/// Vanilla `Pose` enum ordinals (`net.minecraft.world.entity.Pose`).
pub const POSE_STANDING: u8 = 0;
pub const POSE_FALL_FLYING: u8 = 1;
pub const POSE_SLEEPING: u8 = 2;
pub const POSE_SWIMMING: u8 = 3;
pub const POSE_SPIN_ATTACK: u8 = 4;
pub const POSE_CROUCHING: u8 = 5;

/// Vanilla `Avatar.POSES` bounding box height per pose.
#[inline]
pub const fn pose_height(pose: u8) -> f64 {
    match pose {
        POSE_FALL_FLYING | POSE_SWIMMING | POSE_SPIN_ATTACK => 0.6,
        POSE_SLEEPING => 0.2,
        POSE_CROUCHING => 1.5,
        _ => 1.8,
    }
}

/// Vanilla `Avatar.POSES` eye height per pose.
#[inline]
pub const fn pose_eye_height(pose: u8) -> f64 {
    match pose {
        POSE_FALL_FLYING | POSE_SWIMMING | POSE_SPIN_ATTACK => 0.4,
        POSE_SLEEPING => 0.2,
        POSE_CROUCHING => 1.27,
        _ => 1.62,
    }
}

/// Vanilla `EntityDimensions.scale(scale)` bounding-box height for a player pose.
#[inline]
pub fn scaled_pose_height(pose: u8, scale: f64) -> f64 {
    pose_height(pose) * scale
}

/// Vanilla `EntityDimensions.scale(scale)` eye height for a player pose.
#[inline]
pub fn scaled_pose_eye_height(pose: u8, scale: f64) -> f64 {
    pose_eye_height(pose) * scale
}

/// Strips color and formatting styles from a `Text` tree when a client has
/// `ClientInfo.chat_colors == false`.
pub fn strip_chat_colors(t: &rine_protocol::text::Text) -> rine_protocol::text::Text {
    let mut out = t.clone();
    strip_chat_colors_in_place(&mut out);
    out
}

fn strip_chat_colors_in_place(t: &mut rine_protocol::text::Text) {
    t.color = None;
    t.shadow_color = None;
    if let rine_protocol::text::Content::Translate { with, .. } = &mut t.content {
        for arg in with {
            strip_chat_colors_in_place(arg);
        }
    }
    for e in &mut t.extra {
        strip_chat_colors_in_place(e);
    }
}

pub struct Player {
    pub slot: usize,
    pub eid: i32,
    pub name: String,
    pub uuid: Uuid,
    pub props: Vec<(String, String, Option<String>)>,
    pub info: ClientInfo,
    pub addr: std::net::SocketAddr,
    pub inbound: crossbeam_channel::Receiver<BytesMut>,
    /// Synthetic inbound play packets injected by plugins, drained by `handle::process_inbound`.
    pub injected_inbound: VecDeque<BytesMut>,
    pub outbound: UnboundedSender<Out>,
    pub alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Frames queued during this tick, flushed once at tick end.
    pub out: Vec<Bytes>,
    /// Indices into `out` already emitted by the plugin Netty outbound sink (skip re-interception).
    out_post_netty: Vec<usize>,

    pub pos: [f64; 3],
    pub dim: rine_world::DimensionId,
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    /// `Entity.horizontalCollision` (`ServerboundMovePlayerPacket` flags bit 1).
    pub horizontal_collision: bool,
    /// Last state broadcast to viewers (for relative moves).
    pub sent_pos: [f64; 3],
    pub sent_rot: (f32, f32),
    pub sync_timer: u32,
    pub gamemode: u8,
    /// Vanilla `ServerPlayerGameMode.previousGameModeForPlayer` (F3+N & `CommonPlayerSpawnInfo`).
    pub previous_gamemode: Option<u8>,
    pub flying: bool,
    pub fall_flying: bool,
    pub sneaking: bool,
    pub sprinting: bool,
    /// `Entity.FLAG_SWIMMING` (shared flag bit 4 = `0x10`).
    pub swimming: bool,
    /// `Entity.getPose()` (`Pose` ordinal, metadata index 6).
    pub pose: u8,
    /// `Entity.DATA_TICKS_FROZEN` (metadata index 7, `0..=140`).
    pub ticks_frozen: i32,
    /// `ServerPlayer.wardenSpawnTracker` (`WardenSpawnTracker`).
    pub warden_spawn_tracker: super::blocks::sculk::WardenSpawnTracker,
    /// `ServerPlayer.spawnInvulnerableTime` (60 ticks on join/respawn).
    pub spawn_invulnerable_time: i32,
    /// `ServerPlayer.hasClientLoaded` (`S_PLAYER_LOADED` or 60-tick timeout).
    pub client_loaded: bool,
    /// `ServerPlayer.clientLoadedTimeoutTimer` (60 ticks on join/respawn).
    pub client_loaded_timeout: i32,
    /// `Player.lastDeathLocation` (`Optional<GlobalPos>`).
    pub last_death_location: Option<(rine_world::DimensionId, BlockPos)>,
    /// `Player.Score` (`DATA_SCORE_ID`, saved in playerdata).
    pub score: i32,
    /// `Abilities.walkingSpeed` (default `0.1`).
    pub walk_speed: f32,
    /// `Abilities.flyingSpeed` (default `0.05`).
    pub fly_speed: f32,
    /// Persisted `Abilities` flags (effective while `gamemode == abilities_gm`).
    pub invulnerable: bool,
    pub may_fly: bool,
    pub instabuild: bool,
    pub may_build: bool,
    pub abilities_gm: u8,
    /// Cached `Attributes.SCALE` (default `1.0`, synced each tick from `effect`).
    pub scale: f64,
    /// Per-client-tick movement tracking reset by `S_CLIENT_TICK_END`.
    pub received_movement_this_tick: bool,
    pub received_position_this_tick: bool,

    pub tp_id: i32,
    pub tp_pending: bool,
    pub keep_alive: crate::net::KeepAliveTimer,
    pub ping_ms: i32,
    /// `ServerPlayer.lastActionTime`: reset on player activity for `player-idle-timeout`.
    pub last_action: Instant,

    pub view: i32,
    pub center: ChunkPos,
    pub stream_prev: Option<(ChunkPos, i32)>,
    pub loaded: AHashSet<ChunkPos>,
    pub queue: VecDeque<ChunkPos>,
    pub unacked: u32,
    pub max_unacked: u32,
    pub desired: f32,
    pub quota: f32,
    pub stream_dirty: bool,

    /// Entity ids (players and others) this client currently sees.
    pub tracked: AHashSet<i32>,
    /// Chunk the visibility pass last ran for (None: never ran).
    pub vis_chunk: Option<ChunkPos>,
    /// Entity spawns sent to this client in the current tick (see track::SPAWN_PER_TICK).
    pub spawned_tick: u32,
    /// Bytes queued to the socket and not yet written (shared with the writer task).
    pub backlog: std::sync::Arc<std::sync::atomic::AtomicUsize>,

    pub inv: Inventory,
    pub held: u8,
    pub health: f32,
    /// `Player.DATA_PLAYER_ABSORPTION_ID` (index 17): golden absorption hearts.
    pub absorption: f32,
    pub food: i32,
    pub saturation: f32,
    /// `Entity.remainingFireTicks`: > 0 while burning.
    pub fire_ticks: i16,
    /// Active `minecraft:invisibility` status flag (shared flag bit 5).
    pub invisible: bool,
    /// Active `minecraft:glowing` status flag (shared flag bit 6).
    pub glowing: bool,
    /// Vanilla `Entity.fallDistance`: downward travel since the last landing.
    pub fall_distance: f64,
    /// Velocity estimate (last move delta); vanilla `deltaMovement` for knockback.
    pub vel: [f64; 3],
    /// `LivingEntity.damageCooldownTime` (invulnerable ticks left after a hit).
    pub hurt_cooldown: i32,
    /// `LivingEntity.lastHurt`.
    pub last_hurt: f32,
    /// Last attacker entity id & tick (`LivingEntity.lastHurtByMob` / `OwnerHurtByTargetGoal`).
    pub last_hurt_by_eid: Option<i32>,
    pub last_hurt_by_ts: i32,
    pub last_hurt_by_no_retaliate: bool,
    /// Last mob/player attacked by this player (`LivingEntity.lastHurtMob` / `OwnerHurtTargetGoal`).
    pub last_hurt_target_eid: Option<i32>,
    pub last_hurt_target_ts: i32,
    /// `Player.attackStrengthTicker`, ticks since the last attack.
    pub attack_ticks: u32,
    /// `Player.takeXpDelay`, ticks before the next `ExperienceOrb` pickup.
    pub xp_pickup_cooldown: u8,
    /// Vanilla `Player.enchantmentSeed` (`XpSeed` in player NBT).
    pub enchantment_seed: i32,
    pub dead: bool,
    pub digging: Option<Dig>,
    /// Highest block-change sequence to acknowledge at the end of the tick (-1 = none).
    pub ack_seq: i32,
    /// Operator (permission level 4).
    pub op: bool,
    pub kick: Option<String>,
    pub joined_tick: u64,
    /// Head of the bed the player sleeps in (`Player.sleepingPos`), None when awake.
    pub sleep: Option<rine_protocol::BlockPos>,
    /// `Player.sleepCounter`: ticks in bed, then the wake-up countdown.
    pub sleep_timer: i32,
    /// Respawn point (`ServerPlayer.respawnConfig`), from a bed or `/spawnpoint`.
    pub respawn: Option<crate::game::cmd::commands::world::Respawn>,
    /// Vanilla 26.3 advancements progress (`PlayerAdvancements`).
    pub advancements: crate::advancements::PlayerAdvancements,
    /// Vanilla 26.3 player statistics (`ServerStatsCounter`).
    pub stats: crate::stats::PlayerStats,
    /// Ticks spent fall-flying (for 1 durability / 20 ticks elytra wear).
    pub fall_flying_ticks: u32,
    /// Riptide trident auto-spin-attack remaining ticks (`Pose.SPIN_ATTACK` = 4).
    pub spin_attack_ticks: u16,
    /// Active `FishingBobber` entity id when cast.
    pub fishing_bobber: Option<i32>,
    /// Per-item cooldown ready tick (`ItemCooldowns`).
    pub cooldowns: ahash::AHashMap<u32, u64>,
    pub custom_cooldowns: ahash::AHashMap<String, u64>,
    /// Vanilla `Entity.portalCooldown` (300 ticks after portal travel).
    pub portal_cooldown: i32,
    /// Vanilla `PortalProcessor.portalTime`: ticks spent inside a nether portal.
    pub portal_ticks: i32,
    /// Active portal kind (1=Nether, 2=End, 3=EndGateway) and entry block pos.
    pub portal_entry: Option<(u8, rine_protocol::BlockPos)>,
    /// True if intersecting a portal block during the current tick.
    pub in_portal_this_tick: bool,
    /// Vanilla `ServerPlayer.seenCredits` (End exit portal).
    pub seen_credits: bool,
    /// Vanilla `ServerPlayer.wonGame` (currently viewing End credits awaiting PERFORM_RESPAWN).
    pub won_game: bool,
    /// Overworld position when entering the Nether (for Nether travel advancement).
    pub entered_nether_pos: Option<[f64; 3]>,
    /// Vanilla `ServerPlayer.enteredLavaOnVehiclePosition` (`minecraft:ride_entity_in_lava`).
    pub entered_lava_vehicle_pos: Option<[f64; 3]>,
    /// Per-player Play-phase protocol state (cookies, plugin channels, spam throttlers, chat session).
    pub net_session: crate::net::PlaySession,
    /// Vanilla 26.3 per-player `ServerRecipeBook`.
    pub recipe_book: crate::components::recipe_book::ServerRecipeBook,
}

impl Player {
    pub fn new(np: NewPlayer, slot: usize, eid: i32, spawn: [f64; 3], gamemode: u8, view: i32) -> Self {
        let view = view.min(np.info.view_distance.max(2) as i32);
        let init_latency = np.info.latency_ms;
        let net_session = crate::net::PlaySession::new(
            10,
            10,
            &np.info.cookies,
            &np.info.channels,
            &np.info.config_payloads,
        );
        let now = Instant::now();
        Self {
            slot,
            eid,
            name: np.name,
            uuid: np.uuid,
            props: np.properties,
            info: np.info,
            addr: np.addr,
            inbound: np.inbound,
            injected_inbound: VecDeque::new(),
            outbound: np.outbound,
            alive: np.alive,
            out: Vec::with_capacity(32),
            out_post_netty: Vec::new(),
            pos: spawn,
            dim: rine_world::DimensionId::Overworld,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: false,
            horizontal_collision: false,
            sent_pos: spawn,
            sent_rot: (0.0, 0.0),
            sync_timer: 0,
            gamemode,
            previous_gamemode: None,
            flying: gamemode == 3,
            fall_flying: false,
            sneaking: false,
            sprinting: false,
            swimming: false,
            pose: POSE_STANDING,
            ticks_frozen: 0,
            warden_spawn_tracker: Default::default(),
            spawn_invulnerable_time: 0,
            client_loaded: false,
            client_loaded_timeout: 60,
            last_death_location: None,
            score: 0,
            walk_speed: 0.1,
            fly_speed: 0.05,
            invulnerable: gamemode == 1 || gamemode == 3,
            may_fly: gamemode == 1 || gamemode == 3,
            instabuild: gamemode == 1,
            may_build: gamemode != 2,
            abilities_gm: gamemode,
            scale: 1.0,
            received_movement_this_tick: false,
            received_position_this_tick: false,
            tp_id: 0,
            tp_pending: false,
            keep_alive: crate::net::KeepAliveTimer::new(now),
            ping_ms: init_latency,
            last_action: now,
            view,
            center: ChunkPos::new((spawn[0].floor() as i32) >> 4, (spawn[2].floor() as i32) >> 4),
            stream_prev: None,
            loaded: AHashSet::new(),
            queue: VecDeque::new(),
            unacked: 0,
            max_unacked: 1,
            desired: 9.0,
            quota: 0.0,
            stream_dirty: true,
            tracked: AHashSet::new(),
            vis_chunk: None,
            spawned_tick: 0,
            backlog: np.backlog,
            inv: Inventory::default(),
            held: 0,
            health: 20.0,
            absorption: 0.0,
            food: 20,
            saturation: 5.0,
            fire_ticks: 0,
            invisible: false,
            glowing: false,
            fall_distance: 0.0,
            vel: [0.0; 3],
            hurt_cooldown: 0,
            last_hurt: 0.0,
            last_hurt_by_eid: None,
            last_hurt_by_ts: 0,
            last_hurt_by_no_retaliate: false,
            last_hurt_target_eid: None,
            last_hurt_target_ts: 0,
            attack_ticks: 0,
            xp_pickup_cooldown: 0,
            enchantment_seed: initial_enchantment_seed(eid, np.uuid),
            dead: false,
            digging: None,
            ack_seq: -1,
            op: false,
            kick: None,
            joined_tick: 0,
            sleep: None,
            sleep_timer: 0,
            respawn: None,
            advancements: crate::advancements::PlayerAdvancements::new(),
            stats: crate::stats::PlayerStats::default(),
            fall_flying_ticks: 0,
            spin_attack_ticks: 0,
            fishing_bobber: None,
            cooldowns: ahash::AHashMap::new(),
            custom_cooldowns: ahash::AHashMap::new(),
            portal_cooldown: 0,
            portal_ticks: 0,
            portal_entry: None,
            in_portal_this_tick: false,
            seen_credits: false,
            won_game: false,
            entered_nether_pos: None,
            entered_lava_vehicle_pos: None,
            net_session,
            recipe_book: Default::default(),
        }
    }

    /// Rerolls `Player.enchantmentSeed` (`Player.onEnchantmentPerformed`).
    #[inline]
    pub fn reroll_enchantment_seed(&mut self) -> i32 {
        let mut x = (self.enchantment_seed as u32 as u64)
            ^ ((self.eid as u32 as u64) << 32)
            ^ std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos() as u64);
        x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
        x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let next = ((x ^ (x >> 31)) as i32) | 1;
        self.enchantment_seed = next;
        next
    }
    #[inline]
    pub fn send(&mut self, p: BytesMut) {
        self.out.push(crate::out::frame(p));
    }

    #[inline]
    pub fn send_post_netty(&mut self, p: BytesMut) {
        let idx = self.out.len();
        self.out.push(crate::out::frame(p));
        self.out_post_netty.push(idx);
    }

    #[inline]
    pub fn out_and_post_netty(&mut self) -> (&str, &mut Vec<Bytes>, &[usize]) {
        (&self.name, &mut self.out, &self.out_post_netty)
    }

    /// Queue a block_changed_ack; sent after this tick's block updates.
    pub fn ack(&mut self, seq: i32) {
        self.ack_seq = self.ack_seq.max(seq);
    }

    #[inline]
    pub fn send_frame(&mut self, f: Bytes) {
        self.out.push(f);
    }

    pub fn flush(&mut self) {
        self.out_post_netty.clear();
        if !self.out.is_empty() {
            let v = std::mem::take(&mut self.out);
            let n: usize = v.iter().map(|b| b.len()).sum();
            self.backlog.fetch_add(n, std::sync::atomic::Ordering::Relaxed);
            let _ = self.outbound.send(Out::Batch(v));
        }
    }

    pub fn chunk(&self) -> ChunkPos {
        ChunkPos::new((self.pos[0].floor() as i32) >> 4, (self.pos[2].floor() as i32) >> 4)
    }

    pub fn teleport(&mut self, x: f64, y: f64, z: f64, yaw: f32, pitch: f32) {
        self.tp_id += 1;
        self.tp_pending = true;
        self.pos = [x, y, z];
        self.yaw = yaw;
        self.pitch = pitch;
        self.fall_distance = 0.0;
        let p = crate::out::player_position(self.tp_id, x, y, z, yaw, pitch);
        self.send(p);
        self.stream_dirty = true;
    }

    /// Vanilla `ServerPlayer.acceptsSystemMessages(overlay)`.
    #[inline]
    pub fn accepts_system(&self, overlay: bool) -> bool {
        self.info.chat_mode != 2 || overlay
    }

    /// Vanilla `ServerPlayer.acceptsChatMessages()`.
    #[inline]
    pub fn accepts_chat(&self) -> bool {
        self.info.chat_mode == 0
    }

    pub fn msg(&mut self, t: &rine_protocol::text::Text) {
        if !self.accepts_system(false) {
            return;
        }
        let p = if self.info.chat_colors {
            crate::out::system_chat(t, false)
        } else {
            crate::out::system_chat(&strip_chat_colors(t), false)
        };
        self.send(p);
    }

    /// Sends a player chat message respecting `ClientInfo.chat_mode` (`FULL` only)
    /// and `ClientInfo.chat_colors`.
    pub fn send_chat(&mut self, t: &rine_protocol::text::Text) {
        if !self.accepts_chat() {
            return;
        }
        let p = if self.info.chat_colors {
            crate::out::system_chat(t, false)
        } else {
            crate::out::system_chat(&strip_chat_colors(t), false)
        };
        self.send(p);
    }

    /// Effective `(invulnerable, may_fly, instabuild, may_build)` flags.
    /// Falls back to gamemode defaults if `gamemode` changed since abilities were set.
    #[inline]
    pub fn effective_abilities(&self) -> (bool, bool, bool, bool) {
        if self.gamemode == 3 {
            return (true, true, false, false);
        }
        if self.gamemode == self.abilities_gm {
            (self.invulnerable, self.may_fly, self.instabuild, self.may_build)
        } else {
            (self.gamemode == 1, self.gamemode == 1, self.gamemode == 1, self.gamemode != 2)
        }
    }

    /// Syncs stored ability flags to the vanilla defaults for `self.gamemode`.
    pub fn sync_abilities_to_gamemode(&mut self) {
        let gm = self.gamemode;
        self.abilities_gm = gm;
        self.invulnerable = gm == 1 || gm == 3;
        self.may_fly = gm == 1 || gm == 3;
        self.instabuild = gm == 1;
        self.may_build = gm != 2 && gm != 3;
        if gm == 3 {
            self.flying = true;
        } else if !self.may_fly {
            self.flying = false;
        }
    }

    pub fn abilities_packet(&self) -> BytesMut {
        let (invuln, may_fly, instabuild, _) = self.effective_abilities();
        let flying = self.gamemode == 3 || (self.flying && may_fly);
        let mut flags = 0u8;
        if invuln {
            flags |= 0x01;
        }
        if flying {
            flags |= 0x02;
        }
        if may_fly {
            flags |= 0x04;
        }
        if instabuild {
            flags |= 0x08;
        }
        crate::out::abilities(flags, self.fly_speed, self.walk_speed)
    }

    pub fn inventory_packet(&mut self) -> BytesMut {
        self.inv.state_id = self.inv.state_id.wrapping_add(1) & 0x7FFF;
        crate::out::container_content(0, self.inv.state_id, &self.inv.slots, &self.inv.cursor)
    }

    /// Sends full player inventory safely, splitting large nested slots if total wire > 4 MiB.
    pub fn send_inventory(&mut self) {
        self.inv.state_id = self.inv.state_id.wrapping_add(1) & 0x7FFF;
        for pkt in crate::out::container_content_packets(0, self.inv.state_id, &self.inv.slots, &self.inv.cursor) {
            self.send(pkt);
        }
    }

    /// Sends a single changed player inventory slot (`C_CONTAINER_SET_SLOT`).
    pub fn send_inventory_slot(&mut self, slot: usize) {
        self.inv.state_id = self.inv.state_id.wrapping_add(1) & 0x7FFF;
        let pkt = crate::out::container_slot(0, self.inv.state_id, slot as i16, &self.inv.slots[slot]);
        self.send(pkt);
    }

    /// Enqueues a synthetic inbound play packet injected by a plugin.
    #[inline]
    pub fn push_injected_inbound(&mut self, data: BytesMut) {
        self.injected_inbound.push_back(data);
    }

    /// Pops the next plugin-injected inbound play packet, if any.
    #[inline]
    pub fn pop_injected_inbound(&mut self) -> Option<BytesMut> {
        self.injected_inbound.pop_front()
    }

    /// Vanilla `Player.getDesiredPose`.
    #[inline]
    pub fn desired_pose(&self) -> u8 {
        if self.sleep.is_some() {
            POSE_SLEEPING
        } else if self.swimming {
            POSE_SWIMMING
        } else if self.fall_flying {
            POSE_FALL_FLYING
        } else if self.spin_attack_ticks > 0 {
            POSE_SPIN_ATTACK
        } else if self.sneaking && !self.flying {
            POSE_CROUCHING
        } else {
            POSE_STANDING
        }
    }

    /// Vanilla `LivingEntity.getDimensions(pose).height()` scaled by `Attributes.SCALE`.
    #[inline]
    pub fn height(&self) -> f64 {
        scaled_pose_height(self.pose, self.scale)
    }

    /// Vanilla player half-width (`0.3`) scaled by `Attributes.SCALE`.
    #[inline]
    pub fn half_width(&self) -> f64 {
        0.3 * self.scale
    }

    pub fn eye(&self) -> [f64; 3] {
        [self.pos[0], self.pos[1] + scaled_pose_eye_height(self.pose, self.scale), self.pos[2]]
    }
}

fn initial_enchantment_seed(eid: i32, uuid: Uuid) -> i32 {
    let mut x = (uuid.as_u128() as u64)
        ^ ((uuid.as_u128() >> 64) as u64)
        ^ (eid as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ (x >> 31)) as i32) | 1
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_keeps_wear_and_never_merges_different_wear() {
        rine_data::init();
        let pick = crate::game::items::id("minecraft:iron_pickaxe").unwrap();
        let stone = crate::game::items::id("minecraft:stone").unwrap();
        let mut inv = Inventory::default();
        assert_eq!(inv.add(Stack::damaged(pick, 1, 30)), 0);
        assert_eq!(inv.slots[36].damage, 30);
        assert_eq!(inv.add(Stack::damaged(stone, 3, 0)), 0);
        assert_eq!(inv.add(Stack::damaged(stone, 2, 1)), 0);
        assert_eq!((inv.slots[37].count, inv.slots[37].damage), (3, 0));
        assert_eq!((inv.slots[38].count, inv.slots[38].damage), (2, 1));
    }

    #[test]
    fn scaled_pose_heights_and_effective_max_stack_in_inventory_add() {
        rine_data::init();
        assert!((scaled_pose_height(POSE_STANDING, 2.0) - 3.6).abs() < 1e-9);
        assert!((scaled_pose_eye_height(POSE_STANDING, 2.0) - 3.24).abs() < 1e-9);
        assert!((scaled_pose_height(POSE_CROUCHING, 0.5) - 0.75).abs() < 1e-9);
        assert!((scaled_pose_eye_height(POSE_CROUCHING, 0.5) - 0.635).abs() < 1e-9);

        let stone = crate::game::items::id("minecraft:stone").unwrap();
        let max_stack_ty = crate::components::ids().max_stack_size;
        let mut p16 = crate::components::ComponentPatch::default();
        p16.set(max_stack_ty, crate::components::ComponentVal::Nbt(rine_protocol::nbt::Tag::Int(16)));
        let mut inv = Inventory::default();
        assert_eq!(inv.add(Stack::with_patch(stone, 20, 0, Some(p16))), 0);
        assert_eq!(inv.slots[36].count, 16);
        assert_eq!(inv.slots[37].count, 4);

        let mut p99 = crate::components::ComponentPatch::default();
        p99.set(max_stack_ty, crate::components::ComponentVal::Nbt(rine_protocol::nbt::Tag::Int(99)));
        assert_eq!(inv.add(Stack::with_patch(stone, 80, 0, Some(p99))), 0);
        assert_eq!(inv.slots[38].count, 80);
    }
}
