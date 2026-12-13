//! The game loop. One thread owns all game state and runs fixed 20 TPS
//! ticks made of phases; heavy per-player and per-entity work inside the
//! phases runs data-parallel on the rayon pool.

pub mod world;
pub mod player;
pub mod items;
pub mod handle;
pub mod track;
pub mod entity;
pub mod entity_data;
pub mod commands;
pub mod cmd;
pub mod neighbors;
pub mod interact;
pub mod item_behavior;
pub mod explosion;
pub mod loot;
pub mod place;
pub mod plugins;
pub mod containers;
pub mod blockent;
pub mod blockinv;
pub mod survival;
pub mod actions;
pub mod durability;
pub mod playerdata;
pub mod fluids;
pub mod redstone;
pub mod blocks;
pub mod sleep;
pub mod projectile;
pub mod dimension;
pub mod structures;
#[cfg(test)]
mod bench;

use crate::net::{NewPlayer, Shared};
use crate::out;
use ahash::AHashMap;
use bytes::Bytes;
use player::Player;
use rine_protocol::text::Text;
use rine_world::ChunkPos;
use std::sync::Arc;
use std::time::{Duration, Instant};
use world::World;

pub const TICK: Duration = Duration::from_millis(50);

const OPS_FILE: &str = "ops.txt";

pub struct Game {
    pub shared: Arc<Shared>,
    /// Operator nicknames: `ops` from rine.toml plus `ops.txt`.
    pub ops: Vec<String>,
    pub world: World,
    extra_worlds: [World; 2],
    custom_worlds: AHashMap<String, World>,
    pub dim_meta: dimension::DimMeta,
    pub dragon_fight: dimension::dragon::DragonFight,
    pub players: Vec<Option<Player>>,
    pub by_eid: AHashMap<i32, usize>,
    pub next_eid: i32,
    pub tick: u64,
    pub day_time: i64,
    /// `SleepStatus`: sleepers and active players from the last update.
    pub sleep: sleep::Status,
    pub spawn: [f64; 3],
    pub new_rx: crossbeam_channel::Receiver<NewPlayer>,
    /// Signalled by the net readers when inbound packets are queued.
    pub wake_rx: crossbeam_channel::Receiver<()>,
    pub entities: entity::Entities,
    /// Explosions waiting to be processed (spread over ticks under load).
    pub pending_blasts: std::collections::VecDeque<[f64; 3]>,
    /// Start of the current tick (explosions budget against it).
    pub tick_started: Instant,
    /// Measured cost of one blast, ms (moving average over batches).
    pub blast_ms: f64,
    pub mspt: f64,
    pub peak_ms: f64,
    pub tps: f64,
    /// Frames to send to every player this tick.
    pub broadcast: Vec<Bytes>,
    pub dim_type_id: u32,
    pub clock_ids: Vec<u32>,
    pub running: Arc<std::sync::atomic::AtomicBool>,
    pub plugins: Option<rine_plugin::PluginHost>,
    /// Command grammar, executors, packet and parse caches.
    pub cmds: cmd::Commands,
    /// Command execution queue (vanilla `ExecutionContext`).
    pub exec: cmd::exec::ExecState,
    pub rules: cmd::rules::GameRules,
    /// Per-entity command state (tags, custom name...), players included,
    /// kept out of the hot entity arrays.
    pub ent_meta: AHashMap<i32, cmd::EntMeta>,
    /// State of command subsystems (scoreboard, bossbars, storage...).
    pub cs: cmd::commands::States,
    pub(crate) cmdblock: cmd::cmdblock::State,
    /// Server default game mode (`/defaultgamemode`).
    pub default_gamemode: u8,
    /// Console lines from stdin.
    pub console_rx: Option<crossbeam_channel::Receiver<String>>,
    /// Block behaviour state (random ticks).
    pub blocks: blocks::State,
    /// Per-world `MapItemSavedData` storage (`ServerLevel.getMapData` / `setMapData`).
    pub maps: blocks::cartography::MapStorage,
    pub world_seed: i64,
    pub(crate) rcon_buf: String,
    net: Option<crate::net::NetHandles>,
    pub empty_pause: crate::net::services::lifecycle::EmptyServerPause,
    pub status_heartbeat: crate::net::services::lifecycle::StatusHeartbeatTimer,
    pub debug_subscribers: crate::net::services::debug::ServerDebugSubscribers,
    pub global_chat_index: i32,
    pub enabled_features: rine_data::flags::FeatureFlagSet,
    center_cache: Option<(ChunkPos, i32, Bytes)>,
    stream_batch: Vec<ChunkPos>,
    stream_skipped: Vec<ChunkPos>,
    anchor_scratch: [Vec<(ChunkPos, i32)>; 3],
    watchdog: Option<Arc<crate::net::watchdog::WatchdogHeartbeat>>,
    /// Vanilla `MinecraftServerStatistics` (`enable-jmx-monitoring`): last 100 tick durations in ns.
    pub tick_times_ns: [i64; 100],
    tick_times_idx: usize,
    pub jmx_monitoring_enabled: bool,
}

