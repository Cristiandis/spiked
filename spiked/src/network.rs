//! POSIX socket imports backed by libnx's BSD service.
use core::ffi::{c_char, c_int, c_void};
use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use compat::Host;
use nxrs::alloc::format;
use nxrs_sys as sys;

unsafe extern "C" {
    fn roblox_bsd_errno() -> core::ffi::c_int;
}

const FD_BASE: i32 = 0x4000;
const FD_COUNT: usize = 256;
static SOCKETS: [AtomicI32; FD_COUNT] = [const { AtomicI32::new(-1) }; FD_COUNT];

fn host_errno() -> i32 {
    // Horizon BSD calls report their own errno in `g_bsdErrno`; newlib's errno is
    // unrelated and was masking the real failure reason.
    let bsd = unsafe { roblox_bsd_errno() };
    if bsd != 0 { bsd } else { crate::shim::native_errno().max(5) }
}

fn libc_result(rc: i64) -> i64 {
    if rc < 0 {
        compat::abi::set_errno(host_errno());
        -1
    } else {
        rc
    }
}

/// Temporary diagnostics, capped so a busy loop cannot flood the SD card.
/// A negative result is `-errno` (Linux numbering).
pub fn trace(what: &str, fd: i32, arg: usize, result: i64) {
    if !crate::log::VERBOSE { return; }
    // Each line costs milliseconds of SD card time on the network thread, so
    // the busy cases (nothing to read, nothing ready) are not written.
    if matches!(what, "recv" | "recvfrom" | "receive") {
        time_reply(fd, result);
    }
    if result == -11 || (what == "poll" && result == 0) {
        return;
    }
    if matches!(what, "send" | "sendto" | "transmit") && result > 0 {
        if let Some(w) = waiting(fd) {
            // Only the first send, the ClientHello on a TLS connection, is timed.
            let _ = w.sent.compare_exchange(0, now_ms(), Ordering::Relaxed, Ordering::Relaxed);
        }
    }
    static LEFT: AtomicI32 = AtomicI32::new(1500);
    if LEFT.fetch_sub(1, Ordering::Relaxed) > 0 {
        let ms = crate::HOST.monotonic_ns() / 1_000_000;
        let tid = compat::thread::id(&crate::HOST);
        crate::log::line(&format!("net t={ms} tid={tid} {what}(fd={fd}, {arg}) = {result}"));
    }
}

/// Times the wait for the first reply on each socket.
struct Waiting {
    /// 0: nothing sent yet. `u64::MAX`: already reported.
    sent: AtomicU64,
    last_try: AtomicU64,
    longest_gap: AtomicU64,
    empty_reads: AtomicU32,
}
static WAITING: [Waiting; FD_COUNT] = [const {
    Waiting {
        sent: AtomicU64::new(0),
        last_try: AtomicU64::new(0),
        longest_gap: AtomicU64::new(0),
        empty_reads: AtomicU32::new(0),
    }
}; FD_COUNT];

fn waiting(fd: i32) -> Option<&'static Waiting> {
    WAITING.get(fd.checked_sub(FD_BASE)? as usize)
}

fn now_ms() -> u64 {
    crate::HOST.monotonic_ns() / 1_000_000
}

fn time_reply(fd: i32, result: i64) {
    let Some(w) = waiting(fd) else { return };
    let sent = w.sent.load(Ordering::Relaxed);
    if sent == 0 || sent == u64::MAX {
        return;
    }
    let now = now_ms();
    let previous = w.last_try.swap(now, Ordering::Relaxed).max(sent);
    w.longest_gap.fetch_max(now.saturating_sub(previous), Ordering::Relaxed);
    if result == -11 {
        w.empty_reads.fetch_add(1, Ordering::Relaxed);
        return;
    }
    w.sent.store(u64::MAX, Ordering::Relaxed);
    crate::log::line(&format!(
        "net first reply fd={fd} result={result} after {} ms, {} empty reads, longest gap between reads {} ms",
        now.saturating_sub(sent),
        w.empty_reads.load(Ordering::Relaxed),
        w.longest_gap.load(Ordering::Relaxed),
    ));
}

