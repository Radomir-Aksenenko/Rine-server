//! One headless bot: handshake, login, configuration, play.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use bytes::BytesMut;
use rine_protocol::frame::packet;
use rine_protocol::ids::{config as cid, login as lid, play as pid};
use rine_protocol::{encode_frame, FrameDecoder, Reader, Writer};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::TcpStream;
use tokio::time::{Instant as TokioInstant, MissedTickBehavior};
use uuid::Uuid;

use crate::names::play_name;
use crate::nbt::{read_text_component, skip_nbt};
use crate::validate::{self, Ctx, Outcome, Stats};

/// Walk speed in blocks per second for --walk.
const WALK_SPEED: f64 = 4.3;
const MOVE_INTERVAL: Duration = Duration::from_millis(50);
/// Gap between consecutive --cmd sends.
const CMD_GAP: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Connect,
    Login,
    Config,
    Play,
}

impl State {
    fn label(self) -> &'static str {
        match self {
            State::Connect => "connect",
            State::Login => "login",
            State::Config => "config",
            State::Play => "play",
        }
    }
}

#[derive(Clone, Debug)]
pub struct BotOpts {
    pub dump: bool,
    pub quiet: bool,
    pub walk: bool,
    pub chaos: bool,
    pub elytra: bool,
    pub pvp: bool,
    pub launch: bool,
    pub bot_idx: usize,
    /// Commands (without slash) sent by this bot once it reaches play.
    /// The first is sent `cmd_delay` after play starts, then one every 2 s.
    pub cmds: Vec<String>,
    pub cmd_delay: Duration,
}

#[derive(Debug)]
pub struct Report {
    pub name: String,
    pub state: State,
    pub registries: u32,
    pub registry_log: Vec<(String, u32)>,
    pub tag_registries: u32,
    pub tags: u64,
    pub chunks: u64,
    pub parse_errors: u64,
    pub keepalives: u64,
    pub bytes: u64,
    pub first_chunk_non_air: Option<u32>,
    pub play_secs: f64,
    pub join_ms: Option<f64>,
    pub block_acks: u64,
    pub block_updates: u64,
    pub cmds_sent: u64,
    pub cmds_replied: u64,
    pub actions_sent: u64,
    pub fireworks_used: u64,
    pub attacks_sent: u64,
    pub damage_events: u64,
    pub deaths: u64,
    pub crafts_sent: u64,
    pub inv_syncs: u64,
    pub block_ack_rtts_ms: Vec<f64>,
    pub cmd_rtts_ms: Vec<f64>,
    pub note: Option<String>,
    pub stats: Stats,
}

impl Report {
    pub fn chunks_per_sec(&self) -> Option<f64> {
        (self.state == State::Play && self.play_secs > 0.0).then(|| self.chunks as f64 / self.play_secs)
    }

    /// Prints the per-bot summary; `detail` adds the per-registry and tag counts.
    pub fn print(&self, detail: bool) {
        println!(
            "[{}] state={} registries={} tag_registries={} tags={} chunks={} errors={} keepalives={} bytes={} first_chunk_non_air={} play_secs={:.2}{}",
            self.name,
            self.state.label(),
            self.registries,
            self.tag_registries,
            self.tags,
            self.chunks,
            self.parse_errors,
            self.keepalives,
            self.bytes,
            self.first_chunk_non_air.map_or("-".to_string(), |v| v.to_string()),
            self.play_secs,
            self.note.as_ref().map_or(String::new(), |n| format!(" note={n}")),
        );
        if detail {
            for (reg, n) in &self.registry_log {
                println!("[{}]   registry {reg}: {n} entries", self.name);
            }
        }
    }
}

struct Bot {
    name: String,
    opts: BotOpts,
    state: State,
    dec: FrameDecoder,
    enc: Option<rine_protocol::AesCfb8Enc>,
    dec_cipher: Option<rine_protocol::AesCfb8Dec>,
    threshold: i32,
    registries: u32,
    registry_log: Vec<(String, u32)>,
    tag_registries: u32,
    tags: u64,
    chunks: u64,
    keepalives: u64,
    bytes_rx: u64,
    first_chunk_non_air: Option<u32>,
    first_chunk_logged: bool,
    x: f64,
    y: f64,
    z: f64,
    base_y: f64,
    spawn_x: f64,
    spawn_z: f64,
    yaw: f32,
    pitch: f32,
    eid: i32,
    teleported: bool,
    connect_started: std::time::Instant,
    play_started: Option<std::time::Instant>,
    join_ms: Option<f64>,
    note: Option<String>,
    ctx: Ctx,
    player_loaded_sent: bool,
    move_ticks: u32,
    jump_tick: u8,
    sprinting: bool,
    sneaking: bool,
    dig_pos: Option<rine_protocol::BlockPos>,
    dig_until_tick: u32,
    action_seq: i32,
    pending_acks: VecDeque<(i32, std::time::Instant)>,
    pending_cmd_at: Option<std::time::Instant>,
    block_acks: u64,
    block_updates: u64,
    cmds_sent: u64,
    cmds_replied: u64,
    actions_sent: u64,
    fireworks_used: u64,
    attacks_sent: u64,
    damage_events: u64,
    deaths: u64,
    crafts_sent: u64,
    inv_syncs: u64,
    elytra_ready: bool,
    elytra_gliding: bool,
    tracked_ents: HashMap<i32, [f64; 3]>,
    block_ack_rtts_ms: Vec<f64>,
    cmd_rtts_ms: Vec<f64>,
    /// Commands still to send, and when the next one is due.
    cmds: VecDeque<String>,
    next_cmd_at: Option<TokioInstant>,
}

impl Bot {
    fn new(name: String, opts: BotOpts) -> Self {
        let cmds = opts.cmds.iter().cloned().collect();
        Self {
            name,
            opts,
            state: State::Connect,
            dec: FrameDecoder::default(),
            enc: None,
            dec_cipher: None,
            threshold: -1,
            registries: 0,
            registry_log: Vec::new(),
            tag_registries: 0,
            tags: 0,
            chunks: 0,
            keepalives: 0,
            bytes_rx: 0,
            first_chunk_non_air: None,
            first_chunk_logged: false,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            base_y: 0.0,
            spawn_x: 0.0,
            spawn_z: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            eid: 0,
            teleported: false,
            connect_started: std::time::Instant::now(),
            play_started: None,
            join_ms: None,
            note: None,
            ctx: Ctx::default(),
            player_loaded_sent: false,
            move_ticks: 0,
            jump_tick: 0,
            sprinting: false,
            sneaking: false,
            dig_pos: None,
            dig_until_tick: 0,
            action_seq: 1,
            pending_acks: VecDeque::new(),
            pending_cmd_at: None,
            block_acks: 0,
            block_updates: 0,
            cmds_sent: 0,
            cmds_replied: 0,
            actions_sent: 0,
            fireworks_used: 0,
            attacks_sent: 0,
            damage_events: 0,
            deaths: 0,
            crafts_sent: 0,
            inv_syncs: 0,
            elytra_ready: false,
            elytra_gliding: false,
            tracked_ents: HashMap::new(),
            block_ack_rtts_ms: Vec::new(),
            cmd_rtts_ms: Vec::new(),
            cmds,
            next_cmd_at: None,
        }
    }

    /// Frames a packet with the current compression threshold and encryption, then writes it.
    async fn send_pkt(
        &mut self,
        wr: &mut OwnedWriteHalf,
        id: i32,
        f: impl FnOnce(&mut BytesMut),
    ) -> Result<()> {
        let body = packet(id, f);
        let frame = encode_frame(&body, self.threshold);
        if let Some(enc) = &mut self.enc {
            let mut out = frame.0.to_vec();
            enc.encrypt(&mut out);
            wr.write_all(&out).await?;
        } else {
            wr.write_all(&frame.0).await?;
        }
        Ok(())
    }

