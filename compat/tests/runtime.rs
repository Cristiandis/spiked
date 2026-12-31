//! A Linux-backed `Host`. On aarch64 (including qemu) this also executes
//! patched code.
#[cfg(target_arch = "aarch64")]
use compat::patch;
use compat::{Host, Wait, abi, mem::Arena, sync, thread};
use std::sync::atomic::AtomicU32;

struct Linux;
static BATCHES: AtomicU32 = AtomicU32::new(0);

fn clock(id: i32) -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(id, &mut t) };
    t.tv_sec as u64 * 1_000_000_000 + t.tv_nsec as u64
}

std::thread_local!(static TP: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });

impl Host for Linux {
    fn poll_sockets(&self, fds: &mut [compat::events::PollFd]) {
        if fds.iter().any(|p| p.fd == 0x4101) {
            BATCHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        for p in fds {
            // The test's one readable "socket".
            p.revents = if p.fd == 0x4101 { p.events & 1 } else { 0 };
        }
    }
    fn random(&self, out: &mut [u8]) {
        out.fill(4);
    }
    fn terminate(&self, why: &str) -> ! {
        panic!("{why}")
    }
    fn log(&self, line: &str) {
        println!("{line}");
    }
    fn wait(&self, addr: &AtomicU32, expected: u32, ns: Option<u64>) -> Wait {
        let t = ns.map(|n| libc::timespec {
            tv_sec: (n / 1_000_000_000) as _,
            tv_nsec: (n % 1_000_000_000) as _,
        });
        let p = t.as_ref().map_or(std::ptr::null(), |t| t as *const _);
        let r = unsafe { libc::syscall(libc::SYS_futex, addr.as_ptr(), 128, expected, p) };
        match (r, std::io::Error::last_os_error().raw_os_error()) {
            (0, _) => Wait::Woken,
            (_, Some(libc::ETIMEDOUT)) => Wait::TimedOut,
            _ => Wait::Mismatch,
        }
    }
    fn wake(&self, addr: &AtomicU32, count: u32) {
        let n = count.min(i32::MAX as u32);
        unsafe { libc::syscall(libc::SYS_futex, addr.as_ptr(), 129, n) };
    }
    fn monotonic_ns(&self) -> u64 {
        clock(libc::CLOCK_MONOTONIC)
    }
    fn realtime_ns(&self) -> u64 {
        clock(libc::CLOCK_REALTIME)
    }
    fn sleep_ns(&self, ns: u64) {
        std::thread::sleep(std::time::Duration::from_nanos(ns));
    }
    // A thread local stands in for TPIDR_EL0, which glibc owns here.
    fn thread_pointer(&self) -> u64 {
        TP.get()
    }
    fn set_thread_pointer(&self, v: u64) {
        TP.set(v)
    }
    fn spawn(&self, stack: usize, entry: Box<dyn FnOnce() + Send>) -> bool {
        std::thread::Builder::new().stack_size(stack).spawn(entry).is_ok()
    }
}

static HOST: Linux = Linux;

fn arena(pages: usize) -> Arena {
    let layout = std::alloc::Layout::from_size_align(pages * 4096, 4096).unwrap();
    unsafe { Arena::new(std::alloc::alloc(layout) as u64, layout.size() as u64) }
}

#[test]
fn mutex_and_cond_across_threads() {
    static M: sync::Mutex = sync::Mutex::new();
    static mut COUNT: u64 = 0;
    let threads: Vec<_> = (1..=8)
        .map(|me| {
            std::thread::spawn(move || {
                for _ in 0..5_000 {
                    M.lock(&HOST, me);
                    unsafe { COUNT += 1 };
                    M.unlock(&HOST, me);
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    assert_eq!(unsafe { COUNT }, 40_000);

    let r = sync::Mutex::new();
    r.init(1);
    assert_eq!((r.lock(&HOST, 1), r.lock(&HOST, 1), r.try_lock(2)), (0, 0, compat::EBUSY));
    r.unlock(&HOST, 1);
    r.unlock(&HOST, 1);
    assert_eq!(r.try_lock(2), 0);
}

extern "C" fn double(x: u64) -> u64 {
    let get: unsafe extern "C" fn() -> u32 =
        unsafe { std::mem::transmute(abi::resolve("gettid").unwrap()) };
    assert!(unsafe { get() } > 0);
    x * 2
}

#[test]
fn threads_through_the_exported_abi() {
    let rt = Box::leak(Box::new(abi::Runtime { host: &HOST, arena: arena(4) }));
    abi::install(rt);
    thread::attach(&HOST);
    let t = thread::create(&HOST, 1 << 20, double, 21).unwrap();
    assert_eq!(unsafe { thread::join(&HOST, t) }, Ok(42));
    thread::detach(&HOST);
}

#[test]
fn arena_splits_and_reuses() {
    let a = arena(8);
    let first = a.map(&HOST, 0, 4 * 4096, false).unwrap();
    a.unmap(&HOST, first + 4096, 4096).unwrap();
    assert_eq!(a.map(&HOST, 0, 100, false), Ok(first + 4096));
    assert_eq!(a.map(&HOST, 0, 5 * 4096, false), Err(compat::ENOMEM));
    assert!(a.map(&HOST, 0, 4 * 4096, false).is_ok());
}

#[test]
fn rwlock_semaphore_and_barrier() {
    use compat::objects::{self, Barrier};
    static RW: AtomicU32 = AtomicU32::new(0);
    assert_eq!(objects::read_lock(&HOST, &RW, false), 0);
    assert_eq!(objects::read_lock(&HOST, &RW, false), 0);
    assert_eq!(objects::write_lock(&HOST, &RW, false), compat::EBUSY);
    objects::rw_unlock(&HOST, &RW);
    objects::rw_unlock(&HOST, &RW);
    assert_eq!(objects::write_lock(&HOST, &RW, false), 0);
    assert_eq!(objects::read_lock(&HOST, &RW, false), compat::EBUSY);

    static SEM: AtomicU32 = AtomicU32::new(0);
    assert_eq!(objects::acquire(&HOST, &SEM, false, None), compat::EAGAIN);
    let soon = HOST.realtime_ns() + 1_000_000;
    assert_eq!(objects::acquire(&HOST, &SEM, true, Some(soon)), compat::ETIMEDOUT);

    static mut STORAGE: [u32; 3] = [0; 3];
    let barrier: &'static Barrier = unsafe { &*(&raw const STORAGE).cast() };
    barrier.init(4);
    let threads: Vec<_> = (0..4)
        .map(|_| std::thread::spawn(move || (0..100).filter(|_| barrier.wait(&HOST)).count()))
        .collect();
    let serial: usize = threads.into_iter().map(|t| t.join().unwrap()).sum();
    assert_eq!(serial, 100);
}

#[cfg(target_arch = "aarch64")]
#[test]
fn patched_syscall_preserves_registers() {
    extern "C" fn handler(f: &mut patch::Frame) {
        // Trash caller-saved registers to prove the entry restores them.
        unsafe {
            std::arch::asm!("movi v0.16b, #0", "movi v8.16b, #0", "movi v31.16b, #0",
                "mov x17, #0", "mov x9, #0", "subs x9, x9, #1",
                out("v0") _, out("v8") _, out("v31") _, out("x9") _, out("x17") _);
        }
        f.x[0] = f.x[8] * 1000 + f.x[0] + f.x[5];
    }
    patch::set_handler(handler);

    let source = stub();
    unsafe {
        let len = 2 * 4096;
        let map = libc::mmap(std::ptr::null_mut(), len, 7, 0x22, -1, 0) as *mut u8;
        let code = std::slice::from_raw_parts_mut(map, 4096);
        code[..source.len()].copy_from_slice(source);
        let island = std::slice::from_raw_parts_mut(map.add(4096), 4096);
        let r = patch::patch(code, map as u64, island, map as u64 + 4096, &mut 0, patch::entry());
        assert_eq!(r, patch::Patched { done: 1, left: 0 });
        flush(map, len);
        let f: extern "C" fn(*mut u64) -> u64 = std::mem::transmute(map);
        let mut out = [0u64; 6];
        assert_eq!(f(out.as_mut_ptr()), 93_000 + 5 + 7);
        assert_eq!(out, [9, 17, 0x55, 0x55, 0x55, 1]);
    }
}

#[cfg(target_arch = "aarch64")]
std::arch::global_asm!(
    ".section .text.stub, \"ax\"",
    ".global svc_stub",
    ".global svc_stub_end",
    ".p2align 2",
    "svc_stub:",
    "stp x29, x30, [sp, #-32]!",
    "stp d8, d9, [sp, #16]",
    "str x19, [sp, #-16]!",
    "mov x19, x0",
    "mov x0, #5",
    "mov x5, #7",
    "mov x8, #93",
    "mov x9, #9",
    "mov x17, #17",
    "movi v0.16b, #0x55",
    "movi v8.16b, #0x55",
    "movi v31.16b, #0x55",
    "cmp xzr, xzr",
    "svc #0",
    "cset x10, eq",
    "stp x9, x17, [x19]",
    "umov x11, v0.d[1]",
    "umov x12, v8.d[1]",
    "and x11, x11, #0xff",
    "and x12, x12, #0xff",
    "stp x11, x12, [x19, #16]",
    "umov x11, v31.d[1]",
    "and x11, x11, #0xff",
    "stp x11, x10, [x19, #32]",
    "ldr x19, [sp], #16",
    "ldp d8, d9, [sp, #16]",
    "ldp x29, x30, [sp], #32",
    "ret",
    "svc_stub_end:",
    ".previous",
);

/// Position independent machine code with one `svc #0`: sets sentinels, makes
/// the call and stores what survived into the array in x0.
#[cfg(target_arch = "aarch64")]
fn stub() -> &'static [u8] {
    unsafe extern "C" {
        static svc_stub: u8;
        static svc_stub_end: u8;
    }
    unsafe {
        let start = &raw const svc_stub;
        let len = (&raw const svc_stub_end) as usize - start as usize;
        std::slice::from_raw_parts(start, len)
    }
}

#[cfg(target_arch = "aarch64")]
unsafe fn flush(p: *mut u8, len: usize) {
    unsafe extern "C" {
        fn __clear_cache(a: *mut u8, b: *mut u8);
    }
    unsafe { __clear_cache(p, p.add(len)) }
}

#[test]
fn event_loop_sees_eventfd_pipe_and_timer() {
    use compat::events::{self, EpollEvent};
    let ep = events::epoll_create(&HOST);
    let event = events::eventfd(&HOST, 0, events::NONBLOCK);
    let (read, write) = events::pipe(&HOST, 0);
    let timer = events::timer_create(&HOST, 1, events::NONBLOCK);
    for (fd, mask) in [(event, events::IN), (read, events::IN), (timer, events::IN)] {
        events::epoll_ctl(&HOST, ep, 1, fd, mask, fd as u64).unwrap();
    }
    let mut out = [EpollEvent { events: 0, data: 0 }; 4];
    let mut wait = |ms: u64| {
        let n = unsafe { events::epoll_wait(&HOST, ep, out.as_mut_ptr(), 4, Some(ms * 1_000_000)) };
        out[..n.unwrap() as usize].iter().map(|e| e.data as i32).collect::<Vec<_>>()
    };
    assert_eq!(wait(1), []);

    // A write from another thread wakes a sleeping wait.
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(20));
        unsafe { events::write(&HOST, event, 3u64.to_le_bytes().as_ptr(), 8) };
    });
    assert_eq!(wait(2000), [event]);
    t.join().unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(unsafe { events::read(&HOST, event, buf.as_mut_ptr(), 8) }, Some(Ok(8)));
    assert_eq!(u64::from_le_bytes(buf), 3);
    assert_eq!(wait(1), []);

    unsafe { events::write(&HOST, write, b"hi".as_ptr(), 2) };
    assert_eq!(wait(100), [read]);
    assert_eq!(unsafe { events::read(&HOST, read, buf.as_mut_ptr(), 8) }, Some(Ok(2)));

    events::timer_set(&HOST, timer, false, 5_000_000, 0).unwrap();
    assert_eq!(wait(2000), [timer]);
    for fd in [ep, event, read, write, timer] {
        assert!(events::close(&HOST, fd));
    }
}

#[test]
fn looper_runs_fd_callbacks_and_wakes() {
    use compat::events;
    static CALLS: AtomicU32 = AtomicU32::new(0);
    extern "C" fn on_ready(_fd: i32, mask: i32, data: u64) -> i32 {
        CALLS.fetch_add(mask as u32 * data as u32, std::sync::atomic::Ordering::SeqCst);
        0 // unregister
    }
    let rt = Box::leak(Box::new(abi::Runtime { host: &HOST, arena: arena(1) }));
    abi::install(rt);
    thread::attach(&HOST);
    let looper = events::looper_prepare(&HOST);
    let (read, write) = events::pipe(&HOST, 0);
    events::looper_add(&HOST, looper, read, 0, 1, on_ready as *const () as u64, 7);
    let null = core::ptr::null_mut;
    let poll = |ms| unsafe { events::looper_poll(&HOST, ms, null(), null(), core::ptr::null_mut()) };
    assert_eq!(poll(1), -3);
    unsafe { events::write(&HOST, write, b"x".as_ptr(), 1) };
    assert_eq!(poll(100), -2);
    assert_eq!(CALLS.load(std::sync::atomic::Ordering::SeqCst), 7);
    events::looper_wake(&HOST, looper);
    assert_eq!(poll(-1), -1);
    thread::detach(&HOST);
}

#[test]
fn closing_a_host_descriptor_removes_it_from_epoll() {
    use compat::events;
    let ep = events::epoll_create(&HOST);
    // A number the host owns, as a socket would be.
    let socket = 0x4000;
    assert_eq!(events::epoll_ctl(&HOST, ep, 1, socket, events::IN, 1), Ok(()));
    assert!(events::epoll_ctl(&HOST, ep, 1, socket, events::IN, 2).is_err());
    events::forget(&HOST, socket);
    assert_eq!(events::epoll_ctl(&HOST, ep, 1, socket, events::IN, 2), Ok(()));
    events::close(&HOST, ep);
}

/// Three sockets in one set must cost one host query per scan, not three.
#[test]
fn sockets_are_polled_in_one_batch() {
    use compat::events::{self, EpollEvent};
    let ep = events::epoll_create(&HOST);
    for fd in [0x4100, 0x4101, 0x4102] {
        events::epoll_ctl(&HOST, ep, 1, fd, events::IN, fd as u64).unwrap();
    }
    let mut out = [EpollEvent { events: 0, data: 0 }; 4];
    let before = BATCHES.load(std::sync::atomic::Ordering::SeqCst);
    let n = unsafe { events::epoll_wait(&HOST, ep, out.as_mut_ptr(), 4, Some(0)) };
    assert_eq!(n, Ok(1));
    assert_eq!({ out[0].data }, 0x4101);
    assert_eq!(BATCHES.load(std::sync::atomic::Ordering::SeqCst), before + 1);
    events::close(&HOST, ep);
}

#[test]
fn an_idle_wait_still_wakes_for_a_timer() {
    use compat::events::{self, EpollEvent};
    let ep = events::epoll_create(&HOST);
    let timer = events::timer_create(&HOST, 1, events::NONBLOCK);
    events::epoll_ctl(&HOST, ep, 1, timer, events::IN, 7).unwrap();
    // Periodic, and well under the longest idle sleep.
    events::timer_set(&HOST, timer, false, 3_000_000, 3_000_000).unwrap();
    let mut out = [EpollEvent { events: 0, data: 0 }; 1];
    let started = std::time::Instant::now();
    for _ in 0..20 {
        let n = unsafe { events::epoll_wait(&HOST, ep, out.as_mut_ptr(), 1, Some(1_000_000_000)) };
        assert_eq!(n, Ok(1));
        let mut count = [0u8; 8];
        unsafe { events::read(&HOST, timer, count.as_mut_ptr(), 8) };
    }
    // 60 ms of timer periods. Sleeping the full 50 ms each time would take a second.
    assert!(started.elapsed() < std::time::Duration::from_millis(300));
    events::close(&HOST, timer);
    events::close(&HOST, ep);
}

/// Readers and writers from many threads. The old unlock could wipe out a lock
/// taken a moment earlier, or leave the word locked for good.
#[test]
fn rwlock_excludes_under_load() {
    use compat::objects::{read_lock, rw_unlock, write_lock};
    use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
    static RW: AtomicU32 = AtomicU32::new(0);
    static INSIDE: AtomicI32 = AtomicI32::new(0);
    let threads: Vec<_> = (0..8)
        .map(|n| {
            std::thread::spawn(move || {
                for i in 0..20_000 {
                    if (i + n) % 4 == 0 {
                        write_lock(&HOST, &RW, true);
                        assert_eq!(INSIDE.swap(-1000, SeqCst), 0);
                        INSIDE.store(0, SeqCst);
                    } else {
                        read_lock(&HOST, &RW, true);
                        assert!(INSIDE.fetch_add(1, SeqCst) >= 0);
                        INSIDE.fetch_sub(1, SeqCst);
                    }
                    rw_unlock(&HOST, &RW);
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    assert_eq!(RW.load(SeqCst), 0);
    // An unlock too many must not lock it.
    rw_unlock(&HOST, &RW);
    assert_eq!(write_lock(&HOST, &RW, false), 0);
}

/// `map` promises zeros, whoever zeroed them.
#[test]
fn arena_memory_is_zero_with_and_without_zeroing_ahead() {
    const LEN: usize = 64 * 4096;
    let layout = std::alloc::Layout::from_size_align(LEN, 4096).unwrap();
    let a = unsafe {
        let p = std::alloc::alloc(layout);
        p.write_bytes(0xAA, LEN);
        Arena::new(p as u64, LEN as u64)
    };
    let take = |pages: usize| {
        let at = a.map(&HOST, 0, pages as u64 * 4096, false).unwrap();
        let bytes = unsafe { std::slice::from_raw_parts_mut(at as *mut u8, pages * 4096) };
        assert!(bytes.iter().all(|&b| b == 0));
        bytes.fill(0xBB);
        at
    };
    let first = take(3);
    assert!(a.zero_ahead(&HOST, 4 * 4096));
    take(2); // Zeroed ahead.
    take(5); // Partly.
    a.unmap(&HOST, first, 3 * 4096).unwrap();
    assert_eq!(take(3), first); // Used before.
    // The zeroed part starts below what has been handed out by now.
    while a.zero_ahead(&HOST, 7 * 4096) {}
    take(54);
    assert_eq!(a.map(&HOST, 0, 4096, false), Err(compat::ENOMEM));
}

/// Threads that hand a token round a ring of eventfds, while others sleep on
/// descriptors that never change. A lost wakeup shows as a long run.
#[test]
fn wakeups_reach_the_right_waiter() {
    use compat::events::{self, EpollEvent, PollFd};
    const ROUNDS: usize = 300;
    let fds: [i32; 4] = std::array::from_fn(|_| events::eventfd(&HOST, 0, events::NONBLOCK));
    let post = |fd| unsafe { events::write(&HOST, fd, 1u64.to_le_bytes().as_ptr(), 8) };
    let started = std::time::Instant::now();
    let threads: Vec<_> = (0..4)
        .map(|n| {
            std::thread::spawn(move || {
                let (mine, next) = (fds[n], fds[(n + 1) % 4]);
                let ep = events::epoll_create(&HOST);
                events::epoll_ctl(&HOST, ep, 1, mine, events::IN, 0).unwrap();
                for _ in 0..ROUNDS {
                    if n % 2 == 0 {
                        let mut out = EpollEvent { events: 0, data: 0 };
                        assert_eq!(unsafe { events::epoll_wait(&HOST, ep, &mut out, 1, None) }, Ok(1));
                    } else {
                        let mut one = PollFd { fd: mine, events: 1, revents: 0 };
                        assert_eq!(unsafe { events::poll(&HOST, &mut one, 1, None) }, 1);
                    }
                    let mut taken = [0u8; 8];
                    unsafe { events::read(&HOST, mine, taken.as_mut_ptr(), 8) };
                    post(next);
                }
                events::close(&HOST, ep);
            })
        })
        .collect();
    post(fds[0]);
    threads.into_iter().for_each(|t| t.join().unwrap());
    // A lost wakeup costs the 50 ms idle sleep; there are 1200 handovers.
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    fds.iter().for_each(|&fd| assert!(events::close(&HOST, fd)));
}
