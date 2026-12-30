//! `compat::Host` on libnx.
use compat::{Host, Wait};
use core::arch::asm;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering::*};
use nxrs::alloc::{boxed::Box, vec::Vec};
use nxrs_sys as sys;

unsafe extern "C" {
    fn clock_gettime(id: i32, out: *mut [i64; 2]) -> i32;
    fn fopen(path: *const u8, mode: *const u8) -> *mut c_void;
    fn fread(buf: *mut u8, size: usize, n: usize, f: *mut c_void) -> usize;
    fn fwrite(buf: *const u8, size: usize, n: usize, f: *mut c_void) -> usize;
    fn fclose(f: *mut c_void) -> i32;
    fn fseek(f: *mut c_void, off: i64, whence: i32) -> i32;
    fn ftell(f: *mut c_void) -> i64;
    fn feof(f: *mut c_void) -> i32;
}

struct Native {
    thread: sys::Thread,
    entry: Option<Box<dyn FnOnce() + Send>>,
    done: AtomicU32,
}

pub static SPAWNED: AtomicU32 = AtomicU32::new(0);
/// Time spent in file reads and writes, and bytes written.
pub static DISK_US: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
pub static DISK_WRITTEN: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// Runs a disk operation and adds up how long it took.
pub fn timed<R>(run: impl FnOnce() -> R) -> R {
    // SAFETY: reads a counter.
    let start = unsafe { sys::svcGetSystemTick() };
    let result = run();
    // SAFETY: as above.
    let ticks = unsafe { sys::svcGetSystemTick() } - start;
    DISK_US.fetch_add(ticks * 5 / 96, core::sync::atomic::Ordering::Relaxed);
    result
}

pub struct Switch {
    lock: compat::sync::Mutex,
    threads: core::cell::UnsafeCell<Vec<Box<Native>>>,
    next_core: AtomicU32,
}

// SAFETY: `threads` is only touched while `lock` is held.
unsafe impl Sync for Switch {}

unsafe extern "C" fn trampoline(arg: *mut c_void) {
    // SAFETY: `arg` is the boxed `Native`, which outlives the thread.
    let native = unsafe { &mut *arg.cast::<Native>() };
    if let Some(entry) = native.entry.take() {
        entry();
    }
    native.done.store(1, Release);
}

unsafe extern "C" {
    fn setvbuf(f: *mut c_void, buf: *mut u8, mode: i32, size: usize) -> i32;
}

/// A futex, not a spin lock: a preempted holder would otherwise leave the other
/// cores spinning until it ran again.
static FILE_LOCK: compat::sync::Mutex = compat::sync::Mutex::new();

fn file_lock() {
    FILE_LOCK.lock(&crate::HOST, 0);
}

fn file_unlock() {
    FILE_LOCK.unlock(&crate::HOST, 0);
}

static mut FILES: [Option<*mut c_void>; 256] = [None; 256];
static mut INODES: [u64; 256] = [0; 256];
/// Descriptor holds a fake `/proc` file.
static mut PROCFS: [bool; 256] = [false; 256];

/// Sentinel stream values for virtual devices that have no `FILE*`.
const DEV_URANDOM: *mut c_void = 1 as *mut c_void;
const DEV_NULL: *mut c_void = 2 as *mut c_void;

fn file_slot(fd: u64) -> Option<*mut c_void> {
    if fd < 3 || fd >= 259 {
        return None;
    }
    let base = core::ptr::addr_of!(FILES) as *const Option<*mut c_void>;
    unsafe { *base.add((fd - 3) as usize) }
}

/// Sizes of open files, for while the file system refuses a second open.
static SIZES: [core::sync::atomic::AtomicI64; 256] =
    [const { core::sync::atomic::AtomicI64::new(0) }; 256];

pub fn open_size(inode: u64) -> Option<i64> {
    (3..259u64)
        .filter(|&fd| file_slot(fd).is_some_and(|fp| fp as usize > 2) && file_inode(fd as i64) == inode)
        .map(|fd| SIZES[(fd - 3) as usize].load(Relaxed))
        .max()
}

pub fn file_inode(fd: i64) -> u64 {
    if fd < 3 || fd >= 259 {
        return 0;
    }
    unsafe {
        let base = core::ptr::addr_of!(INODES) as *const u64;
        *base.add((fd - 3) as usize)
    }
}

