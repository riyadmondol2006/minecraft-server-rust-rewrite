//! `libmcrs_native`: the native half of the `mcrs-accel` Fabric mod.
//!
//! The Java server keeps doing everything except the work this library reproduces bit for bit:
//! the `terrain` chunk status (`mc-worldgen`) and, opt-in, light propagation (`mc-accel-light`
//! over `mc-light`). Every entry point catches panics and
//! turns every error into a `java.lang.RuntimeException`, so the Java side can fall back to the
//! vanilla code path; no panic ever unwinds across the FFI boundary.
//!
//! Java classes: `mcrs.accel.NativeBridge` (terrain) and `mcrs.accel.light.NativeLight` (lighting,
//! module [`light`]); all methods `static native`.

pub mod features;
pub mod light;
pub mod memsource;
pub mod terrain;

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JIntArray, JLongArray, JObject, JObjectArray, JString};
use jni::sys::{jfloatArray, jint, jintArray, jlong, jlongArray, jobjectArray, jstring};

pub use memsource::MemSource;
pub use terrain::{NativeGenerator, state_key};

/// Bumped whenever a native signature or wire format changes; the jar checks it.
pub const ABI_VERSION: i32 = 4;

/// Live generators by handle. Handles are never reused; a build in flight keeps its `Arc`.
fn generators() -> &'static Mutex<HashMap<i64, Arc<NativeGenerator>>> {
    static G: OnceLock<Mutex<HashMap<i64, Arc<NativeGenerator>>>> = OnceLock::new();
    G.get_or_init(Default::default)
}
static NEXT_HANDLE: AtomicI64 = AtomicI64::new(1);

pub fn register(g: NativeGenerator) -> i64 {
    let h = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    generators().lock().unwrap_or_else(|e| e.into_inner()).insert(h, Arc::new(g));
    h
}

pub fn lookup(h: i64) -> Result<Arc<NativeGenerator>, String> {
    generators().lock().unwrap_or_else(|e| e.into_inner()).get(&h).cloned().ok_or_else(|| format!("no native generator {h}"))
}

pub fn release(h: i64) -> bool {
    generators().lock().unwrap_or_else(|e| e.into_inner()).remove(&h).is_some()
}

/// Build a generator from a resource blob and a level-stem description:
/// `{"min_y", "height", "has_skylight", "has_ceiling", "settings": id, "biome_source": {...}}`.
/// `biome_names[i]` is the Java registry name of biome `i` (the ids the generator reports).
/// `load_features` also loads the placed features of the biomes (the `features` step).
pub fn create_generator(
    dimension: &str,
    seed: i64,
    blob: &[u8],
    stem_json: &str,
    biome_names: &[String],
    palette_bits: &[i32],
    load_features: bool,
) -> Result<NativeGenerator, String> {
    let src = MemSource::from_blob(blob)?;
    let stem: serde_json::Value = serde_json::from_str(stem_json).map_err(|e| format!("level stem json: {e}"))?;
    let int = |k: &str| -> Result<i32, String> {
        stem.get(k).and_then(|v| v.as_i64()).and_then(|v| i32::try_from(v).ok()).ok_or_else(|| format!("level stem: missing {k}"))
    };
    let dim = mc_worldgen::settings::DimensionDef {
        min_y: int("min_y")?,
        height: int("height")?,
        has_skylight: stem.get("has_skylight").and_then(|v| v.as_bool()).unwrap_or(true),
        has_ceiling: stem.get("has_ceiling").and_then(|v| v.as_bool()).unwrap_or(false),
        settings_name: stem.get("settings").and_then(|v| v.as_str()).ok_or("level stem: missing settings")?.to_owned(),
        biome_source: stem.get("biome_source").cloned().ok_or("level stem: missing biome_source")?,
    };
    if dim.height <= 0 || dim.height > 4064 || dim.height % 16 != 0 || dim.min_y % 16 != 0 {
        return Err(format!("unsupported dimension height {} / min_y {}", dim.height, dim.min_y));
    }
    let index: HashMap<&str, u16> =
        biome_names.iter().enumerate().filter_map(|(i, n)| Some((n.as_str(), u16::try_from(i).ok()?))).collect();
    let generator = mc_worldgen::NoiseChunkGenerator::from_dimension(&src, dimension, &dim, seed, |n| index.get(n).copied(), load_features)
        .map_err(|e| e.0)?;
    NativeGenerator::new(generator, palette_bits)
}

// ---------------------------------------------------------------------------------------------
// JNI plumbing

