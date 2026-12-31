//! Bionic thread block (at TPIDR_EL0), keys and pthread threads.
use crate::{EAGAIN, EINVAL, Host};
use alloc::{boxed::Box, sync::Arc};
use core::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering::*};

pub const KEYS: usize = 512;

#[repr(C)]
pub struct Block {
    /// Bionic's fixed slots: [1] thread, [5] stack guard. TPIDR_EL0 points here.
    pub slots: [u64; 16],
    pub errno: i32,
    pub id: u32,
    /// Runs above the ordinary priority: see `yield_now`.
    raised: bool,
    values: [u64; KEYS],
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
const DIAG_SLOTS: usize = 32;
struct Diag {
    id: AtomicU32,
    start: AtomicU64,
    last_syscall: AtomicU64,
    args: [AtomicU64; 6],
}
impl Diag {
    const fn new() -> Self {
        Self { id: AtomicU32::new(0), start: AtomicU64::new(0), last_syscall: AtomicU64::new(0),
            args: [const { AtomicU64::new(0) }; 6] }
    }
}
static DIAGS: [Diag; DIAG_SLOTS] = [const { Diag::new() }; DIAG_SLOTS];
static NEXT_KEY: AtomicU32 = AtomicU32::new(0);
static DESTRUCTORS: [AtomicPtr<()>; KEYS] =
    [const { AtomicPtr::new(core::ptr::null_mut()) }; KEYS];
pub(crate) const GUARD: u64 = 0x9e37_79b9_7f4a_7c00;

/// Installs a fresh block on the current thread. Call once per thread before
/// any Android code runs on it; pair with `detach`.
pub fn attach(host: &dyn Host) -> *mut Block {
    let id = NEXT_ID.fetch_add(1, Relaxed);
    let block = Box::into_raw(Box::new(Block {
        slots: [0; 16],
        errno: 0,
        id,
        raised: false,
        values: [0; KEYS],
    }));
    // SAFETY: freshly allocated.
    unsafe {
        (*block).slots[1] = u64::from(id);
        (*block).slots[5] = GUARD;
    }
    host.set_thread_pointer(block as u64);
    block
}

fn diag(host: &dyn Host) -> &'static Diag {
    let id = id(host);
    &DIAGS[id as usize % DIAG_SLOTS]
}

pub fn record_start(host: &dyn Host, start: u64) {
    let d = diag(host);
    d.id.store(id(host), Relaxed);
    d.start.store(start, Relaxed);
}

pub fn record_syscall(host: &dyn Host, nr: u64, args: [u64; 6]) {
    let d = diag(host);
    d.id.store(id(host), Relaxed);
    for (dst, value) in d.args.iter().zip(args) { dst.store(value, Relaxed); }
    d.last_syscall.store(nr, Release);
}

pub fn diagnostics() -> [(u32, u64, u64, [u64; 6]); DIAG_SLOTS] {
    core::array::from_fn(|i| {
        let d = &DIAGS[i];
        (d.id.load(Acquire), d.start.load(Relaxed), d.last_syscall.load(Relaxed),
            core::array::from_fn(|j| d.args[j].load(Relaxed)))
    })
}

/// Runs key destructors and frees the current thread's block.
pub fn detach(host: &dyn Host) {
    let block = current(host);
    for _ in 0..4 {
        for (key, slot) in DESTRUCTORS.iter().enumerate() {
            let f = slot.load(Acquire);
            // SAFETY: the block belongs to this thread.
            let value = unsafe { (*block).values[key] };
            if !f.is_null() && value != 0 {
                // SAFETY: as above; the destructor was given to key_create.
                unsafe {
                    (*block).values[key] = 0;
                    let f: extern "C" fn(u64) = core::mem::transmute(f);
                    f(value);
                }
            }
        }
    }
    host.set_thread_pointer(0);
    // SAFETY: allocated by `attach` and no longer installed.
    drop(unsafe { Box::from_raw(block) });
}

