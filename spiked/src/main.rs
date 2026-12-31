//! Maps and starts libroblox.so behind the Android compatibility layer.
//! Runtime completion still depends on the client startup callbacks and
//! graphics, audio, input, and platform service coverage.
#![no_std]
#![no_main]
// The same libc function is declared by several modules, each only for its address or one use.
#![allow(clashing_extern_declarations)]

mod etc1_sky;
mod android;
mod audio;
mod auth;
mod browser;
mod overlay;
mod route;
mod screen;
mod server_page;
mod servers;
mod settings;
mod codemem;
mod crash;
mod files;
mod host;
mod input;
mod keyboard;
mod integrity;
mod launch;
mod log;
mod network;
mod reply;
mod newlib;
mod ramfs;
mod selftest;
mod shim;
mod trace;
mod update;
mod vk;
mod pacing;
mod slow;
mod vk_overlay;
mod zip;

use codemem::CodeMapping;
use compat::{patch, syscall, thread};
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use core::fmt::Write;
use elfload::{Elf, PF_R, PF_X, Region};
use nxrs::alloc::{format, string::String, vec, vec::Vec};
use nxrs::alloc::ffi::CString;
use nxrs::applet;
use nxrs::console::Console;
use nxrs::fs::{FileSystem, OpenMode};
use nxrs::hid::TouchScreen;
use nxrs::pad::Pad;
use nxrs::time::{self, Clock};

/// Room for stubs that name missing imports.
const STUBS: usize = 4096 * shim::STUB;
const LIB: &[u8] = b"/switch/spiked/libroblox.so";

/// SHA-256 of the only `client-settings.json` this build accepts:
/// bea14e1722a97c87041fd8d6dfbda83a02d82fa3939c8e8d762bcefb15e32aff
/// Merged client-settings overrides passed to nativeInitClientSettings.
const OVERRIDES: &core::ffi::CStr = c"{\"DFLogAssetProvider\":\"0\",\"DFLogHttpTrace\":\"0\",\"FIntRenderTextureTotalBudgetMB\":\"128\",\"FIntRenderTextureOrphanBudgetMB\":\"8\",\"FIntRenderTextureCompositorBudget\":\"32\",\"FIntTextureCompositorActiveJobs\":\"1\",\"FIntTextureCompositorLowResFactor\":\"2\",\"FIntTextureCompositorMeshCache\":\"16\",\"FFlagUseRuntimeMutexRvHttpClient\":\"False\",\"DFFlagHttpClientSkipRetryForStreamingRequests\":\"True\",\"FFlagLuaAppDefaultHttpRetry\":\"False\",\"FStringGraphicsVulkanShaderMTDenyPattern\":\"4318:.*\"}";

/// Hashes the buffer that gets loaded, so the file cannot be swapped after the check.
fn verify_library(data: &[u8], expected: &[u8; 32]) -> Result<(), String> {
    if integrity::sha256(data) != *expected {
        return Err(String::from("libroblox.so is modified or the wrong version, not loading it"));
    }
    Ok(())
}

fn read_library() -> Result<Vec<u8>, String> {
    let mut path = [0u8; 0x301];
    path[..LIB.len()].copy_from_slice(LIB);
    let path = core::ffi::CStr::from_bytes_until_nul(&path).unwrap();

    let mut sd = FileSystem::open_sd_card().map_err(|e| format!("SD card: {e:?}"))?;
    let mut file = sd
        .open_file(path, OpenMode::READ)
        .map_err(|e| format!("cannot open libroblox.so: {e:?}"))?;
    let size = file.size().map_err(|e| format!("size: {e:?}"))? as usize;

    let mut data = Vec::new();
    data.try_reserve_exact(size)
        .map_err(|_| String::from("out of memory (launch in title override mode)"))?;
    data.resize(size, 0);
    let mut done = 0;
    while done < size {
        let end = size.min(done + 0x40_0000);
        let n = file
            .read(done as i64, &mut data[done..end])
            .map_err(|e| format!("read: {e:?}"))?;
        if n == 0 {
            return Err(String::from("short read"));
        }
        done += n;
    }
    Ok(data)
}

pub static HOST: host::Switch = host::Switch::new();

/// What the watchdog shows while the library runs.
static CONSTRUCTOR: AtomicU32 = AtomicU32::new(0);
static FINISHED: AtomicU32 = AtomicU32::new(0);
static IMAGE: AtomicU64 = AtomicU64::new(0);
static ON_LOAD: AtomicU64 = AtomicU64::new(0);
static INIT: AtomicU64 = AtomicU64::new(0);
static INIT_ARRAY: AtomicU64 = AtomicU64::new(0);
static INIT_COUNT: AtomicU32 = AtomicU32::new(0);
static APPBRIDGE_WINDOW_REQUESTED: AtomicU32 = AtomicU32::new(0);
static APPBRIDGE_WINDOW_READY: AtomicU32 = AtomicU32::new(0);
static APP_PARAMS: AtomicUsize = AtomicUsize::new(0);

