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
mod jni_nms;

pub use api::{
    decode_action_wire, decode_event_json, encode_action_json, encode_event_for_jvm,
    encode_event_json, Action, CommandSender, EntitySnapshot, Event, MobGoalOp, PacketDirection,
    PacketInterceptResult, PermissionDefault, PermissionStore, PluginCommandSpec, PluginConfig,
    PluginScheduler, Query, QueryResult, SyncKind,
};
pub use jni_nms::{
    BiomeNameFn, BiomeReaderFn, BiomeResolverFn, HeightmapReaderFn, LightReaderFn,
    LoadedChunksReaderFn, NmsWorldCallbacks,
};

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use ahash::AHashMap;
use anyhow::{anyhow, Context};
use crossbeam_channel::{bounded, unbounded, Receiver, Sender};
use jni::objects::{JByteArray, JClass, JIntArray, JObject, JObjectArray, JShortArray, JString};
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
pub type QueryHandlerFn = Arc<dyn Fn(Query) -> QueryResult + Send + Sync>;
pub type SectionReaderFn = Arc<dyn Fn(&str, i32, i32, i32) -> Option<Vec<u16>> + Send + Sync>;
pub type BlockStateResolverFn = Arc<dyn Fn(&str) -> Option<u16> + Send + Sync>;
pub type BlockStateNameFn = Arc<dyn Fn(u16) -> Option<String> + Send + Sync>;

struct NativeState {
    actions: RwLock<Option<Sender<Action>>>,
    permissions: RwLock<Option<Arc<RwLock<PermissionStore>>>>,
    query_handler: RwLock<Option<QueryHandlerFn>>,
    section_reader: RwLock<Option<SectionReaderFn>>,
    block_state_resolver: RwLock<Option<BlockStateResolverFn>>,
    block_state_namer: RwLock<Option<BlockStateNameFn>>,
    nms_world: jni_nms::NmsWorldState,
    packet_intercept_mask: AtomicU8,
    inbound_filter_active: AtomicBool,
    outbound_filter_active: AtomicBool,
    inbound_packet_bits: [AtomicU64; 4],
    outbound_packet_bits: [AtomicU64; 4],
    next_plugin_eid: AtomicI32,
}

static NATIVE_STATE: std::sync::OnceLock<NativeState> = std::sync::OnceLock::new();

fn native_state() -> &'static NativeState {
    NATIVE_STATE.get_or_init(|| NativeState {
        actions: RwLock::new(None),
        permissions: RwLock::new(None),
        query_handler: RwLock::new(None),
        section_reader: RwLock::new(None),
        block_state_resolver: RwLock::new(None),
        block_state_namer: RwLock::new(None),
        nms_world: jni_nms::NmsWorldState::new(),
        packet_intercept_mask: AtomicU8::new(0),
        inbound_filter_active: AtomicBool::new(false),
        outbound_filter_active: AtomicBool::new(false),
        inbound_packet_bits: [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)],
        outbound_packet_bits: [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)],
        next_plugin_eid: AtomicI32::new(-1),
    })
}

impl NativeState {
    fn reset_packet_filters(&self) {
        self.packet_intercept_mask.store(0, Ordering::Release);
        self.inbound_filter_active.store(false, Ordering::Release);
        self.outbound_filter_active.store(false, Ordering::Release);
        for b in &self.inbound_packet_bits {
            b.store(0, Ordering::Release);
        }
        for b in &self.outbound_packet_bits {
            b.store(0, Ordering::Release);
        }
    }
}

fn clear_if_exception(env: &mut Env) {
    if env.exception_check() {
        env.exception_clear();
    }
}

extern "system" fn jni_push_action<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    action_json: JString<'local>,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        let res = (|| -> jni::errors::Result<()> {
            let s = action_json.try_to_string(env)?;
            if let Some(act) = decode_action_wire(&s) {
                if let Some(tx) = native_state().actions.read().as_ref() {
                    let _ = tx.send(act);
                }
            }
            Ok(())
        })();
        if res.is_err() {
            clear_if_exception(env);
        }
        Ok(())
    });
}

extern "system" fn jni_query_sync<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    query_json: JString<'local>,
) -> jni::sys::jstring {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jstring> {
        let fallback = r#"{"result":"not_found"}"#;
        let resp = if query_json.is_null() {
            fallback.to_string()
        } else {
            let res = (|| -> jni::errors::Result<String> {
                let s = query_json.try_to_string(env)?;
                Ok(match serde_json::from_str::<Query>(&s) {
                    Ok(q) => {
                        let r = native_state()
                            .query_handler
                            .read()
                            .as_ref()
                            .map(|f| f(q))
                            .unwrap_or(QueryResult::NotFound);
                        serde_json::to_string(&r).unwrap_or_else(|_| fallback.to_string())
                    }
                    Err(_) => fallback.to_string(),
                })
            })();
            match res {
                Ok(r) => r,
                Err(_) => {
                    clear_if_exception(env);
                    fallback.to_string()
                }
            }
        };
        let js = JString::from_str(env, &resp)?;
        Ok(js.into_raw())
    });
    out.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