fn set_file_inode(fd: u64, value: u64) {
    if fd >= 3 && fd < 259 {
        unsafe {
            let base = core::ptr::addr_of_mut!(INODES) as *mut u64;
            *base.add((fd - 3) as usize) = value;
        }
    }
}

fn set_fd_proc(fd: u64, value: bool) {
    if fd >= 3 && fd < 259 {
        unsafe {
            let base = core::ptr::addr_of_mut!(PROCFS) as *mut bool;
            *base.add((fd - 3) as usize) = value;
        }
    }
}

/// True when `fd` is one of the fake `/proc` files.
pub fn fd_is_proc(fd: i64) -> bool {
    if fd < 3 || fd >= 259 {
        return false;
    }
    unsafe {
        let base = core::ptr::addr_of!(PROCFS) as *const bool;
        *base.add((fd - 3) as usize)
    }
}

fn set_file_slot(fd: u64, value: Option<*mut c_void>) {
    if fd >= 3 && fd < 259 {
        unsafe {
            let base = core::ptr::addr_of_mut!(FILES) as *mut Option<*mut c_void>;
            *base.add((fd - 3) as usize) = value;
        }
    }
}

fn find_free_slot() -> Option<u64> {
    for i in 0..256 {
        unsafe {
            let base = core::ptr::addr_of!(FILES) as *const Option<*mut c_void>;
            if (*base.add(i)).is_none() {
                return Some((i + 3) as u64);
            }
        }
    }
    None
}

pub fn truncate(fd: u64, len: i64) -> bool {
    unsafe extern "C" {
        fn fflush(f: *mut c_void) -> i32;
        fn fileno(f: *mut c_void) -> i32;
        fn ftruncate(fd: i32, len: i64) -> i32;
    }
    file_lock();
    let fp = file_slot(fd);
    file_unlock();
    match fp {
        Some(fp) if fp != DEV_NULL && fp != DEV_URANDOM => {
            let done = crate::ramfs::truncate(fp, len)
                .unwrap_or_else(|| unsafe { fflush(fp) == 0 && ftruncate(fileno(fp), len) == 0 });
            if done {
                SIZES[(fd - 3) as usize].store(len, Relaxed);
            }
            done
        }
        _ => false,
    }
}

/// The descriptor for a stdio stream, allocating one on first use (`fileno`).
pub fn stream_fd(fp: *mut c_void) -> i32 {
    file_lock();
    let fd = (3..259)
        .find(|&fd| file_slot(fd) == Some(fp))
        .or_else(|| {
            let fd = find_free_slot()?;
            set_file_slot(fd, Some(fp));
            Some(fd)
        });
    file_unlock();
    fd.map_or(-24, |fd| fd as i32) // EMFILE
}

/// The stream behind a descriptor, for `fdopen`.
pub fn fd_stream(fd: i32) -> Option<*mut c_void> {
    file_lock();
    let fp = file_slot(fd as u64).filter(|&fp| fp as usize > 2);
    file_unlock();
    fp
}

/// Called when a stream is closed through stdio.
pub fn forget_stream(fp: *mut c_void) {
    file_lock();
    for fd in 3..259 {
        if file_slot(fd) == Some(fp) {
            set_file_slot(fd, None);
            set_file_inode(fd, 0);
        }
    }
    file_unlock();
}