fn build_init_params(loaded_settings: Option<&core::ffi::CStr>) -> jni::JObject {
    let params = jni::new_instance("com/roblox/engine/jni/autovalue/InitParams");
    let platform = jni::new_instance("com/roblox/engine/jni/model/PlatformParams");
    let device = jni::new_instance("com/roblox/engine/jni/model/DeviceParams");
    let surface = jni::new_instance("android/view/Surface");
    let activity = jni::new_instance("com/roblox/client/RobloxActivity");
    let context = jni::new_instance("android/content/Context");
    let assets = jni::new_instance("android/content/res/AssetManager");
    let resources = jni::new_instance("android/content/res/Resources");
    let loader = jni::new_instance("java/lang/ClassLoader");
    let manager = jni::new_instance("android/content/pm/PackageManager");
    let window = jni::new_instance("android/view/Window");
    let display = jni::new_instance("android/view/Display");
    let view = jni::new_instance("android/view/View");
    let holder = jni::new_instance("android/view/SurfaceHolder");

    let assets_dir = asset_path();
    let text = |obj, field, value: &'static core::ffi::CStr| {
        jni::set_object_field(obj, field, jni::new_utf8(value));
    };
    for (field, value) in [
        ("deviceName", c"Nintendo Switch"),
        ("manufacturer", c"Nintendo"),
        ("osVersion", c"33"),
        ("appVersion", jni::app_version()),
        ("country", c"US"),
        ("displayResolution", c"1280x720"),
        ("networkType", c"wifi"),
        ("deviceSku", c"nintendo-switch"),
        ("socModel", c"Tegra X1"),
        ("appBuildVariant", c"switch-homebrew"),
        ("testDeviceName", c"Nintendo Switch"),
    ] { text(device, field, value); }
    for (field, value) in [
        ("platform", c"Android"),
        ("deviceName", c"Nintendo Switch"),
        ("locale", c"en_us"),
        ("assetFolderPath", assets_dir),
    ] { text(platform, field, value); }
    jni::set_object_field(platform, "surface", surface);
    for (field, value) in [("width", 1280), ("height", 720), ("screenWidth", 1280),
        ("screenHeight", 720), ("densityDpi", 240), ("viewportWidthMm", 135),
        ("viewportHeightMm", 76)] { jni::set_int_field_value(platform, field, value); }
    jni::set_float_field_value(platform, "dpiScale", 1.0);
    jni::set_boolean_field_value(platform, "isTouchDevice", 1);
    jni::set_boolean_field_value(platform, "isKeyboardDevice", 1);
    jni::set_boolean_field_value(platform, "isMouseDevice", 0);
    jni::set_boolean_field_value(platform, "isLuaHomePageEnabled", 1);
    jni::set_boolean_field_value(platform, "isLuaGamesPageEnabled", 1);
    jni::set_boolean_field_value(platform, "isLuaChatEnabled", 1);
    jni::set_boolean_field_value(device, "cpu64Bit", 1);
    jni::set_int_field_value(device, "deviceTotalMemoryMB", 2048);
    jni::set_int_field_value(device, "displayPhysicalWidthPixels", 1280);
    jni::set_int_field_value(device, "displayPhysicalHeightPixels", 720);
    jni::set_int_field_value(device, "memoryClass", 512);
    jni::set_int_field_value(device, "largeMemoryClass", 1024);

    jni::set_object_field(params, "platformParams", platform);
    jni::set_object_field(params, "deviceParams", device);
    jni::set_object_field(params, "activity", activity);
    jni::set_object_field(params, "robloxActivity", activity);
    jni::set_object_field(params, "mainActivity", activity);
    jni::set_object_field(params, "vrContext", activity);
    jni::set_object_field(params, "context", context);
    jni::set_object_field(params, "applicationContext", context);
    jni::set_object_field(params, "assetManager", assets);
    jni::set_object_field(params, "assets", assets);
    jni::set_object_field(params, "resources", resources);
    jni::set_object_field(params, "classLoader", loader);
    jni::set_object_field(params, "packageManager", manager);
    jni::set_object_field(params, "window", window);
    jni::set_object_field(params, "display", display);
    jni::set_object_field(params, "surface", surface);
    jni::set_object_field(params, "surfaceHolder", holder);
    jni::set_object_field(params, "view", view);
    jni::set_object_field(params, "decorView", view);
    jni::set_object_field(params, "rootView", view);
    for (field, value) in [
        ("baseURL", c"https://www.roblox.com/"),
        ("buildVariant", c"switch-homebrew"),
        ("fastFlagsJson", c"{}"), ("fastFlags", c"{}"),
        ("appParamsJson", c"{}"), ("appParams", c"{}"),
        ("launchParams", c"{}"), ("assetPath", assets_dir),
        ("packageName", c"com.roblox.client"), ("platformName", c"Android"),
        ("appVersion", jni::app_version()), ("deviceName", c"Nintendo Switch"),
        ("locale", c"en_us"),
    ] { text(params, field, value); }
    let agent = format!(
        "Roblox/{} (Nintendo Switch; Android 13)",
        jni::app_version().to_str().unwrap_or_default()
    );
    let agent = CString::new(agent).unwrap_or_default();
    jni::set_object_field(params, "userAgent", jni::new_utf8(&agent));
    for (field, value) in [("screenWidth", 1280), ("screenHeight", 720),
        ("densityDpi", 240), ("sdkVersion", 33)] { jni::set_int_field_value(params, field, value); }
    for field in ["isTablet", "isPotato", "isVrDevice", "headless", "isHeadless",
        "isFirstInstall", "isLowMemoryDevice"] { jni::set_boolean_field_value(params, field, 0); }
    // Pass the real client settings into InitParams instead of an empty stub.
    let settings_cstr = loaded_settings.unwrap_or(c"{\"applicationSettings\":{}}");
    jni::set_object_field(params, "clientSettingsJson", jni::new_utf8(settings_cstr));
    jni::set_object_field(params, "clientSettings", jni::new_utf8(settings_cstr));
    params
}

