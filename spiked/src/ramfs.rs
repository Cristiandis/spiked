use core::cell::UnsafeCell;
use core::ffi::{c_char, c_void};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use nxrs::alloc::{boxed::Box, collections::BTreeMap, sync::Arc, vec::Vec};

#[repr(C)]
struct Functions {
    read: unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> isize,
    write: unsafe extern "C" fn(*mut c_void, *const u8, usize) -> isize,
    seek: unsafe extern "C" fn(*mut c_void, *mut i64, i32) -> i32,
    close: unsafe extern "C" fn(*mut c_void) -> i32,
}

unsafe extern "C" {
    fn fopencookie(cookie: *mut c_void, mode: *const c_char, io: Functions) -> *mut c_void;
    fn setvbuf(f: *mut c_void, buf: *mut u8, mode: i32, size: usize) -> i32;
    fn fopen(path: *const u8, mode: *const u8) -> *mut c_void;
    fn fread(p: *mut u8, size: usize, n: usize, f: *mut c_void) -> usize;
    fn fwrite(p: *const u8, size: usize, n: usize, f: *mut c_void) -> usize;
    fn fclose(f: *mut c_void) -> i32;
    fn remove(path: *const u8) -> i32;
    fn rename(from: *const u8, to: *const u8) -> i32;
}

type Data = Arc<UnsafeCell<Vec<u8>>>;

struct Handle {
    data: Data,
    at: usize,
    stream: usize,
}

struct State {
    files: BTreeMap<Vec<u8>, Option<Data>>,
    streams: BTreeMap<usize, Data>,
}

static LOCK: compat::sync::Mutex = compat::sync::Mutex::new();
/// Only one save at a time: the saver thread and the exit path share the `.tmp` files.
static SAVING: compat::sync::Mutex = compat::sync::Mutex::new();
/// Set when the RAM copy differs from the card.
static DIRTY: AtomicBool = AtomicBool::new(false);

/// When the RAM copy last changed, on the monotonic clock.
static CHANGED_NS: AtomicU64 = AtomicU64::new(0);

/// The saver waits for this long without changes...
const QUIET_NS: u64 = 5_000_000_000;
/// ...but never leaves a change unsaved for much longer than this.
const MAX_WAIT_NS: u64 = 120_000_000_000;

fn changed() {
    CHANGED_NS.store(compat::Host::monotonic_ns(&crate::HOST), Ordering::Relaxed);
    DIRTY.store(true, Ordering::Release);
}

/// The database and its companions, as path endings after the database's name.
const PARTS: [&[u8]; 3] = [b"", b"-wal", b"-journal"];
static mut STATE: State = State { files: BTreeMap::new(), streams: BTreeMap::new() };

fn with<R>(run: impl FnOnce(&mut State) -> R) -> R {
    LOCK.lock(&crate::HOST, 0);
    // SAFETY: the lock is held.
    let result = run(unsafe { &mut *core::ptr::addr_of_mut!(STATE) });
    LOCK.unlock(&crate::HOST, 0);
    result
}

pub fn handles(path: &[u8]) -> bool {
    [&b"/rbx-storage.db"[..], b"/rbx-storage.db-wal", b"/rbx-storage.db-journal"]
        .iter()
        .any(|end| path.ends_with(end))
}

fn terminated(path: &[u8], suffix: &[u8]) -> Vec<u8> {
    let mut out = Vec::from(&b"sdmc:"[..]);
    out.extend_from_slice(path);
    out.extend_from_slice(suffix);
    out.push(0);
    out
}

fn load(path: &[u8]) -> Option<Data> {
    // SAFETY: NUL-terminated strings and a buffer of the stated size.
    unsafe {
        let f = fopen(terminated(path, b"").as_ptr(), b"rb\0".as_ptr());
        if f.is_null() {
            return None;
        }
        let mut data = Vec::new();
        let mut chunk = nxrs::alloc::vec![0u8; 0x40000];
        loop {
            let n = fread(chunk.as_mut_ptr(), 1, chunk.len(), f);
            if n == 0 {
                break;
            }
            data.extend_from_slice(&chunk[..n]);
        }
        fclose(f);
        Some(Arc::new(UnsafeCell::new(data)))
    }
}

/// The database path that `path` belongs to.
fn base(path: &[u8]) -> &[u8] {
    path.strip_suffix(b"-wal").or_else(|| path.strip_suffix(b"-journal")).unwrap_or(path)
}

