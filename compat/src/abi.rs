//! C entry points handed to the relocator for Bionic imports.
use crate::mem::Arena;
use crate::sync::{Cond, Mutex, once};
use crate::{Host, syscall, thread};
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering::*};

pub struct Runtime {
    pub host: &'static dyn Host,
    pub arena: Arena,
}

static RUNTIME: AtomicPtr<Runtime> = AtomicPtr::new(core::ptr::null_mut());
pub static PTHREAD_CREATE_CALLS: AtomicU32 = AtomicU32::new(0);
pub static PTHREAD_CREATE_FAILURES: AtomicU32 = AtomicU32::new(0);

pub fn install(runtime: &'static Runtime) {
    RUNTIME.store(core::ptr::from_ref(runtime).cast_mut(), Release);
}

pub(crate) fn rt() -> &'static Runtime {
    // SAFETY: `install` runs before any Android code, with a static reference.
    unsafe { RUNTIME.load(Acquire).as_ref() }.expect("compat runtime not installed")
}

pub(crate) fn me() -> u32 {
    thread::id(rt().host)
}

pub fn set_errno(e: i32) {
    // SAFETY: own thread block.
    unsafe { (*thread::current(rt().host)).errno = e };
}

pub fn errno() -> i32 {
    // SAFETY: own thread block.
    unsafe { (*thread::current(rt().host)).errno }
}

/// Turns a raw syscall result into the libc convention.
fn libc_result(r: i64) -> i64 {
    if (-4095..0).contains(&r) {
        set_errno(-r as i32);
        -1
    } else {
        r
    }
}

pub(crate) fn kernel(nr: u64, a: [u64; 6]) -> i64 {
    // SAFETY: the Android caller vouches for its own pointers.
    libc_result(unsafe { syscall::dispatch(rt().host, &rt().arena, nr, a) })
}

exports! {
    __errno() -> *mut i32 {
        // SAFETY: own thread block.
        unsafe { &raw mut (*thread::current(rt().host)).errno }
    }
    // Variadic in C; on AArch64 the arguments arrive in the same registers.
    syscall(nr: u64, a: u64, b: u64, c: u64, d: u64, e: u64, f: u64) -> i64 {
        kernel(nr, [a, b, c, d, e, f])
    }
    mmap(a: u64, len: u64, prot: u64, flags: u64, fd: u64, off: u64) -> i64 {
        kernel(222, [a, len, prot, flags, fd, off])
    }
    munmap(a: u64, len: u64) -> i64 { kernel(215, [a, len, 0, 0, 0, 0]) }
    mprotect(a: u64, len: u64, prot: u64) -> i64 { kernel(226, [a, len, prot, 0, 0, 0]) }
    madvise(a: u64, len: u64, advice: u64) -> i64 { kernel(233, [a, len, advice, 0, 0, 0]) }
    getpid() -> u32 { 1 }
    gettid() -> u32 { me() }
    sched_yield() -> i32 { thread::yield_now(rt().host); 0 }

    pthread_mutex_init(m: *const Mutex, attr: *const i64) -> i32 {
        // SAFETY: Bionic's mutexattr is a long holding the type in its low bits.
        unsafe { (*m).init(attr.as_ref().map_or(0, |&a| a as u32)) };
        0
    }
    pthread_mutex_destroy(_m: *const Mutex) -> i32 { 0 }
    pthread_mutex_lock(m: *const Mutex) -> i32 { unsafe { (*m).lock(rt().host, me()) } }
    pthread_mutex_trylock(m: *const Mutex) -> i32 { unsafe { (*m).try_lock(me()) } }
    pthread_mutex_unlock(m: *const Mutex) -> i32 { unsafe { (*m).unlock(rt().host, me()) } }

    pthread_cond_init(c: *const Cond, attr: *const u64) -> i32 {
        // SAFETY: a condattr is a long; see pthread_condattr_setclock.
        unsafe { (*c).init(attr.as_ref().is_some_and(|&a| a != 0)) };
        0
    }
    pthread_cond_destroy(_c: *const Cond) -> i32 { 0 }
    pthread_cond_wait(c: *const Cond, m: *const Mutex) -> i32 {
        unsafe { (*c).wait(rt().host, &*m, me(), None) }
    }
    pthread_cond_timedwait(c: *const Cond, m: *const Mutex, until: u64) -> i32 {
        unsafe { (*c).wait(rt().host, &*m, me(), syscall::read_ns(until)) }
    }
    pthread_cond_signal(c: *const Cond) -> i32 { unsafe { (*c).signal(rt().host, 1) }; 0 }
    pthread_cond_broadcast(c: *const Cond) -> i32 {
        unsafe { (*c).signal(rt().host, u32::MAX) };
        0
    }
    pthread_once(control: *const AtomicU32, init: extern "C" fn()) -> i32 {
        once(rt().host, unsafe { &*control }, || init());
        0
    }

    pthread_key_create(key: *mut u32, destructor: *mut ()) -> i32 {
        match thread::key_create(destructor) {
            Ok(k) => { unsafe { key.write(k) }; 0 }
            Err(e) => e,
        }
    }
    pthread_key_delete(_key: u32) -> i32 { 0 }
    pthread_getspecific(key: u32) -> u64 { thread::get_specific(rt().host, key) }
    pthread_setspecific(key: u32, value: u64) -> i32 {
        thread::set_specific(rt().host, key, value)
    }

    pthread_create(out: *mut u64, attr: *const crate::objects::ThreadAttr,
                   start: extern "C" fn(u64) -> u64, arg: u64) -> i32 {
        PTHREAD_CREATE_CALLS.fetch_add(1, Relaxed);
        // SAFETY: null or an attribute set up by pthread_attr_init.
        let attr = unsafe { attr.as_ref() };
        let stack = attr.map_or(1 << 20, |a| a.stack_size.next_multiple_of(0x1000) as usize);
        match thread::create(rt().host, stack, start, arg) {
            Ok(t) => {
                unsafe { out.write(t) };
                if attr.is_some_and(|a| a.flags & 1 != 0) {
                    unsafe { thread::release(t) };
                }
                0
            }
            Err(e) => {
                PTHREAD_CREATE_FAILURES.fetch_add(1, Relaxed);
                e
            },
        }
    }
    pthread_join(t: u64, out: *mut u64) -> i32 {
        match unsafe { thread::join(rt().host, t) } {
            Ok(v) => { if !out.is_null() { unsafe { out.write(v) } } 0 }
            Err(e) => e,
        }
    }
    pthread_detach(t: u64) -> i32 { unsafe { thread::release(t) }; 0 }
}
