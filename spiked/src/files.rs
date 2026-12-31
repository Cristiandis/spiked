//! File system imports, on libnx's `fsFs*` calls, with Bionic's struct layouts.
use compat::abi::{self, set_errno};
use core::ffi::{CStr, c_char};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use nxrs::alloc::{alloc::{Layout, alloc_zeroed}, boxed::Box};
use nxrs_sys as sys;

const ENOENT: i32 = 2;
const EIO: i32 = 5;
const ENOMEM: i32 = 12;
const EINVAL: i32 = 22;
const ERANGE: i32 = 34;
/// Where relative paths start.
const CWD: &[u8] = b"/switch/spiked";

fn fail(code: i32) -> i32 {
    set_errno(code);
    -1
}

/// Formats a normalized path into a Horizon `FS_MAX_PATH` stack buffer without heap allocation.
pub(crate) fn sd_path_from_clean(clean: &[u8]) -> Option<[c_char; 0x301]> {
    let prefix_len = if clean.first() != Some(&b'/') { CWD.len() + 1 } else { 0 };
    if prefix_len + clean.len() > 0x300 {
        return None;
    }
    let mut out = [0 as c_char; 0x301];
    let dst = out.as_mut_ptr().cast::<u8>();
    // SAFETY: `prefix_len + clean.len() <= 0x300 < 0x301`, leaving trailing NUL bytes.
    unsafe {
        if prefix_len != 0 {
            core::ptr::copy_nonoverlapping(CWD.as_ptr(), dst, CWD.len());
            *dst.add(CWD.len()) = b'/';
        }
        core::ptr::copy_nonoverlapping(clean.as_ptr(), dst.add(prefix_len), clean.len());
    }
    Some(out)
}

/// # Safety
/// `path` must be NUL terminated.
unsafe fn sd_path_buf(path: *const c_char) -> Option<[c_char; 0x301]> {
    // SAFETY: per the contract.
    let path = unsafe { CStr::from_ptr(path) }.to_bytes();
    let clean = compat::path::normalize(path);
    sd_path_from_clean(&clean)
}

fn sd() -> *mut sys::FsFileSystem {
    // SAFETY: the SD card is mounted by newlib's startup code.
    unsafe { sys::fsdevGetDeviceFileSystem(c"sdmc".as_ptr()) }
}

/// `Some(true)` for a directory, `None` if the path does not exist.
pub fn kind(path: &[c_char; 0x301]) -> Option<bool> {
    // SAFETY: `sd_path_from_clean` leaves it NUL terminated.
    let name = unsafe { CStr::from_ptr(path.as_ptr()) }.to_bytes();
    if crate::ramfs::handles(name) {
        return crate::ramfs::size(name).map(|_| false);
    }
    let mut kind: sys::FsDirEntryType = 0;
    // SAFETY: full-size path buffer and a valid out pointer.
    let rc = unsafe { sys::fsFsGetEntryType(sd(), path.as_ptr(), &mut kind) };
    (rc == 0).then(|| kind == sys::FsDirEntryType_FsDirEntryType_Dir)
}

/// Directory flag and size, or `None` if the path does not exist.
fn lookup(path: &[c_char; 0x301]) -> Option<(bool, i64)> {
    // SAFETY: `sd_path_from_clean` leaves it NUL terminated.
    let name = unsafe { CStr::from_ptr(path.as_ptr()) }.to_bytes();
    if crate::ramfs::handles(name) {
        return crate::ramfs::size(name).map(|size| (false, size));
    }
    // SAFETY: full-size path buffer and valid out pointers throughout.
    unsafe {
        let mut kind: sys::FsDirEntryType = 0;
        if sys::fsFsGetEntryType(sd(), path.as_ptr(), &mut kind) != 0 {
            return None;
        }
        if kind == sys::FsDirEntryType_FsDirEntryType_Dir {
            return Some((true, 0));
        }
        let mut file: sys::FsFile = core::mem::zeroed();
        let mut size = 0;
        // 1 is FsOpenMode_Read.
        let rc = sys::fsFsOpenFile(sd(), path.as_ptr(), 1, &mut file);
        if rc == 0 {
            sys::fsFileGetSize(&mut file, &mut size);
            sys::fsFileClose(&mut file);
        } else {
            let name = CStr::from_ptr(path.as_ptr()).to_bytes();
            let inode = crate::host::path_inode(&compat::path::normalize(name));
            match crate::host::open_size(inode) {
                Some(open) => size = open,
                None => crate::log::line(&nxrs::alloc::format!(
                    "stat size unknown, reporting 0: rc={rc:#x} {}",
                    nxrs::alloc::string::String::from_utf8_lossy(name)
                )),
            }
        }
        Some((false, size))
    }
}

