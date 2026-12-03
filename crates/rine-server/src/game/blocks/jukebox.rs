//! Vanilla 26.3 `JukeboxBlock`, `JukeboxBlockEntity`, `JukeboxSong`,
//! `JukeboxSongPlayer`, `JukeboxSongs`, and `JukeboxPlayable` mechanics.
//!
//! All block states, registry songs (`minecraft:jukebox_song`), and default
//! `minecraft:jukebox_playable` item mappings are compiled once into flat O(1)
//! lookup tables. `Jukebox::server_tick` performs zero heap allocations and
//! zero string comparisons.

use crate::components;
use crate::game::blockent;
use crate::stack::Stack;
use rine_protocol::nbt::Tag;
use std::sync::OnceLock;

/// `LevelEvent.SOUND_PLAY_JUKEBOX_SONG`.
pub const LEVEL_EVENT_PLAY_SONG: i32 = 1010;
/// `LevelEvent.SOUND_STOP_JUKEBOX_SONG`.
pub const LEVEL_EVENT_STOP_SONG: i32 = 1011;
/// `JukeboxSong.SONG_END_PADDING_TICKS`.
pub const SONG_END_PADDING_TICKS: i64 = 20;
/// `JukeboxSongPlayer.PLAY_EVENT_INTERVAL_TICKS`.
pub const PLAY_EVENT_INTERVAL_TICKS: i64 = 20;
/// `ContainerSingleItem.MAX_STACK`.
pub const MAX_STACK_SIZE: i32 = 1;

const NO_SONG: u16 = u16::MAX;

