//! Keeps compiled shaders between runs: one `VkPipelineCache`, loaded from the
//! SD card and written back while no pipelines are being built.
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::*};
use nxrs::alloc::{format, vec::Vec};
use nxrs_sys as sys;

type Handle = *mut c_void;

unsafe extern "C" {
    fn vkGetDeviceProcAddr(device: Handle, name: *const c_char) -> usize;
    fn fopen(path: *const u8, mode: *const u8) -> *mut c_void;
    fn fwrite(p: *const u8, size: usize, n: usize, f: *mut c_void) -> usize;
    fn fclose(f: *mut c_void) -> i32;
    fn remove(path: *const u8) -> i32;
    fn rename(from: *const u8, to: *const u8) -> i32;
}

const FILE: &[u8] = b"/switch/spiked/pipeline-cache.bin";
const PATH: &core::ffi::CStr = c"sdmc:/switch/spiked/pipeline-cache.bin";
const TEMP: &core::ffi::CStr = c"sdmc:/switch/spiked/pipeline-cache.tmp";
const LIMIT: usize = 32 * 1024 * 1024;

#[repr(C)]
struct CacheInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    size: usize,
    data: *const u8,
}

type Create = unsafe extern "C" fn(Handle, *const CacheInfo, *const c_void, *mut u64) -> i32;
type Destroy = unsafe extern "C" fn(Handle, u64, *const c_void);
type GetData = unsafe extern "C" fn(Handle, u64, *mut usize, *mut u8) -> i32;
/// `vkCreateGraphicsPipelines` and `vkCreateComputePipelines`.
type Pipelines =
    unsafe extern "C" fn(Handle, u64, u32, *const c_void, *const c_void, *mut u64) -> i32;

static LOCK: compat::sync::Mutex = compat::sync::Mutex::new();
static DEVICE: AtomicUsize = AtomicUsize::new(0);
static CACHE: AtomicU64 = AtomicU64::new(0);
/// Pipelines built since the last save, and when the latest one was.
static BUILT: AtomicU32 = AtomicU32::new(0);
static BUILT_AT: AtomicU64 = AtomicU64::new(0);
/// Size of the data last written, to skip rewriting what has not grown.
static SAVED: AtomicUsize = AtomicUsize::new(0);
static GRAPHICS: AtomicUsize = AtomicUsize::new(0);
static COMPUTE: AtomicUsize = AtomicUsize::new(0);

fn function(device: Handle, name: &core::ffi::CStr) -> usize {
    // SAFETY: a live device and a NUL-terminated name.
    unsafe { vkGetDeviceProcAddr(device, name.as_ptr()) }
}

fn ticks() -> u64 {
    // SAFETY: reads a counter.
    unsafe { sys::svcGetSystemTick() }
}

/// Our cache for `device`, created on first use. Zero if that is not possible.
fn cache(device: Handle) -> u64 {
    if DEVICE.load(Acquire) == device as usize {
        return CACHE.load(Acquire);
    }
    LOCK.lock(&crate::HOST, 0);
    if DEVICE.load(Acquire) != device as usize {
        let address = function(device, c"vkCreatePipelineCache");
        let mut handle = 0;
        if address != 0 {
            // SAFETY: the driver's `vkCreatePipelineCache`.
            let create: Create = unsafe { core::mem::transmute(address) };
            let saved = crate::read_sd_file(FILE, LIMIT).unwrap_or_default();
            let mut info = CacheInfo {
                kind: 17,
                next: core::ptr::null(),
                flags: 0,
                size: saved.len(),
                data: saved.as_ptr(),
            };
            // SAFETY: `saved` outlives the call. The driver checks its header.
            let mut result = unsafe { create(device, &info, core::ptr::null(), &mut handle) };
            if result != 0 {
                info.size = 0;
                // SAFETY: as above, with no initial data.
                result = unsafe { create(device, &info, core::ptr::null(), &mut handle) };
            }
            crate::log::line(&format!(
                "pipeline cache: loaded {} KiB, result {result}",
                saved.len() >> 10
            ));
            if result != 0 {
                handle = 0;
            }
        }
        CACHE.store(handle, Release);
        DEVICE.store(device as usize, Release);
    }
    let handle = CACHE.load(Acquire);
    LOCK.unlock(&crate::HOST, 0);
    handle
}

unsafe fn build(
    slot: &AtomicUsize,
    device: Handle,
    theirs: u64,
    count: u32,
    infos: *const c_void,
    allocator: *const c_void,
    out: *mut u64,
) -> i32 {
    let address = slot.load(Acquire);
    if address == 0 {
        return -3; // VK_ERROR_INITIALIZATION_FAILED
    }
    // SAFETY: stored by `hook_for` from the driver's own entry point.
    let create: Pipelines = unsafe { core::mem::transmute(address) };
    let ours = cache(device);
    let chosen = if ours != 0 { ours } else { theirs };
    let start = ticks();
    // SAFETY: the caller's arguments; a pipeline cache is internally synchronised.
    let result = unsafe { create(device, chosen, count, infos, allocator, out) };
    let end = ticks();
    let ms = (end - start) * 5 / 96 / 1000;
    if ms >= 30 {
        crate::log::line(&format!("pipeline cache: {count} pipeline(s) took {ms} ms"));
    }
    BUILT.fetch_add(count, Relaxed);
    BUILT_AT.store(end, Relaxed);
    result
}