    fn note_once(&mut self, msg: String) {
        if self.note.is_none() {
            self.note = Some(msg);
        }
    }

    async fn on_packet(&mut self, wr: &mut OwnedWriteHalf, pkt: &[u8]) -> Result<bool> {
        let mut r = Reader::new(pkt);
        let id = r.varint()?;
        let body = &pkt[r.pos..];
        if self.opts.dump {
            println!("[{}] {} id={} len={}", self.name, self.state.label(), id, pkt.len());
        }
        match self.state {
            State::Login => self.on_login(wr, id, body).await,
            State::Config => self.on_config(wr, id, body).await,
            State::Play => self.on_play(wr, id, body).await,
            State::Connect => Ok(true),
        }
    }

    async fn on_login(&mut self, wr: &mut OwnedWriteHalf, id: i32, body: &[u8]) -> Result<bool> {
        let mut r = Reader::new(body);
        match id {
            lid::C_HELLO => {
                let _server_id = r.string(20)?;
                let pub_der = r.byte_array(4096)?;
                let challenge = r.byte_array(64)?;
                let _should_auth = r.bool()?;
                let secret = rine_protocol::crypt::random_secret_key();
                let enc_secret = rine_protocol::crypt::encrypt_pkcs1_der(pub_der, &secret)
                    .map_err(|e| anyhow::anyhow!("rsa encrypt secret: {e}"))?;
                let enc_challenge = rine_protocol::crypt::encrypt_pkcs1_der(pub_der, challenge)
                    .map_err(|e| anyhow::anyhow!("rsa encrypt challenge: {e}"))?;
                self.send_pkt(wr, lid::S_KEY, |b| {
                    b.w_varint(enc_secret.len() as i32);
                    b.w_slice(&enc_secret);
                    b.w_varint(enc_challenge.len() as i32);
                    b.w_slice(&enc_challenge);
                })
                .await?;
                let mut dec = rine_protocol::AesCfb8Dec::new(&secret);
                self.dec.map_buffered(|b| dec.decrypt(b));
                self.enc = Some(rine_protocol::AesCfb8Enc::new(&secret));
                self.dec_cipher = Some(dec);
                println!("[{}] login: encryption enabled (AES-128/CFB8)", self.name);
            }
            lid::C_COMPRESSION => {
                let threshold = r.varint()?;
                // Both directions switch once the server has sent this packet.
                self.threshold = threshold;
                self.dec.set_compression(threshold);
                if !self.opts.quiet {
                    println!("[{}] login: compression threshold {threshold}", self.name);
                }
            }
            lid::C_FINISHED => {
                self.send_pkt(wr, lid::S_ACKNOWLEDGED, |_| {}).await?;
                self.state = State::Config;
                self.send_client_information(wr).await?;
            }
            lid::C_DISCONNECT => {
                let reason = r.string(262144)?.to_owned();
                println!("[{}] login disconnect: {reason}", self.name);
                self.note_once(format!("login disconnect: {reason}"));
                return Ok(false);
            }
            _ => {}
        }
        Ok(true)
    }

    async fn send_client_information(&mut self, wr: &mut OwnedWriteHalf) -> Result<()> {
        self.send_pkt(wr, cid::S_CLIENT_INFORMATION, |b| {
            b.w_str("en_us");
            b.w_i8(10);
            b.w_varint(0); // chat visibility FULL
            b.w_bool(true); // chat colors
            b.w_u8(0x7f); // all skin parts
            b.w_varint(1); // main hand RIGHT
            b.w_bool(false); // text filtering
            b.w_bool(true); // allows listing
            b.w_varint(0); // particle status ALL
        })
        .await
    }

    async fn on_config(&mut self, wr: &mut OwnedWriteHalf, id: i32, body: &[u8]) -> Result<bool> {
        let mut r = Reader::new(body);
        match id {
            cid::C_KEEP_ALIVE => {
                let v = r.i64()?;
                self.send_pkt(wr, cid::S_KEEP_ALIVE, |b| b.w_i64(v)).await?;
                self.keepalives += 1;
            }
            cid::C_SELECT_KNOWN_PACKS => {
                let n = usize::try_from(r.varint()?)?;
                let mut packs: Vec<(&str, &str, &str)> = Vec::with_capacity(n);
                for _ in 0..n {
                    let ns = r.string(32767)?;
                    let pid_ = r.string(32767)?;
                    let ver = r.string(32767)?;
                    packs.push((ns, pid_, ver));
                }
                ensure!(r.remaining() == 0, "select_known_packs: {} trailing bytes", r.remaining());
                self.send_pkt(wr, cid::S_SELECT_KNOWN_PACKS, |b| {
                    b.w_varint(packs.len() as i32);
                    for (ns, pk, ver) in &packs {
                        b.w_str(ns);
                        b.w_str(pk);
                        b.w_str(ver);
                    }
                })
                .await?;
            }
            cid::C_REGISTRY_DATA => {
                let reg = r.string(32767)?;
                let n = usize::try_from(r.varint()?)?;
                for _ in 0..n {
                    let _key = r.string(32767)?;
                    if r.bool()? {
                        let t = r.u8()?;
                        skip_nbt(&mut r, t)?;
                    }
                }
                ensure!(r.remaining() == 0, "registry_data {reg}: {} trailing bytes", r.remaining());
                self.registries += 1;
                if self.opts.dump {
                    println!("[{}] registry {reg}: {n} entries", self.name);
                }
                self.registry_log.push((reg.to_owned(), n as u32));
            }
            cid::C_UPDATE_TAGS => {
                let nreg = usize::try_from(r.varint()?)?;
                for _ in 0..nreg {
                    let reg = r.string(32767)?;
                    let ntags = usize::try_from(r.varint()?)?;
                    for _ in 0..ntags {
                        let _tag = r.string(32767)?;
                        let nids = usize::try_from(r.varint()?)?;
                        for _ in 0..nids {
                            r.varint()?;
                        }
                        self.tags += 1;
                    }
                    self.tag_registries += 1;
                    if self.opts.dump {
                        println!("[{}] tags {reg}: {ntags} tags", self.name);
                    }
                }
                ensure!(r.remaining() == 0, "update_tags: {} trailing bytes", r.remaining());
            }
            cid::C_CODE_OF_CONDUCT => {
                let _text = r.string(32767)?;
                self.send_pkt(wr, cid::S_ACCEPT_CODE_OF_CONDUCT, |_| {}).await?;
            }
            cid::C_RESOURCE_PACK_PUSH => {
                let id = r.uuid()?;
                let _url = r.string(32767)?;
                let _hash = r.string(40)?;
                let _required = r.bool()?;
                if r.bool()? {
                    let _ = read_text_component(&mut r)?;
                }
                self.send_pkt(wr, cid::S_RESOURCE_PACK, |b| {
                    b.w_uuid(id);
                    b.w_varint(0); // SUCCESSFULLY_LOADED
                })
                .await?;
            }
            cid::C_FINISH => {
                self.send_pkt(wr, cid::S_FINISH, |_| {}).await?;
                self.state = State::Play;
                let now = std::time::Instant::now();
                self.play_started = Some(now);
                self.join_ms = Some(self.connect_started.elapsed().as_secs_f64() * 1000.0);
                if !self.opts.quiet {
                    println!("[{}] reached play", self.name);
                }
                if !self.cmds.is_empty() {
                    self.next_cmd_at = Some(TokioInstant::now() + self.opts.cmd_delay);
                }
            }
            cid::C_DISCONNECT => {
                let text = read_text_component(&mut r)?.unwrap_or_else(|| "<non-text component>".into());
                println!("[{}] config disconnect: {text}", self.name);
                self.note_once(format!("config disconnect: {text}"));
                return Ok(false);
            }
            _ => {}
        }
        Ok(true)
    }