/// Vanilla 26.3 `JukeboxSongs.bootstrap` table: `(song_name, item_name, length_in_seconds, comparator_output)`.
const VANILLA_SONGS: &[(&str, &str, f32, u8)] = &[
    ("minecraft:13", "music_disc_13", 178.0, 1),
    ("minecraft:cat", "music_disc_cat", 185.0, 2),
    ("minecraft:blocks", "music_disc_blocks", 345.0, 3),
    ("minecraft:chirp", "music_disc_chirp", 185.0, 4),
    ("minecraft:far", "music_disc_far", 174.0, 5),
    ("minecraft:mall", "music_disc_mall", 197.0, 6),
    ("minecraft:mellohi", "music_disc_mellohi", 96.0, 7),
    ("minecraft:stal", "music_disc_stal", 150.0, 8),
    ("minecraft:strad", "music_disc_strad", 188.0, 9),
    ("minecraft:ward", "music_disc_ward", 251.0, 10),
    ("minecraft:11", "music_disc_11", 71.0, 11),
    ("minecraft:wait", "music_disc_wait", 238.0, 12),
    ("minecraft:pigstep", "music_disc_pigstep", 149.0, 13),
    ("minecraft:otherside", "music_disc_otherside", 195.0, 14),
    ("minecraft:5", "music_disc_5", 178.0, 15),
    ("minecraft:relic", "music_disc_relic", 218.0, 14),
    ("minecraft:precipice", "music_disc_precipice", 299.0, 13),
    ("minecraft:creator", "music_disc_creator", 176.0, 12),
    ("minecraft:creator_music_box", "music_disc_creator_music_box", 73.0, 11),
    ("minecraft:tears", "music_disc_tears", 175.0, 10),
    ("minecraft:lava_chicken", "music_disc_lava_chicken", 134.0, 9),
    ("minecraft:bounce", "music_disc_bounce", 234.0, 8),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedSong {
    /// Index in `minecraft:jukebox_song` registry (used for `LevelEvent.SOUND_PLAY_JUKEBOX_SONG`).
    pub registry_id: Option<i32>,
    /// `JukeboxSong.lengthInTicks()` = `Mth.ceil(lengthInSeconds * 20.0F)`.
    pub length_in_ticks: i64,
    /// `JukeboxSong.comparatorOutput()` (`0..=15`).
    pub comparator_output: u8,
}

impl ResolvedSong {
    /// Vanilla `JukeboxSong.hasFinished(long ticksElapsed)`.
    #[inline]
    pub fn has_finished(self, ticks_elapsed: i64) -> bool {
        ticks_elapsed >= self.length_in_ticks + SONG_END_PADDING_TICKS
    }
}

struct JukeboxLut {
    is_jukebox_state: Vec<bool>,
    has_record_state: Vec<bool>,
    state_empty: u16,
    state_filled: u16,
    songs: Vec<Option<ResolvedSong>>,
    item_default_song: Vec<u16>,
    note_particle_id: u32,
}

static LUT: OnceLock<JukeboxLut> = OnceLock::new();

fn lut() -> &'static JukeboxLut {
    LUT.get_or_init(|| {
        let d = rine_data::get();
        let b = &d.blocks;
        let n_states = b.states.len();
        let mut is_jukebox_state = vec![false; n_states];
        let mut has_record_state = vec![false; n_states];
        let mut state_empty = 0u16;
        let mut state_filled = 0u16;
        if let Some(bi) = b.block("minecraft:jukebox") {
            for s in bi.min_state..(bi.min_state + bi.state_count) {
                let st = s as u16;
                is_jukebox_state[s as usize] = true;
                let has = b.get_prop(st, "has_record") == Some("true");
                has_record_state[s as usize] = has;
                if has {
                    state_filled = st;
                } else {
                    state_empty = st;
                }
            }
        }

        let reg = d.registries.find("minecraft:jukebox_song");
        let reg_len = reg.map_or(0, |r| r.entries.len());
        let mut songs = vec![None; reg_len];
        let mut item_default_song = vec![NO_SONG; d.items.items.len()];

        for &(song_name, item_name, length_sec, comp_out) in VANILLA_SONGS {
            if let Some(id) = reg.and_then(|r| r.id(song_name)) {
                let idx = id as usize;
                if idx < songs.len() {
                    songs[idx] = Some(ResolvedSong {
                        registry_id: Some(id as i32),
                        length_in_ticks: (length_sec * 20.0_f32).ceil() as i64,
                        comparator_output: comp_out,
                    });
                }
                if let Some(item_id) = crate::game::items::id(item_name) {
                    if (item_id as usize) < item_default_song.len() {
                        item_default_song[item_id as usize] = id as u16;
                    }
                }
            }
        }

        let note_particle_id = d
            .registries
            .id("minecraft:particle_type", "minecraft:note")
            .unwrap_or(u32::MAX);

        JukeboxLut {
            is_jukebox_state,
            has_record_state,
            state_empty,
            state_filled,
            songs,
            item_default_song,
            note_particle_id,
        }
    })
}

/// True when `state` is `minecraft:jukebox`.
#[inline]
pub fn is_jukebox_state(state: u16) -> bool {
    lut().is_jukebox_state.get(state as usize).copied().unwrap_or(false)
}

/// True when `state` is `minecraft:jukebox[has_record=true]`.
#[inline]
pub fn has_record_state(state: u16) -> bool {
    lut().has_record_state.get(state as usize).copied().unwrap_or(false)
}

/// Returns the jukebox block state with `has_record = has`.
#[inline]
pub fn state_with_record(has: bool) -> u16 {
    let l = lut();
    if has { l.state_filled } else { l.state_empty }
}

/// Particle type ID for `minecraft:note`.
#[inline]
pub fn note_particle_id() -> u32 {
    lut().note_particle_id
}

