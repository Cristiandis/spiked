//! The NDK, dynamic loading and other things only Android has.
use compat::objects::ThreadAttr;
use core::ffi::{CStr, c_char, c_void};
use core::sync::atomic::{AtomicBool, AtomicPtr, Ordering::*};
use nxrs::alloc::{boxed::Box, collections::BTreeMap, format, string::String, vec::Vec};
use nxrs_sys as sys;

/// What `dlsym` and `dl_iterate_phdr` need to know about the loaded library.
pub struct Library {
    pub base: u64,
    pub size: u64,
    pub headers: Vec<u64>,
    pub header_count: u16,
    pub exports: BTreeMap<String, u64>,
}

static LIBRARY: AtomicPtr<Library> = AtomicPtr::new(core::ptr::null_mut());

pub fn set_library(library: Library) {
    LIBRARY.store(Box::into_raw(Box::new(library)), Release);
}

/// Address of an exported function in the mapped aarch64 Roblox library.
pub fn export_symbol(name: &str) -> Option<u64> {
    let l = library()?;
    l.exports.get(name).map(|&at| l.base + at)
}

fn library() -> Option<&'static Library> {
    // SAFETY: stored once from a leaked box.
    unsafe { LIBRARY.load(Acquire).as_ref() }
}

/// # Safety
/// `p` must be null or NUL terminated.
unsafe fn text<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    // SAFETY: per the contract.
    unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("")
}

// --- Dynamic loading ------------------------------------------------------

static DL_FAILED: AtomicBool = AtomicBool::new(false);

unsafe extern "C" fn dlopen(_name: *const c_char, _flags: i32) -> u64 {
    // One handle for everything: symbols are searched globally.
    1
}

unsafe extern "C" fn dlsym(_handle: u64, name: *const c_char) -> u64 {
    // SAFETY: from the caller.
    let name = unsafe { text(name) };
    if name.starts_with("vk") {
        return crate::vk::resolve(name);
    }
    let found = library()
        .and_then(|l| l.exports.get(name).map(|at| l.base + at))
        .or_else(|| crate::shim::known(name));
    match found {
        Some(a) => a,
        None => {
            DL_FAILED.store(true, Relaxed);
            0
        }
    }
}

extern "C" fn dlerror() -> *const c_char {
    if DL_FAILED.swap(false, Relaxed) {
        c"symbol not found".as_ptr()
    } else {
        core::ptr::null()
    }
}

extern "C" fn dlclose(_handle: u64) -> i32 {
    0
}

/// `{dli_fname, dli_fbase, dli_sname, dli_saddr}`
unsafe extern "C" fn dladdr(address: u64, out: *mut [u64; 4]) -> i32 {
    match library() {
        Some(l) if address >= l.base && address < l.base + l.size => {
            // SAFETY: a `Dl_info`.
            unsafe { out.write([c"libroblox.so".as_ptr() as u64, l.base, 0, 0]) };
            1
        }
        _ => 0,
    }
}

#[repr(C)]
struct PhdrInfo {
    address: u64,
    name: *const c_char,
    headers: *const u64,
    count: u16,
    adds: u64,
    subs: u64,
    tls_module: usize,
    tls_data: *const c_void,
}

/// C++ unwinding finds its tables through this.
unsafe extern "C" fn dl_iterate_phdr(
    callback: extern "C" fn(*const PhdrInfo, usize, *mut c_void) -> i32,
    data: *mut c_void,
) -> i32 {
    let Some(l) = library() else { return 0 };
    let info = PhdrInfo {
        address: l.base,
        name: c"libroblox.so".as_ptr(),
        headers: l.headers.as_ptr(),
        count: l.header_count,
        adds: 1,
        subs: 0,
        tls_module: 0,
        tls_data: core::ptr::null(),
    };
    callback(&info, size_of::<PhdrInfo>(), data)
}

// --- Threads ---------------------------------------------------------------

/// Only the calling thread is supported: its stack is the mapping around sp.
unsafe extern "C" fn pthread_getattr_np(thread: u64, out: *mut ThreadAttr) -> i32 {
    if thread != compat::thread::this(&crate::HOST) {
        return 38; // ENOSYS
    }
    let local = 0u8;
    // SAFETY: zero is valid, and both out pointers are writable.
    let mut info: sys::MemoryInfo = unsafe { core::mem::zeroed() };
    let mut page = 0;
    if unsafe { sys::svcQueryMemory(&mut info, &mut page, &raw const local as u64) } != 0 {
        return 22;
    }
    // SAFETY: the caller's attribute object.
    unsafe { out.write(ThreadAttr::describe(info.addr, info.size)) };
    0
}

// --- Time ------------------------------------------------------------------

