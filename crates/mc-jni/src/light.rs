//! Lighting: JNI surface of `mcrs.accel.light.NativeLight` over `mc-accel-light` (one native
//! light engine per dimension; see that crate and `fabric-mod/README.md`).

use jni::JNIEnv;
use jni::objects::{JByteArray, JClass, JIntArray, JLongArray};
use jni::sys::{jboolean, jint, jlong, jlongArray};
use mc_accel_light::{Engine, create_handle, destroy_handle, table, with_handle};

use crate::{get_ints, guard, jerr};

/// Upper bound for arrays read from Java (a batch's record stream is far smaller).
const MAX_INPUT: usize = 64 * 1024 * 1024;

fn get_bytes(env: &mut JNIEnv, a: &JByteArray, max: usize) -> Result<Vec<u8>, String> {
    if a.is_null() {
        return Err("null byte[]".into());
    }
    let n = env.get_array_length(a).map_err(jerr)? as usize;
    if n > max {
        return Err(format!("byte[] too long ({n})"));
    }
    let mut v = vec![0i8; n];
    env.get_byte_array_region(a, 0, &mut v).map_err(jerr)?;
    Ok(v.into_iter().map(|b| b as u8).collect())
}

fn long_result(env: &mut JNIEnv, values: &[i64]) -> Result<jlongArray, String> {
    let len = i32::try_from(values.len()).map_err(|_| "result too large".to_string())?;
    let array = env.new_long_array(len).map_err(jerr)?;
    env.set_long_array_region(&array, 0, values).map_err(jerr)?;
    Ok(array.into_raw())
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_light_NativeLight_nativeCreate<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    min_y: jint,
    height: jint,
    has_sky: jboolean,
    props: JIntArray<'l>,
    faces: JIntArray<'l>,
    occludes: JByteArray<'l>,
    face_count: jint,
    bedrock: jint,
    air: jint,
) -> jlong {
    guard(&mut env, 0, |env| {
        let props = get_ints(env, &props, MAX_INPUT)?;
        let faces = get_ints(env, &faces, MAX_INPUT)?;
        let occludes = get_bytes(env, &occludes, MAX_INPUT)?;
        let face_count = usize::try_from(face_count).map_err(|_| "negative face count".to_string())?;
        let table = table::build(&props, &faces, &occludes, face_count).map_err(|e| e.to_string())?;
        let engine = Engine::new(min_y, height, has_sky != 0, table, bedrock as u32, air as u32).map_err(|e| e.to_string())?;
        create_handle(engine).map_err(|e| e.to_string())
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_light_NativeLight_nativeDestroy<'l>(mut env: JNIEnv<'l>, _class: JClass<'l>, handle: jlong) {
    guard(&mut env, (), |_| destroy_handle(handle).map_err(|e| e.to_string()));
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_light_NativeLight_nativeRun<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    handle: jlong,
    input: JLongArray<'l>,
    length: jint,
) -> jlongArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        if input.is_null() {
            return Err("null long[]".into());
        }
        let capacity = env.get_array_length(&input).map_err(jerr)?;
        if length < 0 || length > capacity || length as usize > MAX_INPUT {
            return Err(format!("invalid record stream length {length} (array {capacity})"));
        }
        let mut data = vec![0i64; length as usize];
        env.get_long_array_region(&input, 0, &mut data).map_err(jerr)?;
        let out = with_handle(handle, |engine| engine.run(&data)).map_err(|e| e.to_string())?;
        long_result(env, &out)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_mcrs_accel_light_NativeLight_nativeStats<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    handle: jlong,
) -> jlongArray {
    guard(&mut env, std::ptr::null_mut(), |env| {
        let stats = with_handle(handle, |engine| Ok(engine.stats())).map_err(|e| e.to_string())?;
        long_result(env, &stats)
    })
}
