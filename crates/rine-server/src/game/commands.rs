//! Operator status and the TNT stress-test helper (commands live in `cmd`).

use super::entity;
use super::Game;
use crate::out;

/// Spawn `n` primed TNT in a cube 5 blocks above `pos` (stress test).
pub fn spawn_tnt_cube(g: &mut Game, pos: [f64; 3], n: usize) -> usize {
    let side = (n as f64).cbrt().ceil() as i64;
    let mut k = 0;
    'o: for dy in 0..side {
        for dx in 0..side {
            for dz in 0..side {
                if k >= n {
                    break 'o;
                }
                entity::spawn_tnt(g, [pos[0] + (dx - side / 2) as f64, pos[1] + 5.0 + dy as f64, pos[2] + (dz - side / 2) as f64], 80);
                k += 1;
            }
        }
    }
    k
}

/// Apply operator status: entity_event 24+level makes the client offer
/// commands (and F3+F4 etc.), then resend the command tree for that level.
pub fn set_op(g: &mut Game, slot: usize, op: bool) {
    let level = if op { g.shared.config.op_permission_level.clamp(1, 4) } else { 0 };
    let tree = g.cmds.packet(level);
    let Some(p) = g.player(slot) else { return };
    p.op = op;
    p.net_session.set_op_level(level);
    let eid = p.eid;
    p.send(out::entity_event(eid, 24 + level as i8));
    p.out.push(tree);
}

fn match_selector(sel: &crate::net::services::jsonrpc::PlayerSelector, uuid: uuid::Uuid, name: &str) -> bool {
    sel.id.is_some_and(|id| id == uuid) || sel.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name))
}

fn resolve_selector(g: &Game, sel: &crate::net::services::jsonrpc::PlayerSelector) -> Option<(uuid::Uuid, String)> {
    if let Some(p) = g.players.iter().flatten().find(|p| match_selector(sel, p.uuid, &p.name)) {
        return Some((p.uuid, p.name.clone()));
    }
    match (sel.id, sel.name.as_deref()) {
        (Some(id), Some(name)) => Some((id, name.to_string())),
        (Some(id), None) => Some((id, crate::usercache::get_by_uuid(id).unwrap_or_else(|| id.to_string()))),
        (None, Some(name)) => Some((
            crate::usercache::get_by_name(name, true)
                .map(|(_, u)| u)
                .unwrap_or_else(|| crate::usercache::offline_uuid(name)),
            name.to_string(),
        )),
        (None, None) => None,
    }
}

impl crate::net::services::jsonrpc::RpcBackend for Game {
    fn server_status(&self) -> crate::net::services::notifications::ServerStatusInfo {
        crate::net::services::notifications::ServerStatusInfo {
            started: true,
            players: self.online_players(),
            version_name: rine_protocol::VERSION_NAME.into(),
            protocol: rine_protocol::PROTOCOL_VERSION,
        }
    }

    fn online_players(&self) -> Vec<crate::net::services::notifications::PlayerRef> {
        self.players
            .iter()
            .flatten()
            .map(|p| crate::net::services::notifications::PlayerRef { id: p.uuid, name: p.name.clone() })
            .collect()
    }

    fn kick_players(&mut self, targets: Vec<crate::net::services::jsonrpc::KickTarget>) -> Vec<crate::net::services::notifications::PlayerRef> {
        let mut kicked = Vec::new();
        for t in targets {
            let reason = t.message.as_deref().filter(|s| !s.is_empty()).map(rine_protocol::text::Text::plain)
                .unwrap_or_else(|| rine_protocol::text::Text::key("multiplayer.disconnect.kicked"));
            let slots: Vec<(usize, uuid::Uuid, String)> = self.players.iter().enumerate()
                .filter_map(|(s, o)| o.as_ref().filter(|p| match_selector(&t.player, p.uuid, &p.name)).map(|p| (s, p.uuid, p.name.clone())))
                .collect();
            for (s, id, name) in slots {
                super::cmd::commands::players::disconnect(self, s, &reason);
                kicked.push(crate::net::services::notifications::PlayerRef { id, name });
            }
        }
        kicked
    }

    fn save_server(&mut self, flush: bool) -> bool {
        if let Some(net) = &self.net { net.notify_server_save_started(); }
        super::dimension::save_all_worlds(self);
        super::playerdata::save_all(self, flush);
        super::playerdata::save_level_data(self, flush);
        if let Some(net) = &self.net { net.notify_server_save_completed(); }
        true
    }

