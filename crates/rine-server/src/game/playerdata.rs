//! Bridge between live `game::Player` state and the `crate::playerdata`
//! persistence snapshots.

use super::player::Player;
use super::Game;
use crate::game::cmd::commands::effect::Effect;
use crate::game::cmd::commands::world::Respawn;
use crate::playerdata::{
    AbilitiesData, EffectData, GlobalPosData, ItemData, PlayerData, RespawnData, SlotData, WardenSpawnTrackerData, SLOTS, VERSION,
};
use crate::stack::Stack;

fn effect_to_data(e: &Effect) -> EffectData {
    EffectData {
        id: e.id.clone(),
        amplifier: e.amp,
        duration: e.dur,
        ambient: e.ambient,
        show_particles: e.visible,
        show_icon: e.show_icon,
        hidden_effect: e.hidden.as_deref().map(|h| Box::new(effect_to_data(h))),
    }
}

/// Rebuilds a live `Effect` (including stacked `hidden_effect`) from persisted `EffectData`.
pub fn effect_from_data(e: &EffectData) -> Effect {
    let mut fx = Effect::new(e.id.clone(), e.duration, e.amplifier, e.ambient, e.show_particles, e.show_icon);
    fx.hidden = e.hidden_effect.as_deref().map(|h| Box::new(effect_from_data(h)));
    fx
}

/// Snapshot of `p` on the game thread. `exhaustion`, XP and active effects come
/// from the survival/command subsystems.
pub fn capture(p: &Player, exhaustion: f32, xp: (i32, f32, i32), active_effects: &[Effect]) -> PlayerData {
    let slots = p
        .inv
        .slots
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.is_empty())
        .map(|(i, s)| SlotData { slot: i as u8, item: ItemData::of(s) })
        .collect();
    let effects = active_effects.iter().map(effect_to_data).collect();
    let (invulnerable, may_fly, instabuild, may_build) = p.effective_abilities();
    let air = super::survival::air_of(p.slot, p.eid).clamp(i16::MIN as i32, i16::MAX as i32) as i16;
    let food_tick_timer = super::survival::food_tick_timer_of(p.slot, p.eid) as i32;
    PlayerData {
        version: VERSION,
        respawn: p.respawn.map(|r| RespawnData {
            dimension: r.dim.key().into(),
            pos: r.pos,
            yaw: r.yaw,
            pitch: r.pitch,
            forced: r.forced,
        }),
        pos: p.pos,
        yaw: p.yaw,
        pitch: p.pitch,
        gamemode: p.gamemode,
        previous_gamemode: p.previous_gamemode,
        health: p.health,
        food: p.food,
        saturation: p.saturation,
        exhaustion,
        food_tick_timer,
        held: p.held,
        slots,
        cursor: (!p.inv.cursor.is_empty()).then(|| ItemData::of(&p.inv.cursor)),
        ender: super::containers::ender_items(p.uuid)
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.is_empty())
            .map(|(i, s)| SlotData { slot: i as u8, item: ItemData::of(s) })
            .collect(),
        xp_level: xp.0,
        xp_progress: xp.1,
        xp_total: xp.2,
        xp_seed: p.enchantment_seed,
        absorption: p.absorption,
        fire_ticks: p.fire_ticks,
        air,
        fall_distance: p.fall_distance,
        motion: p.vel,
        on_ground: p.on_ground,
        score: p.score,
        portal_cooldown: p.portal_cooldown,
        abilities: Some(AbilitiesData {
            flying: p.flying || p.gamemode == 3,
            invulnerable,
            may_fly,
            instabuild,
            may_build,
            fly_speed: p.fly_speed,
            walk_speed: p.walk_speed,
        }),
        last_death_location: p.last_death_location.map(|(dim, bp)| GlobalPosData {
            dimension: dim.key().into(),
            pos: [bp.x, bp.y, bp.z],
        }),
        entered_nether_pos: p.entered_nether_pos,
        warden_spawn_tracker: WardenSpawnTrackerData {
            ticks_since_last_warning: p.warden_spawn_tracker.ticks_since_last_warning,
            warning_level: p.warden_spawn_tracker.warning_level,
            cooldown_ticks: p.warden_spawn_tracker.cooldown_ticks,
        },
        sleep_timer: p.sleep_timer.clamp(0, i16::MAX as i32) as i16,
        hurt_time: p.hurt_cooldown.clamp(0, 10) as i16,
        death_time: if p.dead { 1 } else { 0 },
        hurt_by_timestamp: p.last_hurt_by_ts,
        last_explosion_impact_pos: None,
        spawn_extra_particles_on_fall: false,
        raid_omen_position: None,
        ticks_frozen: p.ticks_frozen,
        effects,
        dimension: p.dim.key().into(),
        seen_credits: p.seen_credits,
        attributes: Vec::new(),
        recipe_book: Some(recipe_book_to_data(&p.recipe_book)),
        root_vehicle: None,
        shoulder_left: None,
        shoulder_right: None,
    }
}

fn uuid_to_i32_4(u: uuid::Uuid) -> [i32; 4] {
    let b = u.as_bytes();
    [
        i32::from_be_bytes([b[0], b[1], b[2], b[3]]),
        i32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        i32::from_be_bytes([b[8], b[9], b[10], b[11]]),
        i32::from_be_bytes([b[12], b[13], b[14], b[15]]),
    ]
}

fn uuid_from_i32_4(a: [i32; 4]) -> uuid::Uuid {
    let mut b = [0u8; 16];
    b[0..4].copy_from_slice(&a[0].to_be_bytes());
    b[4..8].copy_from_slice(&a[1].to_be_bytes());
    b[8..12].copy_from_slice(&a[2].to_be_bytes());
    b[12..16].copy_from_slice(&a[3].to_be_bytes());
    uuid::Uuid::from_bytes(b)
}