fn jni_has_permission_impl<'local>(
    mut env: jni::EnvUnowned<'local>,
    subject: JString<'local>,
    is_op: jni::sys::jboolean,
    default_kind: jni::sys::jint,
    permission: JString<'local>,
) -> jni::sys::jboolean {
    let out = env.with_env(|env| -> jni::errors::Result<bool> {
        if subject.is_null() || permission.is_null() {
            return Ok(false);
        }
        let kind = u8::try_from(default_kind).unwrap_or(0);
        let res = (|| -> jni::errors::Result<bool> {
            let subj = subject.try_to_string(env)?;
            let perm = permission.try_to_string(env)?;
            let allowed = native_state()
                .permissions
                .read()
                .as_ref()
                .map(|p| p.read().has_permission_with_default(&subj, is_op, kind, &perm))
                .unwrap_or_else(|| match kind {
                    1 => true,
                    2 => false,
                    4 => !is_op,
                    _ => is_op,
                });
            Ok(allowed)
        })();
        match res {
            Ok(v) => Ok(v),
            Err(_) => {
                clear_if_exception(env);
                Ok(false)
            }
        }
    });
    out.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

extern "system" fn jni_has_permission<'local>(
    env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    subject: JString<'local>,
    is_op: jni::sys::jboolean,
    permission: JString<'local>,
) -> jni::sys::jboolean {
    jni_has_permission_impl(env, subject, is_op, 0, permission)
}

extern "system" fn jni_has_permission_with_default<'local>(
    env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    subject: JString<'local>,
    is_op: jni::sys::jboolean,
    default_kind: jni::sys::jint,
    permission: JString<'local>,
) -> jni::sys::jboolean {
    jni_has_permission_impl(env, subject, is_op, default_kind, permission)
}

extern "system" fn jni_set_packet_intercept_mask<'local>(
    _env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    mask: jni::sys::jint,
) {
    native_state()
        .packet_intercept_mask
        .store((mask & 0xFF) as u8, Ordering::Release);
}

extern "system" fn jni_set_packet_intercept_ids<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    outbound: jni::sys::jboolean,
    ids_arr: JIntArray<'local>,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        let res = (|| -> jni::errors::Result<()> {
            let st = native_state();
            let (active, bits) = if outbound {
                (&st.outbound_filter_active, &st.outbound_packet_bits)
            } else {
                (&st.inbound_filter_active, &st.inbound_packet_bits)
            };
            if ids_arr.is_null() {
                active.store(false, Ordering::Release);
                for b in bits {
                    b.store(0, Ordering::Release);
                }
                return Ok(());
            }
            let n = ids_arr.len(env)?;
            let mut buf = vec![0i32; n];
            if n > 0 {
                ids_arr.get_region(env, 0, &mut buf)?;
            }
            let mut words = [0u64; 4];
            for id in buf {
                if (0..256).contains(&id) {
                    let u = id as usize;
                    words[u >> 6] |= 1u64 << (u & 63);
                }
            }
            for i in 0..4 {
                bits[i].store(words[i], Ordering::Release);
            }
            active.store(true, Ordering::Release);
            Ok(())
        })();
        if res.is_err() {
            clear_if_exception(env);
        }
        Ok(())
    });
}

extern "system" fn jni_alloc_entity_id<'local>(
    _env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
) -> jni::sys::jint {
    native_state().next_plugin_eid.fetch_sub(1, Ordering::Relaxed)
}

extern "system" fn jni_send_raw_packet<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    player: JString<'local>,
    raw_bytes: JByteArray<'local>,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        if player.is_null() || raw_bytes.is_null() {
            return Ok(());
        }
        let res = (|| -> jni::errors::Result<()> {
            let player = player.try_to_string(env)?;
            let data = env.convert_byte_array(&raw_bytes)?;
            if let Some(tx) = native_state().actions.read().as_ref() {
                let _ = tx.send(Action::SendRawPacket { player, data });
            }
            Ok(())
        })();
        if res.is_err() {
            clear_if_exception(env);
        }
        Ok(())
    });
}

extern "system" fn jni_inject_inbound_packet<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    player: JString<'local>,
    raw_bytes: JByteArray<'local>,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        if player.is_null() || raw_bytes.is_null() {
            return Ok(());
        }
        let res = (|| -> jni::errors::Result<()> {
            let player = player.try_to_string(env)?;
            let data = env.convert_byte_array(&raw_bytes)?;
            if let Some(tx) = native_state().actions.read().as_ref() {
                let _ = tx.send(Action::InjectInboundPacket { player, data });
            }
            Ok(())
        })();
        if res.is_err() {
            clear_if_exception(env);
        }
        Ok(())
    });
}

extern "system" fn jni_get_section_blocks<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    cx: jni::sys::jint,
    section_y: jni::sys::jint,
    cz: jni::sys::jint,
) -> jni::sys::jshortArray {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jshortArray> {
        if dim.is_null() {
            return Ok(std::ptr::null_mut());
        }
        let res = (|| -> jni::errors::Result<jni::sys::jshortArray> {
            let dim = dim.try_to_string(env)?;
            let states = native_state()
                .section_reader
                .read()
                .as_ref()
                .and_then(|f| f(&dim, cx, section_y, cz));
            let Some(states) = states else {
                return Ok(std::ptr::null_mut());
            };
            let arr = env.new_short_array(states.len())?;
            let signed: Vec<i16> = states.into_iter().map(|s| s as i16).collect();
            arr.set_region(env, 0, &signed)?;
            Ok(arr.into_raw())
        })();
        match res {
            Ok(arr) => Ok(arr),
            Err(_) => {
                clear_if_exception(env);
                Ok(std::ptr::null_mut())
            }
        }
    });
    out.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