fn build_start_params(init: jni::JObject) -> jni::JObject {
    let params = jni::new_instance("com/roblox/engine/jni/autovalue/StartAppParams");
    for field in [
        "platformParams", "activity", "robloxActivity", "mainActivity",
        "vrContext", "context", "applicationContext", "assetManager", "assets",
        "resources", "classLoader", "packageManager", "window", "display",
        "surface", "surfaceHolder", "view", "decorView", "rootView",
    ] {
        jni::set_object_field(params, field, jni::get_object_field_value(init, field));
    }
    for (field, value) in [
        ("appStarterPlace", c"rbxasset://places/Mobile.rbxl"),
        ("appStarterScript", c"LuaAppStarterScript"),
        ("appParams", c"{}"), ("appParamsJson", c"{}"), ("launchParams", c"{}"),
        ("joinData", c"{}"), ("launchMode", c"normal"),
        ("packageName", c"com.roblox.client"), ("platformName", c"Android"),
        ("appVersion", jni::app_version()), ("deviceName", c"Nintendo Switch"),
        ("locale", c"en_us"), ("selectedTheme", jni::theme_name()),
    ] {
        jni::set_object_field(params, field, jni::new_utf8(value));
    }
    jni::set_long_field_value(params, "appUserId", if jni::logged_in() { jni::user_id() } else { -1 });
    jni::set_long_field_value(params, "placeId", 0);
    jni::set_int_field_value(params, "membershipType", 0);
    jni::set_int_field_value(params, "width", 1280);
    jni::set_int_field_value(params, "height", 720);
    jni::set_int_field_value(params, "screenWidth", 1280);
    jni::set_int_field_value(params, "screenHeight", 720);
    jni::set_int_field_value(params, "densityDpi", 240);
    jni::set_int_field_value(params, "sdkVersion", 33);
    for field in ["isUnder13", "headless", "isHeadless", "isFirstInstall", "isLowMemoryDevice"] {
        jni::set_boolean_field_value(params, field, 0);
    }
    params
}

fn read_sd_file_with(sd: &mut FileSystem, name: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut path = [0u8; 0x301];
    path[..name.len()].copy_from_slice(name);
    let path = core::ffi::CStr::from_bytes_until_nul(&path).ok()?;
    let mut file = sd.open_file(path, OpenMode::READ).ok()?;
    let size = file.size().ok()? as usize;
    if size == 0 || size > limit { return None; }
    let mut bytes = vec![0; size];
    let mut done = 0;
    while done < size {
        let end = size.min(done + 0x40_0000);
        let n = file.read(done as i64, &mut bytes[done..end]).ok()?;
        if n == 0 { return None; }
        done += n;
    }
    Some(bytes)
}

fn read_sd_file(name: &[u8], limit: usize) -> Option<Vec<u8>> {
    let mut sd = FileSystem::open_sd_card().ok()?;
    read_sd_file_with(&mut sd, name, limit)
}

/// Reads the console theme and makes it the default.
fn read_system_theme() {
    use nxrs_sys as sys;
    // SAFETY: setsys is closed again, and `color` is a valid out pointer.
    unsafe {
        if sys::setsysInitialize() != 0 {
            return;
        }
        let mut color: sys::ColorSetId = 0;
        if sys::setsysGetColorSetId(&mut color) == 0 {
            jni::set_dark_theme(color == sys::ColorSetId_ColorSetId_Dark);
        }
        sys::setsysExit();
    }
}

/// Roblox's saved theme choice, from appStorage.json.
fn saved_theme() -> Option<bool> {
    let bytes = read_sd_file(
        b"/switch/spiked/files/appData/LocalStorage/appStorage.json",
        8 * 1024 * 1024,
    )?;
    let storage: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let read_theme = |value: &serde_json::Value| match value.as_str() {
        Some("dark" | "systemDark") => Some(true),
        Some("light" | "systemLight") => Some(false),
        _ => None,
    };
    let user = jni::user_id();
    if user > 0 {
        if let Some(encoded) = storage.get("DeviceLevelTheme").and_then(serde_json::Value::as_str) {
            if let Ok(themes) = serde_json::from_slice::<serde_json::Value>(encoded.as_bytes()) {
                let key = format!("{user}");
                if let Some(dark) = themes.get(key.as_str()).and_then(read_theme) {
                    return Some(dark);
                }
            }
        }
    }
    storage.get("AuthenticatedTheme").and_then(read_theme)
}

/// A saved Roblox choice wins over the console theme.
fn resolve_theme() {
    if let Some(dark) = saved_theme() {
        jni::set_dark_theme(dark);
    }
}

/// OVERRIDES plus the APK's default app policy with no forced theme, as
/// Mocktail does, so Roblox can offer the theme choice.
fn client_overrides() -> Option<CString> {
    const POLICY: [&[u8]; 2] = [
        b"/switch/spiked/assets/content/guac/defaultConfigs/GuacDefaultPolicy-GlobalDist.json",
        b"/switch/spiked/assets/guac/defaultConfigs/GuacDefaultPolicy-GlobalDist.json",
    ];
    let mut sd = FileSystem::open_sd_card().ok()?;
    let bytes = POLICY.iter().find_map(|path| read_sd_file_with(&mut sd, path, 1024 * 1024))?;
    let mut policy: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let fields = policy.as_object_mut()?;
    fields.insert(String::from("ForceTheme"), serde_json::Value::from(""));

    let mut overrides: serde_json::Value = serde_json::from_slice(OVERRIDES.to_bytes()).ok()?;
    overrides.as_object_mut()?.insert(
        String::from("FStringAppConfigurationOverrideAppPolicy"),
        serde_json::Value::from(serde_json::to_string(&policy).ok()?),
    );
    CString::new(serde_json::to_string(&overrides).ok()?).ok()
}