/// Resolves `JukeboxSong.fromStack(ItemStack)` with O(1) LUT fast-path for
/// unpatched vanilla music discs and full support for patched `minecraft:jukebox_playable`.
#[inline]
pub fn resolve_song(stack: &Stack) -> Option<ResolvedSong> {
    if stack.is_empty() {
        return None;
    }
    let l = lut();
    if let Some(patch) = stack.patch.as_deref() {
        let comp_id = components::ids().jukebox_playable;
        if patch.is_removed(comp_id) {
            return None;
        }
        if let Some(tag) = patch.get_nbt(comp_id) {
            return resolve_song_tag(tag, l);
        }
    }
    let sid = l.item_default_song.get(stack.item as usize).copied().unwrap_or(NO_SONG);
    if sid == NO_SONG {
        return None;
    }
    l.songs.get(sid as usize).copied().flatten()
}

fn resolve_song_tag(tag: &Tag, l: &JukeboxLut) -> Option<ResolvedSong> {
    match tag {
        Tag::String(s) => {
            let id = rine_data::get()
                .registries
                .find("minecraft:jukebox_song")?
                .id_with_default_ns(s)?;
            l.songs.get(id as usize).copied().flatten()
        }
        Tag::Compound(_) => {
            let len_sec = match tag.get("length_in_seconds") {
                Some(Tag::Float(f)) => *f,
                Some(Tag::Double(d)) => *d as f32,
                Some(Tag::Int(i)) => *i as f32,
                _ => return None,
            };
            if len_sec <= 0.0 || !len_sec.is_finite() {
                return None;
            }
            let comp = match tag.get("comparator_output") {
                Some(Tag::Int(i)) => (*i).clamp(0, 15) as u8,
                Some(Tag::Byte(b)) => (*b).clamp(0, 15) as u8,
                _ => 0,
            };
            Some(ResolvedSong {
                registry_id: None,
                length_in_ticks: (len_sec * 20.0_f32).ceil() as i64,
                comparator_output: comp,
            })
        }
        _ => None,
    }
}

/// Vanilla `ItemStack.has(DataComponents.JUKEBOX_PLAYABLE)`.
#[inline]
pub fn has_jukebox_playable(stack: &Stack) -> bool {
    resolve_song(stack).is_some()
}

/// Side effects produced by inserting, removing, or popping out a record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JukeboxAction {
    pub has_record: bool,
    pub play_song_id: Option<i32>,
    pub stop_song: bool,
    pub notify_neighbors: bool,
}

/// Side effects produced by one server tick of `JukeboxSongPlayer.tick`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TickOut {
    pub stopped: bool,
    pub emit_note_particle: bool,
    pub changed: bool,
}

/// Live `JukeboxBlockEntity` + `JukeboxSongPlayer` state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Jukebox {
    item: Stack,
    playing_song: Option<ResolvedSong>,
    ticks_since_song_started: i64,
    pending_action: Option<JukeboxAction>,
}

impl Jukebox {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn is_default(&self) -> bool {
        self.item.is_empty() && self.playing_song.is_none()
    }

    #[inline]
    pub fn item(&self) -> &Stack {
        &self.item
    }

    #[inline]
    pub fn is_playing(&self) -> bool {
        self.playing_song.is_some()
    }

    #[inline]
    pub fn ticks_since_song_started(&self) -> i64 {
        self.ticks_since_song_started
    }

    /// Vanilla `JukeboxBlockEntity.getComparatorOutput()`.
    #[inline]
    pub fn comparator_output(&self) -> u8 {
        resolve_song(&self.item).map_or(0, |s| s.comparator_output)
    }

    /// Vanilla `JukeboxBlockEntity.setTheItem(ItemStack)`.
    pub fn set_item(&mut self, stack: Stack) -> JukeboxAction {
        self.item = stack;
        let has_record = !self.item.is_empty();
        if has_record {
            if let Some(song) = resolve_song(&self.item) {
                self.playing_song = Some(song);
                self.ticks_since_song_started = 0;
                return JukeboxAction {
                    has_record: true,
                    play_song_id: song.registry_id,
                    stop_song: false,
                    notify_neighbors: true,
                };
            }
        }
        let was_playing = self.playing_song.take().is_some();
        self.ticks_since_song_started = 0;
        JukeboxAction {
            has_record,
            play_song_id: None,
            stop_song: was_playing,
            notify_neighbors: was_playing,
        }
    }