/// Run `f`, converting `Err` and panics into a pending `RuntimeException` and returning `dflt`.
fn guard<'l, T>(env: &mut JNIEnv<'l>, dflt: T, f: impl FnOnce(&mut JNIEnv<'l>) -> Result<T, String>) -> T {
    let r = catch_unwind(AssertUnwindSafe(|| f(env)));
    let msg = match r {
        Ok(Ok(v)) => return v,
        Ok(Err(m)) => m,
        Err(p) => {
            let s = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned());
            format!("native panic: {}", s.unwrap_or_else(|| "unknown".into()))
        }
    };
    if !env.exception_check().unwrap_or(true) {
        let _ = env.throw_new("java/lang/RuntimeException", msg);
    }
    dflt
}

fn jerr(e: jni::errors::Error) -> String {
    format!("jni: {e}")
}

fn get_string(env: &mut JNIEnv, s: &JString) -> Result<String, String> {
    if s.is_null() {
        return Err("null string".into());
    }
    Ok(env.get_string(s).map_err(jerr)?.into())
}

fn get_ints(env: &mut JNIEnv, a: &JIntArray, max: usize) -> Result<Vec<i32>, String> {
    if a.is_null() {
        return Err("null int[]".into());
    }
    let n = env.get_array_length(a).map_err(jerr)? as usize;
    if n > max {
        return Err(format!("int[] too long ({n})"));
    }
    let mut v = vec![0i32; n];
    env.get_int_array_region(a, 0, &mut v).map_err(jerr)?;
    Ok(v)
}

fn new_string_array(env: &mut JNIEnv, items: &[String]) -> Result<jobjectArray, String> {
    let cls = env.find_class("java/lang/String").map_err(jerr)?;
    let arr = env.new_object_array(items.len() as i32, cls, JObject::null()).map_err(jerr)?;
    for (i, s) in items.iter().enumerate() {
        let js = env.new_string(s).map_err(jerr)?;
        env.set_object_array_element(&arr, i as i32, &js).map_err(jerr)?;
        env.delete_local_ref(js).map_err(jerr)?;
    }
    Ok(arr.into_raw())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_abiVersion<'l>(_env: JNIEnv<'l>, _c: JClass<'l>) -> jint {
    ABI_VERSION
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_version<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>) -> jstring {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let s =
            format!("mcrs_native {} (abi {}, {} {})", env!("CARGO_PKG_VERSION"), ABI_VERSION, std::env::consts::OS, std::env::consts::ARCH);
        Ok(env.new_string(s).map_err(jerr)?.into_raw())
    })
}

/// Canonical keys of every vanilla 26.3 block state, indexed by mcrs state id.
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_blockStateKeys<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>) -> jobjectArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let keys: Vec<String> = (0..mc_data::BlockState::COUNT).map(|i| state_key(mc_data::BlockState(i as u16))).collect();
        new_string_array(env, &keys)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_createGenerator<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    dimension: JString<'l>,
    seed: jlong,
    blob: JByteArray<'l>,
    stem_json: JString<'l>,
    biome_names: JObjectArray<'l>,
    palette_bits: JIntArray<'l>,
    flags: jint,
) -> jlong {
    guard(&mut env, 0, |env| {
        let dimension = get_string(env, &dimension)?;
        let stem = get_string(env, &stem_json)?;
        if blob.is_null() || biome_names.is_null() {
            return Err("null argument".into());
        }
        let blob = env.convert_byte_array(&blob).map_err(jerr)?;
        let n = env.get_array_length(&biome_names).map_err(jerr)?;
        if n as usize > u16::MAX as usize {
            return Err("too many biomes".into());
        }
        let mut names = Vec::with_capacity(n as usize);
        for i in 0..n {
            let o = env.get_object_array_element(&biome_names, i).map_err(jerr)?;
            let s = JString::from(o);
            names.push(get_string(env, &s)?);
            env.delete_local_ref(s).map_err(jerr)?;
        }
        let bits = get_ints(env, &palette_bits, 257)?;
        let g = create_generator(&dimension, seed, &blob, &stem, &names, &bits, flags & 1 != 0)?;
        Ok(register(g))
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_freeGenerator<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) {
    guard(&mut env, (), |_| {
        release(handle);
        Ok(())
    })
}

/// Names of the generator's biomes (index = the biome index used by the terrain wire format).
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_biomeNames<'l>(mut env: JNIEnv<'l>, _c: JClass<'l>, handle: jlong) -> jobjectArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let g = lookup(handle)?;
        let names: Vec<String> = g.generator.core.biomes.names().map(str::to_owned).collect();
        new_string_array(env, &names)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_buildTerrain<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    input: JIntArray<'l>,
) -> jlongArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let g = lookup(handle)?;
        let max = 64 + 9 * g.quarts + 289 + 16 + 8 * (1 << 16) + 3 * (1 << 16);
        let inp = get_ints(env, &input, max)?;
        let out = g.build_terrain(&inp)?;
        let arr = env.new_long_array(out.len() as i32).map_err(jerr)?;
        env.set_long_array_region(&arr, 0, &out).map_err(jerr)?;
        Ok(arr.into_raw())
    })
}

