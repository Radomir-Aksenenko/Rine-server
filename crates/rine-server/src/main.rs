//! Rine: Minecraft Java Edition 26.3 server.

mod advancements;
mod combat_data;
mod components;
pub(crate) use components::potion;
pub(crate) use components::stats;
mod config;
mod game;
pub(crate) use game::entity::ai::systems::trading;
mod item_drops;
mod item_use;
mod net;
pub(crate) use net::usercache;
mod out;
mod playerdata;
mod stack;
mod stonecutter;
mod suggest;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();
    let t0 = std::time::Instant::now();
    rine_data::init();
    game::blocks::prepare_feature_growth();
    let (config, from_properties) = config::Config::load_auto("rine.toml", "server.properties");
    let eula_path = std::path::Path::new(config::Eula::FILE_NAME);
    if from_properties || eula_path.is_file() || std::env::var_os("RINE_CHECK_EULA").is_some() {
        let eula = config::Eula::load_or_create(eula_path);
        if !eula.has_agreed() {
            tracing::warn!("You need to agree to the EULA in order to run the server. Go to eula.txt for more info.");
            return Ok(());
        }
    }
    let _session_lock = rine_world::level::SessionLock::acquire(std::path::Path::new(&config.world_dir))?;
    usercache::init(std::path::PathBuf::from(usercache::FILE_NAME));
    out::THRESHOLD.store(config.compression_threshold, Ordering::Relaxed);
    tracing::info!("data loaded in {:?}", t0.elapsed());

    let (new_tx, new_rx) = crossbeam_channel::unbounded();
    let (wake_tx, wake_rx) = crossbeam_channel::bounded::<()>(1);
    let (net_svc, mut net_handles) = net::NetServices::new(&config, wake_tx.clone())?;
    let shared = Arc::new(net::Shared {
        config: config.clone(),
        online: AtomicUsize::new(0),
        new_players: new_tx,
        wake: wake_tx,
        config_frames: net::build_config_frames_for_world(config.compression_threshold, &config.world_dir),
    });

    let running = Arc::new(AtomicBool::new(true));
    {
        let r = running.clone();
        let _ = ctrlc_hook(move || r.store(false, Ordering::Relaxed));
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("net").build()?;
    net_handles.set_runtime(rt.handle().clone());

    let game = game::Game::new(shared.clone(), new_rx, wake_rx, running.clone());
    let (console_tx, console_rx) = crossbeam_channel::unbounded::<String>();
    tracing::info!("spawn at {:?}", game.spawn);
    let game_thread = std::thread::Builder::new()
        .name("game".into())
        .spawn(move || game.run_with_net(console_rx, net_handles))?;

    let console_wake = shared.wake.clone();
    net_svc.spawn_auxiliary(&rt, &config, shared.wake.clone(), running.clone());
    rt.spawn(async move {
        if let Err(e) = net::listen(shared, net_svc).await {
            tracing::error!("listener: {e}");
            std::process::exit(1);
        }
    });
    // console: every line goes to the command dispatcher at op level 4
    std::thread::spawn(move || {
        let mut line = String::new();
        loop {
            line.clear();
            match std::io::stdin().read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let l = line.trim();
                    if !l.is_empty() {
                        if console_tx.send(l.to_string()).is_err() {
                            break;
                        }
                        let _ = console_wake.try_send(());
                    }
                }
            }
        }
    });
    let _ = game_thread.join();
    game::cmd::commands::players::flush_io();
    rt.shutdown_timeout(std::time::Duration::from_secs(1));
    Ok(())
}

fn ctrlc_hook(f: impl Fn() + Send + 'static) -> std::io::Result<()> {
    // minimal Ctrl+C: tokio signal on a helper runtime thread
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let _ = tokio::signal::ctrl_c().await;
        });
        f();
    });
    Ok(())
}
