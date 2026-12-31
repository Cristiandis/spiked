//! The long tail of POSIX. Things that are safely ignored succeed; things that
//! are not there yet fail properly, so the caller takes its error path instead
//! of treating 0 as a valid descriptor.
#![allow(non_snake_case)]

use crate::abi::{kernel, rt, set_errno};
use crate::events;
use crate::{ENOSYS, EPERM};
use core::ffi::{CStr, c_char};

fn unsupported(name: &str) -> i32 {
    rt().host.log(&alloc::format!("unsupported: {name}"));
    set_errno(ENOSYS);
    -1
}

/// `getaddrinfo`'s "non-recoverable failure".
const EAI_FAIL: i32 = 4;

#[repr(C)]
pub struct Mallinfo([u64; 10]);


exports! {
    // No signals.
    sigaction(_n: i32, _new: u64, _old: u64) -> i32 { 0 }
    signal(_n: i32, _handler: u64) -> u64 { 0 }
    sigemptyset(set: *mut u64) -> i32 { unsafe { set.write(0) }; 0 }
    sigfillset(set: *mut u64) -> i32 { unsafe { set.write(u64::MAX) }; 0 }
    pthread_sigmask(_how: i32, _new: u64, _old: u64) -> i32 { 0 }
    sigaltstack(_new: u64, _old: u64) -> i32 { 0 }
    raise(_n: i32) -> i32 { rt().host.terminate("raise()") }
    _Exit(_code: i32) -> () { rt().host.terminate("_Exit()") }

    // Scheduling is left to Horizon.
    pthread_setname_np(_t: u64, _name: u64) -> i32 { 0 }
    pthread_getschedparam(_t: u64, policy: *mut i32, priority: *mut i32) -> i32 {
        unsafe { policy.write(0); priority.write(0) };
        0
    }
    pthread_setschedparam(_t: u64, _policy: i32, _param: u64) -> i32 { 0 }
    sched_getscheduler(_pid: u32) -> i32 { 0 }
    sched_setscheduler(_pid: u32, _policy: i32, _param: u64) -> i32 { 0 }
    sched_getparam(_pid: u32, priority: *mut i32) -> i32 { unsafe { priority.write(0) }; 0 }
    sched_get_priority_min(_policy: i32) -> i32 { 0 }
    sched_get_priority_max(_policy: i32) -> i32 { 0 }
    getpriority(_which: i32, _who: u32) -> i32 { 0 }
    // The engine uses it for its audio threads, always on the calling thread.
    setpriority(which: i32, who: u32, priority: i32) -> i32 {
        if which == 0 && who == 0 {
            rt().host.set_nice(priority);
        }
        0
    }
    mlock(_a: u64, _len: u64) -> i32 { 0 }
    msync(_a: u64, _len: u64, _flags: i32) -> i32 { 0 }
    fchmod(_fd: i32, _mode: u32) -> i32 { 0 }
    fchown(_fd: i32, _uid: u32, _gid: u32) -> i32 { 0 }

    // There is only one process.
    fork() -> i32 { set_errno(EPERM); -1 }
    waitpid(_pid: i32, _status: u64, _options: i32) -> i32 { unsupported("waitpid") }
    execv(_path: u64, _argv: u64) -> i32 { unsupported("execv") }
    execve(_path: u64, _argv: u64, _env: u64) -> i32 { unsupported("execve") }
    system(_command: u64) -> i32 { unsupported("system") }
    ptrace(_request: i32, _pid: i32, _addr: u64, _data: u64) -> i64 {
        set_errno(EPERM);
        -1
    }

    // Event loops: see `events`.
    pipe(fds: *mut [i32; 2]) -> i32 { kernel(59, [fds as u64, 0, 0, 0, 0, 0]) as i32 }
    pipe2(fds: *mut [i32; 2], flags: u32) -> i32 {
        kernel(59, [fds as u64, u64::from(flags), 0, 0, 0, 0]) as i32
    }
    eventfd(value: u32, flags: u32) -> i32 { events::eventfd(rt().host, value, flags) }
    epoll_create(_size: i32) -> i32 { events::epoll_create(rt().host) }
    epoll_create1(_flags: i32) -> i32 { events::epoll_create(rt().host) }
    epoll_ctl(ep: i32, op: i32, fd: i32, event: u64) -> i32 {
        kernel(21, [ep as u64, op as u64, fd as u64, event, 0, 0]) as i32
    }
    epoll_wait(ep: i32, out: u64, max: i32, timeout_ms: i32) -> i32 {
        kernel(22, [ep as u64, out, max as u64, timeout_ms as u64, 0, 0]) as i32
    }
    epoll_pwait(ep: i32, out: u64, max: i32, timeout_ms: i32, _mask: u64) -> i32 {
        kernel(22, [ep as u64, out, max as u64, timeout_ms as u64, 0, 0]) as i32
    }
    poll(fds: *mut events::PollFd, count: usize, timeout_ms: i32) -> i32 {
        let ns = u64::try_from(timeout_ms).ok().map(|ms| ms * 1_000_000);
        unsafe { events::poll(rt().host, fds, count, ns) as i32 }
    }
    ppoll(fds: u64, count: u64, timeout: u64, _mask: u64) -> i32 {
        kernel(73, [fds, count, timeout, 0, 0, 0]) as i32
    }
    timerfd_create(clock: u32, flags: u32) -> i32 { events::timer_create(rt().host, clock, flags) }
    timerfd_settime(fd: i32, flags: u32, new: u64, old: u64) -> i32 {
        kernel(86, [fd as u64, u64::from(flags), new, old, 0, 0]) as i32
    }
    fcntl(fd: i32, command: i32, arg: u64) -> i32 {
        kernel(25, [fd as u64, command as u64, arg, 0, 0, 0]) as i32
    }

    ALooper_prepare(_options: i32) -> u64 { events::looper_prepare(rt().host) }
    ALooper_forThread() -> u64 { events::looper_for_thread(rt().host) }
    ALooper_acquire(_looper: u64) -> () {}
    ALooper_release(_looper: u64) -> () {}
    ALooper_addFd(looper: u64, fd: i32, ident: i32, mask: i32, callback: u64, data: u64) -> i32 {
        events::looper_add(rt().host, looper, fd, ident, mask, callback, data)
    }
    ALooper_removeFd(looper: u64, fd: i32) -> i32 { events::looper_remove(rt().host, looper, fd) }
    ALooper_wake(looper: u64) -> () { events::looper_wake(rt().host, looper) }
    ALooper_pollOnce(timeout: i32, fd: *mut i32, mask: *mut i32, data: *mut u64) -> i32 {
        unsafe { events::looper_poll(rt().host, timeout, fd, mask, data) }
    }
    ALooper_pollAll(timeout: i32, fd: *mut i32, mask: *mut i32, data: *mut u64) -> i32 {
        unsafe { events::looper_poll(rt().host, timeout, fd, mask, data) }
    }

    select(_n: i32, _r: u64, _w: u64, _e: u64, _timeout: u64) -> i32 { unsupported("select") }
    // Only FIONBIO, the other way to make a socket non-blocking.
    ioctl(fd: i32, request: u64, arg: *const i32) -> i32 {
        if request != 0x5421 || arg.is_null() {
            rt().host.log(&alloc::format!("unsupported: ioctl {request:#x}"));
            set_errno(ENOSYS);
            return -1;
        }
        let flags = if unsafe { *arg } != 0 { events::NONBLOCK } else { 0 };
        if events::status_flags(rt().host, fd, Some(flags)).is_none() {
            // F_SETFL
            rt().host.socket_fcntl(fd, 4, flags.into());
        }
        0
    }
    tcgetattr(_fd: i32, _out: u64) -> i32 { unsupported("tcgetattr") }
    tcsetattr(_fd: i32, _when: i32, _in: u64) -> i32 { unsupported("tcsetattr") }
    socket(_domain: i32, _kind: i32, _protocol: i32) -> i32 { unsupported("socket") }
    socketpair(_domain: i32, _kind: i32, _protocol: i32, _fds: u64) -> i32 { unsupported("socketpair") }
    connect(_fd: i32, _addr: u64, _len: u32) -> i32 { unsupported("connect") }
    bind(_fd: i32, _addr: u64, _len: u32) -> i32 { unsupported("bind") }
    listen(_fd: i32, _backlog: i32) -> i32 { unsupported("listen") }
    accept(_fd: i32, _addr: u64, _len: u64) -> i32 { unsupported("accept") }
    accept4(_fd: i32, _addr: u64, _len: u64, _flags: i32) -> i32 { unsupported("accept4") }
    shutdown(_fd: i32, _how: i32) -> i32 { unsupported("shutdown") }
    getsockname(_fd: i32, _addr: u64, _len: u64) -> i32 { unsupported("getsockname") }
    getpeername(_fd: i32, _addr: u64, _len: u64) -> i32 { unsupported("getpeername") }
    getsockopt(_fd: i32, _level: i32, _name: i32, _value: u64, _len: u64) -> i32 { unsupported("getsockopt") }
    setsockopt(_fd: i32, _level: i32, _name: i32, _value: u64, _len: u32) -> i32 { unsupported("setsockopt") }
    sendto(_fd: i32, _buf: u64, _len: u64, _flags: i32, _addr: u64, _alen: u32) -> i64 {
        i64::from(unsupported("sendto"))
    }
    __sendto_chk(_fd: i32, _buf: u64, _len: u64, _size: u64, _flags: i32) -> i64 {
        i64::from(unsupported("__sendto_chk"))
    }
    recvfrom(_fd: i32, _buf: u64, _len: u64, _flags: i32, _addr: u64, _alen: u64) -> i64 {
        i64::from(unsupported("recvfrom"))
    }
    sendmsg(_fd: i32, _msg: u64, _flags: i32) -> i64 { i64::from(unsupported("sendmsg")) }
    recvmsg(_fd: i32, _msg: u64, _flags: i32) -> i64 { i64::from(unsupported("recvmsg")) }
    sendmmsg(_fd: i32, _msgs: u64, _n: u32, _flags: i32) -> i32 { unsupported("sendmmsg") }
    recvmmsg(_fd: i32, _msgs: u64, _n: u32, _flags: i32, _timeout: u64) -> i32 { unsupported("recvmmsg") }
    gethostbyname(_name: u64) -> u64 { 0 }
    getaddrinfo(_node: u64, _service: u64, _hints: u64, _out: u64) -> i32 { EAI_FAIL }
    getnameinfo(_a: u64, _al: u32, _h: u64, _hl: u64, _s: u64, _sl: u64, _f: i32) -> i32 {
        EAI_FAIL
    }
    freeaddrinfo(_list: u64) -> () {}
    gai_strerror(_code: i32) -> *const c_char { c"name resolution is not available".as_ptr() }
    if_nametoindex(_name: u64) -> u32 { 0 }
    if_indextoname(_index: u32, _out: u64) -> u64 { 0 }
    inet_pton(_family: i32, _text: u64, _out: u64) -> i32 { 0 }
    inet_ntop(_family: i32, _addr: u64, _out: u64, _len: u32) -> u64 { 0 }

    // System information.
    gethostname(out: *mut u8, len: usize) -> i32 {
        let name = b"switch\0";
        let n = name.len().min(len);
        unsafe { core::ptr::copy_nonoverlapping(name.as_ptr(), out, n) };
        0
    }
    uname(out: *mut [[u8; 65]; 6]) -> i32 {
        let fields = ["Linux", "switch", "4.14.0", "#1 SMP", "aarch64", "localdomain"];
        unsafe { core::ptr::write_bytes(out, 0, 1) };
        for (i, text) in fields.iter().enumerate() {
            unsafe { (&mut (*out)[i])[..text.len()].copy_from_slice(text.as_bytes()) };
        }
        0
    }
    // Bionic's struct sysinfo is 112 bytes on LP64.
    sysinfo(out: *mut [u64; 14]) -> i32 {
        let mut s = [0u64; 14];
        s[0] = rt().host.monotonic_ns() / 1_000_000_000;
        let (used, size) = rt().arena.usage(rt().host);
        s[4] = size; // total RAM
        s[5] = size.saturating_sub(used); // free RAM
        s[10] = 1; // procs (u16)
        s[13] = 1; // mem_unit
        unsafe { out.write(s) };
        0
    }
    mallinfo() -> Mallinfo { Mallinfo([0; 10]) }
    arc4random_buf(out: *mut u8, len: usize) -> () {
        rt().host.random(unsafe { core::slice::from_raw_parts_mut(out, len) })
    }
    __ctype_get_mb_cur_max() -> usize { 4 }
    strerror(code: i32) -> *const c_char { error_text(code).as_ptr() }
    __gnu_strerror_r(code: i32, _out: u64, _len: usize) -> *const c_char {
        error_text(code).as_ptr()
    }
    strerror_r(code: i32, out: *mut u8, len: usize) -> i32 {
        let text = error_text(code).to_bytes_with_nul();
        if len == 0 {
            return 0;
        }
        let n = text.len().min(len);
        unsafe {
            core::ptr::copy_nonoverlapping(text.as_ptr(), out, n);
            out.add(n - 1).write(0);
        }
        0
    }

    // What the library says before giving up is the best clue there is.
    android_set_abort_message(message: *const c_char) -> () { log(message) }
    __android_log_assert(_condition: u64, tag: *const c_char, fmt: *const c_char) -> () {
        log(tag);
        log(fmt);
        rt().host.terminate("__android_log_assert")
    }
    __android_log_buf_write(_buffer: i32, _prio: i32, _tag: u64, text: *const c_char) -> i32 {
        log(text);
        0
    }
    __assert(_file: u64, _line: i32, expression: *const c_char) -> () {
        log(expression);
        rt().host.terminate("assertion failed")
    }
    // Only the C locale exists, so any non-null handle will do.
    newlocale(_mask: i32, _name: u64, _base: u64) -> u64 { 1 }
    uselocale(_locale: u64) -> u64 { 1 }
    freelocale(_locale: u64) -> () {}

    // fd_set is an array of 64-bit words holding 1024 bits.
    __FD_SET_chk(fd: i32, set: *mut u64, _size: usize) -> () {
        if (0..1024).contains(&fd) {
            unsafe { *set.add(fd as usize / 64) |= 1 << (fd % 64) };
        }
    }
    __FD_CLR_chk(fd: i32, set: *mut u64, _size: usize) -> () {
        if (0..1024).contains(&fd) {
            unsafe { *set.add(fd as usize / 64) &= !(1 << (fd % 64)) };
        }
    }
    __FD_ISSET_chk(fd: i32, set: *const u64, _size: usize) -> i32 {
        i32::from((0..1024).contains(&fd) && unsafe { *set.add(fd as usize / 64) } >> (fd % 64) & 1 != 0)
    }
    __cmsg_nxthdr(_msg: u64, _cmsg: u64) -> u64 { 0 }

    openlog(_ident: u64, _option: i32, _facility: i32) -> () {}
    syslog(_priority: i32, fmt: *const c_char) -> () { log(fmt) }
    closelog() -> () {}
}