/// What was last asked of and reported for each socket: `events << 16 | revents`.
static LAST_POLL: [AtomicU32; FD_COUNT] = [const { AtomicU32::new(u32::MAX) }; FD_COUNT];

/// Logs a poll only when it differs from the previous one on this socket, so
/// that waits which report nothing show up without flooding the log.
pub fn trace_poll(fd: i32, events: u32, revents: i64) {
    if !crate::log::VERBOSE { return; }
    let Some(last) = fd.checked_sub(FD_BASE).and_then(|i| LAST_POLL.get(i as usize)) else { return };
    let now = events << 16 | (revents as u32 & 0xffff);
    if last.swap(now, Ordering::Relaxed) != now {
        trace("poll", fd, events as usize, revents);
    }
}

/// The result of a socket call as 0 or a positive value, else `-errno`.
fn outcome(rc: i64) -> i64 {
    if rc < 0 { -i64::from(host_errno()) } else { rc }
}

/// Bytes received since start, for the download rate in the status line.
pub static RECEIVED: AtomicU64 = AtomicU64::new(0);

fn count(n: i64) {
    RECEIVED.fetch_add(n.max(0) as u64, Ordering::Relaxed);
}

/// Sockets open now, and the most there have been.
pub static OPEN: AtomicU32 = AtomicU32::new(0);
pub static PEAK: AtomicU32 = AtomicU32::new(0);

/// Always written, unlike `trace`: the first failures name the cause.
fn failure(what: &str, errno: i32) {
    if !crate::log::VERBOSE { return; }
    static LEFT: AtomicI32 = AtomicI32::new(60);
    if LEFT.fetch_sub(1, Ordering::Relaxed) > 0 {
        crate::log::line(&format!(
            "net {what} failed: errno {errno}, {} sockets open (peak {})",
            OPEN.load(Ordering::Relaxed),
            PEAK.load(Ordering::Relaxed),
        ));
    }
}

