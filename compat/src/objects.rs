//! rwlock, semaphore, spinlock, barrier and the attribute objects, laid out
//! inside Bionic's sizes and valid when zeroed.
use crate::abi::{rt, set_errno};
use crate::{EAGAIN, EBUSY, ETIMEDOUT, Host, Wait, syscall, thread};
use core::sync::atomic::{AtomicU32, Ordering::*};

/// An rwlock is one word: a writer bit, a bit that says somebody may be asleep,
/// and the number of readers. Every change is a single atomic step, and nothing
/// touches the word after the step that frees it.
const WRITER: u32 = 1 << 31;
const SLEEPERS: u32 = 1 << 30;
const READERS: u32 = SLEEPERS - 1;

/// Sleeps until the lock is freed. `v` is the state that was in the way.
fn sleep_on(host: &dyn Host, word: &AtomicU32, v: u32) {
    let marked = v | SLEEPERS;
    if v == marked || word.compare_exchange(v, marked, Relaxed, Relaxed).is_ok() {
        host.wait(word, marked, None);
    }
}

pub fn read_lock(host: &dyn Host, word: &AtomicU32, block: bool) -> i32 {
    loop {
        let v = word.load(Relaxed);
        if v & WRITER != 0 {
            if !block {
                return EBUSY;
            }
            sleep_on(host, word, v);
        } else if word.compare_exchange_weak(v, v + 1, Acquire, Relaxed).is_ok() {
            return 0;
        }
    }
}

pub fn write_lock(host: &dyn Host, word: &AtomicU32, block: bool) -> i32 {
    loop {
        let v = word.load(Relaxed);
        if v & (WRITER | READERS) == 0 {
            if word.compare_exchange_weak(v, v | WRITER, Acquire, Relaxed).is_ok() {
                return 0;
            }
        } else if !block {
            return EBUSY;
        } else {
            sleep_on(host, word, v);
        }
    }
}

pub fn rw_unlock(host: &dyn Host, word: &AtomicU32) {
    let mut v = word.load(Relaxed);
    loop {
        let next = match v & (WRITER | READERS) {
            0 => return, // Not locked.
            WRITER | 1 => 0,
            _ => v - 1,
        };
        match word.compare_exchange_weak(v, next, Release, Relaxed) {
            Ok(_) => {
                if next == 0 && v & SLEEPERS != 0 {
                    host.wake(word, u32::MAX);
                }
                return;
            }
            Err(now) => v = now,
        }
    }
}

/// `deadline` is absolute realtime nanoseconds.
pub fn acquire(host: &dyn Host, count: &AtomicU32, block: bool, deadline: Option<u64>) -> i32 {
    loop {
        let v = count.load(Acquire);
        if v > 0 {
            if count.compare_exchange(v, v - 1, Acquire, Relaxed).is_ok() {
                return 0;
            }
            continue;
        }
        if !block {
            return EAGAIN;
        }
        let left = deadline.map(|d| d.saturating_sub(host.realtime_ns()));
        if host.wait(count, 0, left) == Wait::TimedOut {
            return ETIMEDOUT;
        }
    }
}

pub fn post(host: &dyn Host, count: &AtomicU32) {
    count.fetch_add(1, Release);
    host.wake(count, 1);
}

#[repr(C)]
pub struct Barrier {
    total: AtomicU32,
    arrived: AtomicU32,
    generation: AtomicU32,
}

impl Barrier {
    pub fn init(&self, total: u32) {
        self.total.store(total, Relaxed);
        self.arrived.store(0, Relaxed);
        self.generation.store(0, Relaxed);
    }

    /// True for exactly one thread in each round.
    pub fn wait(&self, host: &dyn Host) -> bool {
        let round = self.generation.load(Acquire);
        if self.arrived.fetch_add(1, AcqRel) + 1 == self.total.load(Relaxed) {
            self.arrived.store(0, Relaxed);
            self.generation.fetch_add(1, Release);
            host.wake(&self.generation, u32::MAX);
            return true;
        }
        while self.generation.load(Acquire) == round {
            host.wait(&self.generation, round, None);
        }
        false
    }
}

/// Bionic's `pthread_attr_t`.
#[repr(C)]
pub struct ThreadAttr {
    pub flags: u32,
    stack_base: u64,
    pub stack_size: u64,
    guard_size: u64,
    policy: i32,
    priority: i32,
    reserved: [u8; 16],
}

impl ThreadAttr {
    /// Describes a running thread's stack, for `pthread_getattr_np`.
    pub fn describe(base: u64, size: u64) -> Self {
        Self {
            flags: 0,
            stack_base: base,
            stack_size: size,
            guard_size: 0,
            policy: 0,
            priority: 0,
            reserved: [0; 16],
        }
    }
}

/// Returns -1 and sets errno, as the `sem_*` functions do.
fn posix(r: i32) -> i32 {
    if r == 0 {
        return 0;
    }
    set_errno(r);
    -1
}

