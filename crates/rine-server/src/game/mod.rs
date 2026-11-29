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
    /// Server default game mode (`/defaultgamemode`).
    pub default_gamemode: u8,
    /// Console lines from stdin.
    pub console_rx: Option<crossbeam_channel::Receiver<String>>,
    /// Block behaviour state (random ticks).
    pub blocks: blocks::State,
    pub world_seed: i64,
    pub(crate) rcon_buf: String,
    net: Option<crate::net::NetHandles>,
    center_cache: Option<(ChunkPos, i32, Bytes)>,
    stream_batch: Vec<ChunkPos>,
    stream_skipped: Vec<ChunkPos>,
}

impl Game {
    pub fn new(
        shared: Arc<Shared>,
        new_rx: crossbeam_channel::Receiver<NewPlayer>,
        wake_rx: crossbeam_channel::Receiver<()>,
        running: Arc<std::sync::atomic::AtomicBool>,
    ) -> Self {
        let cfg = &shared.config;
        let level_meta = rine_world::level::LevelMeta::load(&cfg.world_dir);
        let world_seed = level_meta.as_ref().and_then(|m| m.seed).unwrap_or(cfg.seed);
        let world = World::new(world_seed, &cfg.world_dir, cfg.vanilla_vegetation);
        let (sx, sy, sz) = level_meta.as_ref().and_then(|m| m.spawn).unwrap_or_else(|| world.find_spawn());
        let day_time = level_meta.as_ref().and_then(|m| m.day_time).unwrap_or(1000);
        let regs = &rine_data::get().registries;
        let dim_type_id = regs.synced("minecraft:dimension_type").id("minecraft:overworld").unwrap_or(0);
        let clock_ids = regs.synced("minecraft:world_clock").id("minecraft:overworld").into_iter().collect();
        let mut ops: Vec<String> = cfg.ops.clone();
        if let Ok(t) = std::fs::read_to_string(OPS_FILE) {
            for l in t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
                if !ops.iter().any(|o| o.eq_ignore_ascii_case(l)) {
                    ops.push(l.to_string());
                }
            }
        }
        let rules = cmd::rules::GameRules::load(&cfg.world_dir);
        let default_gamemode = match cfg.gamemode.as_str() {
            "creative" => 1,
            "adventure" => 2,
            "spectator" => 3,
            _ => 0,
        };
        Self {
            ops,
            shared,
            world,
            players: Vec::new(),
            by_eid: AHashMap::new(),
            next_eid: 1,
            tick: 0,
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
            default_gamemode,
            console_rx: None,
            blocks: Default::default(),
            world_seed,
            rcon_buf: String::new(),
            net: None,
            center_cache: None,
            stream_batch: Vec::new(),
            stream_skipped: Vec::new(),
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
        let (mut logins, mut rcons, mut profiles) = (Vec::new(), Vec::new(), Vec::new());
        if let Some(net) = &self.net {
            while let Some(req) = net.try_recv_login() { logins.push(req); }
            while let Some(req) = net.try_recv_rcon() { rcons.push(req); }
            while let Some(rep) = net.try_recv_profile() { profiles.push(rep); }
        }
        for req in logins {
            let ip_str = req.ip.to_string();
            let mut deny = cmd::commands::players::check_login(self, &req.name, req.uuid, &ip_str);
            if deny.is_none()
                && self.players.iter().flatten().count() >= self.shared.config.max_players as usize
                && !cmd::commands::players::bypasses_player_limit(req.uuid)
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
            let (target_slot, msg) = cmd::commands::misc::fetch::format_profile_reply(rep);
            if let Some(slot) = target_slot {
                if let Some(p) = self.player(slot) { p.msg(&msg); }
            } else {
                tracing::info!("{}", cmd::render_plain(&msg));
            }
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

    pub fn save_ops(&self) {
        let mut t = String::from("# operators, one nickname per line\n");
        for o in &self.ops {
            t.push_str(o);
            t.push('\n');
        }
        if let Err(e) = std::fs::write(OPS_FILE, t) {
            tracing::warn!("cannot write {OPS_FILE}: {e}");
        }
    }

    pub fn alloc_eid(&mut self) -> i32 {
        let e = self.next_eid;
        self.next_eid += 1;
        e
    }

    pub fn run(mut self) {
        let pdir = self.shared.config.plugins_dir.clone();
        self.plugins = plugins::start(&pdir);
        let wdir = self.shared.config.world_dir.clone();
        cmd::commands::scoreboard::load(&mut self, &wdir);
        // pre-generate the spawn area so the first join is instant
        let sc = ChunkPos::of_block(self.spawn[0] as i32, self.spawn[2] as i32);
        for dx in -6..=6 {
            for dz in -6..=6 {
                self.world.request(ChunkPos::new(sc.x + dx, sc.z + dz));
            }
        }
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
                self.tps = ((window.len() - 1) as f64 / span).min(20.0);
            }
            cmd::commands::world::record_tick_time(&mut self, took.as_secs_f64() * 1000.0);
            next += cmd::commands::world::tick_interval(&self);
            let now = Instant::now();
            if now - next > Duration::from_secs(2) {
                next = now; // don't try to catch up after a long stall
            }
            self.wait_until(next);
        }
        tracing::info!("saving world...");
        for p in self.players.iter_mut().flatten() {
            let pk = out::disconnect(&Text::plain("Сервер остановлен"));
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
        self.save_all_advancements(true);
        crate::playerdata::flush();
        let loaded_chunks: Vec<ChunkPos> = self.world.chunks.keys().copied().collect();
        for (cp, tags) in entity_data::snapshot_chunk_entities(&self.entities, &self.ent_meta, loaded_chunks) {
            self.world.queue_entity_save(cp, tags);
        }
        self.world.save_all_blocking();
        cmd::commands::scoreboard::save(&self, &self.shared.config.world_dir.clone());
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
        self.tick += 1;
        // `/tick freeze`: world simulation pauses, players keep ticking
        let runs = cmd::commands::world::tick_should_run(self);

        // 0. plugin actions from the previous tick
        plugins::tick(self);

        // 1. world: finished chunk loads
        let loaded = self.world.collect_loaded(self.tick);
        for &cp in &loaded {
            blockinv::chunk_loaded(self, cp);
        }
        self.world.apply_loaded_entities(&mut self.entities, &mut self.next_eid, &mut self.ent_meta);

        // 2. login admission, RCON, profile replies, and joins
        self.process_net_requests();
        let mut joining = Vec::new();
        while let Ok(np) = self.new_rx.try_recv() {
            joining.push(np);
        }
        if joining.len() == 1 {
            if let Some(np) = joining.pop() {
                self.join(np);
            }
        } else if joining.len() >= 2 {
            self.join_batch(joining);
        }

        // 3. inbound packets
        for slot in 0..self.players.len() {
            handle::process_inbound(self, slot);
        }
        mark(0, &mut t);

        // 3b. data pack functions (`ServerFunctionManager.tick`), then the
        // level's scheduled functions (`ServerLevel.tickTime`)
        if runs {
            cmd::commands::function::tick_functions(self);
            cmd::commands::world::tick(self);
            cmd::commands::function::tick_schedule(self);
            cmd::cmdblock::tick(self);
        }
        cmd::commands::effect::tick(self);

        // 4. entities (items, TNT, falling blocks) + explosions
        if runs {
            entity::tick(self);
        }
        mark(1, &mut t);

        super::game::containers::tick(self, runs);
        super::game::blocks::signs::tick(self);
        super::game::survival::tick(self);
        interact::dig_tick(self);
        mark(2, &mut t);

        // 5. chunk streaming
        for slot in 0..self.players.len() {
            self.stream(slot);
        }
        mark(3, &mut t);

        // 6. movement + entity tracking
        track::tick(self);
        // players on dripleaf heads (`BigDripleafBlock.entityInside`)
        blocks::dripleaf::players_tilt(self);
        mark(4, &mut t);

        // 7. scheduled block ticks (redstone), fluid ticks, random ticks, then block events,
        // pressure plates and block entity tickers (pistons), then block
        // changes this tick + acks. All of it stops under /tick freeze.
        if runs {
            redstone::tick_scheduled(self);
            fluids::tick(self);
            blocks::random::tick(self);
            redstone::tick_late(self);
        }

        mark(5, &mut t);
        self.settle_outputs();
        mark(6, &mut t);

        // 8. periodic
        if self.tick % 20 == 0 {
            self.second();
        }
        if self.tick % (20 * 60 * 5) == 0 {
            let loaded_chunks: Vec<ChunkPos> = self.world.chunks.keys().copied().collect();
            for (cp, tags) in entity_data::snapshot_chunk_entities(&self.entities, &self.ent_meta, loaded_chunks) {
                self.world.queue_entity_save(cp, tags);
            }
            self.world.save_all();
            cmd::commands::scoreboard::save(&self, &self.shared.config.world_dir.clone());
        }

        // 9. disconnects + flush
        self.flush_players(true);
        mark(7, &mut t);
        let total = t0.elapsed().as_secs_f64() * 1000.0;
        if total > 30.0 && std::env::var_os("RINE_PROFILE").is_some() {
            eprintln!("PROFILE tick {} total {total:.1} inbound {:.1} entity {:.1} containers {:.1} stream {:.1} track {:.1} fluids {:.1} settle {:.1} flush {:.1}", self.tick, lap[0], lap[1], lap[2], lap[3], lap[4], lap[5], lap[6], lap[7]);
        }
    }

    /// Wait until `deadline`, handling inbound packets as they arrive. The
    /// wait is a blocking receive on the wake channel, so nothing spins; a
    /// packet is handled within microseconds instead of at the next tick.
    fn wait_until(&mut self, deadline: Instant) {
        loop {
            let now = Instant::now();
            if now >= deadline || !self.running.load(std::sync::atomic::Ordering::Relaxed) {
                return;
            }
            match self.wake_rx.recv_timeout(deadline - now) {
                Ok(()) => {
                    let t = Instant::now();
                    self.pump();
                    let ms = t.elapsed().as_secs_f64() * 1000.0;
                    if ms > 10.0 && std::env::var_os("RINE_PROFILE").is_some() {
                        eprintln!("PROFILE pump tick {} took {ms:.1}", self.tick);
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

    /// Between-tick work: handle queued inbound packets, then settle the
    /// results right away (neighbor updates, block changes, acks, new entity
    /// spawns) and flush. The tick end runs the same steps, so the order
    /// (block updates before acks) is the same either way.
    fn pump(&mut self) {
        self.process_net_requests();
        for slot in 0..self.players.len() {
            handle::process_inbound(self, slot);
        }
        if let Some(rx) = self.console_rx.clone() {
            while let Ok(line) = rx.try_recv() {
                cmd::console_command(self, &line);
            }
        }
        track::spawn_fresh(self);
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
            if !bc.is_empty() {
                p.out.extend(bc.iter().cloned());
            }
            if let Some(reason) = p.kick.take() {
                let pk = out::disconnect(&Text::plain(reason));
                p.send(pk);
                p.flush();
                let _ = p.outbound.send(crate::net::Out::Close);
                gone.push(p.slot);
                continue;
            }
            p.flush();
            if p.outbound.is_closed() || !p.alive.load(std::sync::atomic::Ordering::Relaxed) {
                gone.push(p.slot);
            }
        }
        for slot in gone {
            self.leave(slot);
        }
    }

    fn second(&mut self) {
        let time = out::frame(out::set_time(self.tick as i64, self.day_time, &self.clock_ids, 1.0));
        let ka_id = self.tick as i64;
        // Vanilla `ServerCommonPacketListenerImpl.LATENCY_CHECK_INTERVAL = 15000ms` (300 ticks).
        let ka_frame = if self.tick % 300 == 0 { Some(out::frame(out::keep_alive(ka_id))) } else { None };
        let idle_mins = cmd::commands::players::idle_timeout_minutes(self.shared.config.player_idle_timeout);
        let idle_limit = (idle_mins > 0).then(|| Duration::from_secs(idle_mins as u64 * 60));
        let mut to_kick: Vec<(usize, Text)> = Vec::new();
        for p in self.players.iter_mut().flatten() {
            p.out.push(time.clone());
            if let Some(f) = &ka_frame {
                if p.ka_sent.is_some() {
                    to_kick.push((p.slot, Text::key("disconnect.timeout")));
                    continue;
                }
                p.ka_id = ka_id;
                p.ka_sent = Some(Instant::now());
                p.out.push(f.clone());
            }
            if p.last_ka_reply.elapsed() > Duration::from_secs(30) {
                to_kick.push((p.slot, Text::key("disconnect.timeout")));
            } else if let Some(limit) = idle_limit {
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
        if self.tick % (20 * 60 * 5) == 0 {
            playerdata::save_all(self, false);
            self.save_all_advancements(false);
        }
        if self.tick % 100 == 0 {
            let lat: Vec<(uuid::Uuid, i32)> = self.players.iter().flatten().map(|p| (p.uuid, p.ping_ms)).collect();
            if !lat.is_empty() {
                let f = out::frame(out::info_latency(&lat));
                let footer = Text::plain(format!("TPS {:.1}  MSPT {:.2}  игроков {}", self.tps, self.mspt, lat.len())).color("gray");
                let tl = out::frame(out::tab_list(&Text::plain("Rine").color("gold").bold(), &footer));
                self.broadcast.push(f);
                self.broadcast.push(tl);
            }
        }
        // unload chunks nobody watches
        let spawn = ChunkPos::of_block(self.spawn[0] as i32, self.spawn[2] as i32);
        let forced = &self.cs.world.forced;
        let unloaded = self.world.unload_idle(self.tick, |p| ((p.x - spawn.x).abs() <= 4 && (p.z - spawn.z).abs() <= 4) || forced.contains(&p.pack()));
        if !unloaded.is_empty() {
            for (cp, tags) in entity_data::unload_chunk_entities(&mut self.entities, &self.ent_meta, &unloaded) {
                self.world.queue_entity_save(cp, tags);
            }
        }
    }

    fn join(&mut self, mut np: NewPlayer) {
        // `PlayerList.canPlayerLogin`: bans and whitelist
        if let Some(reason) = cmd::commands::players::check_login(self, &np.name, np.uuid, &np.addr.ip().to_string()) {
            tracing::info!("Disconnecting {} ({}): {}", np.name, np.addr, cmd::render_plain(&reason));
            let _ = np.outbound.send(crate::net::Out::Batch(vec![out::frame(out::disconnect(&reason))]));
            let _ = np.outbound.send(crate::net::Out::Close);
            return;
        }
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
        let seed = self.world_seed;
        let online_mode = self.shared.config.online_mode;
        let gm = self.default_gamemode;
        // Disk read already ran on a blocking worker in `net::handle`; only check pending async saves here.
        let saved = crate::playerdata::read_pending(np.uuid).or_else(|| np.saved.take());
        let gm = saved.as_ref().map_or(gm, |d| d.gamemode);
        let mut p = Player::new(np, slot, eid, self.spawn, gm, view_dist);
        if let Some(d) = &saved {
            playerdata::apply(&mut p, d);
        }
        p.joined_tick = self.tick;
        tracing::info!("{} joined ({}), eid {}", p.name, p.uuid, eid);

        // --- join sequence (docs/spec/02 section 10)
        let dim = self.dim_type_id;
        let login = rine_protocol::frame::packet(rine_protocol::ids::play::C_LOGIN, |b| {
            use rine_protocol::Writer;
            b.w_i32(eid);
            b.w_bool(false);
            b.w_varint(1);
            b.w_str("minecraft:overworld");
            b.w_varint(max_players);
            b.w_varint(p.view);
            b.w_varint(sim_dist);
            b.w_bool(false);
            b.w_bool(true);
            b.w_bool(false);
            b.w_varint(dim as i32);
            b.w_str("minecraft:overworld");
            b.w_i64(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15u64 as i64));
            b.w_varint(gm as i32);
            b.w_varint(0);
            b.w_bool(false);
            b.w_bool(false);
            b.w_bool(false);
            b.w_varint(0);
            b.w_varint(63);
            b.w_bool(online_mode);
            b.w_bool(false);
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

        p.send(out::set_time(self.tick as i64, self.day_time, &self.clock_ids, 1.0));
        p.send_frame(cmd::commands::world::default_spawn_frame(self));

        p.send_frame(game_event_chunks_frame());
        p.send_frame(cmd::commands::world::ticking_state_frame(self));

        p.send_frame(ticking_step_zero_frame());
        let view = p.view;
        p.send(rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_CHUNK_CACHE_RADIUS, |b| {
            use rine_protocol::Writer;
            b.w_varint(view);
        }));
        p.send(rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_SIMULATION_DISTANCE, |b| {
            use rine_protocol::Writer;
            b.w_varint(sim_dist);
        }));
        let c = p.chunk();
        p.center = c;
        p.send(out::chunk_center(c.x, c.z));
        if gm == 0 && saved.is_none() {
            let starter = [("minecraft:stone_pickaxe", 1), ("minecraft:torch", 32), ("minecraft:bread", 8)];
            for (n, c) in starter {
                if let Some(id) = items::id(n) {
                    p.inv.add(crate::stack::Stack::new(id, c));
                }
            }
        }
        let inv = p.inventory_packet();
        p.send(inv);
        p.send(out::set_health(p.health, p.food, p.saturation));
        p.op = self.is_op(&p.name);
        let level = self.op_level_of(&p.name);
        p.send(out::entity_event(eid, 24 + level as i8));
        let tree = self.cmds.packet(level);
        p.out.push(tree);
        p.out.push(crate::stonecutter::update_recipes_frame());

        // tab list: everyone to the newcomer, newcomer to everyone
        let mut entries = Vec::with_capacity(self.players.len() + 1);
        for o in self.players.iter().flatten() {
            entries.push(out::InfoEntry { uuid: o.uuid, name: &o.name, props: &o.props, gamemode: o.gamemode as i32, ping: o.ping_ms });
        }
        entries.push(out::InfoEntry { uuid: p.uuid, name: &p.name, props: &p.props, gamemode: gm as i32, ping: 0 });
        let all = out::info_add(&entries);
        drop(entries);
        p.send(all);
        let me = out::frame(out::info_add(&[out::InfoEntry { uuid: p.uuid, name: &p.name, props: &p.props, gamemode: gm as i32, ping: 0 }]));
        let joined = out::frame(out::system_chat(&Text::tr("multiplayer.player.joined", vec![Text::plain(p.name.clone()).insertion(p.name.clone())]).color("yellow"), false));
        for o in self.players.iter_mut().flatten() {
            o.out.push(me.clone());
            o.out.push(joined.clone());
        }
        p.send_frame(welcome_frame());
        plugins::post(self, rine_plugin::Event::Join { name: p.name.clone(), uuid: p.uuid.to_string() });
        if let Some(d) = &saved {
            survival::set_exhaustion(slot, eid, d.exhaustion);
            let xp_pkt = cmd::commands::experience::restore(eid, d.xp_level, d.xp_progress, d.xp_total);
            p.send(xp_pkt);
        }
        self.by_eid.insert(eid, slot);
        self.players[slot] = Some(p);
        self.sync_player_snapshot();
        sleep::update_status(self);
        cmd::commands::world::on_join(self, slot);
        track::equipment_changed(self, slot);
        if let Some(d) = &saved {
            for e in &d.effects {
                cmd::commands::effect::add_effect(
                    self,
                    eid,
                    cmd::commands::effect::Effect::new(e.id.clone(), e.duration, e.amplifier, e.ambient, e.show_particles, e.show_icon),
                );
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
        let seed = self.world_seed;
        let hashed_seed = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15u64 as i64);
        let online_mode = self.shared.config.online_mode;
        let default_gm = self.default_gamemode;
        let dim = self.dim_type_id;
        let spawn = self.spawn;
        let spawn_chunk = ChunkPos::of_block(spawn[0].floor() as i32, spawn[2].floor() as i32);

        let f_diff = cmd::commands::world::difficulty_frame(self);
        let f_time = out::frame(out::set_time(self.tick as i64, self.day_time, &self.clock_ids, 1.0));
        let f_spawn = cmd::commands::world::default_spawn_frame(self);
        let f_ge = game_event_chunks_frame();
        let f_tick_state = cmd::commands::world::ticking_state_frame(self);
        let f_tick_step = ticking_step_zero_frame();
        let f_sim = rine_protocol::frame::encode_packet(rine_protocol::ids::play::C_SET_SIMULATION_DISTANCE, th, |b| {
            use rine_protocol::Writer;
            b.w_varint(sim_dist);
        })
        .0;
        let f_welcome = welcome_frame();
        let f_center_spawn = cached_chunk_center(&mut self.center_cache, spawn_chunk, th);
        let f_held0 = out::frame(out::set_held_slot(0));
        let f_health_default = out::frame(out::set_health(20.0, 20, 5.0));
        let f_tp_default = out::frame(out::player_position(1, spawn[0], spawn[1], spawn[2], 0.0, 0.0));
        let f_view_default = rine_protocol::frame::encode_packet(rine_protocol::ids::play::C_SET_CHUNK_CACHE_RADIUS, th, |b| {
            use rine_protocol::Writer;
            b.w_varint(view_dist);
        })
        .0;
        let mut f_abilities_default: Option<(u8, Bytes)> = None;
        let mut f_starter_inv: Option<Bytes> = None;

        let prev_slots: Vec<usize> = self.players.iter().enumerate().filter_map(|(i, p)| p.as_ref().map(|_| i)).collect();
        let mut accepted: Vec<(usize, i32, Option<crate::playerdata::PlayerData>)> = Vec::with_capacity(batch.len());
        let mut joined_frames: Vec<Bytes> = Vec::with_capacity(batch.len());
        let mut slot_cursor = 0usize;

        for mut np in batch {
            if let Some(reason) = cmd::commands::players::check_login(self, &np.name, np.uuid, &np.addr.ip().to_string()) {
                tracing::info!("Disconnecting {} ({}): {}", np.name, np.addr, cmd::render_plain(&reason));
                let _ = np.outbound.send(crate::net::Out::Batch(vec![out::frame(out::disconnect(&reason))]));
                let _ = np.outbound.send(crate::net::Out::Close);
                continue;
            }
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
            let gm = saved.as_ref().map_or(default_gm, |d| d.gamemode);
            let mut p = Player::new(np, slot, eid, spawn, gm, view_dist);
            if let Some(d) = &saved {
                playerdata::apply(&mut p, d);
            }
            p.joined_tick = self.tick;
            tracing::info!("{} joined ({}), eid {}", p.name, p.uuid, eid);

            let p_view = p.view;
            let login = rine_protocol::frame::encode_packet(rine_protocol::ids::play::C_LOGIN, th, |b| {
                use rine_protocol::Writer;
                b.w_i32(eid);
                b.w_bool(false);
                b.w_varint(1);
                b.w_str("minecraft:overworld");
                b.w_varint(max_players);
                b.w_varint(p_view);
                b.w_varint(sim_dist);
                b.w_bool(false);
                b.w_bool(true);
                b.w_bool(false);
                b.w_varint(dim as i32);
                b.w_str("minecraft:overworld");
                b.w_i64(hashed_seed);
                b.w_varint(gm as i32);
                b.w_varint(0);
                b.w_bool(false);
                b.w_bool(false);
                b.w_bool(false);
                b.w_varint(0);
                b.w_varint(63);
                b.w_bool(online_mode);
                b.w_bool(false);
            })
            .0;
            p.send_frame(login);
            if let Some(net) = &self.net {
                p.send_frame(net.server_data_frame().clone());
            }
            p.send_frame(f_diff.clone());
            if saved.is_none() && !p.flying {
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
            if p_view == view_dist {
                p.send_frame(f_view_default.clone());
            } else {
                p.send(rine_protocol::frame::packet(rine_protocol::ids::play::C_SET_CHUNK_CACHE_RADIUS, |b| {
                    use rine_protocol::Writer;
                    b.w_varint(p_view);
                }));
            }
            p.send_frame(f_sim.clone());

            let c = p.chunk();
            p.center = c;
            if c == spawn_chunk {
                p.send_frame(f_center_spawn.clone());
            } else {
                let cf = cached_chunk_center(&mut self.center_cache, c, th);
                p.send_frame(cf);
            }

            if gm == 0 && saved.is_none() {
                let starter = [("minecraft:stone_pickaxe", 1), ("minecraft:torch", 32), ("minecraft:bread", 8)];
                for (n, cnt) in starter {
                    if let Some(id) = items::id(n) {
                        p.inv.add(crate::stack::Stack::new(id, cnt));
                    }
                }
                let inv_f = match &f_starter_inv {
                    Some(f) => {
                        p.inv.state_id = p.inv.state_id.wrapping_add(1) & 0x7FFF;
                        f.clone()
                    }
                    None => {
                        let f = out::frame(p.inventory_packet());
                        f_starter_inv = Some(f.clone());
                        f
                    }
                };
                p.send_frame(inv_f);
                p.send_frame(f_health_default.clone());
            } else {
                let inv = p.inventory_packet();
                p.send(inv);
                p.send(out::set_health(p.health, p.food, p.saturation));
            }

            p.op = self.is_op(&p.name);
            let level = self.op_level_of(&p.name);
            p.send(out::entity_event(eid, 24 + level as i8));
            let tree = self.cmds.packet(level);
            p.out.push(tree);
            p.out.push(crate::stonecutter::update_recipes_frame());

            joined_frames.push(out::frame(out::system_chat(
                &Text::tr("multiplayer.player.joined", vec![Text::plain(p.name.clone()).insertion(p.name.clone())]).color("yellow"),
                false,
            )));
            if let Some(d) = &saved {
                let xp_pkt = cmd::commands::experience::restore(eid, d.xp_level, d.xp_progress, d.xp_total);
                p.send(xp_pkt);
            }
            accepted.push((slot, eid, saved));
            self.by_eid.insert(eid, slot);
            self.players[slot] = Some(p);
        }

        if accepted.is_empty() {
            return;
        }

        let entries_all: Vec<out::InfoEntry> = prev_slots
            .iter()
            .chain(accepted.iter().map(|(s, _, _)| s))
            .filter_map(|&s| {
                self.players[s].as_ref().map(|o| out::InfoEntry {
                    uuid: o.uuid,
                    name: &o.name,
                    props: &o.props,
                    gamemode: o.gamemode as i32,
                    ping: o.ping_ms,
                })
            })
            .collect();
        let all_info = out::frame(out::info_add(&entries_all));
        drop(entries_all);

        let entries_new: Vec<out::InfoEntry> = accepted
            .iter()
            .filter_map(|(s, _, _)| {
                self.players[*s].as_ref().map(|o| out::InfoEntry {
                    uuid: o.uuid,
                    name: &o.name,
                    props: &o.props,
                    gamemode: o.gamemode as i32,
                    ping: 0,
                })
            })
            .collect();
        let newcomers_info = out::frame(out::info_add(&entries_new));
        drop(entries_new);

        for &pslot in &prev_slots {
            if let Some(o) = self.players[pslot].as_mut() {
                o.out.push(newcomers_info.clone());
                o.out.extend(joined_frames.iter().cloned());
            }
        }
        for (idx, (slot, _, _)) in accepted.iter().enumerate() {
            if let Some(p) = self.players[*slot].as_mut() {
                p.out.push(all_info.clone());
                p.out.push(f_welcome.clone());
                if idx + 1 < joined_frames.len() {
                    p.out.extend(joined_frames[idx + 1..].iter().cloned());
                }
            }
        }

        self.sync_player_snapshot();
        sleep::update_status(self);
        for (slot, eid, saved) in accepted {
            if let Some(p) = self.players[slot].as_ref() {
                plugins::post(self, rine_plugin::Event::Join { name: p.name.clone(), uuid: p.uuid.to_string() });
            }
            if let Some(d) = &saved {
                survival::set_exhaustion(slot, eid, d.exhaustion);
            }
            cmd::commands::world::on_join(self, slot);
            track::equipment_changed(self, slot);
            if let Some(d) = &saved {
                for e in &d.effects {
                    cmd::commands::effect::add_effect(
                        self,
                        eid,
                        cmd::commands::effect::Effect::new(e.id.clone(), e.duration, e.amplifier, e.ambient, e.show_particles, e.show_icon),
                    );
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
        let Some(mut p) = self.players.get_mut(slot).and_then(|p| p.take()) else { return };
        let xp = cmd::commands::experience::snapshot(p.eid);
        let fx = self.cs.effect.active_effects(p.eid);
        playerdata::save_player(&self.shared.config.world_dir, &p, survival::exhaustion_of(slot, p.eid), xp, fx, false);
        crate::advancements::save_for(&self.shared.config.world_dir, p.uuid, &mut p.advancements, false, true);
        tracing::info!("{} left", p.name);
        plugins::post(self, rine_plugin::Event::Quit { name: p.name.clone() });
        self.by_eid.remove(&p.eid);
        cmd::commands::effect::on_quit(self, p.eid);
        for c in &p.loaded {
            self.world.remove_viewer(*c, slot, self.tick);
        }
        let rm = out::frame(out::info_remove(&[p.uuid]));
        let despawn = out::frame(out::remove_entities(&[p.eid]));
        let left = out::frame(out::system_chat(&Text::tr("multiplayer.player.left", vec![Text::plain(p.name.clone()).insertion(p.name.clone())]).color("yellow"), false));
        for o in self.players.iter_mut().flatten() {
            o.out.push(rm.clone());
            if o.tracked.remove(&p.eid) {
                o.out.push(despawn.clone());
            }
            o.out.push(left.clone());
        }
        self.sync_player_snapshot();
        sleep::update_status(self);
    }

    /// Per-player chunk streaming with vanilla's batch/ack flow control.
    fn stream(&mut self, slot: usize) {
        let tick = self.tick;
        let (world, players, center_cache, batch, skipped) = (
            &mut self.world,
            &mut self.players,
            &mut self.center_cache,
            &mut self.stream_batch,
            &mut self.stream_skipped,
        );
        let Some(p) = players.get_mut(slot).and_then(|p| p.as_mut()) else { return };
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
            let inc_ok = matches!(p.stream_prev, Some((old_c, old_r)) if old_r == r && old_c != c && (c.x - old_c.x).abs() <= 1 && (c.z - old_c.z).abs() <= 1 && !p.loaded.is_empty() && p.queue.is_empty());
            if let (true, Some((old_c, _))) = (inc_ok, p.stream_prev) {
                let dcx = c.x - old_c.x;
                let dcz = c.z - old_c.z;
                if dcx != 0 {
                    let ux = c.x - dcx * (r + 2);
                    for uz in (old_c.z - (r + 1))..=(old_c.z + (r + 1)) {
                        let q = ChunkPos::new(ux, uz);
                        if p.loaded.remove(&q) {
                            let frame = world
                                .remove_viewer(q, slot, tick)
                                .map_or_else(|| world::encode_forget_frame(q, th), |s| s.forget_frame(q, th));
                            p.out.push(frame);
                        }
                    }
                }
                if dcz != 0 {
                    let uz = c.z - dcz * (r + 2);
                    for ux in (old_c.x - (r + 1))..=(old_c.x + (r + 1)) {
                        let q = ChunkPos::new(ux, uz);
                        if p.loaded.remove(&q) {
                            let frame = world
                                .remove_viewer(q, slot, tick)
                                .map_or_else(|| world::encode_forget_frame(q, th), |s| s.forget_frame(q, th));
                            p.out.push(frame);
                        }
                    }
                }
                batch.clear();
                if dcx != 0 {
                    let dx = dcx * r;
                    for dz in -r..=r {
                        batch.push(ChunkPos::new(dx, dz));
                    }
                }
                if dcz != 0 {
                    let dz = dcz * r;
                    let skip_x = if dcx != 0 { Some(dcx * r) } else { None };
                    for dx in -r..=r {
                        if Some(dx) == skip_x {
                            continue;
                        }
                        batch.push(ChunkPos::new(dx, dz));
                    }
                }
                batch.sort_by_key(|q| (q.x * q.x + q.z * q.z, q.x, q.z));
                for d in batch.drain(..) {
                    let q = ChunkPos::new(c.x + d.x, c.z + d.z);
                    if !p.loaded.contains(&q) {
                        p.queue.push_back(q);
                        if !world.chunks.contains_key(&q) {
                            world.request(q);
                        }
                    }
                }
            } else {
                // forget chunks out of range in-place
                p.loaded.retain(|&q| {
                    if (q.x - c.x).abs() > r + 1 || (q.z - c.z).abs() > r + 1 {
                        let frame = world
                            .remove_viewer(q, slot, tick)
                            .map_or_else(|| world::encode_forget_frame(q, th), |s| s.forget_frame(q, th));
                        p.out.push(frame);
                        false
                    } else {
                        true
                    }
                });
                p.queue.clear();
                for &(dx, dz) in spiral_offsets(r).iter() {
                    let q = ChunkPos::new(c.x + dx, c.z + dz);
                    if !p.loaded.contains(&q) {
                        p.queue.push_back(q);
                        if !world.chunks.contains_key(&q) {
                            world.request(q);
                        }
                    }
                }
            }
            p.stream_prev = Some((c, r));
        }
        if p.queue.is_empty() || p.unacked >= p.max_unacked {
            return;
        }
        p.quota = (p.quota + p.desired).min(p.desired.max(1.0));
        let n = p.quota.floor() as usize;
        if n == 0 {
            return;
        }
        batch.clear();
        skipped.clear();
        while batch.len() < n {
            let Some(q) = p.queue.pop_front() else { break };
            if p.loaded.contains(&q) {
                continue;
            }
            if world.chunks.contains_key(&q) {
                batch.push(q);
            } else {
                if !world.is_pending(&q) {
                    world.request(q);
                }
                skipped.push(q);
                if skipped.len() > 64 {
                    break;
                }
            }
        }
        for q in skipped.drain(..).rev() {
            p.queue.push_front(q);
        }
        if batch.is_empty() {
            return;
        }
        p.out.push(chunk_batch_start_frame());
        let count = batch.len();
        for q in batch.drain(..) {
            if let Some(f) = world.chunk_frame(q) {
                p.out.push(f);
                if p.loaded.insert(q) {
                    world.add_viewer(q, slot);
                }
            }
        }
        p.out.push(chunk_batch_finished_frame(count));
        p.quota -= count as f32;
        p.unacked += 1;
        // entities in newly loaded chunks become visible through tracking
    }

    pub fn player(&mut self, slot: usize) -> Option<&mut Player> {
        self.players.get_mut(slot).and_then(|p| p.as_mut())
    }

    pub fn find_player(&self, name: &str) -> Option<usize> {
        self.players.iter().flatten().find(|p| p.name.eq_ignore_ascii_case(name)).map(|p| p.slot)
    }

    /// Send a frame to every viewer of chunk `c` except `skip`.
    pub fn send_chunk_viewers_except(&mut self, c: ChunkPos, f: &Bytes, skip: Option<usize>) {
        if let Some(s) = self.world.chunks.get(&c) {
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

    /// Send a frame to every player that has chunk `c` loaded.
    pub fn send_chunk_viewers(&mut self, c: ChunkPos, f: &Bytes) {
        if let Some(s) = self.world.chunks.get(&c) {
            for &v in &s.viewers {
                if let Some(Some(p)) = self.players.get_mut(v) {
                    p.out.push(f.clone());
                }
            }
        }
    }

    pub fn broadcast_msg(&mut self, t: &Text) {
        self.broadcast.push(out::frame(out::system_chat(t, false)));
    }
}

fn cached_chunk_center(cache: &mut Option<(ChunkPos, i32, Bytes)>, c: ChunkPos, th: i32) -> Bytes {
    if let Some((cc, cth, f)) = cache {
        if *cc == c && *cth == th {
            return f.clone();
        }
    }
    let f = rine_protocol::frame::encode_packet(rine_protocol::ids::play::C_SET_CHUNK_CACHE_CENTER, th, |b| {
        use rine_protocol::Writer;
        b.w_varint(c.x);
        b.w_varint(c.z);
    })
    .0;
    *cache = Some((c, th, f.clone()));
    f
}

fn spiral_offsets(r: i32) -> std::borrow::Cow<'static, [(i32, i32)]> {
    const MAX_CACHED_R: usize = 32;
    static TABLE: std::sync::OnceLock<Vec<Vec<(i32, i32)>>> = std::sync::OnceLock::new();
    let make = |rad: i32| -> Vec<(i32, i32)> {
        let side = (rad * 2 + 1) as usize;
        let mut v = Vec::with_capacity(side * side);
        for dx in -rad..=rad {
            for dz in -rad..=rad {
                v.push((dx, dz));
            }
        }
        v.sort_by_key(|&(dx, dz)| (dx * dx + dz * dz, dx, dz));
        v
    };
    if r >= 0 && (r as usize) <= MAX_CACHED_R {
        let tbl = TABLE.get_or_init(|| (0..=MAX_CACHED_R).map(|rad| make(rad as i32)).collect());
        std::borrow::Cow::Borrowed(&tbl[r as usize])
    } else {
        std::borrow::Cow::Owned(make(r.max(0)))
    }
}

fn chunk_batch_start_frame() -> Bytes {
    static CACHE: std::sync::OnceLock<[Bytes; 2]> = std::sync::OnceLock::new();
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

fn chunk_batch_finished_frame(count: usize) -> Bytes {
    const MAX_CACHED: usize = 64;
    static CACHE: std::sync::OnceLock<[Vec<Bytes>; 2]> = std::sync::OnceLock::new();
    let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    if count <= MAX_CACHED && (th < 0 || th >= 16) {
        let pair = CACHE.get_or_init(|| {
            let build = |mode_th: i32| -> Vec<Bytes> {
                (0..=MAX_CACHED)
                    .map(|n| {
                        let p = rine_protocol::frame::packet(rine_protocol::ids::play::C_CHUNK_BATCH_FINISHED, |b| {
                            use rine_protocol::Writer;
                            b.w_varint(n as i32);
                        });
                        rine_protocol::frame::encode_frame(&p, mode_th).0
                    })
                    .collect()
            };
            [build(-1), build(256)]
        });
        let idx = usize::from(th >= 0);
        return pair[idx][count].clone();
    }
    out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_CHUNK_BATCH_FINISHED, |b| {
        use rine_protocol::Writer;
        b.w_varint(count as i32);
    }))
}

fn game_event_chunks_frame() -> Bytes {
    static CACHE: std::sync::OnceLock<[Bytes; 2]> = std::sync::OnceLock::new();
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

fn ticking_step_zero_frame() -> Bytes {
    static CACHE: std::sync::OnceLock<[Bytes; 2]> = std::sync::OnceLock::new();
    let th = out::THRESHOLD.load(std::sync::atomic::Ordering::Relaxed);
    if th < 0 || th >= 16 {
        let pair = CACHE.get_or_init(|| {
            let p = rine_protocol::frame::packet(rine_protocol::ids::play::C_TICKING_STEP, |b| {
                use rine_protocol::Writer;
                b.w_varint(0);
            });
            [rine_protocol::frame::encode_frame(&p, -1).0, rine_protocol::frame::encode_frame(&p, 256).0]
        });
        return pair[usize::from(th >= 0)].clone();
    }
    out::frame(rine_protocol::frame::packet(rine_protocol::ids::play::C_TICKING_STEP, |b| {
        use rine_protocol::Writer;
        b.w_varint(0);
    }))
}

fn welcome_frame() -> Bytes {
    static CACHE: std::sync::OnceLock<[Bytes; 2]> = std::sync::OnceLock::new();
    let make = || {
        let welcome = Text::plain("Добро пожаловать на ")
            .color("gray")
            .push(Text::plain("Rine").color("gold").bold())
            .push(Text::plain(". /help для списка команд").color("gray"));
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

impl Game {
    /// Copies block-entity & live container data from `pos` onto `stack`.
    pub fn add_block_data_to_item(&self, pos: rine_protocol::BlockPos, state: u16, stack: &mut crate::stack::Stack) {
        let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
        let ch = self.world.chunks.get(&cp).map(|s| s.chunk.as_ref());
        let live = containers::block_items(pos);
        let timers = containers::furnace_timers(pos);
        blockent::add_block_data_to_item(ch, pos, state, live, timers, stack);
    }

    /// Applies item data components (`block_state`, `block_entity_data`, `container`,
    /// `custom_name`, `lock`, `sign_text_*`, `waxed`) onto a freshly placed block.
    /// Returns `true` when sign text/waxed was populated (skip blank sign editor).
    pub fn apply_item_to_placed_block(&mut self, slot: usize, target: rine_protocol::BlockPos, state: u16, stack: &crate::stack::Stack) -> bool {
        if stack.patch.is_none() {
            return false;
        }
        let is_op = self.players.get(slot).and_then(|o| o.as_ref()).is_some_and(|p| self.op_level_of(&p.name) >= 2);
        let cp = ChunkPos::new(target.x >> 4, target.z >> 4);
        let applied = {
            let ch = self.world.chunks.get_mut(&cp).map(|s| s.chunk.as_mut());
            blockent::apply_item_to_placed_block(ch, target, state, stack, is_op)
        };
        if applied.new_state != state {
            self.world.set_block(target, applied.new_state);
        }
        if let Some((bl, bt, ck, ct)) = applied.furnace_timers {
            containers::set_furnace_timers(target, applied.new_state, bl, bt, ck, ct);
        }
        if let Some(items) = applied.live_items {
            containers::set_block_items(self, target, items);
        }
        if let Some(pkt) = applied.be_packet {
            let framed = out::frame(pkt);
            self.send_chunk_viewers(cp, &framed);
        }
        applied.skip_sign_editor
    }

    /// Spawns an entity from a spawn egg, checking peaceful difficulty and allocating an entity id.
    pub fn spawn_from_egg(&mut self, ty: u16, pos: [f64; 3], stack: &crate::stack::Stack, is_op: bool, baby: bool) -> Option<i32> {
        let peaceful = cmd::commands::world::difficulty(self) == 0;
        let eid = self.alloc_eid();
        entity_data::spawn_from_egg(&mut self.entities, &mut self.ent_meta, eid, self.tick, peaceful, ty, pos, stack, is_op, baby)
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
        let Some((gm, is_op)) = self
            .players
            .get(slot)
            .and_then(|o| o.as_ref())
            .map(|p| (p.gamemode, self.op_level_of(&p.name) >= 2))
        else {
            return true;
        };
        if gm == 2 || gm == 3 {
            return true;
        }
        let clicked = self.world.get_block(pos.x, pos.y, pos.z);
        let b = &rine_data::get().blocks;
        if b.block_of(clicked).name == "minecraft:spawner" {
            let Some(ent_info) = rine_data::get().entities.get(ty as u32) else { return true };
            let ent_id = format!("minecraft:{}", ent_info.name);
            let cp = ChunkPos::new(pos.x >> 4, pos.z >> 4);
            let pkt = self
                .world
                .chunks
                .get_mut(&cp)
                .and_then(|s| blockent::set_spawner_entity(&mut s.chunk, pos, clicked, ent_id, stack, is_op));
            if let Some(pkt) = pkt {
                let framed = out::frame(pkt);
                self.send_chunk_viewers(cp, &framed);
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
        if self.spawn_from_egg(ty, at, stack, is_op, false).is_some() {
            self.consume_one_slot(slot, inv_slot);
        }
        true
    }

    /// Vanilla `SpawnEggItem.use`: right-click in air aiming at a water or lava source.
    pub fn spawn_egg_use_air(&mut self, slot: usize, hand: i32) -> bool {
        let Some((inv_slot, stack, eye, yaw, pitch, reach, is_op)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let inv_slot = if hand == 1 { 45 } else { 36 + p.held as usize };
            let reach = if p.gamemode == 1 { 5.0 } else { 4.5 };
            (inv_slot, p.inv.slots[inv_slot].clone(), p.eye(), p.yaw, p.pitch, reach, self.op_level_of(&p.name) >= 2)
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
            if !self.world.is_loaded(bp.x, bp.z) {
                break;
            }
            let st = self.world.get_block(bp.x, bp.y, bp.z);
            if b.is_air(st) {
                continue;
            }
            let is_liquid = b.has(st, rine_data::blocks::flag::WATER) || b.has(st, rine_data::blocks::flag::LAVA);
            if is_liquid && b.get_prop(st, "level") == Some("0") {
                let at = [bp.x as f64 + 0.5, bp.y as f64, bp.z as f64 + 0.5];
                if self.spawn_from_egg(ty, at, &stack, is_op, false).is_some() {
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

    fn spawn_placed_entity(&mut self, ty: u16, at: [f64; 3], yaw: f32, spawn_data: i32) -> i32 {
        let id = self.alloc_eid();
        let mut e = entity::Ent::new(id, uuid::Uuid::new_v4(), ty, entity_data::other_kind(ty), at, [0.0; 3]);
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
        let Some((gm, yaw, eid)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.gamemode, p.yaw, p.eid)) else { return false };
        if gm == 2 || gm == 3 { return false; }
        let ukind = item_use::kind(stack.item);
        let b = &rine_data::get().blocks;
        let clicked = self.world.get_block(pos.x, pos.y, pos.z);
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
            self.world.set_block(pos, b.with_prop(carved, "facing", dir).unwrap_or(carved));
            let at = [pos.x as f64 + 0.5 + dx * 0.65, pos.y as f64 + 0.1, pos.z as f64 + 0.5 + dz * 0.65];
            let vel = [0.05 * dx + entity::rand_f64(seed) * 0.02, 0.05, 0.05 * dz + entity::rand_f64(seed ^ 9) * 0.02];
            entity::spawn_item(self, at, vel, crate::stack::Stack::new(item_use::pumpkin_seeds_id(), 4), 10);
            track::sound_near(self, "minecraft:block.pumpkin.carve", 4, center, 1.0, 1.0, None);
            durability::wear(self, slot, inv_slot, 1);
            return true;
        }
        if !sneaking && (bname == "minecraft:beehive" || bname == "minecraft:bee_nest") && b.get_prop(clicked, "honey_level") == Some("5") {
            if ukind == Uk::Shears {
                self.world.set_block(pos, b.with_prop(clicked, "honey_level", "0").unwrap_or(clicked));
                entity::spawn_item(self, center, [0.0, 0.1, 0.0], crate::stack::Stack::new(item_use::honeycomb_id(), 3), 10);
                track::sound_near(self, "minecraft:block.beehive.shear", 4, center, 1.0, 1.0, None);
                durability::wear(self, slot, inv_slot, 1);
                return true;
            }
            if ukind == Uk::GlassBottle {
                self.world.set_block(pos, b.with_prop(clicked, "honey_level", "0").unwrap_or(clicked));
                self.give_or_drop_slot(slot, inv_slot, crate::stack::Stack::new(item_use::honey_bottle_id(), 1));
                track::sound_near(self, "minecraft:item.bottle.fill", 4, center, 1.0, 1.0, None);
                return true;
            }
        }
        if ukind == Uk::Shears && matches!(bname, "minecraft:kelp" | "minecraft:weeping_vines" | "minecraft:twisting_vines" | "minecraft:cave_vines") && b.get_prop(clicked, "age") != Some("25") {
            self.world.set_block(pos, b.with_prop(clicked, "age", "25").unwrap_or(clicked));
            track::sound_near(self, "minecraft:block.growing_plant.crop", 4, center, 1.0, 1.0, None);
            durability::wear(self, slot, inv_slot, 1);
            return true;
        }
        if ukind == Uk::FireworkRocket {
            let (fx, fy, fz) = match face { 0 => (0.0, -1.0, 0.0), 1 => (0.0, 1.0, 0.0), 2 => (0.0, 0.0, -1.0), 3 => (0.0, 0.0, 1.0), 4 => (-1.0, 0.0, 0.0), _ => (1.0, 0.0, 0.0) };
            let at = [pos.x as f64 + cursor.0 as f64 + fx * 0.15, pos.y as f64 + cursor.1 as f64 + fy * 0.15, pos.z as f64 + cursor.2 as f64 + fz * 0.15];
            entity_data::spawn_firework_rocket(&mut self.entities, &mut self.next_eid, eid, at, item_use::firework_initial_vel(seed), stack, None, false, seed);
            track::sound_near(self, "minecraft:entity.firework_rocket.launch", 9, at, 3.0, 1.0, None);
            self.consume_one_slot(slot, inv_slot);
            return true;
        }
        if ukind == Uk::EnderEye && bname == "minecraft:end_portal_frame" {
            if b.get_prop(clicked, "eye") == Some("true") { return true; }
            self.world.set_block(pos, b.with_prop(clicked, "eye", "true").unwrap_or(clicked));
            self.consume_one_slot(slot, inv_slot);
            let f = out::frame(out::level_event(1503, pos, 0));
            self.send_chunk_viewers(ChunkPos::new(pos.x >> 4, pos.z >> 4), &f);
            if let Some(nw) = item_use::match_end_portal_ring(pos, |bp| self.world.get_block(bp.x, bp.y, bp.z)) {
                let portal = b.default_state("end_portal");
                for dx in 0..3 { for dz in 0..3 { self.world.set_block(nw.offset(dx, 0, dz), portal); } }
                let gpkt = out::frame(out::level_event_global(1038, nw.offset(1, 0, 1), 0));
                for p in self.players.iter_mut().flatten() { p.out.push(gpkt.clone()); }
            }
            return true;
        }
        match ukind {
            Uk::ArmorStand => {
                if face == 0 { return true; }
                let t = if b.has(clicked, rine_data::blocks::flag::REPLACEABLE) && !b.is_air(clicked) { pos } else { pos.relative(face) };
                let ok = |s| b.is_air(s) || b.has(s, rine_data::blocks::flag::REPLACEABLE);
                if ok(self.world.get_block(t.x, t.y, t.z)) && ok(self.world.get_block(t.x, t.y + 1, t.z)) {
                    if let Some(ty) = rine_data::get().entities.id("armor_stand") {
                        let at = [t.x as f64 + 0.5, t.y as f64, t.z as f64 + 0.5];
                        self.spawn_placed_entity(ty as u16, at, (((yaw - 180.0 + 22.5) / 45.0).floor() * 45.0).rem_euclid(360.0), 0);
                        track::sound_near(self, "minecraft:entity.armor_stand.place", 4, at, 0.75, 0.8, None);
                        self.consume_one_slot(slot, inv_slot);
                    }
                }
                true
            }
            Uk::EndCrystal => {
                if (bname == "minecraft:obsidian" || bname == "minecraft:bedrock") && b.is_air(self.world.get_block(pos.x, pos.y + 1, pos.z)) {
                    if let Some(ty) = rine_data::get().entities.id("end_crystal") {
                        self.spawn_placed_entity(ty as u16, [pos.x as f64 + 0.5, pos.y as f64 + 1.0, pos.z as f64 + 0.5], 0.0, 0);
                        self.consume_one_slot(slot, inv_slot);
                    }
                }
                true
            }
            Uk::Minecart(mty) => {
                if bname.ends_with("rail") {
                    let y_off = if b.get_prop(clicked, "shape").unwrap_or("").starts_with("ascending_") { 0.5 } else { 0.0 };
                    self.spawn_placed_entity(mty, [pos.x as f64 + 0.5, pos.y as f64 + 0.0625 + y_off, pos.z as f64 + 0.5], 0.0, 0);
                    self.consume_one_slot(slot, inv_slot);
                }
                true
            }
            Uk::Hanging(hty) => {
                let is_painting = rine_data::get().entities.get(hty as u32).is_some_and(|e| e.name == "painting");
                if !is_painting || face >= 2 {
                    let t = pos.relative(face);
                    let at = [t.x as f64 + 0.5, t.y as f64 + 0.5, t.z as f64 + 0.5];
                    self.spawn_placed_entity(hty, at, 0.0, face as i32);
                    track::sound_near(self, if is_painting { "minecraft:entity.painting.place" } else { "minecraft:entity.item_frame.place" }, 4, at, 1.0, 1.0, None);
                    self.consume_one_slot(slot, inv_slot);
                }
                true
            }
            _ => false,
        }
    }

    /// Vanilla `CarvedPumpkinBlock.trySpawnGolem` & `WitherSkullBlock.checkSpawn`.
    pub fn try_spawn_golem_at(&mut self, pos: rine_protocol::BlockPos, placed: u16) {
        use crate::item_use::GolemSpawn as Gs;
        let Some(m) = crate::item_use::match_golem_pattern(pos, placed, |bp| self.world.get_block(bp.x, bp.y, bp.z)) else { return };
        if matches!(m, Gs::Wither { .. }) && self.cs.world.difficulty == Some(0) { return; }
        let (ent_name, blocks, spawn_pos, chest, is_wither) = match m {
            Gs::SnowGolem { blocks, spawn_pos } => ("snow_golem", blocks, spawn_pos, None, false),
            Gs::IronGolem { blocks, spawn_pos } => ("iron_golem", blocks, spawn_pos, None, false),
            Gs::CopperGolem { blocks, spawn_pos, chest_pos, chest_state } => ("copper_golem", blocks, spawn_pos, Some((chest_pos, chest_state)), false),
            Gs::Wither { blocks, spawn_pos } => ("wither", blocks, spawn_pos, None, true),
        };
        for bp in blocks {
            let old = self.world.get_block(bp.x, bp.y, bp.z);
            self.world.set_block(bp, 0);
            let f = out::frame(out::level_event(2001, bp, old as i32));
            self.send_chunk_viewers(ChunkPos::new(bp.x >> 4, bp.z >> 4), &f);
        }
        if let Some((cp, cst)) = chest { self.world.set_block(cp, cst); }
        let Some(ty) = rine_data::get().entities.id(ent_name) else { return };
        let id = self.spawn_placed_entity(ty as u16, [spawn_pos.x as f64 + 0.5, spawn_pos.y as f64 + 0.05, spawn_pos.z as f64 + 0.5], 0.0, 0);
        if is_wither {
            if let Some(i) = self.entities.slot_of(id) {
                if let entity::Kind::Mob(ref mut mob) = self.entities.list[i].kind { mob.wither_invuln = 220; }
            }
            let gpkt = out::frame(out::level_event_global(1023, spawn_pos, 0));
            for p in self.players.iter_mut().flatten() { p.out.push(gpkt.clone()); }
        }
    }

    /// Vanilla `Mob.mobInteract` (`S_INTERACT`): spawn eggs, name tags, shears, milking, stew, creeper ignition.
    pub fn interact_entity(&mut self, slot: usize, eid: i32, hand: i32) {
        use crate::item_use::{self, ItemUseKind as Uk};
        let Some((inv_slot, stack, eye, creative, is_op)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| {
            let inv_slot = if hand == 1 { 45 } else { 36 + p.held as usize };
            (inv_slot, p.inv.slots[inv_slot].clone(), p.eye(), p.gamemode == 1, self.op_level_of(&p.name) >= 2)
        }) else { return };
        let reach = if creative { 8.0 } else { 6.0 };
        let Some((target_ty, pos)) = self.entities.get(eid).and_then(|e| {
            let m = e.mid();
            let d2 = (m[0] - eye[0]).powi(2) + (m[1] - eye[1]).powi(2) + (m[2] - eye[2]).powi(2);
            (d2 <= reach * reach).then_some((e.ty, e.pos))
        }) else { return };

        if let Some(ty) = entity_data::spawn_egg_entity_type(&stack) {
            if target_ty == ty && self.spawn_from_egg(ty, pos, &stack, is_op, true).is_some() {
                self.consume_one_slot(slot, inv_slot);
            }
            return;
        }
        let ent_name = rine_data::get().entities.get(target_ty as u32).map_or("", |e| e.name.as_str());
        match item_use::kind(stack.item) {
            Uk::NameTag => {
                let Some(cn) = stack.component_nbt(crate::components::ids().custom_name).cloned() else { return };
                let tag = rine_protocol::nbt::Tag::compound().with("CustomName", cn).with("PersistenceRequired", rine_protocol::nbt::Tag::Byte(1));
                let meta_pkt = self.entities.slot_of(eid).and_then(|i| {
                    let meta = self.ent_meta.entry(eid).or_default();
                    entity_data::load(&mut self.entities.list[i], meta, &tag);
                    self.entities.list[i].spawn_meta.clone()
                });
                if let Some(pkt) = meta_pkt { track::send_to_trackers(self, eid, &pkt); }
                self.consume_one_slot(slot, inv_slot);
            }
            Uk::Shears if ent_name == "sheep" => {
                let ok = self.entities.slot_of(eid).is_some_and(|i| match &mut self.entities.list[i].kind {
                    entity::Kind::Mob(m) if !m.sheared && m.baby_age >= 0 => { m.sheared = true; true }
                    _ => false,
                });
                if ok {
                    track::send_to_trackers(self, eid, &out::frame(out::Meta::new(eid).byte(17, 0x10).finish()));
                    if let Some(w) = rine_data::get().items.by_name("white_wool") {
                        let count = 1 + ((self.tick.wrapping_mul(31) ^ (eid as u64)) % 3) as i32;
                        entity::spawn_item(self, [pos[0], pos[1] + 0.8, pos[2]], [0.0, 0.15, 0.0], crate::stack::Stack::new(w.id, count), 10);
                    }
                    track::sound_near(self, "minecraft:entity.sheep.shear", 7, pos, 1.0, 1.0, None);
                    durability::wear(self, slot, inv_slot, 1);
                }
            }
            Uk::Bucket if matches!(ent_name, "cow" | "mooshroom" | "goat") => {
                self.give_or_drop_slot(slot, inv_slot, crate::stack::Stack::new(item_use::milk_bucket_id(), 1));
                track::sound_near(self, "minecraft:entity.cow.milk", 7, pos, 1.0, 1.0, None);
            }
            Uk::Bowl if ent_name == "mooshroom" => {
                self.give_or_drop_slot(slot, inv_slot, crate::stack::Stack::new(item_use::mushroom_stew_id(), 1));
                track::sound_near(self, "minecraft:entity.mooshroom.milk", 7, pos, 1.0, 1.0, None);
            }
            Uk::FlintAndSteel | Uk::FireCharge if ent_name == "creeper" => {
                let ok = self.entities.slot_of(eid).is_some_and(|i| match &mut self.entities.list[i].kind {
                    entity::Kind::Mob(m) if !m.ignited => { m.ignited = true; true }
                    _ => false,
                });
                if ok {
                    track::sound_near(self, "minecraft:item.flintandsteel.use", 7, pos, 1.0, 1.0, None);
                    if item_use::kind(stack.item) == Uk::FlintAndSteel { durability::wear(self, slot, inv_slot, 1); } else { self.consume_one_slot(slot, inv_slot); }
                }
            }
            _ => {}
        }
    }

    /// Applies completed advancements: chat announcements, XP rewards, and packet flush.
    pub fn finish_advancements(&mut self, slot: usize, completed: Vec<crate::advancements::Completed>, show_toasts: bool) {
        let show_msgs = self.rules.bool("show_advancement_messages");
        let tick = self.tick as i64;
        let reg = crate::advancements::registry();
        let mut announcements = Vec::new();
        let mut total_xp = 0i32;

        let Some((eid, pname)) = self.players.get(slot).and_then(|o| o.as_ref()).map(|p| (p.eid, p.name.clone())) else {
            return;
        };
        for c in completed {
            total_xp += c.xp_reward;
            if c.announce && show_msgs {
                if let Some(def) = reg.get(c.adv_idx) {
                    announcements.push(def.announcement(Text::plain(pname.clone())));
                }
            }
        }
        if total_xp > 0 {
            let (xp_pkt, _) = cmd::commands::experience::award_points_pure(eid, total_xp, tick);
            if let Some(p) = self.player(slot) {
                p.send(xp_pkt);
            }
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

    pub fn on_adv_join(&mut self, slot: usize) {
        let Some(p) = self.player(slot) else { return };
        p.advancements = crate::advancements::PlayerAdvancements::take_preloaded(p.uuid);
        if let Some(pkt) = p.advancements.flush_packet(false) {
            p.send(pkt);
        }
    }

    pub fn save_all_advancements(&mut self, sync: bool) {
        let dir = self.shared.config.world_dir.clone();
        for p in self.players.iter_mut().flatten() {
            crate::advancements::save_for(&dir, p.uuid, &mut p.advancements, sync, false);
        }
    }

    fn flush_adv(&mut self, slot: usize, completed: Vec<crate::advancements::Completed>) {
        if !completed.is_empty() {
            self.finish_advancements(slot, completed, true);
        } else if let Some(p) = self.player(slot) {
            if let Some(pkt) = p.advancements.flush_packet(true) { p.send(pkt); }
        }
    }

    pub fn check_inventory_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let slots = p.inv.slots.clone();
        let c = p.advancements.on_inventory_changed(&slots);
        self.flush_adv(slot, c);
    }

    pub fn check_kill_advancements(&mut self, slot: usize, entity_type: u16) {
        let Some(info) = rine_data::get().entities.get(entity_type as u32) else { return };
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_kill_entity(info.name.as_str());
        self.flush_adv(slot, c);
    }

    pub fn check_placed_block_advancements(&mut self, slot: usize, state: u16) {
        let name = rine_data::get().blocks.block_of(state).name.as_str();
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_placed_block(name);
        self.flush_adv(slot, c);
    }

    pub fn check_consume_advancements(&mut self, slot: usize, item: u32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_consume_item(item);
        self.flush_adv(slot, c);
    }

    pub fn check_bucket_advancements(&mut self, slot: usize, item: u32) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_filled_bucket(item);
        self.flush_adv(slot, c);
    }

    pub fn check_slept_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_slept_in_bed();
        if !c.is_empty() { self.finish_advancements(slot, c, true); }
    }

    pub fn check_totem_advancements(&mut self, slot: usize) {
        let Some(p) = self.player(slot).filter(|p| p.gamemode != 3) else { return };
        let c = p.advancements.on_used_totem();
        if !c.is_empty() { self.finish_advancements(slot, c, true); }
    }

    pub fn tick_advancements_second(&mut self) {
        let slots: Vec<usize> = self
            .players
            .iter()
            .enumerate()
            .filter_map(|(i, o)| o.as_ref().filter(|p| !p.dead && p.gamemode != 3).map(|_| i))
            .collect();
        for slot in slots {
            let pos = match self.players.get(slot).and_then(|o| o.as_ref()) {
                Some(p) => p.pos,
                None => continue,
            };
            let (bx, by, bz) = (pos[0].floor() as i32, pos[1].floor() as i32, pos[2].floor() as i32);
            let st = self.world.get_block(bx, by, bz);
            let bname = rine_data::get().blocks.block_of(st).name.as_str();
            let biome_id = self
                .world
                .chunks
                .get(&ChunkPos::new(bx >> 4, bz >> 4))
                .map(|c| c.chunk.biome_at(bx & 15, by, bz & 15));
            let biome_name = biome_id
                .and_then(|id| rine_data::get().registries.find("minecraft:worldgen/biome").and_then(|r| r.name(id as u32)))
                .unwrap_or("minecraft:plains");
            let mut completed = Vec::new();
            if let Some(p) = self.player(slot) {
                completed.extend(p.advancements.on_tick());
                completed.extend(p.advancements.on_location(biome_name, "minecraft:overworld"));
                if !rine_data::get().blocks.is_air(st) {
                    completed.extend(p.advancements.on_enter_block(bname));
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
}

