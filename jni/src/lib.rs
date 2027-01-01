//! Minimal JNI types and a fake function table for the Switch port.
#![no_std]
extern crate alloc;

use core::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use alloc::{boxed::Box, string::String, vec::Vec};

mod bridges;
pub use bridges::*;

pub type JInt = i32;
pub type JLong = i64;
pub type JShort = i16;
pub type JByte = i8;
pub type JChar = u16;
pub type JFloat = f32;
pub type JDouble = f64;
pub type JBoolean = u8;
pub type JSize = i32;

pub type JObject = *mut core::ffi::c_void;
pub type JClass = JObject;
pub type JString = JObject;
pub type JArray = JObject;
pub type JThrowable = JObject;

pub type JMethodID = *mut core::ffi::c_void;
pub type JFieldID = *mut core::ffi::c_void;

/// JNI native method registration entry.
#[repr(C)]
pub struct JNINativeMethod {
    pub name: *const core::ffi::c_char,
    pub signature: *const core::ffi::c_char,
    pub fn_ptr: *mut core::ffi::c_void,
}

/// A registered native method record.
#[derive(Clone, Copy)]
pub struct RegisteredMethod {
    pub name: *const core::ffi::c_char,
    pub signature: *const core::ffi::c_char,
    pub fn_ptr: *mut core::ffi::c_void,
}

/// JNIEnv is a pointer to the JNI function table.
pub type JNIEnv = *const usize;
/// JavaVM, likewise, is a pointer to its function table.
pub type JavaVM = *const usize;

pub const JNI_TABLE_SIZE: usize = 256;

struct ClassRecord { handle: usize, name: String }
struct ObjectRecord { handle: usize, class: usize, fields: Vec<(String, usize)> }
struct VmState { classes: Vec<ClassRecord>, objects: Vec<ObjectRecord>, bytes: Vec<(usize, Vec<u8>)>, keyboard: Option<(i64, Vec<u8>)> }
impl VmState { const fn new() -> Self { Self { classes: Vec::new(), objects: Vec::new(), bytes: Vec::new(), keyboard: None } } }
unsafe impl Sync for VmState {}
static STATE_LOCK: AtomicBool = AtomicBool::new(false);
static EXCEPTION_CHECK_CALLS: AtomicUsize = AtomicUsize::new(0);
static NEXT_CLASS: AtomicUsize = AtomicUsize::new(0x10_000);
static NEXT_OBJECT: AtomicUsize = AtomicUsize::new(0x20_000);
static mut STATE: VmState = VmState::new();
const AUTH_COOKIE_CAPACITY: usize = 16 * 1024;
static AUTH_LOCK: AtomicBool = AtomicBool::new(false);
static AUTH_COOKIE_LEN: AtomicUsize = AtomicUsize::new(0);
static USER_ID: AtomicI64 = AtomicI64::new(0);
static mut AUTH_COOKIE: [u8; AUTH_COOKIE_CAPACITY] = [0; AUTH_COOKIE_CAPACITY];
const LAUNCH_CAPACITY: usize = 64 * 1024;
static WEB_VIEW_CALLBACK: AtomicUsize = AtomicUsize::new(0);
static WEB_VIEW_CLOSE_CALLBACK: AtomicUsize = AtomicUsize::new(0);
static WEB_VIEW_ECHO_CALLBACK: AtomicUsize = AtomicUsize::new(0);
static LAUNCH_LEN: AtomicUsize = AtomicUsize::new(0);
static LAUNCH_READY: AtomicBool = AtomicBool::new(false);
static mut LAUNCH_JSON: [u8; LAUNCH_CAPACITY] = [0; LAUNCH_CAPACITY];
static DARK_THEME: AtomicBool = AtomicBool::new(true);

/// Sets the theme that the Java theme queries and `selectedTheme` use.
pub fn set_dark_theme(dark: bool) {
    DARK_THEME.store(dark, Relaxed);
}

/// The theme name for `selectedTheme` and `getTheme`.
pub fn theme_name() -> &'static core::ffi::CStr {
    if DARK_THEME.load(Relaxed) { c"Dark" } else { c"Light" }
}

fn system_theme_code() -> JInt {
    if DARK_THEME.load(Relaxed) { 4 } else { 3 }
}


/// Takes the most recent ExperienceProtocol launch JSON, if one arrived.
pub fn take_launch_json(out: &mut [u8]) -> usize {
    if !LAUNCH_READY.swap(false, Acquire) {
        return 0;
    }
    let len = LAUNCH_LEN.load(Acquire).min(out.len());
    unsafe { core::ptr::copy_nonoverlapping(core::ptr::addr_of!(LAUNCH_JSON) as *const u8, out.as_mut_ptr(), len); }
    len
}

/// Keeps the validated `.ROBLOSECURITY` value in memory for native settings
/// and WebView cookie requests. It is never written to logs or disk here.
pub fn set_auth_cookie(input: &[u8]) -> bool {
    let mut value = input;
    while value.first().is_some_and(u8::is_ascii_whitespace) { value = &value[1..]; }
    while value.last().is_some_and(u8::is_ascii_whitespace) { value = &value[..value.len() - 1]; }
    if let Some(rest) = value.strip_prefix(b".ROBLOSECURITY=") { value = rest; }
    if let Some(rest) = value.strip_prefix(b"Cookie: ") { value = rest; }
    if let Some(pos) = value.iter().position(|&b| b == b';' || b == b'\r' || b == b'\n') { value = &value[..pos]; }
    if value.is_empty() || value.len() >= AUTH_COOKIE_CAPACITY || value.iter().any(|&b| b < 0x21 || b > 0x7e) { return false; }
    while AUTH_LOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() { core::hint::spin_loop(); }
    unsafe {
        let dest = &mut *core::ptr::addr_of_mut!(AUTH_COOKIE);
        dest[..value.len()].copy_from_slice(value);
        dest[value.len()] = 0;
        AUTH_COOKIE_LEN.store(value.len(), Release);
    }
    AUTH_LOCK.store(false, Release);
    true
}

pub fn logged_in() -> bool {
    AUTH_COOKIE_LEN.load(Acquire) != 0
}

pub fn set_user_id(value: i64) {
    USER_ID.store(value, Release);
}

pub fn user_id() -> i64 {
    USER_ID.load(Acquire)
}

pub fn auth_cookie(out: &mut [u8]) -> usize {
    while AUTH_LOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() { core::hint::spin_loop(); }
    let len = AUTH_COOKIE_LEN.load(Acquire).min(out.len().saturating_sub(1));
    unsafe { out[..len].copy_from_slice(&(&*core::ptr::addr_of!(AUTH_COOKIE))[..len]); }
    if !out.is_empty() { out[len] = 0; }
    AUTH_LOCK.store(false, Release);
    len
}

pub fn set_web_view_echo_callback(callback: JObject) {
    WEB_VIEW_ECHO_CALLBACK.store(callback as usize, Release);
}

pub fn set_web_view_close_callback(callback: JObject) {
    WEB_VIEW_CLOSE_CALLBACK.store(callback as usize, Release);
}

pub fn set_web_view_callback(callback: JObject) {
    WEB_VIEW_CALLBACK.store(callback as usize, Release);
}

fn with_state<R>(f: impl FnOnce(&mut VmState) -> R) -> R {
    while STATE_LOCK.compare_exchange_weak(false, true, Acquire, Relaxed).is_err() {
        core::hint::spin_loop();
    }
    let result = unsafe { f(&mut *core::ptr::addr_of_mut!(STATE)) };
    STATE_LOCK.store(false, Release);
    result
}