pub fn current(host: &dyn Host) -> *mut Block {
    host.thread_pointer() as *mut Block
}

pub fn id(host: &dyn Host) -> u32 {
    // SAFETY: every thread running Android code has been attached.
    unsafe { (*current(host)).id }
}

/// Notes whether the calling thread runs above the ordinary priority.
pub fn set_raised(host: &dyn Host, raised: bool) {
    // SAFETY: own block.
    unsafe { (*current(host)).raised = raised };
}

/// Lets other threads run. Horizon only yields to threads of the same priority,
/// so a raised thread has to sleep, or it would spin on a lock whose holder it
/// keeps off the core.
pub fn yield_now(host: &dyn Host) {
    // SAFETY: own block.
    let raised = unsafe { (*current(host)).raised };
    host.sleep_ns(if raised { 20_000 } else { 0 });
}

pub fn key_create(destructor: *mut ()) -> Result<u32, i32> {
    let key = NEXT_KEY.fetch_add(1, AcqRel);
    if key as usize >= KEYS {
        return Err(EAGAIN);
    }
    DESTRUCTORS[key as usize].store(destructor, Release);
    Ok(key)
}

pub fn get_specific(host: &dyn Host, key: u32) -> u64 {
    // SAFETY: own block.
    unsafe { (*current(host)).values.get(key as usize).copied().unwrap_or(0) }
}

pub fn set_specific(host: &dyn Host, key: u32, value: u64) -> i32 {
    // SAFETY: own block.
    match unsafe { (*current(host)).values.get_mut(key as usize) } {
        Some(v) => {
            *v = value;
            0
        }
        None => EINVAL,
    }
}

/// Behind a `pthread_t` returned by `create`.
pub struct Handle {
    done: AtomicU32,
    result: AtomicU64,
    detached: AtomicBool,
}

pub fn create(
    host: &'static dyn Host,
    stack: usize,
    start: extern "C" fn(u64) -> u64,
    arg: u64,
) -> Result<u64, i32> {
    let handle = Arc::new(Handle {
        done: AtomicU32::new(0),
        result: AtomicU64::new(0),
        detached: AtomicBool::new(false),
    });
    let theirs = handle.clone();
    let own = Arc::as_ptr(&handle) as u64;
    let started = host.spawn(
        stack,
        Box::new(move || {
            let block = attach(host);
            record_start(host, start as *const () as u64);
            // SAFETY: the block just installed on this thread.
            unsafe { (*block).slots[1] = own };
            theirs.result.store(start(arg), Relaxed);
            detach(host);
            theirs.done.store(1, Release);
            host.wake(&theirs.done, u32::MAX);
        }),
    );
    // The extra reference belongs to the pthread_t until join or detach.
    started.then(|| Arc::into_raw(handle) as u64).ok_or(EAGAIN)
}

/// # Safety
/// `thread` must come from `create` and not have been joined or detached.
pub unsafe fn join(host: &dyn Host, thread: u64) -> Result<u64, i32> {
    // SAFETY: per the contract this is the pthread_t's reference.
    let handle = unsafe { &*(thread as *const Handle) };
    if handle.detached.load(Acquire) {
        return Err(EINVAL);
    }
    while handle.done.load(Acquire) == 0 {
        host.wait(&handle.done, 0, None);
    }
    let result = handle.result.load(Relaxed);
    // SAFETY: the pthread_t dies here.
    drop(unsafe { Arc::from_raw(thread as *const Handle) });
    Ok(result)
}

/// # Safety
/// As for `join`.
pub unsafe fn release(thread: u64) {
    // SAFETY: the running thread keeps its own reference.
    let handle = unsafe { Arc::from_raw(thread as *const Handle) };
    handle.detached.store(true, Release);
}

/// The `pthread_t` of the calling thread.
pub fn this(host: &dyn Host) -> u64 {
    // SAFETY: own block.
    unsafe { (*current(host)).slots[1] }
}