    /// Runs the strict validator on one play packet. Never aborts the session.
    fn check(&mut self, id: i32, body: &[u8]) {
        if id == pid::C_LEVEL_CHUNK_WITH_LIGHT {
            self.chunks += 1;
        }
        match validate::validate(id, body, &mut self.ctx) {
            Ok(Outcome::Ok) => {
                if id == pid::C_LEVEL_CHUNK_WITH_LIGHT && !self.first_chunk_logged {
                    if let Some(sum) = self.ctx.last_chunk.take() {
                        self.first_chunk_logged = true;
                        self.first_chunk_non_air = Some(sum.non_air);
                        let col = match sum.column_top {
                            Some((y, state)) => format!("column(0,0) top state={state} at y={y}"),
                            None => "column(0,0) all air".to_string(),
                        };
                        if !self.opts.quiet {
                            println!(
                                "[{}] first chunk ({},{}): sections={} non_air={} block_entities={} {col}",
                                self.name, sum.x, sum.z, sum.sections, sum.non_air, sum.block_entities
                            );
                        }
                    }
                }
                self.ctx.last_chunk = None;
            }
            Ok(Outcome::Unsupported(_)) | Ok(Outcome::Unvalidated) => {}
            Err(e) => {
                if e.first {
                    println!(
                        "[{}] PARSE ERROR play {} (id {id}) at body offset {}: {}",
                        self.name,
                        play_name(id),
                        e.offset,
                        e.msg
                    );
                }
            }
        }
        for w in self.ctx.warnings.drain(..) {
            println!("[{}] warn: {w}", self.name);
        }
    }

    async fn on_play(&mut self, wr: &mut OwnedWriteHalf, id: i32, body: &[u8]) -> Result<bool> {
        self.check(id, body);
        // RINE_DUMP_DIR: save raw bodies of the command tree (last one wins)
        // and append every system chat / suggestion packet, for comparing
        // command behaviour against the vanilla server.
        if let Ok(dir) = std::env::var("RINE_DUMP_DIR") {
            use std::io::Write;
            if id == pid::C_COMMANDS {
                let _ = std::fs::write(format!("{dir}/{}-commands.bin", self.name), body);
            } else if id == pid::C_SYSTEM_CHAT || id == pid::C_COMMAND_SUGGESTIONS {
                if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(format!("{dir}/{}-chat.bin", self.name)) {
                    let _ = f.write_all(&(id as u32).to_le_bytes());
                    let _ = f.write_all(&(body.len() as u32).to_le_bytes());
                    let _ = f.write_all(body);
                }
            }
        }
        let mut r = Reader::new(body);
        match id {
            pid::C_LOGIN => {
                if let Ok(eid) = Reader::new(body).i32() {
                    self.eid = eid;
                }
                if !self.opts.quiet {
                    if let Err(e) = print_login(&self.name, &mut r) {
                        println!("[{}] login: could not print fields: {e:#}", self.name);
                    }
                }
            }
            pid::C_PLAYER_POSITION => match read_position(body) {
                Some((tp_id, x, y, z, yaw, pitch, flags)) => {
                    self.apply_position(x, y, z, yaw, pitch, flags);
                    if !self.teleported {
                        self.spawn_x = self.x;
                        self.spawn_z = self.z;
                    }
                    self.base_y = self.y;
                    self.jump_tick = 0;
                    let (px, py, pz, pyaw, ppitch) = (self.x, self.y, self.z, self.yaw, self.pitch);
                    self.send_pkt(wr, pid::S_ACCEPT_TELEPORTATION, |b| {
                        b.w_varint(tp_id);
                        b.w_f64(px);
                        b.w_f64(py);
                        b.w_f64(pz);
                        b.w_f32(pyaw);
                        b.w_f32(ppitch);
                    })
                    .await?;
                    self.teleported = true;
                    // Vanilla clients report the level as loaded; without this the
                    // server kicks the bot for invalid movement shortly after join.
                    if !self.player_loaded_sent {
                        self.player_loaded_sent = true;
                        self.send_pkt(wr, pid::S_PLAYER_LOADED, |_| {}).await?;
                    }
                    if self.opts.dump {
                        println!("[{}] teleport id={tp_id} to ({px:.2},{py:.2},{pz:.2}) flags={flags:#x}", self.name);
                    }
                }
                None => println!("[{}] teleport packet too short to read, no accept sent", self.name),
            },
            pid::C_BLOCK_CHANGED_ACK => {
                if let Ok(seq) = r.varint() {
                    self.block_acks += 1;
                    while let Some(&(s, t0)) = self.pending_acks.front() {
                        if s <= seq {
                            self.pending_acks.pop_front();
                            if s == seq {
                                self.block_ack_rtts_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                            }
                        } else {
                            break;
                        }
                    }
                }
            }
            pid::C_BLOCK_UPDATE | pid::C_SECTION_BLOCKS_UPDATE => {
                self.block_updates += 1;
            }
            pid::C_ADD_ENTITY if self.opts.pvp || (self.opts.launch && self.opts.bot_idx % 5 == 4) => {
                if let (Ok(eid), Ok(_uuid), Ok(_ty), Ok(ex), Ok(ey), Ok(ez)) =
                    (r.varint(), r.uuid(), r.varint(), r.f64(), r.f64(), r.f64())
                {
                    if eid != self.eid {
                        self.tracked_ents.insert(eid, [ex, ey, ez]);
                    }
                }
            }
            pid::C_MOVE_ENTITY_POS | pid::C_MOVE_ENTITY_POS_ROT if self.opts.pvp || (self.opts.launch && self.opts.bot_idx % 5 == 4) => {
                if let (Ok(eid), Ok(dx), Ok(dy), Ok(dz)) = (r.varint(), r.i16(), r.i16(), r.i16()) {
                    if let Some(p) = self.tracked_ents.get_mut(&eid) {
                        p[0] += (dx as f64) / 4096.0;
                        p[1] += (dy as f64) / 4096.0;
                        p[2] += (dz as f64) / 4096.0;
                    }
                }
            }
            pid::C_ENTITY_POSITION_SYNC if self.opts.pvp || (self.opts.launch && self.opts.bot_idx % 5 == 4) => {
                if let (Ok(eid), Ok(ex), Ok(ey), Ok(ez)) = (r.varint(), r.f64(), r.f64(), r.f64()) {
                    if eid != self.eid {
                        self.tracked_ents.insert(eid, [ex, ey, ez]);
                    }
                }
            }
            pid::C_REMOVE_ENTITIES if self.opts.pvp || (self.opts.launch && self.opts.bot_idx % 5 == 4) => {
                if let Ok(n) = r.varint() {
                    for _ in 0..n.max(0) {
                        if let Ok(eid) = r.varint() {
                            self.tracked_ents.remove(&eid);
                        }
                    }
                }
            }
            pid::C_CONTAINER_SET_CONTENT | pid::C_CONTAINER_SET_SLOT => {
                self.inv_syncs += 1;
            }
            pid::C_DAMAGE_EVENT => {
                self.damage_events += 1;
            }
            pid::C_SET_HEALTH => {
                if let Ok(hp) = r.f32() {
                    if hp <= 0.0 && (self.opts.pvp || self.opts.chaos || self.opts.elytra || self.opts.launch) {
                        self.deaths += 1;
                        self.send_pkt(wr, pid::S_CLIENT_COMMAND, |b| b.w_varint(0)).await?;
                    }
                }
            }
            pid::C_KEEP_ALIVE => {
                if let Ok(v) = r.i64() {
                    self.send_pkt(wr, pid::S_KEEP_ALIVE, |b| b.w_i64(v)).await?;
                    self.keepalives += 1;
                }
            }
            pid::C_CHUNK_BATCH_FINISHED => {
                self.send_pkt(wr, pid::S_CHUNK_BATCH_RECEIVED, |b| b.w_f32(20.0)).await?;
            }
            pid::C_SYSTEM_CHAT => {
                let text = read_text_component(&mut r).ok().flatten();
                let overlay = r.bool().unwrap_or(false);
                let shown = text.unwrap_or_else(|| "<non-text component>".into());
                if !overlay {
                    if let Some(t0) = self.pending_cmd_at {
                        // Exclude broadcast chat messages ("<botN> ...") when timing command replies.
                        if !shown.starts_with('<') {
                            self.cmd_rtts_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                            self.cmds_replied += 1;
                            self.pending_cmd_at = None;
                        }
                    }
                }
                if !self.opts.quiet {
                    println!("[{}] chat{}: {shown}", self.name, if overlay { " (actionbar)" } else { "" });
                }
            }
            pid::C_DISCONNECT => {
                let text = read_text_component(&mut r).ok().flatten().unwrap_or_else(|| "<non-text component>".into());
                if !self.opts.quiet {
                    println!("[{}] play disconnect: {text}", self.name);
                }
                self.note_once(format!("play disconnect: {text}"));
                return Ok(false);
            }
            _ => {}
        }
        Ok(true)
    }