    /// Used by hopper/dropper mutations (`blockinv::mutate_slice`); the resulting
    /// world/level-event/redstone action is drained by `sync_jukebox_block`.
    pub fn set_item_deferred(&mut self, stack: Stack) {
        let act = self.set_item(stack);
        self.pending_action = Some(act);
    }

    /// Reconciles a deferred container mutation (hopper/dropper) against the live
    /// block state, returning the new block state (if changed) and playback/redstone action.
    pub fn reconcile_container_change(&mut self, cur_state: u16) -> Option<(Option<u16>, JukeboxAction)> {
        let act = self.pending_action.take()?;
        let next_state = if is_jukebox_state(cur_state) {
            let desired = state_with_record(act.has_record);
            (desired != cur_state).then_some(desired)
        } else {
            None
        };
        Some((next_state, act))
    }

    /// Vanilla `JukeboxBlockEntity.popOutTheItem()`.
    pub fn pop_out(&mut self) -> Option<(Stack, JukeboxAction)> {
        if self.item.is_empty() {
            return None;
        }
        let taken = std::mem::replace(&mut self.item, Stack::EMPTY);
        let was_playing = self.playing_song.take().is_some();
        self.ticks_since_song_started = 0;
        Some((
            taken,
            JukeboxAction {
                has_record: false,
                play_song_id: None,
                stop_song: was_playing,
                notify_neighbors: true,
            },
        ))
    }

    /// Vanilla `JukeboxSongPlayer.tick(LevelAccessor, BlockState)`.
    pub fn server_tick(&mut self) -> TickOut {
        let Some(song) = self.playing_song else {
            return TickOut::default();
        };
        if song.has_finished(self.ticks_since_song_started) {
            self.playing_song = None;
            self.ticks_since_song_started = 0;
            return TickOut {
                stopped: true,
                emit_note_particle: false,
                changed: true,
            };
        }
        let emit_note_particle = self.ticks_since_song_started % PLAY_EVENT_INTERVAL_TICKS == 0;
        self.ticks_since_song_started += 1;
        TickOut {
            stopped: false,
            emit_note_particle,
            changed: true,
        }
    }

    /// Vanilla `JukeboxBlockEntity.loadAdditional(ValueInput)`.
    pub fn from_nbt(nbt: Option<&Tag>) -> Self {
        let Some(t) = nbt else { return Self::default() };
        let item = t.get("RecordItem").and_then(Stack::from_nbt).unwrap_or(Stack::EMPTY);
        let mut playing_song = None;
        let mut ticks_since_song_started = 0i64;
        if let Some(ticks) = long_of(t, "ticks_since_song_started") {
            if let Some(song) = resolve_song(&item) {
                if !song.has_finished(ticks) {
                    playing_song = Some(song);
                    ticks_since_song_started = ticks;
                }
            }
        }
        Self {
            item,
            playing_song,
            ticks_since_song_started,
            pending_action: None,
        }
    }

    /// Vanilla `JukeboxBlockEntity.saveAdditional(ValueOutput)`.
    pub fn write_nbt(&self, out: &mut Tag) {
        if !self.item.is_empty() {
            let mut budget = components::DEFAULT_NBT_BUDGET;
            blockent::put(out, "RecordItem", self.item.to_nbt_budgeted(&mut budget));
        } else if let Tag::Compound(fields) = out {
            fields.retain(|(k, _)| k != "RecordItem");
        }
        if self.playing_song.is_some() {
            blockent::put(out, "ticks_since_song_started", Tag::Long(self.ticks_since_song_started));
        } else if let Tag::Compound(fields) = out {
            fields.retain(|(k, _)| k != "ticks_since_song_started");
        }
    }
}