/// Runs the constructors and then `JNI_OnLoad`, away from the console thread.
extern "C" fn start_library(_: u64) -> u64 {
    type Init = extern "C" fn(i32, *const usize, *const usize);
    let image = IMAGE.load(Relaxed);
    let empty = [0usize; 1];
    let call = |address: u64| {
        // SAFETY: a relocated constructor inside the mapped library.
        let f: Init = unsafe { core::mem::transmute(address as *const u8) };
        f(0, empty.as_ptr(), empty.as_ptr());
    };
    if INIT.load(Relaxed) != 0 {
        call(image + INIT.load(Relaxed));
    }
    let count = INIT_COUNT.load(Relaxed);
    for i in 0..count {
        // SAFETY: the relocated DT_INIT_ARRAY table.
        let f = unsafe { *((image + INIT_ARRAY.load(Relaxed)) as *const u64).add(i as usize) };
        if f == 0 || f == u64::MAX {
            continue;
        }
        CONSTRUCTOR.store(i + 1, Relaxed);
        call(f);
    }
    // SAFETY: the exported JNI_OnLoad(JavaVM*, void*).
    let on_load: extern "C" fn(*const jni::JavaVM, *const core::ffi::c_void) -> i32 =
        unsafe { core::mem::transmute(ON_LOAD.load(Relaxed) as *const u8) };
    let (vm, _) = jni::create_java_vm();
    on_load(vm, core::ptr::null());
    // JNI_OnLoad is allowed to replace the function table in its JNIEnv.
    // Give each subsequent native entry an independent wrapper over our base
    // table so that one entry's hooks do not become the next entry's base.
    let mut env = jni::new_environment();
    let loaded_settings = settings::get();
    let app_params = build_init_params(loaded_settings.as_deref());
    APP_PARAMS.store(app_params as usize, Relaxed);
    // JNI_OnLoad registers the native interface classes and caches their
    // method IDs. Match the first two native startup steps used by the Android
    // host; defer the parameterized AppBridge start until its Java objects are
    // represented by the VM shim.
    for symbol in [
        "Java_com_roblox_engine_jni_NativeGLInterface_nativeGameGlobalInit",
        "Java_com_roblox_engine_jni_NativeGLInterface_nativeUpdateAdapterInit",
    ] {
        if let Some(address) = android::export_symbol(symbol) {
            let f: extern "C" fn(*const jni::JNIEnv, jni::JClass) =
                unsafe { core::mem::transmute(address as *const u8) };
            env = jni::new_environment();
            f(env, 1 as jni::JClass);
        } else {
            log::line(&format!("native startup export missing: {symbol}"));
        }
    }
    let settings_class = 1 as jni::JClass;
    let setting_string = |name: &str, value: &'static core::ffi::CStr| {
        if let Some(address) = android::export_symbol(name) {
            let f: extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JString) =
                unsafe { core::mem::transmute(address as *const u8) };
            let env = jni::new_environment();
            f(env, settings_class, value.as_ptr().cast_mut().cast());
        } else {
            log::line(&format!("NativeSettings export missing: {name}"));
        }
    };
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetBaseUrl",
    ) {
        let f: extern "C" fn(
            *const jni::JNIEnv,
            jni::JClass,
            jni::JString,
            jni::JString,
        ) = unsafe { core::mem::transmute(address as *const u8) };
        env = jni::new_environment();
        f(
            env,
            settings_class,
            c"https://www.roblox.com/".as_ptr().cast_mut().cast(),
            c"https://api.roblox.com/".as_ptr().cast_mut().cast(),
        );
    }
    for path in [
        c"/switch/spiked/data",
        c"/switch/spiked/cache",
        c"/switch/spiked/files",
        c"/switch/spiked/external",
        c"/switch/spiked/assets",
        c"/switch/spiked/android",
    ] {
        if let Some(address) = crate::files::resolve("mkdir") {
            let mkdir: unsafe extern "C" fn(*const core::ffi::c_char, u32) -> i32 =
                unsafe { core::mem::transmute(address as *const u8) };
            let _ = unsafe { mkdir(path.as_ptr(), 0o755) };
        }
    }
    setting_string(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetRobloxChannel",
        c"production",
    );
    setting_string(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeOverrideChannelPlatformName",
        c"GoogleAndroidApp",
    );
    setting_string(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetRobloxVersion",
        jni::app_version(),
    );
    setting_string(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetCacheDirectory",
        c"/switch/spiked/cache",
    );
    setting_string(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetFilesDirectory",
        c"/switch/spiked/files",
    );
    setting_string(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetExternalDirectory",
        c"/switch/spiked/external",
    );
    setting_string(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetPreferencesFile",
        c"/switch/spiked/prefs",
    );
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetBaseDataDirectories",
    ) {
        let f: extern "C" fn(
            *const jni::JNIEnv,
            jni::JClass,
            jni::JString,
            jni::JString,
        ) = unsafe { core::mem::transmute(address as *const u8) };
        env = jni::new_environment();
        f(
            env,
            settings_class,
            c"/switch/spiked/data".as_ptr().cast_mut().cast(),
            c"/switch/spiked/external".as_ptr().cast_mut().cast(),
        );
    }
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetDeviceInfo",
    ) {
        let f: extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JObject) =
            unsafe { core::mem::transmute(address as *const u8) };
        env = jni::new_environment();
        f(env, settings_class, jni::get_object_field_value(app_params, "deviceParams"));
    }
    if jni::logged_in() {
        if let Some(address) = android::export_symbol(
            "Java_com_roblox_engine_jni_NativeSettingsInterface_nativeSetMultipleCookies",
        ) {
            let mut value = [0u8; 16 * 1024];
            let len = jni::auth_cookie(&mut value);
            let mut header = Vec::from(&b".ROBLOSECURITY="[..]);
            header.extend_from_slice(&value[..len]);
            header.extend_from_slice(b"; Domain=roblox.com");
            let cookie = nxrs::alloc::ffi::CString::new(header).ok();
            if let Some(cookie) = cookie {
                let set: extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JString, jni::JString) =
                    unsafe { core::mem::transmute(address as *const u8) };
                env = jni::new_environment();
                set(env, settings_class, jni::new_utf8(c"https://www.roblox.com/"), jni::new_utf8(&cookie));
            }
        }
    }
    crate::servers::fetch_user_id();
    resolve_theme();
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_engine_jni_NativeGLInterface_nativeInitClientSettings",
    ) {
        let init: extern "C" fn(
            *const jni::JNIEnv,
            jni::JClass,
            jni::JString,
            jni::JString,
            jni::JString,
        ) -> jni::JInt = unsafe { core::mem::transmute(address as *const u8) };
        env = jni::new_environment();
        let overrides = client_overrides();
        init(
            env,
            1 as jni::JClass,
            loaded_settings.as_deref().unwrap_or(c"{\"applicationSettings\":{}}").as_ptr().cast_mut().cast(),
            overrides.as_deref().unwrap_or(OVERRIDES).as_ptr().cast_mut().cast(),
            c"GoogleAndroidApp".as_ptr().cast_mut().cast(),
        );
    } else {
        log::line("nativeInitClientSettings export missing");
    }
    // The main thread owns libnx's console until startup diagnostics are
    // complete. Wait for it to release the default NWindow before letting
    // the Android surface path use that window.
    APPBRIDGE_WINDOW_REQUESTED.store(1, core::sync::atomic::Ordering::Release);
    while APPBRIDGE_WINDOW_READY.load(core::sync::atomic::Ordering::Acquire) == 0 {
        unsafe { nxrs_sys::svcSleepThread(1_000_000) };
    }
    let init_symbol = "Java_com_roblox_engine_jni_NativeGLInterface_nativeAppBridgeV2InitWithParams";
    let mut app_bridge_ready = false;
    if let Some(address) = android::export_symbol(init_symbol) {
        env = jni::new_environment();
        app_bridge_ready = crash::guarded_appbridge_call(
            env, 1 as jni::JClass, app_params, address,
        );
        log::line(if app_bridge_ready {
            "nativeAppBridgeV2InitWithParams returned"
        } else {
            "nativeAppBridgeV2InitWithParams fault recovered; using startup fallback"
        });
    } else {
        log::line("nativeAppBridgeV2InitWithParams export missing");
    }
    let start_params = build_start_params(app_params);
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_universalapp_cookie_JNICookieProtocol_updateOnSetCookieHandler",
    ) {
        let f: extern "C" fn(*const jni::JNIEnv, jni::JObject, jni::JObject) =
            unsafe { core::mem::transmute(address as *const u8) };
        env = jni::new_environment();
        f(env,
          jni::new_instance("com/roblox/universalapp/cookie/JNICookieProtocol"),
          jni::new_instance("com/roblox/universalapp/cookie/JNICookieProtocol$OnSetCookieHandler"));
    }
    let start_symbol = "Java_com_roblox_engine_jni_NativeGLInterface_nativeAppBridgeV2StartAppWithParams";
    if let Some(address) = android::export_symbol(start_symbol) {
        let started = crash::guarded_appbridge_call(
            env, 1 as jni::JClass, start_params, address,
        );
        log::line(if started {
            "nativeAppBridgeV2StartAppWithParams returned"
        } else {
            "nativeAppBridgeV2StartAppWithParams fault recovered"
        });
        app_bridge_ready |= started;
    } else {
        log::line("nativeAppBridgeV2StartAppWithParams export missing");
    }
    let id_fn = android::export_symbol(
        "Java_com_roblox_universalapp_experience_JNIExperienceProtocol_getLaunchId");
    let sub_fn = android::export_symbol(
        "Java_com_roblox_universalapp_messagebus_MessageBus_doSubscribeRaw");
    if let (Some(id_fn), Some(sub_fn)) = (id_fn, sub_fn) {
        let get_id: extern "C" fn(*const jni::JNIEnv, jni::JObject) -> jni::JString =
            unsafe { core::mem::transmute(id_fn as *const u8) };
        let subscribe: extern "C" fn(*const jni::JNIEnv, jni::JObject, jni::JString, jni::JObject, u8) -> jni::JObject =
            unsafe { core::mem::transmute(sub_fn as *const u8) };
        env = jni::new_environment();
        let id = get_id(env, jni::new_instance("com/roblox/universalapp/experience/JNIExperienceProtocol"));
        subscribe(env,
            jni::new_instance("com/roblox/universalapp/messagebus/MessageBus"), id,
            jni::new_instance("com/roblox/universalapp/messagebus/RawCallback"), 0);
    }
    browser::bind();
    FINISHED.store(1, core::sync::atomic::Ordering::SeqCst);
    log::line(if app_bridge_ready {
        "AppBridge startup calls completed; input adapter enabled"
    } else {
        "AppBridge native calls recovered/skipped; compatibility startup staged"
    });
    0
}