fn log(text: *const c_char) {
    if !text.is_null() {
        // SAFETY: NUL terminated, from the Android caller.
        let text = unsafe { CStr::from_ptr(text) };
        rt().host.log(&alloc::string::String::from_utf8_lossy(text.to_bytes()));
    }
}

fn error_text(code: i32) -> &'static CStr {
    match code {
        1 => c"Operation not permitted",
        2 => c"No such file or directory",
        9 => c"Bad file descriptor",
        11 => c"Try again",
        12 => c"Out of memory",
        13 => c"Permission denied",
        17 => c"File exists",
        22 => c"Invalid argument",
        38 => c"Function not implemented",
        110 => c"Connection timed out",
        _ => c"Unknown error",
    }
}

#[repr(transparent)]
struct Text(*const u8);
// SAFETY: points at a string literal and is never written.
unsafe impl Sync for Text {}

macro_rules! media_keys {
    ($($name:ident = $value:literal;)*) => {
        fn media_key(name: &str) -> Option<u64> {
            $(static $name: Text = Text($value.as_ptr().cast());)*
            match name {
                $(stringify!($name) => Some(&raw const $name as u64),)*
                _ => None,
            }
        }
    };
}

media_keys! {
    AMEDIAFORMAT_KEY_I_FRAME_INTERVAL = c"i-frame-interval";
    AMEDIAFORMAT_KEY_HEIGHT = c"height";
    AMEDIAFORMAT_KEY_WIDTH = c"width";
    AMEDIAFORMAT_KEY_BIT_RATE = c"bitrate";
    AMEDIAFORMAT_KEY_SAMPLE_RATE = c"sample-rate";
    AMEDIAFORMAT_KEY_COLOR_FORMAT = c"color-format";
    AMEDIAFORMAT_KEY_STRIDE = c"stride";
    AMEDIAFORMAT_KEY_CHANNEL_COUNT = c"channel-count";
    AMEDIAFORMAT_KEY_FRAME_RATE = c"frame-rate";
    AMEDIAFORMAT_KEY_MIME = c"mime";
}

static IN6_ANY: [u8; 16] = [0; 16];
static IN6_LOOPBACK: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];
static TIMEZONE: i64 = 0;
static DAYLIGHT: i32 = 0;
static UTC: Text = Text(c"UTC".as_ptr().cast());
static TZNAME: [&Text; 2] = [&UTC, &UTC];

/// Imports that are variables.
pub fn data(name: &str) -> Option<u64> {
    match name {
        "in6addr_any" => Some(&raw const IN6_ANY as u64),
        "in6addr_loopback" => Some(&raw const IN6_LOOPBACK as u64),
        "timezone" => Some(&raw const TIMEZONE as u64),
        "daylight" => Some(&raw const DAYLIGHT as u64),
        "tzname" => Some(&raw const TZNAME as u64),
        _ => media_key(name),
    }
}