fn long_of(tag: &Tag, key: &str) -> Option<i64> {
    match tag.get(key) {
        Some(Tag::Long(v)) => Some(*v),
        Some(Tag::Int(v)) => Some(*v as i64),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disc(name: &str) -> Stack {
        let id = crate::game::items::id(name).expect("disc item exists");
        Stack::new(id, 1)
    }

    #[test]
    fn vanilla_discs_resolve_comparator_and_length() {
        rine_data::init();
        let cat = resolve_song(&disc("music_disc_cat")).expect("cat song");
        assert_eq!(cat.comparator_output, 2);
        assert_eq!(cat.length_in_ticks, 185 * 20);
        assert!(cat.registry_id.is_some());

        let five = resolve_song(&disc("music_disc_5")).expect("5 song");
        assert_eq!(five.comparator_output, 15);
        assert_eq!(five.length_in_ticks, 178 * 20);

        let bounce = resolve_song(&disc("music_disc_bounce")).expect("bounce song");
        assert_eq!(bounce.comparator_output, 8);
        assert_eq!(bounce.length_in_ticks, 234 * 20);

        let stone = Stack::new(crate::game::items::id("stone").unwrap(), 1);
        assert!(resolve_song(&stone).is_none());
    }

    #[test]
    fn patched_jukebox_playable_overrides_and_removes() {
        rine_data::init();
        let c = components::ids();
        // Custom item with patched jukebox_playable component
        let mut stick = Stack::new(crate::game::items::id("stick").unwrap(), 1);
        stick.set_component_nbt(c.jukebox_playable, Tag::String("minecraft:pigstep".to_string()));
        let song = resolve_song(&stick).expect("patched stick song");
        assert_eq!(song.comparator_output, 13);
        assert_eq!(song.length_in_ticks, 149 * 20);

        // Vanilla disc with removed jukebox_playable component
        let mut muted = disc("music_disc_cat");
        muted.remove_component(c.jukebox_playable);
        assert!(resolve_song(&muted).is_none());
    }

    #[test]
    fn song_player_ticks_note_interval_and_padding_stop() {
        rine_data::init();
        let mut jb = Jukebox::new();
        let mut custom = Stack::new(crate::game::items::id("stick").unwrap(), 1);
        custom.set_component_nbt(
            components::ids().jukebox_playable,
            Tag::compound()
                .with("sound_event", Tag::String("minecraft:music_disc.cat".to_string()))
                .with("description", Tag::String("test".to_string()))
                .with("length_in_seconds", Tag::Float(1.0))
                .with("comparator_output", Tag::Int(7)),
        );
        let act = jb.set_item(custom);
        assert!(act.has_record);
        assert!(act.notify_neighbors);
        assert!(jb.is_playing());
        assert_eq!(jb.comparator_output(), 7);

        // 1.0s = 20 ticks + 20 padding = 40 ticks before hasFinished(40) == true
        let mut note_ticks = Vec::new();
        for t in 0..40 {
            let out = jb.server_tick();
            assert!(!out.stopped, "stopped early at tick {t}");
            if out.emit_note_particle {
                note_ticks.push(t);
            }
        }
        assert_eq!(note_ticks, vec![0, 20]);
        assert!(jb.is_playing());

        let stop_out = jb.server_tick();
        assert!(stop_out.stopped);
        assert!(!jb.is_playing());
        // Record remains in jukebox, comparator output still 7!
        assert!(!jb.item().is_empty());
        assert_eq!(jb.comparator_output(), 7);
    }

    #[test]
    fn nbt_roundtrip_preserves_record_and_playing_ticks() {
        rine_data::init();
        let mut jb = Jukebox::new();
        jb.set_item(disc("music_disc_11"));
        for _ in 0..25 {
            jb.server_tick();
        }
        let mut tag = Tag::compound();
        jb.write_nbt(&mut tag);
        assert!(tag.get("RecordItem").is_some());
        assert_eq!(tag.get("ticks_since_song_started"), Some(&Tag::Long(25)));

        let loaded = Jukebox::from_nbt(Some(&tag));
        assert!(loaded.is_playing());
        assert_eq!(loaded.ticks_since_song_started(), 25);
        assert_eq!(loaded.comparator_output(), 11);
    }

    #[test]
    fn jukebox_end_to_end() {
        use crate::game::{blockinv, containers, entity::Kind, redstone};
        use crate::game::redstone::game_tests::setup;
        use rine_protocol::BlockPos;
        use rine_world::ChunkPos;
        use std::sync::atomic::{AtomicBool, AtomicUsize};
        use std::sync::Arc;

        let mut g = setup("jukebox-e2e");
        let base_cp = ChunkPos::new(137, 137);
        let mut ch = rine_world::Chunk::new(base_cp);
        ch.finish_bulk();
        g.world.chunks.insert(
            base_cp,
            crate::game::world::ChunkSlot {
                chunk: Box::new(ch),
                frame: None,
                forget_frame: None,
                viewers: Vec::new(),
                idle_since: 0,
                uid: 1,
            },
        );
        let o = BlockPos::new(base_cp.x * 16 + 8, 200, base_cp.z * 16 + 8);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (in_tx, in_rx) = crossbeam_channel::unbounded();
        let _ = g.shared.new_players.send(crate::net::NewPlayer {
            uuid: crate::net::offline_uuid("jukeboxer"),
            name: "jukeboxer".to_string(),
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
        let slot = g.players.iter().flatten().find(|p| p.name == "jukeboxer").expect("player joined").slot;
        if let Some(p) = g.player(slot) {
            p.pos = [o.x as f64 + 0.5, o.y as f64, o.z as f64 + 2.5];
            p.gamemode = 0;
        }
        let _keep_tx = in_tx;

        let jb_empty = state_with_record(false);
        g.world.set_block(o, jb_empty);
        for _ in 0..2 {
            g.do_tick();
        }

        let cat_id = crate::game::items::id("music_disc_cat").unwrap();
        let five_id = crate::game::items::id("music_disc_5").unwrap();
        let stone_id = crate::game::items::id("stone").unwrap();

        // 1. Non-disc item does not insert into empty jukebox.
        let stone = Stack::new(stone_id, 1);
        g.player(slot).unwrap().inv.slots[36] = stone.clone();
        let cur = g.world.get_block(o.x, o.y, o.z);
        assert!(!containers::interact_jukebox(&mut g, slot, 36, true, o, cur, &stone));
        assert!(!has_record_state(g.world.get_block(o.x, o.y, o.z)));
        assert!(!containers::jukebox_playing(o));
        assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(0));

        // 2. Right-clicking with music_disc_cat inserts disc, sets has_record=true, starts playing,
        //    emits redstone signal 15 and comparator output 2, consumes disc, and awards PLAY_RECORD stat.
        let cat = Stack::new(cat_id, 1);
        g.player(slot).unwrap().inv.slots[36] = cat.clone();
        let cur = g.world.get_block(o.x, o.y, o.z);
        assert!(containers::interact_jukebox(&mut g, slot, 36, true, o, cur, &cat));
        assert!(g.player(slot).unwrap().inv.slots[36].is_empty(), "disc consumed in survival");
        assert!(has_record_state(g.world.get_block(o.x, o.y, o.z)));
        assert!(containers::jukebox_playing(o));
        assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(2));
        assert_eq!(redstone::signal(&g, o, 0), 15);
        assert_eq!(
            g.player(slot).unwrap().stats.get(crate::stats::StatKey::custom(crate::stats::custom::PLAY_RECORD)),
            1
        );

        // 3. Right-clicking filled jukebox pops out the disc, clears has_record, stops playing,
        //    and drops redstone + comparator output to 0.
        let before_cats: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
            Kind::Item { stack, .. } if !e.removed && stack.item == cat_id => Some(stack.count),
            _ => None,
        }).sum();
        let cur = g.world.get_block(o.x, o.y, o.z);
        assert!(containers::interact_jukebox(&mut g, slot, 36, true, o, cur, &Stack::EMPTY));
        let after_cats: i32 = g.entities.list.iter().filter_map(|e| match &e.kind {
            Kind::Item { stack, .. } if !e.removed && stack.item == cat_id => Some(stack.count),
            _ => None,
        }).sum();
        assert_eq!(after_cats - before_cats, 1, "popped out disc must spawn as item entity");
        assert!(!has_record_state(g.world.get_block(o.x, o.y, o.z)));
        assert!(!containers::jukebox_playing(o));
        assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(0));
        assert_eq!(redstone::signal(&g, o, 0), 0);

        // 4. Hopper above pushes music_disc_5 (rejecting stone), sets has_record=true, starts playing,
        //    comparator output = 15, redstone signal = 15.
        let b = &rine_data::get().blocks;
        let hop_st = b.parse_state("minecraft:hopper[facing=down,enabled=true]").unwrap();
        let hop_in = o.offset(0, 1, 0);
        g.world.set_block(hop_in, hop_st);
        let mut h_items = vec![Stack::EMPTY; 5];
        h_items[0] = Stack::new(stone_id, 4);
        h_items[1] = Stack::new(five_id, 1);
        containers::set_block_items(&mut g, hop_in, h_items);
        for _ in 0..12 {
            g.do_tick();
        }
        assert!(has_record_state(g.world.get_block(o.x, o.y, o.z)));
        assert!(containers::jukebox_playing(o));
        assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(15));
        assert_eq!(redstone::signal(&g, o, 0), 15);
        let hop_after = containers::block_items(hop_in).unwrap();
        assert_eq!(hop_after[0].count, 4, "hopper must not push stone into jukebox");
        assert!(hop_after[1].is_empty(), "hopper must push music_disc_5 into jukebox");

        // 5. Vanilla `JukeboxBlock.ownSignal = 15` while playing locks a hopper placed directly
        //    below (`enabled=false`); once playback ends (signal drops to 0), the hopper unlocks
        //    and pulls music_disc_5, clearing has_record.
        g.world.set_block(hop_in, 0);
        containers::block_removed(&mut g, hop_in, hop_st);
        let hop_out = o.offset(0, -1, 0);
        g.world.set_block(hop_out, hop_st);
        for _ in 0..4 {
            g.do_tick();
        }
        assert!(has_record_state(g.world.get_block(o.x, o.y, o.z)), "hopper below playing jukebox must stay locked by signal 15");
        // Reload chunk with ticks_since_song_started past song length so playback ends cleanly.
        let snap = blockinv::snapshot_and_forget_chunk(base_cp);
        if let Some(cs) = g.world.chunks.get_mut(&base_cp) {
            blockinv::apply_chunk_snapshot(&mut cs.chunk, &snap);
            for be in &mut cs.chunk.block_entities {
                if be.x == (o.x & 15) as u8 && be.y == o.y as i16 && be.z == (o.z & 15) as u8 {
                    if let Some(Tag::Compound(fields)) = be.nbt.as_mut() {
                        for (k, v) in fields.iter_mut() {
                            if k == "ticks_since_song_started" { *v = Tag::Long(3578); }
                        }
                    }
                }
            }
        }
        blockinv::chunk_loaded(&mut g, base_cp);
        for _ in 0..12 {
            g.do_tick();
        }
        assert!(!has_record_state(g.world.get_block(o.x, o.y, o.z)));
        assert!(!containers::jukebox_playing(o));
        assert_eq!(containers::analog_signal(o, g.world.get_block(o.x, o.y, o.z)), Some(0));
        assert_eq!(containers::block_items(hop_out).unwrap()[0].item, five_id);

        // Clean up chunk state for parallel test isolation.
        let _ = blockinv::snapshot_and_forget_chunk(base_cp);
    }
}
