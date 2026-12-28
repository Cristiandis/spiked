//! Holds the CPU-drawn frame that `vk_overlay` puts on top of the engine's picture.
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use nxrs::alloc::vec::Vec;

static VISIBLE: AtomicBool = AtomicBool::new(false);
static LOCK: AtomicBool = AtomicBool::new(false);
static VERSION: AtomicU32 = AtomicU32::new(0);

struct Frame(UnsafeCell<Vec<u8>>);
// SAFETY: only touched while `LOCK` is held.
unsafe impl Sync for Frame {}
static FRAME: Frame = Frame(UnsafeCell::new(Vec::new()));

fn try_lock() -> bool {
    LOCK.compare_exchange(false, true, Acquire, Relaxed).is_ok()
}

/// Called by the app thread with a full RGBA8888 frame.
pub fn publish(pixels: &[u8]) {
    while !try_lock() {
        // SAFETY: sleeps the calling thread.
        unsafe { nxrs_sys::svcSleepThread(100_000) };
    }
    // SAFETY: the lock is held.
    let frame = unsafe { &mut *FRAME.0.get() };
    frame.clear();
    frame.extend_from_slice(pixels);
    VERSION.fetch_add(1, Relaxed);
    LOCK.store(false, Release);
    VISIBLE.store(true, Release);
}

pub fn hide() {
    VISIBLE.store(false, Release);
}

pub fn visible() -> bool {
    VISIBLE.load(Acquire)
}

/// Lends the frame to `copy` if it is newer than `seen`, and returns its version.
/// Never waits for the app thread.
pub fn with_newer_frame(seen: u32, copy: impl FnOnce(&[u8])) -> Option<u32> {
    let version = VERSION.load(Relaxed);
    if version == seen || !try_lock() {
        return None;
    }
    // SAFETY: the lock is held.
    copy(unsafe { &*FRAME.0.get() });
    LOCK.store(false, Release);
    Some(version)
}
