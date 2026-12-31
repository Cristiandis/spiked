//! Times what the engine does with files, and names the operations that took long
//! enough to be seen.
use compat::{Host, sync::Mutex};
use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};
use nxrs::alloc::{collections::BTreeMap, format, string::String, vec::Vec};

const SLOW_NS: u64 = 50_000_000;

/// Time spent on files, on all threads together.
pub static DISK_US: AtomicU64 = AtomicU64::new(0);

struct Names(UnsafeCell<BTreeMap<usize, Vec<u8>>>);
// SAFETY: only touched while `LOCK` is held.
unsafe impl Sync for Names {}
/// The paths of open streams.
static NAMES: Names = Names(UnsafeCell::new(BTreeMap::new()));
static LOCK: Mutex = Mutex::new();

fn names<R>(run: impl FnOnce(&mut BTreeMap<usize, Vec<u8>>) -> R) -> R {
    LOCK.lock(&crate::HOST, 0);
    // SAFETY: the lock is held.
    let result = run(unsafe { &mut *NAMES.0.get() });
    LOCK.unlock(&crate::HOST, 0);
    result
}

pub fn opened(stream: *mut c_void, path: &[u8]) {
    if !stream.is_null() {
        names(|n| n.insert(stream as usize, Vec::from(path)));
    }
}

pub fn closed(stream: *mut c_void) {
    names(|n| n.remove(&(stream as usize)));
}

fn measure<R>(operation: &str, name: impl FnOnce() -> String, run: impl FnOnce() -> R) -> R {
    let start = crate::HOST.monotonic_ns();
    let result = run();
    let took = crate::HOST.monotonic_ns() - start;
    DISK_US.fetch_add(took / 1000, Relaxed);
    if took >= SLOW_NS {
        let flag = |on: bool, text: &'static str| if on { text } else { "" };
        crate::log::line(&format!(
            "slow file: {operation} took {} ms{}{}: {}",
            took / 1_000_000,
            flag(crate::pacing::on_render_thread(), ", render thread"),
            flag(crate::ramfs::ACTIVE.load(Relaxed), ", database save running"),
            name(),
        ));
    }
    result
}

/// An operation on an open stream.
pub fn stream<R>(operation: &str, stream: *mut c_void, run: impl FnOnce() -> R) -> R {
    let name = || {
        names(|n| n.get(&(stream as usize)).map(|p| String::from_utf8_lossy(p).into_owned()))
            .unwrap_or_else(|| String::from("unknown file"))
    };
    measure(operation, name, run)
}

/// An operation on a path.
pub fn path<R>(operation: &str, path: &[u8], run: impl FnOnce() -> R) -> R {
    measure(operation, || String::from_utf8_lossy(path).into_owned(), run)
}
