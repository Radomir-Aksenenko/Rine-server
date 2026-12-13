//! Binary JNI callbacks for low-level NMS chunk biomes, lighting, heightmaps, and chunk tracking.

use std::sync::Arc;

use jni::objects::{JByteArray, JClass, JLongArray, JString};
use parking_lot::RwLock;

use crate::api::Action;
use crate::{clear_if_exception, native_state};

pub type BiomeReaderFn = Arc<dyn Fn(&str, i32, i32, i32) -> Option<[u8; 64]> + Send + Sync>;
pub type LightReaderFn = Arc<dyn Fn(&str, i32, i32, i32, bool) -> Option<Vec<u8>> + Send + Sync>;
pub type HeightmapReaderFn = Arc<dyn Fn(&str, i32, i32, u8) -> Option<[i32; 256]> + Send + Sync>;
pub type LoadedChunksReaderFn = Arc<dyn Fn(&str) -> Vec<i64> + Send + Sync>;
pub type BiomeResolverFn = Arc<dyn Fn(&str) -> Option<u8> + Send + Sync>;
pub type BiomeNameFn = Arc<dyn Fn(u8) -> Option<String> + Send + Sync>;

/// Optional callbacks supplying live world/light/biome/heightmap state to NMS Java classes.
#[derive(Clone, Default)]
pub struct NmsWorldCallbacks {
    pub biome_reader: Option<BiomeReaderFn>,
    pub light_reader: Option<LightReaderFn>,
    pub heightmap_reader: Option<HeightmapReaderFn>,
    pub loaded_chunks_reader: Option<LoadedChunksReaderFn>,
    pub biome_resolver: Option<BiomeResolverFn>,
    pub biome_namer: Option<BiomeNameFn>,
}

pub(crate) struct NmsWorldState {
    pub callbacks: RwLock<NmsWorldCallbacks>,
}

impl NmsWorldState {
    pub fn new() -> Self {
        Self { callbacks: RwLock::new(NmsWorldCallbacks::default()) }
    }

    pub fn clear(&self) {
        *self.callbacks.write() = NmsWorldCallbacks::default();
    }
}

