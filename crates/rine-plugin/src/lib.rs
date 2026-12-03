//! Java plugin bridge for Rine.
//!
//! A single JVM runs on a dedicated `rine-plugin` thread. The game never calls into Java on
//! its tick path:
//!
//! * [`PluginHost::post`] queues events. [`PluginHost::tick`] hands the queue to the plugin
//!   thread without waiting, advances [`PluginScheduler`], and returns actions to apply.
//! * [`PluginHost::sync_cancel`] is the only blocking call. The game uses it only when
//!   [`PluginHost::wants_sync`] says a plugin listens to that kind, and it gives up after 50 ms.
//! * [`PluginHost::reload`] dynamically reloads plugin jars on the existing JVM thread without
//!   restarting the JVM (`Host.shutdown` -> `Host.init`).
//! * Structured JSON framing ([`api`]) preserves full Adventure / Vanilla JSON `Text` components,
//!   while staying backwards-compatible with legacy `U+0001` frames from existing jars.

pub mod api;

pub use api::{
    decode_action_wire, decode_event_json, encode_action_json, encode_event_for_jvm,
    encode_event_json, Action, CommandSender, EntitySnapshot, Event, PermissionDefault,
    PermissionStore, PluginCommandSpec, PluginConfig, PluginScheduler, Query, QueryResult,
    SyncKind,
};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use ahash::AHashMap;
use anyhow::{anyhow, Context};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use jni::objects::{JClass, JObject, JObjectArray, JString};
use jni::{jni_sig, jni_str, Env, InitArgsBuilder, JNIVersion, JValue, JavaVM};
use parking_lot::{Mutex, RwLock};

/// rine-api.jar produced by `plugin-api/build.ps1`.
static API_JAR: &[u8] = include_bytes!("../../../plugin-api/rine-api.jar");

/// How long the game waits for a synchronous plugin check.
const SYNC_TIMEOUT: Duration = Duration::from_millis(50);

/// Java home used when `JAVA_HOME` is unset or does not contain a JVM.
#[cfg(windows)]
const DEFAULT_JAVA_HOME: &str = r"C:\Program Files\Java\jdk-25.0.4";
#[cfg(not(windows))]
const DEFAULT_JAVA_HOME: &str = "/usr/lib/jvm/default";

#[cfg(windows)]
const LIBJVM_REL: &str = r"bin\server\jvm.dll";
#[cfg(target_os = "macos")]
const LIBJVM_REL: &str = "lib/server/libjvm.dylib";
#[cfg(all(not(windows), not(target_os = "macos")))]
const LIBJVM_REL: &str = "lib/server/libjvm.so";

type TabCompleterFn = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

enum Msg {
    Batch(Vec<String>),
    Sync(String, Sender<bool>),
    Reload(Vec<PathBuf>, Sender<Result<(), String>>),
    Shutdown,
}

pub struct PluginHost {
    dir: PathBuf,
    tx: Sender<Msg>,
    pending: Mutex<Vec<String>>,
    actions: Receiver<Action>,
    mask: Arc<AtomicU32>,
    commands: Arc<RwLock<Vec<String>>>,
    command_specs: RwLock<AHashMap<String, PluginCommandSpec>>,
    tab_completers: RwLock<AHashMap<String, TabCompleterFn>>,
    permissions: RwLock<PermissionStore>,
    scheduler: Mutex<PluginScheduler>,
    thread: Option<JoinHandle<()>>,
    done: Receiver<()>,
}

