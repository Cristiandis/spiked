//! Appends to progress.txt. Opening and closing a file on the SD card can take
//! longer than a frame, so while the game runs lines wait in memory and a thread
//! writes them twice a second. The file is closed each time, so that what was
//! written survives a hang; `crash.rs` and `terminate` write out the rest.
use compat::{Host, sync::Mutex};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering::*};
use nxrs::alloc::{boxed::Box, format, vec::Vec};

const PATH: &core::ffi::CStr = c"sdmc:/switch/spiked/progress.txt";

/// Set false to disable the noisy per-file and per-socket trace lines.
pub const VERBOSE: bool = false;

/// More than this waiting means the card is stuck; further lines are dropped.
const MAX_WAITING: usize = 0x10000;

unsafe extern "C" {
    fn fopen(path: *const u8, mode: *const u8) -> *mut core::ffi::c_void;
    fn fwrite(p: *const u8, size: usize, n: usize, f: *mut core::ffi::c_void) -> usize;
    fn fclose(f: *mut core::ffi::c_void) -> i32;
}

struct Waiting {
    text: Vec<u8>,
    dropped: u32,
}

struct Queue(UnsafeCell<Waiting>);
// SAFETY: only touched while `QUEUE_LOCK` is held.
unsafe impl Sync for Queue {}
static QUEUE: Queue = Queue(UnsafeCell::new(Waiting { text: Vec::new(), dropped: 0 }));
static QUEUE_LOCK: Mutex = Mutex::new();
/// Held while writing, and taken before `QUEUE_LOCK`: it keeps lines in order.
static FILE_LOCK: Mutex = Mutex::new();
/// Set once the writer thread runs. Until then every line is written at once.
static QUEUED: AtomicBool = AtomicBool::new(false);

fn put(mode: &core::ffi::CStr, text: &[u8]) {
    // SAFETY: NUL-terminated strings; the write stays within `text`.
    unsafe {
        let f = fopen(PATH.as_ptr().cast(), mode.as_ptr().cast());
        if !f.is_null() {
            fwrite(text.as_ptr(), 1, text.len(), f);
            fclose(f);
        }
    }
}

pub fn clear() {
    FILE_LOCK.lock(&crate::HOST, 0);
    put(c"w", b"");
    FILE_LOCK.unlock(&crate::HOST, 0);
}

pub fn line(text: &str) {
    QUEUE_LOCK.lock(&crate::HOST, 0);
    // SAFETY: the lock is held.
    let waiting = unsafe { &mut *QUEUE.0.get() };
    if waiting.text.len() + text.len() < MAX_WAITING {
        waiting.text.extend_from_slice(text.as_bytes());
        waiting.text.push(b'\n');
    } else {
        waiting.dropped += 1;
    }
    QUEUE_LOCK.unlock(&crate::HOST, 0);
    if !QUEUED.load(Acquire) {
        flush();
    }
}

/// Writes out the waiting lines.
pub fn flush() {
    FILE_LOCK.lock(&crate::HOST, 0);
    QUEUE_LOCK.lock(&crate::HOST, 0);
    // SAFETY: the lock is held.
    let waiting = unsafe { &mut *QUEUE.0.get() };
    let mut text = core::mem::take(&mut waiting.text);
    let dropped = core::mem::take(&mut waiting.dropped);
    QUEUE_LOCK.unlock(&crate::HOST, 0);
    if dropped != 0 {
        text.extend_from_slice(format!("({dropped} lines dropped)\n").as_bytes());
    }
    if !text.is_empty() {
        put(c"a", &text);
    }
    FILE_LOCK.unlock(&crate::HOST, 0);
}

/// For the crash handler: takes no lock that somebody holds, and leaves the lines
/// where they are.
pub fn flush_after_crash() {
    if FILE_LOCK.try_lock(0) == 0 && QUEUE_LOCK.try_lock(0) == 0 {
        // SAFETY: the lock is held, and stays so: the process is ending.
        let waiting = unsafe { &*QUEUE.0.get() };
        if !waiting.text.is_empty() {
            put(c"a", &waiting.text);
        }
    }
}

/// From here on lines wait for the writer thread.
pub fn start_writer() {
    let started = crate::HOST.spawn(
        0x10000,
        Box::new(|| {
            loop {
                crate::HOST.sleep_ns(500_000_000);
                flush();
            }
        }),
    );
    QUEUED.store(started, Release);
}