impl Game {
    pub fn new(
        shared: Arc<Shared>,
        new_rx: crossbeam_channel::Receiver<NewPlayer>,
        wake_rx: crossbeam_channel::Receiver<()>,
        running: Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        let cfg = &shared.config;
        match rine_world::saved::datafix::FileFixerUpper::migrate_world_dir_if_needed(std::path::Path::new(&cfg.world_dir)) {
            Ok(Some(rep)) => tracing::info!(
                "Migrated legacy world '{}' from DataVersion {} to {} ({} files moved, saved_data_extracted={})",
                cfg.world_dir, rep.source_version, rep.target_version, rep.files_moved, rep.saved_data_extracted
            ),
            Ok(None) => {}
            Err(e) => tracing::error!("Legacy world migration failed for '{}': {e}", cfg.world_dir),
        }
        let level_meta = rine_world::level::LevelMeta::load(&cfg.world_dir);
        let world_seed = level_meta.as_ref().and_then(|m| m.seed).unwrap_or(cfg.seed);
        let wopts = rine_world::gen::presets::WorldOptions { generate_structures: cfg.generate_structures, bonus_chest: cfg.bonus_chest };
        let region_comp = rine_world::anvil::RegionCompression::from_option_name(&cfg.region_file_compression).unwrap_or_else(|| {
            tracing::error!("Unknown region-file-compression '{}'; defaulting to 'deflate'", cfg.region_file_compression);
            rine_world::anvil::RegionCompression::Deflate
        });
        let dp_overlay = rine_worldgen::datapack::WorldgenOverlay::load_from_world(std::path::Path::new(&cfg.world_dir));
        let overlay = (!dp_overlay.is_empty()).then(|| Arc::new(dp_overlay));
        let mut world = World::new_overworld_with_overlay(world_seed, &cfg.world_dir, cfg.vanilla_vegetation, &cfg.level_type, &cfg.generator_settings, wopts, overlay.clone());
        let mut nether = World::new_dim_with_overlay(world_seed, &cfg.world_dir, cfg.vanilla_vegetation, rine_world::DimensionId::Nether, wopts, overlay.clone());
        let mut the_end = World::new_dim_with_overlay(world_seed, &cfg.world_dir, cfg.vanilla_vegetation, rine_world::DimensionId::End, wopts, overlay.clone());
        world.apply_server_io_config(region_comp, cfg.sync_chunk_writes, cfg.max_chained_neighbor_updates);
        nether.apply_server_io_config(region_comp, cfg.sync_chunk_writes, cfg.max_chained_neighbor_updates);
        the_end.apply_server_io_config(region_comp, cfg.sync_chunk_writes, cfg.max_chained_neighbor_updates);
        let jmx_monitoring_enabled = cfg.enable_jmx_monitoring;
        if jmx_monitoring_enabled { tracing::info!("JMX monitoring enabled (tickTimes[100] & averageTickTime metrics active)"); }
        if !cfg.use_native_transport { tracing::info!("use-native-transport=false noted (Tokio always uses native OS reactor)"); }
        let dim_meta = dimension::DimMeta::for_world(world_seed, &cfg.world_dir);
        let custom_worlds = dimension::init_custom_worlds(&dim_meta, world_seed, &cfg, wopts, region_comp, overlay);
        let dragon_fight = dimension::dragon::DragonFight::new(world_seed);
        let (sx, sy, sz) = level_meta.as_ref().and_then(|m| m.spawn).unwrap_or_else(|| world.find_spawn());
        let day_time = level_meta.as_ref().and_then(|m| m.day_time).unwrap_or(1000);
        let dim_type_id = dim_meta.dim_type_id(rine_world::DimensionId::Overworld);
        let clock_ids = dim_meta.clocks(rine_world::DimensionId::Overworld).to_vec();
        let mut ops: Vec<String> = cfg.ops.clone();
        if let Ok(t) = std::fs::read_to_string(OPS_FILE) {
            for l in t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                if !ops.iter().any(|o| o.eq_ignore_ascii_case(l)) {
                    ops.push(l.to_string());
                }
            }
        }
        let mut rules = cmd::rules::GameRules::load(&cfg.world_dir);
        if let Some(gr) = level_meta.as_ref().and_then(|m| m.game_rules.as_ref()) {
            rules.apply_nbt(gr);
        }
        let cfg_gamemode = match cfg.gamemode.as_str() {
            "creative" => 1,
            "adventure" => 2,
            "spectator" => 3,
            _ => 0,
        };
        let default_gamemode = level_meta.as_ref().and_then(|m| m.gamemode).unwrap_or(cfg_gamemode);
        let cfg_difficulty = cmd::commands::world::parse_difficulty_name(&cfg.difficulty);
        let cfg_hardcore = cfg.hardcore;
        let enabled_features = cfg.enabled_feature_set();
        let init_tick = level_meta.as_ref().and_then(|m| m.game_time).unwrap_or(0).max(0) as u64;
        let mut g = Self {
            ops,
            shared,
            world,
            extra_worlds: [nether, the_end],
            custom_worlds,
            dim_meta,
            dragon_fight,
            players: Vec::new(),
            by_eid: AHashMap::new(),
            next_eid: 1,
            tick: init_tick,
            day_time,
            sleep: Default::default(),
            spawn: [sx as f64 + 0.5, sy as f64, sz as f64 + 0.5],
            new_rx,
            wake_rx,
            entities: entity::Entities::default(),
            pending_blasts: std::collections::VecDeque::new(),
            tick_started: Instant::now(),
            blast_ms: 0.0,
            mspt: 0.0,
            peak_ms: 0.0,
            tps: 20.0,
            broadcast: Vec::new(),
            dim_type_id,
            clock_ids,
            running,
            plugins: None,
            cmds: cmd::Commands::new(),
            exec: Default::default(),
            rules,
            ent_meta: AHashMap::new(),
            cs: Default::default(),
            cmdblock: Default::default(),
            default_gamemode,
            console_rx: None,
            blocks: Default::default(),
            maps: blocks::cartography::MapStorage::new(),
            world_seed,
            rcon_buf: String::new(),
            net: None,
            empty_pause: crate::net::services::lifecycle::EmptyServerPause::new(),
            status_heartbeat: crate::net::services::lifecycle::StatusHeartbeatTimer::new(Instant::now()),
            debug_subscribers: crate::net::services::debug::ServerDebugSubscribers::new(),
            global_chat_index: 0,
            enabled_features,
            center_cache: None,
            stream_batch: Vec::new(),
            stream_skipped: Vec::new(),
            anchor_scratch: [Vec::new(), Vec::new(), Vec::new()],
            watchdog: None,
            tick_times_ns: [0; 100],
            tick_times_idx: 0,
            jmx_monitoring_enabled,
        };
        g.cs.world.difficulty = Some(cfg_difficulty);
        g.cs.world.hardcore = cfg_hardcore;
        let max_ws = g.shared.config.clamped_max_world_size() as i32;
        g.cs.world.border.absolute_max = max_ws;
        g.cs.world.nether_border.absolute_max = max_ws;
        g.cs.world.end_border.absolute_max = max_ws;
        g.cs.world.weather.rng = (world_seed as u64) ^ 0x5EED_CAFE_BABE_1234;
        if let Some(meta) = &level_meta {
            playerdata::apply_level_meta(&mut g, meta);
        }
        g.cmds.sync_feature_rules(g.enabled_features);
        let world_dir = g.shared.config.world_dir.clone();
        playerdata::apply_world_saved_data(&mut g, &world_dir);
        g.cs.world.locator_bar_enabled = g.rules.bool_at(cmd::rules::IDX_LOCATOR_BAR);
        g
    }

    /// Vanilla `MapItem.inventoryTick` for all players carrying a `filled_map`.
    /// Zero-allocation fast path when a player holds no filled map.
    fn tick_maps(&mut self) {
        let filled_id = blocks::cartography::filled_map_item_id();
        let game_time = self.tick;
        for slot in 0..self.players.len() {
            let Some(p) = self.players[slot].as_ref() else { continue };
            if !p.inv.slots[9..46].iter().any(|s| s.item == filled_id) { continue; }
            let held_slot = 36 + p.held as usize;
            let (eid, dim, px, pz, yaw, pname) = (p.eid, p.dim, p.pos[0], p.pos[2], p.yaw, p.name.clone());
            let mut held_maps: Vec<(i32, bool)> = Vec::new();
            for i in 9..46 {
                let st = &p.inv.slots[i];
                if st.item == filled_id {
                    if let Some(mid) = blocks::cartography::map_id_of(st) {
                        let in_hand = i == held_slot || i == 45;
                        if let Some(entry) = held_maps.iter_mut().find(|(id, _)| *id == mid) { entry.1 |= in_hand; } else { held_maps.push((mid, in_hand)); }
                    }
                }
            }
            let (min_y, max_y) = (dim.min_y(), dim.max_y());
            let mut packets = Vec::new();
            for (mid, in_hand) in held_maps {
                let Some(data) = self.maps.get_mut(mid) else { continue };
                data.tick_carried_by(eid, &pname, dim, px, pz, yaw, game_time);
                if in_hand && !data.locked {
                    let world = match dim { rine_world::DimensionId::Overworld => &self.world, rine_world::DimensionId::Nether => &self.extra_worlds[0], rine_world::DimensionId::End => &self.extra_worlds[1] };
                    data.update_terrain(eid, dim, px, pz, min_y, max_y, |cx, cz| world.chunks.contains_key(&ChunkPos::new(cx, cz)), |x, y, z| world.get_block(x, y, z));
                }
                if let Some(pk) = data.next_update_packet(mid, eid) {
                    packets.push(pk);
                }
            }
            if !packets.is_empty() {
                if let Some(p) = self.players[slot].as_mut() {
                    for pk in packets {
                        p.send(pk);
                    }
                }
            }
        }
    }

    pub fn sync_player_snapshot(&self) {
        let Some(net) = &self.net else { return };
        let list = self.players.iter().flatten().map(|p| crate::net::status::ListedPlayer {
            uuid: p.uuid,
            name: p.name.clone(),
            allows_listing: p.info.allows_listing,
        }).collect();
        net.update_snapshot(list);
    }

    pub fn request_profile_lookup(&self, target_slot: Option<usize>, query: crate::net::ProfileQuery) -> bool {
        self.net.as_ref().is_some_and(|n| n.lookup_profile(target_slot, query))
    }

    fn process_net_requests(&mut self) {
        let (mut logins, mut rcons, mut profiles, mut rpcs) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if let Some(net) = &self.net {
            while let Some(req) = net.try_recv_login() { logins.push(req); }
            while let Some(req) = net.try_recv_rcon() { rcons.push(req); }
            while let Some(rep) = net.try_recv_profile() { profiles.push(rep); }
            while let Some(req) = net.try_recv_rpc() { rpcs.push(req); }
        }
        for req in logins {
            let ip_str = req.ip.to_string();
            let mut deny = cmd::commands::players::check_login(self, &req.name, req.uuid, &ip_str);
            if deny.is_none()
                && self.players.iter().flatten().count() >= self.shared.config.max_players as usize
                && !(cmd::commands::players::bypasses_player_limit_in(self, req.uuid) || self.is_op(&req.name))
            {
                deny = Some(Text::key("multiplayer.disconnect.server_full"));
            }
            if let Some(reason) = deny {
                tracing::info!("Disconnecting {} ({}): {}", req.name, req.ip, cmd::render_plain(&reason));
                let _ = req.reply.send(crate::net::LoginDecision::Deny(reason));
            } else {
                let online_like = self.shared.config.online_mode || self.shared.config.proxy_mode != crate::config::ProxyMode::None;
                let dupes: Vec<usize> = self.players.iter().enumerate().filter_map(|(s, p)| {
                    let p = p.as_ref()?;
                    (p.uuid == req.uuid || (online_like && p.name.eq_ignore_ascii_case(&req.name))).then_some(s)
                }).collect();
                let dupe_msg = Text::key("multiplayer.disconnect.duplicate_login");
                for old_slot in dupes { cmd::commands::players::disconnect(self, old_slot, &dupe_msg); }
                let _ = req.reply.send(crate::net::LoginDecision::Allow);
            }
        }
        for req in rcons {
            tracing::info!("RCON ({}) issued server command: {}", req.addr, req.command);
            self.rcon_buf.clear();
            let src = cmd::source::Source::rcon(self);
            cmd::perform(self, src, req.command.trim());
            let _ = req.reply.send(std::mem::take(&mut self.rcon_buf));
        }
        for rep in profiles {
            if let Some(prof) = &rep.result { crate::usercache::add(prof.uuid, &prof.name); }
            let (target_slot, msg) = cmd::commands::misc::fetch::format_profile_reply(rep);
            if let Some(slot) = target_slot { if let Some(p) = self.player(slot) { p.msg(&msg); } }
            else { tracing::info!("{}", cmd::render_plain(&msg)); }
        }
        for req in rpcs {
            crate::net::services::jsonrpc::dispatch_rpc_with(req, self);
        }
    }

    pub fn run_with_console(mut self, rx: crossbeam_channel::Receiver<String>) {
        self.console_rx = Some(rx);
        self.run();
    }

    pub fn run_with_net(mut self, rx: crossbeam_channel::Receiver<String>, net: crate::net::NetHandles) {
        self.console_rx = Some(rx);
        self.net = Some(net);
        self.run();
    }

    /// Op permission level of a player name (0 when not an operator).
    pub fn op_level_of(&self, name: &str) -> u8 {
        cmd::commands::players::op_level(self, name).unwrap_or(0)
    }

    pub fn is_op(&self, name: &str) -> bool {
        self.ops.iter().any(|o| o.eq_ignore_ascii_case(name))
    }

    pub fn alloc_eid(&mut self) -> i32 {
        let e = self.next_eid;
        self.next_eid += 1;
        e
    }

    pub fn run(mut self) {
        let pdir = self.shared.config.plugins_dir.clone();
        let port = self.shared.config.bind.rsplit(':').next().and_then(|p| p.parse().ok()).unwrap_or(25565);
        plugins::init_snapshot_config(self.shared.config.online_mode, port, self.shared.config.max_players as usize, &self.shared.config.motd);
        self.plugins = plugins::start(&pdir);
        for spec in plugins::command_specs(self.plugins.as_ref()) {
            let aliases: Vec<&str> = spec.aliases.iter().map(String::as_str).collect();
            let subs: Vec<&str> = spec.subcommands.iter().map(String::as_str).collect();
            self.cmds.add_plugin_command_full(&spec.name, spec.min_op_level, &aliases, &subs);
        }
        let wdir = self.shared.config.world_dir.clone();
        cmd::commands::scoreboard::load(&mut self, &wdir);
        // pre-generate the spawn area so the first join is instant
        let sc = ChunkPos::of_block(self.spawn[0] as i32, self.spawn[2] as i32);
        for dx in -6..=6 {
            for dz in -6..=6 {
                self.world.request(ChunkPos::new(sc.x + dx, sc.z + dz));
            }
        }
        let _watchdog = self.net.as_ref().and_then(|net| {
            net.notify_server_started();
            let hb = crate::net::watchdog::WatchdogHeartbeat::new();
            hb.beat(self.tick);
            self.watchdog = Some(hb.clone());
            let (wd_shared, hb_stats) = (self.shared.clone(), hb.clone());
            let wd_cfg = crate::net::watchdog::WatchdogConfig::from_max_tick_time(self.shared.config.max_tick_time, std::path::Path::new("."));
            crate::net::watchdog::spawn_watchdog(hb, self.running.clone(), wd_cfg, move || crate::net::watchdog::WatchdogStats {
                server_version: rine_protocol::VERSION_NAME.into(),
                online_players: wd_shared.online.load(std::sync::atomic::Ordering::Relaxed),
                last_tick: hb_stats.last_tick(), target_mspt: 50.0,
            })
        });
        let mut next = Instant::now();
        let mut window = std::collections::VecDeque::with_capacity(100);
        while self.running.load(std::sync::atomic::Ordering::Relaxed) {
            let start = Instant::now();
            self.do_tick();
            let took = start.elapsed();
            self.mspt = self.mspt * 0.95 + took.as_secs_f64() * 1000.0 * 0.05;
            self.peak_ms = self.peak_ms.max(took.as_secs_f64() * 1000.0);
            window.push_back(start);
            if window.len() > 100 {
                window.pop_front();
            }
            if window.len() > 1 {
                let span = window.back().unwrap().duration_since(*window.front().unwrap()).as_secs_f64();
                let max_tps = cmd::commands::world::target_tick_rate(&self);
                self.tps = ((window.len() - 1) as f64 / span).min(max_tps);
            }
            cmd::commands::world::record_tick_time(&mut self, took.as_secs_f64() * 1000.0);
            cmd::commands::misc::profiling::tick(&mut self);
            next += cmd::commands::world::tick_interval(&self);
            let now = Instant::now();
            if now - next > Duration::from_secs(2) {
                next = now; // don't try to catch up after a long stall
            }
            self.wait_until(next);
        }
        if let Some(net) = &self.net { net.notify_server_shutting_down(); }
        tracing::info!("saving world...");
        for p in self.players.iter_mut().flatten() {
            let pk = out::disconnect(&Text::key("multiplayer.disconnect.server_shutdown"));
            p.send(pk);
            p.flush();
        }
        // return crafting grids and cursors to the inventories before saving
        for slot in 0..self.players.len() {
            if self.players[slot].is_some() {
                containers::player_left(&mut self, slot);
            }
        }
        playerdata::save_all(&self, true);
        self.save_all_advancements(true); self.save_all_stats(true);
        crate::playerdata::flush();
        crate::usercache::flush();
        self.rules.save_sync();
        for dim in rine_world::DimensionId::ALL {
            let loaded_chunks: Vec<ChunkPos> = self.dim_world(dim).chunks.keys().copied().collect();
            for (cp, tags) in entity_data::snapshot_chunk_entities_in(&self.entities, &self.ent_meta, dim, loaded_chunks) {
                self.dim_world_mut(dim).queue_entity_save(cp, tags);
            }
            self.dim_world_mut(dim).save_all_blocking();
        }
        for w in self.custom_worlds.values_mut() { w.save_all_blocking(); }
        cmd::commands::scoreboard::save(&self, &self.shared.config.world_dir.clone());
        playerdata::save_level_data(&self, true);
        tracing::info!("world saved");
        if let Some(h) = self.plugins.take() {
            h.shutdown();
        }
    }

    fn do_tick(&mut self) {
        let t0 = Instant::now();
        self.tick_started = t0;
        let mut lap = [0f64; 8];
        let mut mark = |i: usize, t: &mut Instant| {
            lap[i] += t.elapsed().as_secs_f64() * 1000.0;
            *t = Instant::now();
        };
        let mut t = Instant::now();
        // Drain console commands every tick so stdin never stalls when idle or paused.
        if let Some(rx) = self.console_rx.clone() {
            while let Ok(line) = rx.try_recv() {
                cmd::console_command(self, &line);
            }
        }

        // 0. plugin actions from the previous tick
        plugins::tick(self);

        // 1. world: finished chunk loads and 3x3 cross-chunk lighting across all dimensions
        dimension::poll_worlds(self);

        // 2. login admission, RCON, profile replies, and joins
        self.process_net_requests();
        let mut joining = Vec::new();
        while let Ok(np) = self.new_rx.try_recv() {
            joining.push(np);
        }
        if joining.len() == 1 {
            if let Some(np) = joining.pop() { self.join(np); }
        } else if joining.len() >= 2 {
            self.join_batch(joining);
        }
        if self.status_heartbeat.poll(self.shared.config.status_heartbeat_interval, t0) {
            if let Some(net) = &self.net {
                use crate::net::services::notifications::{PlayerRef, ServerNotification, ServerStatusInfo};
                let players = self.players.iter().flatten().map(|p| PlayerRef { id: p.uuid, name: p.name.clone() }).collect();
                net.emit_notification(ServerNotification::StatusHeartbeat(ServerStatusInfo { started: true, players, version_name: rine_protocol::VERSION_NAME.into(), protocol: rine_protocol::PROTOCOL_VERSION }));
            }
        }
        // Vanilla `MinecraftServer.tickServer`: pause-when-empty returns BEFORE `this.tickCount++`.
        let ep = self.empty_pause.tick(self.shared.config.pause_when_empty_seconds, self.players.iter().flatten().count(), self.cs.world.tick.sprint_left > 0);
        if ep.trigger_autosave {
            tracing::info!("Server empty for {} seconds, pausing", self.shared.config.pause_when_empty_seconds);
            dimension::save_all_worlds(self); playerdata::save_all(self, false);
        }
        if ep.paused {
            if let Some(hb) = &self.watchdog { hb.beat(self.tick); }
            if self.empty_pause.empty_ticks() % 20 == 0 { self.unload_idle_chunks(); }
            cmd::commands::world::tick_keep_alives(self); self.flush_players(true); return;
        }

        self.tick += 1;
        if let Some(hb) = &self.watchdog { hb.beat(self.tick); }
        // `/tick freeze`: world simulation pauses, players keep ticking
        let runs = cmd::commands::world::tick_should_run(self);

        // 3. inbound packets + per-player join/respawn invulnerability & client-loaded timers
        for slot in 0..self.players.len() {
            if let Some(p) = self.players[slot].as_mut() {
                p.net_session.tick();
                if p.spawn_invulnerable_time > 0 {
                    p.spawn_invulnerable_time -= 1;
                }
                if !p.client_loaded && p.client_loaded_timeout > 0 {
                    p.client_loaded_timeout -= 1;
                    if p.client_loaded_timeout == 0 {
                        p.client_loaded = true;
                    }
                }
            }
            handle::process_inbound(self, slot);
        }
        mark(0, &mut t);

        // 3b. data pack functions (`ServerFunctionManager.tick`), then the
        // level's scheduled functions (`ServerLevel.tickTime`)
        if runs {
            cmd::commands::function::tick_functions(self);
            cmd::commands::misc::gametest::tick(self);
            cmd::commands::world::tick(self);
            cmd::commands::function::tick_schedule(self);
            cmd::cmdblock::tick(self);
            cmd::commands::effect::tick(self);
        }
        for p in self.players.iter_mut().flatten() {
            // Sync cached `Attributes.SCALE` (SPECS index 7) for eye/pose height parity.
            p.scale = self.cs.effect.attr_value(p.eid, 7);
        }
        if self.cs.world.locator_bar_enabled && !self.rules.bool_at(cmd::rules::IDX_LOCATOR_BAR) {
            cmd::commands::world::disable_locator_bar(self);
        }

        // 4a. Vanilla `ServerLevel.tick` order: sync player tickets/levels before ticking blocks, fluids, random ticks & block events.
        self.sync_world_anchors();
        for dim in rine_world::DimensionId::ALL {
            self.dim_world_mut(dim).tick_tickets_and_activity(runs);
        }
        if runs {
            redstone::tick_scheduled(self);
            blocks::sculk::tick(self);
            fluids::tick(self);
            blocks::random::tick(self);
            redstone::tick_block_events(self);
        }
        mark(5, &mut t);

        // 4b. entities + explosions + portals + End dragon fight
        if runs {
            dimension::tick_chunk_times(self);
            cmd::commands::world::tick_thunder(self);
            entity::tick(self);
            dimension::tick(self);
        }
        mark(1, &mut t);

        // 4c. block entities (containers, spawners, signs, pistons, conduits, beehives) + survival + maps + dig
        super::game::containers::tick(self, runs);
        if runs {
            super::game::structures::tick(self);
            super::game::blocks::signs::tick(self);
            redstone::tick_late(self);
        }
        super::game::survival::tick(self);
        self.tick_maps();
        interact::dig_tick(self);
        mark(2, &mut t);

        // 5. chunk streaming (update per-dimension player anchors once per tick)
        self.sync_world_anchors();
        for slot in 0..self.players.len() { self.stream(slot); }
        mark(3, &mut t);

        // 6. movement + entity tracking + dripleaf player tilt
        track::tick(self);
        entity::ai::wither::sync_boss_bars(&mut self.entities, &self.ent_meta, &mut self.players);
        if runs { blocks::dripleaf::players_tilt(self); }
        mark(4, &mut t);

        // 7. settle block changes + relight + block_changed_ack
        self.settle_outputs();
        mark(6, &mut t);

        // 8. periodic + wall-clock Play keepalive
        cmd::commands::world::tick_keep_alives(self);
        if self.tick % 20 == 0 {
            self.second();
        }
        if self.tick % (20 * 60 * 5) == 0 && cmd::commands::players::is_autosave_enabled_in(self) {
            dimension::save_all_worlds(self);
            cmd::commands::scoreboard::save_async(self, &self.shared.config.world_dir, |job| world::spawn_background(job));
        }

        // 9. debug MSPT telemetry + JMX tickTimes ring + disconnects + flush
        let tick_ns = t0.elapsed().as_nanos() as i64;
        self.tick_times_ns[self.tick_times_idx] = tick_ns;
        self.tick_times_idx = (self.tick_times_idx + 1) % self.tick_times_ns.len();
        for (slot, frame) in self.debug_subscribers.sample_tick_frames(tick_ns, 0, 0, tick_ns) {
            if let Some(p) = self.player(slot) { p.out.push(frame); }
        }
        self.flush_players(true);
        cmd::commands::world::end_tick_sprint_work(self);
        mark(7, &mut t);
        let total = t0.elapsed().as_secs_f64() * 1000.0;
        let pm = profile_mode();
        if pm == 1 && total > 30.0 {
            eprintln!("PROFILE tick {} total {total:.1} inbound {:.1} entity {:.1} containers {:.1} stream {:.1} track {:.1} fluids {:.1} settle {:.1} flush {:.1}", self.tick, lap[0], lap[1], lap[2], lap[3], lap[4], lap[5], lap[6], lap[7]);
        } else if pm == 2 {
            record_profile_tick(self, total, lap);
        }
    }

    /// Wait until `deadline`, handling inbound packets as they arrive. The
    /// wait is a blocking receive on the wake channel, so nothing spins; a
    /// packet is handled within microseconds instead of at the next tick.
    fn wait_until(&mut self, deadline: Instant) {
        let mut last_pump = Instant::now() - Duration::from_millis(4);
        loop {
            let now = Instant::now();
            if now >= deadline || !self.running.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            match self.wake_rx.recv_timeout(deadline - now) {
                Ok(()) => {
                    if self.players.len() >= 32 {
                        let min_gap = Duration::from_millis(2);
                        let since = last_pump.elapsed();
                        if since < min_gap {
                            let wait = (min_gap - since).min(deadline.saturating_duration_since(Instant::now()));
                            if !wait.is_zero() { std::thread::sleep(wait); }
                            while self.wake_rx.try_recv().is_ok() {}
                        }
                    }
                    let t = Instant::now();
                    last_pump = t;
                    self.pump();
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    let pm = profile_mode();
                    if pm == 1 && ms > 10.0 {
                        eprintln!("PROFILE pump tick {} took {ms:.1}", self.tick);
                    } else if pm == 2 {
                        record_profile_pump(ms);
                    }
                }
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => return,
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(deadline.saturating_duration_since(Instant::now()));
                    return;
                }
            }
        }
    }

    fn pump(&mut self) {
        self.process_net_requests();
        let ent_before = self.entities.list.len();
        for slot in 0..self.players.len() {
            handle::process_inbound(self, slot);
        }
        if let Some(rx) = self.console_rx.clone() {
            while let Ok(line) = rx.try_recv() {
                cmd::console_command(self, &line);
            }
        }
        if self.entities.list.len() > ent_before {
            track::spawn_fresh(self);
        }
        self.settle_outputs();
        self.flush_players(false);
    }

    /// Neighbor updates for this part of the tick, drain block changes to
    /// their viewers, then send pending block acks after those updates.
    fn settle_outputs(&mut self) {
        if self.world.has_settle_work() {
            let t = Instant::now();
            redstone::process(self);
            neighbors::settle(self);
            redstone::process(self);
            let changes = self.world.drain_changes();
            if t.elapsed().as_millis() > 20 {
                tracing::info!("block changes + relight took {:?}", t.elapsed());
            }
            for (frame, cp) in changes {
                self.send_chunk_viewers(cp, &frame);
            }
        }
        dimension::settle_extra_worlds(self);
        // block_changed_ack goes after the block updates (vanilla sends it from
        // the connection tick, after the level tick): an ack that arrives first
        // makes the client roll back to the old block.
        for p in self.players.iter_mut().flatten() {
            if p.ack_seq >= 0 {
                let a = out::block_ack(p.ack_seq);
                p.send(a);
                p.ack_seq = -1;
            }
        }
    }

    /// Send every player's queued frames (the tick end also adds the tick
    /// broadcast), handle kicks, and remove players whose connection is gone.
    fn flush_players(&mut self, with_broadcast: bool) {
        let bc = if with_broadcast { std::mem::take(&mut self.broadcast) } else { Vec::new() };
        let mut gone = Vec::new();
        for p in self.players.iter_mut().flatten() {
            if let Some(reason) = p.kick.take() {
                let pk = out::disconnect(&Text::plain(reason));
                p.send(pk);
                p.flush();
                let _ = p.outbound.send(crate::net::Out::Close);
                gone.push(p.slot);
                continue;
            }
            if !bc.is_empty() {
                p.out.extend(bc.iter().cloned());
            }
            let (pname, out_frames, skip) = p.out_and_post_netty();
            plugins::maybe_intercept_outbound(self.plugins.as_ref(), pname, out_frames, skip);
            p.flush();
            let alive = p.alive.load(std::sync::atomic::Ordering::Relaxed);
            if !alive || (p.outbound.is_closed() && !p.info.is_reconfiguring()) {
                gone.push(p.slot);
            }
        }
        for slot in gone {
            self.leave(slot);
        }
    }

    fn second(&mut self) {
        let (ow_t, ow_r) = cmd::commands::world::dim_clock_state(self, rine_world::DimensionId::Overworld);
        let (ne_t, ne_r) = cmd::commands::world::dim_clock_state(self, rine_world::DimensionId::Nether);
        let (en_t, en_r) = cmd::commands::world::dim_clock_state(self, rine_world::DimensionId::End);
        let time_ow = out::frame(out::set_time(self.tick as i64, ow_t, self.dim_meta.clocks(rine_world::DimensionId::Overworld), ow_r));
        let time_nether = out::frame(out::set_time(self.tick as i64, ne_t, self.dim_meta.clocks(rine_world::DimensionId::Nether), ne_r));
        let time_end = out::frame(out::set_time(self.tick as i64, en_t, self.dim_meta.clocks(rine_world::DimensionId::End), en_r));
        let idle_mins = cmd::commands::players::idle_timeout_minutes_in(self, self.shared.config.player_idle_timeout);
        let idle_limit = (idle_mins > 0).then(|| Duration::from_secs(idle_mins as u64 * 60));
        let mut to_kick: Vec<(usize, Text)> = Vec::new();
        for p in self.players.iter_mut().flatten() {
            let tf = match p.dim {
                rine_world::DimensionId::Overworld => &time_ow,
                rine_world::DimensionId::Nether => &time_nether,
                rine_world::DimensionId::End => &time_end,
            };
            p.out.push(tf.clone());
            if let Some(limit) = idle_limit {
                if p.last_action.elapsed() > limit {
                    to_kick.push((p.slot, Text::key("multiplayer.disconnect.idling")));
                }
            }
        }
        for (slot, reason) in to_kick {
            cmd::commands::players::disconnect(self, slot, &reason);
        }
        if self.tick % 100 == 0 && (!self.entities.list.is_empty() || self.players.iter().any(|p| p.is_some())) {
            tracing::info!(
                "tps {:.1} mspt {:.2} peak {:.1}ms players {} entities {} chunks {}",
                self.tps,
                self.mspt,
                std::mem::take(&mut self.peak_ms),
                self.players.iter().flatten().count(),
                self.entities.list.len(),
                self.world.chunks.len()
            );
        }
        self.tick_advancements_second();
        cmd::commands::world::tick_locator_bar_second(self);
        if self.tick % (20 * 60 * 5) == 0 && cmd::commands::players::is_autosave_enabled_in(self) {
            playerdata::save_all(self, false);
            self.save_all_advancements(false); self.save_all_stats(false);
            playerdata::save_level_data(self, false);
        }
        if self.tick % 100 == 0 {
            let lat: Vec<(uuid::Uuid, i32)> = self.players.iter().flatten().map(|p| (p.uuid, p.ping_ms)).collect();
            if !lat.is_empty() {
                let f = out::frame(out::info_latency(&lat));
                self.broadcast.push(f);
            }
        }
        self.unload_idle_chunks();
    }

    #[inline] pub fn world_dir(&self) -> &str { &self.shared.config.world_dir }
    pub(super) fn import_maps_from_store(&mut self, world_dir: &str, max_id: i32) { self.maps.import_from_store(&mut self.cs.world.maps, world_dir, max_id, self.tick); }
    #[cfg(test)]
    pub(super) fn export_maps_to_store(&mut self) { self.maps.export_to_store(&mut self.cs.world.maps); }
    pub(super) fn collect_dirty_maps_for_save(&self, last: &mut Option<i32>, dirty: &mut Vec<(i32, rine_world::level::MapSavedData)>) {
        self.maps.collect_dirty_for_save(&self.cs.world.maps, last, dirty);
    }

    fn unload_idle_chunks(&mut self) {
        let spawn = ChunkPos::of_block(self.spawn[0] as i32, self.spawn[2] as i32);
        let forced_ow = self.cs.world.forced.get(&rine_world::DimensionId::Overworld);
        let unloaded = self.world.unload_idle(self.tick, |p| {
            ((p.x - spawn.x).abs() <= 4 && (p.z - spawn.z).abs() <= 4) || forced_ow.is_some_and(|set| set.contains(&p.pack()))
        });
        if !unloaded.is_empty() {
            if self.plugins.is_some() {
                for &cp in &unloaded {
                    plugins::emit_chunk_unload(self.plugins.as_ref(), rine_world::DimensionId::Overworld, cp.x, cp.z);
                }
            }
            for (cp, tags) in entity_data::unload_chunk_entities_in(&mut self.entities, &self.ent_meta, rine_world::DimensionId::Overworld, &unloaded) {
                self.world.queue_entity_save(cp, tags);
            }
        }
        dimension::unload_extra_worlds(self);
    }

    fn retire_reconfigured_slot(&mut self, np: &mut NewPlayer) -> Option<usize> {
        let old_slot = self.players.iter().position(|p| p.as_ref().is_some_and(|pl| pl.uuid == np.uuid))?;
        if let Some(p) = self.players[old_slot].as_ref() {
            np.saved = Some(playerdata::capture_for_game(self, p));
        }
        self.leave(old_slot);
        Some(old_slot)
    }

    fn admit_or_disconnect(&self, np: &NewPlayer, pending_new: usize, already_counted: bool) -> bool {
        let ip_str = np.addr.ip().to_string();
        let has_slot = already_counted || self.players.iter().flatten().any(|p| p.uuid == np.uuid);
        let full = || !has_slot && self.players.iter().flatten().count() + pending_new >= self.shared.config.max_players as usize && !(cmd::commands::players::bypasses_player_limit_in(self, np.uuid) || self.is_op(&np.name));
        let reason = cmd::commands::players::check_login(self, &np.name, np.uuid, &ip_str)
            .or_else(|| full().then(|| Text::key("multiplayer.disconnect.server_full")))
            .or_else(|| plugins::check_login_hooks(self.plugins.as_ref(), &np.name, np.uuid, &self.shared.config.bind, &ip_str).then(|| Text::plain("Disconnected by plugin")));
        let Some(reason) = reason else { return true };
        tracing::info!("Disconnecting {} ({}): {}", np.name, np.addr, cmd::render_plain(&reason));
        let _ = np.outbound.send(crate::net::Out::Batch(vec![out::frame(out::disconnect(&reason))])); let _ = np.outbound.send(crate::net::Out::Close);
        false
    }

    fn join(&mut self, mut np: NewPlayer) {
        if !self.admit_or_disconnect(&np, 0, false) { return; }
        self.retire_reconfigured_slot(&mut np);
        let slot = match self.players.iter().position(|p| p.is_none()) {
            Some(s) => s,
            None => {
                self.players.push(None);
                self.players.len() - 1
            }
        };
        let eid = self.alloc_eid();
        let max_players = self.shared.config.max_players as i32;
        let view_dist = self.shared.config.view_distance as i32;
        let sim_dist = self.shared.config.simulation_distance as i32;
        let online_mode = self.shared.config.online_mode;
        let gm = self.default_gamemode;
        // Disk read already ran on a blocking worker in `net::handle`; only check pending async saves here.
        let saved = crate::playerdata::read_pending(np.uuid).or_else(|| np.saved.take());
        let force_gm = self.shared.config.force_gamemode;
        let gm = if force_gm { gm } else { saved.as_ref().map_or(gm, |d| d.gamemode) };
        let init_spawn = if saved.is_none() {
            let b = [self.spawn[0].floor() as i32, self.spawn[1].floor() as i32, self.spawn[2].floor() as i32];
            cmd::commands::world::adjust_spawn_location(self, rine_world::DimensionId::Overworld, b, self.rules.int("respawn_radius"), self.tick ^ (eid as u64))
        } else { self.spawn };
        let mut p = Player::new(np, slot, eid, init_spawn, gm, view_dist);
        p.net_session.configure_spam(self.shared.config.chat_spam_threshold_seconds, self.shared.config.command_spam_threshold_seconds);
        if let Some(d) = &saved {
            playerdata::apply(&mut p, d);
            playerdata::apply_attributes(self, eid, d);
            if force_gm {
                p.gamemode = self.default_gamemode;
                p.sync_abilities_to_gamemode();
            }
        }
        p.joined_tick = self.tick;
        tracing::info!("{} joined ({}), eid {}", p.name, p.uuid, eid);

        // --- join sequence (docs/spec/02 section 10)
        let p_dim = p.dim;
        let p_view = p.view;
        let p_portal_cd = p.portal_cooldown;
        let login_flags = dimension::LoginFlags {
            is_hardcore: self.cs.world.hardcore,
            reduced_debug_info: self.rules.bool("reduced_debug_info"),
            show_death_screen: !self.rules.bool("immediate_respawn"),
            do_limited_crafting: self.rules.bool("limited_crafting"),
            enforces_secure_chat: online_mode && self.shared.config.enforce_secure_profile,
            spawn: dimension::SpawnInfoFlags {
                previous_gamemode: p.previous_gamemode,
                is_debug: self.world.generator.is_debug(),
                is_flat: self.world.generator.is_flat(),
                last_death_location: p.last_death_location,
            },
        };
        let login = rine_protocol::frame::packet(rine_protocol::ids::play::C_LOGIN, |b| {
            dimension::write_login_body_with(b, &self.dim_meta, eid, p_dim, max_players, p_view, sim_dist, gm, p_portal_cd, online_mode, login_flags);
        });
        p.send(login);
        if let Some(net) = &self.net {
            p.send_frame(net.server_data_frame().clone());
        }
        p.send_frame(cmd::commands::world::difficulty_frame(self));
        let ab = p.abilities_packet();
        p.send(ab);
        p.send(out::set_held_slot(p.held as i32));
        let [px, py, pz] = p.pos;
        p.teleport(px, py, pz, p.yaw, p.pitch);

        let (clk_t, clk_r) = cmd::commands::world::dim_clock_state(self, p_dim);
        p.send(out::set_time(self.tick as i64, clk_t, self.dim_meta.clocks(p_dim), clk_r));
        p.send_frame(cmd::commands::world::default_spawn_frame(self));

        p.send_frame(game_event_chunks_frame());
        p.send_frame(cmd::commands::world::ticking_state_frame(self));

        p.send_frame(cmd::commands::world::ticking_step_frame(self));
        let c = p.chunk();
        p.center = c;
        p.send(out::chunk_center(c.x, c.z));
        p.send_inventory();
        p.send(out::post_effects(&[]));
        p.send(out::set_health(p.health, p.food, p.saturation));
        p.op = self.is_op(&p.name);
        let level = self.op_level_of(&p.name);
        p.net_session.sync_permissions(level, p.info.chat_mode);
        p.send(out::entity_event(eid, 24 + level as i8));
        let tree = self.cmds.packet(level);
        p.out.push(tree);
        p.out.push(crate::stonecutter::update_recipes_frame());
        let (rb_s, rb_a) = p.recipe_book.initial_sync_packets(); p.send(rb_s); p.send(rb_a);
        if let Some(cpk) = self.cs.recipes.custom_join_packet(&self.cs.datapack.recipes, p.uuid) { p.send(cpk); }
        p.send(out::Meta::new(eid).humanoid_arm(15, p.info.main_hand.clamp(0, 1)).byte(16, p.info.skin_parts).finish());

        // tab list: everyone to the newcomer (including active chat sessions), newcomer to everyone
        let mut entries = Vec::with_capacity(self.players.len() + 1);
        for o in self.players.iter().flatten() {
            entries.push((out::InfoEntry { uuid: o.uuid, name: &o.name, props: &o.props, gamemode: o.gamemode as i32, ping: o.ping_ms }, o.net_session.chat_session_info()));
        }
        entries.push((out::InfoEntry { uuid: p.uuid, name: &p.name, props: &p.props, gamemode: gm as i32, ping: 0 }, p.net_session.chat_session_info()));
        let all = out::info_add_with_chat(&entries);
        drop(entries);
        p.send(all);
        let prev_name = crate::usercache::record_login(p.uuid, &p.name);
        let silent_reconfig = p.info.reconfiguring;
        let me = out::frame(out::info_add_with_chat(&[(out::InfoEntry { uuid: p.uuid, name: &p.name, props: &p.props, gamemode: gm as i32, ping: 0 }, p.net_session.chat_session_info())]));
        let joined = (!silent_reconfig).then(|| out::frame(out::system_chat(&join_message(&p.name, prev_name), false)));
        for o in self.players.iter_mut().flatten() {
            o.out.push(me.clone());
            if let Some(j) = &joined { o.out.push(j.clone()); }
        }
        if !silent_reconfig {
            if let Some(net) = &self.net { net.notify_player_joined(p.uuid, p.name.clone()); }
        }
        plugins::on_player_join(self.plugins.as_ref(), &p);
        if let Some(d) = &saved {
            survival::set_exhaustion(slot, eid, d.exhaustion);
            survival::set_air(slot, eid, i32::from(d.air));
            survival::set_food_tick_timer(slot, eid, d.food_tick_timer.max(0) as u32);
            let xp_pkt = cmd::commands::experience::restore(self, eid, d.xp_level, d.xp_progress, d.xp_total);
            p.send(xp_pkt);
        } else {
            p.send(cmd::commands::experience::restore(self, eid, 0, 0.0, 0));
        }
        self.by_eid.insert(eid, slot);
        self.players[slot] = Some(p);
        if saved.is_some() {
            if let Some(attr_f) = self.cs.effect.all_synced_attrs_frame(eid) {
                if let Some(pl) = self.player(slot) {
                    pl.out.push(attr_f);
                }
            }
        }
        self.sync_player_snapshot();
        sleep::update_status(self);
        cmd::commands::world::on_join(self, slot);
        track::equipment_changed(self, slot);
        if let Some(d) = &saved {
            for e in &d.effects {
                cmd::commands::effect::add_effect(self, eid, playerdata::effect_from_data(e));
            }
            if d.absorption > 0.0 || d.fire_ticks > 0 {
                track::flags_changed(self, slot);
            }
        }
        cmd::commands::scoreboard::on_join(self, slot);
        cmd::commands::bossbar::on_join(self, slot);
        self.on_adv_join(slot);
        self.stream(slot);
    }

    fn join_batch(&mut self, batch: Vec<NewPlayer>) {
        let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
        let max_players = self.shared.config.max_players as i32;
        let view_dist = self.shared.config.view_distance as i32;
        let sim_dist = self.shared.config.simulation_distance as i32;
        let online_mode = self.shared.config.online_mode;
        let default_gm = self.default_gamemode;
        let spawn = self.spawn;
        let spawn_chunk = ChunkPos::of_block(spawn[0].floor() as i32, spawn[2].floor() as i32);

        let f_diff = cmd::commands::world::difficulty_frame(self);
        let (ow_t, ow_r) = cmd::commands::world::dim_clock_state(self, rine_world::DimensionId::Overworld);
        let f_time = out::frame(out::set_time(self.tick as i64, ow_t, &self.clock_ids, ow_r));
        let f_spawn = cmd::commands::world::default_spawn_frame(self);
        let f_ge = game_event_chunks_frame();
        let f_tick_state = cmd::commands::world::ticking_state_frame(self);
        let f_tick_step = cmd::commands::world::ticking_step_frame(self);
        let f_post_effects = out::frame(out::post_effects(&[]));
        let base_hardcore = self.cs.world.hardcore;
        let base_reduced_debug = self.rules.bool("reduced_debug_info");
        let base_show_death = !self.rules.bool("immediate_respawn");
        let base_limited_craft = self.rules.bool("limited_crafting");
        let f_center_spawn = cached_chunk_center(&mut self.center_cache, spawn_chunk, th);
        let f_held0 = out::frame(out::set_held_slot(0));
        let f_tp_default = out::frame(out::player_position(1, spawn[0], spawn[1], spawn[2], 0.0, 0.0));
        let mut f_abilities_default: Option<(u8, Bytes)> = None;

        let (mut uniq, mut pending_new): (Vec<NewPlayer>, usize) = (Vec::with_capacity(batch.len()), 0);
        for np in batch {
            let dup_i = uniq.iter().position(|u| u.uuid == np.uuid);
            if !self.admit_or_disconnect(&np, pending_new, dup_i.is_some()) { continue; }
            if let Some(i) = dup_i {
                let dup = uniq.remove(i);
                let _ = dup.outbound.send(crate::net::Out::Batch(vec![out::frame(out::disconnect(&Text::key("multiplayer.disconnect.duplicate_login")))])); let _ = dup.outbound.send(crate::net::Out::Close);
            } else if !self.players.iter().flatten().any(|p| p.uuid == np.uuid) { pending_new += 1; }
            uniq.push(np);
        }
        let mut prev_slots: Vec<usize> = self.players.iter().enumerate().filter_map(|(i, p)| p.as_ref().map(|_| i)).collect();
        let mut accepted: Vec<(usize, i32, Option<crate::playerdata::PlayerData>, Option<Bytes>)> = Vec::with_capacity(uniq.len());
        let mut slot_cursor = 0usize;
        let enforce_secure = online_mode && self.shared.config.enforce_secure_profile;
        for mut np in uniq {
            if let Some(old) = self.retire_reconfigured_slot(&mut np) { prev_slots.retain(|&s| s != old); }
            let slot = match self.players[slot_cursor..].iter().position(|p| p.is_none()) {
                Some(rel) => {
                    let s = slot_cursor + rel;
                    slot_cursor = s + 1;
                    s
                }
                None => {
                    self.players.push(None);
                    let s = self.players.len() - 1;
                    slot_cursor = self.players.len();
                    s
                }
            };
            let eid = self.alloc_eid();
            let saved = crate::playerdata::read_pending(np.uuid).or_else(|| np.saved.take());
            let force_gm = self.shared.config.force_gamemode;
            let gm = if force_gm { default_gm } else { saved.as_ref().map_or(default_gm, |d| d.gamemode) };
            let init_spawn = if saved.is_none() {
                let b = [spawn[0].floor() as i32, spawn[1].floor() as i32, spawn[2].floor() as i32];
                cmd::commands::world::adjust_spawn_location(self, rine_world::DimensionId::Overworld, b, self.rules.int("respawn_radius"), self.tick ^ (eid as u64))
            } else { spawn };
            let mut p = Player::new(np, slot, eid, init_spawn, gm, view_dist);
            p.net_session.configure_spam(self.shared.config.chat_spam_threshold_seconds, self.shared.config.command_spam_threshold_seconds);
            if let Some(d) = &saved {
                playerdata::apply(&mut p, d);
                playerdata::apply_attributes(self, eid, d);
                if force_gm {
                    p.gamemode = default_gm;
                    p.sync_abilities_to_gamemode();
                }
            }
            p.joined_tick = self.tick;
            tracing::info!("{} joined ({}), eid {}", p.name, p.uuid, eid);

            let p_view = p.view;
            let p_dim = p.dim;
            let p_portal_cd = p.portal_cooldown;
            let login_flags = dimension::LoginFlags {
                is_hardcore: base_hardcore,
                reduced_debug_info: base_reduced_debug,
                show_death_screen: base_show_death,
                do_limited_crafting: base_limited_craft,
                enforces_secure_chat: enforce_secure,
                spawn: dimension::SpawnInfoFlags {
                    previous_gamemode: p.previous_gamemode,
                    is_debug: self.world.generator.is_debug(),
                    is_flat: self.world.generator.is_flat(),
                    last_death_location: p.last_death_location,
                },
            };
            let login = rine_protocol::frame::encode_packet(rine_protocol::ids::play::C_LOGIN, th, |b| {
                dimension::write_login_body_with(b, &self.dim_meta, eid, p_dim, max_players, p_view, sim_dist, gm, p_portal_cd, online_mode, login_flags);
            })
            .0;
            p.send_frame(login);
            if let Some(net) = &self.net {
                p.send_frame(net.server_data_frame().clone());
            }
            p.send_frame(f_diff.clone());
            if saved.is_none() && !p.flying && init_spawn == spawn {
                let cached = match &f_abilities_default {
                    Some((cgm, f)) if *cgm == gm => f.clone(),
                    _ => {
                        let f = out::frame(p.abilities_packet());
                        f_abilities_default = Some((gm, f.clone()));
                        f
                    }
                };
                p.send_frame(cached);
                p.send_frame(f_held0.clone());
                p.tp_id += 1;
                p.tp_pending = true;
                p.stream_dirty = true;
                p.send_frame(f_tp_default.clone());
            } else {
                let ab = p.abilities_packet();
                p.send(ab);
                p.send(out::set_held_slot(p.held as i32));
                let [px, py, pz] = p.pos;
                p.teleport(px, py, pz, p.yaw, p.pitch);
            }

            p.send_frame(f_time.clone());
            p.send_frame(f_spawn.clone());
            p.send_frame(f_ge.clone());
            p.send_frame(f_tick_state.clone());
            p.send_frame(f_tick_step.clone());

            let c = p.chunk();
            p.center = c;
            if c == spawn_chunk {
                p.send_frame(f_center_spawn.clone());
            } else {
                let cf = cached_chunk_center(&mut self.center_cache, c, th);
                p.send_frame(cf);
            }

            p.send_inventory();
            p.send_frame(f_post_effects.clone());
            p.send(out::set_health(p.health, p.food, p.saturation));

            p.op = self.is_op(&p.name);
            let level = self.op_level_of(&p.name);
            p.net_session.sync_permissions(level, p.info.chat_mode);
            p.send(out::entity_event(eid, 24 + level as i8));
            let tree = self.cmds.packet(level);
            p.out.push(tree);
            p.out.push(crate::stonecutter::update_recipes_frame());
            let (rb_s, rb_a) = p.recipe_book.initial_sync_packets(); p.send(rb_s); p.send(rb_a);
            if let Some(cpk) = self.cs.recipes.custom_join_packet(&self.cs.datapack.recipes, p.uuid) { p.send(cpk); }
            p.send(out::Meta::new(eid).humanoid_arm(15, p.info.main_hand.clamp(0, 1)).byte(16, p.info.skin_parts).finish());

            let prev_name = crate::usercache::record_login(p.uuid, &p.name);
            let joined = (!p.info.reconfiguring).then(|| out::frame(out::system_chat(&join_message(&p.name, prev_name), false)));
            if let Some(d) = &saved {
                let xp_pkt = cmd::commands::experience::restore(self, eid, d.xp_level, d.xp_progress, d.xp_total);
                p.send(xp_pkt);
            } else {
                p.send(cmd::commands::experience::restore(self, eid, 0, 0.0, 0));
            }
            accepted.push((slot, eid, saved, joined));
            self.by_eid.insert(eid, slot);
            self.players[slot] = Some(p);
        }

        if accepted.is_empty() {
            return;
        }

        let entries_all: Vec<_> = prev_slots.iter().chain(accepted.iter().map(|(s, _, _, _)| s))
            .filter_map(|&s| self.players[s].as_ref().map(|o| (out::InfoEntry { uuid: o.uuid, name: &o.name, props: &o.props, gamemode: o.gamemode as i32, ping: o.ping_ms }, o.net_session.chat_session_info())))
            .collect();
        let all_info = out::frame(out::info_add_with_chat(&entries_all));
        drop(entries_all);
        let entries_new: Vec<_> = accepted.iter()
            .filter_map(|(s, _, _, _)| self.players[*s].as_ref().map(|o| (out::InfoEntry { uuid: o.uuid, name: &o.name, props: &o.props, gamemode: o.gamemode as i32, ping: 0 }, o.net_session.chat_session_info())))
            .collect();
        let newcomers_info = out::frame(out::info_add_with_chat(&entries_new));
        drop(entries_new);

        for &pslot in &prev_slots {
            if let Some(o) = self.players[pslot].as_mut() {
                o.out.push(newcomers_info.clone());
                o.out.extend(accepted.iter().filter_map(|(_, _, _, j)| j.clone()));
            }
        }
        for (idx, (slot, _, _, _)) in accepted.iter().enumerate() {
            if let Some(p) = self.players[*slot].as_mut() {
                p.out.push(all_info.clone());
                p.out.extend(accepted[idx + 1..].iter().filter_map(|(_, _, _, j)| j.clone()));
            }
        }

        self.sync_player_snapshot();
        sleep::update_status(self);
        for (slot, eid, saved, joined) in accepted {
            if let Some(p) = self.players[slot].as_ref() {
                if joined.is_some() { if let Some(net) = &self.net { net.notify_player_joined(p.uuid, p.name.clone()); } }
                plugins::on_player_join(self.plugins.as_ref(), p);
            }
            if let Some(d) = &saved {
                survival::set_exhaustion(slot, eid, d.exhaustion);
                survival::set_air(slot, eid, i32::from(d.air));
                survival::set_food_tick_timer(slot, eid, d.food_tick_timer.max(0) as u32);
            }
            cmd::commands::world::on_join(self, slot);
            track::equipment_changed(self, slot);
            if let Some(d) = &saved {
                if let Some(attr_f) = self.cs.effect.all_synced_attrs_frame(eid) {
                    if let Some(pl) = self.player(slot) {
                        pl.out.push(attr_f);
                    }
                }
                for e in &d.effects {
                    cmd::commands::effect::add_effect(self, eid, playerdata::effect_from_data(e));
                }
                if d.absorption > 0.0 || d.fire_ticks > 0 {
                    track::flags_changed(self, slot);
                }
            }
            cmd::commands::scoreboard::on_join(self, slot);
            cmd::commands::bossbar::on_join(self, slot);
            self.on_adv_join(slot);
            self.stream(slot);
        }
    }

    pub fn leave(&mut self, slot: usize) {
        if self.players.get(slot).is_some_and(|p| p.is_some()) {
            containers::player_left(self, slot);
        }
        // a sleeper wakes up without a status update; the recount follows the removal below
        sleep::on_leave(self, slot);
        // Vanilla `PlayerList.remove`: award LEAVE_GAME before saving stats.
        self.award_custom_stat(slot, crate::stats::custom::LEAVE_GAME, 1);
        let Some(mut p) = self.players.get_mut(slot).and_then(|p| p.take()) else { return };
        crate::playerdata::store_async(&self.shared.config.world_dir, p.uuid, playerdata::capture_for_game(self, &p), |job| world::spawn_background(job));
        crate::advancements::save_for(&self.shared.config.world_dir, p.uuid, &mut p.advancements, false, true, |job| world::spawn_background(job));
        crate::stats::save_for(&self.shared.config.world_dir, p.uuid, &mut p.stats, false, true, |job| world::spawn_background(job));
        tracing::info!("{} left", p.name);
        plugins::on_player_quit(self.plugins.as_ref(), &p.name, p.uuid);
        self.by_eid.remove(&p.eid);
        cmd::commands::effect::on_quit(self, p.eid);
        self.dragon_fight.remove_player(Some(&mut p));
        self.entities.wither_bars.on_player_leave(slot);
        let p_dim = p.dim;
        let tick = self.tick;
        for c in &p.loaded {
            self.dim_world_mut(p_dim).remove_viewer(*c, slot, tick);
        }
        let rm = out::frame(out::info_remove(&[p.uuid]));
        let despawn = out::frame(out::remove_entities(&[p.eid]));
        let untrack_wp = self
            .cs
            .world
            .locator_bar_enabled
            .then(|| cmd::commands::world::encode_waypoint_frame(1, p.uuid, "minecraft:default", None, [0, 0, 0]));
        let silent_reconfig = p.info.is_reconfiguring();
        if !silent_reconfig {
            if let Some(net) = &self.net { net.notify_player_left(p.uuid, p.name.clone()); }
        }
        let left_text = Text::tr("multiplayer.player.left", vec![Text::plain(p.name.clone()).insertion(p.name.clone())]).color("yellow");
        let left = out::frame(out::system_chat(&left_text, false));
        let mut left_plain: Option<Bytes> = None;
        for o in self.players.iter_mut().flatten() {
            o.out.push(rm.clone());
            if o.tracked.remove(&p.eid) { o.out.push(despawn.clone()); }
            if let Some(wp) = &untrack_wp { o.out.push(wp.clone()); }
            if !silent_reconfig && o.accepts_system(false) {
                if o.info.chat_colors { o.out.push(left.clone()); } else {
                    let f = left_plain.get_or_insert_with(|| out::frame(out::system_chat(&player::strip_chat_colors(&left_text), false))).clone();
                    o.out.push(f);
                }
            }
        }
        self.debug_subscribers.remove_player(slot);
        self.sync_player_snapshot();
        sleep::update_status(self);
    }

    pub(super) fn sync_world_anchors(&mut self) {
        let spec_gen = self.rules.bool_at(cmd::rules::IDX_SPECTATORS_GENERATE_CHUNKS);
        let server_view = self.shared.config.view_distance as i32;
        for v in &mut self.anchor_scratch { v.clear(); }
        for p in self.players.iter().flatten() {
            if p.gamemode == 3 && !spec_gen {
                continue;
            }
            // Vanilla `DistanceManager`: server-side loading tickets use server `view_distance`,
            // independent of a client's smaller requested render distance.
            self.anchor_scratch[p.dim.index()].push((p.chunk(), p.view.max(server_view)));
        }
        self.world.update_player_anchors(&self.anchor_scratch[0]);
        self.extra_worlds[0].update_player_anchors(&self.anchor_scratch[1]);
        self.extra_worlds[1].update_player_anchors(&self.anchor_scratch[2]);
    }

    /// Per-player chunk streaming with vanilla's batch/ack flow control and bounded lookahead.
    fn stream(&mut self, slot: usize) {
        const STREAM_LOOKAHEAD: usize = 128;
        const STREAM_SCAN_LIMIT: usize = 256;
        let tick = self.tick;
        let spec_gen = self.rules.bool_at(cmd::rules::IDX_SPECTATORS_GENERATE_CHUNKS);
        let Some(p_dim) = self.players.get(slot).and_then(|p| p.as_ref()).map(|p| p.dim) else { return };
        let world = match p_dim {
            rine_world::DimensionId::Overworld => &mut self.world,
            rine_world::DimensionId::Nether => &mut self.extra_worlds[0],
            rine_world::DimensionId::End => &mut self.extra_worlds[1],
        };
        let (players, center_cache, batch, skipped) = (
            &mut self.players, &mut self.center_cache, &mut self.stream_batch, &mut self.stream_skipped,
        );
        let Some(p) = players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
        let allow_generate = p.gamemode != 3 || spec_gen;
        let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
        let c = p.chunk();
        if c != p.center {
            p.center = c;
            p.send_frame(cached_chunk_center(center_cache, c, th));
            p.stream_dirty = true;
        }
        if p.stream_dirty {
            p.stream_dirty = false;
            let r = p.view;
            let inc_ok = matches!(
                p.stream_prev,
                Some((old_c, old_r)) if old_r == r && old_c != c && (c.x - old_c.x).abs() <= 1 && (c.z - old_c.z).abs() <= 1
            );
            if let (true, Some((old_c, _))) = (inc_ok, p.stream_prev) {
                let (dcx, dcz) = (c.x - old_c.x, c.z - old_c.z);
                let mut forget = |q: ChunkPos| {
                    if p.loaded.remove(&q) {
                        let f = world.remove_viewer(q, slot, tick)
                            .map_or_else(|| world::encode_forget_frame(q, th), |s| s.forget_frame(q, th));
                        p.out.push(f);
                    }
                };
                if dcx != 0 {
                    let ux = c.x - dcx * (r + 2);
                    for uz in (old_c.z - (r + 1))..=(old_c.z + (r + 1)) { forget(ChunkPos::new(ux, uz)); }
                }
                if dcz != 0 {
                    let uz = c.z - dcz * (r + 2);
                    for ux in (old_c.x - (r + 1))..=(old_c.x + (r + 1)) { forget(ChunkPos::new(ux, uz)); }
                }
                if !p.queue.is_empty() {
                    p.queue.retain(|q| (q.x - c.x).abs() <= r && (q.z - c.z).abs() <= r);
                }
                batch.clear();
                if dcx != 0 {
                    let dx = dcx * r;
                    for dz in -r..=r { batch.push(ChunkPos::new(dx, dz)); }
                }
                if dcz != 0 {
                    let dz = dcz * r;
                    let skip_x = if dcx != 0 { Some(dcx * r) } else { None };
                    for dx in -r..=r {
                        if Some(dx) != skip_x { batch.push(ChunkPos::new(dx, dz)); }
                    }
                }
                batch.sort_by_key(|q| (q.x * q.x + q.z * q.z, q.x, q.z));
                for d in batch.drain(..) {
                    let q = ChunkPos::new(c.x + d.x, c.z + d.z);
                    if !p.loaded.contains(&q) { p.queue.push_back(q); }
                }
            } else {
                p.loaded.retain(|&q| {
                    if (q.x - c.x).abs() > r + 1 || (q.z - c.z).abs() > r + 1 {
                        let f = world.remove_viewer(q, slot, tick)
                            .map_or_else(|| world::encode_forget_frame(q, th), |s| s.forget_frame(q, th));
                        p.out.push(f);
                        false
                    } else {
                        true
                    }
                });
                p.queue.clear();
                for &(dx, dz) in world::spiral_offsets(r).iter() {
                    let q = ChunkPos::new(c.x + dx, c.z + dz);
                    if !p.loaded.contains(&q) { p.queue.push_back(q); }
                }
            }
            p.stream_prev = Some((c, r));
        }
        if p.queue.is_empty() { return; }
        let n = if p.unacked < p.max_unacked {
            p.quota = (p.quota + p.desired).min(p.desired.max(1.0));
            p.quota.floor() as usize
        } else {
            0
        };
        batch.clear();
        skipped.clear();
        let mut requested = 0usize;
        while batch.len() < n {
            let Some(q) = p.queue.pop_front() else { break };
            if p.loaded.contains(&q) { continue; }
            if world.is_ready_for_stream(q) {
                batch.push(q);
            } else {
                if requested < STREAM_LOOKAHEAD && (allow_generate || world.chunks.contains_key(&q)) {
                    world.prepare_chunk_for_stream(q);
                    requested += 1;
                }
                skipped.push(q);
                if skipped.len() >= STREAM_SCAN_LIMIT { break; }
            }
        }
        let skipped_len = skipped.len();
        for q in skipped.drain(..).rev() { p.queue.push_front(q); }
        if requested < STREAM_LOOKAHEAD && skipped_len < STREAM_SCAN_LIMIT && (n > 0 || ((tick + slot as u64) & 3) == 0) {
            for &q in p.queue.iter().skip(skipped_len).take(STREAM_SCAN_LIMIT - skipped_len) {
                if p.loaded.contains(&q) || world.is_ready_for_stream(q) { continue; }
                if !allow_generate && !world.chunks.contains_key(&q) { continue; }
                world.prepare_chunk_for_stream(q);
                requested += 1;
                if requested >= STREAM_LOOKAHEAD { break; }
            }
        }
        if batch.is_empty() { return; }
        p.out.push(chunk_batch_start_frame());
        let count = batch.len();
        for q in batch.drain(..) {
            if let Some(f) = world.chunk_frame(q) {
                p.out.push(f);
                if p.loaded.insert(q) { world.add_viewer(q, slot); }
            }
        }
        p.out.push(chunk_batch_finished_frame(count));
        p.quota -= count as f32;
        p.unacked += 1;
    }

    #[inline]
    pub fn world_by_key(&self, key: &str) -> Option<&World> { rine_world::DimensionId::from_key(key).map(|d| self.dim_world(d)).or_else(|| self.custom_worlds.get(key)) }
    #[inline]
    pub fn world_by_key_mut(&mut self, key: &str) -> Option<&mut World> { match rine_world::DimensionId::from_key(key) { Some(d) => Some(self.dim_world_mut(d)), None => self.custom_worlds.get_mut(key) } }
    #[inline]
    pub fn dim_world(&self, dim: rine_world::DimensionId) -> &World {
        match dim {
            rine_world::DimensionId::Overworld => &self.world,
            rine_world::DimensionId::Nether => &self.extra_worlds[0],
            rine_world::DimensionId::End => &self.extra_worlds[1],
        }
    }

    #[inline]
    pub fn dim_world_mut(&mut self, dim: rine_world::DimensionId) -> &mut World {
        match dim {
            rine_world::DimensionId::Overworld => &mut self.world,
            rine_world::DimensionId::Nether => &mut self.extra_worlds[0],
            rine_world::DimensionId::End => &mut self.extra_worlds[1],
        }
    }

    pub fn player(&mut self, slot: usize) -> Option<&mut Player> {
        self.players.get_mut(slot).and_then(|p| p.as_mut())
    }

    pub fn find_player(&self, name: &str) -> Option<usize> {
        self.players.iter().flatten().find(|p| p.name.eq_ignore_ascii_case(name)).map(|p| p.slot)
    }

    /// Send a frame to every viewer of chunk `c` in `dim` except `skip`.
    pub fn send_chunk_viewers_except_dim(&mut self, dim: rine_world::DimensionId, c: ChunkPos, f: &Bytes, skip: Option<usize>) {
        let w = match dim {
            rine_world::DimensionId::Overworld => &self.world,
            rine_world::DimensionId::Nether => &self.extra_worlds[0],
            rine_world::DimensionId::End => &self.extra_worlds[1],
        };
        if let Some(s) = w.chunks.get(&c) {
            for &v in &s.viewers {
                if Some(v) == skip {
                    continue;
                }
                if let Some(Some(p)) = self.players.get_mut(v) {
                    p.out.push(f.clone());
                }
            }
        }
    }

    /// Send a frame to every player in `dim` that has chunk `c` loaded.
    pub fn send_chunk_viewers_dim(&mut self, dim: rine_world::DimensionId, c: ChunkPos, f: &Bytes) {
        self.send_chunk_viewers_except_dim(dim, c, f, None);
    }

    /// Send a frame to every player that has chunk `c` loaded.
    pub fn send_chunk_viewers(&mut self, c: ChunkPos, f: &Bytes) {
        self.send_chunk_viewers_dim(rine_world::DimensionId::Overworld, c, f);
    }

    /// Broadcasts a system message, respecting each player's `ClientInfo.chat_mode`
    /// (`acceptsSystemMessages(false)`) and `chat_colors`.
    pub fn broadcast_msg(&mut self, t: &Text) {
        self.broadcast_text(t, false);
    }

    fn broadcast_text(&mut self, t: &Text, chat_only: bool) {
        let mut colored: Option<Bytes> = None;
        let mut plain: Option<Bytes> = None;
        for p in self.players.iter_mut().flatten() {
            if chat_only && !p.accepts_chat() || !chat_only && !p.accepts_system(false) {
                continue;
            }
            let f = if p.info.chat_colors {
                colored.get_or_insert_with(|| out::frame(out::system_chat(t, false))).clone()
            } else {
                plain
                    .get_or_insert_with(|| out::frame(out::system_chat(&player::strip_chat_colors(t), false)))
                    .clone()
            };
            p.out.push(f);
        }
    }
}