impl PluginHost {
    /// Starts the JVM on a dedicated thread, loads every `*.jar` in `dir`, and calls `onEnable`.
    ///
    /// Returns `Ok(None)` if `dir` has no jars or no JVM can be found (a warning is logged).
    /// Blocks until plugin loading has finished.
    pub fn start(dir: &Path) -> anyhow::Result<Option<PluginHost>> {
        let jars = list_jars(dir)?;
        if jars.is_empty() {
            return Ok(None);
        }
        let api_jar = write_api_jar()?;

        let (tx, rx) = unbounded::<Msg>();
        let (action_tx, action_rx) = unbounded::<Action>();
        let mask = Arc::new(AtomicU32::new(0));
        let commands = Arc::new(RwLock::new(Vec::new()));
        let (ready_tx, ready_rx) = bounded::<Result<bool, String>>(1);
        let (done_tx, done_rx) = bounded::<()>(1);

        let thread = std::thread::Builder::new()
            .name("rine-plugin".into())
            .spawn({
                let mask = Arc::clone(&mask);
                let commands = Arc::clone(&commands);
                move || {
                    run(Startup {
                        jars,
                        api_jar,
                        rx,
                        actions: action_tx,
                        mask,
                        commands,
                        ready: ready_tx,
                    });
                    let _ = done_tx.send(());
                }
            })
            .context("spawning rine-plugin thread")?;

        match ready_rx.recv() {
            Ok(Ok(true)) => Ok(Some(PluginHost {
                dir: dir.to_path_buf(),
                tx,
                pending: Mutex::new(Vec::new()),
                actions: action_rx,
                mask,
                commands,
                command_specs: RwLock::new(AHashMap::new()),
                tab_completers: RwLock::new(AHashMap::new()),
                permissions: RwLock::new(PermissionStore::default()),
                scheduler: Mutex::new(PluginScheduler::default()),
                thread: Some(thread),
                done: done_rx,
            })),
            Ok(Ok(false)) => {
                let _ = thread.join();
                Ok(None)
            }
            Ok(Err(msg)) => Err(anyhow!("plugin JVM failed to start: {msg}")),
            Err(_) => Err(anyhow!("plugin thread exited before reporting readiness")),
        }
    }

    /// Queues an event. Never blocks on Java.
    pub fn post(&self, e: Event) {
        self.pending.lock().push(encode_event_for_jvm(&e));
    }

    /// Called once per game tick. Sends queued events without waiting and returns
    /// actions produced by plugins and due scheduled tasks.
    pub fn tick(&self) -> Vec<Action> {
        self.tick_at(0)
    }

    /// Tick-aware variant that also drains [`PluginScheduler`] tasks due at `current_tick`.
    pub fn tick_at(&self, current_tick: u64) -> Vec<Action> {
        let batch = std::mem::take(&mut *self.pending.lock());
        if !batch.is_empty() {
            let _ = self.tx.send(Msg::Batch(batch));
        }
        let mut out: Vec<Action> = self.actions.try_iter().collect();
        if current_tick > 0 {
            out.extend(self.scheduler.lock().tick(current_tick));
        }
        out
    }

    /// True if at least one plugin listens to this kind, so [`sync_cancel`](Self::sync_cancel)
    /// is worth calling. Updated by the plugin thread after each batch.
    pub fn wants_sync(&self, kind: SyncKind) -> bool {
        self.mask.load(Ordering::Acquire) & kind.bit() != 0
    }

    /// Delivers `e` to plugins synchronously. Returns true if a plugin cancelled it.
    pub fn sync_cancel(&self, e: &Event) -> bool {
        let (reply_tx, reply_rx) = bounded::<bool>(1);
        if self.tx.send(Msg::Sync(encode_event_for_jvm(e), reply_tx)).is_err() {
            return false;
        }
        match reply_rx.recv_timeout(SYNC_TIMEOUT) {
            Ok(cancelled) => cancelled,
            Err(_) => {
                tracing::warn!("plugin sync check timed out after 50 ms; event allowed");
                false
            }
        }
    }

    /// Command words registered by plugins. Refreshed after startup and after each batch.
    pub fn commands(&self) -> Vec<String> {
        let mut out = self.commands.read().clone();
        for name in self.command_specs.read().keys() {
            if !out.iter().any(|c| c.eq_ignore_ascii_case(name)) {
                out.push(name.clone());
            }
        }
        out
    }

    /// Registers rich metadata (subcommands, aliases, permission node, op level) for a plugin command.
    pub fn register_command_spec(&self, spec: PluginCommandSpec) {
        self.command_specs.write().insert(spec.name.to_ascii_lowercase(), spec);
    }

    /// Looks up rich command metadata (falling back to a default spec if registered via JVM only).
    pub fn command_spec(&self, name: &str) -> Option<PluginCommandSpec> {
        let key = name.to_ascii_lowercase();
        if let Some(s) = self.command_specs.read().get(&key) {
            return Some(s.clone());
        }
        if self.commands.read().iter().any(|c| c.eq_ignore_ascii_case(name)) {
            return Some(PluginCommandSpec::simple(key));
        }
        None
    }

