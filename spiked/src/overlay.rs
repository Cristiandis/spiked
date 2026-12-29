//! Holds the UI frame that `vk_overlay` draws on top of the engine's picture.
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::*};
use nxrs_gui::Mesh;

static VISIBLE: AtomicBool = AtomicBool::new(false);
static LOCK: AtomicBool = AtomicBool::new(false);
static VERSION: AtomicU32 = AtomicU32::new(0);

struct Frame(UnsafeCell<Option<Mesh>>);
// SAFETY: only touched while `LOCK` is held.
unsafe impl Sync for Frame {}
static FRAME: Frame = Frame(UnsafeCell::new(None));

fn try_lock() -> bool {
    LOCK.compare_exchange(false, true, Acquire, Relaxed).is_ok()
}

/// Called by the app thread with a finished frame.
pub fn publish(mesh: &Mesh) {
    while !try_lock() {
        // SAFETY: sleeps the calling thread.
        unsafe { nxrs_sys::svcSleepThread(100_000) };
    }
    // SAFETY: the lock is held.
    unsafe { &mut *FRAME.0.get() }.get_or_insert_default().copy_from(mesh);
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

/// Lends the frame to `upload` if it is newer than `seen`, and returns its version.
/// Never waits for the app thread.
pub fn with_newer_frame(seen: u32, upload: impl FnOnce(&Mesh)) -> Option<u32> {
    let version = VERSION.load(Relaxed);
    if version == seen || !try_lock() {
        return None;
    }
    // SAFETY: the lock is held.
    if let Some(mesh) = unsafe { &*FRAME.0.get() } {
        upload(mesh);
    }
    LOCK.store(false, Release);
    Some(version)
}