/// Captures `PlayerData` including live `attributes`, `root_vehicle`, shoulder entities, and extra player NBT.
pub fn capture_for_game(g: &Game, p: &Player) -> PlayerData {
    let exh = super::survival::exhaustion_of(p.slot, p.eid);
    let xp = super::cmd::commands::experience::snapshot(g, p.eid);
    let fx = g.cs.effect.active_effects(p.eid);
    let mut data = capture(p, exh, xp, fx);
    data.attributes = g.cs.effect.snapshot_attributes(p.eid);
    if let Some(veid) = super::survival::anticheat::vehicle_of_eid(g, p.eid) {
        if let Some(attach_ent) = g.entities.get(veid).filter(|e| !e.removed && e.info().save) {
            let attach_uuid = attach_ent.uuid;
            let mut root_eid = veid;
            for _ in 0..16 {
                let Some(cur) = g.entities.get(root_eid) else { break };
                if cur.vehicle_eid != 0 && g.entities.get(cur.vehicle_eid).is_some_and(|e| !e.removed) {
                    root_eid = cur.vehicle_eid;
                } else {
                    break;
                }
            }
            if let Some(root_ent) = g.entities.get(root_eid).filter(|e| !e.removed && e.info().save) {
                let entity_tag = super::entity_data::save_with_passengers(&g.entities, &g.ent_meta, root_ent, 0);
                data.root_vehicle = Some(crate::playerdata::RootVehicleData {
                    attach: uuid_to_i32_4(attach_uuid),
                    entity: entity_tag,
                });
            }
        }
    }
    if let Some(extra) = g.ent_meta.get(&p.eid).and_then(|m| m.extra.as_ref()) {
        if let Some(sl) = extra.get("ShoulderEntityLeft").filter(|t| !t.entries().is_empty()) {
            data.shoulder_left = Some(sl.clone());
        }
        if let Some(sr) = extra.get("ShoulderEntityRight").filter(|t| !t.entries().is_empty()) {
            data.shoulder_right = Some(sr.clone());
        }
        if let Some(pos) = extra.get_doubles::<3>("current_explosion_impact_pos") {
            data.last_explosion_impact_pos = Some(pos);
        }
        if extra.get_bool_or("spawn_extra_particles_on_fall", false) {
            data.spawn_extra_particles_on_fall = true;
        }
        if let Some(rine_protocol::nbt::Tag::IntArray(v)) = extra.get("raid_omen_position") {
            if v.len() >= 3 {
                data.raid_omen_position = Some([v[0], v[1], v[2]]);
            }
        }
    }
    data
}

/// Restores player-scoped attributes, shoulder entities, explosion/raid-omen metadata, and `RootVehicle` mount.
pub fn apply_attributes(g: &mut Game, eid: i32, d: &PlayerData) {
    use rine_protocol::nbt::Tag;
    g.cs.effect.restore_attributes(eid, &d.attributes);
    if let Some(&slot) = g.by_eid.get(&eid) {
        if let Some(frame) = g.cs.effect.all_synced_attrs_frame(eid) {
            if let Some(p) = g.player(slot) {
                p.out.push(frame);
            }
        }
    }
    if d.shoulder_left.is_some()
        || d.shoulder_right.is_some()
        || d.last_explosion_impact_pos.is_some()
        || d.spawn_extra_particles_on_fall
        || d.raid_omen_position.is_some()
    {
        let meta = g.ent_meta.entry(eid).or_default();
        let extra = meta.extra.get_or_insert_with(Tag::compound);
        if let Some(sl) = &d.shoulder_left {
            extra.put("ShoulderEntityLeft", sl.clone());
        }
        if let Some(sr) = &d.shoulder_right {
            extra.put("ShoulderEntityRight", sr.clone());
        }
        if let Some(pos) = d.last_explosion_impact_pos {
            extra.put("current_explosion_impact_pos", Tag::doubles(&pos));
        }
        if d.spawn_extra_particles_on_fall {
            extra.put("spawn_extra_particles_on_fall", Tag::bool(true));
        }
        if let Some(rp) = d.raid_omen_position {
            extra.put("raid_omen_position", Tag::IntArray(rp.to_vec()));
        }
    }
    if d.health > 0.0 {
        if let Some(rv) = &d.root_vehicle {
            let attach_uuid = uuid_from_i32_4(rv.attach);
            let dim = rine_world::DimensionId::from_key(&d.dimension).unwrap_or(rine_world::DimensionId::Overworld);
            let mut attach_eid = g
                .entities
                .list
                .iter()
                .find(|e| !e.removed && e.uuid == attach_uuid)
                .map(|e| e.eid);
            if attach_eid.is_none() {
                let cp = rine_world::ChunkPos::of_block(d.pos[0].floor() as i32, d.pos[2].floor() as i32);
                super::entity_data::spawn_loaded_entities_in(
                    &mut g.entities,
                    &mut g.next_eid,
                    &mut g.ent_meta,
                    dim,
                    vec![(cp, vec![rv.entity.clone()])],
                );
                attach_eid = g
                    .entities
                    .list
                    .iter()
                    .find(|e| !e.removed && e.uuid == attach_uuid)
                    .map(|e| e.eid);
            }
            if let Some(veid) = attach_eid {
                let passengers = g.entities.passengers.entry(veid).or_default();
                if !passengers.contains(&eid) {
                    passengers.push(eid);
                }
            }
        }
    }
}

