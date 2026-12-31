//! Bionic functions whose behaviour or data layout newlib does not share.
use crate::abi::{kernel, rt, set_errno};
use crate::sync::Mutex;
use crate::{EINVAL, thread};
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char};

/// `atexit` handlers registered by C++ static objects.
struct AtExit {
    lock: Mutex,
    list: UnsafeCell<Vec<(extern "C" fn(u64), u64, u64)>>,
}
// SAFETY: `list` is only touched under `lock`.
unsafe impl Sync for AtExit {}
static AT_EXIT: AtExit = AtExit { lock: Mutex::new(), list: UnsafeCell::new(Vec::new()) };

impl AtExit {
    fn with<R>(&self, f: impl FnOnce(&mut Vec<(extern "C" fn(u64), u64, u64)>) -> R) -> R {
        self.lock.lock(rt().host, 0);
        // SAFETY: the lock is held.
        let r = f(unsafe { &mut *self.list.get() });
        self.lock.unlock(rt().host, 0);
        r
    }
}

static STACK_GUARD: u64 = thread::GUARD;
/// `char **environ`: an empty environment.
static EMPTY_ENV: [usize; 1] = [0];
static mut ENVIRON: usize = 0;

fn now(clock_id: u64) -> u64 {
    if clock_id == 0 { rt().host.realtime_ns() } else { rt().host.monotonic_ns() }
}