    /// Applies a player_position packet, honouring the relative flag bits
    /// (X=1, Y=2, Z=4, Y_ROT=8, X_ROT=16). Velocity flags are ignored.
    fn apply_position(&mut self, x: f64, y: f64, z: f64, yaw: f32, pitch: f32, flags: i32) {
        let f = flags as u32;
        if f & 0x001 != 0 {
            self.x += x;
        } else {
            self.x = x;
        }
        if f & 0x002 != 0 {
            self.y += y;
        } else {
            self.y = y;
        }
        if f & 0x004 != 0 {
            self.z += z;
        } else {
            self.z = z;
        }
        if f & 0x008 != 0 {
            self.yaw += yaw;
        } else {
            self.yaw = yaw;
        }
        if f & 0x010 != 0 {
            self.pitch += pitch;
        } else {
            self.pitch = pitch;
        }
    }

    /// Sends the next queued --cmd and schedules the one after it.
    async fn fire_cmd(&mut self, wr: &mut OwnedWriteHalf) -> Result<()> {
        let Some(c) = self.cmds.pop_front() else {
            self.next_cmd_at = None;
            return Ok(());
        };
        println!("[{}] sending command: /{c}", self.name);
        // command marker in the chat dump (record id u32::MAX) to group replies
        if let Ok(dir) = std::env::var("RINE_DUMP_DIR") {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(format!("{dir}/{}-chat.bin", self.name)) {
                let _ = f.write_all(&u32::MAX.to_le_bytes());
                let _ = f.write_all(&(c.len() as u32).to_le_bytes());
                let _ = f.write_all(c.as_bytes());
            }
        }
        self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str(&c)).await?;
        let gap = std::env::var("RINE_CMD_GAP_MS").ok().and_then(|v| v.parse().ok()).map(Duration::from_millis).unwrap_or(CMD_GAP);
        self.next_cmd_at = (!self.cmds.is_empty()).then(|| TokioInstant::now() + gap);
        Ok(())
    }

    /// Periodic serverbound tick end and movement (every 50 ms once teleported).
    ///
    /// Standing still, only every 20th tick carries a position (vanilla heartbeat);
    /// the other ticks send status-only packets. Vanilla kicks with
    /// invalid_player_movement when two position packets land in one server tick.
    async fn tick_move(&mut self, wr: &mut OwnedWriteHalf) -> Result<()> {
        self.move_ticks += 1;
        // Vanilla clients end every tick; the server resets its per-tick
        // "one position" guard only on this packet.
        self.send_pkt(wr, pid::S_CLIENT_TICK_END, |_| {}).await?;
        if self.opts.launch {
            return self.tick_launch(wr).await;
        }
        if self.opts.elytra {
            return self.tick_elytra(wr).await;
        }
        if self.opts.pvp {
            return self.tick_pvp(wr).await;
        }
        if self.opts.chaos {
            return self.tick_chaos(wr).await;
        }
        if self.opts.walk {
            self.x += WALK_SPEED * MOVE_INTERVAL.as_secs_f64();
        } else if self.move_ticks % 20 != 0 {
            let on_ground = 1u8;
            return self.send_pkt(wr, pid::S_MOVE_PLAYER_STATUS_ONLY, |b| b.w_u8(on_ground)).await;
        }
        let (x, y, z, yaw, pitch) = (self.x, self.y, self.z, self.yaw, self.pitch);
        self.send_pkt(wr, pid::S_MOVE_PLAYER_POS_ROT, |b| {
            b.w_f64(x);
            b.w_f64(y);
            b.w_f64(z);
            b.w_f32(yaw);
            b.w_f32(pitch);
            b.w_u8(1); // onGround
        })
        .await
    }

    /// Diverse real-gameplay stress tick: varied movement, jumping, sprinting, sneaking,
    /// swinging, hotbar cycling, digging/placing blocks (with ACK RTT), commands (with RTT), and chat.
    async fn tick_chaos(&mut self, wr: &mut OwnedWriteHalf) -> Result<()> {
        let idx = self.opts.bot_idx;
        let t = self.move_ticks;
        let phase = t.wrapping_add((idx as u32) * 7);
        let base_angle = (idx as f64) * 2.399963229728653;
        // Half orbit/zig-zag near spawn (dense tracking + block updates); half explore outward (chunk streaming).
        let (angle, speed) = if idx % 2 == 0 {
            let a = base_angle + (t as f64) * 0.045;
            let dx = self.x - self.spawn_x;
            let dz = self.z - self.spawn_z;
            let r2 = dx * dx + dz * dz;
            let dir = if r2 > 36.0 * 36.0 { (-dz).atan2(-dx) } else { a };
            (dir, if self.sprinting { 5.6 } else { WALK_SPEED })
        } else {
            let leg = ((t / 120) % 2) as f64;
            let dir = base_angle + leg * std::f64::consts::PI;
            (dir, if self.sprinting { 5.6 } else { WALK_SPEED })
        };
        let step = speed * MOVE_INTERVAL.as_secs_f64();
        self.x += angle.cos() * step;
        self.z += angle.sin() * step;
        self.yaw = ((angle.to_degrees() as f32) - 90.0).rem_euclid(360.0);
        self.pitch = ((phase as f32) * 0.15).sin() * 25.0;

        // Parabolic jump every ~22 ticks.
        let on_ground = if self.jump_tick > 0 {
            let jt = self.jump_tick as f64;
            let dy = (0.42 * jt - 0.042 * jt * jt).max(0.0);
            self.y = self.base_y + dy;
            self.jump_tick += 1;
            if self.jump_tick > 10 {
                self.jump_tick = 0;
                self.y = self.base_y;
                true
            } else {
                false
            }
        } else {
            if phase % 22 == 0 && !self.sneaking {
                self.jump_tick = 1;
            }
            self.y = self.base_y;
            true
        };

        let (x, y, z, yaw, pitch) = (self.x, self.y, self.z, self.yaw, self.pitch);
        self.send_pkt(wr, pid::S_MOVE_PLAYER_POS_ROT, |b| {
            b.w_f64(x);
            b.w_f64(y);
            b.w_f64(z);
            b.w_f32(yaw);
            b.w_f32(pitch);
            b.w_u8(u8::from(on_ground));
        })
        .await?;

        // Toggle sprint / sneak periodically.
        if phase % 40 == 5 {
            self.sprinting = !self.sprinting;
            let eid = self.eid;
            let act = if self.sprinting { 1 } else { 2 };
            self.send_pkt(wr, pid::S_PLAYER_COMMAND, |b| {
                b.w_varint(eid);
                b.w_varint(act);
                b.w_varint(0);
            })
            .await?;
            self.actions_sent += 1;
        }
        if phase % 50 == 17 {
            self.sneaking = !self.sneaking;
            let flags = if self.sneaking { 0x20u8 } else { 0u8 };
            self.send_pkt(wr, pid::S_PLAYER_INPUT, |b| b.w_u8(flags)).await?;
            self.actions_sent += 1;
        }

        // Complete pending dig after 8 ticks.
        if let Some(pos) = self.dig_pos {
            if t >= self.dig_until_tick {
                self.dig_pos = None;
                let seq = self.action_seq;
                self.action_seq = self.action_seq.wrapping_add(1);
                self.pending_acks.push_back((seq, std::time::Instant::now()));
                self.send_pkt(wr, pid::S_PLAYER_ACTION, |b| {
                    b.w_varint(2); // STOP_DESTROY_BLOCK
                    b.w_i64(pos.pack());
                    b.w_u8(1); // UP
                    b.w_varint(seq);
                })
                .await?;
                self.actions_sent += 1;
            }
        }

        // Start a dig or place action every 20 ticks (1/s per bot, staggered).
        if phase % 20 == 10 && self.dig_pos.is_none() {
            let hotbar = ((t / 20 + idx as u32) % 9) as i16;
            self.send_pkt(wr, pid::S_SET_CARRIED_ITEM, |b| b.w_i16(hotbar)).await?;
            self.send_pkt(wr, pid::S_PUNCH, |b| b.w_varint(0)).await?;
            let bx = self.x.floor() as i32 + if angle.cos() >= 0.0 { 1 } else { -1 };
            let by = (self.base_y.floor() as i32) - 1;
            let bz = self.z.floor() as i32 + if angle.sin() >= 0.0 { 1 } else { -1 };
            let pos = rine_protocol::BlockPos::new(bx, by, bz);
            let seq = self.action_seq;
            self.action_seq = self.action_seq.wrapping_add(1);
            self.pending_acks.push_back((seq, std::time::Instant::now()));
            if (t / 20 + idx as u32) % 2 == 0 {
                self.send_pkt(wr, pid::S_PLAYER_ACTION, |b| {
                    b.w_varint(0); // START_DESTROY_BLOCK
                    b.w_i64(pos.pack());
                    b.w_u8(1);
                    b.w_varint(seq);
                })
                .await?;
                self.dig_pos = Some(pos);
                self.dig_until_tick = t + 8;
            } else {
                self.send_pkt(wr, pid::S_USE_ITEM_ON, |b| {
                    b.w_varint(0); // main hand
                    b.w_i64(pos.pack());
                    b.w_varint(1); // UP face
                    b.w_f32(0.5);
                    b.w_f32(1.0);
                    b.w_f32(0.5);
                    b.w_bool(false);
                    b.w_bool(false);
                    b.w_varint(seq);
                })
                .await?;
            }
            self.actions_sent += 1;
        }

        // Command latency probe: 10% of bots (up to 50) run real commands every 2s.
        if idx % 10 == 0 && idx < 500 && phase % 40 == 25 && self.pending_cmd_at.is_none() {
            const CMDS: &[&str] = &["time query daytime", "list", "seed", "version", "difficulty", "gamerule keep_inventory"];
            let cmd = CMDS[((t / 40) as usize + idx) % CMDS.len()];
            self.pending_cmd_at = Some(std::time::Instant::now());
            self.cmds_sent += 1;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str(cmd)).await?;
        }

        // Occasional player chat broadcast (2% of bots every 5s).
        if idx % 50 == 1 && phase % 100 == 50 {
            let msg = format!("hi from {} t={t}", self.name);
            self.send_pkt(wr, pid::S_CHAT, |b| b.w_str(&msg)).await?;
            self.actions_sent += 1;
        }
        Ok(())
    }

    /// High-speed Elytra + Firework Rocket flight workload: equips Elytra + 64 fireworks,
    /// starts Vanilla `START_FALL_FLYING` (action 6), fires fireworks via `S_USE_ITEM`, and glides
    /// outward at ~32 blocks/s across chunks to stress high-speed chunk streaming & generation.
    async fn tick_elytra(&mut self, wr: &mut OwnedWriteHalf) -> Result<()> {
        let idx = self.opts.bot_idx;
        let t = self.move_ticks;
        let phase = t.wrapping_add((idx as u32) * 5);
        if !self.elytra_ready {
            self.elytra_ready = true;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str("item replace entity @s armor.chest with minecraft:elytra")).await?;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str("give @s minecraft:firework_rocket 64")).await?;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str("tp @s ~ 160 ~")).await?;
            self.send_pkt(wr, pid::S_SET_CARRIED_ITEM, |b| b.w_i16(0)).await?;
            self.base_y = 160.0;
            self.y = 160.0;
            return Ok(());
        }
        if !self.elytra_gliding && t >= 4 {
            self.elytra_gliding = true;
            let eid = self.eid;
            self.send_pkt(wr, pid::S_PLAYER_COMMAND, |b| {
                b.w_varint(eid);
                b.w_varint(6); // START_FALL_FLYING
                b.w_varint(0);
            })
            .await?;
            self.actions_sent += 1;
        }
        let angle = (idx as f64) * 2.399963229728653;
        // ~32 blocks/s firework-boosted Elytra cruise (1.6 blocks/tick = 2 chunks/s per bot).
        let speed = if self.elytra_gliding { 1.6 } else { 0.0 };
        self.x += angle.cos() * speed;
        self.z += angle.sin() * speed;
        self.y = 155.0 + ((phase as f64) * 0.12).sin() * 12.0;
        self.yaw = ((angle.to_degrees() as f32) - 90.0).rem_euclid(360.0);
        self.pitch = ((phase as f32) * 0.12).cos() * 15.0;
        let (x, y, z, yaw, pitch) = (self.x, self.y, self.z, self.yaw, self.pitch);
        self.send_pkt(wr, pid::S_MOVE_PLAYER_POS_ROT, |b| {
            b.w_f64(x);
            b.w_f64(y);
            b.w_f64(z);
            b.w_f32(yaw);
            b.w_f32(pitch);
            b.w_u8(0); // airborne
        })
        .await?;

        // Fire a firework rocket boost every ~30 ticks (~1.5s) while gliding.
        if self.elytra_gliding && phase % 30 == 6 {
            let seq = self.action_seq;
            self.action_seq = self.action_seq.wrapping_add(1);
            self.send_pkt(wr, pid::S_USE_ITEM, |b| {
                b.w_varint(0); // main hand
                b.w_varint(seq);
                b.w_f32(yaw);
                b.w_f32(pitch);
            })
            .await?;
            self.fireworks_used += 1;
            self.actions_sent += 1;
        }

        // Command RTT probe from 10% of bots (up to 50) every 2s.
        if idx % 10 == 0 && idx < 500 && t >= 20 && phase % 40 == 25 && self.pending_cmd_at.is_none() {
            const CMDS: &[&str] = &["time query daytime", "list", "seed", "version", "difficulty"];
            let cmd = CMDS[((t / 40) as usize + idx) % CMDS.len()];
            self.pending_cmd_at = Some(std::time::Instant::now());
            self.cmds_sent += 1;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str(cmd)).await?;
        }
        Ok(())
    }

    /// Dense PvP arena workload: bots sprint, jump, strafe inside a 22-block spawn arena,
    /// face nearby tracked targets, swing (`S_PUNCH`), attack (`S_ATTACK`), take damage/knockback,
    /// and auto-respawn on death (`S_CLIENT_COMMAND(0)`).
    async fn tick_pvp(&mut self, wr: &mut OwnedWriteHalf) -> Result<()> {
        let idx = self.opts.bot_idx;
        let t = self.move_ticks;
        let phase = t.wrapping_add((idx as u32) * 11);
        let base_angle = (idx as f64) * 2.399963229728653;

        // Find nearest tracked target in arena.
        let mut nearest: Option<(i32, f64, [f64; 3])> = None;
        for (&eid, &ep) in &self.tracked_ents {
            let dx = ep[0] - self.x;
            let dy = ep[1] - self.y;
            let dz = ep[2] - self.z;
            let d2 = dx * dx + dy * dy + dz * dz;
            if nearest.is_none_or(|(_, best, _)| d2 < best) {
                nearest = Some((eid, d2, ep));
            }
        }

        let dx_s = self.x - self.spawn_x;
        let dz_s = self.z - self.spawn_z;
        let angle = if dx_s * dx_s + dz_s * dz_s > 22.0 * 22.0 {
            (-dz_s).atan2(-dx_s)
        } else if let Some((_, d2, tp)) = nearest {
            if d2 > 2.2 * 2.2 {
                (tp[2] - self.z).atan2(tp[0] - self.x)
            } else {
                (tp[2] - self.z).atan2(tp[0] - self.x) + if idx % 2 == 0 { 1.2 } else { -1.2 }
            }
        } else {
            base_angle + (t as f64) * 0.08
        };

        let speed = if self.sprinting { 5.6 } else { WALK_SPEED };
        let step = speed * MOVE_INTERVAL.as_secs_f64();
        self.x += angle.cos() * step;
        self.z += angle.sin() * step;
        self.yaw = ((angle.to_degrees() as f32) - 90.0).rem_euclid(360.0);
        self.pitch = 0.0;

        let on_ground = if self.jump_tick > 0 {
            let jt = self.jump_tick as f64;
            let dy = (0.42 * jt - 0.042 * jt * jt).max(0.0);
            self.y = self.base_y + dy;
            self.jump_tick += 1;
            if self.jump_tick > 10 {
                self.jump_tick = 0;
                self.y = self.base_y;
                true
            } else {
                false
            }
        } else {
            if phase % 18 == 0 {
                self.jump_tick = 1;
            }
            self.y = self.base_y;
            true
        };

        let (x, y, z, yaw, pitch) = (self.x, self.y, self.z, self.yaw, self.pitch);
        self.send_pkt(wr, pid::S_MOVE_PLAYER_POS_ROT, |b| {
            b.w_f64(x);
            b.w_f64(y);
            b.w_f64(z);
            b.w_f32(yaw);
            b.w_f32(pitch);
            b.w_u8(u8::from(on_ground));
        })
        .await?;

        if phase % 30 == 3 {
            self.sprinting = !self.sprinting;
            let eid = self.eid;
            let act = if self.sprinting { 1 } else { 2 };
            self.send_pkt(wr, pid::S_PLAYER_COMMAND, |b| {
                b.w_varint(eid);
                b.w_varint(act);
                b.w_varint(0);
            })
            .await?;
            self.actions_sent += 1;
        }

        // Melee attack nearest target within 3.8 blocks every 10 ticks (0.5s).
        if phase % 10 == 4 {
            if let Some((target_eid, d2, _)) = nearest {
                if d2 <= 3.8 * 3.8 {
                    self.send_pkt(wr, pid::S_PUNCH, |b| b.w_varint(0)).await?;
                    self.send_pkt(wr, pid::S_ATTACK, |b| b.w_varint(target_eid)).await?;
                    self.attacks_sent += 1;
                    self.actions_sent += 1;
                }
            }
        }

        if idx % 10 == 0 && idx < 500 && phase % 40 == 25 && self.pending_cmd_at.is_none() {
            const CMDS: &[&str] = &["time query daytime", "list", "seed", "version", "difficulty"];
            let cmd = CMDS[((t / 40) as usize + idx) % CMDS.len()];
            self.pending_cmd_at = Some(std::time::Instant::now());
            self.cmds_sent += 1;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str(cmd)).await?;
        }
        Ok(())
    }

    async fn send_inv_click(&mut self, wr: &mut OwnedWriteHalf, slot: i16, button: i8, mode: i32) -> Result<()> {
        self.send_pkt(wr, pid::S_CONTAINER_CLICK, |b| {
            b.w_varint(0); // player inventory window
            b.w_varint(0); // state_id (server applies and resyncs)
            b.w_i16(slot);
            b.w_i8(button);
            b.w_varint(mode);
            b.w_varint(0); // 0 changed slot hashes
            b.w_bool(false); // empty carried stack
        })
        .await?;
        self.crafts_sent += 1;
        self.actions_sent += 1;
        Ok(())
    }

    /// Day-1 Survival Server Opening workload: 5 simultaneous player cohorts scattering radially
    /// from spawn in 360 degrees across fresh chunks:
    /// 0: Explorers (sprint-jumping outward into ungenerated chunks)
    /// 1: Crafters (2x2 inventory crafting oak_log -> planks -> sticks / crafting_table)
    /// 2: Gatherers / Miners (breaking blocks with ACK RTT, sneaking, swinging)
    /// 3: Builders (placing cobblestone/planks with ACK RTT, hotbar cycling)
    /// 4: Spawn Fighters & Social (roaming 45b ring, PvP/mob combat, chat, commands)
    async fn tick_launch(&mut self, wr: &mut OwnedWriteHalf) -> Result<()> {
        let idx = self.opts.bot_idx;
        let role = idx % 5;
        let t = self.move_ticks;
        let phase = t.wrapping_add((idx as u32) * 7);
        let base_angle = (idx as f64) * 2.399963229728653;

        // Server admin (bot0) distributes a small starter kit twice (for early & late joiners) so crafters/builders have real logs & cobble.
        if idx == 0 && (t == 4 || t == 65 || t == 140) {
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str("give @a minecraft:oak_log 16")).await?;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str("give @a minecraft:cobblestone 32")).await?;
        }

        // Movement: roles 0..3 disperse radially outward from spawn into fresh chunks; role 4 roams a 45b spawn ring.
        let (angle, speed) = match role {
            0 => (base_angle + ((t as f64) * 0.02).sin() * 0.25, 6.8), // explorer sprint-jumping outward
            1 => {
                // crafters run out first, slow slightly while opening inventory to craft
                let crafting_pause = t > 25 && (phase % 32) < 8;
                (base_angle + ((t as f64) * 0.03).sin() * 0.35, if crafting_pause { 1.2 } else { 5.4 })
            }
            2 | 3 => (base_angle + ((t as f64) * 0.04).cos() * 0.4, if self.sprinting { 5.6 } else { WALK_SPEED }),
            _ => {
                let dx_s = self.x - self.spawn_x;
                let dz_s = self.z - self.spawn_z;
                let dir = if dx_s * dx_s + dz_s * dz_s > 45.0 * 45.0 {
                    (-dz_s).atan2(-dx_s)
                } else {
                    base_angle + (t as f64) * 0.055
                };
                (dir, if self.sprinting { 5.6 } else { WALK_SPEED })
            }
        };

        let step = speed * MOVE_INTERVAL.as_secs_f64();
        self.x += angle.cos() * step;
        self.z += angle.sin() * step;
        self.yaw = ((angle.to_degrees() as f32) - 90.0).rem_euclid(360.0);
        self.pitch = ((phase as f32) * 0.14).sin() * 20.0;

        let jump_period = if role == 0 { 14 } else { 24 };
        let on_ground = if self.jump_tick > 0 {
            let jt = self.jump_tick as f64;
            let dy = (0.42 * jt - 0.042 * jt * jt).max(0.0);
            self.y = self.base_y + dy;
            self.jump_tick += 1;
            if self.jump_tick > 10 {
                self.jump_tick = 0;
                self.y = self.base_y;
                true
            } else {
                false
            }
        } else {
            if phase % jump_period == 0 {
                self.jump_tick = 1;
            }
            true
        };

        let (x, y, z, yaw, pitch) = (self.x, self.y, self.z, self.yaw, self.pitch);
        self.send_pkt(wr, pid::S_MOVE_PLAYER_POS_ROT, |b| {
            b.w_f64(x);
            b.w_f64(y);
            b.w_f64(z);
            b.w_f32(yaw);
            b.w_f32(pitch);
            b.w_u8(u8::from(on_ground));
        })
        .await?;

        // Toggle sprint naturally
        if phase % 28 == 2 {
            self.sprinting = !self.sprinting;
            let eid = self.eid;
            let act = if self.sprinting { 1 } else { 2 };
            self.send_pkt(wr, pid::S_PLAYER_COMMAND, |b| {
                b.w_varint(eid);
                b.w_varint(act);
                b.w_varint(0);
            })
            .await?;
            self.actions_sent += 1;
        }

        // Role-specific Day-1 survival actions
        match role {
            0 => {
                // Explorer: cycle hotbar & swing while scouting new chunks
                if phase % 20 == 5 {
                    let slot = ((phase / 20) % 9) as i16;
                    self.send_pkt(wr, pid::S_SET_CARRIED_ITEM, |b| b.w_i16(slot)).await?;
                    self.actions_sent += 1;
                }
            }
            1 => {
                // Crafter: real 2x2 inventory crafting sequence (oak_log -> oak_planks -> sticks)
                if t >= 15 {
                    match phase % 32 {
                        0 => self.send_inv_click(wr, 36, 0, 0).await?, // pick oak_log from hotbar 0
                        2 => self.send_inv_click(wr, 1, 1, 0).await?,  // place 1 log in craft grid[0]
                        3 => self.send_inv_click(wr, 36, 0, 0).await?, // put rest back in hotbar 0
                        4 => self.send_inv_click(wr, 0, 0, 1).await?,  // shift-click craft output -> 4 planks!
                        6 => {
                            self.send_pkt(wr, pid::S_CONTAINER_CLOSE, |b| b.w_varint(0)).await?;
                            self.actions_sent += 1;
                        }
                        16 => self.send_inv_click(wr, 38, 0, 0).await?, // pick planks from hotbar 2
                        18 => self.send_inv_click(wr, 1, 1, 0).await?,  // grid top-left
                        19 => self.send_inv_click(wr, 3, 1, 0).await?,  // grid bottom-left -> 4 sticks!
                        20 => self.send_inv_click(wr, 38, 0, 0).await?, // return remaining planks
                        21 => self.send_inv_click(wr, 0, 0, 1).await?,  // shift-click craft output -> sticks!
                        23 => {
                            self.send_pkt(wr, pid::S_CONTAINER_CLOSE, |b| b.w_varint(0)).await?;
                            self.actions_sent += 1;
                        }
                        _ => {}
                    }
                }
            }
            2 => {
                // Gatherer / Miner: finish active dig or start digging nearby block
                if let Some(pos) = self.dig_pos {
                    if t >= self.dig_until_tick {
                        let seq = self.action_seq;
                        self.action_seq = self.action_seq.wrapping_add(1);
                        self.pending_acks.push_back((seq, std::time::Instant::now()));
                        self.send_pkt(wr, pid::S_PLAYER_ACTION, |b| {
                            b.w_varint(2); // STOP_DESTROY_BLOCK
                            b.w_i64(pos.pack());
                            b.w_u8(1);
                            b.w_varint(seq);
                        })
                        .await?;
                        self.dig_pos = None;
                        self.actions_sent += 1;
                    }
                } else if phase % 18 == 6 {
                    let bx = (self.x + angle.cos() * 2.0).floor() as i32;
                    let by = (self.base_y.floor() as i32) - 1;
                    let bz = (self.z + angle.sin() * 2.0).floor() as i32;
                    let pos = rine_protocol::BlockPos::new(bx, by, bz);
                    let seq = self.action_seq;
                    self.action_seq = self.action_seq.wrapping_add(1);
                    self.pending_acks.push_back((seq, std::time::Instant::now()));
                    self.send_pkt(wr, pid::S_PUNCH, |b| b.w_varint(0)).await?;
                    self.send_pkt(wr, pid::S_PLAYER_ACTION, |b| {
                        b.w_varint(0); // START_DESTROY_BLOCK
                        b.w_i64(pos.pack());
                        b.w_u8(1);
                        b.w_varint(seq);
                    })
                    .await?;
                    self.dig_pos = Some(pos);
                    self.dig_until_tick = t + 7;
                    self.actions_sent += 1;
                }
            }
            3 => {
                // Builder: hold cobblestone (slot 1) and place blocks along path
                if t == 12 {
                    self.send_pkt(wr, pid::S_SET_CARRIED_ITEM, |b| b.w_i16(1)).await?;
                }
                if t >= 15 && phase % 16 == 8 {
                    let bx = (self.x + angle.cos() * 2.0).floor() as i32;
                    let by = (self.base_y.floor() as i32) - 1;
                    let bz = (self.z + angle.sin() * 2.0).floor() as i32;
                    let pos = rine_protocol::BlockPos::new(bx, by, bz);
                    let seq = self.action_seq;
                    self.action_seq = self.action_seq.wrapping_add(1);
                    self.pending_acks.push_back((seq, std::time::Instant::now()));
                    self.send_pkt(wr, pid::S_USE_ITEM_ON, |b| {
                        b.w_varint(0);
                        b.w_i64(pos.pack());
                        b.w_varint(1); // UP face
                        b.w_f32(0.5);
                        b.w_f32(1.0);
                        b.w_f32(0.5);
                        b.w_bool(false);
                        b.w_bool(false);
                        b.w_varint(seq);
                    })
                    .await?;
                    self.actions_sent += 1;
                }
            }
            _ => {
                // Spawn skirmisher & social: melee attack nearby targets + occasional chat
                if phase % 12 == 4 {
                    let mut nearest: Option<(i32, f64)> = None;
                    for (&eid, &ep) in &self.tracked_ents {
                        let d2 = (ep[0] - self.x).powi(2) + (ep[1] - self.y).powi(2) + (ep[2] - self.z).powi(2);
                        if d2 <= 3.8 * 3.8 && nearest.is_none_or(|(_, best)| d2 < best) {
                            nearest = Some((eid, d2));
                        }
                    }
                    if let Some((target_eid, _)) = nearest {
                        self.send_pkt(wr, pid::S_PUNCH, |b| b.w_varint(0)).await?;
                        self.send_pkt(wr, pid::S_ATTACK, |b| b.w_varint(target_eid)).await?;
                        self.attacks_sent += 1;
                        self.actions_sent += 1;
                    }
                }
                if idx % 25 == 4 && phase % 100 == 50 {
                    let msg = format!("gl hf from {}!", self.name);
                    self.send_pkt(wr, pid::S_CHAT, |b| b.w_str(&msg)).await?;
                    self.actions_sent += 1;
                }
            }
        }

        // Command latency probe (non-OP commands from 10% of bots up to 50)
        if idx % 10 == 0 && idx < 500 && t >= 15 && phase % 40 == 25 && self.pending_cmd_at.is_none() {
            const CMDS: &[&str] = &["list", "version", "time query daytime", "seed", "difficulty"];
            let cmd = CMDS[((t / 40) as usize + idx) % CMDS.len()];
            self.pending_cmd_at = Some(std::time::Instant::now());
            self.cmds_sent += 1;
            self.send_pkt(wr, pid::S_CHAT_COMMAND, |b| b.w_str(cmd)).await?;
        }
        Ok(())
    }

    fn report(&self) -> Report {
        Report {
            name: self.name.clone(),
            state: self.state,
            registries: self.registries,
            registry_log: self.registry_log.clone(),
            tag_registries: self.tag_registries,
            tags: self.tags,
            chunks: self.chunks,
            parse_errors: self.ctx.stats.error_count,
            keepalives: self.keepalives,
            bytes: self.bytes_rx,
            first_chunk_non_air: self.first_chunk_non_air,
            play_secs: self.play_started.map_or(0.0, |t| t.elapsed().as_secs_f64()),
            join_ms: self.join_ms,
            block_acks: self.block_acks,
            block_updates: self.block_updates,
            cmds_sent: self.cmds_sent,
            cmds_replied: self.cmds_replied,
            actions_sent: self.actions_sent,
            fireworks_used: self.fireworks_used,
            attacks_sent: self.attacks_sent,
            damage_events: self.damage_events,
            deaths: self.deaths,
            crafts_sent: self.crafts_sent,
            inv_syncs: self.inv_syncs,
            block_ack_rtts_ms: self.block_ack_rtts_ms.clone(),
            cmd_rtts_ms: self.cmd_rtts_ms.clone(),
            note: self.note.clone(),
            stats: self.ctx.stats.clone(),
        }
    }
}