    /// Registers a server-side `TabCompleter` callback for a plugin command.
    pub fn register_tab_completer<F>(&self, cmd: impl Into<String>, f: F)
    where
        F: Fn(&str) -> Vec<String> + Send + Sync + 'static,
    {
        self.tab_completers.write().insert(cmd.into().to_ascii_lowercase(), Arc::new(f));
    }

    /// Invokes any registered `TabCompleter` for `cmd` on `full_line`.
    pub fn tab_complete(&self, cmd: &str, full_line: &str) -> Vec<String> {
        let key = cmd.to_ascii_lowercase();
        let cb = self.tab_completers.read().get(&key).cloned();
        if let Some(f) = cb {
            return f(full_line);
        }
        if let Some(spec) = self.command_specs.read().get(&key) {
            return spec.subcommands.clone();
        }
        Vec::new()
    }

    /// Dynamically reloads all plugin jars from the plugin directory on the existing JVM
    /// (`onDisable` -> `onEnable`), without restarting the process or JVM.
    pub fn reload(&self) -> anyhow::Result<()> {
        let jars = list_jars(&self.dir)?;
        let (reply_tx, reply_rx) = bounded::<Result<(), String>>(1);
        self.tx
            .send(Msg::Reload(jars, reply_tx))
            .map_err(|_| anyhow!("plugin thread stopped"))?;
        match reply_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) => Err(anyhow!("plugin reload failed: {e}")),
            Err(_) => Err(anyhow!("plugin reload timed out after 10s")),
        }
    }

    /// Loads `plugins/<plugin_name>/config.yml` as a [`PluginConfig`].
    pub fn load_config(&self, plugin_name: &str) -> std::io::Result<PluginConfig> {
        PluginConfig::load(&self.dir.join(plugin_name).join("config.yml"))
    }

    /// Evaluates whether `subject` holds `permission` under `PermissionStore`.
    pub fn has_permission(&self, subject: &str, is_op: bool, permission: &str) -> bool {
        self.permissions.read().has_permission(subject, is_op, permission)
    }

    pub fn register_permission_default(&self, node: impl Into<String>, def: PermissionDefault) {
        self.permissions.write().register_default(node, def);
    }

    pub fn set_permission(&self, subject: impl Into<String>, node: impl Into<String>, value: bool) {
        self.permissions.write().set_permission(subject, node, value);
    }

    pub fn set_group_permission(&self, group: impl Into<String>, node: impl Into<String>, value: bool) {
        self.permissions.write().set_group_permission(group, node, value);
    }

    pub fn add_to_group(&self, subject: impl Into<String>, group: impl Into<String>) {
        self.permissions.write().add_to_group(subject, group);
    }

    pub fn schedule_task_later(
        &self,
        plugin: impl Into<String>,
        current_tick: u64,
        delay_ticks: u64,
        actions: Vec<Action>,
    ) -> u64 {
        self.scheduler
            .lock()
            .run_task_later(plugin, current_tick, delay_ticks, actions)
    }

    pub fn schedule_task_timer(
        &self,
        plugin: impl Into<String>,
        current_tick: u64,
        delay_ticks: u64,
        period_ticks: u64,
        actions: Vec<Action>,
    ) -> u64 {
        self.scheduler
            .lock()
            .run_task_timer(plugin, current_tick, delay_ticks, period_ticks, actions)
    }

    pub fn cancel_task(&self, task_id: u64) -> bool {
        self.scheduler.lock().cancel(task_id)
    }

    /// Calls `onDisable` and waits up to two seconds for the plugin thread to finish.
    pub fn shutdown(mut self) {
        let _ = self.tx.send(Msg::Shutdown);
        let _ = self.done.recv_timeout(Duration::from_secs(2));
        self.thread.take();
    }
}

// ---- startup helpers ----

fn list_jars(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    if !dir.is_dir() {
        return Ok(Vec::new());
    }
    let mut jars = Vec::new();
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        let is_jar = path.is_file()
            && path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("jar"));
        if is_jar {
            jars.push(std::path::absolute(&path)?);
        }
    }
    jars.sort();
    Ok(jars)
}