pub(crate) extern "system" fn jni_get_section_biomes<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    cx: jni::sys::jint,
    section_y: jni::sys::jint,
    cz: jni::sys::jint,
) -> jni::sys::jbyteArray {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jbyteArray> {
        if dim.is_null() {
            return Ok(std::ptr::null_mut());
        }
        let res = (|| -> jni::errors::Result<jni::sys::jbyteArray> {
            let dim = dim.try_to_string(env)?;
            let biomes = native_state()
                .nms_world
                .callbacks
                .read()
                .biome_reader
                .as_ref()
                .and_then(|f| f(&dim, cx, section_y, cz));
            let Some(biomes) = biomes else {
                return Ok(std::ptr::null_mut());
            };
            let arr = env.byte_array_from_slice(&biomes)?;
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

pub(crate) extern "system" fn jni_set_section_biomes<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    cx: jni::sys::jint,
    section_y: jni::sys::jint,
    cz: jni::sys::jint,
    biomes_arr: JByteArray<'local>,
    notify_clients: jni::sys::jboolean,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        if dim.is_null() || biomes_arr.is_null() {
            return Ok(());
        }
        let res = (|| -> jni::errors::Result<()> {
            let dim = dim.try_to_string(env)?;
            let biomes = env.convert_byte_array(&biomes_arr)?;
            if biomes.len() != 64 {
                return Ok(());
            }
            if let Some(tx) = native_state().actions.read().as_ref() {
                let _ = tx.send(Action::SetChunkBiomes {
                    dim,
                    cx,
                    section_y,
                    cz,
                    biomes,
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

pub(crate) extern "system" fn jni_get_section_light<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    cx: jni::sys::jint,
    section_y: jni::sys::jint,
    cz: jni::sys::jint,
    sky: jni::sys::jboolean,
) -> jni::sys::jbyteArray {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jbyteArray> {
        if dim.is_null() {
            return Ok(std::ptr::null_mut());
        }
        let res = (|| -> jni::errors::Result<jni::sys::jbyteArray> {
            let dim = dim.try_to_string(env)?;
            let data = native_state()
                .nms_world
                .callbacks
                .read()
                .light_reader
                .as_ref()
                .and_then(|f| f(&dim, cx, section_y, cz, sky));
            let Some(data) = data else {
                return Ok(std::ptr::null_mut());
            };
            let arr = env.byte_array_from_slice(&data)?;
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

pub(crate) extern "system" fn jni_set_section_light<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    cx: jni::sys::jint,
    section_y: jni::sys::jint,
    cz: jni::sys::jint,
    sky: jni::sys::jboolean,
    data_arr: JByteArray<'local>,
    notify_clients: jni::sys::jboolean,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        if dim.is_null() || data_arr.is_null() {
            return Ok(());
        }
        let res = (|| -> jni::errors::Result<()> {
            let dim = dim.try_to_string(env)?;
            let data = env.convert_byte_array(&data_arr)?;
            if data.len() != 2048 {
                return Ok(());
            }
            if let Some(tx) = native_state().actions.read().as_ref() {
                let _ = tx.send(Action::SetSectionLight {
                    dim,
                    cx,
                    section_y,
                    cz,
                    sky,
                    data,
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

pub(crate) extern "system" fn jni_relight_chunks<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    packed_arr: JLongArray<'local>,
    notify_clients: jni::sys::jboolean,
) {
    let _ = env.with_env(|env| -> jni::errors::Result<()> {
        if dim.is_null() || packed_arr.is_null() {
            return Ok(());
        }
        let res = (|| -> jni::errors::Result<()> {
            let dim = dim.try_to_string(env)?;
            let n = packed_arr.len(env)?;
            if n == 0 {
                return Ok(());
            }
            let mut raw = vec![0i64; n];
            packed_arr.get_region(env, 0, &mut raw)?;
            let chunks = raw
                .into_iter()
                .map(|p| [p as i32, (p >> 32) as i32])
                .collect();
            if let Some(tx) = native_state().actions.read().as_ref() {
                let _ = tx.send(Action::RelightChunks {
                    dim,
                    chunks,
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

pub(crate) extern "system" fn jni_get_heightmap<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
    cx: jni::sys::jint,
    cz: jni::sys::jint,
    kind: jni::sys::jint,
) -> jni::sys::jintArray {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jintArray> {
        if dim.is_null() {
            return Ok(std::ptr::null_mut());
        }
        let res = (|| -> jni::errors::Result<jni::sys::jintArray> {
            let dim = dim.try_to_string(env)?;
            let hm = u8::try_from(kind).ok().and_then(|k| {
                native_state()
                    .nms_world
                    .callbacks
                    .read()
                    .heightmap_reader
                    .as_ref()
                    .and_then(|f| f(&dim, cx, cz, k))
            });
            let Some(hm) = hm else {
                return Ok(std::ptr::null_mut());
            };
            let arr = env.new_int_array(256)?;
            arr.set_region(env, 0, &hm)?;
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

pub(crate) extern "system" fn jni_get_loaded_chunks<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    dim: JString<'local>,
) -> jni::sys::jlongArray {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jlongArray> {
        if dim.is_null() {
            return Ok(std::ptr::null_mut());
        }
        let res = (|| -> jni::errors::Result<jni::sys::jlongArray> {
            let dim = dim.try_to_string(env)?;
            let chunks = native_state()
                .nms_world
                .callbacks
                .read()
                .loaded_chunks_reader
                .as_ref()
                .map(|f| f(&dim))
                .unwrap_or_default();
            let arr = env.new_long_array(chunks.len())?;
            if !chunks.is_empty() {
                arr.set_region(env, 0, &chunks)?;
            }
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

pub(crate) extern "system" fn jni_resolve_biome_id<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    key: JString<'local>,
) -> jni::sys::jint {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jint> {
        if key.is_null() {
            return Ok(-1);
        }
        let res = (|| -> jni::errors::Result<jni::sys::jint> {
            let key = key.try_to_string(env)?;
            let id = native_state()
                .nms_world
                .callbacks
                .read()
                .biome_resolver
                .as_ref()
                .and_then(|f| f(&key))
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

pub(crate) extern "system" fn jni_biome_name<'local>(
    mut env: jni::EnvUnowned<'local>,
    _cls: JClass<'local>,
    id: jni::sys::jint,
) -> jni::sys::jstring {
    let out = env.with_env(|env| -> jni::errors::Result<jni::sys::jstring> {
        let name = u8::try_from(id)
            .ok()
            .and_then(|bid| {
                native_state()
                    .nms_world
                    .callbacks
                    .read()
                    .biome_namer
                    .as_ref()
                    .and_then(|f| f(bid))
            })
            .unwrap_or_else(|| "minecraft:plains".to_string());
        let js = JString::from_str(env, &name)?;
        Ok(js.into_raw())
    });
    out.resolve::<jni::errors::ThrowRuntimeExAndDefault>()
}

pub(crate) fn native_methods() -> [jni::sys::JNINativeMethod; 9] {
    [
        jni::sys::JNINativeMethod {
            name: c"nativeGetSectionBiomes".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;III)[B".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_get_section_biomes as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeSetSectionBiomes".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;III[BZ)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_set_section_biomes as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeGetSectionLight".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;IIIZ)[B".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_get_section_light as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeSetSectionLight".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;IIIZ[BZ)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_set_section_light as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeRelightChunks".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;[JZ)V".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_relight_chunks as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeGetHeightmap".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;III)[I".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_get_heightmap as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeGetLoadedChunks".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;)[J".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_get_loaded_chunks as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeResolveBiomeId".as_ptr() as *mut std::ffi::c_char,
            signature: c"(Ljava/lang/String;)I".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_resolve_biome_id as *mut std::ffi::c_void,
        },
        jni::sys::JNINativeMethod {
            name: c"nativeBiomeName".as_ptr() as *mut std::ffi::c_char,
            signature: c"(I)Ljava/lang/String;".as_ptr() as *mut std::ffi::c_char,
            fnPtr: jni_biome_name as *mut std::ffi::c_void,
        },
    ]
}