/// Reads a player_position body: teleport id, position, delta, rotation, flags.
fn read_position(body: &[u8]) -> Option<(i32, f64, f64, f64, f32, f32, i32)> {
    let mut r = Reader::new(body);
    let tp = r.varint().ok()?;
    let (x, y, z) = (r.f64().ok()?, r.f64().ok()?, r.f64().ok()?);
    // delta movement (3 x f64), not used by the bot
    r.bytes(24).ok()?;
    let yaw = r.f32().ok()?;
    let pitch = r.f32().ok()?;
    let flags = r.i32().ok()?;
    Some((tp, x, y, z, yaw, pitch, flags))
}

/// Prints the play login packet (spec 02 section 1). Validation has already
/// checked the layout; this only formats the fields.
fn print_login(name: &str, r: &mut Reader) -> Result<()> {
    let entity_id = r.i32()?;
    let hardcore = r.bool()?;
    let nlevels = usize::try_from(r.varint()?)?;
    let mut levels = Vec::with_capacity(nlevels);
    for _ in 0..nlevels {
        levels.push(r.string(32767)?);
    }
    let max_players = r.varint()?;
    let view_distance = r.varint()?;
    let sim_distance = r.varint()?;
    let reduced_debug = r.bool()?;
    let death_screen = r.bool()?;
    let limited_crafting = r.bool()?;
    // CommonPlayerSpawnInfo
    let dim_type = r.varint()?;
    let dimension = r.string(32767)?;
    let seed = r.i64()?;
    let gamemode = r.varint()?;
    let prev_gamemode = r.varint()?;
    let is_debug = r.bool()?;
    let is_flat = r.bool()?;
    let last_death = if r.bool()? {
        let d = r.string(32767)?;
        let p = rine_protocol::BlockPos::unpack(r.i64()?);
        format!("{d} {},{},{}", p.x, p.y, p.z)
    } else {
        "none".to_string()
    };
    let portal_cooldown = r.varint()?;
    let sea_level = r.varint()?;
    let online_mode = r.bool()?;
    let enforces_secure_chat = r.bool()?;
    let prev = if prev_gamemode == 0 { "none".to_string() } else { (prev_gamemode - 1).to_string() };
    println!(
        "[{name}] login: entity_id={entity_id} hardcore={hardcore} levels={levels:?} max_players={max_players} \
         view_distance={view_distance} sim_distance={sim_distance} reduced_debug={reduced_debug} \
         death_screen={death_screen} limited_crafting={limited_crafting} dim_type={dim_type} dimension={dimension} \
         seed={seed} gamemode={gamemode} prev_gamemode={prev} debug={is_debug} flat={is_flat} \
         last_death={last_death} portal_cooldown={portal_cooldown} sea_level={sea_level} \
         online_mode={online_mode} secure_chat={enforces_secure_chat}"
    );
    Ok(())
}

