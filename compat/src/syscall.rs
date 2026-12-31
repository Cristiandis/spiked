//! Linux arm64 system calls. Returns a result or `-errno`, as the kernel does.
use crate::events;
use crate::mem::Arena;
use crate::sync::Mutex;
use crate::{EAGAIN, EINVAL, ENOSYS, ETIMEDOUT, Host, Wait, thread};
use alloc::collections::BTreeMap;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};

/// Watchdog data: the last system call and how many threads sleep in a futex.
pub static LAST: AtomicU64 = AtomicU64::new(0);
pub static WAITS: AtomicU32 = AtomicU32::new(0);

static MMAP_LOCK: Mutex = Mutex::new();
static MMAP_FAILURES: AtomicU32 = AtomicU32::new(0);
struct MmapInfo { fd: u64, off: u64, len: u64 }
struct MmapTable(UnsafeCell<BTreeMap<u64, MmapInfo>>);
// SAFETY: MMAPS is only accessed while MMAP_LOCK is held.
unsafe impl Sync for MmapTable {}
static MMAPS: MmapTable = MmapTable(UnsafeCell::new(BTreeMap::new()));

#[repr(C)]
struct Timespec {
    sec: i64,
    nsec: i64,
}

/// # Safety
/// `p` must be null or point to a `timespec`.
pub(crate) unsafe fn read_ns(p: u64) -> Option<u64> {
    // SAFETY: per the contract.
    let t = unsafe { (p as *const Timespec).as_ref()? };
    Some((t.sec.max(0) as u64).saturating_mul(1_000_000_000).saturating_add(t.nsec.max(0) as u64))
}

fn done(r: Result<u64, i32>) -> i64 {
    match r {
        Ok(v) => v as i64,
        Err(e) => -i64::from(e),
    }
}

