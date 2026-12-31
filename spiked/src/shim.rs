//! Imports that need newlib plus a small adjustment, and stubs that name each
//! function still missing the first time it is called.
use compat::{abi, thread};
use core::ffi::{CStr, c_char, c_void};
use core::fmt::Write as _;
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use nxrs::alloc::{boxed::Box, format, string::String, vec::Vec};

#[allow(clashing_extern_declarations)]
mod c {
    use core::ffi::{c_char, c_void};
    unsafe extern "C" {
        pub fn fopen(path: *const u8, mode: *const c_char) -> *mut c_void;
        pub fn fmemopen(buf: *mut c_void, size: usize, mode: *const c_char) -> *mut c_void;
        pub fn fwrite(p: *const u8, size: usize, n: usize, f: *mut c_void) -> usize;
        pub fn fseek(f: *mut c_void, off: i64, whence: i32) -> i32;
        pub fn vsnprintf(s: *mut u8, n: usize, fmt: *const c_char, ap: *mut c_void) -> i32;
        pub fn vsprintf(s: *mut u8, fmt: *const c_char, ap: *mut c_void) -> i32;
        #[link_name = "__errno"]
        pub fn errno() -> *mut i32;
        pub fn __getreent() -> *mut Reent;
    }
    /// The first fields of newlib's `struct _reent`.
    #[repr(C)]
    pub struct Reent {
        pub errno: i32,
        pub stdin: *mut c_void,
        pub stdout: *mut c_void,
        pub stderr: *mut c_void,
    }
}

const PROC_MEMINFO: &[u8] = b"MemTotal:        3145728 kB\nMemFree:         2097152 kB\nMemAvailable:    2621440 kB\nBuffers:               0 kB\nCached:                0 kB\nSwapCached:            0 kB\nActive:                0 kB\nInactive:              0 kB\nSwapTotal:             0 kB\nSwapFree:              0 kB\n";
const PROC_SELF_STATM: &[u8] = b"786432 131072 0 1 0 131072 0\n";
const PROC_VERSION: &[u8] = b"Linux version 5.10.177-android13-4-00003-g6d1c7ba7fd0f-ab11990036 (build-user@build-host) (Android (8508608, +pgo, +bolt, +lto, -mlgo, based on r487747e) clang version 17.0.2) #1 SMP PREEMPT Tue Jan 1 00:00:00 UTC 2026\n";
const PROC_FILESYSTEMS: &[u8] = b"nodev\tsysfs\nnodev\ttmpfs\nnodev\tbdev\nnodev\tproc\nnodev\tcgroup\nnodev\tcgroup2\nnodev\tdebugfs\nnodev\ttracefs\nnodev\tfuse\nnodev\tconfigfs\nnodev\tsecurityfs\nnodev\tselinuxfs\nnodev\tpstore\nnodev\tmqueue\nnodev\tdnotify\nnodev\tbpf\nnodev\tfunctionfs\n\text4\n\text2\n\text3\n\tf2fs\n\tvfat\n\tfuseblk\n";
const PROC_MOUNTS: &[u8] = b"rootfs / rootfs ro 0 0\ntmpfs /dev tmpfs rw,seclabel,nosuid,relatime,mode=755 0 0\nproc /proc proc rw,nosuid,nodev,noexec,relatime 0 0\nsysfs /sys sysfs ro,seclabel,nosuid,nodev,noexec,relatime 0 0\nselinuxfs /sys/fs/selinux selinuxfs ro,seclabel,relatime 0 0\ntmpfs /mnt tmpfs rw,seclabel,nosuid,nodev,noexec,relatime,mode=755 0 0\ntmpfs /storage tmpfs rw,seclabel,nosuid,nodev,noexec,relatime,mode=755 0 0\n/dev/block/platform/soc/0.f1270000.sdhci/by-name/userdata /data ext4 rw,seclabel,nosuid,nodev,noatime,noauto_da_alloc,discard 0 0\ntmpfs /data/user/0 tmpfs rw,seclabel,nosuid,nodev,noexec,relatime,mode=755 0 0\n";
const PROC_UPTIME: &[u8] = b"12345.67 23456.78\n";
const PROC_LOADAVG: &[u8] = b"0.50 0.40 0.35 1/600 1234\n";
const PROC_CPUINFO: &[u8] = b"processor\t: 0\nBogoMIPS\t: 38.40\nFeatures\t: fp asimd evtstrm aes pmull sha1 sha2 crc32\nCPU implementer\t: 0x41\nCPU architecture: 8\nCPU variant\t: 0x0\nCPU part\t: 0xd07\nCPU revision\t: 0\n\nprocessor\t: 1\nBogoMIPS\t: 38.40\nFeatures\t: fp asimd evtstrm aes pmull sha1 sha2 crc32\nCPU implementer\t: 0x41\nCPU architecture: 8\nCPU variant\t: 0x0\nCPU part\t: 0xd07\nCPU revision\t: 0\n\nprocessor\t: 2\nBogoMIPS\t: 38.40\nFeatures\t: fp asimd evtstrm aes pmull sha1 sha2 crc32\nCPU implementer\t: 0x41\nCPU architecture: 8\nCPU variant\t: 0x0\nCPU part\t: 0xd07\nCPU revision\t: 0\n\nHardware\t: NVIDIA Tegra\n";
const PROC_SELF_STATUS: &[u8] = b"Name:\troblox\nState:\tR (running)\nTgid:\t1\nPid:\t1\nPPid:\t1\nTracerPid:\t0\nUid:\t10000\t10000\t10000\t10000\nGid:\t10000\t10000\t10000\t10000\nFDSize:\t1024\nThreads:\t88\nVmSize:\t1572864 kB\nVmRSS:\t786432 kB\n";
const PROC_SELF_STAT: &[u8] = b"1 (roblox) R 1 1 0 0 -1 4194304 0 0 0 0 0 0 0 0 20 0 88 0 1 1610612736 196608 18446744073709551615 4194304 12582912 5486413120 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0\n";