exports! {
    __cxa_atexit(f: extern "C" fn(u64), arg: u64, dso: u64) -> i32 {
        AT_EXIT.with(|l| l.push((f, arg, dso)));
        0
    }
    __cxa_finalize(dso: u64) -> () {
        // Handlers run newest first and without the lock: they may register more.
        while let Some((f, arg, _)) = AT_EXIT.with(|l| {
            let at = l.iter().rposition(|e| dso == 0 || e.2 == dso)?;
            Some(l.remove(at))
        }) {
            f(arg);
        }
    }
    sched_getcpu() -> i32 { 0 }
    sched_getaffinity(_pid: u32, size: usize, mask: *mut u8) -> i32 {
        if mask.is_null() || size == 0 {
            set_errno(EINVAL);
            return -1;
        }
        unsafe {
            core::ptr::write_bytes(mask, 0, size);
            mask.write(0b111);
        }
        0
    }
    sched_setaffinity(_pid: u32, _size: usize, _mask: u64) -> i32 { 0 }

    open(path: u64, flags: u64, mode: u64) -> i64 { kernel(56, [0, path, flags, mode, 0, 0]) }
    openat(dir: u64, path: u64, flags: u64, mode: u64) -> i64 {
        kernel(56, [dir, path, flags, mode, 0, 0])
    }
    close(fd: u64) -> i64 { kernel(57, [fd, 0, 0, 0, 0, 0]) }
    lseek(fd: u64, off: u64, whence: u64) -> i64 { kernel(62, [fd, off, whence, 0, 0, 0]) }
    read(fd: u64, buf: u64, len: u64) -> i64 { kernel(63, [fd, buf, len, 0, 0, 0]) }
    write(fd: u64, buf: u64, len: u64) -> i64 { kernel(64, [fd, buf, len, 0, 0, 0]) }

    pthread_exit(_value: u64) -> () { rt().host.terminate("pthread_exit is not implemented") }
    abort() -> () { rt().host.terminate("abort()") }
    exit(_code: i32) -> () { rt().host.terminate("exit()") }
    _exit(_code: i32) -> () { rt().host.terminate("_exit()") }
    __stack_chk_fail() -> () { rt().host.terminate("stack smashing detected") }
    __assert2(_file: *const c_char, _line: i32, _func: *const c_char, expr: *const c_char) -> () {
        unsafe { log_c(b"assert: ", expr) };
        rt().host.terminate("assertion failed")
    }

    // Formats are logged unexpanded: enough to see what the library reports.
    // Takes a `va_list`, which AArch64 passes by reference.
    __android_log_vprint(_prio: i32, tag: *const c_char, fmt: *const c_char, ap: *mut u8) -> i32 {
        unsafe { log_formatted(tag, fmt, ap) };
        0
    }
    __android_log_write(_prio: i32, tag: *const c_char, text: *const c_char) -> i32 {
        unsafe { log_tagged(tag, text) };
        0
    }

    __register_atfork(_a: u64, _b: u64, _c: u64, _d: u64) -> i32 { 0 }

    clock_gettime(id: u64, out: u64) -> i64 { kernel(113, [id, out, 0, 0, 0, 0]) }
    nanosleep(req: u64, rem: u64) -> i64 { kernel(101, [req, rem, 0, 0, 0, 0]) }
    usleep(us: u32) -> i32 { rt().host.sleep_ns(u64::from(us) * 1000); 0 }
    sleep(s: u32) -> u32 { rt().host.sleep_ns(u64::from(s) * 1_000_000_000); 0 }
    gettimeofday(tv: *mut [i64; 2], _tz: u64) -> i32 {
        let ns = now(0);
        if !tv.is_null() {
            let us = ns / 1000;
            unsafe { tv.write([(us / 1_000_000) as i64, (us % 1_000_000) as i64]) };
        }
        0
    }
    time(out: *mut i64) -> i64 {
        let s = (now(0) / 1_000_000_000) as i64;
        if !out.is_null() {
            unsafe { out.write(s) };
        }
        s
    }

    sysconf(name: i32) -> i64 {
        match name {
            0x06 => 100,          // clock ticks
            0x0b => 1024,         // open files
            0x27 | 0x28 => 4096,  // page size
            0x60 | 0x61 => 3,     // application cores
            // Total and free pages, from the arena the library allocates from.
            0x62 | 0x63 => {
                let (used, size) = rt().arena.usage(rt().host);
                let bytes = if name == 0x62 { size } else { size.saturating_sub(used) };
                (bytes / 4096) as i64
            }
            _ => { set_errno(EINVAL); -1 }
        }
    }
    getpagesize() -> i32 { 4096 }
    getauxval(kind: u64) -> u64 {
        match kind {
            6 => 4096,
            // FP, ASIMD, AES, PMULL, SHA1, SHA2, CRC32: what the Cortex-A57 has.
            16 => 0xfb,
            _ => 0,
        }
    }
    getuid() -> u32 { 10000 }
    geteuid() -> u32 { 10000 }
    getgid() -> u32 { 10000 }
    getegid() -> u32 { 10000 }
    getppid() -> u32 { 1 }
    prctl(_op: i32, _a: u64, _b: u64, _c: u64, _d: u64) -> i32 { 0 }

    android_get_device_api_level() -> i32 {
        rt().host.log("android_get_device_api_level called -> 33");
        33
    }
    android_get_application_target_sdk_version() -> i32 {
        rt().host.log("android_get_application_target_sdk_version called -> 33");
        33
    }
    __system_property_get(name: *const c_char, out: *mut u8) -> i32 {
        // PROP_VALUE_MAX is 92; every answer here is far shorter.
        let prop = unsafe { CStr::from_ptr(name) }.to_bytes();
        let value: &[u8] = match prop {
            b"ro.build.version.sdk" => b"33",
            b"ro.build.version.release" => b"13",
            b"ro.product.cpu.abi" => b"arm64-v8a",
            b"ro.product.manufacturer" => b"Nintendo",
            b"ro.product.model" => b"Switch",
            b"ro.product.brand" => b"Nintendo",
            b"ro.product.device" => b"nx",
            b"gpu/supportsTextureETC1" => b"false",
            b"gpu/supportsTextureETC2" => b"true",
            b"gpu/supportsTextureDXT" => b"true",
            b"gpu/supportsTextureBC6H" => b"true",
            b"gpu/supportsTexturePVR" => b"false",
            b"gpu/supportsTextureASTC" => b"true",
            b"gpu/supportsTextureASTC_HDR" => b"false",
            b"gpu/supportsTextureASTC_Sliced3D" => b"false",
            b"gpu/supportsTextureASTC_Volumetric3D" => b"false",
            b"gpu/supportsUnalignedEtc2" => b"true",
            b"gpu/supportsTextureNPOT" => b"true",
            b"gpu/supportsTexture3D" => b"true",
            b"gpu/supportsTextureArray" => b"true",
            b"gpu/supportsTextureDepth" => b"true",
            b"gpu/supportsTextureHalfFloat" => b"true",
            b"gpu/supportsTextureRGB10A2" => b"true",
            b"gpu/supportsTextureRG11B10F" => b"true",
            b"gpu/supportsTextureCubeGenerateMipmaps" => b"true",
            b"gpu/supportsTexturePartialMipChain" => b"true",
            b"gpu/vulkan" => b"true",
            b"gpu/maxTextureSize" => b"16384",
            b"gpu/maxTextureUnits" => b"16",
            b"gpu/maxVertexTextureUnits" => b"16",
            b"gpu/maxSamples" => b"8",
            _ => b"",
        };
        unsafe {
            core::ptr::copy_nonoverlapping(value.as_ptr(), out, value.len());
            out.add(value.len()).write(0);
        }
        value.len() as i32
    }
}