/// Puts saved state onto a freshly constructed player. The caller sends the
/// packets afterwards, so the client sees the restored inventory and position.
/// Health 0 (died offline) comes back as full health.
pub fn apply(p: &mut Player, d: &PlayerData) {
    // a player who logged out dead comes back at the spawn point (kept from Player::new)
    if d.health > 0.0 {
        p.dim = rine_world::DimensionId::from_key(&d.dimension).unwrap_or(rine_world::DimensionId::Overworld);
        p.pos = d.pos;
        p.sent_pos = d.pos;
        p.fall_distance = d.fall_distance.max(0.0);
        p.vel = d.motion;
        p.on_ground = d.on_ground;
        p.yaw = d.yaw;
        p.pitch = d.pitch;
    }
    p.seen_credits = d.seen_credits;
    p.previous_gamemode = d.previous_gamemode.map(|g| g.min(3));
    p.score = d.score;
    p.portal_cooldown = d.portal_cooldown.max(0);
    p.entered_nether_pos = d.entered_nether_pos;
    p.last_death_location = d.last_death_location.as_ref().map(|g| {
        (
            rine_world::DimensionId::from_key(&g.dimension).unwrap_or(rine_world::DimensionId::Overworld),
            rine_protocol::BlockPos::new(g.pos[0], g.pos[1], g.pos[2]),
        )
    });
    p.warden_spawn_tracker.ticks_since_last_warning = d.warden_spawn_tracker.ticks_since_last_warning.max(0);
    p.warden_spawn_tracker.warning_level = d.warden_spawn_tracker.warning_level.clamp(0, 4);
    p.warden_spawn_tracker.cooldown_ticks = d.warden_spawn_tracker.cooldown_ticks.max(0);
    p.sleep_timer = i32::from(d.sleep_timer.max(0));
    p.hurt_cooldown = i32::from(d.hurt_time.clamp(0, 10));
    p.last_hurt_by_ts = d.hurt_by_timestamp;
    if d.xp_seed != 0 {
        p.enchantment_seed = d.xp_seed;
    }
    p.respawn = d.respawn.as_ref().map(|r| Respawn {
        dim: rine_world::DimensionId::from_key(&r.dimension).unwrap_or(rine_world::DimensionId::Overworld),
        pos: r.pos,
        yaw: r.yaw,
        pitch: r.pitch,
        forced: r.forced,
    });
    p.gamemode = d.gamemode;
    p.abilities_gm = d.gamemode;
    let ab = d.abilities.unwrap_or_else(|| AbilitiesData::for_gamemode(d.gamemode));
    p.flying = ab.flying || d.gamemode == 3;
    p.invulnerable = ab.invulnerable;
    p.may_fly = ab.may_fly;
    p.instabuild = ab.instabuild;
    p.may_build = ab.may_build;
    p.fly_speed = ab.fly_speed;
    p.walk_speed = ab.walk_speed;
    p.health = if d.health > 0.0 { d.health.max(0.0) } else { 20.0 };
    p.absorption = d.absorption.max(0.0);
    p.fire_ticks = d.fire_ticks.max(0);
    p.ticks_frozen = d.ticks_frozen.clamp(0, 140);
    p.food = d.food.clamp(0, 20);
    p.saturation = d.saturation.clamp(0.0, 20.0);
    p.held = d.held.min(8);
    for s in &d.slots {
        let i = s.slot as usize;
        if i >= SLOTS {
            continue;
        }
        match s.item.stack() {
            Some(st) => p.inv.slots[i] = st,
            None => tracing::warn!("playerdata {}: unknown item {}", p.name, s.item.id),
        }
    }
    p.inv.cursor = d.cursor.as_ref().and_then(|c| c.stack()).unwrap_or(Stack::EMPTY);
    let mut ender = vec![Stack::EMPTY; 27];
    for s in &d.ender {
        if let (Some(st), true) = (s.item.stack(), (s.slot as usize) < 27) {
            ender[s.slot as usize] = st;
        }
    }
    super::containers::set_ender(p.uuid, ender);
    if let Some(rb) = &d.recipe_book {
        p.recipe_book = recipe_book_from_data(rb);
    }
}

fn recipe_book_to_data(book: &crate::components::recipe_book::ServerRecipeBook) -> crate::playerdata::RecipeBookData {
    use rine_protocol::nbt::Tag;
    let tag = book.to_nbt();
    let list = |k: &str| match tag.get(k) {
        Some(Tag::List(l)) => l.iter().filter_map(|t| if let Tag::String(s) = t { Some(s.clone()) } else { None }).collect(),
        _ => Vec::new(),
    };
    let flag = |k: &str| matches!(tag.get(k), Some(Tag::Byte(v)) if *v != 0);
    crate::playerdata::RecipeBookData {
        recipes: list("recipes"),
        to_be_displayed: list("toBeDisplayed"),
        gui_open: flag("isGuiOpen"),
        filtering_craftable: flag("isFilteringCraftable"),
        furnace_gui_open: flag("isFurnaceGuiOpen"),
        furnace_filtering_craftable: flag("isFurnaceFilteringCraftable"),
        blast_furnace_gui_open: flag("isBlastingFurnaceGuiOpen"),
        blast_furnace_filtering_craftable: flag("isBlastingFurnaceFilteringCraftable"),
        smoker_gui_open: flag("isSmokerGuiOpen"),
        smoker_filtering_craftable: flag("isSmokerFilteringCraftable"),
    }
}