fn service_game_launch(json: &[u8]) {
    let Some(request) = launch::parse(json) else {
        log::line("launch request parse failed");
        return;
    };
    let resolved_user = if request.user_id > 0 { request.user_id } else { jni::user_id() };
    log::line(&format!(
        "launch request accepted: placeId={} userId={} (resolved {})",
        request.place_id, request.user_id, resolved_user
    ));
    let init = APP_PARAMS.load(Relaxed) as jni::JObject;
    let Some(params) = launch::build_start_game_params(&request, init) else {
        log::line("StartGameParams build failed");
        return;
    };
    let env = jni::new_environment();
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_engine_jni_NativeGLInterface_setTaskSchedulerBackgroundMode",
    ) {
        let f: extern "C" fn(*const jni::JNIEnv, jni::JClass, u8, jni::JString) =
            unsafe { core::mem::transmute(address as *const u8) };
        let reason = jni::new_utf8(c"ES.onSurfaceCreated");
        f(env, 1 as jni::JClass, 0, reason);
    }
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_engine_jni_NativeGLInterface_nativeAppBridgeV2StartGameWithParam",
    ) {
        let f: extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JObject) -> i32 =
            unsafe { core::mem::transmute(address as *const u8) };
        f(env, 1 as jni::JClass, params);
    } else {
        log::line("nativeAppBridgeV2StartGameWithParam export missing");
    }
    if let Some(address) = android::export_symbol(
        "Java_com_roblox_engine_jni_NativeGLInterface_nativeAppBridgeV2UpdateSurfaceGameWithPlatformParams",
    ) {
        let f: extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JObject, jni::JObject, jni::JObject) =
            unsafe { core::mem::transmute(address as *const u8) };
        f(env, 1 as jni::JClass,
          jni::get_object_field_value(init, "surface"),
          jni::get_object_field_value(init, "platformParams"),
          jni::get_object_field_value(init, "activity"));
    }
}

