use compat::cow::Contents;
use compat::journal::{self, Change, Disk};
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
    fn fseek(f: *mut c_void, off: i64, whence: i32) -> i32;
    fn remove(path: *const u8) -> i32;
    fn rename(from: *const u8, to: *const u8) -> i32;
}

struct Body {
    contents: Contents,
    /// Goes up with every change, and is never the same for two states of a path.
    version: u64,
}

type Data = Arc<UnsafeCell<Body>>;

struct File {
    data: Option<Data>,
    /// The version while there is no data.
    gone: u64,
    /// The version that is on the card.
    saved: u64,
    /// What is on the card, if there is a file and nothing went wrong. It shares
    /// the memory of all that has not changed since.
    card: Option<Contents>,
}

impl File {
    fn version(&self) -> u64 {
        // SAFETY: files are only touched under the lock.
        self.data.as_ref().map_or(self.gone, |d| unsafe { (*d.get()).version })
    }
}

struct Handle {
    data: Data,
    at: usize,
    stream: usize,
}

struct State {
    files: BTreeMap<Vec<u8>, File>,
    streams: BTreeMap<usize, Data>,
}

static LOCK: compat::sync::Mutex = compat::sync::Mutex::new();
/// Only one save at a time: the saver thread and the exit path share the `.tmp` files.
static SAVING: compat::sync::Mutex = compat::sync::Mutex::new();
/// Set when the RAM copy differs from the card.
static DIRTY: AtomicBool = AtomicBool::new(false);

/// A save is writing to the card right now.
pub static ACTIVE: AtomicBool = AtomicBool::new(false);

/// When the RAM copy last changed, on the monotonic clock.
static CHANGED_NS: AtomicU64 = AtomicU64::new(0);

/// The saver waits for this long without changes...
const QUIET_NS: u64 = 5_000_000_000;
/// ...but never leaves a change unsaved for much longer than this.
const MAX_WAIT_NS: u64 = 120_000_000_000;

/// Returns the version of the new state.
fn changed() -> u64 {
    static VERSION: AtomicU64 = AtomicU64::new(0);
    CHANGED_NS.store(compat::Host::monotonic_ns(&crate::HOST), Ordering::Relaxed);
    DIRTY.store(true, Ordering::Release);
    VERSION.fetch_add(1, Ordering::Relaxed) + 1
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
        setvbuf(f, core::ptr::null_mut(), 2, 0);
        // To the end, whatever size the file system reports: an empty result here
        // would later be saved over the real database.
        let mut contents = Contents::new();
        let mut buffer = nxrs::alloc::vec![0u8; 0x40000];
        loop {
            let n = fread(buffer.as_mut_ptr(), 1, buffer.len(), f);
            if n == 0 {
                break;
            }
            contents.write_at(contents.len(), &buffer[..n]);
        }
        fclose(f);
        Some(Arc::new(UnsafeCell::new(Body { contents, version: 0 })))
    }
}

/// The database path that `path` belongs to.
fn base(path: &[u8]) -> &[u8] {
    path.strip_suffix(b"-wal").or_else(|| path.strip_suffix(b"-journal")).unwrap_or(path)
}

fn entry<'a>(state: &'a mut State, path: &[u8]) -> &'a mut File {
    if !state.files.contains_key(path) {
        // Before the first file of a database is read. No save can be touching it
        // yet, because saves only write files that are already in the map.
        let base = base(path);
        if !state.files.keys().any(|known| self::base(known) == base) {
            journal::recover(&Card { pause_ns: 0 }, base, &PARTS);
        }
        let data = load(path);
        // SAFETY: nobody else has it yet.
        let card = data.as_ref().map(|d| unsafe { (*d.get()).contents.clone() });
        state.files.insert(Vec::from(path), File { data, gone: 0, saved: 0, card });
    }
    state.files.get_mut(path).unwrap()
}

pub fn size(path: &[u8]) -> Option<i64> {
    // SAFETY: only read under the lock.
    with(|s| entry(s, path).data.as_ref().map(|d| unsafe { (*d.get()).contents.len() as i64 }))
}

pub fn unlink(path: &[u8]) -> bool {
    with(|s| {
        let file = entry(s, path);
        let removed = file.data.take().is_some();
        if removed {
            file.gone = changed();
        }
        removed
    })
}