fn intern_class(name: &str) -> usize {
    with_state(|state| {
        if let Some(class) = state.classes.iter().find(|class| class.name == name) {
            return class.handle;
        }
        let handle = NEXT_CLASS.fetch_add(8, Relaxed);
        state.classes.push(ClassRecord { handle, name: String::from(name) });
        handle
    })
}

fn alloc_object(class: usize) -> usize {
    with_state(|state| {
        let handle = NEXT_OBJECT.fetch_add(8, Relaxed);
        state.objects.push(ObjectRecord { handle, class, fields: Vec::new() });
        handle
    })
}

fn synthetic_handle(handle: usize) -> bool {
    with_state(|state| state.classes.iter().any(|c| c.handle == handle)
        || state.objects.iter().any(|o| o.handle == handle))
}

pub fn new_instance(class_name: &str) -> JObject {
    alloc_object(intern_class(class_name)) as JObject
}

pub fn new_utf8(value: &core::ffi::CStr) -> JString {
    new_string_utf(core::ptr::null(), value.as_ptr().cast())
}

pub fn set_object_field(object: JObject, field: &str, value: JObject) {
    set_field_value(object as usize, field, value as usize);
}
pub fn get_object_field_value(object: JObject, field: &str) -> JObject {
    get_field_value(object as usize, field).unwrap_or(0) as JObject
}
pub fn copy_string_utf8(string: JString, out: &mut [u8]) -> usize {
    if string.is_null() || out.is_empty() || (string as usize) < 0x1_0000 || synthetic_handle(string as usize) {
        return 0;
    }
    let bytes = unsafe { core::ffi::CStr::from_ptr(string.cast()) }.to_bytes();
    let n = bytes.len().min(out.len().saturating_sub(1));
    out[..n].copy_from_slice(&bytes[..n]);
    out[n] = 0;
    n
}
pub fn set_int_field_value(object: JObject, field: &str, value: JInt) {
    set_field_value(object as usize, field, value as usize);
}
pub fn set_long_field_value(object: JObject, field: &str, value: JLong) {
    set_field_value(object as usize, field, value as usize);
}
pub fn set_boolean_field_value(object: JObject, field: &str, value: JBoolean) {
    set_field_value(object as usize, field, value as usize);
}
pub fn set_float_field_value(object: JObject, field: &str, value: JFloat) {
    set_field_value(object as usize, field, value.to_bits() as usize);
}

fn set_field_value(object: usize, name: &str, value: usize) {
    with_state(|state| {
        if let Some(instance) = state.objects.iter_mut().find(|o| o.handle == object) {
            if let Some((_, old)) = instance.fields.iter_mut().find(|(key, _)| key == name) {
                *old = value;
            } else {
                instance.fields.push((String::from(name), value));
            }
        }
    });
}

fn get_field_value(object: usize, name: &str) -> Option<usize> {
    with_state(|state| state.objects.iter().find(|o| o.handle == object)
        .and_then(|instance| instance.fields.iter().find(|(key, _)| key == name).map(|(_, value)| *value)))
}

static LOGGER: AtomicUsize = AtomicUsize::new(0);

/// Receives a line for every JNI lookup and unimplemented call.
pub fn set_logger(f: fn(&str)) {
    LOGGER.store(f as usize, Relaxed);
}

fn log(line: &str) {
    let f = LOGGER.load(Relaxed);
    if f != 0 {
        // SAFETY: only `set_logger` stores here.
        unsafe { core::mem::transmute::<usize, fn(&str)>(f)(line) }
    }
}

fn log_name(what: &str, name: *const u8) {
    if !name.is_null() {
        // SAFETY: JNI passes NUL-terminated names.
        let name = unsafe { core::ffi::CStr::from_ptr(name.cast()) };
        log(&alloc::format!("{what} {}", name.to_string_lossy()));
    }
}

/// Names the table slot of a function that is not written yet.
extern "C" fn unimplemented_slot<const N: usize>() -> usize {
    log(&alloc::format!("unimplemented JNIEnv slot {N}"));
    0
}