fn write_api_jar() -> anyhow::Result<PathBuf> {
    let path = std::env::temp_dir().join(format!("rine-api-{}.jar", std::process::id()));
    std::fs::write(&path, API_JAR).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// Finds jvm.dll (or libjvm.so) under $JAVA_HOME, then under the default JDK path.
fn find_libjvm() -> Option<PathBuf> {
    let mut homes: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        homes.push(PathBuf::from(home));
    }
    homes.push(PathBuf::from(DEFAULT_JAVA_HOME));
    homes
        .into_iter()
        .map(|home| home.join(LIBJVM_REL))
        .find(|p| p.is_file())
}

struct Startup {
    jars: Vec<PathBuf>,
    api_jar: PathBuf,
    rx: Receiver<Msg>,
    actions: Sender<Action>,
    mask: Arc<AtomicU32>,
    commands: Arc<RwLock<Vec<String>>>,
    ready: Sender<Result<bool, String>>,
}

fn run(s: Startup) {
    let Some(libjvm) = find_libjvm() else {
        tracing::warn!(
            "no JVM found (set JAVA_HOME to a JDK); Java plugins in this directory are disabled"
        );
        let _ = s.ready.send(Ok(false));
        return;
    };

    let init_args = match InitArgsBuilder::new()
        .version(JNIVersion::V1_8)
        .option(format!("-Djava.class.path={}", s.api_jar.display()))
        .build()
    {
        Ok(args) => args,
        Err(e) => {
            let _ = s.ready.send(Err(format!("bad JVM arguments: {e}")));
            return;
        }
    };

    let vm = match JavaVM::with_libjvm(init_args, || {
        Ok::<PathBuf, jni::errors::StartJvmError>(libjvm.clone())
    }) {
        Ok(vm) => vm,
        Err(e) => {
            let _ = s.ready.send(Err(format!("{e}")));
            return;
        }
    };
    tracing::info!("JVM loaded from {}", libjvm.display());

    let mut ready = Some(s.ready.clone());
    let Startup { jars, rx, actions, mask, commands, .. } = s;
    let outcome = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        session(env, &jars, &rx, &actions, &mask, &commands, &mut ready)
    });
    if let Err(e) = outcome {
        match ready.take() {
            Some(tx) => {
                let _ = tx.send(Err(format!("{e}")));
            }
            None => tracing::error!("plugin session ended with error: {e}"),
        }
    }
}

fn call_host_init(env: &mut Env, host: &JClass, jars: &[PathBuf]) -> jni::errors::Result<()> {
    let jar_paths: Vec<String> = jars.iter().map(|p| p.display().to_string()).collect();
    env.with_local_frame(jar_paths.len() + 16, |env| -> jni::errors::Result<()> {
        let arr = string_array(env, &jar_paths)?;
        env.call_static_method(
            host,
            jni_str!("init"),
            jni_sig!("([Ljava/lang/String;)V"),
            &[JValue::Object(&arr)],
        )?
        .v()
    })
}

/// Body of the plugin thread, run while the thread is attached to the JVM.
fn session(
    env: &mut Env,
    jars: &[PathBuf],
    rx: &Receiver<Msg>,
    actions: &Sender<Action>,
    mask: &AtomicU32,
    commands: &RwLock<Vec<String>>,
    ready: &mut Option<Sender<Result<bool, String>>>,
) -> jni::errors::Result<()> {
    let host = env.find_class(jni_str!("rine/host/Host"))?;

    call_host_init(env, &host, jars)?;
    if let Some(tx) = ready.take() {
        let _ = tx.send(Ok(true));
    }
    refresh(env, &host, mask, commands);
    after_call(env, &host, actions, mask, commands);

    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Batch(events) => {
                let result = env.with_local_frame(events.len() + 16, |env| -> jni::errors::Result<()> {
                    let arr = string_array(env, &events)?;
                    env.call_static_method(
                        &host,
                        jni_str!("dispatch"),
                        jni_sig!("([Ljava/lang/String;)V"),
                        &[JValue::Object(&arr)],
                    )?
                    .v()
                });
                log_call_error("dispatch", env, result);
                after_call(env, &host, actions, mask, commands);
            }
            Msg::Sync(encoded, reply) => {
                let result = env.with_local_frame(4, |env| -> jni::errors::Result<bool> {
                    let js = JString::from_str(env, &encoded)?;
                    env.call_static_method(
                        &host,
                        jni_str!("syncCancel"),
                        jni_sig!("(Ljava/lang/String;)Z"),
                        &[JValue::Object(&js)],
                    )?
                    .z()
                });
                let cancelled = match result {
                    Ok(c) => c,
                    Err(e) => {
                        log_call_error("syncCancel", env, Err::<(), _>(e));
                        false
                    }
                };
                let _ = reply.send(cancelled);
                after_call(env, &host, actions, mask, commands);
            }
            Msg::Reload(new_jars, reply) => {
                let sd = env.with_local_frame(4, |env| -> jni::errors::Result<()> {
                    env.call_static_method(&host, jni_str!("shutdown"), jni_sig!("()V"), &[])?.v()
                });
                log_call_error("reload/shutdown", env, sd);
                let res = call_host_init(env, &host, &new_jars);
                match res {
                    Ok(()) => {
                        refresh(env, &host, mask, commands);
                        after_call(env, &host, actions, mask, commands);
                        let _ = reply.send(Ok(()));
                    }
                    Err(e) => {
                        let msg = format!("{e}");
                        log_call_error("reload/init", env, Err::<(), _>(e));
                        let _ = reply.send(Err(msg));
                    }
                }
            }
            Msg::Shutdown => break,
        }
    }

    let result = env.with_local_frame(4, |env| -> jni::errors::Result<()> {
        env.call_static_method(&host, jni_str!("shutdown"), jni_sig!("()V"), &[])?.v()
    });
    log_call_error("shutdown", env, result);
    Ok(())
}