/// # Safety
/// Pointer arguments must be valid, as they would have to be for Linux.
pub unsafe fn dispatch(host: &dyn Host, arena: &Arena, nr: u64, a: [u64; 6]) -> i64 {
    LAST.store(nr, Relaxed);
    thread::record_syscall(host, nr, a);
    // SAFETY: the caller's pointers, as for a real system call.
    if let Some(r) = unsafe { events_call(host, nr, a) } {
        return done(r);
    }
    done(match nr {
        // SAFETY: forwarded contract.
        43 => match host.statfs(a[0] as *const u8, a[1] as *mut u8) {
            0 => Ok(0),
            e => Err(e),
        },
        44 => match host.fstatfs(a[0] as i32, a[1] as *mut u8) {
            0 => Ok(0),
            e => Err(e),
        },
        56 => {
            let r = host.open_file(a[1] as *const u8, a[2] as u32, a[3] as u32);
            if r >= 0 { Ok(r as u64) } else { Err((-r) as i32) }
        }
        57 => {
            events::forget(host, a[0] as i32);
            let r = host.close_file(a[0]);
            if r >= 0 { Ok(r as u64) } else { Err((-r) as i32) }
        }
        62 => {
            let r = host.seek_file(a[0], a[1] as i64, a[2] as i32);
            if r >= 0 { Ok(r as u64) } else { Err((-r) as i32) }
        }
        63 => {
            let r = host.read_file(a[0], a[1] as *mut u8, a[2] as usize);
            if r >= 0 { Ok(r as u64) } else { Err((-r) as i32) }
        }
        64 => {
            let r = host.write_file(a[0], a[1] as *const u8, a[2] as usize);
            if r >= 0 { Ok(r as u64) } else { Err((-r) as i32) }
        }
        93 | 94 => host.terminate("exit system call"),
        96 => Ok(u64::from(thread::id(host))), // set_tid_address
        99 => Ok(0),                           // set_robust_list
        98 => unsafe { futex(host, a) },
        101 => {
            // SAFETY: as above.
            host.sleep_ns(unsafe { read_ns(a[0]) }.unwrap_or(0));
            Ok(0)
        }
        113 => {
            let now = if a[0] == 0 { host.realtime_ns() } else { host.monotonic_ns() };
            // SAFETY: as above.
            match unsafe { (a[1] as *mut Timespec).as_mut() } {
                Some(t) => {
                    t.sec = (now / 1_000_000_000) as i64;
                    t.nsec = (now % 1_000_000_000) as i64;
                    Ok(0)
                }
                None => Err(EINVAL),
            }
        }
        124 => {
            thread::yield_now(host);
            Ok(0)
        }
        134 | 135 => Ok(0), // rt_sigaction, rt_sigprocmask: no signals
        167 => Ok(0),       // prctl
        172 => Ok(1),       // getpid
        174..=177 => Ok(10000),
        178 => Ok(u64::from(thread::id(host))),
        215 => {
            MMAP_LOCK.lock(host, 0);
            let info = unsafe { (*MMAPS.0.get()).remove(&a[0]) };
            MMAP_LOCK.unlock(host, 0);
            if let Some(info) = info {
                let _ = host.seek_file(info.fd, info.off as i64, 0);
                let _ = host.write_file(info.fd, a[0] as *const u8, info.len as usize);
            }
            arena.unmap(host, a[0], a[1]).map(|()| 0)
        }
        222 => {
            // Anonymous mappings are backed by the arena. File-backed mappings
            // read the file into arena memory so SQLite's WAL shared memory works.
            if a[3] & 0x20 == 0 {
                let fd = a[4];
                let off = a[5];
                let len = a[1];
                let mapped = arena
                    .protect(a[2])
                    .and_then(|()| arena.map(host, a[0], len, a[3] & 0x10 != 0));
                let addr = match mapped {
                    Ok(v) => v,
                    Err(e) => {
                        host.log(&alloc::format!("mmap of file failed: errno {e}"));
                        return -i64::from(e);
                    }
                };
                // Linux mmap never moves the file offset, so put it back.
                let here = host.seek_file(fd, 0, 1);
                let _ = host.seek_file(fd, off as i64, 0);
                let n = host.read_file(fd, addr as *mut u8, len as usize);
                if here >= 0 {
                    let _ = host.seek_file(fd, here, 0);
                }
                if n < 0 {
                    let _ = arena.unmap(host, addr, len);
                    Err((-n) as i32)
                } else {
                    if a[3] & 0x01 != 0 && a[2] & 0x2 != 0 {
                        MMAP_LOCK.lock(host, 0);
                        unsafe { (*MMAPS.0.get()).insert(addr, MmapInfo { fd, off, len }); }
                        MMAP_LOCK.unlock(host, 0);
                    }
                    Ok(addr)
                }
            } else {
                arena
                    .protect(a[2])
                    .and_then(|()| arena.map(host, a[0], a[1], a[3] & 0x10 != 0))
                    .inspect_err(|e| {
                        let count = MMAP_FAILURES.fetch_add(1, Relaxed);
                        if count < 4 || count.is_multiple_of(1024) {
                            let (used, size) = arena.usage(host);
                            host.log(&alloc::format!(
                                "mmap of {:#x} bytes (prot {:#x}) failed: errno {e}, arena {} of {} MiB used, {} failures",
                                a[1], a[2], used >> 20, size >> 20, count + 1
                            ))
                        }
                    })
            }
        }
        226 => arena.protect(a[2]).map(|()| 0),
        233 => arena.advise(a[0], a[1], a[2]).map(|()| 0),
        278 => {
            if a[0] == 0 {
                Err(EINVAL)
            } else {
                // SAFETY: the caller provides `a[1]` writable bytes.
                host.random(unsafe { core::slice::from_raw_parts_mut(a[0] as *mut u8, a[1] as usize) });
                Ok(a[1])
            }
        }
        _ => {
            host.log(&alloc::format!("unknown syscall tid={} nr={} args={:#x?}", thread::id(host), nr, a));
            Err(ENOSYS)
        },
    })
}