/// Text files Roblox reads from `/proc`; values look like an Android 13 device.
pub(crate) fn procfs_data(path: &[u8]) -> Option<&'static [u8]> {
    Some(match path {
        b"/proc/meminfo" => PROC_MEMINFO,
        b"/proc/self/statm" => PROC_SELF_STATM,
        b"/proc/version" => PROC_VERSION,
        b"/proc/filesystems" => PROC_FILESYSTEMS,
        b"/proc/mounts" | b"/proc/self/mounts" => PROC_MOUNTS,
        b"/proc/uptime" => PROC_UPTIME,
        b"/proc/loadavg" => PROC_LOADAVG,
        b"/proc/cpuinfo" => PROC_CPUINFO,
        b"/proc/self/status" => PROC_SELF_STATUS,
        b"/proc/self/stat" => PROC_SELF_STAT,
        // Read often. The engine takes a missing file as 0 too, but finding out that
        // it is missing means asking the SD card, and waiting if that is busy.
        b"/proc/self/oom_score" => b"0\n",
        b"/proc/sys/vm/overcommit_memory" => b"0\n",
        b"/proc/sys/kernel/yama/ptrace_scope" => b"1\n",
        _ => return None,
    })
}

/// True for the synthetic `/proc` entries above and for `/proc/*/maps`.
pub(crate) fn is_procfs(path: &[u8]) -> bool {
    procfs_data(path).is_some() || is_maps_path(path)
}

/// Size of a synthetic `/proc` entry, for `stat`.
pub(crate) fn procfs_size(path: &[u8]) -> Option<usize> {
    if let Some(data) = procfs_data(path) {
        Some(data.len())
    } else if is_maps_path(path) {
        Some(maps_snapshot().len())
    } else {
        None
    }
}

fn is_maps_path(path: &[u8]) -> bool {
    let Some(rest) = path.strip_prefix(b"/proc/") else { return false };
    if matches!(rest, b"self/maps" | b"thread-self/maps" | b"1/maps") {
        return true;
    }
    let mut parts = rest.split(|&b| b == b'/');
    let pid = parts.next().unwrap_or(b"");
    let numeric = |s: &[u8]| !s.is_empty() && s.iter().all(u8::is_ascii_digit);
    if !numeric(pid) {
        return false;
    }
    match parts.next() {
        Some(b"maps") => parts.next().is_none(),
        Some(b"task") => {
            numeric(parts.next().unwrap_or(b""))
                && parts.next() == Some(b"maps")
                && parts.next().is_none()
        }
        _ => false,
    }
}