/// Bionic's AArch64 `struct stat`.
#[repr(C)]
struct Stat {
    dev: u64,
    ino: u64,
    mode: u32,
    nlink: u32,
    uid: u32,
    gid: u32,
    rdev: u64,
    pad1: u64,
    size: i64,
    blksize: i32,
    pad2: i32,
    blocks: i64,
    times: [i64; 6],
    unused: [u32; 2],
}
const _: () = assert!(size_of::<Stat>() == 128);

/// AArch64 Bionic `struct statvfs`.
#[repr(C)]
struct StatVfs {
    bsize: u64,
    frsize: u64,
    blocks: u64,
    bfree: u64,
    bavail: u64,
    files: u64,
    ffree: u64,
    favail: u64,
    fsid: u64,
    flags: u64,
    namemax: u64,
    spare: [i32; 6],
}
const _: () = assert!(size_of::<StatVfs>() == 112);

fn fill(out: *mut Stat, directory: bool, size: i64, inode: u64) {
    static INODE: AtomicU64 = AtomicU64::new(1);
    // SAFETY: the caller passes a `struct stat`; zero is valid for all of it.
    unsafe {
        core::ptr::write_bytes(out, 0, 1);
        let s = &mut *out;
        s.dev = 1;
        s.ino = if inode == 0 { INODE.fetch_add(1, Relaxed) } else { inode };
        s.mode = if directory { 0o040755 } else { 0o100644 };
        s.nlink = 1;
        s.uid = 10000;
        s.gid = 10000;
        s.size = size;
        s.blksize = 0x4000;
        s.blocks = (size + 511) / 512;
    }
}

/// Bionic's `struct dirent`.
#[repr(C)]
pub struct Dirent {
    ino: u64,
    off: i64,
    reclen: u16,
    kind: u8,
    name: [u8; 256],
}

const DIR_BATCH: usize = 32;

struct Dir {
    handle: sys::FsDir,
    position: i64,
    entry: Dirent,
    entries: [sys::FsDirectoryEntry; DIR_BATCH],
    buffered: usize,
    index: usize,
}

macro_rules! with_path {
    ($path:expr, |$p:ident| $body:expr) => {
        // SAFETY: Android callers pass NUL-terminated paths.
        match unsafe { sd_path_buf($path) } {
            Some($p) => $body,
            None => fail(EINVAL),
        }
    };
}

fn status(rc: u32) -> i32 {
    if rc == 0 { 0 } else { fail(EIO) }
}

/// Bionic's AArch64 `struct statfs`.
#[repr(C)]
pub(crate) struct StatFs {
    f_type: u64,
    f_bsize: u64,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_fsid: [i32; 2],
    f_namelen: u64,
    f_frsize: u64,
    f_flags: u64,
    f_spare: [u64; 4],
}
const _: () = assert!(size_of::<StatFs>() == 120);

/// Linux `PROC_SUPER_MAGIC`, the filesystem type Roblox expects for `/proc`.
const PROC_SUPER_MAGIC: u64 = 0x9fa0;
/// Linux `MSDOS_SUPER_MAGIC`, used for the SD card volume.
const MSDOS_SUPER_MAGIC: u64 = 0x4d44;

fn is_proc(path: &[u8]) -> bool {
    path == b"/proc" || path.starts_with(b"/proc/")
}

unsafe fn fill_procfs(out: *mut StatFs) {
    // SAFETY: checked non-null output pointer to Bionic's statfs layout.
    unsafe {
        out.write(StatFs {
            f_type: PROC_SUPER_MAGIC,
            f_bsize: 4096,
            f_blocks: 0,
            f_bfree: 0,
            f_bavail: 0,
            f_files: 0,
            f_ffree: 0,
            f_fsid: [1, 0],
            f_namelen: 255,
            f_frsize: 4096,
            f_flags: 0,
            f_spare: [0; 4],
        });
    }
}