exports! {
    pthread_self() -> u64 { thread::this(rt().host) }
    pthread_equal(a: u64, b: u64) -> i32 { i32::from(a == b) }

    pthread_rwlock_init(l: *const AtomicU32, _attr: u64) -> i32 {
        unsafe { (*l).store(0, Relaxed) };
        0
    }
    pthread_rwlock_destroy(_l: *const AtomicU32) -> i32 { 0 }
    pthread_rwlock_rdlock(l: *const AtomicU32) -> i32 {
        read_lock(rt().host, unsafe { &*l }, true)
    }
    pthread_rwlock_tryrdlock(l: *const AtomicU32) -> i32 {
        read_lock(rt().host, unsafe { &*l }, false)
    }
    pthread_rwlock_wrlock(l: *const AtomicU32) -> i32 {
        write_lock(rt().host, unsafe { &*l }, true)
    }
    pthread_rwlock_trywrlock(l: *const AtomicU32) -> i32 {
        write_lock(rt().host, unsafe { &*l }, false)
    }
    pthread_rwlock_unlock(l: *const AtomicU32) -> i32 {
        rw_unlock(rt().host, unsafe { &*l });
        0
    }

    pthread_spin_init(l: *const AtomicU32, _shared: i32) -> i32 {
        unsafe { (*l).store(0, Relaxed) };
        0
    }
    pthread_spin_destroy(_l: *const AtomicU32) -> i32 { 0 }
    pthread_spin_lock(l: *const AtomicU32) -> i32 {
        // SAFETY: the caller's lock word.
        while unsafe { (*l).swap(1, Acquire) } != 0 {
            thread::yield_now(rt().host);
        }
        0
    }
    pthread_spin_trylock(l: *const AtomicU32) -> i32 {
        if unsafe { (*l).swap(1, Acquire) } == 0 { 0 } else { EBUSY }
    }
    pthread_spin_unlock(l: *const AtomicU32) -> i32 {
        unsafe { (*l).store(0, Release) };
        0
    }

    pthread_barrier_init(b: *const Barrier, _attr: u64, count: u32) -> i32 {
        unsafe { (*b).init(count) };
        0
    }
    pthread_barrier_destroy(_b: *const Barrier) -> i32 { 0 }
    // PTHREAD_BARRIER_SERIAL_THREAD is -1.
    pthread_barrier_wait(b: *const Barrier) -> i32 {
        if unsafe { (*b).wait(rt().host) } { -1 } else { 0 }
    }

    sem_init(s: *const AtomicU32, _shared: i32, value: u32) -> i32 {
        unsafe { (*s).store(value, Relaxed) };
        0
    }
    sem_destroy(_s: *const AtomicU32) -> i32 { 0 }
    sem_post(s: *const AtomicU32) -> i32 {
        post(rt().host, unsafe { &*s });
        0
    }
    sem_wait(s: *const AtomicU32) -> i32 {
        posix(acquire(rt().host, unsafe { &*s }, true, None))
    }
    sem_trywait(s: *const AtomicU32) -> i32 {
        posix(acquire(rt().host, unsafe { &*s }, false, None))
    }
    sem_timedwait(s: *const AtomicU32, until: u64) -> i32 {
        let deadline = unsafe { syscall::read_ns(until) };
        posix(acquire(rt().host, unsafe { &*s }, true, deadline))
    }
    sem_getvalue(s: *const AtomicU32, out: *mut u32) -> i32 {
        unsafe { out.write((*s).load(Relaxed)) };
        0
    }

    pthread_mutexattr_init(a: *mut u64) -> i32 { unsafe { a.write(0) }; 0 }
    pthread_mutexattr_destroy(_a: *mut u64) -> i32 { 0 }
    pthread_mutexattr_settype(a: *mut u64, kind: u64) -> i32 { unsafe { a.write(kind & 3) }; 0 }
    pthread_condattr_init(a: *mut u64) -> i32 { unsafe { a.write(0) }; 0 }
    pthread_condattr_destroy(_a: *mut u64) -> i32 { 0 }
    // CLOCK_MONOTONIC is 1.
    pthread_condattr_setclock(a: *mut u64, clock: i32) -> i32 {
        unsafe { a.write(u64::from(clock == 1)) };
        0
    }

    pthread_attr_init(a: *mut ThreadAttr) -> i32 {
        unsafe {
            core::ptr::write_bytes(a, 0, 1);
            (*a).stack_size = 1 << 20;
        }
        0
    }
    pthread_attr_destroy(_a: *mut ThreadAttr) -> i32 { 0 }
    pthread_attr_setstacksize(a: *mut ThreadAttr, size: u64) -> i32 {
        unsafe { (*a).stack_size = size };
        0
    }
    pthread_attr_getstacksize(a: *const ThreadAttr, out: *mut u64) -> i32 {
        unsafe { out.write((*a).stack_size) };
        0
    }
    pthread_attr_getstack(a: *const ThreadAttr, base: *mut u64, size: *mut u64) -> i32 {
        unsafe {
            base.write((*a).stack_base);
            size.write((*a).stack_size);
        }
        0
    }
    pthread_attr_setschedparam(_a: *mut ThreadAttr, _param: u64) -> i32 { 0 }
    pthread_attr_setdetachstate(a: *mut ThreadAttr, state: i32) -> i32 {
        unsafe { (*a).flags = u32::from(state == 1) };
        0
    }
}