    fn stop_server(&mut self) -> bool {
        self.running.store(false, std::sync::atomic::Ordering::Relaxed);
        true
    }

    fn send_system_message(&mut self, msg: crate::net::services::jsonrpc::SystemMessageInput) -> bool {
        if msg.message.is_empty() { return false; }
        let pkt = out::frame(out::system_chat(&rine_protocol::text::Text::plain(&msg.message), msg.overlay));
        match msg.receiving_players {
            None => {
                for p in self.players.iter_mut().flatten() { p.out.push(pkt.clone()); }
            }
            Some(targets) => {
                for p in self.players.iter_mut().flatten() {
                    if targets.iter().any(|s| match_selector(s, p.uuid, &p.name)) {
                        p.out.push(pkt.clone());
                    }
                }
            }
        }
        true
    }

    fn allowlist(&self) -> Vec<crate::net::services::notifications::PlayerRef> {
        self.cs.players.lock().as_ref().map_or_else(Vec::new, |st| {
            st.whitelist.iter()
                .map(|w| crate::net::services::notifications::PlayerRef { id: w.uuid, name: w.name.clone() })
                .collect()
        })
    }

    fn mutate_allowlist(&mut self, op: crate::net::services::jsonrpc::ListOp<crate::net::services::jsonrpc::PlayerSelector>) -> Vec<crate::net::services::notifications::PlayerRef> {
        use crate::net::services::jsonrpc::ListOp;
        let mut added_notifs = Vec::new();
        let mut removed_notifs = Vec::new();
        match op {
            ListOp::Clear => {
                if let Some(st) = self.cs.players.lock().as_mut() { st.whitelist.clear(); }
            }
            ListOp::Set(v) => {
                let resolved: Vec<_> = v.iter().filter_map(|s| resolve_selector(self, s))
                    .map(|(uuid, name)| super::cmd::commands::players::Profile { uuid, name }).collect();
                self.cs.players.lock().get_or_insert_with(Default::default).whitelist = resolved;
            }
            ListOp::Add(v) => {
                let resolved: Vec<_> = v.iter().filter_map(|s| resolve_selector(self, s)).collect();
                let mut guard = self.cs.players.lock();
                let st = guard.get_or_insert_with(Default::default);
                for (uuid, name) in resolved {
                    if !st.whitelist.iter().any(|w| w.uuid == uuid) {
                        st.whitelist.push(super::cmd::commands::players::Profile { uuid, name: name.clone() });
                        added_notifs.push((uuid, name));
                    }
                }
            }
            ListOp::Remove(v) => {
                if let Some(st) = self.cs.players.lock().as_mut() {
                    removed_notifs = st.whitelist.iter().filter(|w| v.iter().any(|s| match_selector(s, w.uuid, &w.name)))
                        .map(|w| (w.uuid, w.name.clone())).collect();
                    st.whitelist.retain(|w| !v.iter().any(|s| match_selector(s, w.uuid, &w.name)));
                }
            }
        }
        if let Some(net) = &self.net {
            for (u, n) in added_notifs { net.notify_allowlist_added(u, n); }
            for (u, n) in removed_notifs { net.notify_allowlist_removed(u, n); }
        }
        self.allowlist()
    }

    fn bans(&self) -> Vec<crate::net::services::notifications::UserBanRef> {
        self.cs.players.lock().as_ref().map_or_else(Vec::new, |st| {
            st.bans.iter().map(|b| crate::net::services::notifications::UserBanRef {
                player: crate::net::services::notifications::PlayerRef { id: b.uuid, name: b.name.clone() },
                reason: b.reason.clone(), source: b.source.clone(), expires: b.expires.map(|e| e.to_string()),
            }).collect()
        })
    }