pub fn open(path: &[u8], create: bool, truncate: bool) -> *mut c_void {
    with(|s| {
        let slot = &mut entry(s, path).data;
        if slot.is_none() && create {
            let body = Body { contents: Contents::new(), version: changed() };
            *slot = Some(Arc::new(UnsafeCell::new(body)));
        }
        let Some(data) = slot.clone() else { return core::ptr::null_mut() };
        if truncate {
            // SAFETY: the lock is held.
            unsafe { *data.get() = Body { contents: Contents::new(), version: changed() } };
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
        let body = unsafe { &mut *data.get() };
        body.contents.resize(len.max(0) as usize);
        body.version = changed();
        Some(len >= 0)
    })
}

pub fn stream_size(stream: *mut c_void) -> Option<i64> {
    with(|s| {
        let data = s.streams.get(&(stream as usize))?;
        // SAFETY: the lock is held.
        Some(unsafe { (*data.get()).contents.len() as i64 })
    })
}

/// Positional read directly from RAM, bypassing stdio seek/tell round trips.
pub unsafe fn pread(stream: *mut c_void, out: *mut u8, len: usize, at: i64) -> Option<isize> {
    with(|s| {
        let data = s.streams.get(&(stream as usize))?;
        // SAFETY: the lock is held and `out` holds `len` bytes.
        unsafe {
            let out = core::slice::from_raw_parts_mut(out, len);
            Some((*data.get()).contents.read_at(at as usize, out) as isize)
        }
    })
}

/// Positional write directly to RAM, bypassing stdio seek/tell round trips.
pub unsafe fn pwrite(stream: *mut c_void, from: *const u8, len: usize, at: i64) -> Option<isize> {
    with(|s| {
        let data = s.streams.get(&(stream as usize))?;
        // SAFETY: the lock is held and `from` holds `len` bytes.
        unsafe {
            // An empty write does not extend the file.
            if len == 0 {
                return Some(0);
            }
            let body = &mut *data.get();
            body.contents.write_at(at as usize, core::slice::from_raw_parts(from, len));
            body.version = changed();
            Some(len as isize)
        }
    })
}

unsafe extern "C" fn read(cookie: *mut c_void, out: *mut u8, len: usize) -> isize {
    with(|_| {
        // SAFETY: a live handle, the lock is held, and `out` holds `len` bytes.
        unsafe {
            let h = &mut *cookie.cast::<Handle>();
            if len == 0 {
                return 0;
            }
            let n = (*h.data.get()).contents.read_at(h.at, core::slice::from_raw_parts_mut(out, len));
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
            if len == 0 {
                return 0;
            }
            let body = &mut *h.data.get();
            body.contents.write_at(h.at, core::slice::from_raw_parts(from, len));
            body.version = changed();
            h.at += len;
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
                2 => (*h.data.get()).contents.len() as i64,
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

/// `pause_ns` is slept after every `WRITE` bytes, so that the engine's own file
/// requests get in between.
struct Card {
    pause_ns: u64,
}

const WRITE: usize = 0x20000;

impl Card {
    /// Writes each part, after a seek if it has a position, and closes the file.
    fn put<'a>(
        &self,
        path: &[u8],
        mode: &core::ffi::CStr,
        parts: &mut dyn Iterator<Item = (Option<u64>, &'a [u8])>,
    ) -> bool {
        // SAFETY: NUL-terminated strings and buffers of the stated size.
        unsafe {
            let f = fopen(terminated(path, b"").as_ptr(), mode.as_ptr().cast());
            if f.is_null() {
                return false;
            }
            setvbuf(f, core::ptr::null_mut(), 0, WRITE);
            let (mut complete, mut since_pause, mut position) = (true, 0, 0);
            for (at, data) in parts {
                // A seek writes the buffer out, so not for parts that adjoin.
                let to = at.unwrap_or(position);
                if (to != position && fseek(f, to as i64, 0) != 0)
                    || fwrite(data.as_ptr(), 1, data.len(), f) != data.len()
                {
                    complete = false;
                    break;
                }
                position = to + data.len() as u64;
                since_pause += data.len();
                if self.pause_ns != 0 && since_pause >= WRITE {
                    since_pause = 0;
                    nxrs_sys::svcSleepThread(self.pause_ns as i64);
                }
            }
            fclose(f) == 0 && complete
        }
    }
}

impl Disk for Card {
    fn exists(&self, path: &[u8]) -> bool {
        // SAFETY: NUL-terminated strings.
        unsafe {
            let f = fopen(terminated(path, b"").as_ptr(), b"rb\0".as_ptr());
            !f.is_null() && fclose(f) == 0
        }
    }

    fn read(&self, path: &[u8]) -> Option<Vec<u8>> {
        // SAFETY: NUL-terminated strings and a buffer of the stated size.
        unsafe {
            let f = fopen(terminated(path, b"").as_ptr(), b"rb\0".as_ptr());
            if f.is_null() {
                return None;
            }
            let mut data = Vec::new();
            let mut buffer = nxrs::alloc::vec![0u8; 0x10000];
            loop {
                let n = fread(buffer.as_mut_ptr(), 1, buffer.len(), f);
                if n == 0 {
                    break;
                }
                data.extend_from_slice(&buffer[..n]);
            }
            fclose(f);
            Some(data)
        }
    }

    fn write(&self, path: &[u8], pieces: &mut dyn Iterator<Item = &[u8]>) -> bool {
        self.put(path, c"wb", &mut pieces.map(|data| (None, data)))
    }

    fn write_at(&self, path: &[u8], parts: &mut dyn Iterator<Item = (u64, &[u8])>) -> bool {
        self.put(path, c"r+b", &mut parts.map(|(at, data)| (Some(at), data)))
    }

    fn remove(&self, path: &[u8]) {
        // SAFETY: a NUL-terminated string.
        unsafe { remove(terminated(path, b"").as_ptr()) };
    }

    fn rename(&self, from: &[u8], to: &[u8]) -> bool {
        // SAFETY: NUL-terminated strings.
        unsafe { rename(terminated(from, b"").as_ptr(), terminated(to, b"").as_ptr()) == 0 }
    }
}

struct Snapshot {
    path: Vec<u8>,
    version: u64,
    /// `None` if the file was deleted.
    new: Option<Contents>,
    old: Option<Contents>,
}

/// Returns how many bytes it wrote.
fn store(files: &[Snapshot], pause_ns: u64) -> Option<usize> {
    let mut bases: Vec<&[u8]> = files.iter().map(|file| base(&file.path)).collect();
    bases.sort();
    bases.dedup();
    let mut written = 0;
    for base in bases {
        let changes: Vec<Change> = files
            .iter()
            .filter(|file| self::base(&file.path) == base)
            .map(|file| Change { path: &file.path, new: file.new.as_ref(), old: file.old.as_ref() })
            .collect();
        written += journal::save(&Card { pause_ns }, base, &PARTS, &changes)?;
    }
    Some(written)
}

/// Writes the RAM copy to the card, if it changed since the last save.
pub fn save() {
    save_paced(0);
}

fn save_paced(pause_ns: u64) {
    SAVING.lock(&crate::HOST, 0);
    // Copied under the lock, so the card gets one moment in time. The copy shares
    // its memory with the files, so this takes microseconds.
    let files: Vec<Snapshot> = with(|s| {
        if !DIRTY.swap(false, Ordering::AcqRel) {
            return Vec::new();
        }
        s.files
            .iter()
            .filter(|(_, file)| file.version() != file.saved)
            .map(|(path, file)| {
                // SAFETY: the lock is held.
                let new = file.data.as_ref().map(|d| unsafe { (*d.get()).contents.clone() });
                Snapshot { path: path.clone(), version: file.version(), new, old: file.card.clone() }
            })
            .collect()
    });
    if !files.is_empty() {
        ACTIVE.store(true, Ordering::Relaxed);
        let start = compat::Host::monotonic_ns(&crate::HOST);
        let size: usize = files.iter().filter_map(|file| file.new.as_ref()).map(Contents::len).sum();
        let written = store(&files, pause_ns);
        with(|s| {
            for file in files {
                let known = entry(s, &file.path);
                if written.is_some() {
                    known.saved = file.version;
                    known.card = file.new;
                } else {
                    // Whatever is there now, the next save replaces all of it.
                    known.card = None;
                }
            }
        });
        if let Some(written) = written {
            let ms = (compat::Host::monotonic_ns(&crate::HOST) - start) / 1_000_000;
            crate::log::line(&nxrs::alloc::format!(
                "database saved, wrote {} of {} KiB in {ms} ms", written >> 10, size >> 10
            ));
        } else {
            // Counts as a new change, so the retry waits instead of looping.
            changed();
            crate::log::line("database save FAILED");
        }
        ACTIVE.store(false, Ordering::Relaxed);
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