pub fn path_inode(path: &[u8]) -> u64 {
    // A stable, deterministic inode for a path. SQLite compares st_ino to
    // detect renames, so it must not change between calls.
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in path {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    if hash == 0 { 1 } else { hash }
}

impl Switch {
    /// Registers of the main thread (index 0) and of every thread the engine
    /// started, each paused just long enough to read them.
    pub fn sample_threads(&self, main_thread: sys::Handle) -> Vec<(sys::Handle, u64, sys::ThreadContext)> {
        // SAFETY: only reads the loader configuration.
        if !unsafe { sys::envIsSyscallHinted(0x32) && sys::envIsSyscallHinted(0x33) } {
            return Vec::new();
        }
        let mut handles = Vec::with_capacity(512);
        handles.push(main_thread);
        // Never wait here: the holder may be the thing that is stuck.
        if self.lock.try_lock(u32::MAX) == 0 {
            // SAFETY: the lock is held.
            let threads = unsafe { &*self.threads.get() };
            handles.extend(
                threads
                    .iter()
                    .filter(|t| t.done.load(Acquire) == 0)
                    .map(|t| t.thread.handle)
                    .take(511),
            );
            self.lock.unlock(self, u32::MAX);
        }
        let mut out = Vec::with_capacity(handles.len());
        for handle in handles {
            // SAFETY: zero is a valid context. Nothing is allocated or locked
            // while the thread is paused.
            unsafe {
                let mut ctx: sys::ThreadContext = core::mem::zeroed();
                if sys::svcSetThreadActivity(handle, sys::ThreadActivity_ThreadActivity_Paused) != 0
                {
                    continue;
                }
                let got = sys::svcGetThreadContext3(&mut ctx, handle);
                sys::svcSetThreadActivity(handle, sys::ThreadActivity_ThreadActivity_Runnable);
                let mut ticks = 0;
                // Time this thread has run, on all cores. [13.0.0+]
                sys::svcGetInfo(&mut ticks, sys::InfoType_InfoType_ThreadTickCount, handle, u64::MAX);
                if got == 0 {
                    out.push((handle, ticks, ctx));
                }
            }
        }
        out
    }

    pub const fn new() -> Self {
        Self {
            lock: compat::sync::Mutex::new(),
            threads: core::cell::UnsafeCell::new(Vec::new()),
            next_core: AtomicU32::new(0),
        }
    }
}

impl Host for Switch {
    fn wait(&self, addr: &AtomicU32, expected: u32, ns: Option<u64>) -> Wait {
        let ns = ns.map_or(-1, |n| n.min(i64::MAX as u64) as i64);
        // SAFETY: a live, aligned word.
        let rc = unsafe {
            sys::svcWaitForAddress(
                addr.as_ptr().cast(),
                sys::ArbitrationType_ArbitrationType_WaitIfEqual,
                i64::from(expected as i32),
                ns,
            )
        };
        match rc {
            0 => Wait::Woken,
            0xEA01 => Wait::TimedOut,
            _ => Wait::Mismatch,
        }
    }

    fn wake(&self, addr: &AtomicU32, count: u32) {
        let count = i32::try_from(count).unwrap_or(-1);
        // SAFETY: a live, aligned word.
        unsafe {
            sys::svcSignalToAddress(
                addr.as_ptr().cast(),
                sys::SignalType_SignalType_Signal,
                0,
                count,
            )
        };
    }

    fn monotonic_ns(&self) -> u64 {
        // The system counter runs at 19.2 MHz.
        // SAFETY: reads a counter.
        // 64 bits last for decades here; 128-bit division is far slower.
        let ticks = unsafe { sys::svcGetSystemTick() };
        ticks * 625 / 12
    }

    fn realtime_ns(&self) -> u64 {
        let mut t = [0i64; 2];
        // SAFETY: newlib's timespec is two 64-bit fields; 1 is CLOCK_REALTIME.
        unsafe { clock_gettime(1, &mut t) };
        t[0] as u64 * 1_000_000_000 + t[1] as u64
    }

    fn sleep_ns(&self, ns: u64) {
        // SAFETY: no preconditions.
        unsafe { sys::svcSleepThread(ns.min(i64::MAX as u64) as i64) };
    }

    fn thread_pointer(&self) -> u64 {
        let value;
        // SAFETY: TPIDR_EL0 is a user register; libnx uses TPIDRRO_EL0.
        unsafe { asm!("mrs {}, tpidr_el0", out(reg) value) };
        value
    }

    fn set_thread_pointer(&self, value: u64) {
        // SAFETY: as above.
        unsafe { asm!("msr tpidr_el0, {}", in(reg) value) };
    }

    fn spawn(&self, stack: usize, entry: Box<dyn FnOnce() + Send>) -> bool {
        let mut native = Box::new(Native {
            // SAFETY: threadCreate fills this plain C struct.
            thread: unsafe { core::mem::zeroed() },
            entry: Some(entry),
            done: AtomicU32::new(0),
        });
        let arg = (&raw mut *native).cast();
        // Spread over the three application cores. 0x3B is preemptive.
        let core = (self.next_core.fetch_add(1, Relaxed) % 3) as i32;
        // SAFETY: the box has a stable address and lives in `threads`.
        let started = unsafe {
            sys::threadCreate(
                &mut native.thread,
                Some(trampoline),
                arg,
                core::ptr::null_mut(),
                stack as _,
                0x3B,
                core,
            ) == 0
                // Preferred core as before, but let Horizon move it to any of the three.
                && { sys::svcSetThreadCoreMask(native.thread.handle, core, 0b111); true }
                && sys::threadStart(&mut native.thread) == 0
        };
        if started {
            SPAWNED.fetch_add(1, Relaxed);
        } else {
            crate::log::line("spawn failed");
        }
        if !started {
            return false;
        }
        self.lock.lock(self, 0);
        // SAFETY: the lock is held.
        let threads = unsafe { &mut *self.threads.get() };
        // Free threads that have finished since the last spawn.
        threads.retain_mut(|t| {
            let done = t.done.load(Acquire) != 0;
            if done {
                // SAFETY: the thread has left its entry function.
                unsafe {
                    sys::threadWaitForExit(&mut t.thread);
                    sys::threadClose(&mut t.thread);
                }
            }
            !done
        });
        threads.push(native);
        self.lock.unlock(self, 0);
        true
    }

    fn random(&self, out: &mut [u8]) {
        // SAFETY: a writable slice.
        unsafe { sys::randomGet(out.as_mut_ptr().cast(), out.len() as _) };
    }

    fn terminate(&self, why: &str) -> ! {
        crate::log::line(why);
        // Visible as a crash, so nothing runs on with corrupted state.
        // SAFETY: stops the process.
        unsafe { asm!("brk #1", options(noreturn)) }
    }

    fn log(&self, line: &str) {
        crate::log::line(line);
    }

    fn poll_sockets(&self, fds: &mut [compat::events::PollFd]) {
        let (index, mut raw): (Vec<usize>, Vec<sys::pollfd>) = fds
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let fd = crate::network::raw_fd(p.fd)?;
                Some((i, sys::pollfd { fd, events: p.events, revents: 0 }))
            })
            .unzip();
        if raw.is_empty() {
            return;
        }
        // SAFETY: a valid array of that length, and no waiting.
        let n = unsafe { sys::bsdPoll(raw.as_mut_ptr(), raw.len() as _, 0) };
        for (&i, answer) in index.iter().zip(&raw) {
            let p = &mut fds[i];
            p.revents = if n > 0 { answer.revents } else { 0 };
            let result = if n < 0 { -1 } else { i64::from(p.revents) };
            crate::network::trace_poll(p.fd, p.events as u32, result);
        }
    }

    fn socket_fcntl(&self, fd: i32, command: i32, arg: u64) -> Option<i32> {
        let raw = crate::network::raw_fd(fd)?;
        // SAFETY: F_GETFL and F_SETFL take an integer.
        Some(unsafe { sys::bsdFcntl(raw, command, arg as i32) })
    }

    fn open_file(&self, path: *const u8, flags: u32, _mode: u32) -> i64 {
        // Virtual devices handled before the sdmc: prefix logic.
        if !path.is_null() {
            let mut tmp = [0u8; 64];
            let mut ti = 0;
            let mut p = path;
            while ti + 1 < tmp.len() {
                let c = unsafe { *p };
                if c == 0 { break; }
                tmp[ti] = c;
                ti += 1;
                p = unsafe { p.add(1) };
            }
            tmp[ti] = 0;
            let name = &tmp[..ti];
            if crate::shim::is_procfs(name) {
                if flags & 3 != 0 {
                    return -13; // EACCES; proc snapshots are read-only.
                }
                let Some(fp) = (unsafe { crate::shim::open_procfs(name, b"rb\0".as_ptr().cast()) }) else {
                    return -2;
                };
                if fp.is_null() {
                    return -12;
                }
                file_lock();
                let slot = find_free_slot();
                if let Some(fd) = slot {
                    set_file_slot(fd, Some(fp));
                    set_file_inode(fd, path_inode(name));
                    set_fd_proc(fd, true);
                }
                file_unlock();
                return slot.map(|fd| fd as i64).unwrap_or_else(|| {
                    unsafe { fclose(fp) };
                    -12
                });
            }
            let dev = if name == b"/dev/urandom" || name == b"/dev/random" {
                Some(DEV_URANDOM)
            } else if name == b"/dev/null" {
                Some(DEV_NULL)
            } else {
                None
            };
            if let Some(dev) = dev {
                file_lock();
                let slot = find_free_slot();
                if let Some(fd) = slot {
                    set_file_slot(fd, Some(dev));
                }
                file_unlock();
                return match slot {
                    Some(fd) => fd as i64,
                    None => -12,
                };
            }
        }
        const O_DIRECTORY: u32 = 0x4000;
        if flags & O_DIRECTORY != 0 {
            file_lock();
            let slot = find_free_slot();
            if let Some(fd) = slot {
                set_file_slot(fd, Some(DEV_NULL));
                // Stable inode is filled in by the caller's path stat; use a
                // hash of the requested path so SQLite sees a consistent inode.
                let mut tmp = [0u8; 64];
                let mut ti = 0usize;
                let mut p = path;
                while ti + 1 < tmp.len() {
                    let c = unsafe { *p };
                    if c == 0 { break; }
                    tmp[ti] = c;
                    ti += 1;
                    p = unsafe { p.add(1) };
                }
                tmp[ti] = 0;
                let name = &tmp[..ti];
                set_file_inode(slot.unwrap(), path_inode(name));
            }
            file_unlock();
            return slot.map(|fd| fd as i64).unwrap_or(-12);
        }
        if path.is_null() {
            return -22;
        }
        // SAFETY: a NUL-terminated path from the caller.
        let raw = unsafe { core::ffi::CStr::from_ptr(path.cast()) }.to_bytes();
        let clean = compat::path::normalize(raw);
        let mut full = Vec::from(if clean.first() == Some(&b'/') { &b"sdmc:"[..] } else { b"" });
        full.extend_from_slice(&clean);
        full.push(0);

        // Linux open flags: what exists decides how stdio must open it.
        let writable = flags & 3 != 0;
        let (create, exclusive, truncate, append) =
            (flags & 0x40 != 0, flags & 0x80 != 0, flags & 0x200 != 0, flags & 0x400 != 0);
        // SAFETY: NUL-terminated strings throughout.
        let open = |mode: &core::ffi::CStr| unsafe { fopen(full.as_ptr(), mode.as_ptr().cast()) };
        // Ask the file system instead of opening: a second open fails while the
        // file is held for writing, and "w+b" would then be chosen for it.
        // SAFETY: a NUL-terminated path.
        let kind = unsafe { crate::files::sd_path(path.cast()) }.and_then(|p| crate::files::kind(&p));
        let exists = kind.is_some();
        // SQLite opens directories without O_DIRECTORY to sync them.
        if kind == Some(true) && !writable {
            file_lock();
            let slot = find_free_slot();
            if let Some(fd) = slot {
                set_file_slot(fd, Some(DEV_NULL));
                set_file_inode(fd, path_inode(&clean));
            }
            file_unlock();
            return slot.map_or(-24, |fd| fd as i64);
        }
        if exists && create && exclusive {
            return -17; // EEXIST
        }
        if !exists && !create {
            crate::trace::file("open", &clean, format_args!("not found (flags {flags:#x})"));
            return -2;
        }
        let ram = crate::ramfs::handles(&clean);
        let fp = if ram {
            crate::ramfs::open(&clean, create, truncate)
        } else {
            match (writable, exists && !truncate) {
            (false, true) => open(c"rb"),
            (true, true) if append => open(c"a+b"),
            (true, true) => open(c"r+b"),
            // New or truncated; readable too, so O_RDWR works.
            _ => open(c"w+b"),
            }
        };
        if fp.is_null() {
            crate::log::line(&nxrs::alloc::format!("open failed (flags {flags:#x}) {}", nxrs::alloc::string::String::from_utf8_lossy(&clean)));
            return -13;
        }
        if !ram && (!writable || !exists || truncate) {
            // Before any I/O: 64 KiB per read request instead of newlib's default.
            // SAFETY: a fresh stream; 0 is _IOFBF and stdio owns the buffer.
            unsafe { setvbuf(fp, core::ptr::null_mut(), 0, 0x10000) };
        }
        let size = unsafe {
            fseek(fp, 0, 2);
            let size = ftell(fp);
            fseek(fp, 0, 0);
            size
        };
        crate::trace::file("open", &clean, format_args!("{size} bytes (flags {flags:#x})"));
        let fd = stream_fd(fp);
        if fd >= 0 {
            SIZES[fd as usize - 3].store(size as i64, Relaxed);
            set_file_inode(fd as u64, path_inode(&clean));
        } else {
            unsafe { fclose(fp) };
        }
        i64::from(fd)
    }

    fn statfs(&self, path: *const u8, buf: *mut u8) -> i32 {
        // SAFETY: the caller passes a path and a `struct statfs`.
        if unsafe { crate::files::statfs(path.cast(), buf.cast()) } == 0 {
            0
        } else {
            compat::abi::errno()
        }
    }

    fn fstatfs(&self, fd: i32, buf: *mut u8) -> i32 {
        // SAFETY: the caller passes a descriptor and a `struct statfs`.
        if unsafe { crate::files::fstatfs(fd, buf.cast()) } == 0 {
            0
        } else {
            compat::abi::errno()
        }
    }

    fn close_file(&self, fd: u64) -> i32 {
        if let Some(raw) = crate::network::take_fd(fd as i32) {
            crate::network::trace("close", fd as i32, 0, 0);
            return unsafe { nxrs_sys::bsdClose(raw) };
        }
        file_lock();
        match file_slot(fd) {
            Some(fp) => {
                set_file_slot(fd, None);
                set_file_inode(fd, 0);
                set_fd_proc(fd, false);
                file_unlock();
                if fp == DEV_URANDOM || fp == DEV_NULL {
                    0
                } else {
                    unsafe { fclose(fp) }
                }
            }
            None => {
                file_unlock();
                -9 // EBADF
            }
        }
    }

    fn read_file(&self, fd: u64, buf: *mut u8, len: usize) -> i64 {
        if crate::network::raw_fd(fd as i32).is_some() {
            return unsafe { crate::network::receive(fd as i32, buf, len) };
        }
        file_lock();
        let fp = match file_slot(fd) {
            Some(fp) => fp,
            None => {
                file_unlock();
                return -9;
            }
        };
        file_unlock();
        if buf.is_null() { return -22; }
        if fp == DEV_URANDOM {
            // SAFETY: the caller provides `len` writable bytes.
            let out = unsafe { core::slice::from_raw_parts_mut(buf, len) };
            self.random(out);
            return len as i64;
        }
        if fp == DEV_NULL {
            return 0;
        }
        let n = timed(|| unsafe { fread(buf, 1, len, fp) });
        if n == 0 {
            0
        } else {
            n as i64
        }
    }

    fn write_file(&self, fd: u64, buf: *const u8, len: usize) -> i64 {
        if crate::network::raw_fd(fd as i32).is_some() {
            return unsafe { crate::network::transmit(fd as i32, buf, len) };
        }
        file_lock();
        let fp = match file_slot(fd) {
            Some(fp) => fp,
            None => {
                file_unlock();
                return -9;
            }
        };
        file_unlock();
        if buf.is_null() { return -22; }
        if fp == DEV_NULL || fp == DEV_URANDOM {
            return len as i64;
        }
        let n = timed(|| unsafe { fwrite(buf, 1, len, fp) });
        DISK_WRITTEN.fetch_add(n as u64, Relaxed);
        // SAFETY: the same live stream.
        SIZES[(fd - 3) as usize].fetch_max(unsafe { ftell(fp) } as i64, Relaxed);
        if n != len {
            crate::trace::file("write", b"", format_args!("fd={fd} short {n}/{len}"));
        }
        n as i64
    }

    fn seek_file(&self, fd: u64, off: i64, whence: i32) -> i64 {
        file_lock();
        let fp = match file_slot(fd) {
            Some(fp) => fp,
            None => {
                file_unlock();
                return -9;
            }
        };
        file_unlock();
        if fp == DEV_URANDOM || fp == DEV_NULL {
            return 0;
        }
        if unsafe { fseek(fp, off, whence) } != 0 {
            return -22;
        }
        unsafe { ftell(fp) }
    }

}