fn recipe_book_from_data(d: &crate::playerdata::RecipeBookData) -> crate::components::recipe_book::ServerRecipeBook {
    use rine_protocol::nbt::Tag;
    let tag = Tag::compound()
        .with("recipes", Tag::List(d.recipes.iter().cloned().map(Tag::String).collect()))
        .with("toBeDisplayed", Tag::List(d.to_be_displayed.iter().cloned().map(Tag::String).collect()))
        .with("isGuiOpen", Tag::Byte(d.gui_open as i8))
        .with("isFilteringCraftable", Tag::Byte(d.filtering_craftable as i8))
        .with("isFurnaceGuiOpen", Tag::Byte(d.furnace_gui_open as i8))
        .with("isFurnaceFilteringCraftable", Tag::Byte(d.furnace_filtering_craftable as i8))
        .with("isBlastingFurnaceGuiOpen", Tag::Byte(d.blast_furnace_gui_open as i8))
        .with("isBlastingFurnaceFilteringCraftable", Tag::Byte(d.blast_furnace_filtering_craftable as i8))
        .with("isSmokerGuiOpen", Tag::Byte(d.smoker_gui_open as i8))
        .with("isSmokerFilteringCraftable", Tag::Byte(d.smoker_filtering_craftable as i8));
    crate::components::recipe_book::ServerRecipeBook::from_nbt(&tag)
}

/// Saves one player. `exhaustion`, XP and active effects are captured synchronously.
pub fn save_player(world_dir: &str, p: &Player, exhaustion: f32, xp: (i32, f32, i32), active_effects: &[Effect], sync: bool) {
    let data = capture(p, exhaustion, xp, active_effects);
    if sync {
        crate::playerdata::store_sync(world_dir, p.uuid, data);
    } else {
        crate::playerdata::store_async(world_dir, p.uuid, data, |job| {
            super::world::spawn_background(job);
        });
    }
}

/// Saves one player using `capture_for_game` so live attributes, `RootVehicle`, and shoulder entities are never dropped.
pub fn save_player_for_game(g: &Game, p: &Player, sync: bool) {
    let dir = &g.shared.config.world_dir;
    let data = capture_for_game(g, p);
    if sync {
        crate::playerdata::store_sync(dir, p.uuid, data);
    } else {
        crate::playerdata::store_async(dir, p.uuid, data, |job| {
            super::world::spawn_background(job);
        });
    }
}

/// Saves every online player (periodic save and shutdown).
pub fn save_all(g: &Game, sync: bool) {
    for p in g.players.iter().flatten() {
        save_player_for_game(g, p, sync);
    }
}

/// Applies loaded vanilla 26.3 `LevelMeta` (`PrimaryLevelData` + `SavedDataStorage`) to live `Game`.
pub fn apply_level_meta(g: &mut Game, meta: &rine_world::level::LevelMeta) {
    g.cs.world.spawn_rot = [meta.spawn_yaw, meta.spawn_pitch];
    if let Some(dim_key) = meta.spawn_dimension.as_deref() {
        if let Some(dim) = rine_world::DimensionId::from_key(dim_key) {
            g.cs.world.spawn_dim = dim;
        }
    }
    if let Some(d) = meta.difficulty {
        g.cs.world.difficulty = Some(d.difficulty);
        g.cs.world.difficulty_locked = d.locked;
        g.cs.world.hardcore = d.hardcore;
    }
    if let Some(w) = meta.weather {
        g.cs.world.weather.clear = w.clear_weather_time;
        g.cs.world.weather.rain = w.rain_time;
        g.cs.world.weather.thunder = w.thunder_time;
        g.cs.world.weather.raining = w.raining;
        g.cs.world.weather.thundering = w.thundering;
        // Level.prepareWeather: initial rainLevel/thunderLevel match saved booleans.
        g.cs.world.weather.rain_level = if w.raining { 1.0 } else { 0.0 };
        g.cs.world.weather.thunder_level = if w.thundering { 1.0 } else { 0.0 };
    }
    if let Some(c) = meta.clock {
        g.day_time = c.total_ticks;
        g.cs.world.clock.paused = c.paused;
        g.cs.world.clock.rate = if c.rate > 0.0 { c.rate } else { 1.0 };
        g.cs.world.clock.partial = f64::from(c.partial_tick);
    }
    if let Some(b) = meta.border {
        g.cs.world.border.center = [b.center_x, b.center_z];
        g.cs.world.border.damage_per_block = b.damage_per_block as f32;
        g.cs.world.border.safe_zone = b.safe_zone as f32;
        g.cs.world.border.warning_blocks = b.warning_blocks;
        g.cs.world.border.warning_time = b.warning_time;
        g.cs.world.border.size = b.size;
        g.cs.world.border.lerp = if b.lerp_time > 0 {
            Some((b.size, b.lerp_target, g.tick, b.lerp_time))
        } else {
            None
        };
    }
    if let Some(boss) = &meta.boss_events {
        super::cmd::commands::bossbar::from_tag(g, boss);
    }
    for (id, tag) in &meta.command_storage {
        g.cs.storage.insert(id.clone(), tag.clone());
    }
}