/// The calls that `events` answers, or `None` to carry on.
unsafe fn events_call(host: &dyn Host, nr: u64, a: [u64; 6]) -> Option<Result<u64, i32>> {
    let fd = a[0] as i32;
    let ok = |v: i32| Ok(v as u64);
    // SAFETY, throughout: pointers come from the Android caller.
    unsafe {
        Some(match nr {
            19 => ok(events::eventfd(host, a[0] as u32, a[1] as u32)),
            20 => ok(events::epoll_create(host)),
            21 => {
                let e = (a[3] as *const events::EpollEvent).as_ref();
                let (mask, data) = e.map_or((0, 0), |e| (e.events, e.data));
                events::epoll_ctl(host, fd, a[1] as i32, a[2] as i32, mask, data).map(|()| 0)
            }
            22 => {
                let ns = u64::try_from(a[3] as i32).ok().map(|ms| ms * 1_000_000);
                events::epoll_wait(host, fd, a[1] as *mut _, a[2] as i32, ns)
            }
            25 if a[1] == 5 && a[2] != 0 => {
                (a[2] as *mut i16).write(2);
                Ok(0)
            }
            25 if a[1] == 6 || a[1] == 7 => Ok(0),
            25 => match (a[1], events::status_flags(host, fd, None)) {
                (3, Some(flags)) => Ok(flags.into()),
                (4, Some(_)) => {
                    events::status_flags(host, fd, Some(a[2] as u32));
                    Ok(0)
                }
                _ => match host.socket_fcntl(fd, a[1] as i32, a[2]) {
                    Some(r) if r < 0 => Err(EINVAL),
                    Some(r) => ok(r),
                    None => Ok(0),
                },
            },
            57 if events::close(host, fd) => Ok(0),
            59 => {
                if a[0] == 0 {
                    return Some(Err(EINVAL));
                }
                let (r, w) = events::pipe(host, a[1] as u32);
                (a[0] as *mut [i32; 2]).write([r, w]);
                Ok(0)
            }
            63 => return events::read(host, fd, a[1] as *mut u8, a[2] as usize),
            64 => return events::write(host, fd, a[1] as *const u8, a[2] as usize),
            73 => Ok(events::poll(host, a[0] as *mut _, a[1] as usize, read_ns(a[2]))),
            85 => ok(events::timer_create(host, a[0] as u32, a[1] as u32)),
            86 => {
                // `struct itimerspec`: the interval, then the first expiry.
                if a[2] == 0 {
                    return Some(Err(EINVAL));
                }
                let interval = read_ns(a[2]).unwrap_or(0);
                let value = read_ns(a[2] + 16).unwrap_or(0);
                events::timer_set(host, fd, a[1] & 1 != 0, value, interval).map(|()| 0)
            }
            _ => return None,
        })
    }
}

unsafe fn futex(host: &dyn Host, a: [u64; 6]) -> Result<u64, i32> {
    let [addr, op, val, timeout, _, bitset] = a;
    if addr == 0 || !addr.is_multiple_of(4) {
        return Err(EINVAL);
    }
    // SAFETY: an aligned, caller-provided futex word.
    let word = unsafe { &*(addr as *const AtomicU32) };
    match op & 0x7f {
        // WAIT takes a relative timeout, WAIT_BITSET an absolute one.
        cmd @ (0 | 9) => {
            // SAFETY: null or a timespec.
            let mut ns = unsafe { read_ns(timeout) };
            if cmd == 9 {
                let now = if op & 0x100 != 0 { host.realtime_ns() } else { host.monotonic_ns() };
                ns = ns.map(|d| d.saturating_sub(now));
            }
            WAITS.fetch_add(1, Relaxed);
            let outcome = host.wait(word, val as u32, ns);
            WAITS.fetch_sub(1, Relaxed);
            match outcome {
                Wait::Woken => Ok(0),
                Wait::Mismatch => Err(EAGAIN),
                Wait::TimedOut => Err(ETIMEDOUT),
            }
        }
        cmd @ (1 | 10) => {
            // Bitsets are not tracked, so wake everybody; futex users must
            // already tolerate spurious wakeups.
            let selective = cmd == 10 && bitset as u32 != u32::MAX;
            host.wake(word, if selective { u32::MAX } else { val as u32 });
            // The real waiter count is unknown to Horizon.
            Ok(0)
        }
        _ => Err(ENOSYS),
    }
}