/// Bionic's `struct tm`: newlib's nine ints, then the zone.
#[repr(C)]
struct Tm {
    fields: [i32; 9],
    gmt_offset: i64,
    zone: *const c_char,
}

unsafe extern "C" fn gmtime_r(time: *const i64, out: *mut Tm) -> *mut Tm {
    unsafe extern "C" {
        fn gmtime_r(time: *const i64, out: *mut i32) -> *mut i32;
    }
    // SAFETY: newlib writes the nine leading ints.
    unsafe {
        core::ptr::write_bytes(out, 0, 1);
        if gmtime_r(time, out.cast()).is_null() {
            return core::ptr::null_mut();
        }
        (*out).zone = c"UTC".as_ptr();
    }
    out
}

/// There is no time zone database: local time is UTC.
unsafe extern "C" fn gmtime(time: *const i64) -> *mut Tm {
    static mut SHARED: Tm = Tm { fields: [0; 9], gmt_offset: 0, zone: core::ptr::null() };
    // SAFETY: the C function is not thread safe either.
    unsafe { gmtime_r(time, &raw mut SHARED) }
}

// --- Old stdio -------------------------------------------------------------

const FILE_SIZE: usize = 152;
/// `__sF`: stdin, stdout and stderr as objects, for code built before API 23.
static mut SF: [u8; FILE_SIZE * 3] = [0; FILE_SIZE * 3];

/// Swaps an address inside `__sF` for newlib's real stream.
fn stream(file: *mut c_void) -> *mut c_void {
    let at = (file as usize).wrapping_sub(&raw const SF as usize);
    if at < FILE_SIZE * 3 {
        crate::shim::stream(at / FILE_SIZE)
    } else {
        file
    }
}

macro_rules! streams {
    ($($name:ident($($before:ident),*; $file:ident; $($after:ident),*);)*) => {$(
        pub unsafe extern "C" fn $name($($before: usize,)* $file: *mut c_void $(, $after: usize)*) -> usize {
            unsafe extern "C" {
                fn $name($($before: usize,)* $file: *mut c_void $(, $after: usize)*) -> usize;
            }
            // SAFETY: the caller's arguments with the stream translated.
            unsafe { $name($($before,)* stream($file) $(, $after)*) }
        }
    )*};
}

unsafe extern "C" fn timed_fwrite(data: *const u8, size: usize, count: usize, file: *mut c_void) -> usize {
    unsafe extern "C" {
        fn fwrite(data: *const u8, size: usize, count: usize, file: *mut c_void) -> usize;
    }
    let file = stream(file);
    // SAFETY: the caller's arguments with the stream translated.
    let n = crate::slow::stream("write", file, || unsafe { fwrite(data, size, count, file) });
    crate::host::DISK_WRITTEN.fetch_add((n * size) as u64, Relaxed);
    n
}

unsafe extern "C" fn timed_fread(out: *mut u8, size: usize, count: usize, file: *mut c_void) -> usize {
    unsafe extern "C" {
        fn fread(out: *mut u8, size: usize, count: usize, file: *mut c_void) -> usize;
    }
    // SAFETY: the caller's arguments.
    crate::slow::stream("read", file, || unsafe { fread(out, size, count, file) })
}

#[allow(clashing_extern_declarations)]
mod std_streams {
    use super::*;
    streams! {
        fputs(text; file;);
        fputc(c; file;);
        putc(c; file;);
        fflush(; file;);
        vfprintf(; file; format, arguments);
    }
}

