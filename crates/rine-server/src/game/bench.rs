//! Headless TNT benchmark. Drives the real game loop without sockets. Joins
//! are queued on the new-player channel and leaves flip the client's alive
//! flag, so both run inside `do_tick` exactly as on the server. Viewers are
//! fake clients whose outbound queue is drained by a thread.
//!
//! Run (release, prints percentiles):
//!   cargo test --release -p rine-server bench_tnt -- --ignored --nocapture
//!
//! Environment:
//!   RINE_BENCH_TNT        primed TNT in a dense cube (default 1000)
//!   RINE_BENCH_VIEWERS    fake clients joining at tick 0 (default 1)
//!   RINE_BENCH_WARM       1: wait for the viewers' chunks before spawning TNT
//!   RINE_BENCH_LEAVE_AT   tick at which every client leaves
//!   RINE_BENCH_REJOIN_AT  tick at which the clients join again (timed)
//!   RINE_BENCH_MAX_TICKS  tick cap (default 100000)
//!   RINE_BENCH_MAX_SECS   wall-clock cap in seconds (default 600)

use super::*;
use crate::config::Config;
use crate::net::{offline_uuid, ClientInfo, NewPlayer, Out, Shared};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering as AO};
use std::sync::Arc;
use std::time::Instant;

fn env_usize(key: &str, default: usize) -> usize {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// Counters for one fake client; `alive` is what the server reads to leave.
struct Viewer {
    frames: Arc<AtomicU64>,
    bytes: Arc<AtomicU64>,
    alive: Arc<AtomicBool>,
}

/// A fake client: its outbound channel is drained on a thread, so the game
/// loop never blocks on it. Returns the NewPlayer to queue for `join`.
fn fake_client(name: &str, inbound: crossbeam_channel::Receiver<bytes::BytesMut>) -> (NewPlayer, Viewer) {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
    let frames = Arc::new(AtomicU64::new(0));
    let bytes = Arc::new(AtomicU64::new(0));
    let backlog = Arc::new(AtomicUsize::new(0));
    let alive = Arc::new(AtomicBool::new(true));
    let (f2, b2, bl2) = (frames.clone(), bytes.clone(), backlog.clone());
    // the "socket": reads everything at once, like a fast client
    std::thread::spawn(move || {
        while let Some(o) = rx.blocking_recv() {
            if let Out::Batch(v) = o {
                let n: usize = v.iter().map(|b| b.len()).sum();
                f2.fetch_add(v.len() as u64, AO::Relaxed);
                b2.fetch_add(n as u64, AO::Relaxed);
                bl2.fetch_sub(n, AO::Relaxed);
            }
        }
    });
    let np = NewPlayer {
        uuid: offline_uuid(name),
        name: name.to_string(),
        properties: Vec::new(),
        info: ClientInfo { view_distance: 10, ..Default::default() },
        addr: "127.0.0.1:1".parse().unwrap(),
        inbound,
        outbound: tx,
        alive: alive.clone(),
        backlog,
        saved: None,
    };
    (np, Viewer { frames, bytes, alive })
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

fn tnt_alive(g: &Game) -> usize {
    g.entities.list.iter().filter(|e| !e.removed && matches!(e.kind, entity::Kind::Tnt { .. })).count()
}

/// A game with the spawn area generated.
fn setup(dir: &std::path::Path) -> Game {
    setup_with_veg(dir, true)
}

fn setup_with_veg(dir: &std::path::Path, vanilla_vegetation: bool) -> Game {
    rine_data::init();
    let config = Config {
        world_dir: dir.to_string_lossy().into_owned(),
        plugins_dir: dir.join("plugins").to_string_lossy().into_owned(),
        vanilla_vegetation,
        generate_structures: vanilla_vegetation,
        ..Config::default()
    };
    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let shared = Arc::new(Shared { config, online: AtomicUsize::new(0), new_players: new_tx, wake: wake_tx, config_frames: Vec::new() });
    let running = Arc::new(AtomicBool::new(true));
    let mut game = Game::new(shared, new_rx, wake_rx, running);
    // pre-generate the spawn area (what `run` does before the first join)
    let sc = rine_world::ChunkPos::of_block(game.spawn[0] as i32, game.spawn[2] as i32);
    let r = 8;
    for dx in -r..=r {
        for dz in -r..=r {
            game.world.request(rine_world::ChunkPos::new(sc.x + dx, sc.z + dz));
        }
    }
    while game.world.chunks.len() < ((2 * r + 1) * (2 * r + 1)) as usize {
        let tick = game.tick;
        game.world.collect_loaded(tick);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    // Wait for initial 3x3 cross-chunk lighting on the interior area so chunks stream on tick 1.
    while game.world.has_pending_light() || !game.world.chunks.get(&sc).is_some_and(|s| s.chunk.light_complete) {
        let _ = game.world.pump_light();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    game
}

fn temp_world(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rine-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Queue a join; it runs at the start of the next `do_tick`, like a real login.
fn queue_join(game: &Game, name: &str) -> Viewer {
    let (rx_tx, rx_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
    // keep the sender alive for the life of the client: a closed inbound
    // queue is not a disconnect here, but holding it keeps the bench honest
    std::mem::forget(rx_tx);
    let (np, v) = fake_client(name, rx_rx);
    game.shared.new_players.send(np).expect("join queue");
    v
}

/// Clients acknowledge chunk batches immediately, like a real client.
fn ack_all(game: &mut Game) {
    for p in game.players.iter_mut().flatten() {
        p.unacked = 0;
    }
}

/// Regression: a bulk spawn must not flood a client. One tick sends at most
/// `SPAWN_PER_TICK` entity spawns, and the tracked set stays under `MAX_TRACKED`.
#[test]
fn tracking_is_capped_per_client() {
    let dir = temp_world("cap");
    let mut game = setup(&dir);
    let _v = queue_join(&game, "bench0");
    game.do_tick();
    let n0 = game.players.iter().flatten().next().unwrap().tracked.len();
    let center = game.spawn;
    commands::spawn_tnt_cube(&mut game, center, 5000);
    game.do_tick();
    let n1 = game.players.iter().flatten().next().unwrap().tracked.len();
    let spawned_in_tick = n1.saturating_sub(n0);
    assert!(spawned_in_tick > 0, "nothing spawned");
    assert!(spawned_in_tick <= track::SPAWN_PER_TICK as usize, "one tick spawned {spawned_in_tick}");
    for _ in 0..40 {
        ack_all(&mut game);
        game.do_tick();
        game.pump();
    }
    let n = game.players.iter().flatten().next().unwrap().tracked.len();
    assert!(n <= track::MAX_TRACKED, "tracked {n}");
    assert!(n > n1, "tracking did not grow over time");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Regression: entities at the cap must not hide players from each other.
/// Two clients 4 chunks apart, 5000 TNT near the spawn point, they must see
/// each other while the entity cap is full.
#[test]
fn players_track_each_other_under_entity_load() {
    let dir = temp_world("players");
    let mut game = setup(&dir);
    let _a = queue_join(&game, "bench0");
    let _b = queue_join(&game, "bench1");
    game.do_tick();
    assert_eq!(game.players.iter().flatten().count(), 2, "both clients joined");
    let center = game.spawn;
    // move the second client 64 blocks east (4 chunks)
    if let Some(p) = game.players.iter_mut().flatten().nth(1) {
        p.teleport(center[0] + 64.0, center[1], center[2], 0.0, 0.0);
    }
    commands::spawn_tnt_cube(&mut game, center, 5000);
    let (ea, eb) = {
        let mut it = game.players.iter().flatten();
        let a = it.next().unwrap().eid;
        let b = it.next().unwrap().eid;
        (a, b)
    };
    let mut seen = false;
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    while Instant::now() < deadline {
        ack_all(&mut game);
        game.do_tick();
        game.pump();
        let a_sees_b = game.players.iter().flatten().any(|p| p.eid == ea && p.tracked.contains(&eb));
        let b_sees_a = game.players.iter().flatten().any(|p| p.eid == eb && p.tracked.contains(&ea));
        if a_sees_b && b_sees_a {
            seen = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(seen, "players do not see each other while the entity cap is full");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn bench_tnt() {
    let n_tnt = env_usize("RINE_BENCH_TNT", 1000);
    let viewers = env_usize("RINE_BENCH_VIEWERS", 1);
    let max_ticks = env_usize("RINE_BENCH_MAX_TICKS", 100_000) as u64;
    let max_secs = env_usize("RINE_BENCH_MAX_SECS", 600) as u64;
    let leave_at = env_usize("RINE_BENCH_LEAVE_AT", usize::MAX) as u64;
    let rejoin_at = env_usize("RINE_BENCH_REJOIN_AT", usize::MAX) as u64;

    let dir = temp_world("bench");
    let t = Instant::now();
    let mut game = setup(&dir);
    println!("spawn area generated in {:?}", t.elapsed());

    let mut view: Vec<Viewer> = Vec::new();
    for i in 0..viewers {
        view.push(queue_join(&game, &format!("bench{i}")));
    }
    game.do_tick();
    if env_usize("RINE_BENCH_WARM", 0) == 1 {
        // wait until the viewers' chunk streaming has finished generating
        let mut last = 0;
        let mut stable = 0;
        let t = Instant::now();
        while stable < 40 && t.elapsed().as_secs() < 120 {
            ack_all(&mut game);
            let tick = game.tick;
            game.world.collect_loaded(tick);
            game.do_tick();
            if game.world.chunks.len() == last {
                stable += 1;
            } else {
                stable = 0;
                last = game.world.chunks.len();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        println!("warm: {} chunks in {:?}", game.world.chunks.len(), t.elapsed());
    }

    let center = game.spawn;
    let t = Instant::now();
    let spawned = commands::spawn_tnt_cube(&mut game, center, n_tnt);
    println!("spawn {spawned} TNT: {:?}", t.elapsed());

    let mut tick_ms: Vec<f64> = Vec::new();
    let mut pump_ms: Vec<f64> = Vec::new();
    let mut worst: (f64, u64) = (0.0, 0);
    let mut join_ms = 0.0f64;
    let mut leave_ms = 0.0f64;
    let wall = Instant::now();
    let mut ticks = 0u64;
    let mut last_frames = vec![0u64; viewers];
    let mut max_frames_tick = vec![0u64; viewers];
    let mut capped = false;
    while ticks < max_ticks {
        if ticks == leave_at {
            for v in &view {
                v.alive.store(false, AO::Relaxed);
            }
        }
        if ticks == rejoin_at {
            for i in 0..viewers {
                view.push(queue_join(&game, &format!("bench{i}r")));
                last_frames.push(0);
                max_frames_tick.push(0);
            }
        }
        ack_all(&mut game);
        let players_before = game.players.iter().flatten().count();
        let t = Instant::now();
        game.do_tick();
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        let players_after = game.players.iter().flatten().count();
        if ticks == leave_at {
            leave_ms = ms;
        }
        if ticks == rejoin_at {
            join_ms = ms;
        }
        // a join or a leave is a tick with a changed player count; keep them
        // out of the steady-state percentiles, they are reported on their own
        let is_event = players_before != players_after;
        if !is_event {
            tick_ms.push(ms);
        }
        if ms > worst.0 {
            worst = (ms, game.tick);
        }
        for (i, v) in view.iter().enumerate() {
            let f = v.frames.load(AO::Relaxed);
            let delta = f - last_frames[i];
            last_frames[i] = f;
            max_frames_tick[i] = max_frames_tick[i].max(delta);
        }
        let t = Instant::now();
        game.pump();
        pump_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        ticks += 1;
        if wall.elapsed().as_secs() >= max_secs {
            capped = true;
            break;
        }
        let events_done = ticks > leave_at.saturating_add(0).max(rejoin_at.min(u64::MAX)) || (leave_at == u64::MAX && rejoin_at == u64::MAX);
        let done = tnt_alive(&game) == 0 && game.pending_blasts.is_empty() && ticks > 100 && events_done && (rejoin_at == u64::MAX || ticks > rejoin_at + 100);
        if done {
            break;
        }
    }
    let total = wall.elapsed();
    let mut sorted = tick_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mut psorted = pump_ms.clone();
    psorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let over50 = tick_ms.iter().filter(|&&m| m > 50.0).count();
    if leave_at != u64::MAX {
        println!("leave tick {leave_at}: {leave_ms:.1} ms");
    }
    if rejoin_at != u64::MAX {
        println!("join tick {rejoin_at}: {join_ms:.1} ms");
    }
    println!(
        "RESULT tnt={spawned} viewers={viewers} ticks={ticks} capped={capped} wall={:.2}s tick_ms p50={:.2} p90={:.2} p99={:.2} max={:.1} (tick {}) over50ms={over50} pump_ms p50={:.2} p99={:.2} max={:.1}",
        total.as_secs_f64(),
        percentile(&sorted, 0.5),
        percentile(&sorted, 0.9),
        percentile(&sorted, 0.99),
        worst.0,
        worst.1,
        percentile(&psorted, 0.5),
        percentile(&psorted, 0.99),
        psorted.last().copied().unwrap_or(0.0),
    );
    for (i, v) in view.iter().enumerate() {
        println!("viewer {i}: frames {} bytes {} max_frames_in_tick {}", v.frames.load(AO::Relaxed), v.bytes.load(AO::Relaxed), max_frames_tick[i]);
    }
    println!("final: entities {} pending_blasts {} chunks {}", game.entities.list.len(), game.pending_blasts.len(), game.world.chunks.len());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn streaming_picks_up_late_chunks_without_global_dirty() {
    let dir = temp_world("late-stream");
    let mut game = setup_with_veg(&dir, false);
    let sc = rine_world::ChunkPos::of_block(game.spawn[0] as i32, game.spawn[2] as i32);
    let target = rine_world::ChunkPos::new(sc.x + 9, sc.z);
    assert!(!game.world.chunks.contains_key(&target));

    let _v = queue_join(&game, "late0");
    let deadline = Instant::now() + std::time::Duration::from_secs(30);
    while Instant::now() < deadline {
        ack_all(&mut game);
        game.do_tick();
        if game.players[0].as_ref().is_some_and(|p| p.loaded.contains(&target) && p.queue.is_empty()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let p = game.players[0].as_ref().expect("player 0 present");
    assert!(p.loaded.contains(&target), "late chunk {target:?} was not streamed to player");
    assert!(p.queue.is_empty(), "player queue should drain completely");

    // Loading a far unrelated chunk must not dirty existing settled players.
    let far = rine_world::ChunkPos::new(sc.x + 120, sc.z + 120);
    game.world.request(far);
    let deadline2 = Instant::now() + std::time::Duration::from_secs(30);
    while Instant::now() < deadline2 && !game.world.chunks.contains_key(&far) {
        game.do_tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(game.world.chunks.contains_key(&far));
    let p = game.players[0].as_ref().expect("player 0 present");
    assert!(!p.stream_dirty);
    assert!(p.queue.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn bench_100_players_stream() {
    let dir = temp_world("100p");
    let mut game = setup(&dir);
    let n = 100usize;
    let _viewers: Vec<Viewer> = (0..n).map(|i| queue_join(&game, &format!("p{i:03}"))).collect();

    let mut tick_ms = Vec::new();
    let wall = Instant::now();
    for _ in 0..400 {
        ack_all(&mut game);
        let t = Instant::now();
        game.do_tick();
        tick_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        game.pump();
        let settled = game.players.iter().flatten().all(|p| p.queue.is_empty() && !p.loaded.is_empty());
        if settled && game.players.iter().flatten().count() == n {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut sorted = tick_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "100P_STREAM ticks={} wall={:.2}s p50={:.2}ms p90={:.2}ms p99={:.2}ms max={:.2}ms loaded0={}",
        tick_ms.len(),
        wall.elapsed().as_secs_f64(),
        percentile(&sorted, 0.5),
        percentile(&sorted, 0.9),
        percentile(&sorted, 0.99),
        sorted.last().copied().unwrap_or(0.0),
        game.players[0].as_ref().map_or(0, |p| p.loaded.len()),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn bench_1000_players_tick_and_move() {
    let dir = temp_world("1000p");
    let mut game = setup(&dir);
    let n = 1000usize;
    let mut rx_list = Vec::with_capacity(n);
    let mut backlogs = Vec::with_capacity(n);
    let mut keep_in = Vec::with_capacity(n);
    for i in 0..n {
        let (in_tx, in_rx) = crossbeam_channel::unbounded::<bytes::BytesMut>();
        let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<Out>();
        let backlog = Arc::new(AtomicUsize::new(0));
        let alive = Arc::new(AtomicBool::new(true));
        let np = NewPlayer {
            uuid: offline_uuid(&format!("m{i:04}")),
            name: format!("m{i:04}"),
            properties: Vec::new(),
            info: ClientInfo { view_distance: 10, ..Default::default() },
            addr: "127.0.0.1:1".parse().unwrap(),
            inbound: in_rx,
            outbound: out_tx,
            alive,
            backlog: backlog.clone(),
            saved: None,
        };
        keep_in.push(in_tx);
        rx_list.push(out_rx);
        backlogs.push(backlog);
        game.shared.new_players.send(np).expect("join queue");
    }
    let drain_all = |rx_list: &mut [tokio::sync::mpsc::UnboundedReceiver<Out>], backlogs: &[Arc<AtomicUsize>]| {
        for (rx, bl) in rx_list.iter_mut().zip(backlogs.iter()) {
            while let Ok(o) = rx.try_recv() {
                if let Out::Batch(v) = o {
                    let sum: usize = v.iter().map(|b| b.len()).sum();
                    bl.fetch_sub(sum, AO::Relaxed);
                }
            }
        }
    };

    let t_join = Instant::now();
    for _ in 0..250 {
        ack_all(&mut game);
        game.do_tick();
        drain_all(&mut rx_list, &backlogs);
        let settled = game.players.iter().flatten().all(|p| p.queue.is_empty() && !p.loaded.is_empty());
        if settled && game.players.iter().flatten().count() == n {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let join_ms = t_join.elapsed().as_secs_f64() * 1000.0;

    // Cross chunk boundary (+16 blocks X) for all 1000 players simultaneously.
    for p in game.players.iter_mut().flatten() {
        p.pos[0] += 16.0;
    }
    ack_all(&mut game);
    let t_move = Instant::now();
    game.do_tick();
    let move_ms = t_move.elapsed().as_secs_f64() * 1000.0;
    drain_all(&mut rx_list, &backlogs);

    let mut steady_ms = Vec::with_capacity(50);
    for _ in 0..50 {
        ack_all(&mut game);
        let t = Instant::now();
        game.do_tick();
        steady_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        drain_all(&mut rx_list, &backlogs);
    }
    steady_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "1000P_MOVE join_wall={:.1}ms move_tick={:.2}ms steady p50={:.2}ms p90={:.2}ms p99={:.2}ms max={:.2}ms",
        join_ms,
        move_ms,
        percentile(&steady_ms, 0.5),
        percentile(&steady_ms, 0.9),
        percentile(&steady_ms, 0.99),
        steady_ms.last().copied().unwrap_or(0.0),
    );
    drop(keep_in);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore]
fn bench_save_1000_dirty_chunks() {
    let dir = temp_world("save1000");
    let mut game = setup(&dir);
    let template = game.world.chunks.values().next().expect("spawn chunk loaded").chunk.clone();
    let sc = rine_world::ChunkPos::of_block(game.spawn[0] as i32, game.spawn[2] as i32);

    let mut samples = Vec::new();
    let mut count = 0usize;
    let mut uid = 1_000_000u64;
    'fill: for dx in -16..16 {
        for dz in -16..16 {
            let cp = rine_world::ChunkPos::new(sc.x + dx, sc.z + dz);
            if let Some(slot) = game.world.chunks.get_mut(&cp) {
                slot.chunk.dirty = true;
            } else {
                let mut c = template.clone();
                c.pos = cp;
                c.dirty = true;
                uid += 1;
                game.world.chunks.insert(cp, super::world::ChunkSlot {
                    chunk: c,
                    frame: None,
                    forget_frame: None,
                    viewers: Vec::new(),
                    idle_since: 0,
                    uid,
                });
            }
            if samples.len() < 4 {
                samples.push(cp);
            }
            count += 1;
            if count == 1000 {
                break 'fill;
            }
        }
    }

    let t0 = Instant::now();
    game.world.save_chunks();
    let snap_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert!(game.world.chunks.values().all(|s| !s.chunk.dirty), "dirty flag must clear on save_chunks");

    game.world.save_all_blocking();
    let flush_ms = t0.elapsed().as_secs_f64() * 1000.0;
    for &cp in &samples {
        assert!(game.world.store.load(cp).is_some(), "chunk {cp:?} did not reload after CoW save");
    }
    println!("SAVE_1000_DIRTY snap_ms={snap_ms:.2}ms total_flush_ms={flush_ms:.2}ms chunks={count}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn incremental_stream_matches_full_scan_on_cardinal_and_diagonal_steps() {
    let dir = temp_world("inc-stream");
    let mut game = setup(&dir);
    let _v = queue_join(&game, "inc0");

    let wait_settled = |g: &mut Game| {
        let deadline = Instant::now() + std::time::Duration::from_secs(30);
        while Instant::now() < deadline {
            ack_all(g);
            g.do_tick();
            if g.players[0].as_ref().is_some_and(|p| p.queue.is_empty() && !p.loaded.is_empty()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        panic!("streaming did not settle in time");
    };

    let check_invariants = |g: &Game, expected_min_side: usize| {
        let p = g.players[0].as_ref().unwrap();
        let c = p.center;
        let r = p.view;
        assert!(p.loaded.len() >= expected_min_side, "loaded len {}", p.loaded.len());
        for dx in -r..=r {
            for dz in -r..=r {
                let q = rine_world::ChunkPos::new(c.x + dx, c.z + dz);
                assert!(p.loaded.contains(&q), "missing expected chunk {q:?} around {c:?}");
            }
        }
        for &q in &p.loaded {
            assert!((q.x - c.x).abs() <= r + 1 && (q.z - c.z).abs() <= r + 1, "unforgotten chunk {q:?} around {c:?}");
            assert!(g.world.chunks[&q].viewers.contains(&0), "missing viewer on {q:?}");
        }
        for (q, slot) in &g.world.chunks {
            let is_loaded = p.loaded.contains(q);
            assert_eq!(slot.viewers.contains(&0), is_loaded, "viewer mismatch on {q:?}");
        }
    };

    wait_settled(&mut game);
    let r = game.players[0].as_ref().unwrap().view;
    let side = (2 * r + 1) as usize;
    check_invariants(&game, side * side);

    // Step +1 chunk X, then +1 chunk Z, then diagonal (-1, -1), then teleport +6 chunks.
    for (dcx, dcz) in [(1, 0), (0, 1), (-1, -1), (6, -4)] {
        if let Some(p) = game.players[0].as_mut() {
            p.pos[0] += (dcx * 16) as f64;
            p.pos[2] += (dcz * 16) as f64;
        }
        wait_settled(&mut game);
        check_invariants(&game, side * side);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn bounded_lookahead_and_incremental_stream_while_queue_nonempty() {
    let dir = temp_world("bounded-stream");
    let mut game = setup(&dir);
    let _v = queue_join(&game, "bd0");
    game.do_tick();
    // Raise view distance to 32 (4,225 chunks) and trigger a fresh spiral queue.
    if let Some(p) = game.players[0].as_mut() {
        p.view = 32;
        p.stream_dirty = true;
    }
    game.do_tick();
    let p = game.players[0].as_ref().unwrap();
    assert!(p.queue.len() > 3000, "expected large queue at view=32, got {}", p.queue.len());
    // Bounded lookahead must NOT request all 4,225 chunks at once.
    assert!(
        game.world.pending_count() <= 512,
        "lookahead should bound pending requests, got {}",
        game.world.pending_count()
    );

    // Step +1 chunk X while queue is still non-empty -> incremental update must keep exact square coverage.
    if let Some(p) = game.players[0].as_mut() {
        p.pos[0] += 16.0;
    }
    game.do_tick();
    let p = game.players[0].as_ref().unwrap();
    let c = p.center;
    let r = p.view;
    let mut queued = ahash::AHashSet::with_capacity(p.queue.len());
    for &q in &p.queue {
        assert!((q.x - c.x).abs() <= r && (q.z - c.z).abs() <= r, "out-of-range queued chunk {q:?} around {c:?}");
        assert!(queued.insert(q), "duplicate queued chunk {q:?}");
    }
    for dx in -r..=r {
        for dz in -r..=r {
            let q = rine_world::ChunkPos::new(c.x + dx, c.z + dz);
            assert!(
                p.loaded.contains(&q) || queued.contains(&q),
                "missing chunk {q:?} after incremental step while queue non-empty"
            );
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}
