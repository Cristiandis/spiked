//! Bionic's pthread mutex, condition variable and once, built on a futex.
//! All three fit inside Bionic's object sizes and accept its static
//! initializers, which are zero except for the mutex type bits.
use crate::{EBUSY, EDEADLK, EPERM, ETIMEDOUT, Host, Wait};
use core::sync::atomic::{AtomicU32, Ordering::*};

const STATE: u32 = 3;
const RECURSIVE: u32 = 0x4000;
const ERRORCHECK: u32 = 0x8000;
const TYPE: u32 = RECURSIVE | ERRORCHECK;
/// Looks at a held lock this often before sleeping: about two microseconds, less
/// than a trip through the kernel. Most locks are held for less than that.
const SPINS: u32 = 64;

#[repr(C)]
pub struct Mutex {
    word: AtomicU32,
    owner: AtomicU32,
    depth: AtomicU32,
}

impl Mutex {
    pub const fn new() -> Self {
        Self { word: AtomicU32::new(0), owner: AtomicU32::new(0), depth: AtomicU32::new(0) }
    }

    /// `kind`: 0 normal, 1 recursive, 2 errorcheck.
    pub fn init(&self, kind: u32) {
        self.word.store((kind & 3) << 14, Relaxed);
        self.owner.store(0, Relaxed);
        self.depth.store(0, Relaxed);
    }

    fn kind(&self) -> u32 {
        self.word.load(Relaxed) & TYPE
    }

    /// Handles a relock by the current owner.
    fn relock(&self, me: u32) -> Option<i32> {
        if self.kind() == 0 || self.owner.load(Relaxed) != me {
            return None;
        }
        if self.kind() == RECURSIVE {
            self.depth.fetch_add(1, Relaxed);
            Some(0)
        } else {
            Some(EDEADLK)
        }
    }

    pub fn try_lock(&self, me: u32) -> i32 {
        if let Some(r) = self.relock(me) {
            return r;
        }
        let t = self.kind();
        match self.word.compare_exchange(t, t | 1, Acquire, Relaxed) {
            Ok(_) => {
                self.owner.store(me, Relaxed);
                0
            }
            Err(_) => EBUSY,
        }
    }

    pub fn lock(&self, host: &dyn Host, me: u32) -> i32 {
        if let Some(r) = self.relock(me) {
            return r;
        }
        let t = self.kind();
        if self.word.compare_exchange(t, t | 1, Acquire, Relaxed).is_err() && !self.spin(t) {
            // State 2 means "somebody may be sleeping".
            while self.word.swap(t | 2, Acquire) & STATE != 0 {
                host.wait(&self.word, t | 2, None);
            }
        }
        self.owner.store(me, Relaxed);
        0
    }

    /// Tries to get the lock without sleeping. Gives up at once if somebody
    /// already sleeps, because the holder is slow then.
    fn spin(&self, t: u32) -> bool {
        for _ in 0..SPINS {
            match self.word.load(Relaxed) & STATE {
                0 if self.word.compare_exchange(t, t | 1, Acquire, Relaxed).is_ok() => return true,
                0 | 1 => core::hint::spin_loop(),
                _ => return false,
            }
        }
        false
    }

    pub fn unlock(&self, host: &dyn Host, me: u32) -> i32 {
        if self.kind() != 0 {
            if self.owner.load(Relaxed) != me {
                return EPERM;
            }
            if self.depth.load(Relaxed) > 0 {
                self.depth.fetch_sub(1, Relaxed);
                return 0;
            }
        }
        self.owner.store(0, Relaxed);
        if self.word.swap(self.kind(), Release) & STATE == 2 {
            host.wake(&self.word, 1);
        }
        0
    }
}

#[repr(C)]
pub struct Cond {
    sequence: AtomicU32,
    /// Non-zero when timedwait deadlines use the monotonic clock.
    monotonic: AtomicU32,
}

impl Cond {
    pub fn init(&self, monotonic: bool) {
        self.sequence.store(0, Relaxed);
        self.monotonic.store(u32::from(monotonic), Relaxed);
    }

    /// `deadline_ns` is absolute, on the clock chosen at `init`.
    pub fn wait(&self, host: &dyn Host, mutex: &Mutex, me: u32, deadline_ns: Option<u64>) -> i32 {
        let seen = self.sequence.load(Acquire);
        let r = mutex.unlock(host, me);
        if r != 0 {
            return r;
        }
        let timeout = deadline_ns.map(|d| {
            let now = if self.monotonic.load(Relaxed) != 0 {
                host.monotonic_ns()
            } else {
                host.realtime_ns()
            };
            d.saturating_sub(now)
        });
        let outcome = host.wait(&self.sequence, seen, timeout);
        mutex.lock(host, me);
        if outcome == Wait::TimedOut { ETIMEDOUT } else { 0 }
    }

    pub fn signal(&self, host: &dyn Host, count: u32) {
        self.sequence.fetch_add(1, Release);
        host.wake(&self.sequence, count);
    }
}

pub fn once(host: &dyn Host, control: &AtomicU32, init: impl FnOnce()) {
    loop {
        match control.compare_exchange(0, 1, Acquire, Acquire) {
            Ok(_) => {
                init();
                control.store(2, Release);
                host.wake(control, u32::MAX);
                return;
            }
            Err(2) => return,
            Err(state) => {
                host.wait(control, state, None);
            }
        }
    }
}