/// Engine ELF regions, absolute addresses, recorded after relocation.
static ENGINE_REGIONS: AtomicPtr<(u64, u64, u32)> = AtomicPtr::new(core::ptr::null_mut());
static ENGINE_REGION_COUNT: AtomicUsize = AtomicUsize::new(0);
static ENGINE_BASE: AtomicU64 = AtomicU64::new(0);

pub(crate) fn set_engine_map(base: u64, regions: &[(u64, u64, u32)]) {
    ENGINE_BASE.store(base, Release);
    let lines: Vec<(u64, u64, u32)> = regions
        .iter()
        .filter(|&&(_, len, _)| len != 0)
        .map(|&(start, len, flags)| (base + start, len, flags))
        .collect();
    let slice: &'static mut [(u64, u64, u32)] = Box::leak(lines.into_boxed_slice());
    ENGINE_REGIONS.store(slice.as_mut_ptr(), Release);
    ENGINE_REGION_COUNT.store(slice.len(), Release);
}

static MAPS_PTR: AtomicPtr<u8> = AtomicPtr::new(core::ptr::null_mut());
static MAPS_LEN: AtomicUsize = AtomicUsize::new(0);
static MAPS_READY: AtomicBool = AtomicBool::new(false);

/// Answer `/proc/self/maps` with the real engine mappings. Roblox reads this
/// through raw syscalls about a minute into a join; failing that read makes
/// the server send disconnect reason 304.
fn maps_snapshot() -> &'static [u8] {
    if MAPS_READY.load(Acquire) {
        let ptr = MAPS_PTR.load(Acquire);
        let len = MAPS_LEN.load(Acquire);
        // SAFETY: the published buffer is leaked and never changed again.
        return unsafe { core::slice::from_raw_parts(ptr, len) };
    }
    struct Line { start: u64, end: u64, perms: [u8; 4], offset: u64, path: &'static [u8] }
    let mut lines: Vec<Line> = Vec::new();
    let ptr = ENGINE_REGIONS.load(Acquire);
    let count = ENGINE_REGION_COUNT.load(Acquire);
    if !ptr.is_null() {
        // SAFETY: set_engine_map published this leaked slice before threads.
        let regions = unsafe { core::slice::from_raw_parts(ptr, count) };
        for &(start, len, flags) in regions {
            let perms = [
                if flags & 4 != 0 { b'r' } else { b'-' },
                if flags & 2 != 0 { b'w' } else { b'-' },
                if flags & 1 != 0 { b'x' } else { b'-' },
                b'p',
            ];
            lines.push(Line {
                start,
                end: start.saturating_add(len),
                perms,
                offset: start.saturating_sub(ENGINE_BASE.load(Acquire)),
                path: b"/switch/spiked/libroblox.so",
            });
        }
    }
    let local = 0u8;
    let sp = (&local as *const u8 as u64) & !0xfff;
    lines.push(Line {
        start: sp.saturating_sub(1 << 20),
        end: sp.saturating_add(0x1000),
        perms: *b"rw-p",
        offset: 0,
        path: b"[stack]",
    });
    lines.sort_unstable_by_key(|l| l.start);
    let mut text = String::new();
    for line in lines {
        let perms = core::str::from_utf8(&line.perms).unwrap_or("----");
        let path = core::str::from_utf8(line.path).unwrap_or("");
        let _ = write!(text, "{:x}-{:x} {} {:08x} fd:05 1001 {path}\n",
            line.start, line.end, perms, line.offset);
    }
    let leaked: &'static mut [u8] = Box::leak(text.into_bytes().into_boxed_slice());
    MAPS_PTR.store(leaked.as_mut_ptr(), Release);
    MAPS_LEN.store(leaked.len(), Release);
    MAPS_READY.store(true, Release);
    // SAFETY: just leaked for the process lifetime.
    unsafe { core::slice::from_raw_parts(leaked.as_ptr(), leaked.len()) }
}