fn allocate(raw: i32) -> i32 {
    for (i, slot) in SOCKETS.iter().enumerate() {
        if slot.compare_exchange(-1, raw, Ordering::AcqRel, Ordering::Relaxed).is_ok() {
            LAST_POLL[i].store(u32::MAX, Ordering::Relaxed);
            let w = &WAITING[i];
            w.sent.store(0, Ordering::Relaxed);
            w.last_try.store(0, Ordering::Relaxed);
            w.longest_gap.store(0, Ordering::Relaxed);
            w.empty_reads.store(0, Ordering::Relaxed);
            PEAK.fetch_max(OPEN.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
            return FD_BASE + i as i32;
        }
    }
    unsafe { sys::bsdClose(raw) };
    failure("socket (table full)", 24);
    compat::abi::set_errno(24); // EMFILE
    -1
}

pub fn raw_fd(fd: i32) -> Option<i32> {
    let i = fd.checked_sub(FD_BASE)? as usize;
    SOCKETS.get(i).map(|s| s.load(Ordering::Acquire)).filter(|&v| v >= 0)
}

pub fn take_fd(fd: i32) -> Option<i32> {
    let i = fd.checked_sub(FD_BASE)? as usize;
    let slot = SOCKETS.get(i)?;
    let raw = slot.swap(-1, Ordering::AcqRel);
    if raw >= 0 {
        OPEN.fetch_sub(1, Ordering::Relaxed);
    }
    (raw >= 0).then_some(raw)
}

pub unsafe fn receive(fd: i32, buf: *mut u8, len: usize) -> i64 {
    let Some(raw) = raw_fd(fd) else { return -9 };
    let n = unsafe { sys::bsdRecv(raw, buf.cast(), len, 0) } as i64;
    // Kernel convention: the caller turns a negative value into errno.
    let n = if n < 0 { -i64::from(host_errno()) } else { n };
    if crate::log::VERBOSE {
        trace("receive", fd, len, n);
    }
    count(n);
    n
}

pub unsafe fn transmit(fd: i32, buf: *const u8, len: usize) -> i64 {
    let Some(raw) = raw_fd(fd) else { return -9 };
    let n = unsafe { sys::bsdSend(raw, buf.cast(), len, 0) } as i64;
    // Kernel convention: the caller turns a negative value into errno.
    let n = if n < 0 { -i64::from(host_errno()) } else { n };
    if crate::log::VERBOSE {
        trace("transmit", fd, len, n);
    }
    n
}

/// Linux keeps a 16-bit family first; BSD keeps a length byte, then the family.
fn bsd_address(addr: *const sys::sockaddr, len: sys::socklen_t) -> [u64; 16] {
    let mut out = [0u64; 16];
    let n = (len as usize).min(128);
    if addr.is_null() || n < 2 {
        return out;
    }
    // SAFETY: `n` bytes are readable from the caller and fit in `out`.
    unsafe {
        let to = out.as_mut_ptr().cast::<u8>();
        core::ptr::copy_nonoverlapping(addr.cast::<u8>(), to, n);
        let family = u16::from_le_bytes([*to, *to.add(1)]);
        to.write(n as u8);
        // AF_INET6 is 10 on Linux and 28 here.
        to.add(1).write(if family == 10 { 28 } else { family as u8 });
    }
    out
}

/// Rewrites an address the service filled in back to the Linux layout.
///
/// # Safety
/// `addr` must be null or hold at least two bytes.
unsafe fn linux_address(addr: *mut sys::sockaddr) {
    if addr.is_null() {
        return;
    }
    let at = addr.cast::<u8>();
    // SAFETY: per the contract.
    unsafe {
        let family = at.add(1).read();
        at.write(if family == 28 { 10 } else { family });
        at.add(1).write(0);
    }
}

/// Translates the common `SOL_SOCKET` options; other levels share numbers.
fn option(level: c_int, name: c_int) -> (c_int, c_int) {
    if level != 1 {
        return (level, name);
    }
    let name = match name {
        2 => 0x0004,  // SO_REUSEADDR
        4 => 0x1007,  // SO_ERROR
        6 => 0x0020,  // SO_BROADCAST
        7 => 0x1001,  // SO_SNDBUF
        8 => 0x1002,  // SO_RCVBUF
        9 => 0x0008,  // SO_KEEPALIVE
        13 => 0x0080, // SO_LINGER
        15 => 0x0200, // SO_REUSEPORT
        20 => 0x1006, // SO_RCVTIMEO
        21 => 0x1005, // SO_SNDTIMEO
        other => other,
    };
    (0xffff, name)
}

/// `MSG_DONTWAIT` differs, and `MSG_NOSIGNAL` means nothing without signals.
fn message_flags(flags: c_int) -> c_int {
    let flags = flags & !0x4000;
    if flags & 0x40 != 0 { flags & !0x40 | 0x80 } else { flags }
}

unsafe extern "C" fn socket(domain: c_int, kind: c_int, protocol: c_int) -> c_int {
    // Linux SOCK_NONBLOCK/SOCK_CLOEXEC are modifiers, not part of the socket
    // type accepted by Horizon's BSD service. Preserve nonblocking semantics
    // with F_SETFL after creating the socket; CLOEXEC has no process-spawn
    // consumer in this single-process homebrew.
    const SOCK_TYPE_MASK: c_int = 0x0f;
    const SOCK_NONBLOCK: c_int = 0x800;
    const F_SETFL: c_int = 4;
    // Linux AF_INET6 is 10; Horizon's BSD service uses 28.
    let domain = if domain == 10 { 28 } else { domain };
    let raw = unsafe { sys::bsdSocket(domain, kind & SOCK_TYPE_MASK, protocol) };
    if raw < 0 {
        let errno = host_errno();
        failure("socket", errno);
        compat::abi::set_errno(errno);
        return -1;
    }
    if kind & SOCK_NONBLOCK != 0 && unsafe { sys::bsdFcntl(raw, F_SETFL, SOCK_NONBLOCK) } < 0 {
        unsafe { sys::bsdClose(raw) };
        return libc_result(-1) as c_int;
    }
    allocate(raw)
}

unsafe extern "C" fn connect(fd: c_int, addr: *const sys::sockaddr, len: sys::socklen_t) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let to = bsd_address(addr, len);
    let rc = unsafe { sys::bsdConnect(raw, to.as_ptr().cast(), len) };
    let errno = if rc < 0 { host_errno() } else { 0 };
    trace("connect", fd, len as usize, -i64::from(errno));
    if errno != 0 && errno != 115 {
        failure("connect", errno);
    }
    if rc < 0 {
        compat::abi::set_errno(errno);
        return -1;
    }
    0
}

