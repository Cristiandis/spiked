//! Roblox JNI bridge implementations.
//!
//! These mirror the native methods Roblox registers through JNI_OnLoad.
//! They are minimal but functional: they store state and return sane values.
use crate::{JInt, JNIEnv, JObject, JString};
use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

static mut GAME_LOADED: bool = false;
static mut PROCESS_TIME: u64 = 0;
pub const OVERLAY_URL_CAPACITY: usize = 8192;
static OVERLAY_STATE: AtomicUsize = AtomicUsize::new(0);
static OVERLAY_URL: [AtomicU8; OVERLAY_URL_CAPACITY] = [const { AtomicU8::new(0) }; OVERLAY_URL_CAPACITY];

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_hideKeyboard(
    _env: JNIEnv,
    _obj: JObject,
) {
    crate::cancel_keyboard_request();
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_exitGameWithError(
    _env: JNIEnv,
    _obj: JObject,
    _code: JInt,
) {
    // Signal exit by setting a global; the app loop checks it.
    unsafe { GAME_LOADED = false; }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_gameLoadedCallback(
    _env: JNIEnv,
    _obj: JObject,
    _time: i64,
) {
    unsafe { GAME_LOADED = true; }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_gameDidLeave(
    _env: JNIEnv,
    _obj: JObject,
) {
    unsafe { GAME_LOADED = false; }
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_onAppShellReloadNeeded(
    _env: JNIEnv,
    _obj: JObject,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_screenOrientationChanged(
    _env: JNIEnv,
    _obj: JObject,
    _orientation: JInt,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_openNativeOverlay(
    env: JNIEnv,
    _obj: JObject,
    url: JString,
    second: JString,
) {
    if OVERLAY_STATE.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
        return;
    }
    let mut buffer = [0u8; OVERLAY_URL_CAPACITY];
    let mut n = crate::copy_string_utf8(second, &mut buffer);
    if !buffer[..n].starts_with(b"https://") {
        n = crate::copy_string_utf8(url, &mut buffer);
    }
    if n == 0 || !(buffer.starts_with(b"https://") || buffer.starts_with(b"http://")) {
        OVERLAY_STATE.store(0, Ordering::Release);
        return;
    }
    let _ = env;
    for (slot, byte) in OVERLAY_URL.iter().zip(buffer.iter()).take(n + 1) {
        slot.store(*byte, Ordering::Relaxed);
    }
    OVERLAY_STATE.store(2, Ordering::Release);
}

pub(crate) fn request_overlay(payload: &[u8]) {
    if payload.is_empty() || payload.len() >= OVERLAY_URL_CAPACITY {
        return;
    }
    if OVERLAY_STATE.compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed).is_err() {
        return;
    }
    for (slot, byte) in OVERLAY_URL.iter().zip(payload.iter().copied().chain([0])) {
        slot.store(byte, Ordering::Relaxed);
    }
    OVERLAY_STATE.store(2, Ordering::Release);
}

/// Takes a pending native overlay URL. This is consumed on the applet thread,
/// where Horizon permits launching the system Web applet.
pub fn take_native_overlay(out: &mut [u8]) -> Option<usize> {
    if OVERLAY_STATE.compare_exchange(2, 3, Ordering::Acquire, Ordering::Relaxed).is_err() {
        return None;
    }
    let mut n = 0;
    while n + 1 < out.len() && n < OVERLAY_URL_CAPACITY {
        let byte = OVERLAY_URL[n].load(Ordering::Relaxed);
        out[n] = byte;
        if byte == 0 { break; }
        n += 1;
    }
    if n >= out.len() { n = out.len().saturating_sub(1); }
    out[n] = 0;
    OVERLAY_STATE.store(0, Ordering::Release);
    (n > 0).then_some(n)
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_onDataModelNotificationCallback(
    _env: JNIEnv,
    _obj: JObject,
    _a: JString,
    _b: JString,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_engine_jni_NativeGLJavaInterface_onLuaTextBoxChangedCallback(
    _env: JNIEnv,
    _obj: JObject,
    _text: JString,
) {
}

#[unsafe(no_mangle)]
pub extern "C" fn Java_com_roblox_universalapp_logging_LoggingProtocol_getProcessTimestamp(
    _env: JNIEnv,
    _obj: JObject,
) -> i64 {
    unsafe { PROCESS_TIME as i64 }
}

/// Set the current monotonic process time (seconds). Called by the app loop.
pub fn set_process_time(t: u64) {
    unsafe { PROCESS_TIME = t; }
}

pub fn game_loaded() -> bool {
    unsafe { GAME_LOADED }
}

static mut INPUT_BUTTONS: u64 = 0;
static mut TOUCH_X: i32 = 0;
static mut TOUCH_Y: i32 = 0;

pub fn set_buttons(b: u64) { unsafe { INPUT_BUTTONS = b; } }
pub fn buttons() -> u64 { unsafe { INPUT_BUTTONS } }
pub fn set_touch(x: i32, y: i32) { unsafe { TOUCH_X = x; TOUCH_Y = y; } }
pub fn touch() -> (i32, i32) { unsafe { (TOUCH_X, TOUCH_Y) } }

pub fn register_all() {}