extern "system" fn jni_set_section_blocks<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    cx: jni::sys::jint,
    section_y: jni::sys::jint,
    cz: jni::sys::jint,
    states_arr: JShortArray<'local>,
    notify_clients: jni::sys::jboolean,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        if dim.is_null() || states_arr.is_null() {
            return Ok(());
        }
        let res = (|| -> jni::errors::Result<()> {
            let dim = dim.try_to_string(env)?;
            let len = states_arr.len(env)?;
            if len != 4096 {
                return Ok(());
            }
            let mut buf = vec![0i16; 4096];
            states_arr.get_region(env, 0, &mut buf)?;
            let states: Vec<u16> = buf.into_iter().map(|s| s as u16).collect();
            if let Some(tx) = native_state().actions.read().as_ref() {
                let _ = tx.send(Action::SetChunkSection {
                    dim,
                    cx,
                    section_y,
                    cz,
                    states,
                    notify_clients,
                });
            }
            Ok(())
        })();
        if res.is_err() {
            clear_if_exception(env);
        }
        Ok(())
    });
}

extern "system" fn jni_set_blocks_bulk<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    xyz_arr: JIntArray<'local>,
    states_arr: JShortArray<'local>,
    notify_clients: jni::sys::jboolean,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        if dim.is_null() || xyz_arr.is_null() || states_arr.is_null() {
            return Ok(());
        }
        let res = (|| -> jni::errors::Result<()> {
            let dim = dim.try_to_string(env)?;
            let n = states_arr.len(env)?;
            if n == 0 || n.checked_mul(3) != Some(xyz_arr.len(env)?) {
                return Ok(());
            }
            let mut xyz = vec![0i32; n * 3];
            let mut raw_states = vec![0i16; n];
            xyz_arr.get_region(env, 0, &mut xyz)?;
            states_arr.get_region(env, 0, &mut raw_states)?;
            let mut coords = Vec::with_capacity(n);
            for c in xyz.chunks_exact(3) {
                coords.push([c[0], c[1], c[2]]);
            }
            let states: Vec<u16> = raw_states.into_iter().map(|s| s as u16).collect();
            if let Some(tx) = native_state().actions.read().as_ref() {
                let _ = tx.send(Action::SetBlocksBulk {
                    dim,
                    coords,
                    states,
                    notify_clients,
                });
            }
            Ok(())
        })();
        if res.is_err() {
            clear_if_exception(env);
        }
        Ok(())
    });
}

extern "system" fn jni_resolve_block_state_id<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    spec: JString<'local>,
) -> jni::sys::jint {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jint> {
        if spec.is_null() {
            return Ok(-1);
        }
        let res = (|| -> jni::errors::Result<jni::sys::jint> {
            let spec = spec.try_to_string(env)?;
            let id = native_state()
                .block_state_resolver
                .read()
                .as_ref()
                .and_then(|f| f(&spec))
                .map(i32::from)
                .unwrap_or(-1);
            Ok(id)
        })();
        match res {
            Ok(id) => Ok(id),
            Err(_) => {
                clear_if_exception(env);
                Ok(-1)
            }
        }
    });
    out.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

extern "system" fn jni_block_state_name<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    state_id: jni::sys::jint,
) -> jni::sys::jstring {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jstring> {
        let name = u16::try_from(state_id)
            .ok()
            .and_then(|id| native_state().block_state_namer.read().as_ref().and_then(|f| f(id)))
            .unwrap_or_else(|| "minecraft:air".to_string());
        let js = JString::from_str(env, &name)?;
        Ok(js.into_raw())
    });
    out.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

enum Msg {
    Batch(Vec<String>),
    Sync(String, Sender<bool>),
    TabComplete {
        sender: String,
        line: String,
        reply: Sender<Vec<String>>,
    },
    InterceptPacket {
        player: String,
        outbound: bool,
        raw: Vec<u8>,
        reply: Sender<PacketInterceptResult>,
    },
    Reload(Vec<PathBuf>, Sender<Result<(), String>>),
    Shutdown,
}

pub struct PluginHost {
    dir: PathBuf,
    tx: Sender<Msg>,
    pending: Mutex<Vec<String>>,
    actions: Receiver<Action>,
    mask: Arc<AtomicU64>,
    commands: Arc<RwLock<Vec<String>>>,
    command_specs: Arc<RwLock<AHashMap<String, PluginCommandSpec>>>,
    tab_completers: RwLock<AHashMap<String, TabCompleterFn>>,
    permissions: Arc<RwLock<PermissionStore>>,
    scheduler: Mutex<PluginScheduler>,
    sync_timeout_ms: AtomicU64,
    reloading: AtomicBool,
    thread: Option<JoinHandle<()>>,
    done: Receiver<()>,
}

impl PluginHost {
    /// Starts the JVM on a dedicated thread, loads every `*.jar` in `dir`, and calls `onEnable`.
    ///
    /// Returns `Ok(None)` if `dir` has no jars or no JVM can be found (a warning is logged).
    /// Blocks until plugin loading has finished.
    pub fn start(dir: &Path) -> anyhow::Result<Option<PluginHost>> {
        Self::start_with_handlers(dir, None, None, None)
    }