unsafe fn sd_space() -> Option<(u64, u64)> {
    const TTL_NS: u64 = 5_000_000_000;
    static UPDATED_NS: AtomicU64 = AtomicU64::new(0);
    static CACHED_TOTAL: AtomicU64 = AtomicU64::new(0);
    static CACHED_FREE: AtomicU64 = AtomicU64::new(0);
    let now = compat::Host::monotonic_ns(&crate::HOST);
    let updated = UPDATED_NS.load(Acquire);
    if updated != 0 && now.saturating_sub(updated) < TTL_NS {
        return Some((CACHED_TOTAL.load(Relaxed), CACHED_FREE.load(Relaxed)));
    }
    let mut total = 0i64;
    let mut free = 0i64;
    // SAFETY: valid libnx calls.
    let ok = unsafe {
        let fs = sd();
        !fs.is_null()
            && sys::fsFsGetTotalSpace(fs, c"/".as_ptr(), &mut total) == 0
            && sys::fsFsGetFreeSpace(fs, c"/".as_ptr(), &mut free) == 0
    };
    if ok && total >= 0 && free >= 0 {
        let (total, free) = (total as u64, free as u64);
        CACHED_TOTAL.store(total, Relaxed);
        CACHED_FREE.store(free, Relaxed);
        UPDATED_NS.store(now.max(1), Release);
        Some((total, free))
    } else {
        None
    }
}

fn fill_sd_fs(out: *mut StatFs, total: u64, free: u64) {
    const BLOCK: u64 = 4096;
    // SAFETY: checked non-null output pointer to Bionic's statfs layout.
    unsafe {
        out.write(StatFs {
            f_type: MSDOS_SUPER_MAGIC,
            f_bsize: BLOCK,
            f_blocks: total / BLOCK,
            f_bfree: free / BLOCK,
            f_bavail: free / BLOCK,
            f_files: 0,
            f_ffree: 0,
            f_fsid: [1, 0],
            f_namelen: 255,
            f_frsize: BLOCK,
            f_flags: 0,
            f_spare: [0; 4],
        });
    }
}

/// `statfs`: an errno on failure, else 0.
pub(crate) unsafe extern "C" fn statfs(path: *const c_char, out: *mut StatFs) -> i32 {
    if out.is_null() || path.is_null() {
        return fail(EINVAL);
    }
    // SAFETY: NUL-terminated path from the caller.
    let name = unsafe { CStr::from_ptr(path) }.to_bytes();
    let clean = compat::path::normalize(name);
    if is_proc(&clean) {
        // SAFETY: checked non-null output pointer.
        unsafe { fill_procfs(out) };
        return 0;
    }
    let Some((total, free)) = (unsafe { sd_space() }) else {
        return fail(EIO);
    };
    fill_sd_fs(out, total, free);
    0
}

/// `fstatfs`: an errno on failure, else 0.
pub(crate) unsafe extern "C" fn fstatfs(fd: i32, out: *mut StatFs) -> i32 {
    if out.is_null() {
        return fail(EINVAL);
    }
    if crate::host::fd_is_proc(i64::from(fd)) {
        // SAFETY: checked non-null output pointer.
        unsafe { fill_procfs(out) };
        return 0;
    }
    let Some((total, free)) = (unsafe { sd_space() }) else {
        return fail(EIO);
    };
    fill_sd_fs(out, total, free);
    0
}

unsafe extern "C" fn stat(path: *const c_char, out: *mut Stat) -> i32 {
    if path.is_null() {
        return fail(EINVAL);
    }
    // SAFETY: NUL-terminated path from the caller.
    let name = unsafe { CStr::from_ptr(path) }.to_bytes();
    let clean = compat::path::normalize(name);
    // Fake `/proc` files report their text length.
    if let Some(size) = crate::shim::procfs_size(&clean) {
        fill(out, false, size as i64, crate::host::path_inode(&clean));
        return 0;
    }
    let Some(p) = sd_path_from_clean(&clean) else {
        return fail(EINVAL);
    };
    let found = crate::slow::path("stat", &clean, || lookup(&p));
    crate::trace::file("stat", name, format_args!("{found:?} (directory, size)"));
    match found {
        Some((dir, size)) => {
            fill(out, dir, size, crate::host::path_inode(&clean));
            0
        }
        None => fail(ENOENT),
    }
}