fn start(console: &mut Console, lib_sha256: &[u8; 32]) -> Result<(), String> {
    let _ = writeln!(console, "Reading library...");
    console.update();
    let data = read_library()?;
    verify_library(&data, lib_sha256)?;
    let elf = Elf::parse(&data).map_err(|e| format!("ELF: {e:?}"))?;
    let size = elf.image_size();
    let scan = elf.scan().map_err(|e| format!("scan: {e:?}"))?;
    let _ = writeln!(console, "Image: {} MiB, TLS segment: {}", size >> 20, elf.has_tls);
    let _ = writeln!(console, "Needs: {:?}", elf.needed().map_err(|e| format!("{e:?}"))?);
    let _ = writeln!(console, "svc: {}, TPIDR_EL0 accesses: {}", scan.svc, scan.tpidr);
    console.update();

    // Veneer islands on both sides of the image keep branches in range.
    let island = (scan.svc.max(1) * patch::VENEER).next_multiple_of(0x1000);
    let _ = writeln!(console, "island {} MiB", (island * 2 + size) >> 20);
    console.update();
    let mut code = CodeMapping::reserve(island * 2 + size + STUBS)?;
    let base = code.address;
    let (before, rest) = code.image().split_at_mut(island);
    let (image, rest) = rest.split_at_mut(size);
    let (after, stubs) = rest.split_at_mut(island);
    stubs.fill(0);
    let stubs_at = base + (island * 2 + size) as u64;
    before.fill(0);
    after.fill(0);
    let image_at = base + island as u64;
    elf.load(image).map_err(|e| format!("load: {e:?}"))?;

    let mut provided = 0;
    let _ = writeln!(console, "relocating...");
    console.update();
    let report = elf
        .relocate(image, image_at, |name, weak| {
            if let Some(f) = shim::resolve(name) {
                provided += 1;
                Some(f)
            } else if weak {
                None
            } else {
                shim::stub(name, stubs, stubs_at)
            }
        })
        .map_err(|e| format!("relocate: {e:?}"))?;
    let _ = writeln!(console, "relocations done");
    console.update();
    let _ = writeln!(
        console,
        "Relocations: {}, unsupported: {}\nImports provided: {provided}",
        report.applied,
        report.unsupported,
    );
    if !report.unresolved.is_empty() {
        return Err(format!("{} imports have no stub", report.unresolved.len()));
    }
    if report.unsupported != 0 {
        log::line(&format!("WARNING: {} TLS/IFUNC relocations skipped", report.unsupported));
    }
    let regions = elf.regions().map_err(|e| format!("regions: {e:?}"))?;
    let (mut used_after, mut used_before, mut patched, mut left) = (0, 0, 0, 0);
    // Patch syscalls and physical counter reads in 256 KiB slices so each slice
    // stays hot in the Tegra X1's 2 MiB L2 cache instead of streaming `.text` twice.
    const CHUNK: usize = 0x4_0000;
    for r in regions.iter().filter(|r| r.flags & PF_X != 0) {
        let at = image_at + r.start;
        let part = &mut image[r.start as usize..(r.start + r.len) as usize];
        let mut offset = 0usize;
        for chunk in part.chunks_mut(CHUNK) {
            let chunk_at = at + offset as u64;
            let first = patch::patch(
                chunk,
                chunk_at,
                after,
                image_at + size as u64,
                &mut used_after,
                patch::entry(),
            );
            patched += first.done;
            // Whatever the far island could not reach goes to the near one.
            if first.left != 0 {
                let second = patch::patch(chunk, chunk_at, before, base, &mut used_before, patch::entry());
                patched += second.done;
                left += second.left;
            }
            elfload::use_physical_counter(chunk);
            offset += chunk.len();
        }
    }
    let _ = writeln!(console, "Syscalls patched: {patched}, out of reach: {left}");
    console.update();

    let rx = |start: usize| Region { start: start as u64, len: island as u64, flags: PF_R | PF_X };
    let mut all = vec![rx(0)];
    all.extend(regions.iter().map(|r| Region { start: r.start + island as u64, ..*r }));
    all.push(rx(island + size));
    all.push(Region { start: (island * 2 + size) as u64, len: STUBS as u64, flags: PF_R | PF_X });
    let _ = writeln!(console, "committing code...");
    console.update();
    code.commit(all)?;
    let _ = writeln!(console, "OK: library mapped at {image_at:#x}");
    let (init, array, count) = elf.initializers();
    let on_load = elf
        .export("JNI_OnLoad")
        .map_err(|e| format!("symbols: {e:?}"))?
        .ok_or_else(|| String::from("JNI_OnLoad is not exported"))?;
    IMAGE.store(image_at, Relaxed);
    INIT.store(init.unwrap_or(0), Relaxed);
    INIT_ARRAY.store(array, Relaxed);
    INIT_COUNT.store(count as u32, Relaxed);
    ON_LOAD.store(image_at + on_load, Relaxed);
    let (headers, header_count) = elf.program_headers().map_err(|e| format!("phdrs: {e:?}"))?;
    android::set_library(android::Library {
        base: image_at,
        size: size as u64,
        // Copied into u64s so the table is aligned.
        headers: headers
            .chunks(8)
            .map(|c| c.iter().rev().fold(0, |v, &b| v << 8 | u64::from(b)))
            .collect(),
        header_count,
        exports: elf
            .exports()
            .map_err(|e| format!("exports: {e:?}"))?
            .into_iter()
            .map(|(name, at)| (String::from(name), at))
            .collect(),
    });
    // The library stays mapped from here on: its threads keep running in it.
    core::mem::forget(code);
    drop(data);
    let map_regions: Vec<(u64, u64, u32)> = regions
        .iter()
        .map(|r| (r.start, r.len, r.flags))
        .collect();
    shim::set_engine_map(image_at, &map_regions);

    thread::create(&HOST, 8 << 20, start_library, 0).map_err(|e| format!("thread: {e}"))?;
    let _ = writeln!(console, "running {count} constructors and JNI_OnLoad...");
    Ok(())
}