use dimension::{
    cached_chunk_center, chunk_batch_finished_frame, chunk_batch_start_frame, game_event_chunks_frame, join_message,
};

impl Game {
    /// Copies block-entity & live container data from `pos` onto `stack` in `dim`.
    pub fn add_block_data_to_item_in(&self, dim: rine_world::DimensionId, pos: rine_protocol::BlockPos, state: u16, stack: &mut crate::stack::Stack) {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let ch = self.dim_world(dim).chunks.get(&cp).map(|s| s.chunk.as_ref());
        let live = containers::block_items_in(dim, pos);
        let timers = containers::furnace_timers_in(dim, pos);
        blockent::add_block_data_to_item(ch, pos, state, live, timers, stack);
    }

    /// Applies item data components (`block_state`, `block_entity_data`, `container`,
    /// `custom_name`, `lock`, `sign_text_*`, `waxed`) onto a freshly placed block in `dim`.
    /// Returns `true` when sign text/waxed was populated (skip blank sign editor).
    pub fn apply_item_to_placed_block_in(&mut self, dim: rine_world::DimensionId, slot: usize, target: rine_protocol::BlockPos, state: u16, stack: &crate::stack::Stack) -> bool {
        if stack.patch.is_none() {
            return false;
        }
        let is_op = self.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| self.op_level_of(&p.name) >= 2);
        let cp = ChunkPos::new(target.x >> 4, target.z >> 4);
        let applied = {
            let ch = self.dim_world_mut(dim).chunks.get_mut(&cp).map(|s| s.chunk.as_mut());
            blockent::apply_item_to_placed_block(ch, target, state, stack, is_op)
        };
        if applied.new_state != state {
            self.dim_world_mut(dim).set_block(target, applied.new_state);
        }
        if let Some((bl, bt, ck, ct)) = applied.furnace_timers {
            containers::set_furnace_timers_in(dim, target, applied.new_state, bl, bt, ck, ct);
        }
        if let Some(items) = applied.live_items {
            containers::set_block_items_in(self, dim, target, items);
        }
        if let Some(pkt) = applied.be_packet {
            let framed = out::frame(pkt);
            self.send_chunk_viewers_dim(dim, cp, &framed);
        }
        applied.skip_sign_editor
    }

    /// Spawns an entity from a spawn egg in `dim`, checking peaceful difficulty and allocating an entity id.
    pub fn spawn_from_egg_in(&mut self, dim: rine_world::DimensionId, ty: u16, pos: [f64; 3], stack: &crate::stack::Stack, is_op: bool, baby: bool) -> Option<i32> {
        let peaceful = cmd::commands::world::difficulty(self) == 0;
        let eid = self.alloc_eid();
        let inhabited = self.dim_world(dim).chunks.get(&rine_world::ChunkPos::of_block(pos[0].floor() as i32, pos[2].floor() as i32)).map_or(0, |s| s.chunk.inhabited_time);
        entity_data::spawn_from_egg_with_inhabited_in(&mut self.entities, &mut self.ent_meta, eid, self.tick, inhabited, peaceful, dim, ty, pos, stack, is_op, baby)
    }

    fn consume_one_slot(&mut self, slot: usize, inv_slot: usize) {
        let Some(p) = self.player(slot) else { return };
        if p.gamemode == 1 {
            return;
        }
        let s = &mut p.inv.slots[inv_slot];
        s.count -= 1;
        if s.count <= 0 {
            *s = crate::stack::Stack::EMPTY;
        }
        let sid = p.inv.state_id;
        let it = p.inv.slots[inv_slot].clone();
        p.send(out::container_slot(0, sid, inv_slot as i16, &it));
        track::equipment_changed(self, slot);
    }

    /// Vanilla `SpawnEggItem.useOn`: right-click on a block or mob spawner.
    pub fn spawn_egg_use_on(&mut self, slot: usize, inv_slot: usize, pos: rine_protocol::BlockPos, face: u8, stack: &crate::stack::Stack) -> bool {
        let Some(ty) = entity_data::spawn_egg_entity_type(stack) else { return false };
        let Some((gm, dim, is_op)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.gamemode, p.dim, self.op_level_of(&p.name) >= 2)) else { return true };
        if gm == 2 || gm == 3 { return true; }
        let clicked = self.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        let b = &rine_data::get().blocks;
        if b.block_of(clicked).name == "minecraft:spawner" {
            let Some(ent_info) = rine_data::get().entities.get(ty as u32) else { return true };
            let ent_id = format!("minecraft:{}", ent_info.name);
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            let pkt = self.dim_world_mut(dim).chunks.get_mut(&cp).and_then(|s| blockent::set_spawner_entity(&mut s.chunk, pos, clicked, ent_id, stack, is_op));
            if let Some(pkt) = pkt {
                let framed = out::frame(pkt);
                self.send_chunk_viewers_dim(dim, cp, &framed);
                self.consume_one_slot(slot, inv_slot);
            }
            return true;
        }

        let spawn_pos = if b.has(clicked, rine_data::blocks::flag::NO_COLLISION) { pos } else { pos.relative(face) };
        let moved_up = spawn_pos != pos && face == 1;
        let y_off = if !moved_up || b.has(clicked, rine_data::blocks::flag::NO_COLLISION) {
            0.0
        } else {
            let name = b.block_of(clicked).name.as_str();
            let short = name.strip_prefix("minecraft:").unwrap_or(name);
            if short.ends_with("_fence") || short.ends_with("_wall") || short.ends_with("_fence_gate") {
                0.5
            } else if short.ends_with("_slab") && b.get_prop(clicked, "type") == Some("bottom") {
                -0.5
            } else if short.ends_with("_carpet") {
                -15.0 / 16.0
            } else if short == "snow" {
                let layers = b.get_prop(clicked, "layers").and_then(|v| v.parse::<i32>().ok()).unwrap_or(1);
                ((layers - 1).max(0) as f64) / 8.0 - 1.0
            } else {
                0.0
            }
        };
        let at = [spawn_pos.x as f64 + 0.5, spawn_pos.y as f64 + y_off, spawn_pos.z as f64 + 0.5];
        if self.spawn_from_egg_in(dim, ty, at, stack, is_op, false).is_some() {
            self.consume_one_slot(slot, inv_slot);
        }
        true
    }

    /// Vanilla `SpawnEggItem.use`: right-click in air aiming at a water or lava source.
    pub fn spawn_egg_use_air(&mut self, slot: usize, hand: i32) -> bool {
        let Some((inv_slot, stack, dim, eye, yaw, pitch, reach, is_op)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let inv_slot = if hand == 1 { 45 } else { 36 + p.held as usize };
            let reach = if p.gamemode == 1 { 5.0 } else { 4.5 };
            (inv_slot, p.inv.slots[inv_slot].clone(), p.dim, p.eye(), p.yaw, p.pitch, reach, self.op_level_of(&p.name) >= 2)
        }) else {
            return false;
        };
        let Some(ty) = entity_data::spawn_egg_entity_type(&stack) else { return false };
        let yr = (yaw as f64).to_radians();
        let pr = (pitch as f64).to_radians();
        let dir = [-yr.sin() * pr.cos(), -pr.sin(), yr.cos() * pr.cos()];
        let b = &rine_data::get().blocks;
        let mut prev = rine_protocol::BlockPos::new(eye[0].floor() as i32, eye[1].floor() as i32, eye[2].floor() as i32);
        let steps = (reach / 0.1) as i32;
        for i in 1..=steps {
            let d = i as f64 * 0.1;
            let bp = rine_protocol::BlockPos::new((eye[0] + dir[0] * d).floor() as i32, (eye[1] + dir[1] * d).floor() as i32, (eye[2] + dir[2] * d).floor() as i32);
            if bp == prev {
                continue;
            }
            prev = bp;
            if !self.dim_world(dim).is_loaded(bp.x, bp.z) {
                break;
            }
            let st = self.dim_world(dim).get_block(bp.x, bp.y, bp.z);
            if b.is_air(st) {
                continue;
            }
            let is_liquid = b.has(st, rine_data::blocks::flag::WATER) || b.has(st, rine_data::blocks::flag::LAVA);
            if is_liquid && b.get_prop(st, "level") == Some("0") {
                let at = [bp.x as f64 + 0.5, bp.y as f64, bp.z as f64 + 0.5];
                if self.spawn_from_egg_in(dim, ty, at, &stack, is_op, false).is_some() {
                    self.consume_one_slot(slot, inv_slot);
                    return true;
                }
            }
            break;
        }
        false
    }

    /// Replaces or adds a filled container item (water bottle, honey bottle, milk bucket, stew).
    pub fn give_or_drop_slot(&mut self, slot: usize, inv_slot: usize, item: crate::stack::Stack) {
        let mut overflow = crate::stack::Stack::EMPTY;
        if let Some(p) = self.player(slot) {
            if p.gamemode == 1 {
                if !p.inv.slots.iter().any(|s| s.same_kind(&item)) { let _ = p.inv.add(item); }
            } else if p.inv.slots[inv_slot].count <= 1 {
                p.inv.slots[inv_slot] = item;
            } else {
                p.inv.slots[inv_slot].count -= 1;
                if p.inv.add(item.clone()) > 0 { overflow = item; }
            }
            let pkt = p.inventory_packet();
            p.send(pkt);
        }
        if !overflow.is_empty() { entity::drop_from_player(self, slot, overflow, false); }
        track::equipment_changed(self, slot);
        self.check_inventory_advancements(slot);
    }

    fn spawn_placed_entity_in(&mut self, dim: rine_world::DimensionId, ty: u16, at: [f64; 3], yaw: f32, spawn_data: i32) -> i32 {
        let id = self.alloc_eid();
        let mut e = entity::Ent::new(id, uuid::Uuid::new_v4(), ty, entity_data::other_kind(ty), at, [0.0; 3]);
        e.dim = dim;
        e.rot = [yaw, 0.0];
        e.spawn_data = spawn_data;
        e.sent_pos = at;
        self.entities.spawn(e);
        self.ent_meta.entry(id).or_default();
        id
    }

    /// Vanilla block-targeted item uses: pumpkin carving, beehives, growing plants, fireworks,
    /// ender eyes on portal frames, armor stands, end crystals, minecarts, and hanging entities.
    #[allow(clippy::too_many_arguments)]
    pub fn use_special_item_on(&mut self, slot: usize, inv_slot: usize, pos: rine_protocol::BlockPos, face: u8, cursor: (f32, f32, f32), stack: &crate::stack::Stack, sneaking: bool) -> bool {
        use crate::item_use::{self, ItemUseKind as Uk};
        let Some((dim, gm, yaw, eid)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.dim, p.gamemode, p.yaw, p.eid)) else { return false };
        if gm == 2 || gm == 3 { return false; }
        let ukind = item_use::kind(stack.item);
        let b = &rine_data::get().blocks;
        let clicked = self.dim_world(dim).get_block(pos.x, pos.y, pos.z);
        let bname = b.block_of(clicked).name.as_str();
        let seed = self.tick.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ (eid as u64);
        let center = [pos.x as f64 + 0.5, pos.y as f64 + 0.5, pos.z as f64 + 0.5];

        if !sneaking && ukind == Uk::Shears && bname == "minecraft:pumpkin" {
            let dir = if face <= 1 {
                ["north", "east", "south", "west"][(((yaw.rem_euclid(360.0) + 45.0) / 90.0).floor() as usize) & 3]
            } else {
                match face { 2 => "north", 3 => "south", 4 => "west", _ => "east" }
            };
            let (dx, dz) = match dir { "north" => (0.0, -1.0), "south" => (0.0, 1.0), "west" => (-1.0, 0.0), _ => (1.0, 0.0) };
            let carved = b.default_state("carved_pumpkin");
            self.dim_world_mut(dim).set_block(pos, b.with_prop(carved, "facing", dir).unwrap_or(carved));
            let at = [pos.x as f64 + 0.5 + dx * 0.65, pos.y as f64 + 0.1, pos.z as f64 + 0.5 + dz * 0.65];
            let vel = [0.05 * dx + entity::rand_f64(seed) * 0.02, 0.05, 0.05 * dz + entity::rand_f64(seed ^ 9) * 0.02];
            entity::spawn_item_in(self, dim, at, vel, crate::stack::Stack::new(item_use::pumpkin_seeds_id(), 4), 10);
            track::sound_near_dim(self, dim, "minecraft:block.pumpkin.carve", 4, center, 1.0, 1.0, None);
            durability::wear(self, slot, inv_slot, 1);
            return true;
        }
        if !sneaking && (bname == "minecraft:beehive" || bname == "minecraft:bee_nest") && b.get_prop(clicked, "honey_level") == Some("5") {
            if ukind == Uk::Shears {
                self.dim_world_mut(dim).set_block(pos, b.with_prop(clicked, "honey_level", "0").unwrap_or(clicked));
                entity::spawn_item_in(self, dim, center, [0.0, 0.1, 0.0], crate::stack::Stack::new(item_use::honeycomb_id(), 3), 10);
                track::sound_near_dim(self, dim, "minecraft:block.beehive.shear", 4, center, 1.0, 1.0, None);
                durability::wear(self, slot, inv_slot, 1);
                return true;
            }
            if ukind == Uk::GlassBottle {
                self.dim_world_mut(dim).set_block(pos, b.with_prop(clicked, "honey_level", "0").unwrap_or(clicked));
                self.give_or_drop_slot(slot, inv_slot, crate::stack::Stack::new(item_use::honey_bottle_id(), 1));
                track::sound_near_dim(self, dim, "minecraft:item.bottle.fill", 4, center, 1.0, 1.0, None);
                return true;
            }
        }
        if ukind == Uk::Shears && matches!(bname, "minecraft:kelp" | "minecraft:weeping_vines" | "minecraft:twisting_vines" | "minecraft:cave_vines") && b.get_prop(clicked, "age") != Some("25") {
            self.dim_world_mut(dim).set_block(pos, b.with_prop(clicked, "age", "25").unwrap_or(clicked));
            track::sound_near_dim(self, dim, "minecraft:block.growing_plant.crop", 4, center, 1.0, 1.0, None);
            durability::wear(self, slot, inv_slot, 1);
            return true;
        }
        if ukind == Uk::FireworkRocket {
            let (fx, fy, fz) = match face { 0 => (0.0, -1.0, 0.0), 1 => (0.0, 1.0, 0.0), 2 => (0.0, 0.0, -1.0), 3 => (0.0, 0.0, 1.0), 4 => (-1.0, 0.0, 0.0), _ => (1.0, 0.0, 0.0) };
            let at = [pos.x as f64 + cursor.0 as f64 + fx * 0.15, pos.y as f64 + cursor.1 as f64 + fy * 0.15, pos.z as f64 + cursor.2 as f64 + fz * 0.15];
            let fid = entity_data::spawn_firework_rocket(&mut self.entities, &mut self.next_eid, eid, at, item_use::firework_initial_vel(seed), stack, None, false, seed);
            if let Some(i) = self.entities.slot_of(fid) {
                self.entities.list[i].dim = dim;
            }
            track::sound_near_dim(self, dim, "minecraft:entity.firework_rocket.launch", 9, at, 3.0, 1.0, None);
            self.consume_one_slot(slot, inv_slot);
            return true;
        }
        if ukind == Uk::EnderEye && bname == "minecraft:end_portal_frame" {
            if b.get_prop(clicked, "eye") == Some("true") { return true; }
            self.dim_world_mut(dim).set_block(pos, b.with_prop(clicked, "eye", "true").unwrap_or(clicked));
            self.consume_one_slot(slot, inv_slot);
            let f = out::frame(out::level_event(1503, pos, 0));
            self.send_chunk_viewers_dim(dim, ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
            dimension::portal::try_activate_end_portal(self, dim, pos);
            return true;
        }
        match ukind {
            Uk::ArmorStand => {
                actions::place_armor_stand(self, slot, inv_slot, dim, clicked, pos, face, yaw, &stack);
                true
            }
            Uk::EndCrystal => {
                // `EndCrystalItem.useOn`: requires obsidian/bedrock, air above, no obstructing entities, sets `show_bottom = false`.
                if (bname == "minecraft:obsidian" || bname == "minecraft:bedrock") && b.is_air(self.dim_world(dim).get_block(pos.x, pos.y + 1, pos.z)) {
                    let bx = pos.x as f64;
                    let by = (pos.y + 1) as f64;
                    let bz = pos.z as f64;
                    let ent_blocks = self.entities.list.iter().any(|e| {
                        if e.removed || e.dim != dim {
                            return false;
                        }
                        let (w, h) = e.size();
                        let hw = w * 0.5;
                        e.pos[0] + hw > bx && e.pos[0] - hw < bx + 1.0
                            && e.pos[1] + h > by && e.pos[1] < by + 2.0
                            && e.pos[2] + hw > bz && e.pos[2] - hw < bz + 1.0
                    });
                    let player_blocks = self.players.iter().flatten().any(|p| {
                        !p.dead && p.dim == dim
                            && p.pos[0] + 0.3 > bx && p.pos[0] - 0.3 < bx + 1.0
                            && p.pos[1] + 1.8 > by && p.pos[1] < by + 2.0
                            && p.pos[2] + 0.3 > bz && p.pos[2] - 0.3 < bz + 1.0
                    });
                    if !ent_blocks && !player_blocks {
                        if let Some(ty) = rine_data::get().entities.id("end_crystal") {
                            let ceid = self.spawn_placed_entity_in(dim, ty as u16, [bx + 0.5, by, bz + 0.5], 0.0, 0);
                            if let Some(ci) = self.entities.slot_of(ceid) {
                                if let entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::EndCrystal { show_bottom, .. }) = &mut self.entities.list[ci].kind {
                                    *show_bottom = false;
                                }
                            }
                            self.consume_one_slot(slot, inv_slot);
                            if dim == rine_world::DimensionId::End {
                                dimension::dragon::try_respawn_dragon(self);
                            }
                        }
                    }
                }
                true
            }
            Uk::Minecart(mty) => {
                if bname.ends_with("rail") {
                    let y_off = if b.get_prop(clicked, "shape").unwrap_or("").starts_with("ascending_") { 0.5 } else { 0.0 };
                    self.spawn_placed_entity_in(dim, mty, [pos.x as f64 + 0.5, pos.y as f64 + 0.0625 + y_off, pos.z as f64 + 0.5], 0.0, 0);
                    self.consume_one_slot(slot, inv_slot);
                }
                true
            }
            Uk::Hanging(hty) => {
                let ent_name = rine_data::get().entities.get(hty as u32).map_or("", |e| e.name.as_str());
                if ent_name == "item_frame" || ent_name == "glow_item_frame" {
                    actions::place_item_frame(self, slot, inv_slot, dim, hty, ent_name, pos, face, stack);
                } else if ent_name == "painting" {
                    actions::place_painting(self, slot, inv_slot, dim, hty, pos, face, &stack);
                }
                true
            }
            _ => false,
        }
    }

    pub fn interact_entity(&mut self, slot: usize, eid: i32, hand: i32, location: [f64; 3]) {
        use crate::item_use::{self, ItemUseKind as Uk};
        let Some((inv_slot, stack, eye, creative, spectator, is_op, player_uuid)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let inv_slot = if hand == 1 { 45 } else { 36 + p.held as usize };
            (inv_slot, p.inv.slots[inv_slot].clone(), p.eye(), p.gamemode == 1, p.gamemode == 3, self.op_level_of(&p.name) >= 2, p.uuid)
        }) else { return };
        if spectator { return; }
        if let Some(pl) = self.plugins.as_ref() {
            let (pn, et) = (self.players.get(slot).and_then(|o| o.as_ref()).map_or("", |p| p.name.as_str()), self.entities.get(eid).and_then(|e| rine_data::get().entities.get(e.ty as u32)).map_or("unknown", |e| e.name.as_str()));
            if plugins::emit_player_interact_entity(Some(pl), pn, eid, et, if hand == 1 { "OFF_HAND" } else { "HAND" }) { return; }
        }
        let reach = if creative { 8.0 } else { 6.0 };
        if self.entities.get(eid).is_some_and(|e| matches!(e.kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ItemFrame(_)))) {
            actions::interact_item_frame(self, slot, inv_slot, eid, eye, reach, &stack); return;
        }
        if !matches!(item_use::kind(stack.item), Uk::NameTag) && self.entities.get(eid).is_some_and(|e| matches!(e.kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ArmorStand(_)))) {
            actions::interact_armor_stand(self, slot, inv_slot, eid, eye, reach, location, creative); return;
        }
        if actions::interact_vehicle(self, slot, inv_slot, eid, eye, reach, &stack) { return; }
        if let Some(i) = self.entities.slot_of(eid) {
            let is_cush = matches!(self.entities.list[i].kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::Cushion(_)));
            if is_cush || matches!(self.entities.list[i].kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::Interaction(_))) {
                let (tick, udim, upos) = (self.tick as i64, self.entities.list[i].dim, self.entities.list[i].pos);
                if let Some((act, snd)) = entity::ai::misc_ent::interact_utility_entity(&mut self.entities.list[i], player_uuid, tick) {
                    if let Some(s) = snd { track::sound_near_dim(self, udim, s, 7, upos, 1.0, 1.0, None); }
                    if is_cush && act {
                        if let Some(peid) = self.player(slot).map(|p| p.eid) {
                            let _ = entity::ai::effects::mount_entity(&mut self.entities, |id| id == peid, peid, eid);
                        }
                    }
                    return;
                }
            }
        }
        let Some((target_ty, pos, target_dim, target_alive, is_armor_stand)) = self.entities.get(eid).and_then(|e| {
            let m = e.mid();
            let d2 = (m[0] - eye[0]).powi(2) + (m[1] - eye[1]).powi(2) + (m[2] - eye[2]).powi(2);
            let alive = matches!(&e.kind, entity::Kind::Mob(mob) if !mob.dead && mob.health > 0.0);
            let stand = matches!(e.kind, entity::Kind::Utility(entity::ai::misc_ent::UtilityKind::ArmorStand(_)));
            (d2 <= reach * reach).then_some((e.ty, e.pos, e.dim, alive, stand))
        }) else { return };
        if let Some(ty) = entity_data::spawn_egg_entity_type(&stack) {
            if target_alive && target_ty == ty && self.spawn_from_egg_in(target_dim, ty, pos, &stack, is_op, true).is_some() { self.consume_one_slot(slot, inv_slot); }
            return;
        }
        if item_use::kind(stack.item) == Uk::NameTag && (target_alive || is_armor_stand) {
            let Some(cn) = stack.component_nbt(crate::components::ids().custom_name).cloned() else { return };
            let text = cmd::select::text_from_tag(&cn);
            let plain = text.plain_string();
            if let Some(i) = self.entities.slot_of(eid) {
                let meta = self.ent_meta.entry(eid).or_default();
                meta.custom_name = Some(text);
                if let entity::Kind::Mob(m) = &mut self.entities.list[i].kind { m.persistence_required = true; m.behavior.vindicator_set_johnny(plain == "Johnny"); }
                let pkt = out::frame(out::Meta::new(eid).opt_text(2, meta.custom_name.as_ref()).finish());
                self.entities.list[i].spawn_meta = Some(pkt.clone());
                track::send_to_trackers(self, eid, &pkt);
            }
            self.consume_one_slot(slot, inv_slot); return;
        }
        if !target_alive { return; }
        let ent_name = rine_data::get().entities.get(target_ty as u32).map_or("", |e| e.name.as_str());
        let outcome = self.entities.slot_of(eid).and_then(|i| match &mut self.entities.list[i].kind {
            entity::Kind::Mob(mob) => Some((entity::ai::interact_mob::interact_mob(mob, ent_name, player_uuid, &stack), mob.variant)),
            _ => None,
        });
        let Some((res, mob_variant)) = outcome else { return };
        if !res.handled { return; }
        if res.open_merchant { containers::open_merchant(self, slot, eid); return; }
        let (tracker_pkts, particle_pkt) = entity::ai::interact_mob::apply_interact_to_entities(&mut self.entities, &mut self.next_eid, &mut self.ent_meta, eid, target_dim, pos, &res);
        for pkt in tracker_pkts { track::send_to_trackers(self, eid, &pkt); }
        if let Some(pkt) = particle_pkt { track::send_near_dim(self, target_dim, pos, 32.0, None, &pkt); }
        if res.mount_mob {
            if let Some(peid) = self.player(slot).map(|p| p.eid) {
                if entity::ai::interact_mob::interact_mob_mount(&mut self.entities, peid, eid) {
                    self.check_started_riding_advancements(slot, target_ty);
                }
            }
        }
        if res.leash_toggle {
            if let Some(peid) = self.player(slot).map(|p| p.eid) {
                match entity::ai::interact_mob::apply_leash_interact(&mut self.entities, peid, player_uuid, eid) {
                    Some(true) => self.consume_one_slot(slot, inv_slot),
                    Some(false) => {
                        if let Some(lid) = rine_data::get().items.by_name("lead").map(|i| i.id) {
                            entity::spawn_item_in(self, target_dim, pos, [0.0, 0.2, 0.0], crate::stack::Stack::new(lid, 1), 10);
                        }
                    }
                    None => {}
                }
            }
        }
        if let Some(snd) = res.sound { track::sound_near_dim(self, target_dim, snd, 7, pos, 1.0, 1.0, None); }
        let given_bucket = res.give_item.as_ref().filter(|st| {
            rine_data::get().items.get(st.item).is_some_and(|i| i.name.ends_with("_bucket"))
        }).cloned();
        if let Some(give) = res.give_item { self.give_or_drop_slot(slot, inv_slot, give); }
        else if res.wear_amount > 0 { durability::wear(self, slot, inv_slot, res.wear_amount); }
        else if res.wear_tool { durability::wear(self, slot, inv_slot, 1); }
        else if res.consume_one { self.consume_one_slot(slot, inv_slot); }
        self.check_player_interacted_with_entity_advancements(slot, &stack, target_ty);
        if let Some(eq_stack) = &res.sheared_equipment {
            self.check_player_sheared_equipment_advancements(slot, eq_stack, target_ty);
        }
        if let Some(bstack) = &given_bucket {
            self.check_bucket_stack_advancements(slot, bstack);
        }
        if res.entity_event == Some(7) { self.check_tame_animal_advancements(slot, target_ty, mob_variant); }
    }
}