// `fprintf` is variadic, so only the first register may be touched.
core::arch::global_asm!(
    r#"
    .section .text.compat_fprintf, "ax"
    .global compat_fprintf
    .p2align 2
compat_fprintf:
    adrp x9, {sf}
    add x9, x9, :lo12:{sf}
    sub x9, x0, x9
    cmp x9, #456
    b.hs 1f
    mov x10, #152
    udiv x9, x9, x10
    adrp x10, {streams}
    add x10, x10, :lo12:{streams}
    ldr x0, [x10, x9, lsl #3]
1:  b fprintf
"#,
    sf = sym SF,
    streams = sym crate::shim::STREAMS,
);

// --- NDK -------------------------------------------------------------------

/// Handheld resolution.
const WIDTH: i32 = 1280;
const HEIGHT: i32 = 720;

extern "C" fn one() -> u64 {
    1
}
extern "C" fn nothing() -> u64 {
    0
}
extern "C" fn width() -> i32 {
    WIDTH
}
extern "C" fn height() -> i32 {
    HEIGHT
}
extern "C" fn native_window() -> u64 {
    // SAFETY: libnx's default window exists for the life of the app.
    let window = unsafe { sys::nwindowGetDefault() };
    let mut width = 0u32;
    let mut height = 0u32;
    // SAFETY: output pointers are valid.
    unsafe { sys::nwindowGetDimensions(window, &mut width, &mut height) };
    if width == 0 || height == 0 {
        // SAFETY: default window exists.
        unsafe { sys::nwindowSetDimensions(window, WIDTH as u32, HEIGHT as u32) };
    }
    window as u64
}

unsafe extern "C" fn language(_config: u64, out: *mut [u8; 2]) {
    // SAFETY: two bytes.
    unsafe { out.write(*b"en") };
}
unsafe extern "C" fn country(_config: u64, out: *mut [u8; 2]) {
    // SAFETY: two bytes.
    unsafe { out.write(*b"US") };
}
extern "C" fn screen_width_dp() -> i32 {
    WIDTH * 160 / 240
}
extern "C" fn screen_height_dp() -> i32 {
    HEIGHT * 160 / 240
}

/// Assets come from the APK's `assets` folder, unpacked on the SD card.
struct Asset {
    data: Vec<u8>,
    /// NUL terminated, for `AAsset_openFileDescriptor`.
    path: String,
}

unsafe extern "C" fn asset_open(manager: u64, name: *const c_char, mode: i32) -> *mut Asset {
    // SAFETY: NUL-terminated name from the caller.
    let path = unsafe { CStr::from_ptr(name) }.to_bytes();
    // SAFETY: the caller's arguments.
    crate::slow::path("load asset", path, || unsafe { asset_load(manager, name, mode) })
}

unsafe fn asset_load(_manager: u64, name: *const c_char, _mode: i32) -> *mut Asset {
    unsafe extern "C" {
        fn fopen(path: *const u8, mode: *const u8) -> *mut c_void;
        fn fread(out: *mut u8, size: usize, n: usize, f: *mut c_void) -> usize;
        fn fclose(f: *mut c_void) -> i32;
        fn fseek(f: *mut c_void, off: i64, whence: i32) -> i32;
        fn ftell(f: *mut c_void) -> i64;
        fn setvbuf(f: *mut c_void, buf: *mut u8, mode: i32, size: usize) -> i32;
    }
    const PREFIXES: [&str; 3] = [
        "sdmc:/switch/spiked/assets/",
        "sdmc:/switch/spiked/assets/content/",
        "sdmc:/switch/spiked/assets/ExtraContent/",
    ];

    // SAFETY: NUL-terminated name from the caller.
    let name = unsafe { text(name) };
    let name_bytes = name.as_bytes();
    // Try the common on-disk layouts: the extracted `assets` root, its
    // `content` child (matches the C++ mocktail default asset path), and the
    // sibling `ExtraContent` tree, so users do not need one exact extraction.
    let mut stack_path = [0u8; 0x320];
    let mut file = core::ptr::null_mut();
    let mut found_path = String::new();
    // Always in this order: a name present under two roots must resolve the
    // same way every time.
    for root in PREFIXES {
        let prefix = root.as_bytes();
        let total = prefix.len() + name_bytes.len();
        let mut heap_path = Vec::new();
        let ptr = if total < stack_path.len() {
            stack_path[..prefix.len()].copy_from_slice(prefix);
            stack_path[prefix.len()..total].copy_from_slice(name_bytes);
            stack_path[total] = 0;
            stack_path.as_ptr()
        } else {
            heap_path.reserve_exact(total + 1);
            heap_path.extend_from_slice(prefix);
            heap_path.extend_from_slice(name_bytes);
            heap_path.push(0);
            heap_path.as_ptr()
        };
        // SAFETY: NUL-terminated candidate path.
        file = unsafe { fopen(ptr, c"rb".as_ptr().cast()) };
        if !file.is_null() {
            found_path.reserve_exact(total + 1);
            found_path.push_str(root);
            found_path.push_str(name);
            found_path.push('\0');
            break;
        }
    }
    // SAFETY: NUL-terminated strings and a buffer of the stated size.
    unsafe {
        if file.is_null() {
            crate::log::line(&format!("asset not found: {name}"));
            return core::ptr::null_mut();
        }
        // One read of the whole file: each small read is a round trip to the
        // file system service, and a growing buffer is copied again and again.
        // `_IONBF` (2) avoids allocating newlib's 1 KiB stdio buffer for a single bulk read.
        setvbuf(file, core::ptr::null_mut(), 2, 0);
        fseek(file, 0, 2);
        let size = ftell(file).max(0) as usize;
        fseek(file, 0, 0);
        let mut data = Vec::new();
        if data.try_reserve_exact(size).is_err() {
            fclose(file);
            return core::ptr::null_mut();
        }
        data.resize(size, 0);
        let n = fread(data.as_mut_ptr(), 1, size, file);
        data.truncate(n);
        fclose(file);
        let _ = crate::etc1_sky::transcode_etc1_sky_texture_for_vulkan(
            found_path.trim_end_matches('\0'),
            &mut data,
        );
        Box::into_raw(Box::new(Asset { data, path: found_path }))
    }
}
unsafe extern "C" fn asset_buffer(asset: *const Asset) -> *const u8 {
    // SAFETY: from `asset_open`.
    unsafe { (&(*asset).data).as_ptr() }
}
unsafe extern "C" fn asset_length(asset: *const Asset) -> i64 {
    // SAFETY: from `asset_open`.
    unsafe { (&(*asset).data).len() as i64 }
}
unsafe extern "C" fn asset_close(asset: *mut Asset) {
    // SAFETY: from `asset_open`, closed once.
    drop(unsafe { Box::from_raw(asset) });
}
unsafe extern "C" fn asset_descriptor(asset: *const Asset, start: *mut i64, length: *mut i64) -> i32 {
    // SAFETY: from `asset_open`; the out pointers are writable.
    unsafe {
        let asset = &*asset;
        let fd = compat::Host::open_file(&crate::HOST, asset.path.as_ptr(), 0, 0);
        if fd >= 0 {
            start.write(0);
            length.write(asset.data.len() as i64);
        }
        fd as i32
    }
}


/// `AMediaCodec` and friends report "not available".
extern "C" fn media_error() -> i32 {
    -10000 // AMEDIA_ERROR_UNKNOWN
}

pub fn resolve(name: &str) -> Option<u64> {
    let f = match name {
        "dlopen" => dlopen as *const (),
        "dlsym" => dlsym as *const (),
        "dlerror" => dlerror as *const (),
        "dlclose" => dlclose as *const (),
        "dladdr" => dladdr as *const (),
        "dl_iterate_phdr" => dl_iterate_phdr as *const (),
        "pthread_getattr_np" => pthread_getattr_np as *const (),
        "gmtime_r" | "localtime_r" => gmtime_r as *const (),
        "gmtime" | "localtime" => gmtime as *const (),
        "__sF" => return Some(&raw const SF as u64),
        "fputs" => std_streams::fputs as *const (),
        "fputc" => std_streams::fputc as *const (),
        "putc" => std_streams::putc as *const (),
        "fread" | "__fread_chk" => timed_fread as *const (),
        "fwrite" | "__fwrite_chk" => timed_fwrite as *const (),
        "fflush" => std_streams::fflush as *const (),
        "vfprintf" => std_streams::vfprintf as *const (),
        "fprintf" => {
            unsafe extern "C" {
                fn compat_fprintf();
            }
            compat_fprintf as *const ()
        }

        "ANativeWindow_fromSurface" => native_window as *const (),
        "ANativeWindow_getWidth" => width as *const (),
        "ANativeWindow_getHeight" => height as *const (),
        "ANativeWindow_acquire" | "ANativeWindow_release" => nothing as *const (),
        "AHardwareBuffer_acquire" | "AHardwareBuffer_release" => nothing as *const (),
        "AConfiguration_new" => one as *const (),
        "AConfiguration_delete" | "AConfiguration_fromAssetManager" => nothing as *const (),
        "AConfiguration_getLanguage" => language as *const (),
        "AConfiguration_getCountry" => country as *const (),
        "AConfiguration_getScreenWidthDp" => screen_width_dp as *const (),
        "AConfiguration_getScreenHeightDp" => screen_height_dp as *const (),
        "AConfiguration_getScreenSize" => one as *const (),
        "AConfiguration_getNavHidden" => nothing as *const (),
        "AAssetManager_fromJava" => one as *const (),
        "AAssetManager_open" => asset_open as *const (),
        "AAsset_getBuffer" => asset_buffer as *const (),
        "AAsset_getLength" => asset_length as *const (),
        "AAsset_close" => asset_close as *const (),
        "AAsset_openFileDescriptor" => asset_descriptor as *const (),
        _ if name.starts_with("AMedia") || name.starts_with("AImage") => {
            // Constructors must return null; everything else an error.
            if name.contains("_create") || name.ends_with("_new") || name.ends_with("_toString") {
                nothing as *const ()
            } else {
                media_error as *const ()
            }
        }
        _ => return None,
    };
    Some(f as u64)
}


type Symbol = (&'static str, u64);

/// Offset of `address` within the library, and the export just before it.
pub fn locate(address: u64) -> Option<(u64, Option<Symbol>)> {
    let l = library()?;
    let offset = address.checked_sub(l.base).filter(|&o| o < l.size)?;
    let nearest = l
        .exports
        .iter()
        .filter(|e| *e.1 <= offset)
        .max_by_key(|e| *e.1)
        .map(|(name, at)| (name.as_str(), offset - at));
    Some((offset, nearest))
}