/// Finishes a save that was cut off while it was replacing the files.
///
/// The `.commit` file exists only once every `.tmp` is complete. It lists the
/// files the save deletes, and ends with `end` so a partial one is ignored.
fn recover(base: &[u8]) {
    let marker = terminated(base, b".commit");
    // SAFETY: NUL-terminated strings and a buffer of the stated size.
    unsafe {
        let f = fopen(marker.as_ptr(), b"rb\0".as_ptr());
        if f.is_null() {
            return;
        }
        let mut list = nxrs::alloc::vec![0u8; 4096];
        let n = fread(list.as_mut_ptr(), 1, list.len(), f);
        fclose(f);
        list.truncate(n);
        if list.ends_with(b"end\n") {
            for part in PARTS {
                let path = [base, part].concat();
                if list.split(|&b| b == b'\n').any(|line| line == &path[..]) {
                    remove(terminated(&path, b"").as_ptr());
                    continue;
                }
                let tmp = terminated(&path, b".tmp");
                let t = fopen(tmp.as_ptr(), b"rb\0".as_ptr());
                if !t.is_null() {
                    fclose(t);
                    remove(terminated(&path, b"").as_ptr());
                    rename(tmp.as_ptr(), terminated(&path, b"").as_ptr());
                }
            }
        }
        remove(marker.as_ptr());
    }
}

fn entry<'a>(state: &'a mut State, path: &[u8]) -> &'a mut Option<Data> {
    // Before the first file of a database is read. No save can be touching it
    // yet, because saves only write files that are already in the map.
    let base = base(path);
    if !state.files.keys().any(|known| self::base(known) == base) {
        recover(base);
    }
    state.files.entry(Vec::from(path)).or_insert_with(|| load(path))
}

pub fn size(path: &[u8]) -> Option<i64> {
    // SAFETY: only read under the lock.
    with(|s| entry(s, path).as_ref().map(|d| unsafe { (&*d.get()).len() as i64 }))
}

pub fn unlink(path: &[u8]) -> bool {
    with(|s| {
        let removed = entry(s, path).take().is_some();
        if removed {
            changed();
        }
        removed
    })
}

pub fn open(path: &[u8], create: bool, truncate: bool) -> *mut c_void {
    with(|s| {
        let slot = entry(s, path);
        if slot.is_none() && create {
            *slot = Some(Arc::new(UnsafeCell::new(Vec::new())));
            changed();
        }
        let Some(data) = slot.clone() else { return core::ptr::null_mut() };
        if truncate {
            // SAFETY: the lock is held.
            unsafe { (&mut *data.get()).clear() };
            changed();
        }
        let cookie = Box::into_raw(Box::new(Handle { data: data.clone(), at: 0, stream: 0 }));
        let io = Functions { read, write, seek, close };
        // SAFETY: the cookie lives until `close`; 2 is _IONBF.
        unsafe {
            let stream = fopencookie(cookie.cast(), b"r+\0".as_ptr().cast(), io);
            if stream.is_null() {
                drop(Box::from_raw(cookie));
                return stream;
            }
            setvbuf(stream, core::ptr::null_mut(), 2, 0);
            (*cookie).stream = stream as usize;
            s.streams.insert(stream as usize, data);
            stream
        }
    })
}

pub fn truncate(stream: *mut c_void, len: i64) -> Option<bool> {
    with(|s| {
        let data = s.streams.get(&(stream as usize))?;
        // SAFETY: the lock is held.
        unsafe { (&mut *data.get()).resize(len.max(0) as usize, 0) };
        changed();
        Some(len >= 0)
    })
}

unsafe extern "C" fn read(cookie: *mut c_void, out: *mut u8, len: usize) -> isize {
    with(|_| {
        // SAFETY: a live handle, the lock is held, and `out` holds `len` bytes.
        unsafe {
            let h = &mut *cookie.cast::<Handle>();
            let data = &*h.data.get();
            let n = data.len().saturating_sub(h.at).min(len);
            if n != 0 {
                core::ptr::copy_nonoverlapping(data.as_ptr().add(h.at), out, n);
            }
            h.at += n;
            n as isize
        }
    })
}

unsafe extern "C" fn write(cookie: *mut c_void, from: *const u8, len: usize) -> isize {
    with(|_| {
        // SAFETY: a live handle, the lock is held, and `from` holds `len` bytes.
        unsafe {
            let h = &mut *cookie.cast::<Handle>();
            let data = &mut *h.data.get();
            let end = h.at + len;
            if data.len() < end {
                data.resize(end, 0);
            }
            data[h.at..end].copy_from_slice(core::slice::from_raw_parts(from, len));
            h.at = end;
            changed();
            len as isize
        }
    })
}

unsafe extern "C" fn seek(cookie: *mut c_void, off: *mut i64, whence: i32) -> i32 {
    with(|_| {
        // SAFETY: a live handle, the lock is held, and `off` is valid.
        unsafe {
            let h = &mut *cookie.cast::<Handle>();
            let base = match whence {
                0 => 0,
                1 => h.at as i64,
                2 => (&*h.data.get()).len() as i64,
                _ => return -1,
            };
            let to = base + *off;
            if to < 0 {
                return -1;
            }
            h.at = to as usize;
            *off = to;
            0
        }
    })
}