/// # Safety
/// `text` must be null or NUL terminated.
unsafe fn log_c(prefix: &[u8], text: *const c_char) {
    if text.is_null() {
        return;
    }
    // SAFETY: per the contract.
    let text = unsafe { CStr::from_ptr(text) }.to_bytes();
    let mut line = Vec::from(prefix);
    line.extend_from_slice(text);
    rt().host.log(&alloc::string::String::from_utf8_lossy(&line));
}

/// One line for both, so that a message costs one write.
///
/// # Safety
/// Both must be null or NUL terminated.
unsafe fn log_tagged(tag: *const c_char, text: *const c_char) {
    let mut prefix = Vec::new();
    if !tag.is_null() {
        // SAFETY: per the contract.
        prefix.extend_from_slice(unsafe { CStr::from_ptr(tag) }.to_bytes());
        prefix.extend_from_slice(b": ");
    }
    // SAFETY: per the contract.
    unsafe { log_c(&prefix, text) };
}

/// # Safety
/// The arguments of a `printf`-style call: `ap` points to a matching `va_list`.
unsafe fn log_formatted(tag: *const c_char, fmt: *const c_char, ap: *mut u8) {
    unsafe extern "C" {
        fn vsnprintf(out: *mut u8, len: usize, fmt: *const c_char, ap: *mut u8) -> i32;
    }
    if fmt.is_null() {
        return;
    }
    let mut out = [0u8; 1024];
    // SAFETY: per the contract; vsnprintf always terminates within `out`.
    unsafe {
        vsnprintf(out.as_mut_ptr(), out.len(), fmt, ap);
        log_tagged(tag, out.as_ptr().cast());
    }
}

#[cfg(target_arch = "aarch64")]
#[unsafe(no_mangle)]
unsafe extern "C" fn compat_log_formatted(
    _prio: i32, tag: *const c_char, fmt: *const c_char, ap: *mut u8,
) -> i32 {
    // SAFETY: built by `compat_android_log_print` from a real variadic call.
    unsafe { log_formatted(tag, fmt, ap) };
    0
}

// `__android_log_print(prio, tag, fmt, ...)`: saves the variable argument
// registers and builds the AArch64 `va_list` that describes them.
#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    r#"
    .section .text.compat_android_log_print, "ax"
    .global compat_android_log_print
    .p2align 2
compat_android_log_print:
    stp x29, x30, [sp, #-224]!
    mov x29, sp
    stp x3, x4, [sp, #16]
    stp x5, x6, [sp, #32]
    str x7, [sp, #48]
    stp q0, q1, [sp, #64]
    stp q2, q3, [sp, #96]
    stp q4, q5, [sp, #128]
    stp q6, q7, [sp, #160]
    add x3, sp, #224
    str x3, [sp, #192]
    add x3, sp, #56
    str x3, [sp, #200]
    add x3, sp, #192
    str x3, [sp, #208]
    mov w3, #-40
    str w3, [sp, #216]
    mov w3, #-128
    str w3, [sp, #220]
    add x3, sp, #192
    bl compat_log_formatted
    ldp x29, x30, [sp], #224
    ret
"#
);

/// Imports that are variables, not functions.
pub fn data(name: &str) -> Option<u64> {
    match name {
        #[cfg(target_arch = "aarch64")]
        "__android_log_print" => {
            unsafe extern "C" {
                fn compat_android_log_print();
            }
            Some(compat_android_log_print as *const () as u64)
        }
        "__stack_chk_guard" => Some(&raw const STACK_GUARD as u64),
        "environ" => {
            // SAFETY: written with the same value every time, before use.
            unsafe { ENVIRON = EMPTY_ENV.as_ptr() as usize };
            Some(&raw const ENVIRON as u64)
        }
        _ => None,
    }
}