impl Bot {
    async fn run_session(&mut self, addr: &str, seconds: f64, shared_deadline: Option<TokioInstant>) -> Result<()> {
        let (host, port_str) = addr.rsplit_once(':').context("address must be host:port")?;
        let port: u16 = port_str.parse().context("bad port")?;

        self.connect_started = std::time::Instant::now();
        let stream = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect(addr))
            .await
            .context("connect timeout")??;
        stream.set_nodelay(true)?;
        let (mut rd, mut wr) = stream.into_split();

        let deadline = shared_deadline.unwrap_or_else(|| TokioInstant::now() + Duration::from_secs_f64(seconds));
        let sleep = tokio::time::sleep_until(deadline);
        tokio::pin!(sleep);
        let mut ticker = tokio::time::interval(MOVE_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);

        self.send_pkt(&mut wr, 0, |b| {
            b.w_varint(rine_protocol::PROTOCOL_VERSION);
            b.w_str(host);
            b.w_u16(port);
            b.w_varint(2); // intent: LOGIN
        })
        .await?;
        self.state = State::Login;

        let name = self.name.clone();
        self.send_pkt(&mut wr, lid::S_HELLO, |b| {
            b.w_str(&name);
            b.w_uuid(Uuid::new_v4());
        })
        .await?;