/// Decoration of one chunk (vanilla `applyBiomeDecoration`) as a write log, see `features.rs`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_decorate<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    input: JLongArray<'l>,
) -> jlongArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let g = lookup(handle)?;
        if input.is_null() {
            return Err("null long[]".into());
        }
        let n = env.get_array_length(&input).map_err(jerr)? as usize;
        let max = 64 + 9 * (8 + 6 * 128 + g.sections * 4200 + g.quarts / 4 + 4 * (1 << 20));
        if n > max {
            return Err(format!("decoration input too long ({n})"));
        }
        let mut inp = vec![0i64; n];
        env.get_long_array_region(&input, 0, &mut inp).map_err(jerr)?;
        let out = g.decorate(&inp)?;
        let arr = env.new_long_array(out.len() as i32).map_err(jerr)?;
        env.set_long_array_region(&arr, 0, &out).map_err(jerr)?;
        Ok(arr.into_raw())
    })
}

/// Verification of a decoration: native result of `before` vs vanilla's `after` (null = same).
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_compareDecoration<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    before: JLongArray<'l>,
    after: JLongArray<'l>,
) -> jstring {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let g = lookup(handle)?;
        let max = 64 + 9 * (8 + 6 * 128 + g.sections * 4200 + g.quarts / 4 + 4 * (1 << 20));
        let read = |a: &JLongArray| -> Result<Vec<i64>, String> {
            if a.is_null() {
                return Err("null long[]".into());
            }
            let n = env.get_array_length(a).map_err(jerr)? as usize;
            if n > max {
                return Err(format!("decoration input too long ({n})"));
            }
            let mut v = vec![0i64; n];
            env.get_long_array_region(a, 0, &mut v).map_err(jerr)?;
            Ok(v)
        };
        let (b, a) = (read(&before)?, read(&after)?);
        match g.compare_decoration(&b, &a)? {
            None => Ok(std::ptr::null_mut()),
            Some(d) => Ok(env.new_string(d).map_err(jerr)?.into_raw()),
        }
    })
}

/// Biomes of one chunk (vanilla `doCreateBiomes`), or null when an R-tree tie needs vanilla.
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_buildBiomes<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    chunk_x: jint,
    chunk_z: jint,
) -> jintArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let g = lookup(handle)?;
        let Some(out) = g.build_biomes(chunk_x, chunk_z) else { return Ok(std::ptr::null_mut()) };
        let arr = env.new_int_array(out.len() as i32).map_err(jerr)?;
        env.set_int_array_region(&arr, 0, &out).map_err(jerr)?;
        Ok(arr.into_raw())
    })
}

/// Uncached biome source lookups at quart positions `[qx, qy, qz]*` (startup self-check).
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_sampleBiomes<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    quarts: JIntArray<'l>,
) -> jintArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let g = lookup(handle)?;
        let q = get_ints(env, &quarts, 3 * 65536)?;
        let core = &*g.generator.core;
        let (points, rest) = q.as_chunks::<3>();
        if !rest.is_empty() {
            return Err("quart positions must be [qx, qy, qz] triples".into());
        }
        let out: Vec<i32> = points.iter().map(|p| core.biome_source.biome_at(&core.state, p[0], p[1], p[2]) as i32).collect();
        let arr = env.new_int_array(out.len() as i32).map_err(jerr)?;
        env.set_int_array_region(&arr, 0, &out).map_err(jerr)?;
        Ok(arr.into_raw())
    })
}

/// Uncached noise router samples (`final_density`, `temperature`, ...) at `[x, y, z]*`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_NativeBridge_sampleRouter<'l>(
    mut env: JNIEnv<'l>,
    _c: JClass<'l>,
    handle: jlong,
    field: JString<'l>,
    xyz: JIntArray<'l>,
) -> jfloatArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let g = lookup(handle)?;
        let field = get_string(env, &field)?;
        let p = get_ints(env, &xyz, 3 * 65536)?;
        let (points, rest) = p.as_chunks::<3>();
        if !rest.is_empty() {
            return Err("positions must be [x, y, z] triples".into());
        }
        let mut out = Vec::with_capacity(points.len());
        for c in points {
            out.push(g.generator.sample_router(&field, c[0], c[1], c[2]).ok_or_else(|| format!("unknown router field {field}"))?);
        }
        let arr = env.new_float_array(out.len() as i32).map_err(jerr)?;
        env.set_float_array_region(&arr, 0, &out).map_err(jerr)?;
        Ok(arr.into_raw())
    })
}