fn string_array<'local>(
    env: &mut Env<'local>,
    items: &[String],
) -> jni::errors::Result<JObjectArray<'local, JString<'local>>> {
    let placeholder = JString::from_str(env, "")?;
    let arr = JObjectArray::<JString>::new(env, items.len(), &placeholder)?;
    for (i, s) in items.iter().enumerate() {
        let js = JString::from_str(env, s)?;
        arr.set_element(env, i, &js)?;
    }
    Ok(arr)
}

fn read_string_array(env: &mut Env, obj: JObject) -> jni::errors::Result<Vec<String>> {
    let arr = JObjectArray::<JString>::cast_local(env, obj)?;
    let len = arr.len(env)?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let s = arr.get_element(env, i)?;
        out.push(s.try_to_string(env)?);
    }
    Ok(out)
}

/// Drains actions and updates the sync mask and command list. Errors are logged, not fatal.
fn after_call(
    env: &mut Env,
    host: &JClass,
    actions: &Sender<Action>,
    mask: &AtomicU32,
    commands: &RwLock<Vec<String>>,
) {
    let result = env.with_local_frame(64, |env| -> jni::errors::Result<()> {
        let raw = env
            .call_static_method(host, jni_str!("drainActions"), jni_sig!("()[Ljava/lang/String;"), &[])?
            .l()?;
        for line in read_string_array(env, raw)? {
            if let Some(action) = decode_action_wire(&line) {
                let _ = actions.send(action);
            } else {
                tracing::warn!("ignoring malformed plugin action");
            }
        }
        Ok(())
    });
    log_call_error("drainActions", env, result);
    refresh(env, host, mask, commands);
}

/// Re-reads the sync mask and the command list from Java.
fn refresh(env: &mut Env, host: &JClass, mask: &AtomicU32, commands: &RwLock<Vec<String>>) {
    let result = env.with_local_frame(64, |env| -> jni::errors::Result<(i32, Vec<String>)> {
        let bits = env
            .call_static_method(host, jni_str!("syncMask"), jni_sig!("()I"), &[])?
            .i()?;
        let raw = env
            .call_static_method(host, jni_str!("commands"), jni_sig!("()[Ljava/lang/String;"), &[])?
            .l()?;
        Ok((bits, read_string_array(env, raw)?))
    });
    match result {
        Ok((bits, names)) => {
            mask.store(bits as u32, Ordering::Release);
            *commands.write() = names;
        }
        Err(e) => log_call_error("refresh", env, Err::<(), _>(e)),
    }
}

/// Logs a failed JNI call and clears any pending Java exception so the thread stays usable.
fn log_call_error(what: &str, env: &mut Env, result: jni::errors::Result<()>) {
    if let Err(e) = result {
        tracing::error!("plugin call {what} failed: {e}");
        if env.exception_check() {
            env.exception_describe();
            env.exception_clear();
        }
    }
}