/// `/proc/meminfo` with the arena's real numbers. Every number has the width it
/// has in `PROC_MEMINFO`, so the size reported by `stat` stays right.
unsafe fn open_meminfo() -> *mut c_void {
    let (total, free) = crate::selftest::memory().unwrap_or((0, 0));
    let (total, free) = (total >> 10, free >> 10);
    let text = nxrs::alloc::format!(
        "MemTotal:       {total:8} kB\nMemFree:        {free:8} kB\nMemAvailable:   {free:8} kB\nBuffers:               0 kB\nCached:                0 kB\nSwapCached:            0 kB\nActive:                0 kB\nInactive:              0 kB\nSwapTotal:             0 kB\nSwapFree:              0 kB\n"
    );
    // SAFETY: with no buffer, the stream owns one and frees it on close.
    unsafe {
        let file = c::fmemopen(core::ptr::null_mut(), text.len(), c"w+".as_ptr());
        if !file.is_null() {
            c::fwrite(text.as_ptr().cast(), 1, text.len(), file);
            c::fseek(file, 0, 0);
        }
        file
    }
}

pub(crate) unsafe fn open_procfs(path: &[u8], mode: *const c_char) -> Option<*mut c_void> {
    let data: &'static [u8] = if is_maps_path(path) { maps_snapshot() } else { procfs_data(path)? };
    if mode.is_null() {
        return Some(core::ptr::null_mut());
    }
    // Proc snapshots are read-only and use static buffers so frequent polling
    // does not allocate or retain one buffer per open stream.
    let mode_bytes = unsafe { CStr::from_ptr(mode) }.to_bytes();
    if mode_bytes.first() != Some(&b'r') || mode_bytes.contains(&b'+') {
        set_bionic_errno(13); // EACCES
        return Some(core::ptr::null_mut());
    }
    let file = unsafe {
        if path == b"/proc/meminfo" {
            open_meminfo()
        } else {
            c::fmemopen(data.as_ptr().cast_mut().cast(), data.len(), mode)
        }
    };
    if file.is_null() {
        set_bionic_errno(12); // ENOMEM
    }
    Some(file)
}

fn set_bionic_errno(value: i32) {
    // SAFETY: the calling thread has a Bionic block.
    unsafe { (*thread::current(&crate::HOST)).errno = value };
}

/// Runs a newlib function and copies the error it reports into Bionic's errno.
/// ERANGE and EINVAL, the only ones these set, share their numbers.
fn with_errno<R>(f: impl FnOnce() -> R) -> R {
    let errno = unsafe { c::errno() };
    // SAFETY: newlib's per-thread errno.
    unsafe { *errno = 0 };
    let r = f();
    // SAFETY: as above.
    let e = unsafe { *errno };
    if e != 0 {
        set_bionic_errno(e);
    }
    r
}

macro_rules! number {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty;)*) => {$(
        unsafe extern "C" fn $name($($arg: $ty),*) -> $ret {
            unsafe extern "C" {
                fn $name($($arg: $ty),*) -> $ret;
            }
            // SAFETY: the Android caller's arguments, unchanged.
            with_errno(|| unsafe { $name($($arg),*) })
        }
    )*
    fn number(name: &str) -> Option<u64> {
        match name {
            $(stringify!($name) => Some($name as *const () as u64),)*
            _ => None,
        }
    }};
}

number! {
    strtol(s: *const c_char, end: *mut *mut c_char, base: i32) -> i64;
    strtoll(s: *const c_char, end: *mut *mut c_char, base: i32) -> i64;
    strtoul(s: *const c_char, end: *mut *mut c_char, base: i32) -> u64;
    strtoull(s: *const c_char, end: *mut *mut c_char, base: i32) -> u64;
    strtoimax(s: *const c_char, end: *mut *mut c_char, base: i32) -> i64;
    strtoumax(s: *const c_char, end: *mut *mut c_char, base: i32) -> u64;
    strtod(s: *const c_char, end: *mut *mut c_char) -> f64;
    strtof(s: *const c_char, end: *mut *mut c_char) -> f32;
    wcstol(s: *const u32, end: *mut *mut u32, base: i32) -> i64;
    wcstoul(s: *const u32, end: *mut *mut u32, base: i32) -> u64;
    wcstod(s: *const u32, end: *mut *mut u32) -> f64;
}

