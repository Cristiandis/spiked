//! Records each file the library touches, once per distinct outcome, so a
//! missing or truncated file shows up in progress.txt.
use core::cell::UnsafeCell;
use nxrs::alloc::{collections::BTreeSet, format, string::String};

const LIMIT: usize = 3000;

struct Seen {
    lock: compat::sync::Mutex,
    lines: UnsafeCell<BTreeSet<String>>,
}
// SAFETY: `lines` is only touched under `lock`.
unsafe impl Sync for Seen {}

static SEEN: Seen =
    Seen { lock: compat::sync::Mutex::new(), lines: UnsafeCell::new(BTreeSet::new()) };

pub fn file(operation: &str, path: &[u8], outcome: core::fmt::Arguments) {
    if !crate::log::VERBOSE { return; }
    let line = format!("file {operation} {} -> {outcome}", String::from_utf8_lossy(path));
    SEEN.lock.lock(&crate::HOST, 0);
    // SAFETY: the lock is held.
    let seen = unsafe { &mut *SEEN.lines.get() };
    let new = seen.len() < LIMIT && seen.insert(line.clone());
    SEEN.lock.unlock(&crate::HOST, 0);
    if new {
        crate::log::line(&line);
    }
}