/// The engine wants the folder that holds `configs/`, `fonts/` and so on: the
/// APK's `assets/content` if it was unpacked with that folder.
fn asset_path() -> &'static core::ffi::CStr {
    let nested = c"/switch/spiked/assets/content";
    let found = files::sd_path_from_clean(nested.to_bytes()).is_some_and(|p| files::exists(&p));
    let path = if found { nested } else { c"/switch/spiked/assets" };
    let probe = if found {
        c"/switch/spiked/assets/content/configs"
    } else {
        c"/switch/spiked/assets/configs"
    };
    if !files::sd_path_from_clean(probe.to_bytes()).is_some_and(|p| files::exists(&p)) {
        log::line("WARNING: no configs folder under assets; unpack the APK's assets/content");
    }
    path
}

#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    let mut console = Console::new();
    log::clear();
    read_system_theme();
    // Faster CPU clock while loading. SAFETY: a plain applet request.
    unsafe { nxrs_sys::appletSetCpuBoostMode(nxrs_sys::ApmCpuBoostMode_ApmCpuBoostMode_FastLoad) };
    let mut boosted = true;
    // While a game is joined: when to give up waiting for it to load.
    let mut join_deadline: Option<u64> = None;
    // SAFETY: libnx returns a valid static default config, which we copy.
    let mut net = unsafe { *nxrs_sys::bsdGetDefaultInitConfig() };
    // Roblox loads many assets at once. Use more BSD sessions than the
    // default 8, but stay below libnx's 16-session limit and the service limit.
    // All sockets share one pool of `sb_efficiency` times the four maximum
    // buffer sizes. The defaults fit about 45 TCP sockets; a game join needs
    // more, so start each one smaller and make the pool bigger.
    net.tcp_tx_buf_size = 0x4000;
    net.tcp_rx_buf_size = 0x10000;
    net.tcp_tx_buf_max_size = 0x80000;
    net.tcp_rx_buf_max_size = 0x80000;
    net.sb_efficiency = 8;
    let rc = unsafe { nxrs_sys::bsdInitialize(&net, 12, nxrs_sys::BsdServiceType_BsdServiceType_User) };
    if rc != 0 {
        log::line(&format!("bsdInitialize failed: {rc:#x}; retrying with 8 sessions"));
        net.tcp_tx_buf_max_size = 0x40000;
        net.tcp_rx_buf_max_size = 0x40000;
        net.sb_efficiency = 4;
        let _ = unsafe { nxrs_sys::bsdInitialize(&net, 8, nxrs_sys::BsdServiceType_BsdServiceType_User) };
    }
    if log::VERBOSE {
        jni::set_logger(log::line);
    }
    let mut pad = Pad::new_default();
    let touch = TouchScreen::new();
    let _ = writeln!(console, "spiked");
    let installed = update::run(&mut console).inspect(|installed| {
        if let Ok(version) = CString::new(installed.version.as_str()) {
            jni::set_app_version(nxrs::alloc::boxed::Box::leak(version.into_boxed_c_str()));
        }
    });
    match audio::start_worker() {
        Ok(()) => { let _ = writeln!(console, "audio: AAudio bridge ready"); }
        Err(error) => { log::line(error); let _ = writeln!(console, "audio: {error}"); }
    }
    let (_, env) = jni::create_java_vm();
    jni::register_all();
    let _ = writeln!(console, "JNI: stub VM created");

    if let Err(e) = selftest::run(&mut console) {
        let _ = writeln!(console, "SELF-TEST ERROR: {e}");
    }
    // Before `start`, so the library thread finds the cookie in memory and a
    // cookie that Roblox rotates early still differs from `saved_cookie`.
    auth::sign_in();
    let mut cookie_buf = [0u8; 16 * 1024];
    let cookie_len = jni::auth_cookie(&mut cookie_buf);
    let mut saved_cookie = cookie_buf[..cookie_len].to_vec();
    if let Err(e) = installed.and_then(|installed| start(&mut console, &installed.lib_sha256)) {
        let _ = writeln!(console, "ERROR: {e}");
        log::line(&format!("startup error: {e}"));
    }

    let mut console = Some(console);
    let mut frames = 0u32;
    let mut roblox_input: Option<input::RobloxInput> = None;
    let mut input_attempted = false;
    let mut launch_buf = vec![0u8; 64 * 1024];
    let mut screen: Option<screen::Screen> = None;
    let mut last_time_sync_ns = 0u64;
    // After a native screen closes, wait for release so the game gets no stray press.
    let mut draining = false;
    // Closing from the HOME menu must wait for the database to reach the card
    // (15 seconds at most).
    // SAFETY: a plain applet request, undone before the process ends.
    unsafe { nxrs_sys::appletLockExit() };
    ramfs::start_saver();
    log::start_writer();
    while applet::main_loop() {
        frames += 1;
        match browser::take() {
            Some(browser::Request::Open(page)) => {
                if screen.is_none() {
                    screen = screen::Screen::new();
                }
                if let Some(screen) = screen.as_mut() {
                    screen.open(page);
                    if let Some(input) = roblox_input.as_mut() {
                        input.release();
                    }
                    jni::set_buttons(0);
                } else {
                    log::line("browser: system font unavailable");
                    browser::finish();
                }
            }
            Some(browser::Request::Close) => {
                if let Some(screen) = screen.as_mut().filter(|screen| screen.is_open()) {
                    screen.close();
                    draining = true;
                    browser::finish();
                }
            }
            None => {}
        }
        let mut joined = false;
        let launch_len = jni::take_launch_json(&mut launch_buf);
        if launch_len > 0 {
            service_game_launch(&launch_buf[..launch_len]);
            joined = true;
        }
        if APPBRIDGE_WINDOW_REQUESTED.swap(0, core::sync::atomic::Ordering::AcqRel) != 0 {
            // consoleExit releases the default NWindow buffers so that Vulkan
            // can create its surface on the library thread.
            drop(console.take());
            APPBRIDGE_WINDOW_READY.store(1, core::sync::atomic::Ordering::Release);
        }
        // Every five seconds, say where the library is.
        if frames % 300 == 0 && ON_LOAD.load(Relaxed) != 0 {
            if console.is_some() || log::VERBOSE {
                let status = format!(
                    "status: finished={}, constructor={}, spawned={}, pthread_create={}/{}, last syscall={}, futex sleepers={}, game_loaded={}, frames shown={}, sockets={}/{}, received={} KiB, disk={} ms, written={} KiB at {} ms",
                    FINISHED.load(Relaxed),
                    CONSTRUCTOR.load(Relaxed),
                    host::SPAWNED.load(Relaxed),
                    compat::abi::PTHREAD_CREATE_CALLS.load(Relaxed),
                    compat::abi::PTHREAD_CREATE_FAILURES.load(Relaxed),
                    syscall::LAST.load(Relaxed),
                    syscall::WAITS.load(Relaxed),
                    jni::game_loaded(),
                    vk_overlay::SWAPS.load(Relaxed),
                    network::OPEN.load(Relaxed),
                    network::PEAK.load(Relaxed),
                    network::RECEIVED.load(Relaxed) >> 10,
                    slow::DISK_US.load(Relaxed) / 1000,
                    host::DISK_WRITTEN.load(Relaxed) >> 10,
                    compat::Host::monotonic_ns(&HOST) / 1_000_000
                );
                if let Some(console) = console.as_mut() { let _ = writeln!(console, "{status}"); }
                // The console is gone once the game has the screen.
                if log::VERBOSE {
                    log::line(&status);
                }
            }
            let n = jni::auth_cookie(&mut cookie_buf);
            if n != 0 && saved_cookie[..] != cookie_buf[..n] && auth::save(&cookie_buf[..n]).is_some() {
                saved_cookie = cookie_buf[..n].to_vec();
                log::line("auth cookie saved");
            }
        }
        pad.update();
        if !input_attempted && FINISHED.load(Relaxed) != 0 {
            input_attempted = true;
            roblox_input = input::RobloxInput::new(env);
            log::line(if roblox_input.is_some() {
                "Roblox Switch input adapter connected"
            } else {
                "Roblox Switch input exports are incomplete"
            });
        }
        let touch_point = touch.first_touch();
        let point = touch_point.as_ref().map(|t| (t.x, t.y));
        if let Some(native) = screen.as_mut().filter(|screen| screen.is_open()) {
            let outcome = native.update(&pad, point);
            if !matches!(outcome, screen::Outcome::Stay) {
                native.close();
                draining = true;
                browser::finish();
                if let screen::Outcome::Join(json) = outcome {
                    service_game_launch(json.as_bytes());
                    joined = true;
                }
            }
        } else if draining {
            draining = pad.buttons().bits() != 0 || point.is_some();
        } else {
            jni::set_buttons(pad.buttons().bits());
            if let Some((x, y)) = point {
                jni::set_touch(x, y);
                if let Some(console) = console.as_mut() { let _ = writeln!(console, "touch: {x} {y}"); }
            }
            if let Some(input) = roblox_input.as_mut() {
                input.update(&pad, point);
            }
            if point.is_none() {
                keyboard::service();
            }
        }
        // `UserSystemClock` has 1-second resolution; polling it via `time:u` IPC
        // twice per second avoids ~58 redundant IPCs/sec on the main loop.
        let mono_ns = compat::Host::monotonic_ns(&HOST);
        if last_time_sync_ns == 0 || mono_ns.saturating_sub(last_time_sync_ns) >= 500_000_000 {
            if let Ok(now) = time::current_time(Clock::UserSystemClock) {
                jni::set_process_time(now);
                last_time_sync_ns = mono_ns.max(1);
            }
        }
        // The console update waits for vsync. Once it is gone, sleep instead,
        // or this loop takes a whole core away from the engine.
        match console.as_mut() {
            Some(console) => console.update(),
            // SAFETY: sleeps the calling thread.
            None => unsafe { nxrs_sys::svcSleepThread(16_000_000) },
        }
        if joined {
            join_deadline = Some(mono_ns + 10_000_000_000);
            // SAFETY: a plain applet request.
            unsafe { nxrs_sys::appletSetCpuBoostMode(nxrs_sys::ApmCpuBoostMode_ApmCpuBoostMode_FastLoad) };
            boosted = true;
        }
        let loading = match join_deadline {
            Some(deadline) => !jni::game_loaded() && mono_ns < deadline,
            None => vk_overlay::SWAPS.load(Relaxed) == 0,
        };
        if boosted && !joined && !loading {
            // FastLoad lowers the GPU clock, so drop it once there is a game to draw.
            // SAFETY: a plain applet request.
            unsafe { nxrs_sys::appletSetCpuBoostMode(nxrs_sys::ApmCpuBoostMode_ApmCpuBoostMode_Normal) };
            boosted = false;
        }
    }
    ramfs::save();
    log::flush();
    // SAFETY: matches the lock above.
    unsafe { nxrs_sys::appletUnlockExit() };
    // The engine still has live threads using libnx services. Running libnx's
    // normal exit cleanup (and the manual appletExit) produced a 2345-0011
    // (BadInput) fatal report, so end the process directly instead.
    // SAFETY: terminates this process; it does not return.
    unsafe { nxrs_sys::svcExitProcess() }
}