/// Android paths that start with `/` land on the SD card.
unsafe extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> *mut c_void {
    // SAFETY: NUL-terminated, from the caller.
    let path = unsafe { CStr::from_ptr(path) }.to_bytes();
    if let Some(file) = unsafe { open_procfs(path, mode) } {
        return file;
    }
    let path = &compat::path::normalize(path)[..];
    let prefix: &[u8] = if path.first() == Some(&b'/') { b"sdmc:" } else { b"" };
    let mut stack_full = [0u8; 0x308];
    let mut heap_full = Vec::new();
    let full_ptr = if prefix.len() + path.len() < stack_full.len() {
        stack_full[..prefix.len()].copy_from_slice(prefix);
        stack_full[prefix.len()..prefix.len() + path.len()].copy_from_slice(path);
        stack_full[prefix.len() + path.len()] = 0;
        stack_full.as_ptr()
    } else {
        heap_full.reserve_exact(prefix.len() + path.len() + 1);
        heap_full.extend_from_slice(prefix);
        heap_full.extend_from_slice(path);
        heap_full.push(0);
        heap_full.as_ptr()
    };
    // SAFETY: both strings are NUL terminated.
    let file = crate::slow::path("open", path, || unsafe { c::fopen(full_ptr, mode) });
    crate::slow::opened(file, path);
    if file.is_null() {
        set_bionic_errno(2); // ENOENT
        crate::trace::file("fopen", path, format_args!("failed"));
    } else {
        let mode_bytes = unsafe { CStr::from_ptr(mode) }.to_bytes();
        // Not append modes: a log's last lines would sit in the buffer in a crash.
        let read_only = mode_bytes.first() == Some(&b'r') && !mode_bytes.contains(&b'+');
        if mode_bytes.first() == Some(&b'w') || read_only {
            unsafe extern "C" {
                fn setvbuf(f: *mut c_void, buf: *mut u8, mode: i32, size: usize) -> i32;
            }
            // SAFETY: a fresh stream; 0 is _IOFBF and stdio owns the buffer.
            unsafe { setvbuf(file, core::ptr::null_mut(), 0, 0x10000) };
        }
        crate::trace::file("fopen", path, format_args!("ok"));
    }
    file
}

unsafe extern "C" {
    #[link_name = "fclose"]
    fn newlib_fclose(file: *mut c_void) -> i32;
}

unsafe extern "C" fn fclose(file: *mut c_void) -> i32 {
    crate::host::forget_stream(file);
    // SAFETY: the caller's stream.
    unsafe { newlib_fclose(file) }
}

unsafe extern "C" fn fileno(file: *mut c_void) -> i32 {
    if let Some(i) = STREAMS.iter().position(|s| s.load(Relaxed) == file as usize) {
        return i as i32;
    }
    let fd = crate::host::stream_fd(file);
    if fd < 0 {
        set_bionic_errno(-fd);
        return -1;
    }
    fd
}

/// Returns the stream the descriptor already has.
unsafe extern "C" fn fdopen(fd: i32, _mode: *const c_char) -> *mut c_void {
    crate::host::fd_stream(fd).unwrap_or_else(|| {
        set_bionic_errno(9); // EBADF
        core::ptr::null_mut()
    })
}

// An AArch64 `va_list` argument is passed as a pointer, so it can be forwarded.
unsafe extern "C" fn vsnprintf_chk(
    s: *mut u8, n: usize, _flags: i32, _len: usize, fmt: *const c_char, ap: *mut c_void,
) -> i32 {
    // SAFETY: forwarded from the caller.
    unsafe { c::vsnprintf(s, n, fmt, ap) }
}

unsafe extern "C" fn vsprintf_chk(
    s: *mut u8, _flags: i32, _len: usize, fmt: *const c_char, ap: *mut c_void,
) -> i32 {
    // SAFETY: forwarded from the caller.
    unsafe { c::vsprintf(s, fmt, ap) }
}

/// The variables `stdin`, `stdout` and `stderr`.
pub static STREAMS: [AtomicUsize; 3] = [const { AtomicUsize::new(0) }; 3];

pub fn init_streams() {
    // SAFETY: the calling thread's reent structure.
    let r = unsafe { &*c::__getreent() };
    for (slot, file) in STREAMS.iter().zip([r.stdin, r.stdout, r.stderr]) {
        slot.store(file as usize, Relaxed);
    }
}