unsafe extern "C" fn bind(fd: c_int, addr: *const sys::sockaddr, len: sys::socklen_t) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    libc_result(unsafe { sys::bsdBind(raw, bsd_address(addr, len).as_ptr().cast(), len) } as i64) as c_int
}

unsafe extern "C" fn listen(fd: c_int, backlog: c_int) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    libc_result(unsafe { sys::bsdListen(raw, backlog) } as i64) as c_int
}

unsafe extern "C" fn accept(fd: c_int, addr: *mut sys::sockaddr, len: *mut sys::socklen_t) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let accepted = unsafe { sys::bsdAccept(raw, addr, len) };
    if accepted < 0 { return libc_result(-1) as c_int; }
    unsafe { linux_address(addr) };
    allocate(accepted)
}

unsafe extern "C" fn accept4(fd: c_int, addr: *mut sys::sockaddr, len: *mut sys::socklen_t, flags: c_int) -> c_int {
    let result = unsafe { accept(fd, addr, len) };
    if result >= 0 && flags != 0 {
        let raw = raw_fd(result).unwrap();
        let rc = unsafe { sys::bsdFcntl(raw, 4, flags) };
        if rc < 0 {
            let _ = take_fd(result).map(|fd| unsafe { sys::bsdClose(fd) });
            return libc_result(-1) as c_int;
        }
    }
    result
}

unsafe extern "C" fn shutdown(fd: c_int, how: c_int) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    libc_result(unsafe { sys::bsdShutdown(raw, how) } as i64) as c_int
}

unsafe extern "C" fn send(fd: c_int, buf: *const c_void, len: usize, flags: c_int) -> isize {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let n = libc_result(unsafe { sys::bsdSend(raw, buf, len, message_flags(flags)) } as i64);
    if crate::log::VERBOSE {
        trace("send", fd, len, if n < 0 { -i64::from(host_errno()) } else { n });
    }
    n as isize
}

unsafe extern "C" fn recv(fd: c_int, buf: *mut c_void, len: usize, flags: c_int) -> isize {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let n = libc_result(unsafe { sys::bsdRecv(raw, buf, len, message_flags(flags)) } as i64);
    if crate::log::VERBOSE {
        trace("recv", fd, len, if n < 0 { -i64::from(host_errno()) } else { n });
    }
    count(n);
    n as isize
}

unsafe extern "C" fn sendto(fd: c_int, buf: *const c_void, len: usize, flags: c_int, addr: *const sys::sockaddr, alen: sys::socklen_t) -> isize {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    libc_result(unsafe {
        let to = bsd_address(addr, alen);
        let to = if addr.is_null() { core::ptr::null() } else { to.as_ptr().cast() };
        let n = sys::bsdSendTo(raw, buf, len, message_flags(flags), to, alen);
        if crate::log::VERBOSE {
            trace("sendto", fd, len, outcome(n as i64));
        }
        n
    } as i64) as isize
}

unsafe extern "C" fn recvfrom(fd: c_int, buf: *mut c_void, len: usize, flags: c_int, addr: *mut sys::sockaddr, alen: *mut sys::socklen_t) -> isize {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let n = libc_result(unsafe { sys::bsdRecvFrom(raw, buf, len, message_flags(flags), addr, alen) } as i64) as isize;
    if crate::log::VERBOSE {
        trace("recvfrom", fd, len, outcome(n as i64));
    }
    count(n as i64);
    unsafe { linux_address(addr) };
    n
}

#[repr(C)] struct Iov { base: *mut u8, len: usize }
#[repr(C)] struct Msg { name: *mut sys::sockaddr, namelen: sys::socklen_t, iov: *mut Iov, iovlen: usize,
    control: *mut u8, controllen: usize, flags: c_int }