static SAVED_DATA_IN_FLIGHT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn flush_saved_data() {
    while SAVED_DATA_IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire) > 0 {
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

/// Exports all live maps in `g.maps` into `g.cs.world.maps` so `MapStore::save` persists them.
#[cfg(test)]
pub fn export_maps_to_store(g: &mut Game) {
    g.export_maps_to_store();
}

/// Loads extended Vanilla 26.3 `WorldSavedData` (`PrimaryLevelExtras`, per-dim `world_border.dat`,
/// `chunk_tickets.dat` `/forceload` tickets, `ender_dragon_fight.dat`, `random_sequences.dat`,
/// `scheduled_events.dat`, `stopwatches.dat`, `maps/last_id.dat` + `maps/<id>.dat`, `wandering_trader.dat`),
/// hydrates `g.maps` & `extra_clocks`, syncs `simulation_distance`, and places bonus chest on new worlds.
pub fn apply_world_saved_data(g: &mut Game, world_dir: &str) {
    let data = rine_world::level::WorldSavedData::load(world_dir);
    let is_fresh_world = data.primary_extras.is_none();
    if let Some(mut extras) = data.primary_extras {
        if !extras.server_brands.iter().any(|b| b == "rine") {
            extras.server_brands.push("rine".to_string());
        }
        extras.initialized = true;
        g.cs.world.primary_extras = extras;
    } else {
        g.cs.world.primary_extras = rine_world::level::PrimaryLevelExtras::default();
    }
    let sim_dist = g.shared.config.simulation_distance as i32;
    for dim in rine_world::DimensionId::ALL {
        g.dim_world_mut(dim).set_simulation_distance(sim_dist);
    }
    if is_fresh_world && g.shared.config.bonus_chest {
        let sp = (g.spawn[0].floor() as i32, g.spawn[1].floor() as i32, g.spawn[2].floor() as i32);
        let seed = g.world_seed;
        let tick = g.tick;
        g.world.place_bonus_chest_near(sp, seed, tick);
    }
    if let Some(clocks) = rine_world::level::LevelMeta::load_world_clocks(world_dir) {
        for (k, cm) in clocks {
            if k != "minecraft:overworld" {
                g.cs.world.extra_clocks.insert(
                    k,
                    super::cmd::commands::world::ExtraClock {
                        total_ticks: cm.total_ticks,
                        paused: cm.paused,
                        rate: if cm.rate > 0.0 { cm.rate } else { 1.0 },
                        partial: f64::from(cm.partial_tick),
                    },
                );
            }
        }
    }
    let now = g.tick;
    for (&dim, b) in &data.borders {
        g.cs.world.border_of_mut(dim).apply_meta(b, now);
    }
    for (dim, tickets) in data.chunk_tickets {
        g.dim_world_mut(dim).import_persistent_tickets(&tickets);
        let set = g.cs.world.forced.entry(dim).or_default();
        for t in tickets {
            if t.ticket_type == "minecraft:forced" || t.ticket_type == "forced" {
                set.insert(rine_world::ChunkPos::new(t.chunk_x, t.chunk_z).pack());
            }
        }
    }
    for (dim, raids_meta) in data.raids {
        g.dim_world_mut(dim).apply_raids_meta(&raids_meta);
    }
    if let Some(df) = &data.dragon_fight {
        super::dimension::dragon::apply_meta(&mut g.dragon_fight, df);
    }
    if let Some(rs) = &data.random_sequences {
        g.cs.random.apply_meta(rs);
    }
    if let Some(ev) = &data.scheduled_events {
        g.cs.function.timers.load_saved(ev);
    }
    if let Some(sw) = &data.stopwatches {
        g.cs.stopwatch.load_saved(sw);
    }
    if let Some(last_id) = data.last_map_id {
        g.cs.world.maps.last_id = last_id;
        g.cs.world.maps.index_dirty = false;
        g.import_maps_from_store(world_dir, last_id.min(65_535));
    }
    if let Some(wt) = &data.wandering_trader {
        g.cs.world.trader.apply_meta(wt);
    }
}

/// Snapshots live world metadata (`PrimaryLevelData` + `SavedDataStorage`) and persists it.
/// Background saves run off the tick thread (`sync = false`); shutdown/`save-all flush` wait (`sync = true`).
pub fn save_level_data(g: &Game, sync: bool) {
    let now = g.tick;
    let b = &g.cs.world.border;
    let (lerp_time, lerp_target) = match b.lerp {
        Some((_, to, start, dur)) => {
            let rem = (start as i64 + dur - now as i64).max(0);
            if rem > 0 { (rem, to) } else { (0, to) }
        }
        None => (0, b.size),
    };
    let w = &g.cs.world.weather;
    let c = &g.cs.world.clock;
    let level_name = std::path::Path::new(&g.shared.config.world_dir)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("world")
        .to_string();
    let meta = rine_world::level::LevelMeta {
        seed: Some(g.world_seed),
        spawn: Some((g.spawn[0].floor() as i32, g.spawn[1].floor() as i32, g.spawn[2].floor() as i32)),
        spawn_dimension: Some(g.cs.world.spawn_dim.key().to_string()),
        spawn_yaw: g.cs.world.spawn_rot[0],
        spawn_pitch: g.cs.world.spawn_rot[1],
        day_time: Some(g.day_time),
        game_time: Some(g.tick as i64),
        gamemode: Some(g.default_gamemode),
        level_name: Some(level_name),
        allow_commands: Some(true),
        difficulty: Some(rine_world::level::DifficultyMeta {
            difficulty: super::cmd::commands::world::difficulty(g),
            hardcore: g.cs.world.hardcore,
            locked: g.cs.world.difficulty_locked,
        }),
        weather: Some(rine_world::level::WeatherMeta {
            clear_weather_time: w.clear,
            rain_time: w.rain,
            thunder_time: w.thunder,
            raining: w.raining,
            thundering: w.thundering,
        }),
        clock: Some(rine_world::level::ClockMeta {
            total_ticks: g.day_time,
            partial_tick: c.partial as f32,
            rate: c.rate,
            paused: c.paused,
        }),
        border: Some(rine_world::level::BorderMeta {
            center_x: b.center[0],
            center_z: b.center[1],
            damage_per_block: f64::from(b.damage_per_block),
            safe_zone: f64::from(b.safe_zone),
            warning_blocks: b.warning_blocks,
            warning_time: b.warning_time,
            size: b.size_at(now),
            lerp_time,
            lerp_target,
        }),
        boss_events: Some(super::cmd::commands::bossbar::to_tag(g)),
        game_rules: Some(g.rules.to_nbt()),
        command_storage: g.cs.storage.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        // Empty `version_history` tells `LevelMeta::write_all` to preserve existing history from `level.dat`
        // and append `DATA_VERSION` only if not already the latest entry.
        version_history: Vec::new(),
    };
    let mut all_clocks = std::collections::BTreeMap::new();
    all_clocks.insert(
        "minecraft:overworld".to_string(),
        rine_world::level::ClockMeta {
            total_ticks: g.day_time,
            partial_tick: c.partial as f32,
            rate: c.rate,
            paused: c.paused,
        },
    );
    for (k, ec) in &g.cs.world.extra_clocks {
        all_clocks.insert(
            k.clone(),
            rine_world::level::ClockMeta {
                total_ticks: ec.total_ticks,
                partial_tick: ec.partial as f32,
                rate: ec.rate,
                paused: ec.paused,
            },
        );
    }
    let cfg = &g.shared.config;
    let world_gen_settings = Some(rine_world::level::WorldGenSettingsMeta::for_level_type(
        g.world_seed,
        &cfg.level_type,
        &cfg.generator_settings,
        cfg.generate_structures,
        cfg.bonus_chest,
    ));
    let mut extras = g.cs.world.primary_extras.clone();
    if !extras.server_brands.iter().any(|b| b == "rine") {
        extras.server_brands.push("rine".to_string());
    }
    extras.initialized = true;
    let mut chunk_tickets = std::collections::BTreeMap::new();
    for dim in rine_world::DimensionId::ALL {
        let mut list = g.dim_world(dim).export_persistent_tickets();
        // `g.cs.world.forced` is authoritative for `/forceload add|remove`; strip stale
        // `minecraft:forced` entries from `DistanceManager` before appending live forced chunks.
        list.retain(|t| t.ticket_type != "minecraft:forced" && t.ticket_type != "forced");
        if let Some(set) = g.cs.world.forced.get(&dim) {
            for &packed in set {
                let cx = packed as u32 as i32;
                let cz = (packed >> 32) as i32;
                list.push(rine_world::level::ChunkTicketMeta {
                    ticket_type: "minecraft:forced".to_string(),
                    chunk_x: cx,
                    chunk_z: cz,
                    level: 31,
                    ticks_left: 0,
                });
            }
        }
        if !list.is_empty() || g.cs.world.forced.contains_key(&dim) {
            chunk_tickets.insert(dim, list);
        }
    }
    let mut raids = std::collections::BTreeMap::new();
    for dim in rine_world::DimensionId::ALL {
        if let Some(meta) = g.dim_world(dim).snapshot_raids_meta() {
            raids.insert(dim, meta);
        }
    }
    let mut borders = std::collections::BTreeMap::new();
    for dim in rine_world::DimensionId::ALL {
        borders.insert(dim, g.cs.world.border_of(dim).to_meta(now));
    }
    let random_sequences = g.cs.random.should_save().then(|| g.cs.random.to_meta());
    let scheduled_events = (!g.cs.function.timers.is_empty()).then(|| g.cs.function.timers.pack_saved());
    let stopwatches = (g.cs.stopwatch.dirty || !g.cs.stopwatch.watches.is_empty())
        .then(|| g.cs.stopwatch.pack_saved());
    let (mut last_map_id, mut dirty_maps) = g.cs.world.maps.take_dirty_snapshot();
    g.collect_dirty_maps_for_save(&mut last_map_id, &mut dirty_maps);
    let wandering_trader = (g.cs.world.trader.dirty
        || g.cs.world.trader.spawn_delay != 24000
        || g.cs.world.trader.spawn_chance != 25
        || g.cs.world.trader.wandering_trader_id.is_some())
    .then(|| g.cs.world.trader.to_meta());
    let saved_data = rine_world::level::WorldSavedData {
        primary_extras: Some(extras),
        world_gen_settings,
        borders,
        dragon_fight: super::dimension::dragon::should_save(&g.dragon_fight)
            .then(|| super::dimension::dragon::to_meta(&g.dragon_fight, &g.entities)),
        chunk_tickets,
        random_sequences,
        scheduled_events,
        stopwatches,
        last_map_id,
        wandering_trader,
        raids,
    };
    if sync {
        rine_world::level::flush_saves();
        flush_saved_data();
        if let Err(e) = meta.save_sync(&g.shared.config.world_dir) {
            tracing::warn!("failed to save level data: {e}");
        }
        if let Err(e) = rine_world::level::LevelMeta::save_world_clocks(&g.shared.config.world_dir, &all_clocks) {
            tracing::warn!("failed to save world clocks: {e}");
        }
        if let Err(e) = saved_data.save_sync(&g.shared.config.world_dir) {
            tracing::warn!("failed to save world saved data: {e}");
        }
        for (id, map) in &dirty_maps {
            if let Err(e) = rine_world::level::LevelMeta::save_map(&g.shared.config.world_dir, *id, map) {
                tracing::warn!("failed to save map {id}: {e}");
            }
        }
    } else {
        let dir = g.shared.config.world_dir.clone();
        SAVED_DATA_IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        super::world::spawn_background(move || {
            if let Err(e) = meta.save_sync(&dir) {
                tracing::warn!("failed to save level data: {e}");
            }
            if let Err(e) = rine_world::level::LevelMeta::save_world_clocks(&dir, &all_clocks) {
                tracing::warn!("failed to save world clocks: {e}");
            }
            if let Err(e) = saved_data.save_sync(&dir) {
                tracing::warn!("failed to save world saved data: {e}");
            }
            for (id, map) in &dirty_maps {
                if let Err(e) = rine_world::level::LevelMeta::save_map(&dir, *id, map) {
                    tracing::warn!("failed to save map {id}: {e}");
                }
            }
            SAVED_DATA_IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        });
    }
}

#[cfg(test)]
mod level_persistence_tests {
    use super::*;
    use crate::net::Shared;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::sync::Arc;

    fn make_game(world_dir: &str) -> Game {
        rine_data::init();
        let mut cfg = crate::config::Config::default();
        cfg.world_dir = world_dir.to_string();
        cfg.seed = 777;
        cfg.vanilla_vegetation = false;
        cfg.view_distance = 2;
        let (new_tx, new_rx) = crossbeam_channel::unbounded();
        let (wake_tx, wake_rx) = crossbeam_channel::bounded(1);
        let shared = Arc::new(Shared {
            config: cfg,
            online: AtomicUsize::new(0),
            new_players: new_tx,
            wake: wake_tx,
            config_frames: Vec::new(),
        });
        Game::new(shared, new_rx, wake_rx, Arc::new(AtomicBool::new(true)))
    }

    #[test]
    fn game_level_and_saved_data_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rine-game-lvl-{}-{nanos}", std::process::id()));
        let wdir = dir.to_string_lossy().to_string();

        {
            let mut g = make_game(&wdir);
            g.tick = 4321;
            g.day_time = 13500;
            g.default_gamemode = 1;
            g.spawn = [100.5, 72.0, -50.5];
            g.cs.world.spawn_rot = [90.0, -15.0];
            g.cs.world.difficulty = Some(3);
            g.cs.world.weather.clear = 0;
            g.cs.world.weather.rain = 2400;
            g.cs.world.weather.thunder = 1200;
            g.cs.world.weather.raining = true;
            g.cs.world.weather.thundering = true;
            g.cs.world.clock.paused = true;
            g.cs.world.clock.rate = 2.0;
            g.cs.world.border.center = [16.0, -32.0];
            g.cs.world.border.size = 400.0;
            g.cs.world.border.lerp = Some((400.0, 200.0, 4321, 500));
            g.cs.world.border.warning_blocks = 12;
            g.cs.world.border.warning_time = 25;
            g.cs.world.border.safe_zone = 4.0;
            g.cs.world.border.damage_per_block = 0.75;
            if let Some(idx) = super::super::cmd::rules::GameRules::index("keep_inventory") {
                g.rules.set(idx, super::super::cmd::rules::Value::Bool(true));
            }
            if let Some(idx) = super::super::cmd::rules::GameRules::index("random_tick_speed") {
                g.rules.set(idx, super::super::cmd::rules::Value::Int(9));
            }
            g.cs.storage.insert(
                "myns:state".into(),
                rine_protocol::nbt::Tag::compound().with("score", rine_protocol::nbt::Tag::Int(42)),
            );
            super::super::cmd::commands::bossbar::from_tag(
                &mut g,
                &rine_protocol::nbt::Tag::compound().with(
                    "minecraft:raid_bar",
                    rine_protocol::nbt::Tag::compound()
                        .with("Name", rine_protocol::nbt::Tag::String("Raid".into()))
                        .with("Value", rine_protocol::nbt::Tag::Int(30))
                        .with("Max", rine_protocol::nbt::Tag::Int(100))
                        .with("Visible", rine_protocol::nbt::Tag::Byte(1)),
                ),
            );
            save_level_data(&g, true);
        }

        let g2 = make_game(&wdir);
        assert_eq!(g2.world_seed, 777);
        assert_eq!(g2.tick, 4321);
        assert_eq!(g2.day_time, 13500);
        assert_eq!(g2.default_gamemode, 1);
        assert_eq!(g2.spawn, [100.5, 72.0, -50.5]);
        assert_eq!(g2.cs.world.spawn_rot, [90.0, -15.0]);
        assert_eq!(g2.cs.world.difficulty, Some(3));
        assert!(g2.cs.world.weather.raining);
        assert!(g2.cs.world.weather.thundering);
        assert_eq!(g2.cs.world.weather.rain, 2400);
        assert_eq!(g2.cs.world.weather.thunder, 1200);
        assert_eq!(g2.cs.world.weather.rain_level, 1.0);
        assert_eq!(g2.cs.world.weather.thunder_level, 1.0);
        assert!(g2.cs.world.clock.paused);
        assert_eq!(g2.cs.world.clock.rate, 2.0);
        assert_eq!(g2.cs.world.border.center, [16.0, -32.0]);
        assert_eq!(g2.cs.world.border.size, 400.0);
        assert_eq!(g2.cs.world.border.lerp, Some((400.0, 200.0, 4321, 500)));
        assert_eq!(g2.cs.world.border.warning_blocks, 12);
        assert_eq!(g2.cs.world.border.warning_time, 25);
        assert_eq!(g2.cs.world.border.safe_zone, 4.0);
        assert_eq!(g2.cs.world.border.damage_per_block, 0.75);
        assert!(g2.rules.bool("keep_inventory"));
        assert_eq!(g2.rules.int("random_tick_speed"), 9);
        assert_eq!(
            g2.cs.storage.get("myns:state").and_then(|t| t.get("score")),
            Some(&rine_protocol::nbt::Tag::Int(42))
        );
        assert!(g2.cs.bossbar.events.contains_key("minecraft:raid_bar"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn batch1_saved_data_and_per_dim_border_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rine-batch1-sd-{}-{nanos}", std::process::id()));
        let wdir = dir.to_string_lossy().to_string();

        let expected_next: i32;
        {
            let mut g = make_game(&wdir);
            g.tick = 1000;

            // 1. RandomSequences continuity
            let _ = g.cs.random.sample_bounded("test:seq", g.world_seed, 100);
            let mut clone_seq = super::super::cmd::commands::random::State::default();
            clone_seq.apply_meta(&g.cs.random.to_meta());
            expected_next = clone_seq.sample_bounded("test:seq", g.world_seed, 100);

            // 2. ScheduledEvents (/schedule TimerQueue)
            g.cs.function.timers.schedule(
                "test:ping".into(),
                1200,
                super::super::cmd::commands::function::Timer::Function("test:ping".into()),
            );

            // 3. Stopwatches
            g.cs.stopwatch.watches.insert(
                "test:sw".into(),
                super::super::cmd::commands::stopwatch::Stopwatch {
                    creation_ms: 0,
                    accumulated_ms: 5000,
                },
            );
            g.cs.stopwatch.dirty = true;

            // 4. Per-dimension WorldBorder (Nether independent of Overworld)
            let nb = g.cs.world.border_of_mut(rine_world::DimensionId::Nether);
            nb.center = [10.0, -20.0];
            nb.size = 120.0;
            let eb = g.cs.world.border_of_mut(rine_world::DimensionId::End);
            eb.size = 500.0;

            // 5. MapItemSavedData + MapIndex
            let mut map = rine_world::level::MapSavedData::default();
            map.x_center = 64;
            map.z_center = -64;
            let map_id = g.cs.world.maps.create(map);
            assert_eq!(map_id, 0);
            assert!(g.cs.world.maps.set_pixel(map_id, 10, 20, 42));
            assert!(g.cs.world.maps.toggle_banner(map_id, (64, 70, -64), "red".into(), None));
            assert!(g.cs.world.maps.set_frame(map_id, rine_world::level::MapFrameMeta { pos: (65, 70, -64), rotation: 90, entity_id: 7 }));

            // 6. WanderingTraderData + spawn_wandering_traders rule
            g.cs.world.trader.tick_delay = 1;
            if let Some(idx) = super::super::cmd::rules::GameRules::index("spawn_wandering_traders") {
                g.rules.set(idx, super::super::cmd::rules::Value::Bool(false));
            }
            super::super::cmd::commands::world::tick_wandering_trader(&mut g);
            assert_eq!(g.cs.world.trader.spawn_delay, 24000, "rule=false must not advance trader delay");
            if let Some(idx) = super::super::cmd::rules::GameRules::index("spawn_wandering_traders") {
                g.rules.set(idx, super::super::cmd::rules::Value::Bool(true));
            }
            super::super::cmd::commands::world::tick_wandering_trader(&mut g);
            assert_eq!(g.cs.world.trader.spawn_delay, 22800, "rule=true must advance trader delay by 1200");

            save_level_data(&g, true);
        }

        assert!(dir.join("data/minecraft/random_sequences.dat").exists());
        assert!(dir.join("data/minecraft/scheduled_events.dat").exists());
        assert!(dir.join("data/minecraft/stopwatches.dat").exists());
        assert!(dir.join("data/minecraft/wandering_trader.dat").exists());
        assert!(dir.join("data/minecraft/maps/last_id.dat").exists());
        assert!(dir.join("data/minecraft/maps/0.dat").exists());
        assert!(dir.join("dimensions/minecraft/the_nether/data/minecraft/world_border.dat").exists());
        assert!(dir.join("dimensions/minecraft/the_end/data/minecraft/world_border.dat").exists());

        let mut g2 = make_game(&wdir);
        let got_next = g2.cs.random.sample_bounded("test:seq", g2.world_seed, 100);
        assert_eq!(got_next, expected_next);
        assert!(g2.cs.function.timers.pop_due(1199).is_none());
        assert!(matches!(
            g2.cs.function.timers.pop_due(1200),
            Some(super::super::cmd::commands::function::Timer::Function(ref id)) if id == "test:ping"
        ));
        assert!(super::super::cmd::commands::stopwatch::elapsed_seconds(&g2, "test:sw").is_some_and(|s| s >= 5.0));
        assert_eq!(g2.cs.world.border_of(rine_world::DimensionId::Nether).center, [10.0, -20.0]);
        assert_eq!(g2.cs.world.border_of(rine_world::DimensionId::Nether).size, 120.0);
        assert_eq!(g2.cs.world.border_of(rine_world::DimensionId::End).size, 500.0);
        assert_eq!(g2.cs.world.border_of(rine_world::DimensionId::Overworld).size, 59_999_968.0);
        assert_eq!(g2.cs.world.maps.last_id, 0);
        let m = g2.cs.world.maps.get_or_load(&wdir, 0).expect("map 0 should load");
        assert_eq!(m.colors[10 + 20 * 128], 42);
        assert_eq!(m.banners.len(), 1);
        assert_eq!(m.frames.len(), 1);
        assert_eq!(g2.cs.world.trader.spawn_delay, 22800);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_maps_extra_clocks_and_world_gen_settings_roundtrip() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("rine-maps-clocks-{}-{nanos}", std::process::id()));
        let wdir = dir.to_string_lossy().to_string();

        {
            let mut g = make_game(&wdir);
            let mut m = super::super::blocks::cartography::MapItemSavedData::create_fresh(
                128,
                -128,
                1,
                true,
                false,
                rine_world::DimensionId::Overworld,
            );
            m.set_color(12, 34, 77);
            assert!(m.toggle_banner(rine_protocol::BlockPos::new(128, 70, -128), 14, None, 0));
            let id = g.maps.insert_new(m);
            assert_eq!(id, 0);
            g.cs.world.extra_clocks.insert(
                "minecraft:the_end".into(),
                super::super::cmd::commands::world::ExtraClock {
                    total_ticks: 9876,
                    paused: true,
                    rate: 0.5,
                    partial: 0.25,
                },
            );
            save_level_data(&g, true);
        }

        let g2 = make_game(&wdir);
        let m2 = g2.maps.get(0).expect("g.maps must hydrate map 0 on load");
        assert_eq!(m2.colors[12 + 34 * 128], 77);
        assert_eq!(m2.scale, 1);
        assert_eq!(m2.banners().len(), 1);
        let end_clk = g2.cs.world.extra_clocks.get("minecraft:the_end").expect("extra_clocks restored");
        assert_eq!(end_clk.total_ticks, 9876);
        assert!(end_clk.paused);
        let wgs = rine_world::level::LevelMeta::load_world_gen_settings(&wdir).expect("world_gen_settings saved");
        assert_eq!(wgs.seed, 777);
        assert!(wgs.generate_structures);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