    fn mutate_bans(&mut self, op: crate::net::services::jsonrpc::ListOp<crate::net::services::jsonrpc::BanInput, crate::net::services::jsonrpc::PlayerSelector>) -> Vec<crate::net::services::notifications::UserBanRef> {
        use crate::net::services::jsonrpc::ListOp;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let mut added_notifs = Vec::new();
        let mut removed_notifs = Vec::new();
        match op {
            ListOp::Clear => { if let Some(st) = self.cs.players.lock().as_mut() { st.bans.clear(); } }
            ListOp::Set(v) => {
                let resolved: Vec<_> = v.iter().filter_map(|b| resolve_selector(self, &b.player).map(|(uuid, name)| super::cmd::commands::players::Ban {
                    uuid, name, created: now, source: b.source.clone().unwrap_or_else(|| "Server".into()), expires: None, reason: b.reason.clone(),
                })).collect();
                self.cs.players.lock().get_or_insert_with(Default::default).bans = resolved;
            }
            ListOp::Add(v) => {
                let resolved: Vec<_> = v.into_iter().filter_map(|b| resolve_selector(self, &b.player).map(|(u, n)| (u, n, b))).collect();
                let mut guard = self.cs.players.lock();
                let st = guard.get_or_insert_with(Default::default);
                for (uuid, name, b) in resolved {
                    st.bans.retain(|x| x.uuid != uuid);
                    let src = b.source.clone().unwrap_or_else(|| "Server".into());
                    st.bans.push(super::cmd::commands::players::Ban { uuid, name: name.clone(), created: now, source: src.clone(), expires: None, reason: b.reason.clone() });
                    added_notifs.push((uuid, name, b.reason, src));
                }
            }
            ListOp::Remove(v) => {
                if let Some(st) = self.cs.players.lock().as_mut() {
                    removed_notifs = st.bans.iter().filter(|b| v.iter().any(|s| match_selector(s, b.uuid, &b.name)))
                        .map(|b| (b.uuid, b.name.clone())).collect();
                    st.bans.retain(|b| !v.iter().any(|s| match_selector(s, b.uuid, &b.name)));
                }
            }
        }
        if let Some(net) = &self.net {
            for (u, n, r, src) in added_notifs {
                net.notify_player_banned(crate::net::services::notifications::UserBanRef {
                    player: crate::net::services::notifications::PlayerRef { id: u, name: n },
                    reason: r,
                    source: src,
                    expires: None,
                });
            }
            for (u, n) in removed_notifs { net.notify_player_unbanned(u, n); }
        }
        self.bans()
    }

    fn ip_bans(&self) -> Vec<crate::net::services::notifications::IpBanRef> {
        self.cs.players.lock().as_ref().map_or_else(Vec::new, |st| {
            st.ip_bans.iter().map(|b| crate::net::services::notifications::IpBanRef {
                ip: b.ip.clone(), reason: b.reason.clone(), source: b.source.clone(), expires: b.expires.map(|e| e.to_string()),
            }).collect()
        })
    }

    fn mutate_ip_bans(&mut self, op: crate::net::services::jsonrpc::ListOp<crate::net::services::jsonrpc::IpBanInput, String>) -> Vec<crate::net::services::notifications::IpBanRef> {
        use crate::net::services::jsonrpc::ListOp;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        let mut added_notifs = Vec::new();
        let mut removed_notifs = Vec::new();
        let pick_ip = |g: &Game, st: &super::cmd::commands::players::State, b: &crate::net::services::jsonrpc::IpBanInput| -> Option<String> {
            b.ip.clone().or_else(|| b.player.as_ref().and_then(|s| resolve_selector(g, s)).and_then(|(u, _)| st.ips.get(&u).cloned()))
        };
        match op {
            ListOp::Clear => { if let Some(st) = self.cs.players.lock().as_mut() { st.ip_bans.clear(); } }
            ListOp::Set(v) => {
                let mut guard = self.cs.players.lock();
                let st = guard.get_or_insert_with(Default::default);
                let resolved: Vec<_> = v.iter().filter_map(|b| pick_ip(self, st, b).map(|ip| super::cmd::commands::players::IpBan {
                    ip, created: now, source: b.source.clone().unwrap_or_else(|| "Server".into()), expires: None, reason: b.reason.clone(),
                })).collect();
                st.ip_bans = resolved;
            }
            ListOp::Add(v) => {
                let mut guard = self.cs.players.lock();
                let st = guard.get_or_insert_with(Default::default);
                for b in v {
                    if let Some(ip) = pick_ip(self, st, &b) {
                        st.ip_bans.retain(|x| x.ip != ip);
                        let src = b.source.clone().unwrap_or_else(|| "Server".into());
                        st.ip_bans.push(super::cmd::commands::players::IpBan { ip: ip.clone(), created: now, source: src.clone(), expires: None, reason: b.reason.clone() });
                        added_notifs.push((ip, b.reason, src));
                    }
                }
            }
            ListOp::Remove(v) => {
                if let Some(st) = self.cs.players.lock().as_mut() {
                    removed_notifs = st.ip_bans.iter().filter(|b| v.iter().any(|ip| ip == &b.ip)).map(|b| b.ip.clone()).collect();
                    st.ip_bans.retain(|b| !v.iter().any(|ip| ip == &b.ip));
                }
            }
        }
        if let Some(net) = &self.net {
            for (ip, r, src) in added_notifs {
                net.notify_ip_banned(crate::net::services::notifications::IpBanRef {
                    ip,
                    reason: r,
                    source: src,
                    expires: None,
                });
            }
            for ip in removed_notifs { net.notify_ip_unbanned(ip); }
        }
        self.ip_bans()
    }