const INLINE_MSG_BUF: usize = 2048;

unsafe extern "C" fn sendmsg(fd: c_int, m: *const Msg, flags: c_int) -> isize {
    let m = unsafe { &*m };
    if m.iovlen == 0 {
        return unsafe { sendto(fd, core::ptr::null(), 0, flags, m.name, m.namelen) };
    }
    if m.iovlen == 1 {
        let v = unsafe { &*m.iov };
        return unsafe { sendto(fd, v.base.cast(), v.len, flags, m.name, m.namelen) };
    }
    let total: usize = (0..m.iovlen).map(|i| unsafe { (*m.iov.add(i)).len }).sum();
    if total <= INLINE_MSG_BUF {
        let mut buf = core::mem::MaybeUninit::<[u8; INLINE_MSG_BUF]>::uninit();
        let dst = buf.as_mut_ptr().cast::<u8>();
        let mut pos = 0;
        for i in 0..m.iovlen {
            let v = unsafe { &*m.iov.add(i) };
            if v.len != 0 {
                unsafe { core::ptr::copy_nonoverlapping(v.base, dst.add(pos), v.len) };
                pos += v.len;
            }
        }
        return unsafe { sendto(fd, dst.cast(), pos, flags, m.name, m.namelen) };
    }
    let mut data = nxrs::alloc::vec::Vec::with_capacity(total);
    for i in 0..m.iovlen {
        let v = unsafe { &*m.iov.add(i) };
        if v.len != 0 { data.extend_from_slice(unsafe { core::slice::from_raw_parts(v.base, v.len) }); }
    }
    unsafe { sendto(fd, data.as_ptr().cast(), data.len(), flags, m.name, m.namelen) }
}

#[repr(C)] struct MMsg { hdr: Msg, len: u32 }

unsafe extern "C" fn recvmmsg(fd: c_int, msgs: *mut core::ffi::c_void, n: u32, flags: c_int, _timeout: *const core::ffi::c_void) -> c_int {
    if msgs.is_null() || n == 0 {
        compat::abi::set_errno(22);
        return -1;
    }
    let mut count = 0i32;
    for i in 0..n {
        let m = unsafe { &mut *(msgs as *mut MMsg).add(i as usize) };
        let call_flags = if count == 0 { flags } else { flags | 0x40 };
        let r = unsafe { recvmsg(fd, &mut m.hdr, call_flags) };
        if r < 0 {
            if count == 0 { return -1; }
            break;
        }
        m.len = r as u32;
        count += 1;
    }
    count
}

unsafe extern "C" fn recvmsg(fd: c_int, m: *mut Msg, flags: c_int) -> isize {
    let m = unsafe { &mut *m };
    if m.iovlen == 1 {
        let v = unsafe { &*m.iov };
        let n = unsafe { recvfrom(fd, v.base.cast(), v.len, flags, m.name, &mut m.namelen) };
        if n >= 0 {
            m.controllen = 0;
            m.flags = 0;
        }
        return n;
    }
    let total: usize = (0..m.iovlen).map(|i| unsafe { (*m.iov.add(i)).len }).sum();
    if total <= INLINE_MSG_BUF {
        let mut buf = core::mem::MaybeUninit::<[u8; INLINE_MSG_BUF]>::uninit();
        let ptr = buf.as_mut_ptr().cast::<u8>();
        let n = unsafe { recvfrom(fd, ptr.cast(), total, flags, m.name, &mut m.namelen) };
        if n < 0 { return n; }
        let mut done = 0;
        for i in 0..m.iovlen {
            let v = unsafe { &*m.iov.add(i) };
            let take = v.len.min(n as usize - done);
            if take != 0 { unsafe { core::ptr::copy_nonoverlapping(ptr.add(done), v.base, take) }; }
            done += take;
        }
        m.controllen = 0;
        m.flags = 0;
        return n;
    }
    let mut data = nxrs::alloc::vec![0u8; total];
    let n = unsafe { recvfrom(fd, data.as_mut_ptr().cast(), total, flags, m.name, &mut m.namelen) };
    if n < 0 { return n; }
    let mut done = 0;
    for i in 0..m.iovlen {
        let v = unsafe { &*m.iov.add(i) };
        let take = v.len.min(n as usize - done);
        if take != 0 { unsafe { core::ptr::copy_nonoverlapping(data.as_ptr().add(done), v.base, take) }; }
        done += take;
    }
    m.controllen = 0;
    m.flags = 0;
    n
}