        let mut buf = BytesMut::with_capacity(16 * 1024);
        loop {
            // Deadline for the next queued command; far away when none is pending.
            let cmd_at = self
                .next_cmd_at
                .unwrap_or_else(|| TokioInstant::now() + Duration::from_secs(86_400));
            let cmd_sleep = tokio::time::sleep_until(cmd_at);
            tokio::pin!(cmd_sleep);
            tokio::select! {
                res = rd.read_buf(&mut buf) => {
                    let n = res?;
                    if n == 0 {
                        self.note_once("connection closed by server".to_string());
                        break;
                    }
                    self.bytes_rx += n as u64;
                    if let Some(c) = &mut self.dec_cipher {
                        c.decrypt(&mut buf);
                    }
                    self.dec.feed(&buf);
                    buf.clear();
                    while let Some(pkt) = self.dec.next()? {
                        let id = Reader::new(&pkt).varint().unwrap_or(-1);
                        let st = self.state;
                        let keep = self
                            .on_packet(&mut wr, &pkt)
                            .await
                            .with_context(|| format!("{st:?} packet id={id} len={}", pkt.len()))?;
                        if !keep {
                            return Ok(());
                        }
                    }
                }
                _ = ticker.tick(), if self.state == State::Play && self.teleported => {
                    self.tick_move(&mut wr).await?;
                }
                _ = &mut cmd_sleep, if self.next_cmd_at.is_some() => {
                    self.fire_cmd(&mut wr).await?;
                }
                _ = &mut sleep => break,
            }
        }
        Ok(())
    }
}

/// Runs one bot until `seconds` elapse (or `shared_deadline`) or the server disconnects it.
pub async fn run_bot(
    addr: String,
    name: String,
    opts: BotOpts,
    seconds: f64,
    shared_deadline: Option<TokioInstant>,
) -> Report {
    let mut bot = Bot::new(name, opts);
    if let Err(e) = bot.run_session(&addr, seconds, shared_deadline).await {
        bot.note_once(format!("error: {e:#}"));
    }
    bot.report()
}