    /// Starts the JVM with optional block-state codec, synchronous query handler, and chunk-section reader
    /// installed into `NATIVE_STATE` before `Host.init` (`bootstrap`, `onLoad`, `onEnable`) runs.
    pub fn start_with_handlers(
        dir: &Path,
        codec: Option<(BlockStateResolverFn, BlockStateNameFn)>,
        query_handler: Option<QueryHandlerFn>,
        section_reader: Option<SectionReaderFn>,
    ) -> anyhow::Result<Option<PluginHost>> {
        let jars = list_jars(dir)?;
        if jars.is_empty() {
            return Ok(None);
        }
        let api_jar = write_api_jar()?;

        let (tx, rx) = unbounded::<Msg>();
        let (action_tx, action_rx) = unbounded::<Action>();
        let mask = Arc::new(AtomicU64::new(0));
        let commands = Arc::new(RwLock::new(Vec::new()));
        let command_specs = Arc::new(RwLock::new(AHashMap::new()));
        let permissions = Arc::new(RwLock::new(PermissionStore::default()));
        let (resolver, namer) = match codec {
            Some((r, n)) => (Some(r), Some(n)),
            None => (None, None),
        };
        *native_state().actions.write() = Some(action_tx.clone());
        *native_state().permissions.write() = Some(Arc::clone(&permissions));
        *native_state().block_state_resolver.write() = resolver;
        *native_state().block_state_namer.write() = namer;
        *native_state().query_handler.write() = query_handler;
        *native_state().section_reader.write() = section_reader;
        let (ready_tx, ready_rx) = bounded::<Result<bool, String>>(1);
        let (done_tx, done_rx) = bounded::<()>(1);

        let thread = match std::thread::Builder::new()
            .name("rine-plugin".into())
            .spawn({
                let mask = Arc::clone(&mask);
                let commands = Arc::clone(&commands);
                let command_specs = Arc::clone(&command_specs);
                move || {
                    run(Startup {
                        jars,
                        api_jar,
                        rx,
                        actions: action_tx,
                        mask,
                        commands,
                        command_specs,
                        ready: ready_tx,
                    });
                    let _ = done_tx.send(());
                }
            }) {
            Ok(t) => t,
            Err(e) => {
                *native_state().actions.write() = None;
                *native_state().permissions.write() = None;
                *native_state().query_handler.write() = None;
                *native_state().section_reader.write() = None;
                *native_state().block_state_resolver.write() = None;
                *native_state().block_state_namer.write() = None;
                return Err(e).context("spawning rine-plugin thread");
            }
        };

        match ready_rx.recv() {
            Ok(Ok(true)) => Ok(Some(PluginHost {
                dir: dir.to_path_buf(),
                tx,
                pending: Mutex::new(Vec::new()),
                actions: action_rx,
                mask,
                commands,
                command_specs,
                tab_completers: RwLock::new(AHashMap::new()),
                permissions,
                scheduler: Mutex::new(PluginScheduler::default()),
                sync_timeout_ms: AtomicU64::new(SYNC_TIMEOUT.as_millis() as u64),
                reloading: AtomicBool::new(false),
                thread: Some(thread),
                done: done_rx,
            })),
            Ok(Ok(false)) => {
                let _ = thread.join();
                *native_state().actions.write() = None;
                *native_state().permissions.write() = None;
                *native_state().query_handler.write() = None;
                *native_state().section_reader.write() = None;
                *native_state().block_state_resolver.write() = None;
                *native_state().block_state_namer.write() = None;
                Ok(None)
            }
            Ok(Err(msg)) => {
                *native_state().actions.write() = None;
                *native_state().permissions.write() = None;
                *native_state().query_handler.write() = None;
                *native_state().section_reader.write() = None;
                *native_state().block_state_resolver.write() = None;
                *native_state().block_state_namer.write() = None;
                Err(anyhow!("plugin JVM failed to start: {msg}"))
            }
            Err(_) => {
                *native_state().actions.write() = None;
                *native_state().permissions.write() = None;
                *native_state().query_handler.write() = None;
                *native_state().section_reader.write() = None;
                *native_state().block_state_resolver.write() = None;
                *native_state().block_state_namer.write() = None;
                Err(anyhow!("plugin thread exited before reporting readiness"))
            }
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

    /// Overrides the synchronous call timeout (defaults to 50 ms to stay within one game tick).
    pub fn set_sync_timeout(&self, timeout: Duration) {
        let ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX).max(1);
        self.sync_timeout_ms.store(ms, Ordering::Relaxed);
    }

    #[inline]
    fn sync_timeout(&self) -> Duration {
        Duration::from_millis(self.sync_timeout_ms.load(Ordering::Relaxed))
    }

    /// Delivers `e` to plugins synchronously. Returns true if a plugin cancelled it.
    pub fn sync_cancel(&self, e: &Event) -> bool {
        if self.reloading.load(Ordering::Acquire) {
            return false;
        }
        let (reply_tx, reply_rx) = bounded::<bool>(1);
        if self.tx.send(Msg::Sync(encode_event_for_jvm(e), reply_tx)).is_err() {
            return false;
        }
        let timeout = self.sync_timeout();
        match reply_rx.recv_timeout(timeout) {
            Ok(cancelled) => cancelled,
            Err(_) => {
                tracing::warn!(
                    "plugin sync check timed out after {} ms; event allowed",
                    timeout.as_millis()
                );
                false
            }
        }
    }

    /// Command words registered by plugins. Refreshed after startup and after each batch.
    pub fn commands(&self) -> Vec<String> {
        let mut out = self.commands.read().clone();
        for (name, spec) in self.command_specs.read().iter() {
            if !out.iter().any(|c| c.eq_ignore_ascii_case(name)) {
                out.push(name.clone());
            }
            for alias in &spec.aliases {
                if !out.iter().any(|c| c.eq_ignore_ascii_case(alias)) {
                    out.push(alias.to_ascii_lowercase());
                }
            }
        }
        out
    }

    /// Registers rich metadata (subcommands, aliases, permission node, op level) for a plugin command.
    pub fn register_command_spec(&self, spec: PluginCommandSpec) {
        self.command_specs.write().insert(spec.name.to_ascii_lowercase(), spec);
    }

    /// Looks up rich command metadata by name or alias (falling back to a default spec if registered via JVM only).
    pub fn command_spec(&self, name: &str) -> Option<PluginCommandSpec> {
        let key = name.to_ascii_lowercase();
        let specs = self.command_specs.read();
        if let Some(s) = specs.get(&key) {
            return Some(s.clone());
        }
        for spec in specs.values() {
            if spec.aliases.iter().any(|a| a.eq_ignore_ascii_case(&key)) {
                return Some(spec.clone());
            }
        }
        drop(specs);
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

    /// Invokes any registered `TabCompleter` for `cmd` on `full_line` as `sender`, delegating to JVM
    /// `SimpleCommandMap.tabComplete` when available and falling back to `spec.subcommands` only on
    /// the first argument if JVM returns empty.
    pub fn tab_complete_as(&self, sender: &str, cmd: &str, full_line: &str) -> Vec<String> {
        let key = cmd.to_ascii_lowercase();
        let cb = self.tab_completers.read().get(&key).cloned();
        if let Some(f) = cb {
            return f(full_line);
        }
        if !self.reloading.load(Ordering::Acquire) {
            let (reply_tx, reply_rx) = bounded::<Vec<String>>(1);
            if self
                .tx
                .send(Msg::TabComplete {
                    sender: sender.to_owned(),
                    line: full_line.to_owned(),
                    reply: reply_tx,
                })
                .is_ok()
            {
                if let Ok(list) = reply_rx.recv_timeout(Duration::from_millis(25)) {
                    if !list.is_empty() {
                        return list;
                    }
                }
            }
        }
        let trimmed = full_line.trim_start_matches('/');
        let token_slots = trimmed.split_whitespace().count() + usize::from(trimmed.ends_with(' '));
        if token_slots <= 2 {
            let specs = self.command_specs.read();
            let spec = specs.get(&key).or_else(|| {
                specs
                    .values()
                    .find(|s| s.aliases.iter().any(|a| a.eq_ignore_ascii_case(&key)))
            });
            if let Some(spec) = spec {
                if !spec.subcommands.is_empty() {
                    return spec.subcommands.clone();
                }
            }
        }
        Vec::new()
    }

    /// Invokes any registered `TabCompleter` for `cmd` on `full_line`, delegating to JVM `SimpleCommandMap.tabComplete` when available.
    pub fn tab_complete(&self, cmd: &str, full_line: &str) -> Vec<String> {
        self.tab_complete_as("CONSOLE", cmd, full_line)
    }

    /// Dynamically reloads all plugin jars from the plugin directory on the existing JVM
    /// (`onDisable` -> `onEnable`), without restarting the process or JVM.
    pub fn reload(&self) -> anyhow::Result<()> {
        struct ReloadGuard<'a>(&'a AtomicBool);
        impl Drop for ReloadGuard<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        self.reloading.store(true, Ordering::Release);
        let _guard = ReloadGuard(&self.reloading);

        let jars = list_jars(&self.dir)?;
        native_state().reset_packet_filters();
        self.scheduler.lock().cancel_all();
        self.command_specs.write().clear();
        self.tab_completers.write().clear();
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

    /// Installs a synchronous read-only [`Query`] handler callable from Java plugins via `NativeBridge`.
    pub fn set_query_handler<F>(&self, f: F)
    where
        F: Fn(Query) -> QueryResult + Send + Sync + 'static,
    {
        *native_state().query_handler.write() = Some(Arc::new(f));
    }

    /// Installs a fast binary chunk-section reader for FAWE / WorldEdit NMS `LevelChunkSection`.
    pub fn set_section_reader<F>(&self, f: F)
    where
        F: Fn(&str, i32, i32, i32) -> Option<Vec<u16>> + Send + Sync + 'static,
    {
        *native_state().section_reader.write() = Some(Arc::new(f));
    }

    /// Installs Vanilla 26.3 block state ID <-> spec resolvers for NMS `BlockState` / `CraftMagicNumbers`.
    pub fn set_block_state_codec<R, N>(&self, resolve: R, name: N)
    where
        R: Fn(&str) -> Option<u16> + Send + Sync + 'static,
        N: Fn(u16) -> Option<String> + Send + Sync + 'static,
    {
        *native_state().block_state_resolver.write() = Some(Arc::new(resolve));
        *native_state().block_state_namer.write() = Some(Arc::new(name));
    }

    /// Installs low-level NMS world/biome/light/heightmap callbacks for `NativeBridge`.
    pub fn set_nms_world_callbacks(&self, callbacks: NmsWorldCallbacks) {
        *native_state().nms_world.callbacks.write() = callbacks;
    }

    /// True if any plugin injected an inbound Netty handler (ProtocolLib, GrimAC, PacketEvents).
    /// Zero-cost single atomic load when no Netty handler is active.
    #[inline]
    pub fn wants_inbound_packets(&self) -> bool {
        (native_state().packet_intercept_mask.load(Ordering::Relaxed) & 1) != 0
    }

    /// True if any plugin injected an outbound Netty handler.
    #[inline]
    pub fn wants_outbound_packets(&self) -> bool {
        (native_state().packet_intercept_mask.load(Ordering::Relaxed) & 2) != 0
    }

    /// Zero-overhead per-packet-ID check for inbound Netty interception.
    #[inline]
    pub fn wants_inbound_packet_id(&self, packet_id: u32) -> bool {
        let st = native_state();
        if (st.packet_intercept_mask.load(Ordering::Relaxed) & 1) == 0 {
            return false;
        }
        if !st.inbound_filter_active.load(Ordering::Acquire) {
            return true;
        }
        if packet_id >= 256 {
            return true;
        }
        let u = packet_id as usize;
        (st.inbound_packet_bits[u >> 6].load(Ordering::Relaxed) & (1u64 << (u & 63))) != 0
    }

    /// Zero-overhead per-packet-ID check for outbound Netty interception.
    #[inline]
    pub fn wants_outbound_packet_id(&self, packet_id: u32) -> bool {
        let st = native_state();
        if (st.packet_intercept_mask.load(Ordering::Relaxed) & 2) == 0 {
            return false;
        }
        if !st.outbound_filter_active.load(Ordering::Acquire) {
            return true;
        }
        if packet_id >= 256 {
            return true;
        }
        let u = packet_id as usize;
        (st.outbound_packet_bits[u >> 6].load(Ordering::Relaxed) & (1u64 << (u & 63))) != 0
    }

    /// Passes a raw uncompressed play packet (`[varint id][payload]`) through the player's virtual Netty pipeline.
    pub fn intercept_packet(
        &self,
        player: &str,
        dir: PacketDirection,
        raw: &[u8],
    ) -> PacketInterceptResult {
        if self.reloading.load(Ordering::Acquire) {
            return PacketInterceptResult::Allow;
        }
        let (reply_tx, reply_rx) = bounded::<PacketInterceptResult>(1);
        let msg = Msg::InterceptPacket {
            player: player.to_owned(),
            outbound: dir == PacketDirection::Outbound,
            raw: raw.to_vec(),
            reply: reply_tx,
        };
        if self.tx.send(msg).is_err() {
            return PacketInterceptResult::Allow;
        }
        let timeout = self.sync_timeout();
        match reply_rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(_) => {
                tracing::warn!(
                    "plugin Netty packet intercept timed out after {} ms; packet allowed",
                    timeout.as_millis()
                );
                PacketInterceptResult::Allow
            }
        }
    }

    /// Calls `onDisable` and waits up to two seconds for the plugin thread to finish.
    pub fn shutdown(mut self) {
        let _ = self.tx.send(Msg::Shutdown);
        let _ = self.done.recv_timeout(Duration::from_secs(2));
        native_state().reset_packet_filters();
        *native_state().actions.write() = None;
        *native_state().permissions.write() = None;
        *native_state().query_handler.write() = None;
        *native_state().section_reader.write() = None;
        *native_state().block_state_resolver.write() = None;
        *native_state().block_state_namer.write() = None;
        native_state().nms_world.clear();
        if let Some(jh) = self.thread.take() {
            let _ = jh.join();
        }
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

/// Finds jvm.dll (or libjvm.so) under $RINE_JAVA_HOME, then JDK 25 default (required by Paper 26.3), then $JAVA_HOME.
fn find_libjvm() -> Option<PathBuf> {
    let mut homes: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("RINE_JAVA_HOME") {
        homes.push(PathBuf::from(home));
    }
    homes.push(PathBuf::from(DEFAULT_JAVA_HOME));
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        homes.push(PathBuf::from(home));
    }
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
    mask: Arc<AtomicU64>,
    commands: Arc<RwLock<Vec<String>>>,
    command_specs: Arc<RwLock<AHashMap<String, PluginCommandSpec>>>,
    ready: Sender<Result<bool, String>>,
}

/// Discovers `paper-libs/` containing official `paper-api-26.3.jar` + runtime dependencies.
fn find_paper_libs() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("RINE_PAPER_LIBS") {
        let pb = PathBuf::from(p);
        if pb.is_dir() {
            return Some(pb);
        }
    }
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let cwd = std::env::current_dir().ok();
    let candidates = [
        exe_dir.as_ref().map(|d| d.join("paper-libs")),
        exe_dir.as_ref().and_then(|d| d.parent()).and_then(|d| d.parent()).map(|d| d.join("plugin-api").join("paper-libs")),
        cwd.as_ref().map(|d| d.join("paper-libs")),
        cwd.as_ref().map(|d| d.join("plugin-api").join("paper-libs")),
        cwd.as_ref().and_then(|d| d.parent()).map(|d| d.join("plugin-api").join("paper-libs")),
        Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugin-api/paper-libs")),
    ];
    candidates.into_iter().flatten().find(|d| d.is_dir())
}

fn build_classpath(api_jar: &Path) -> String {
    let sep = if cfg!(windows) { ";" } else { ":" };
    let mut parts = vec![api_jar.display().to_string()];
    if let Some(libs) = find_paper_libs() {
        let abs_dir = std::fs::canonicalize(&libs).unwrap_or(libs);
        if let Ok(entries) = std::fs::read_dir(&abs_dir) {
            let mut jars: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jar")))
                .collect();
            jars.sort();
            for j in jars {
                let s = j.display().to_string();
                parts.push(s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned());
            }
        }
    }
    parts.join(sep)
}

fn register_native_bridge(env: &mut Env) {
    let Ok(cls) = env.find_class(jni_str!("rine/paper/NativeBridge")) else {
        return;
    };
    let mut methods = vec![
        jni::sys::JNINativeMethod {
            name: c"nativePushAction".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_push_action as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeQuerySync".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;)Ljava/lang/String;".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_query_sync as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeHasPermission".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;ZLjava/lang/String;)Z".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_has_permission as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeHasPermissionWithDefault".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;ZILjava/lang/String;)Z".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_has_permission_with_default as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeSetPacketInterceptMask".as_ptr() as *mut std::ffi::c_char,
            signature: c"(I)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_set_packet_intercept_mask as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeSendRawPacket".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;[B)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_send_raw_packet as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeInjectInboundPacket".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;[B)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_inject_inbound_packet as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeGetSectionBlocks".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;III)[S".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_get_section_blocks as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeSetSectionBlocks".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;III[SZ)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_set_section_blocks as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeSetBlocksBulk".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;[I[SZ)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_set_blocks_bulk as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeResolveBlockStateId".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;)I".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_resolve_block_state_id as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeBlockStateName".as_ptr() as *mut std::ffi::c_char,
            signature: c"(I)Ljava/lang/String;".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_block_state_name as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeSetPacketInterceptIds".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Z[I)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_set_packet_intercept_ids as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeAllocEntityId".as_ptr() as *mut std::ffi::c_char,
            signature: c"()I".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_alloc_entity_id as *mut std::ffi::c_void,
        },
    ];
    methods.extend(jni_nms::native_methods());
    let rc = unsafe {
        let raw = env.get_raw();
        let reg = (**raw).v1_2.RegisterNatives;
        reg(raw, cls.as_raw(), methods.as_ptr(), methods.len() as jni::sys::jint)
    };
    if rc != 0 {
        tracing::warn!("NativeBridge RegisterNatives failed (rc={rc}; using fallback queue)");
        clear_if_exception(env);
        return;
    }
    let _ = env.call_static_method(&cls, jni_str!("markNativeReady"), jni_sig!("()V"), &[]);
}