unsafe extern "C" fn statvfs(path: *const c_char, out: *mut StatVfs) -> i32 {
    if out.is_null() {
        return fail(EINVAL);
    }
    // Roblox reads the filesystem type of `/proc` and expects Linux's value.
    if !path.is_null() {
        // SAFETY: NUL-terminated path from the caller.
        let name = unsafe { CStr::from_ptr(path) }.to_bytes();
        if is_proc(&compat::path::normalize(name)) {
            // SAFETY: checked non-null output pointer to Bionic's statvfs layout.
            unsafe {
                out.write(StatVfs {
                    bsize: 4096,
                    frsize: 4096,
                    blocks: 0,
                    bfree: 0,
                    bavail: 0,
                    files: 0,
                    ffree: 0,
                    favail: 0,
                    fsid: PROC_SUPER_MAGIC,
                    flags: 0,
                    namemax: 255,
                    spare: [0; 6],
                });
            }
            return 0;
        }
    }
    // Query the mounted SD volume directly. Android's data/cache directories
    // are hosted on this volume by the port, so callers get useful capacity
    // information even when their Android path is synthetic.
    let Some((total, free)) = (unsafe { sd_space() }) else {
        return fail(EIO);
    };
    const BLOCK: u64 = 4096;
    // SAFETY: checked non-null output pointer to Bionic's statvfs layout.
    unsafe {
        out.write(StatVfs {
            bsize: BLOCK,
            frsize: BLOCK,
            blocks: total / BLOCK,
            bfree: free / BLOCK,
            bavail: free / BLOCK,
            files: 0,
            ffree: 0,
            favail: 0,
            fsid: 1,
            flags: 0,
            namemax: 255,
            spare: [0; 6],
        });
    }
    0
}

fn descriptor_size(fd: i32) -> i64 {
    let io = |off: i64, whence: u64| {
        // SAFETY: lseek takes no pointers.
        unsafe { seek(fd, off, whence) }
    };
    let here = io(0, 1);
    let end = io(0, 2);
    io(here, 0);
    end
}

fn cached_fn(cache: &AtomicUsize, resolve: impl FnOnce() -> u64) -> usize {
    let addr = cache.load(Relaxed);
    if addr != 0 {
        return addr;
    }
    let resolved = resolve() as usize;
    if resolved != 0 {
        cache.store(resolved, Relaxed);
    }
    resolved
}

/// # Safety
/// No pointers are involved.
unsafe fn seek(fd: i32, off: i64, whence: u64) -> i64 {
    static LSEEK: AtomicUsize = AtomicUsize::new(0);
    let addr = cached_fn(&LSEEK, || compat::resolve("lseek").unwrap_or(0));
    let f: unsafe extern "C" fn(u64, u64, u64) -> i64 =
        // SAFETY: `lseek` in compat has this signature.
        unsafe { core::mem::transmute(addr as *const u8) };
    // SAFETY: as above.
    unsafe { f(fd as u64, off as u64, whence) }
}

/// Calls compat's `read` or `write`.
unsafe fn transfer(name: &str, fd: i32, buf: *mut u8, len: usize) -> i64 {
    static READ: AtomicUsize = AtomicUsize::new(0);
    static WRITE: AtomicUsize = AtomicUsize::new(0);
    let addr = match name {
        "read" => cached_fn(&READ, || abi_address("read")),
        "write" => cached_fn(&WRITE, || abi_address("write")),
        _ => abi_address(name) as usize,
    };
    let f: unsafe extern "C" fn(u64, u64, u64) -> i64 =
        // SAFETY: both have this signature.
        unsafe { core::mem::transmute(addr as *const u8) };
    // SAFETY: the caller's buffer.
    unsafe { f(fd as u64, buf as u64, len as u64) }
}

fn abi_address(name: &str) -> u64 {
    abi::resolve(name)
        .or_else(|| compat::resolve(name))
        .unwrap_or(0)
}

unsafe extern "C" fn fstat(fd: i32, out: *mut Stat) -> i32 {
    let size = crate::host::fstat_size(fd).unwrap_or_else(|| descriptor_size(fd));
    if size < 0 {
        return -1;
    }
    fill(out, false, size, crate::host::file_inode(fd as i64));
    0
}

/// Serialises the seek, transfer, seek sequence of positional I/O.
static POSITION: [compat::sync::Mutex; 16] = [const { compat::sync::Mutex::new() }; 16];