unsafe extern "C" fn getsockname(fd: c_int, addr: *mut sys::sockaddr, len: *mut sys::socklen_t) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let r = libc_result(unsafe { sys::bsdGetSockName(raw, addr, len) } as i64) as c_int;
    if crate::log::VERBOSE {
        trace("getsockname", fd, 0, outcome(r.into()));
    }
    if r == 0 {
        unsafe { linux_address(addr) };
    }
    r
}

unsafe extern "C" fn getpeername(fd: c_int, addr: *mut sys::sockaddr, len: *mut sys::socklen_t) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let r = libc_result(unsafe { sys::bsdGetPeerName(raw, addr, len) } as i64) as c_int;
    if crate::log::VERBOSE {
        trace("getpeername", fd, 0, outcome(r.into()));
    }
    if r == 0 {
        unsafe { linux_address(addr) };
    }
    r
}

unsafe extern "C" fn getsockopt(fd: c_int, level: c_int, name: c_int, value: *mut c_void, len: *mut sys::socklen_t) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let (level, name) = option(level, name);
    let r = libc_result(unsafe { sys::bsdGetSockOpt(raw, level, name, value, len) } as i64) as c_int;
    // 0x1007 is SO_ERROR: the outcome of a non-blocking connect.
    if name == 0x1007 && r == 0 && !value.is_null() {
        let pending = unsafe { value.cast::<c_int>().read_unaligned() };
        trace("SO_ERROR", fd, 0, i64::from(pending));
        if pending != 0 {
            failure("connect (SO_ERROR)", pending);
        }
    }
    r
}

unsafe extern "C" fn setsockopt(fd: c_int, level: c_int, name: c_int, value: *const c_void, len: sys::socklen_t) -> c_int {
    let Some(raw) = raw_fd(fd) else { compat::abi::set_errno(9); return -1 };
    let (level, name) = option(level, name);
    if level == 6 && (3..=6).contains(&name) {
        return 0;
    }
    // Large SO_SNDBUF/SO_RCVBUF requests drain the pool all sockets share.
    let mut capped: c_int = 0;
    let value = if level == 0xffff && matches!(name, 0x1001 | 0x1002) && len == 4 && !value.is_null() {
        capped = unsafe { value.cast::<c_int>().read_unaligned() }.min(0x40000);
        (&raw const capped).cast()
    } else {
        value
    };
    let r = libc_result(unsafe { sys::bsdSetSockOpt(raw, level, name, value, len) } as i64) as c_int;
    // arg is level << 16 | name, after translation.
    if crate::log::VERBOSE {
        trace("setsockopt", fd, (level as usize) << 16 | name as usize, outcome(r.into()));
    }
    r
}