fn run(s: Startup) {
    let Some(libjvm) = find_libjvm() else {
        tracing::warn!(
            "no JVM found (set JAVA_HOME to a JDK); Java plugins in this directory are disabled"
        );
        let _ = s.ready.send(Ok(false));
        return;
    };

    let classpath = build_classpath(&s.api_jar);
    let init_args = match InitArgsBuilder::new()
        .version(JNIVersion::V1_8)
        .option(format!("-Djava.class.path={classpath}"))
        .option("--enable-native-access=ALL-UNNAMED")
        .option("--add-opens=java.base/java.lang=ALL-UNNAMED")
        .option("--add-opens=java.base/java.lang.reflect=ALL-UNNAMED")
        .option("--add-opens=java.base/java.lang.invoke=ALL-UNNAMED")
        .option("--add-opens=java.base/java.net=ALL-UNNAMED")
        .option("--add-opens=java.base/java.io=ALL-UNNAMED")
        .option("--add-opens=java.base/java.nio=ALL-UNNAMED")
        .option("--add-opens=java.base/java.util=ALL-UNNAMED")
        .option("--add-opens=java.base/sun.nio.ch=ALL-UNNAMED")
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
    let Startup { jars, rx, actions, mask, commands, command_specs, .. } = s;
    let outcome = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let res = session(env, &jars, &rx, &actions, &mask, &commands, &command_specs, &mut ready);
        if res.is_err() && env.exception_check() {
            env.exception_describe();
            env.exception_clear();
        }
        res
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
    mask: &AtomicU64,
    commands: &RwLock<Vec<String>>,
    command_specs: &RwLock<AHashMap<String, PluginCommandSpec>>,
    ready: &mut Option<Sender<Result<bool, String>>>,
) -> jni::errors::Result<()> {
    register_native_bridge(env);
    let host = env.find_class(jni_str!("rine/host/Host"))?;

    call_host_init(env, &host, jars)?;
    after_call(env, &host, actions, mask, commands, command_specs);
    if let Some(tx) = ready.take() {
        let _ = tx.send(Ok(true));
    }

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
                after_call(env, &host, actions, mask, commands, command_specs);
            }
            Msg::Sync(encoded, reply) => {
                let result = env.with_local_frame(32, |env| -> jni::errors::Result<bool> {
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
                after_call(env, &host, actions, mask, commands, command_specs);
            }
            Msg::TabComplete { sender, line, reply } => {
                let result = env.with_local_frame(32, |env| -> jni::errors::Result<Vec<String>> {
                    let js_sender = JString::from_str(env, &sender)?;
                    let js_line = JString::from_str(env, &line)?;
                    let raw = env
                        .call_static_method(
                            &host,
                            jni_str!("tabComplete"),
                            jni_sig!("(Ljava/lang/String;Ljava/lang/String;)[Ljava/lang/String;"),
                            &[JValue::Object(&js_sender), JValue::Object(&js_line)],
                        )?
                        .l()?;
                    if raw.is_null() {
                        return Ok(Vec::new());
                    }
                    read_string_array(env, raw)
                });
                let out = match result {
                    Ok(v) => v,
                    Err(_) => {
                        clear_if_exception(env);
                        Vec::new()
                    }
                };
                let _ = reply.send(out);
            }
            Msg::InterceptPacket { player, outbound, raw, reply } => {
                let result = env.with_local_frame(32, |env| -> jni::errors::Result<PacketInterceptResult> {
                    let jp = JString::from_str(env, &player)?;
                    let jbytes = env.byte_array_from_slice(&raw)?;
                    let ret = env
                        .call_static_method(
                            &host,
                            jni_str!("interceptPacket"),
                            jni_sig!("(Ljava/lang/String;Z[B)[B"),
                            &[
                                JValue::Object(&jp),
                                JValue::Bool(outbound),
                                JValue::Object(&jbytes),
                            ],
                        )?
                        .l()?;
                    if ret.is_null() {
                        return Ok(PacketInterceptResult::Cancel);
                    }
                    let arr = JByteArray::cast_local(env, ret)?;
                    let out = env.convert_byte_array(&arr)?;
                    if out.is_empty() {
                        Ok(PacketInterceptResult::Allow)
                    } else {
                        Ok(PacketInterceptResult::Replace(out))
                    }
                });
                let outcome = match result {
                    Ok(r) => r,
                    Err(e) => {
                        log_call_error("interceptPacket", env, Err::<(), _>(e));
                        PacketInterceptResult::Allow
                    }
                };
                let _ = reply.send(outcome);
            }
            Msg::Reload(new_jars, reply) => {
                let sd = env.with_local_frame(4, |env| -> jni::errors::Result<()> {
                    env.call_static_method(&host, jni_str!("shutdown"), jni_sig!("()V"), &[])?.v()
                });
                log_call_error("reload/shutdown", env, sd);
                let res = call_host_init(env, &host, &new_jars);
                match res {
                    Ok(()) => {
                        refresh(env, &host, mask, commands, command_specs);
                        after_call(env, &host, actions, mask, commands, command_specs);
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
    env.delete_local_ref(placeholder);
    for (i, s) in items.iter().enumerate() {
        let js = JString::from_str(env, s)?;
        arr.set_element(env, i, &js)?;
        env.delete_local_ref(js);
    }
    Ok(arr)
}

fn read_string_array(env: &mut Env, obj: JObject) -> jni::errors::Result<Vec<String>> {
    if obj.is_null() {
        return Ok(Vec::new());
    }
    let arr = JObjectArray::<JString>::cast_local(env, obj)?;
    if arr.is_null() {
        return Ok(Vec::new());
    }
    let len = arr.len(env)?;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        let s = arr.get_element(env, i)?;
        if s.is_null() {
            continue;
        }
        let val = s.try_to_string(env)?;
        env.delete_local_ref(s);
        out.push(val);
    }
    Ok(out)
}

/// Drains actions and updates the sync mask and command list. Errors are logged, not fatal.
fn after_call(
    env: &mut Env,
    host: &JClass,
    actions: &Sender<Action>,
    mask: &AtomicU64,
    commands: &RwLock<Vec<String>>,
    command_specs: &RwLock<AHashMap<String, PluginCommandSpec>>,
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
    refresh(env, host, mask, commands, command_specs);
}

/// Re-reads the sync mask, command names, and rich command specs from Java.
fn refresh(
    env: &mut Env,
    host: &JClass,
    mask: &AtomicU64,
    commands: &RwLock<Vec<String>>,
    command_specs: &RwLock<AHashMap<String, PluginCommandSpec>>,
) {
    let result = env.with_local_frame(64, |env| -> jni::errors::Result<(i64, Vec<String>, Vec<String>)> {
        let bits = env
            .call_static_method(host, jni_str!("syncMask"), jni_sig!("()J"), &[])?
            .j()?;
        let raw = env
            .call_static_method(host, jni_str!("commands"), jni_sig!("()[Ljava/lang/String;"), &[])?
            .l()?;
        let names = read_string_array(env, raw)?;
        let specs_json = match env.call_static_method(
            host,
            jni_str!("commandSpecsJson"),
            jni_sig!("()[Ljava/lang/String;"),
            &[],
        ) {
            Ok(v) => {
                let obj = v.l()?;
                if obj.is_null() { Vec::new() } else { read_string_array(env, obj)? }
            }
            Err(_) => {
                clear_if_exception(env);
                Vec::new()
            }
        };
        Ok((bits, names, specs_json))
    });
    match result {
        Ok((bits, names, specs_json)) => {
            mask.store(bits as u64, Ordering::Release);
            *commands.write() = names;
            if !specs_json.is_empty() {
                let mut guard = command_specs.write();
                for s in specs_json {
                    if let Ok(spec) = serde_json::from_str::<PluginCommandSpec>(&s) {
                        guard.insert(spec.name.to_ascii_lowercase(), spec);
                    }
                }
            }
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
