//! Live world-level `SavedData` managers (`MapIndex`/`MapItemSavedData`, `WanderingTraderData`,
//! `RaidsStore`, and Vanilla 26.3 `DataFixers`/`WorldUpgrader`).

pub mod datafix;

pub use crate::raids::{RaidMeta, RaidStatus, RaidsMeta, RaidsStore};
use crate::level::{LevelMeta, MapBannerMeta, MapFrameMeta, MapSavedData, WanderingTraderMeta};
use ahash::{AHashMap, AHashSet};
use rine_protocol::nbt::Tag;

/// Vanilla `MapIndex` + `MapItemSavedData` store (`maps/last_id.dat`, `maps/<id>.dat`).
pub struct MapStore {
    pub last_id: i32,
    pub index_dirty: bool,
    pub maps: AHashMap<i32, MapSavedData>,
    pub dirty: AHashSet<i32>,
}

impl Default for MapStore {
    fn default() -> Self {
        Self {
            last_id: -1,
            index_dirty: false,
            maps: AHashMap::new(),
            dirty: AHashSet::new(),
        }
    }
}

impl MapStore {
    /// Allocates the next map id (`MapIndex.getNextMapId`) and registers `data`.
    pub fn create(&mut self, data: MapSavedData) -> i32 {
        self.last_id = self.last_id.saturating_add(1);
        self.index_dirty = true;
        self.maps.insert(self.last_id, data);
        self.dirty.insert(self.last_id);
        self.last_id
    }

    /// Inserts or replaces map `id`, marking it dirty for persistence.
    pub fn insert(&mut self, id: i32, data: MapSavedData) {
        if id > self.last_id {
            self.last_id = id;
            self.index_dirty = true;
        }
        self.maps.insert(id, data);
        self.dirty.insert(id);
    }

    /// Returns map `id`, loading from `data/minecraft/maps/<id>.dat` on cache miss.
    pub fn get_or_load(&mut self, world_dir: &str, id: i32) -> Option<&MapSavedData> {
        if !self.maps.contains_key(&id) {
            let loaded = LevelMeta::load_map(world_dir, id)?;
            self.maps.insert(id, loaded);
        }
        self.maps.get(&id)
    }

    /// Updates a pixel `(x, z)` in `0..128` (`MapItemSavedData.setColor`), respecting `locked`.
    pub fn set_pixel(&mut self, id: i32, x: usize, z: usize, color: u8) -> bool {
        if x >= 128 || z >= 128 {
            return false;
        }
        let Some(map) = self.maps.get_mut(&id) else { return false };
        if map.locked {
            return false;
        }
        if map.colors.len() < 16384 {
            map.colors.resize(16384, 0);
        }
        let idx = x + z * 128;
        if map.colors[idx] != color {
            map.colors[idx] = color;
            self.dirty.insert(id);
            true
        } else {
            false
        }
    }

    /// Toggles a banner marker at `pos` (`MapItemSavedData.toggleBanner`).
    pub fn toggle_banner(&mut self, id: i32, pos: (i32, i32, i32), color: String, name: Option<Tag>) -> bool {
        let Some(map) = self.maps.get_mut(&id) else { return false };
        if map.locked {
            return false;
        }
        if let Some(i) = map.banners.iter().position(|b| b.pos == pos) {
            map.banners.remove(i);
        } else {
            map.banners.push(MapBannerMeta { pos, color, name });
        }
        self.dirty.insert(id);
        true
    }

    /// Tracks or removes an item-frame marker (`MapItemSavedData.frames`).
    pub fn set_frame(&mut self, id: i32, frame: MapFrameMeta) -> bool {
        let Some(map) = self.maps.get_mut(&id) else { return false };
        map.frames.retain(|f| f.pos != frame.pos && f.entity_id != frame.entity_id);
        map.frames.push(frame);
        self.dirty.insert(id);
        true
    }

    /// Snapshots `(last_map_id, dirty_maps)` for off-tick persistence.
    pub fn take_dirty_snapshot(&self) -> (Option<i32>, Vec<(i32, MapSavedData)>) {
        let last_id = (self.index_dirty || self.last_id >= 0).then_some(self.last_id);
        let list = self
            .dirty
            .iter()
            .filter_map(|id| self.maps.get(id).map(|m| (*id, m.clone())))
            .collect();
        (last_id, list)
    }
}

/// Vanilla `WanderingTraderSpawner` + `WanderingTraderData` (`data/minecraft/wandering_trader.dat`).
pub struct WanderingTraderState {
    pub tick_delay: i32,
    pub spawn_delay: i32,
    pub spawn_chance: i32,
    pub wandering_trader_id: Option<[i32; 4]>,
    pub rng: u64,
    pub dirty: bool,
}

impl Default for WanderingTraderState {
    fn default() -> Self {
        Self {
            tick_delay: 1200,
            spawn_delay: 24000,
            spawn_chance: 25,
            wandering_trader_id: None,
            rng: 0x72AD_E250_BEEF_1337,
            dirty: false,
        }
    }
}

impl WanderingTraderState {
    pub fn to_meta(&self) -> WanderingTraderMeta {
        WanderingTraderMeta {
            spawn_delay: self.spawn_delay,
            spawn_chance: self.spawn_chance,
            wandering_trader_id: self.wandering_trader_id,
        }
    }

    pub fn apply_meta(&mut self, m: &WanderingTraderMeta) {
        self.spawn_delay = m.spawn_delay;
        self.spawn_chance = m.spawn_chance.clamp(25, 75);
        self.wandering_trader_id = m.wandering_trader_id;
        self.dirty = false;
    }

    /// Advances one game tick (`WanderingTraderSpawner.tick`). Returns `true` when
    /// the spawner should attempt spawning a trader near a random Overworld player.
    #[inline]
    pub fn advance_tick(&mut self) -> bool {
        self.tick_delay -= 1;
        if self.tick_delay > 0 {
            return false;
        }
        self.tick_delay = 1200;
        self.spawn_delay -= 1200;
        self.dirty = true;
        if self.spawn_delay > 0 {
            return false;
        }
        self.spawn_delay = 24000;
        let chance = self.spawn_chance;
        self.spawn_chance = (chance + 25).clamp(25, 75);
        self.next_int(100) <= chance && self.next_int(10) == 0
    }

    #[inline]
    pub fn next_int(&mut self, bound: i32) -> i32 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z % bound.max(1) as u64) as i32
    }
}