fn fill_unimplemented(table: &mut [usize; JNI_TABLE_SIZE]) {
    macro_rules! row {
        ($hi:literal: $($lo:literal)*) => {
            $(table[$hi * 16 + $lo] = unimplemented_slot::<{ $hi * 16 + $lo }> as *const () as usize;)*
        };
    }
    macro_rules! rows {
        ($($hi:literal)*) => { $(row!($hi: 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);)* };
    }
    rows!(0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
}

extern "C" fn get_java_vm(_env: *mut JNIEnv, vm: *mut *const JavaVM) -> JInt {
    // SAFETY: JNI passes a valid out pointer.
    unsafe { vm.write((&raw mut VM_HOLDER).cast()) };
    0
}

extern "C" fn find_class(_env: JNIEnv, name: *const u8) -> JObject {
    log_name("FindClass", name);
    if name.is_null() { return core::ptr::null_mut(); }
    let text = unsafe { core::ffi::CStr::from_ptr(name.cast()) }.to_string_lossy();
    intern_class(&text) as JObject
}

extern "C" fn get_method_id(
    _env: JNIEnv,
    _clazz: JClass,
    name: *const u8,
    _sig: *const u8,
) -> *mut core::ffi::c_void {
    log_name("GetMethodID", name);
    name.cast_mut().cast()
}

extern "C" fn get_field_id(
    _env: JNIEnv,
    _clazz: JClass,
    name: *const u8,
    _sig: *const u8,
) -> *mut core::ffi::c_void {
    log_name("GetFieldID", name);
    name.cast_mut().cast()
}

extern "C" fn get_boolean_field(
    _env: JNIEnv,
    object: JObject,
    id: JFieldID,
) -> JBoolean {
    // Our synthetic Android device reports the native aarch64 ABI. Other
    // boolean Java fields default to false until a bridge provides state.
    let name = if id.is_null() { "" } else { unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") } };
    let value = get_field_value(object as usize, name).map(|v| v as u8).unwrap_or_else(|| u8::from(name == "cpu64Bit"));
    log(&alloc::format!("GetBooleanField {name} object={:#x} value={value}", object as usize));
    value
}

extern "C" fn get_int_field(_env: JNIEnv, object: JObject, id: JFieldID) -> JInt {
    if id.is_null() { return 0; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    get_field_value(object as usize, name).map(|v| v as JInt).unwrap_or_else(|| match name {
        "width" | "screenWidth" => 1280,
        "height" | "screenHeight" => 720,
        "densityDpi" => 240,
        "sdkVersion" | "osVersion" | "SDK_INT" | "sdkInt" => 33,
        _ => 0,
    })
}

extern "C" fn get_float_field(_env: JNIEnv, object: JObject, id: JFieldID) -> JFloat {
    if id.is_null() { return 0.0; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    let value = f32::from_bits(get_field_value(object as usize, name).unwrap_or(0) as u32);
    log(&alloc::format!("GetFloatField {name} object={:#x} value={value}", object as usize));
    value
}

extern "C" fn get_long_field(_env: JNIEnv, object: JObject, id: JFieldID) -> JLong {
    if id.is_null() { return 0; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    get_field_value(object as usize, name).unwrap_or(0) as JLong
}

extern "C" fn exception_check(_env: JNIEnv) -> JBoolean {
    // The stub VM never creates a pending Java exception.
    EXCEPTION_CHECK_CALLS.fetch_add(1, Relaxed);
    0
}

/// Count of ExceptionCheck calls, included in native crash diagnostics.
pub fn exception_check_calls() -> usize {
    EXCEPTION_CHECK_CALLS.load(Acquire)
}

/// Runtime addresses for checking the JNI ExceptionCheck table entry.
pub fn exception_check_table_addresses() -> (usize, usize, usize) {
    let table = core::ptr::addr_of!(JNI_TABLE) as usize;
    let slot = unsafe { *core::ptr::addr_of!(JNI_TABLE).cast::<usize>().add(228) };
    let implementation = exception_check as *const () as usize;
    (table, slot, implementation)
}

/// Address and table pointer of the canonical JNIEnv wrapper.
pub fn environment_addresses() -> (usize, usize) {
    let wrapper = INITIAL_ENV.load(Acquire);
    let table = if wrapper == 0 { 0 } else { unsafe { *(wrapper as *const usize) } };
    (wrapper, table)
}

extern "C" fn get_static_method_id(
    _env: JNIEnv,
    _clazz: JClass,
    name: *const u8,
    _sig: *const u8,
) -> *mut core::ffi::c_void {
    log_name("GetStaticMethodID", name);
    name.cast_mut().cast()
}

fn static_method_name(id: usize) -> Option<&'static str> {
    if id == 0 { return None; }
    unsafe { core::ffi::CStr::from_ptr(id as *const core::ffi::c_char).to_str().ok() }
}

#[repr(C)]
pub struct VaList {
    pub stack: *mut u8,
    pub gr_top: *mut u8,
    pub vr_top: *mut u8,
    pub gr_offs: i32,
    pub vr_offs: i32,
}

unsafe fn va_args(vl: &mut VaList) -> [i64; 4] {
    let mut out = [0i64; 4];
    for i in 0..4 {
        if vl.gr_offs < 0 {
            let p = vl.gr_top.offset(vl.gr_offs as isize) as *const i64;
            out[i] = *p;
            vl.gr_offs += 8;
        } else {
            let p = vl.stack as *const i64;
            out[i] = *p;
            vl.stack = vl.stack.add(8);
        }
    }
    out
}

extern "C" fn call_static_void_method_v(
    env: JNIEnv,
    _clazz: JClass,
    method: JMethodID,
    vl: *mut VaList,
) {
    let args = unsafe { va_args(&mut *vl) };
    let a0 = args[0];
    let a1 = args[1];
    let a2 = args[2] as JObject;
    let name = match static_method_name(method as usize) {
        Some(n) => n,
        None => {
            log(&alloc::format!("CallStaticVoidMethodV unknown id {}", method as usize));
            return;
        }
    };
    log(&alloc::format!("CallStaticVoidMethodV {}", name));
    match name {
        "showKeyboard" => request_keyboard(a0, a2 as usize),
        "hideKeyboard" => bridges::Java_com_roblox_engine_jni_NativeGLJavaInterface_hideKeyboard(
            env, core::ptr::null_mut(),
        ),
        "gameLoadedCallback" => {
            bridges::Java_com_roblox_engine_jni_NativeGLJavaInterface_gameLoadedCallback(env, core::ptr::null_mut(), a0)
        }
        "gameDidLeave" => {
            bridges::Java_com_roblox_engine_jni_NativeGLJavaInterface_gameDidLeave(env, core::ptr::null_mut())
        }
        "exitGameWithError" => {
            bridges::Java_com_roblox_engine_jni_NativeGLJavaInterface_exitGameWithError(env, core::ptr::null_mut(), a0 as JInt)
        }
        "screenOrientationChanged" => {
            bridges::Java_com_roblox_engine_jni_NativeGLJavaInterface_screenOrientationChanged(env, core::ptr::null_mut(), a0 as JInt)
        }
        "openNativeOverlay" => {
            bridges::Java_com_roblox_engine_jni_NativeGLJavaInterface_openNativeOverlay(env, core::ptr::null_mut(), a0 as JString, a1 as JString)
        }
        "onDataModelNotificationCallback" => {
            let mut kind = [0u8; 96];
            let n = copy_string_utf8(a0 as JString, &mut kind);
            log(&alloc::format!("notification {}", alloc::string::String::from_utf8_lossy(&kind[..n])));
        }
        "onLuaTextBoxChangedCallback" => {
            bridges::Java_com_roblox_engine_jni_NativeGLJavaInterface_onLuaTextBoxChangedCallback(env, core::ptr::null_mut(), a0 as JString)
        }
        _ => {}
    }
}

fn request_keyboard(textbox: i64, text: usize) {
    with_state(|state| {
        let initial = state.bytes.iter().find(|(handle, _)| *handle == text).map(|(_, data)| data.clone()).unwrap_or_default();
        state.keyboard = Some((textbox, initial));
    });
}

pub fn take_keyboard_request() -> Option<(i64, Vec<u8>)> {
    with_state(|state| state.keyboard.take())
}

pub(crate) fn cancel_keyboard_request() {
    with_state(|state| state.keyboard = None);
}

extern "C" fn new_byte_array(_env: JNIEnv, length: JSize) -> JArray {
    let array = alloc_object(intern_class("[B"));
    let len = length.max(0) as usize;
    set_field_value(array, "__length", len);
    with_state(|state| state.bytes.push((array, alloc::vec![0; len])));
    array as JArray
}

extern "C" fn set_byte_array_region(_env: JNIEnv, array: JArray, start: JSize, len: JSize, source: *const u8) {
    if start < 0 || len <= 0 || source.is_null() { return; }
    with_state(|state| {
        if let Some((_, data)) = state.bytes.iter_mut().find(|(handle, _)| *handle == array as usize) {
            if let Some(target) = data.get_mut(start as usize..start as usize + len as usize) {
                unsafe { core::ptr::copy_nonoverlapping(source, target.as_mut_ptr(), target.len()); }
            }
        }
    });
}

fn string_bytes(string: JString) -> JArray {
    let data = if string.is_null() || (string as usize) < 0x1_0000 || synthetic_handle(string as usize) {
        Vec::new()
    } else {
        unsafe { core::ffi::CStr::from_ptr(string.cast()) }.to_bytes().to_vec()
    };
    let array = alloc_object(intern_class("[B"));
    set_field_value(array, "__length", data.len());
    with_state(|state| state.bytes.push((array, data)));
    array as JArray
}

extern "C" fn get_byte_array_elements(_env: JNIEnv, array: JArray, is_copy: *mut JBoolean) -> *mut u8 {
    if !is_copy.is_null() { unsafe { is_copy.write(0) }; }
    with_state(|state| state.bytes.iter_mut().find(|(handle, _)| *handle == array as usize)
        .map_or(core::ptr::null_mut(), |(_, data)| data.as_mut_ptr()))
}

extern "C" fn release_byte_array_elements(_env: JNIEnv, _array: JArray, _elements: *mut u8, _mode: JInt) {}

extern "C" fn get_byte_array_region(_env: JNIEnv, array: JArray, start: JSize, len: JSize, out: *mut u8) {
    if start < 0 || len <= 0 || out.is_null() { return; }
    with_state(|state| {
        if let Some((_, data)) = state.bytes.iter().find(|(handle, _)| *handle == array as usize) {
            if let Some(part) = data.get(start as usize..start as usize + len as usize) {
                unsafe { core::ptr::copy_nonoverlapping(part.as_ptr(), out, part.len()); }
            }
        }
    });
}

extern "C" fn call_static_long_method_v(
    env: JNIEnv,
    _clazz: JClass,
    method: JMethodID,
    _vl: *mut VaList,
) -> JLong {
    let name = match static_method_name(method as usize) {
        Some(n) => n,
        None => return 0,
    };
    log(&alloc::format!("CallStaticLongMethodV {}", name));
    if name == "getProcessTimestamp" {
        return bridges::Java_com_roblox_universalapp_logging_LoggingProtocol_getProcessTimestamp(env, core::ptr::null_mut());
    }
    if name == "getUserId" {
        if !logged_in() {
            return -1;
        }
        let id = user_id();
        if id != 0 {
            return id;
        }
        return -1;
    }
    0
}

extern "C" fn call_static_int_method_v(
    _env: JNIEnv,
    _clazz: JClass,
    method: JMethodID,
    _vl: *mut VaList,
) -> JInt {
    let name = match static_method_name(method as usize) {
        Some(n) => n,
        None => return 0,
    };
    log(&alloc::format!("CallStaticIntMethodV {}", name));
    if name == "getSystemTheme" { return system_theme_code(); }
    0
}

extern "C" fn call_long_method_v(
    _env: JNIEnv,
    object: JObject,
    method: JMethodID,
    _vl: *mut VaList,
) -> JLong {
    if method.is_null() {
        return 0;
    }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    let field = normalized_getter_field(name).unwrap_or_else(|| String::from(getter_field(name)));
    get_field_value(object as usize, &field).map(|value| value as JLong).unwrap_or(0)
}

extern "C" fn call_int_method(_env: JNIEnv, object: JObject, method: JMethodID) -> JInt {
    let Some(name) = (if method.is_null() { None } else { unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().ok() } }) else { return 0; };
    if name == "getSystemTheme" { return system_theme_code(); }
    let field = normalized_getter_field(name).unwrap_or_else(|| String::from(getter_field(name)));
    get_field_value(object as usize, &field).map(|v| v as JInt).unwrap_or_else(|| match field.as_str() {
        "width" | "screenWidth" => 1280,
        "height" | "screenHeight" => 720,
        "densityDpi" => 240,
        "sdkVersion" => 33,
        _ => 0,
    })
}

extern "C" fn call_void_method(_env: JNIEnv, _obj: JObject, _method: JMethodID) {}

fn getter_field(name: &str) -> &str {
    let suffix = name.strip_prefix("get").or_else(|| name.strip_prefix("is"));
    let Some(suffix) = suffix else { return name; };
    if suffix.is_empty() { return name; }
    // Method strings are static in the loaded ELF; this small result is used
    // only during a lookup, so return the source name if no known field match.
    suffix
}

fn normalized_getter_field(name: &str) -> Option<String> {
    let suffix = name.strip_prefix("get").or_else(|| name.strip_prefix("is"))?;
    if suffix.is_empty() { return None; }
    let mut bytes = Vec::from(suffix.as_bytes());
    bytes[0] = bytes[0].to_ascii_lowercase();
    String::from_utf8(bytes).ok()
}

fn object_method_field(name: &str) -> String {
    normalized_getter_field(name).unwrap_or_else(|| String::from(name))
}

static APP_VERSION: core::sync::atomic::AtomicPtr<core::ffi::c_char> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

pub fn set_app_version(version: &'static core::ffi::CStr) {
    APP_VERSION.store(version.as_ptr().cast_mut(), core::sync::atomic::Ordering::Release);
}

pub fn app_version() -> &'static core::ffi::CStr {
    let version = APP_VERSION.load(core::sync::atomic::Ordering::Acquire);
    if version.is_null() {
        c"0.0.0.0"
    } else {
        // SAFETY: only `set_app_version` stores here, from a static string.
        unsafe { core::ffi::CStr::from_ptr(version) }
    }
}

fn make_device_static_params() -> JObject {
    let obj = new_instance("com/roblox/engine/jni/model/DeviceStaticParams");
    for (field, value) in [
        ("osVersion", c"Android 13"),
        ("deviceName", c"Nintendo Switch"),
        ("appVersion", app_version()),
        ("manufacturer", c"Nintendo"),
        ("model", c"Nintendo Switch"),
        ("brand", c"Nintendo"),
        ("device", c"Switch"),
        ("deviceSku", c"nintendo-switch"),
        ("appBuildVariant", c"switch-homebrew"),
        ("socModel", c"Tegra X1"),
        ("soc_model", c"Tegra X1"),
    ] {
        set_object_field(obj, field, new_utf8(value));
    }
    set_boolean_field_value(obj, "cpu64Bit", 1);
    for (field, value) in [
        ("screenWidth", 1280),
        ("screenHeight", 720),
        ("screenDensityDpi", 160),
        ("apiVersion", 33),
        ("sdkVersion", 33),
    ] {
        set_int_field_value(obj, field, value);
    }
    set_float_field_value(obj, "density", 1.0);
    set_float_field_value(obj, "scaledDensity", 1.0);
    set_float_field_value(obj, "xdpi", 160.0);
    set_float_field_value(obj, "ydpi", 160.0);
    obj
}

/// Resolves a class name from `ClassLoader.loadClass` or `findClass`.
fn class_object_for_name(name: JObject) -> JObject {
    let mut bytes = [0u8; 512];
    let n = copy_string_utf8(name as JString, &mut bytes);
    if n == 0 { return core::ptr::null_mut(); }
    let path = String::from_utf8_lossy(&bytes[..n]).replace('.', "/");
    intern_class(&path) as JObject
}

/// One-argument varargs `CallObjectMethod`: on aarch64 the first variadic
/// argument arrives like a fourth fixed argument.
extern "C" fn call_object_method_varargs(env: JNIEnv, object: JObject, method: JMethodID, arg0: usize) -> JObject {
    if method.is_null() { return core::ptr::null_mut(); }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    if matches!(name, "loadClass" | "findClass") {
        return class_object_for_name(arg0 as JObject);
    }
    call_object_method(env, object, method)
}

/// `CallObjectMethodA`: `args` points to an array of `jvalue`.
extern "C" fn call_object_method_array(env: JNIEnv, object: JObject, method: JMethodID, args: *const usize) -> JObject {
    if method.is_null() { return core::ptr::null_mut(); }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    if matches!(name, "loadClass" | "findClass") {
        if args.is_null() { return core::ptr::null_mut(); }
        return class_object_for_name(unsafe { *args } as JObject);
    }
    call_object_method(env, object, method)
}

fn call_object_method(_env: JNIEnv, object: JObject, method: JMethodID) -> JObject {
    if method.is_null() { return core::ptr::null_mut(); }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    if matches!(name, "getCookie" | "nativeGetCookiesForDomain") {
        return cookie_header_string(_env);
    }
    if matches!(name, "getLocale" | "getRobloxLocale" | "getGameLocale") {
        log(&alloc::format!("CallObjectMethod {name} -> en_us"));
        return new_utf8(c"en_us");
    }
    // The public addresses of this device's own network interfaces. Behind a router
    // there are none. Roblox does not check for null here and would crash.
    if name == "getPublicIPv4Addresseses" {
        return new_utf8(c"");
    }
    if name == "getDeviceStaticParams" {
        log("CallObjectMethod getDeviceStaticParams -> Nintendo Switch");
        return make_device_static_params();
    }
    let user_text = match name {
        "getUsername" | "getDisplayName" if logged_in() => Some(c"SwitchPlayer"),
        "getUsername" | "getDisplayName" => Some(c""),
        "getAlternateName" => Some(c""),
        "getPlatformName" => Some(c"Nintendo Switch"),
        "getTheme" => Some(theme_name()),
        _ => None,
    };
    if let Some(value) = user_text {
        log(&alloc::format!("CallObjectMethod {name} -> default user value"));
        return new_utf8(value);
    }
    if name == "getBytes" {
        return string_bytes(object);
    }
    if name == "getClassLoader" {
        let field = object_method_field(name);
        if let Some(value) = get_field_value(object as usize, &field) {
            return value as JObject;
        }
        let value = new_instance("java/lang/ClassLoader");
        log(&alloc::format!("CallObjectMethod getClassLoader object={:#x} -> {:#x}", object as usize, value as usize));
        return value;
    }
    let field = object_method_field(name);
    let value = get_field_value(object as usize, &field).unwrap_or(0);
    log(&alloc::format!("CallObjectMethod {name} object={:#x} field={field} result={value:#x}", object as usize));
    value as JObject
}

fn cookie_header_string(env: JNIEnv) -> JString {
    let mut value = [0u8; AUTH_COOKIE_CAPACITY];
    let len = auth_cookie(&mut value);
    log(&alloc::format!("cookie_header_string called, len={len}"));
    if len == 0 { return core::ptr::null_mut(); }
    let mut header = alloc::vec::Vec::with_capacity(len + 16);
    header.extend_from_slice(b".ROBLOSECURITY=");
    header.extend_from_slice(&value[..len]);
    header.push(0);
    new_string_utf(env, header.as_ptr())
}

extern "C" fn call_object_method_v(env: JNIEnv, object: JObject, method: JMethodID, vl: *mut VaList) -> JObject {
    if method.is_null() { return core::ptr::null_mut(); }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    if matches!(name, "getCookie" | "nativeGetCookiesForDomain") { log(&alloc::format!("cookie requested via {name}")); return cookie_header_string(env); }
    let args = if vl.is_null() { [0; 4] } else { unsafe { va_args(&mut *vl) } };
    if matches!(name, "loadClass" | "findClass") {
        return class_object_for_name(args[0] as JObject);
    }
    if name == "run" {
        log("WebView availability requested");
        return new_utf8(c"{\"available\":true}");
    }
    if name == "nativeGetCookiesInNetscapeFormat" {
        let mut domain = [0u8; 256];
        let n = copy_string_utf8(args[0] as JString, &mut domain);
        let mut value = [0u8; AUTH_COOKIE_CAPACITY];
        let len = auth_cookie(&mut value);
        if len == 0 { return core::ptr::null_mut(); }
        let host = core::str::from_utf8(&domain[..n]).unwrap_or("roblox.com");
        let host = host.strip_prefix("https://").or_else(|| host.strip_prefix("http://")).unwrap_or(host).split('/').next().unwrap_or("roblox.com");
        let mut result = alloc::vec::Vec::new();
        result.extend_from_slice(b".");
        result.extend_from_slice(host.trim_start_matches('.').as_bytes());
        result.extend_from_slice(b"\tTRUE\t/\tTRUE\t2147483647\t.ROBLOSECURITY\t");
        result.extend_from_slice(&value[..len]);
        result.push(0);
        return new_string_utf(env, result.as_ptr());
    }
    call_object_method(env, object, method)
}

extern "C" fn call_void_method_v(env: JNIEnv, object: JObject, method: JMethodID, vl: *mut VaList) {
    if method.is_null() || vl.is_null() { return; }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    let args = unsafe { va_args(&mut *vl) };
    if name == "onSetCookie" {
        let array = args[0] as JArray;
        for i in 0..get_array_length(env, array).min(128) {
            let item = get_object_array_element(env, array, i) as JString;
            let mut bytes = [0u8; AUTH_COOKIE_CAPACITY];
            let len = copy_string_utf8(item, &mut bytes);
            let key = b".ROBLOSECURITY=";
            if let Some(at) = bytes[..len].windows(key.len()).position(|w| w == key) {
                let _ = set_auth_cookie(&bytes[at..len]);
            }
        }
        return;
    }
    if name == "onItemSet" {
        let mut payload = [0u8; OVERLAY_URL_CAPACITY];
        let n = copy_string_utf8(args[0] as JString, &mut payload);
        log(&alloc::format!("BrowserService request: {n} bytes"));
        bridges::request_overlay(&payload[..n]);
        return;
    }
    if name == "run" && object as usize == WEB_VIEW_ECHO_CALLBACK.load(Acquire) {
        log("WebView handleWindowClose echo received");
        return;
    }
    if name == "run" && object as usize == WEB_VIEW_CLOSE_CALLBACK.load(Acquire) {
        log("WebView closeWindow received");
        return;
    }
    if name == "run" && object as usize == WEB_VIEW_CALLBACK.load(Acquire) {
        let mut payload = [0u8; OVERLAY_URL_CAPACITY];
        let n = copy_string_utf8(args[0] as JString, &mut payload);
        log(&alloc::format!("WebView openWindow: {n} bytes"));
        bridges::request_overlay(&payload[..n]);
        return;
    }
    if name == "run" {
        let mut msg = Vec::new();
        if msg.try_reserve_exact(LAUNCH_CAPACITY).is_err() { return; }
        msg.resize(LAUNCH_CAPACITY, 0);
        let n = copy_string_utf8(args[0] as JString, &mut msg);
        // Length only: launch data can contain private server codes.
        log(&alloc::format!("message bus run: {n} bytes, has placeId={}",
            msg[..n].windows(7).any(|w| w == b"placeId")));
        if n > 0 && n <= LAUNCH_CAPACITY && msg[..n].windows(7).any(|w| w == b"placeId") {
            unsafe { core::ptr::copy_nonoverlapping(msg.as_ptr(), core::ptr::addr_of_mut!(LAUNCH_JSON) as *mut u8, n); }
            LAUNCH_LEN.store(n, Release);
            LAUNCH_READY.store(true, Release);
        }
        return;
    }
    if name == "setCookie" {
        let cookie = args[1] as JString;
        let mut bytes = [0u8; AUTH_COOKIE_CAPACITY];
        let len = copy_string_utf8(cookie, &mut bytes);
        // Other cookies come through here too and must not replace the login.
        let mut key = [0u8; 256];
        let n = copy_string_utf8(args[0] as JString, &mut key);
        if &key[..n] == b".ROBLOSECURITY" || bytes[..len].starts_with(b".ROBLOSECURITY=") {
            let _ = set_auth_cookie(&bytes[..len]);
        }
    }
}

extern "C" fn call_boolean_method_v(_env: JNIEnv, object: JObject, method: JMethodID, _vl: *mut VaList) -> JBoolean {
    if method.is_null() { return 0; }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    if name == "setCookiesFromDisk" {
        let mut cookie = [0u8; AUTH_COOKIE_CAPACITY];
        return u8::from(auth_cookie(&mut cookie) != 0);
    }
    call_boolean_method(_env, object, method)
}

extern "C" fn call_boolean_method(_env: JNIEnv, object: JObject, method: JMethodID) -> JBoolean {
    if method.is_null() { return 0; }
    let name = unsafe { core::ffi::CStr::from_ptr(method.cast()).to_str().unwrap_or("") };
    if matches!(name, "supportsAAudio" | "isSystemThemeAvailable") { return 1; }
    let field = object_method_field(name);
    let value = get_field_value(object as usize, &field).map(|value| value as JBoolean).unwrap_or(0);
    log(&alloc::format!("CallBooleanMethod {name} object={:#x} field={field} result={value}", object as usize));
    value
}

extern "C" fn new_object(_env: JNIEnv, class: JClass, _method: JMethodID) -> JObject {
    alloc_object(class as usize) as JObject
}

extern "C" fn new_object_array(_env: JNIEnv, length: JSize, _class: JClass, initial: JObject) -> JArray {
    let array = alloc_object(intern_class("[Ljava/lang/Object;")) as JObject;
    set_field_value(array as usize, "__length", length.max(0) as usize);
    if !initial.is_null() {
        for index in 0..length.max(0).min(256) {
            set_field_value(array as usize, &alloc::format!("#{index}"), initial as usize);
        }
    }
    array
}

extern "C" fn get_array_length(_env: JNIEnv, array: JArray) -> JSize {
    get_field_value(array as usize, "__length").unwrap_or(0) as JSize
}

extern "C" fn get_object_array_element(_env: JNIEnv, array: JArray, index: JSize) -> JObject {
    if index < 0 { return core::ptr::null_mut(); }
    get_field_value(array as usize, &alloc::format!("#{index}"))
        .unwrap_or(0) as JObject
}

extern "C" fn set_object_array_element(_env: JNIEnv, array: JArray, index: JSize, value: JObject) {
    if index < 0 { return; }
    set_field_value(array as usize, &alloc::format!("#{index}"), value as usize);
}

extern "C" fn get_static_field_id(_env: JNIEnv, _class: JClass, name: *const u8, _sig: *const u8) -> JFieldID { name.cast_mut().cast() }

extern "C" fn get_static_object_field(_env: JNIEnv, class: JClass, id: JFieldID) -> JObject {
    if id.is_null() { return core::ptr::null_mut(); }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    let value = match get_field_value(class as usize, name) {
        Some(v) => v as JObject,
        None => match name {
            "RELEASE" => new_utf8(c"13") as JObject,
            "MANUFACTURER" => new_utf8(c"Nintendo") as JObject,
            "MODEL" => new_utf8(c"Nintendo Switch") as JObject,
            "DEVICE" => new_utf8(c"Switch") as JObject,
            "BRAND" => new_utf8(c"Nintendo") as JObject,
            "PRODUCT" => new_utf8(c"switch") as JObject,
            "HARDWARE" => new_utf8(c"nx") as JObject,
            "FINGERPRINT" => new_utf8(c"Nintendo/Switch/Switch:13") as JObject,
            "CODENAME" => new_utf8(c"REL") as JObject,
            "ID" => new_utf8(c"13") as JObject,
            _ => core::ptr::null_mut(),
        },
    };
    log(&alloc::format!("GetStaticObjectField {name} = {:#x}", value as usize));
    value
}

extern "C" fn get_static_int_field(_env: JNIEnv, class: JClass, id: JFieldID) -> JInt {
    if id.is_null() { return 0; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    let value = match name {
        "SDK_INT" => 33,
        _ => get_field_value(class as usize, name).unwrap_or(0) as JInt,
    };
    log(&alloc::format!("GetStaticIntField {name} = {value}"));
    value
}

extern "C" fn get_object_field(_env: JNIEnv, object: JObject, id: JFieldID) -> JObject {
    if id.is_null() { return core::ptr::null_mut(); }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    let value = get_field_value(object as usize, name).unwrap_or(0);
    log(&alloc::format!("GetObjectField {name} object={:#x} value={value:#x}", object as usize));
    if name == "osVersion" {
        let mut buf = [0u8; 32];
        let n = copy_string_utf8(value as JString, &mut buf);
        log(&alloc::format!("GetObjectField osVersion string = {}", core::str::from_utf8(&buf[..n]).unwrap_or("")));
    }
    value as JObject
}

extern "C" fn jni_set_object_field(_env: JNIEnv, object: JObject, id: JFieldID, value: JObject) {
    if id.is_null() { return; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    set_field_value(object as usize, name, value as usize);
}

extern "C" fn set_boolean_field(_env: JNIEnv, object: JObject, id: JFieldID, value: JBoolean) {
    if id.is_null() { return; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    set_field_value(object as usize, name, value as usize);
}

extern "C" fn set_int_field(_env: JNIEnv, object: JObject, id: JFieldID, value: JInt) {
    if id.is_null() { return; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    set_field_value(object as usize, name, value as usize);
}

extern "C" fn set_long_field(_env: JNIEnv, object: JObject, id: JFieldID, value: JLong) {
    if id.is_null() { return; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    set_field_value(object as usize, name, value as usize);
}

extern "C" fn set_float_field(_env: JNIEnv, object: JObject, id: JFieldID, value: JFloat) {
    if id.is_null() { return; }
    let name = unsafe { core::ffi::CStr::from_ptr(id.cast()).to_str().unwrap_or("") };
    set_field_value(object as usize, name, value.to_bits() as usize);
}

extern "C" fn new_global_ref(_env: JNIEnv, obj: JObject) -> JObject {
    obj
}

extern "C" fn delete_global_ref(_env: JNIEnv, _obj: JObject) {}

extern "C" fn delete_local_ref(_env: JNIEnv, _obj: JObject) {}

extern "C" fn exception_clear(_env: JNIEnv) {}

extern "C" fn register_natives(
    _env: JNIEnv,
    _clazz: JClass,
    methods: *const JNINativeMethod,
    n: JInt,
) -> JInt {
    if methods.is_null() || n <= 0 {
        return 0;
    }
    unsafe {
        let base = core::ptr::addr_of_mut!(REGISTERED) as *mut alloc::vec::Vec<RegisteredMethod>;
        if (*base).capacity() == 0 && (*base).is_empty() {}
        for i in 0..n as usize {
            let m = &*methods.add(i);
            log_name("RegisterNatives", m.name.cast());
            (*base).push(RegisteredMethod {
                name: m.name,
                signature: m.signature,
                fn_ptr: m.fn_ptr,
            });
        }
    }
    0
}

extern "C" fn get_version(_env: JNIEnv) -> JInt {
    0x0001_0008 // JNI_VERSION_1_8
}

extern "C" fn get_object_class(_env: JNIEnv, object: JObject) -> JClass {
    if object.is_null() { return core::ptr::null_mut(); }
    let handle = object as usize;
    with_state(|state| {
        state.objects.iter().find(|o| o.handle == handle).map(|o| o.class)
            .or_else(|| state.classes.iter().find(|c| c.handle == handle).map(|c| c.handle))
            .unwrap_or(1)
    }) as JClass
}

// JavaVM functions
extern "C" fn jvm_get_env(jvm: *mut JavaVM, env: *mut *mut JNIEnv, version: JInt) -> JInt {
    let _ = (jvm, version);
    unsafe {
        if !env.is_null() {
            *env = new_environment() as *mut JNIEnv;
        }
    }
    0 // JNI_OK
}

extern "C" fn jvm_attach_current_thread(
    _jvm: *mut JavaVM,
    env: *mut *mut JNIEnv,
    _args: *mut core::ffi::c_void,
) -> JInt {
    unsafe {
        if !env.is_null() {
            *env = new_environment() as *mut JNIEnv;
        }
    }
    0
}

extern "C" fn jvm_detach_current_thread(_jvm: *mut JavaVM) -> JInt {
    0
}

extern "C" fn jvm_destroy(_jvm: *mut JavaVM) -> JInt {
    0
}

extern "C" fn new_string_utf(_env: JNIEnv, _bytes: *const u8) -> JString {
    if _bytes.is_null() {
        return core::ptr::null_mut();
    }
    // Keep JNI string handles as stable NUL-terminated UTF-8 allocations.
    // The guest owns/releases local refs, but this shim does not yet have GC,
    // so the bytes remain valid for the lifetime of the VM.
    let bytes = unsafe { core::ffi::CStr::from_ptr(_bytes.cast()) }.to_bytes();
    match alloc::ffi::CString::new(bytes) {
        Ok(value) => value.into_raw().cast(),
        Err(_) => core::ptr::null_mut(),
    }
}

fn utf16(string: JString) -> Vec<u16> {
    if string.is_null() || (string as usize) < 0x1_0000 || synthetic_handle(string as usize) {
        return Vec::new();
    }
    let bytes = unsafe { core::ffi::CStr::from_ptr(string.cast()) }.to_bytes();
    String::from_utf8_lossy(bytes).encode_utf16().collect()
}

extern "C" fn new_string(_env: JNIEnv, units: *const JChar, length: JSize) -> JString {
    if units.is_null() || length < 0 { return core::ptr::null_mut(); }
    let units = unsafe { core::slice::from_raw_parts(units, length as usize) };
    match alloc::ffi::CString::new(String::from_utf16_lossy(units)) {
        Ok(value) => value.into_raw().cast(),
        Err(_) => core::ptr::null_mut(),
    }
}

extern "C" fn get_string_length(_env: JNIEnv, string: JString) -> JSize {
    utf16(string).len() as JSize
}

extern "C" fn get_string_chars(_env: JNIEnv, string: JString, is_copy: *mut JBoolean) -> *const JChar {
    let mut units = utf16(string);
    units.insert(0, units.len() as u16);
    units.push(0);
    if !is_copy.is_null() { unsafe { is_copy.write(1) }; }
    unsafe { Box::into_raw(units.into_boxed_slice()).cast::<JChar>().add(1) }
}

extern "C" fn release_string_chars(_env: JNIEnv, _string: JString, chars: *const JChar) {
    if chars.is_null() { return; }
    unsafe {
        let base = chars.cast_mut().sub(1);
        let length = base.read() as usize + 2;
        drop(Box::from_raw(core::ptr::slice_from_raw_parts_mut(base, length)));
    }
}

extern "C" fn get_string_region(_env: JNIEnv, string: JString, start: JSize, length: JSize, out: *mut JChar) {
    let units = utf16(string);
    if start < 0 || length <= 0 || out.is_null() { return; }
    if let Some(part) = units.get(start as usize..start as usize + length as usize) {
        unsafe { core::ptr::copy_nonoverlapping(part.as_ptr(), out, part.len()) };
    }
}

extern "C" fn get_string_utf_region(_env: JNIEnv, string: JString, start: JSize, length: JSize, out: *mut u8) {
    let units = utf16(string);
    if start < 0 || length < 0 || out.is_null() { return; }
    if let Some(part) = units.get(start as usize..start as usize + length as usize) {
        let text = String::from_utf16_lossy(part);
        unsafe {
            core::ptr::copy_nonoverlapping(text.as_ptr(), out, text.len());
            out.add(text.len()).write(0);
        }
    }
}

extern "C" fn get_string_utf_chars(
    _env: JNIEnv,
    _string: JString,
    _is_copy: *mut JBoolean,
) -> *const u8 {
    if !_is_copy.is_null() {
        unsafe { _is_copy.write(0) };
    }
    // Roblox passes the result of a method on without checking it, and a method we
    // do not know returns null. An empty string keeps that from crashing.
    //
    // JNI objects from unimplemented constructors use small sentinel handles.
    // Treat those as an empty string instead of dereferencing them.
    if (_string as usize) < 0x1_0000 || synthetic_handle(_string as usize) {
        c"".as_ptr().cast()
    } else {
        _string.cast()
    }
}

extern "C" fn get_string_utf_length(_env: JNIEnv, string: JString) -> JSize {
    if string.is_null() {
        return 0;
    }
    if (string as usize) < 0x1_0000 || synthetic_handle(string as usize) {
        return 0;
    }
    unsafe { core::ffi::CStr::from_ptr(string.cast()).to_bytes().len() as JSize }
}

extern "C" fn release_string_utf_chars(
    _env: JNIEnv,
    _string: JString,
    _utf: *const u8,
) {
}

static mut JNI_TABLE: [usize; JNI_TABLE_SIZE] = [0; JNI_TABLE_SIZE];
static mut JVM_TABLE: [usize; 8] = [0; 8];
static mut REGISTERED: alloc::vec::Vec<RegisteredMethod> = alloc::vec::Vec::new();
static INITIAL_ENV: AtomicUsize = AtomicUsize::new(0);

/// What `JNIEnv*` and `JavaVM*` point at: one pointer to the function table.
struct Interface(*const usize);
// SAFETY: immutable pointers to tables written once before use.
unsafe impl Sync for Interface {}
static mut VM_HOLDER: Interface = Interface((&raw const JVM_TABLE).cast());

/// Fill the table entries that have real (stub) implementations.
pub fn init() {
    unsafe {
        let base = core::ptr::addr_of_mut!(JNI_TABLE) as *mut usize;
        fill_unimplemented(&mut *(&raw mut JNI_TABLE));
        *base.add(4) = get_version as *const () as usize; // GetVersion
        *base.add(6) = find_class as *const () as usize; // FindClass
        *base.add(17) = exception_clear as *const () as usize; // ExceptionClear
        *base.add(21) = new_global_ref as *const () as usize; // NewGlobalRef
        *base.add(22) = delete_global_ref as *const () as usize; // DeleteGlobalRef
        *base.add(23) = delete_local_ref as *const () as usize; // DeleteLocalRef
        *base.add(28) = new_object as *const () as usize; // NewObject
        *base.add(29) = new_object as *const () as usize; // NewObjectV
        *base.add(30) = new_object as *const () as usize; // NewObjectA
        *base.add(31) = get_object_class as *const () as usize; // GetObjectClass
        *base.add(33) = get_method_id as *const () as usize; // GetMethodID
        *base.add(34) = call_object_method_varargs as *const () as usize; // CallObjectMethod
        *base.add(35) = call_object_method_v as *const () as usize; // CallObjectMethodV
        *base.add(36) = call_object_method_array as *const () as usize; // CallObjectMethodA
        *base.add(37) = call_boolean_method as *const () as usize; // CallBooleanMethod
        *base.add(38) = call_boolean_method_v as *const () as usize; // CallBooleanMethodV
        *base.add(39) = call_boolean_method as *const () as usize; // CallBooleanMethodA
        *base.add(49) = call_int_method as *const () as usize; // CallIntMethod
        *base.add(50) = call_int_method as *const () as usize; // CallIntMethodV
        *base.add(53) = call_long_method_v as *const () as usize; // CallLongMethodV
        *base.add(61) = call_void_method as *const () as usize; // CallVoidMethod
        *base.add(62) = call_void_method_v as *const () as usize; // CallVoidMethodV
        *base.add(94) = get_field_id as *const () as usize; // GetFieldID
        *base.add(95) = get_object_field as *const () as usize; // GetObjectField
        *base.add(96) = get_boolean_field as *const () as usize; // GetBooleanField
        *base.add(100) = get_int_field as *const () as usize; // GetIntField
        *base.add(101) = get_long_field as *const () as usize; // GetLongField
        *base.add(102) = get_float_field as *const () as usize; // GetFloatField
        *base.add(104) = jni_set_object_field as *const () as usize; // SetObjectField
        *base.add(105) = set_boolean_field as *const () as usize; // SetBooleanField
        *base.add(109) = set_int_field as *const () as usize; // SetIntField
        *base.add(110) = set_long_field as *const () as usize; // SetLongField
        *base.add(111) = set_float_field as *const () as usize; // SetFloatField
        *base.add(113) = get_static_method_id as *const () as usize; // GetStaticMethodID
        *base.add(129) = call_static_int_method_v as *const () as usize; // CallStaticIntMethod
        *base.add(130) = call_static_int_method_v as *const () as usize; // CallStaticIntMethodV
        *base.add(131) = call_static_int_method_v as *const () as usize; // CallStaticIntMethodA
        *base.add(133) = call_static_long_method_v as *const () as usize; // CallStaticLongMethodV
        *base.add(142) = call_static_void_method_v as *const () as usize; // CallStaticVoidMethodV
        *base.add(163) = new_string as *const () as usize;
        *base.add(164) = get_string_length as *const () as usize;
        *base.add(165) = get_string_chars as *const () as usize;
        *base.add(166) = release_string_chars as *const () as usize;
        *base.add(220) = get_string_region as *const () as usize;
        *base.add(221) = get_string_utf_region as *const () as usize;
        *base.add(167) = new_string_utf as *const () as usize; // NewStringUTF
        *base.add(168) = get_string_utf_length as *const () as usize; // GetStringUTFLength
        *base.add(169) = get_string_utf_chars as *const () as usize; // GetStringUTFChars
        *base.add(170) = release_string_utf_chars as *const () as usize; // ReleaseStringUTFChars
        *base.add(171) = get_array_length as *const () as usize; // GetArrayLength
        *base.add(172) = new_object_array as *const () as usize; // NewObjectArray
        *base.add(173) = get_object_array_element as *const () as usize; // GetObjectArrayElement
        *base.add(174) = set_object_array_element as *const () as usize; // SetObjectArrayElement
        *base.add(176) = new_byte_array as *const () as usize;
        *base.add(184) = get_byte_array_elements as *const () as usize;
        *base.add(192) = release_byte_array_elements as *const () as usize;
        *base.add(200) = get_byte_array_region as *const () as usize;
        *base.add(208) = set_byte_array_region as *const () as usize;
        *base.add(215) = register_natives as *const () as usize; // RegisterNatives
        *base.add(219) = get_java_vm as *const () as usize; // GetJavaVM
        *base.add(228) = exception_check as *const () as usize; // ExceptionCheck
        // References to an existing object are that object.
        *base.add(25) = new_global_ref as *const () as usize; // NewLocalRef
        *base.add(226) = new_global_ref as *const () as usize; // NewWeakGlobalRef
        *base.add(114) = call_object_method as *const () as usize; // CallStaticObjectMethod
        *base.add(115) = call_object_method as *const () as usize; // CallStaticObjectMethodV
        *base.add(116) = call_object_method as *const () as usize; // CallStaticObjectMethodA
        *base.add(117) = call_boolean_method as *const () as usize; // CallStaticBooleanMethod
        *base.add(118) = call_boolean_method as *const () as usize; // CallStaticBooleanMethodV
        *base.add(119) = call_boolean_method as *const () as usize; // CallStaticBooleanMethodA
        *base.add(144) = get_static_field_id as *const () as usize; // GetStaticFieldID
        *base.add(145) = get_static_object_field as *const () as usize; // GetStaticObjectField
        *base.add(150) = get_static_int_field as *const () as usize; // GetStaticIntField

        // JavaVM table
        let jvm = core::ptr::addr_of_mut!(JVM_TABLE) as *mut usize;
        for i in 0..8 {
            *jvm.add(i) = unimplemented_slot::<999> as *const () as usize;
        }
        *jvm.add(3) = jvm_destroy as *const () as usize; // DestroyJavaVM
        *jvm.add(4) = jvm_attach_current_thread as *const () as usize; // AttachCurrentThread
        *jvm.add(5) = jvm_detach_current_thread as *const () as usize; // DetachCurrentThread
        *jvm.add(6) = jvm_get_env as *const () as usize; // GetEnv
        *jvm.add(7) = jvm_attach_current_thread as *const () as usize; // AttachCurrentThreadAsDaemon
    }
}

/// Builds the tables and returns the `JavaVM*` and `JNIEnv*` to hand out.
pub fn create_java_vm() -> (*const JavaVM, *const JNIEnv) {
    init();
    // Keep JNI_OnLoad's environment on the heap. The Android library installs
    // an interposition table by writing through JNIEnv* during JNI_OnLoad, so
    // handing out an image/static object can fault if its backing page is
    // protected with the code/relocation region.
    let env = new_environment();
    INITIAL_ENV.store(env as usize, Release);
    ((&raw mut VM_HOLDER).cast(), env)
}

/// Creates an independent JNI interface wrapper. Roblox replaces the table
/// pointer in the environment passed to JNI_OnLoad with interception entries;
/// later host-to-native calls need a fresh wrapper backed by our base table.
pub fn new_environment() -> *const JNIEnv {
    Box::into_raw(Box::new(Interface((&raw const JNI_TABLE).cast()))).cast()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(*env)->Fn(env)` needs two loads before the call.
    #[test]
    fn get_bytes_exposes_string_contents() {
        create_java_vm();
        let array = string_bytes(new_utf8(c"hello"));
        assert_eq!(get_array_length(core::ptr::null(), array), 5);
        let data = get_byte_array_elements(core::ptr::null(), array, core::ptr::null_mut());
        assert_eq!(unsafe { core::slice::from_raw_parts(data, 5) }, b"hello");
    }

    /// Roblox runs `strlen` on both of these without checking for null.
    #[test]
    fn missing_strings_are_empty() {
        create_java_vm();
        let env = core::ptr::null();
        let chars = |string| unsafe {
            core::ffi::CStr::from_ptr(get_string_utf_chars(env, string, core::ptr::null_mut()).cast())
        };
        assert_eq!(chars(core::ptr::null_mut()), c"");
        let method = c"getPublicIPv4Addresseses".as_ptr().cast_mut().cast();
        let addresses = call_object_method(env, core::ptr::null_mut(), method) as JString;
        assert!(!addresses.is_null());
        assert_eq!(chars(addresses), c"");
    }

    #[test]
    fn env_and_vm_point_at_a_table_pointer() {
        let (vm, _) = create_java_vm();
        type GetEnv = extern "C" fn(*const JavaVM, *mut *const JNIEnv, JInt) -> JInt;
        type Version = extern "C" fn(*const JNIEnv) -> JInt;
        unsafe {
            let get_env: GetEnv = core::mem::transmute(*(*vm).add(6) as *const u8);
            let mut env = core::ptr::null();
            assert_eq!(get_env(vm, &mut env, 0), 0);
            let version: Version = core::mem::transmute(*(*env).add(4) as *const u8);
            assert_eq!(version(env), 0x0001_0008);
        }
    }
}