    fn operators(&self) -> Vec<crate::net::services::notifications::OperatorRef> {
        self.cs.players.lock().as_ref().map_or_else(Vec::new, |st| {
            st.ops.iter().map(|o| crate::net::services::notifications::OperatorRef {
                player: crate::net::services::notifications::PlayerRef { id: o.uuid, name: o.name.clone() },
                permission_level: o.level, bypasses_player_limit: o.bypass,
            }).collect()
        })
    }

    fn mutate_operators(&mut self, op: crate::net::services::jsonrpc::ListOp<crate::net::services::jsonrpc::OperatorInput, crate::net::services::jsonrpc::PlayerSelector>) -> Vec<crate::net::services::notifications::OperatorRef> {
        use crate::net::services::jsonrpc::ListOp;
        let def_lvl = self.shared.config.op_permission_level.clamp(1, 4);
        let mut op_updates: Vec<(String, bool)> = Vec::new();
        let mut added_notifs = Vec::new();
        let mut removed_notifs = Vec::new();
        match op {
            ListOp::Clear => {
                if let Some(st) = self.cs.players.lock().as_mut() {
                    let old = std::mem::take(&mut st.ops);
                    for o in old { op_updates.push((o.name, false)); }
                }
            }
            ListOp::Set(v) => {
                let resolved: Vec<_> = v.iter().filter_map(|o| resolve_selector(self, &o.player).map(|(uuid, name)| super::cmd::commands::players::Op {
                    uuid, name, level: o.permission_level.unwrap_or(def_lvl).clamp(1, 4), bypass: o.bypasses_player_limit.unwrap_or(false),
                })).collect();
                self.cs.players.lock().get_or_insert_with(Default::default).ops = resolved;
            }
            ListOp::Add(v) => {
                let resolved: Vec<_> = v.into_iter().filter_map(|o| resolve_selector(self, &o.player).map(|(u, n)| (u, n, o))).collect();
                let mut guard = self.cs.players.lock();
                let st = guard.get_or_insert_with(Default::default);
                for (uuid, name, o) in resolved {
                    let lvl = o.permission_level.unwrap_or(def_lvl).clamp(1, 4);
                    let bypass = o.bypasses_player_limit.unwrap_or(false);
                    st.ops.retain(|x| x.uuid != uuid);
                    st.ops.push(super::cmd::commands::players::Op { uuid, name: name.clone(), level: lvl, bypass });
                    op_updates.push((name.clone(), true));
                    added_notifs.push((uuid, name, lvl, bypass));
                }
            }
            ListOp::Remove(v) => {
                if let Some(st) = self.cs.players.lock().as_mut() {
                    let removed: Vec<_> = st.ops.iter().filter(|o| v.iter().any(|s| match_selector(s, o.uuid, &o.name))).cloned().collect();
                    st.ops.retain(|o| !v.iter().any(|s| match_selector(s, o.uuid, &o.name)));
                    for o in removed {
                        op_updates.push((o.name.clone(), false));
                        removed_notifs.push((o.uuid, o.name, o.level, o.bypass));
                    }
                }
            }
        }
        for (name, flag) in op_updates {
            if let Some(s) = self.find_player(&name) { set_op(self, s, flag); }
        }
        if let Some(net) = &self.net {
            for (u, n, l, b) in added_notifs { net.notify_player_oped(u, n, l, b); }
            for (u, n, l, b) in removed_notifs { net.notify_player_deoped(u, n, l, b); }
        }
        self.operators()
    }