pub(crate) fn positional<R>(fd: i32, run: impl FnOnce() -> R) -> R {
    let lock = &POSITION[fd as usize % POSITION.len()];
    lock.lock(&crate::HOST, 0);
    let result = run();
    lock.unlock(&crate::HOST, 0);
    result
}

unsafe extern "C" fn fsync(fd: i32) -> i32 {
    unsafe extern "C" {
        fn fflush(f: *mut core::ffi::c_void) -> i32;
    }
    match crate::host::fd_stream(fd) {
        // SAFETY: a live stream from the descriptor table.
        Some(fp) if unsafe { fflush(fp) } != 0 => fail(EIO),
        _ => 0,
    }
}

unsafe extern "C" fn pread(fd: i32, buf: *mut u8, len: usize, at: i64) -> i64 {
    if let Some(n) = unsafe { crate::host::pread_file(fd, buf, len, at) } {
        return n;
    }
    // SAFETY: the caller's buffer; the position is restored afterwards.
    positional(fd, || unsafe {
        let here = seek(fd, 0, 1);
        if here < 0 || seek(fd, at, 0) < 0 {
            return -1;
        }
        let n = transfer("read", fd, buf, len);
        seek(fd, here, 0);
        n
    })
}

unsafe extern "C" fn pwrite(fd: i32, buf: *mut u8, len: usize, at: i64) -> i64 {
    if let Some(n) = unsafe { crate::host::pwrite_file(fd, buf, len, at) } {
        return n;
    }
    // SAFETY: the caller's buffer; the position is restored afterwards.
    positional(fd, || unsafe {
        let here = seek(fd, 0, 1);
        if here < 0 || seek(fd, at, 0) < 0 {
            return -1;
        }
        let n = transfer("write", fd, buf, len);
        seek(fd, here, 0);
        n
    })
}

unsafe extern "C" fn writev(fd: i32, parts: *const [usize; 2], count: i32) -> i64 {
    let count = count.max(0) as usize;
    if count == 0 {
        return 0;
    }
    if crate::network::raw_fd(fd).is_some() {
        const INLINE: usize = 2048;
        let total_len: usize = (0..count).map(|i| unsafe { (*parts.add(i))[1] }).sum();
        if count > 1 && total_len <= INLINE {
            let mut buf = core::mem::MaybeUninit::<[u8; INLINE]>::uninit();
            let dst = buf.as_mut_ptr().cast::<u8>();
            let mut pos = 0;
            for i in 0..count {
                // SAFETY: an array of `count` iovecs.
                let [base, len] = unsafe { *parts.add(i) };
                if len != 0 {
                    unsafe { core::ptr::copy_nonoverlapping(base as *const u8, dst.add(pos), len) };
                    pos += len;
                }
            }
            let n = unsafe { crate::network::transmit(fd, dst, pos) };
            return if n < 0 { i64::from(fail((-n) as i32)) } else { n };
        }
    }
    let direct_host = crate::host::has_fd(fd) || crate::network::raw_fd(fd).is_some();
    let mut total = 0;
    for i in 0..count {
        // SAFETY: an array of `count` iovecs.
        let [base, len] = unsafe { *parts.add(i) };
        // SAFETY: each iovec describes a readable buffer.
        let n = if direct_host {
            let r = compat::Host::write_file(&crate::HOST, fd as u64, base as *const u8, len);
            if r < 0 { i64::from(fail((-r) as i32)) } else { r }
        } else {
            unsafe { transfer("write", fd, base as *mut u8, len) }
        };
        if n < 0 {
            return if total == 0 { -1 } else { total };
        }
        total += n;
    }
    total
}

unsafe extern "C" fn access(path: *const c_char, _mode: i32) -> i32 {
    if !path.is_null() {
        // SAFETY: NUL-terminated path from the caller.
        let name = unsafe { CStr::from_ptr(path) }.to_bytes();
        if crate::shim::is_procfs(&compat::path::normalize(name)) {
            return 0;
        }
    }
    with_path!(path, |p| if kind(&p).is_some() { 0 } else { fail(ENOENT) })
}

unsafe extern "C" fn mkdir(path: *const c_char, _mode: u32) -> i32 {
    with_path!(path, |p| if kind(&p).is_some() {
        fail(17) // EEXIST
    } else {
        // SAFETY: full-size path buffer.
        status(unsafe { sys::fsFsCreateDirectory(sd(), p.as_ptr()) })
    })
}