unsafe extern "C" fn graphics(d: Handle, c: u64, n: u32, i: *const c_void, a: *const c_void, o: *mut u64) -> i32 {
    // SAFETY: the caller's arguments.
    unsafe { build(&GRAPHICS, d, c, n, i, a, o) }
}

unsafe extern "C" fn compute(d: Handle, c: u64, n: u32, i: *const c_void, a: *const c_void, o: *mut u64) -> i32 {
    // SAFETY: the caller's arguments.
    unsafe { build(&COMPUTE, d, c, n, i, a, o) }
}

/// Records the driver's functions for a new device.
pub fn attach(device: Handle) {
    GRAPHICS.store(function(device, c"vkCreateGraphicsPipelines"), Release);
    COMPUTE.store(function(device, c"vkCreateComputePipelines"), Release);
}

pub fn hook(name: &[u8]) -> Option<usize> {
    let address = match name {
        b"vkCreateGraphicsPipelines" => graphics as *const (),
        b"vkCreateComputePipelines" => compute as *const (),
        _ => return None,
    };
    Some(address as usize)
}

/// Call with `LOCK` held.
fn data(device: Handle, handle: u64) -> Option<Vec<u8>> {
    let address = function(device, c"vkGetPipelineCacheData");
    if address == 0 {
        return None;
    }
    // SAFETY: the driver's `vkGetPipelineCacheData`.
    let get: GetData = unsafe { core::mem::transmute(address) };
    let mut size = 0;
    // SAFETY: a size query.
    if unsafe { get(device, handle, &mut size, core::ptr::null_mut()) } != 0 || size <= 32 || size > LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(size).ok()?;
    bytes.resize(size, 0);
    // SAFETY: `bytes` holds `size` bytes.
    if unsafe { get(device, handle, &mut size, bytes.as_mut_ptr()) } != 0 {
        return None;
    }
    bytes.truncate(size);
    Some(bytes)
}

fn write(bytes: &[u8]) -> bool {
    // SAFETY: NUL-terminated strings; the write stays within `bytes`.
    unsafe {
        let f = fopen(TEMP.as_ptr().cast(), c"wb".as_ptr().cast());
        if f.is_null() {
            return false;
        }
        let written = fwrite(bytes.as_ptr(), 1, bytes.len(), f);
        if fclose(f) != 0 || written != bytes.len() {
            remove(TEMP.as_ptr().cast());
            return false;
        }
        // Horizon cannot rename over an existing file.
        remove(PATH.as_ptr().cast());
        rename(TEMP.as_ptr().cast(), PATH.as_ptr().cast()) == 0
    }
}

/// Called from the app thread. Saves once building has paused for five seconds.
pub fn save_if_idle() {
    if BUILT.load(Relaxed) == 0 || ticks().saturating_sub(BUILT_AT.load(Relaxed)) < 5 * 19_200_000 {
        return;
    }
    LOCK.lock(&crate::HOST, 0);
    let device = DEVICE.load(Acquire) as Handle;
    let handle = CACHE.load(Acquire);
    let bytes = if handle != 0 { data(device, handle) } else { None };
    LOCK.unlock(&crate::HOST, 0);
    BUILT.store(0, Relaxed);
    if let Some(bytes) = bytes.filter(|b| b.len() != SAVED.load(Relaxed)) {
        let ok = write(&bytes);
        if ok {
            SAVED.store(bytes.len(), Relaxed);
        }
        crate::log::line(&format!("pipeline cache: saved {} KiB, ok={ok}", bytes.len() >> 10));
    }
}

/// Saves and frees the cache before its device goes away.
pub fn detach(device: Handle) {
    if DEVICE.load(Acquire) != device as usize {
        return;
    }
    LOCK.lock(&crate::HOST, 0);
    let handle = CACHE.swap(0, AcqRel);
    DEVICE.store(0, Release);
    if handle != 0 {
        if let Some(bytes) = data(device, handle) {
            write(&bytes);
        }
        let address = function(device, c"vkDestroyPipelineCache");
        if address != 0 {
            // SAFETY: the driver's `vkDestroyPipelineCache`, on our own handle.
            let destroy: Destroy = unsafe { core::mem::transmute(address) };
            unsafe { destroy(device, handle, core::ptr::null()) };
        }
    }
    LOCK.unlock(&crate::HOST, 0);
}
