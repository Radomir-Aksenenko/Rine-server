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
        let max = max_stack(stack.item);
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

pub struct Player {
    pub slot: usize,
    pub eid: i32,
    pub name: String,
    pub uuid: Uuid,
    pub props: Vec<(String, String, Option<String>)>,
    pub info: ClientInfo,
    pub inbound: crossbeam_channel::Receiver<BytesMut>,
    pub outbound: UnboundedSender<Out>,
    pub alive: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// Frames queued during this tick, flushed once at tick end.
    pub out: Vec<Bytes>,

    pub pos: [f64; 3],
    pub yaw: f32,
    pub pitch: f32,
    pub on_ground: bool,
    /// Last state broadcast to viewers (for relative moves).
    pub sent_pos: [f64; 3],
    pub sent_rot: (f32, f32),
    pub sync_timer: u32,
    pub gamemode: u8,
    pub flying: bool,
    pub fall_flying: bool,
    pub sneaking: bool,
    pub sprinting: bool,

    pub tp_id: i32,
    pub tp_pending: bool,
    pub ka_id: i64,
    pub ka_sent: Option<Instant>,
    pub ping_ms: i32,
    pub last_ka_reply: Instant,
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
    /// `Player.attackStrengthTicker`, ticks since the last attack.
    pub attack_ticks: u32,
    /// `Player.takeXpDelay`, ticks before the next `ExperienceOrb` pickup.
    pub xp_pickup_cooldown: u8,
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
    /// Ticks spent fall-flying (for 1 durability / 20 ticks elytra wear).
    pub fall_flying_ticks: u32,
    /// Riptide trident auto-spin-attack remaining ticks (`Pose.SPIN_ATTACK` = 4).
    pub spin_attack_ticks: u16,
    /// Active `FishingBobber` entity id when cast.
    pub fishing_bobber: Option<i32>,
    /// Per-item cooldown ready tick (`ItemCooldowns`).
    pub cooldowns: ahash::AHashMap<u32, u64>,
}

impl Player {
    pub fn new(np: NewPlayer, slot: usize, eid: i32, spawn: [f64; 3], gamemode: u8, view: i32) -> Self {
        let view = view.min(np.info.view_distance.max(2) as i32);
        Self {
            slot,
            eid,
            name: np.name,
            uuid: np.uuid,
            props: np.properties,
            info: np.info,
            inbound: np.inbound,
            outbound: np.outbound,
            alive: np.alive,
            out: Vec::with_capacity(32),
            pos: spawn,
            yaw: 0.0,
            pitch: 0.0,
            on_ground: false,
            sent_pos: spawn,
            sent_rot: (0.0, 0.0),
            sync_timer: 0,
            gamemode,
            flying: false,
            fall_flying: false,
            sneaking: false,
            sprinting: false,
            tp_id: 0,
            tp_pending: false,
            ka_id: 0,
            ka_sent: None,
            ping_ms: 0,
            last_ka_reply: Instant::now(),
            last_action: Instant::now(),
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
            attack_ticks: 0,
            xp_pickup_cooldown: 0,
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
            fall_flying_ticks: 0,
            spin_attack_ticks: 0,
            fishing_bobber: None,
            cooldowns: ahash::AHashMap::new(),
        }
    }

    #[inline]
    pub fn send(&mut self, p: BytesMut) {
        self.out.push(crate::out::frame(p));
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

    pub fn msg(&mut self, t: &rine_protocol::text::Text) {
        let p = crate::out::system_chat(t, false);
        self.send(p);
    }

    pub fn abilities_packet(&self) -> BytesMut {
        let (mut flags, fly) = match self.gamemode {
            1 => (0x01 | 0x04 | 0x08, 0.05f32),
            3 => (0x01 | 0x02 | 0x04, 0.05),
            _ => (0, 0.05),
        };
        if self.flying && self.gamemode == 1 {
            flags |= 0x02;
        }
        crate::out::abilities(flags, fly, 0.1)
    }

    pub fn inventory_packet(&mut self) -> BytesMut {
        self.inv.state_id = self.inv.state_id.wrapping_add(1) & 0x7FFF;
        crate::out::container_content(0, self.inv.state_id, &self.inv.slots, &self.inv.cursor)
    }

    pub fn eye(&self) -> [f64; 3] {
        let h = if self.sneaking { 1.27 } else { 1.62 };
        [self.pos[0], self.pos[1] + h, self.pos[2]]
    }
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
}