pub fn stream(index: usize) -> *mut c_void {
    STREAMS[index].load(Relaxed) as *mut c_void
}

/// Names that are a plain function under another name. The extra argument
/// (a locale, or a buffer size for fortified calls) is simply ignored.
fn alias(name: &str) -> Option<&str> {
    Some(match name {
        "__open_2" => "open",
        "__read_chk" => "read",
        "__write_chk" => "write",
        "__fread_chk" => "fread",
        "__strncpy_chk2" => "strncpy",
        "__sendto_chk" => return None,
        _ => name.strip_suffix("_l")?,
    })
}

/// Every import that has an implementation.
pub fn known(name: &str) -> Option<u64> {
    let own = match name {
        "fopen" => Some(fopen as *const () as u64),
        "fclose" => Some(fclose as *const () as u64),
        "fileno" => Some(fileno as *const () as u64),
        "fdopen" => Some(fdopen as *const () as u64),
        "__vsnprintf_chk" => Some(vsnprintf_chk as *const () as u64),
        "__vsprintf_chk" => Some(vsprintf_chk as *const () as u64),
        "stdin" => Some(STREAMS[0].as_ptr() as u64),
        "stdout" => Some(STREAMS[1].as_ptr() as u64),
        "stderr" => Some(STREAMS[2].as_ptr() as u64),
        "optind" => Some(newlib_variable(0)),
        "optarg" => Some(newlib_variable(1)),
        _ => None,
    };
    own.or_else(|| crate::network::resolve(name))
        .or_else(|| crate::audio::resolve(name))
        .or_else(|| crate::android::resolve(name))
        .or_else(|| crate::files::resolve(name))
        .or_else(|| compat::resolve(name))
        .or_else(|| number(name))
        .or_else(|| crate::newlib::resolve(name))
}

pub fn native_errno() -> i32 {
    unsafe { *c::errno() }
}

fn newlib_variable(which: usize) -> u64 {
    unsafe extern "C" {
        static mut optind: i32;
        static mut optarg: *mut u8;
    }
    if which == 0 { &raw const optind as u64 } else { &raw const optarg as u64 }
}

pub fn resolve(name: &str) -> Option<u64> {
    known(name).or_else(|| known(alias(name)?))
}

// --- Stubs for missing imports -------------------------------------------

pub const STUB: usize = 24;

struct Missing {
    name: String,
    called: AtomicBool,
}

static mut MISSING: Vec<Missing> = Vec::new();

/// Writes a stub for one missing import into `area` (which will be executable
/// at `area_at`) and returns its address. Single threaded, before any call.
pub fn stub(name: &str, area: &mut [u8], area_at: u64) -> Option<u64> {
    // SAFETY: only the loading thread appends, before Android code runs.
    let list = unsafe { &mut *(&raw mut MISSING) };
    let index = list.len();
    let at = index * STUB;
    let slot = area.get_mut(at..at + STUB)?;
    // movz x0, #index; ldr x16, #12; br x16; nop; .quad on_missing
    let code = [0xD280_0000u32 | ((index as u32 & 0xFFFF) << 5), 0x5800_0070, 0xD61F_0200, 0xD503_201F];
    for (dst, word) in slot.chunks_exact_mut(4).zip(code) {
        dst.copy_from_slice(&word.to_le_bytes());
    }
    // The literal is 12 bytes after the `ldr` at offset 4.
    slot[16..24].copy_from_slice(&(on_missing as *const () as u64).to_le_bytes());
    list.push(Missing { name: String::from(name), called: AtomicBool::new(false) });
    Some(area_at + at as u64)
}

extern "C" fn on_missing(index: usize) -> u64 {
    // SAFETY: the list no longer changes once code runs.
    if let Some(m) = unsafe { &*(&raw const MISSING) }.get(index) {
        if !m.called.swap(true, Relaxed) {
            crate::log::line(&format!("MISSING import called: {}", m.name));
        }
    }
    0
}

/// Gives the runtime to `compat` and routes patched system calls to it.
pub fn install(runtime: &'static abi::Runtime) {
    abi::install(runtime);
    init_streams();
}