unsafe extern "C" fn unlink(path: *const c_char) -> i32 {
    with_path!(path, |p| match kind(&p) {
        // SAFETY: `sd_path_from_clean` leaves it NUL terminated.
        Some(_) if crate::ramfs::handles(unsafe { CStr::from_ptr(p.as_ptr()) }.to_bytes()) => {
            crate::ramfs::unlink(unsafe { CStr::from_ptr(p.as_ptr()) }.to_bytes());
            0
        }
        // SAFETY: full-size path buffer.
        Some(false) => status(unsafe { sys::fsFsDeleteFile(sd(), p.as_ptr()) }),
        _ => fail(ENOENT),
    })
}

unsafe extern "C" fn rmdir(path: *const c_char) -> i32 {
    // SAFETY: full-size path buffer.
    with_path!(path, |p| status(unsafe { sys::fsFsDeleteDirectory(sd(), p.as_ptr()) }))
}

unsafe extern "C" fn remove(path: *const c_char) -> i32 {
    // SAFETY: forwarded.
    unsafe { if unlink(path) == 0 { 0 } else { rmdir(path) } }
}

unsafe extern "C" fn rename(from: *const c_char, to: *const c_char) -> i32 {
    let result = unsafe { rename_path(from, to) };
    let (a, b) = unsafe { (CStr::from_ptr(from), CStr::from_ptr(to)) };
    crate::trace::file("rename", a.to_bytes(), format_args!("{b:?} = {result}"));
    result
}

unsafe fn rename_path(from: *const c_char, to: *const c_char) -> i32 {
    with_path!(from, |a| with_path!(to, |b| match kind(&a) {
        // SAFETY: full-size path buffers for all calls.
        Some(true) => status(unsafe { sys::fsFsRenameDirectory(sd(), a.as_ptr(), b.as_ptr()) }),
        Some(false) => {
            unsafe { sys::fsFsDeleteFile(sd(), b.as_ptr()) };
            status(unsafe { sys::fsFsRenameFile(sd(), a.as_ptr(), b.as_ptr()) })
        }
        None => fail(ENOENT),
    }))
}

unsafe extern "C" fn opendir(path: *const c_char) -> *mut Dir {
    // SAFETY: NUL-terminated path.
    let Some(p) = (unsafe { sd_path_buf(path) }) else {
        set_errno(EINVAL);
        return core::ptr::null_mut();
    };
    // Allocate directly zeroed on the heap so the batched entry array never touches the stack.
    // SAFETY: zero is a valid unopened handle, dirent, and FsDirectoryEntry array.
    let raw = unsafe { alloc_zeroed(Layout::new::<Dir>()) }.cast::<Dir>();
    if raw.is_null() {
        set_errno(ENOMEM);
        return core::ptr::null_mut();
    }
    let mut dir: Box<Dir> = unsafe { Box::from_raw(raw) };
    // 3 reads both directories and files.
    // SAFETY: full-size path buffer.
    if unsafe { sys::fsFsOpenDirectory(sd(), p.as_ptr(), 3, &mut dir.handle) } != 0 {
        set_errno(ENOENT);
        // SAFETY: NUL-terminated path.
        let name = unsafe { CStr::from_ptr(path) }.to_bytes();
        crate::trace::file("opendir", name, format_args!("failed"));
        return core::ptr::null_mut();
    }
    // SAFETY: NUL-terminated path.
    crate::trace::file("opendir", unsafe { CStr::from_ptr(path) }.to_bytes(), format_args!("ok"));
    Box::into_raw(dir)
}

unsafe extern "C" fn readdir(dir: *mut Dir) -> *mut Dirent {
    // SAFETY: from `opendir`.
    let dir = unsafe { &mut *dir };
    if dir.index >= dir.buffered {
        let mut count = 0;
        // SAFETY: room for `DIR_BATCH` entries.
        if unsafe {
            sys::fsDirRead(
                &mut dir.handle,
                &mut count,
                DIR_BATCH,
                dir.entries.as_mut_ptr(),
            )
        } != 0
            || count <= 0
        {
            return core::ptr::null_mut();
        }
        dir.buffered = (count as usize).min(DIR_BATCH);
        dir.index = 0;
    }
    let found = &dir.entries[dir.index];
    dir.index += 1;
    dir.position += 1;
    let e = &mut dir.entry;
    e.ino = dir.position as u64;
    e.off = dir.position;
    e.reclen = size_of::<Dirent>() as u16;
    // DT_DIR is 4, DT_REG is 8.
    e.kind = if i32::from(found.type_) == sys::FsDirEntryType_FsDirEntryType_Dir as i32 { 4 } else { 8 };
    let mut len = 0;
    while len < 255 && found.name[len] != 0 {
        e.name[len] = found.name[len] as u8;
        len += 1;
    }
    e.name[len] = 0;
    e
}