    fn settings_snapshot(&self) -> crate::net::services::jsonrpc::ServerSettingsSnapshot {
        let c = &self.shared.config;
        let (autosave, use_allowlist, idle_timeout) = self.cs.players.lock().as_ref()
            .map_or((true, c.white_list, c.player_idle_timeout), |st| (st.autosave, st.whitelist_on, st.idle_timeout));
        let diff_name = match super::cmd::commands::world::difficulty(self) {
            0 => "peaceful", 1 => "easy", 3 => "hard", _ => "normal",
        };
        let gm_name = match self.default_gamemode {
            1 => "creative", 2 => "adventure", 3 => "spectator", _ => "survival",
        };
        crate::net::services::jsonrpc::ServerSettingsSnapshot {
            autosave,
            difficulty: diff_name.into(),
            enforce_allowlist: c.enforce_whitelist,
            use_allowlist,
            max_players: c.max_players,
            pause_when_empty_seconds: c.pause_when_empty_seconds,
            player_idle_timeout: idle_timeout,
            allow_flight: c.allow_flight,
            motd: c.motd.clone(),
            spawn_protection_radius: c.spawn_protection,
            force_game_mode: c.force_gamemode,
            game_mode: gm_name.into(),
            view_distance: c.view_distance,
            simulation_distance: c.simulation_distance,
            accept_transfers: c.accepts_transfers,
            status_heartbeat_interval: c.status_heartbeat_interval,
            operator_user_permission_level: c.op_permission_level,
            hide_online_players: c.hide_online_players,
            status_replies: c.enable_status,
            entity_broadcast_range: c.clamped_entity_broadcast_range_percentage(),
        }
    }

    fn apply_setting(&mut self, update: crate::net::services::jsonrpc::ServerSettingUpdate) -> Result<crate::net::services::jsonrpc::ServerSettingsSnapshot, String> {
        use crate::net::services::jsonrpc::ServerSettingUpdate as U;
        match update {
            U::Autosave(v) => self.cs.players.lock().get_or_insert_with(Default::default).autosave = v,
            U::Difficulty(s) => {
                let d = super::cmd::commands::world::parse_difficulty_name(&s);
                self.cs.world.difficulty = Some(d);
                let f = super::cmd::commands::world::difficulty_frame(self);
                self.broadcast.push(f);
            }
            U::UseAllowlist(v) => self.cs.players.lock().get_or_insert_with(Default::default).whitelist_on = v,
            U::PlayerIdleTimeout(v) => self.cs.players.lock().get_or_insert_with(Default::default).idle_timeout = v.max(0),
            U::GameMode(s) => {
                self.default_gamemode = match s.as_str() {
                    "creative" => 1, "adventure" => 2, "spectator" => 3, "survival" => 0,
                    _ => return Err(format!("Unknown gamemode: {s}")),
                };
            }
            U::SimulationDistance(d) => {
                let sd = d.clamp(3, 32);
                self.world.set_simulation_distance(sd as i32);
                self.extra_worlds[0].set_simulation_distance(sd as i32);
                self.extra_worlds[1].set_simulation_distance(sd as i32);
            }
            _ => {}
        }
        Ok(self.settings_snapshot())
    }

    fn game_rules(&self) -> Vec<crate::net::services::jsonrpc::GameRuleEntry> {
        super::cmd::rules::RULES.iter().map(|def| {
            let (value, rule_type) = match def.default {
                super::cmd::rules::Value::Bool(_) => (self.rules.bool(def.name).to_string(), "boolean"),
                super::cmd::rules::Value::Int(_) => (self.rules.int(def.name).to_string(), "integer"),
            };
            crate::net::services::jsonrpc::GameRuleEntry { key: def.name.into(), value, rule_type }
        }).collect()
    }

    fn update_game_rule(&mut self, key: &str, value: &str) -> Result<crate::net::services::jsonrpc::GameRuleEntry, String> {
        let bare = key.strip_prefix("minecraft:").unwrap_or(key);
        let Some((idx, def)) = super::cmd::rules::RULES.iter().enumerate().find(|(_, r)| r.name == bare) else {
            return Err(format!("Unknown gamerule: {key}"));
        };
        let (val, rule_type) = match def.default {
            super::cmd::rules::Value::Bool(_) => {
                let b = value.parse::<bool>().map_err(|_| format!("Invalid boolean: {value}"))?;
                (super::cmd::rules::Value::Bool(b), "boolean")
            }
            super::cmd::rules::Value::Int(_) => {
                let n = value.parse::<i32>().map_err(|_| format!("Invalid integer: {value}"))?;
                (super::cmd::rules::Value::Int(n), "integer")
            }
        };
        self.rules.set(idx, val);
        let vstr = match val { super::cmd::rules::Value::Bool(b) => b.to_string(), super::cmd::rules::Value::Int(n) => n.to_string() };
        if let Some(net) = &self.net { net.notify_game_rule_changed(def.name, &vstr, rule_type); }
        Ok(crate::net::services::jsonrpc::GameRuleEntry { key: def.name.into(), value: vstr, rule_type })
    }
}