unsafe extern "C" fn getaddrinfo(node: *const c_char, service: *const c_char, hints: *const c_void, out: *mut *mut c_void) -> c_int {
    unsafe extern "C" { #[link_name = "getaddrinfo"] fn libc_getaddrinfo(node: *const c_char, service: *const c_char, hints: *const c_void, out: *mut *mut c_void) -> c_int; }
    let r = unsafe { libc_getaddrinfo(node, service, hints, out) };
    if r == 0 {
        // libnx and Bionic `addrinfo`: family at 4, canonname at 24, address at 32, next at 40.
        let mut at = unsafe { *out }.cast::<u8>();
        while !at.is_null() {
            unsafe {
                let family = at.add(4).cast::<i32>();
                if *family == 28 {
                    *family = 10;
                }
                linux_address(*at.add(32).cast::<*mut sys::sockaddr>());
                at = *at.add(40).cast::<*mut u8>();
            }
        }
    }
    r
}

unsafe extern "C" fn freeaddrinfo(list: *mut c_void) {
    unsafe extern "C" { #[link_name = "freeaddrinfo"] fn libc_freeaddrinfo(list: *mut c_void); }
    unsafe { libc_freeaddrinfo(list) }
}

unsafe extern "C" fn getnameinfo(addr: *const sys::sockaddr, len: sys::socklen_t, host: *mut c_char, host_len: sys::socklen_t, service: *mut c_char, service_len: sys::socklen_t, flags: c_int) -> c_int {
    unsafe extern "C" { #[link_name = "getnameinfo"] fn libc_getnameinfo(addr: *const sys::sockaddr, len: sys::socklen_t, host: *mut c_char, host_len: sys::socklen_t, service: *mut c_char, service_len: sys::socklen_t, flags: c_int) -> c_int; }
    unsafe { libc_getnameinfo(addr, len, host, host_len, service, service_len, flags) }
}

/// Linux family numbers, as the engine passes them.
unsafe extern "C" fn inet_ntop(family: c_int, addr: *const u8, out: *mut u8, len: u32) -> *const u8 {
    use core::fmt::Write as _;
    struct StackBuf {
        bytes: [u8; 46],
        len: usize,
    }
    impl core::fmt::Write for StackBuf {
        fn write_str(&mut self, s: &str) -> core::fmt::Result {
            let src = s.as_bytes();
            if self.len + src.len() > self.bytes.len() {
                return Err(core::fmt::Error);
            }
            self.bytes[self.len..self.len + src.len()].copy_from_slice(src);
            self.len += src.len();
            Ok(())
        }
    }
    let mut text = StackBuf { bytes: [0; 46], len: 0 };
    let ok = match family {
        2 => write!(text, "{}", core::net::Ipv4Addr::from(unsafe { addr.cast::<[u8; 4]>().read_unaligned() })).is_ok(),
        10 => write!(text, "{}", core::net::Ipv6Addr::from(unsafe { addr.cast::<[u8; 16]>().read_unaligned() })).is_ok(),
        _ => {
            compat::abi::set_errno(97); // EAFNOSUPPORT
            return core::ptr::null();
        }
    };
    if !ok || out.is_null() || text.len >= len as usize {
        compat::abi::set_errno(28); // ENOSPC
        return core::ptr::null();
    }
    unsafe {
        core::ptr::copy_nonoverlapping(text.bytes.as_ptr(), out, text.len);
        out.add(text.len).write(0);
    }
    out
}

unsafe extern "C" fn inet_pton(family: c_int, text: *const c_char, out: *mut u8) -> c_int {
    let text = unsafe { core::ffi::CStr::from_ptr(text) }.to_str().unwrap_or("");
    match family {
        2 => text.parse::<core::net::Ipv4Addr>().map_or(0, |a| {
            unsafe { out.cast::<[u8; 4]>().write_unaligned(a.octets()) };
            1
        }),
        10 => text.parse::<core::net::Ipv6Addr>().map_or(0, |a| {
            unsafe { out.cast::<[u8; 16]>().write_unaligned(a.octets()) };
            1
        }),
        _ => {
            compat::abi::set_errno(97);
            -1
        }
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    let f = match name {
        "socket" => socket as *const (), "connect" => connect as *const (),
        "bind" => bind as *const (), "listen" => listen as *const (),
        "accept" => accept as *const (), "accept4" => accept4 as *const (),
        "shutdown" => shutdown as *const (), "send" => send as *const (),
        "recv" => recv as *const (), "sendto" => sendto as *const (),
        "recvfrom" => recvfrom as *const (), "sendmsg" => sendmsg as *const (),
        "recvmsg" => recvmsg as *const (), "recvmmsg" => recvmmsg as *const (), "getsockname" => getsockname as *const (),
        "getpeername" => getpeername as *const (), "getsockopt" => getsockopt as *const (),
        "setsockopt" => setsockopt as *const (), 
        "getaddrinfo" => getaddrinfo as *const (), "freeaddrinfo" => freeaddrinfo as *const (),
        "getnameinfo" => getnameinfo as *const (),
        "inet_ntop" => inet_ntop as *const (), "inet_pton" => inet_pton as *const (), _ => return None,
    };
    Some(f as u64)
}