unsafe extern "C" fn closedir(dir: *mut Dir) -> i32 {
    // SAFETY: from `opendir`, closed once.
    let mut dir = unsafe { Box::from_raw(dir) };
    unsafe { sys::fsDirClose(&mut dir.handle) };
    0
}

unsafe extern "C" fn getcwd(out: *mut u8, len: usize) -> *mut u8 {
    if out.is_null() || len <= CWD.len() {
        set_errno(ERANGE);
        return core::ptr::null_mut();
    }
    // SAFETY: room for the path and its NUL.
    unsafe {
        core::ptr::copy_nonoverlapping(CWD.as_ptr(), out, CWD.len());
        out.add(CWD.len()).write(0);
    }
    out
}

/// Paths are not normalised; there are no links to resolve.
unsafe extern "C" fn realpath(path: *const c_char, out: *mut c_char) -> *mut c_char {
    // SAFETY: NUL-terminated path.
    match unsafe { sd_path_buf(path) } {
        Some(p) if kind(&p).is_some() => {
            let out = if out.is_null() {
                unsafe extern "C" {
                    fn malloc(n: usize) -> *mut c_char;
                }
                // SAFETY: the caller frees it.
                unsafe { malloc(0x301) }
            } else {
                out
            };
            if !out.is_null() {
                // SAFETY: PATH_MAX or our own allocation.
                unsafe { core::ptr::copy_nonoverlapping(p.as_ptr(), out, 0x301) };
            }
            out
        }
        _ => {
            set_errno(ENOENT);
            core::ptr::null_mut()
        }
    }
}

/// There are no symbolic links.
unsafe extern "C" fn readlink(_path: *const c_char, _out: *mut u8, _len: usize) -> i64 {
    i64::from(fail(EINVAL))
}

/// Accepted and ignored: nothing here depends on them yet.
extern "C" fn ignore() -> i32 {
    0
}

extern "C" fn refuse() -> i32 {
    fail(38)
}


extern "C" fn unsupported_code() -> i32 {
    crate::trace::file("posix_fallocate", b"", format_args!("refused"));
    38
}

extern "C" fn ftruncate(fd: i32, len: i64) -> i32 {
    if crate::host::truncate(fd as u64, len) {
        0
    } else {
        crate::trace::file("ftruncate", b"", format_args!("fd={fd} len={len} failed"));
        fail(EIO)
    }
}

pub fn resolve(name: &str) -> Option<u64> {
    let f = match name {
        "stat" | "lstat" => stat as *const (),
        "fstat" => fstat as *const (),
        "pread" | "pread64" | "__pread_chk" => pread as *const (),
        "pwrite" => pwrite as *const (),
        "writev" => writev as *const (),
        "access" => access as *const (),
        "mkdir" => mkdir as *const (),
        "unlink" => unlink as *const (),
        "rmdir" => rmdir as *const (),
        "remove" => remove as *const (),
        "rename" => rename as *const (),
        "opendir" => opendir as *const (),
        "readdir" => readdir as *const (),
        "closedir" => closedir as *const (),
        "getcwd" => getcwd as *const (),
        "realpath" => realpath as *const (),
        "readlink" | "__readlink_chk" => readlink as *const (),
        "fsync" | "fdatasync" => fsync as *const (),
        "utime" | "utimes" => ignore as *const (),
        "statvfs" => statvfs as *const (),
        "statfs" | "statfs64" => statfs as *const (),
        "fstatfs" | "fstatfs64" => fstatfs as *const (),
        "ftruncate" | "ftruncate64" => ftruncate as *const (),
        "mremap" => refuse as *const (),
        // Returns the error number itself.
        "posix_fallocate" => unsupported_code as *const (),
        _ => return None,
    };
    Some(f as u64)
}

pub fn exists(path: &[c_char; 0x301]) -> bool {
    kind(path).is_some()
}