unsafe extern "C" fn close(cookie: *mut c_void) -> i32 {
    with(|s| {
        // SAFETY: from `open`, closed once.
        let h = unsafe { Box::from_raw(cookie.cast::<Handle>()) };
        s.streams.remove(&h.stream);
        0
    })
}

/// A file's path and contents, or `None` if it was deleted.
type Snapshot = Vec<(Vec<u8>, Option<Vec<u8>>)>;

/// `pause_ns` is slept after each chunk, so that the engine's own file requests
/// get in between.
fn write_all(path: &[u8], data: &[u8], pause_ns: u64) -> bool {
    // SAFETY: a NUL-terminated path and a buffer of the stated size.
    unsafe {
        let f = fopen(path.as_ptr(), b"wb\0".as_ptr());
        if f.is_null() {
            return false;
        }
        let mut n = 0;
        for chunk in data.chunks(0x20000) {
            let wrote = fwrite(chunk.as_ptr(), 1, chunk.len(), f);
            n += wrote;
            if wrote != chunk.len() {
                break;
            }
            if pause_ns != 0 {
                nxrs_sys::svcSleepThread(pause_ns as i64);
            }
        }
        fclose(f) == 0 && n == data.len()
    }
}

fn store(files: &Snapshot, pause_ns: u64) -> bool {
    let mut bases: Vec<&[u8]> = files.iter().map(|(path, _)| base(path)).collect();
    bases.sort();
    bases.dedup();
    for base in bases {
        let marker = terminated(base, b".commit");
        let mut list = Vec::new();
        // SAFETY: NUL-terminated strings.
        unsafe {
            remove(marker.as_ptr());
            for part in PARTS {
                remove(terminated(&[base, part].concat(), b".tmp").as_ptr());
            }
        }
        let group = || files.iter().filter(move |(path, _)| self::base(path) == base);
        for (path, data) in group() {
            match data {
                Some(data) => {
                    if !write_all(&terminated(path, b".tmp"), data, pause_ns) {
                        return false;
                    }
                }
                None => {
                    list.extend_from_slice(path);
                    list.push(b'\n');
                }
            }
        }
        list.extend_from_slice(b"end\n");
        if !write_all(&marker, &list, 0) {
            return false;
        }
        // From here on, `recover` can finish the job.
        let mut done = true;
        for (path, data) in group() {
            // SAFETY: NUL-terminated strings.
            unsafe {
                remove(terminated(path, b"").as_ptr());
                if data.is_some() {
                    done &= rename(terminated(path, b".tmp").as_ptr(), terminated(path, b"").as_ptr()) == 0;
                }
            }
        }
        if !done {
            return false;
        }
        // SAFETY: a NUL-terminated string.
        unsafe { remove(marker.as_ptr()) };
    }
    true
}

/// Writes the RAM copy to the card, if it changed since the last save.
pub fn save() {
    save_paced(0);
}

fn save_paced(pause_ns: u64) {
    SAVING.lock(&crate::HOST, 0);
    // Copy under the lock, so the card gets one moment in time and the engine
    // is not held up by the SD card.
    let files: Option<Snapshot> = with(|s| {
        DIRTY.swap(false, Ordering::AcqRel).then(|| {
            s.files
                .iter()
                // SAFETY: the lock is held.
                .map(|(path, data)| (path.clone(), data.as_ref().map(|d| unsafe { (&*d.get()).clone() })))
                .collect()
        })
    });
    if let Some(files) = files {
        let size: usize = files.iter().filter_map(|(_, data)| data.as_ref()).map(Vec::len).sum();
        if store(&files, pause_ns) {
            crate::log::line(&nxrs::alloc::format!("database saved, {} KiB", size >> 10));
        } else {
            // Counts as a new change, so the retry waits instead of looping.
            changed();
            crate::log::line("database save FAILED");
        }
    }
    SAVING.unlock(&crate::HOST, 0);
}

/// Saves once the database has been quiet for a while, for the exits that never
/// reach the end of `main`: crashes, aborts and power loss.
pub fn start_saver() {
    let started = compat::Host::spawn(
        &crate::HOST,
        0x10000,
        Box::new(|| {
            // When the saver first saw the changes that are not on the card yet.
            let mut since = None;
            loop {
                // SAFETY: sleeps the calling thread.
                unsafe { nxrs_sys::svcSleepThread(1_000_000_000) };
                if !DIRTY.load(Ordering::Acquire) {
                    since = None;
                    continue;
                }
                let now = compat::Host::monotonic_ns(&crate::HOST);
                let first = *since.get_or_insert(now);
                let quiet = now.saturating_sub(CHANGED_NS.load(Ordering::Relaxed)) >= QUIET_NS;
                if quiet || now - first >= MAX_WAIT_NS {
                    // 2 ms between chunks; the save on exit does not pause.
                    save_paced(2_000_000);
                    since = None;
                }
            }
        }),
    );
    if !started {
        crate::log::line("database saver thread did not start");
    }
}