fn profile_mode() -> u8 {
    static M: std::sync::OnceLock<u8> = std::sync::OnceLock::new();
    *M.get_or_init(|| match std::env::var("RINE_PROFILE").ok().as_deref() { Some("summary" | "2") => 2, Some(_) => 1, None => 0 })
}
struct ProfWin { n: usize, tot: [f64; 20], lap: [f64; 8], pump_n: u32, pump_ms: f64 }
thread_local! { static PROF: std::cell::RefCell<ProfWin> = const { std::cell::RefCell::new(ProfWin { n: 0, tot: [0.0; 20], lap: [0.0; 8], pump_n: 0, pump_ms: 0.0 }) }; }
fn record_profile_pump(ms: f64) { PROF.with(|c| { let mut w = c.borrow_mut(); w.pump_n += 1; w.pump_ms += ms; }); }
fn record_profile_tick(g: &Game, total: f64, lap: [f64; 8]) {
    PROF.with(|c| {
        let mut w = c.borrow_mut(); let i = w.n; w.tot[i] = total; w.n = i + 1; for k in 0..8 { w.lap[k] += lap[k]; }
        if w.n >= 20 { let mut s = w.tot; s.sort_by(|a, b| a.total_cmp(b)); let avg = s.iter().sum::<f64>() / 20.0; let l = w.lap.map(|v| v / 20.0); eprintln!("PROF_1S tick={} pl={} ent={} chk={} tps={:.2} avg={avg:.2} p50={:.2} p90={:.2} p99={:.2} max={:.2} | in={:.2} ent={:.2} cnt={:.2} stm={:.2} trk={:.2} fld={:.2} stl={:.2} fls={:.2} | pmp_n={} pmp_ms={:.2}", g.tick, g.shared.online.load(std::sync::atomic::Ordering::Relaxed), g.entities.list.len(), g.world.chunks.len(), g.tps, s[10], s[18], s[19], s[19], l[0], l[1], l[2], l[3], l[4], l[5], l[6], l[7], w.pump_n, w.pump_ms); *w = ProfWin { n: 0, tot: [0.0; 20], lap: [0.0; 8], pump_n: 0, pump_ms: 0.0 }; }
    });
}
