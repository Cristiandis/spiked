//! Appends to progress.txt, closing the file each time so that the last line
//! survives a hang or a crash.
const PATH: &core::ffi::CStr = c"sdmc:/switch/spiked/progress.txt";

/// Set false to disable the noisy per-file and per-socket trace lines.
pub const VERBOSE: bool = false;

unsafe extern "C" {
    fn fopen(path: *const u8, mode: *const u8) -> *mut core::ffi::c_void;
    fn fwrite(p: *const u8, size: usize, n: usize, f: *mut core::ffi::c_void) -> usize;
    fn fclose(f: *mut core::ffi::c_void) -> i32;
}

static LOCK: compat::sync::Mutex = compat::sync::Mutex::new();

fn put(mode: &core::ffi::CStr, text: &[u8]) {
    LOCK.lock(&crate::HOST, 0);
    // SAFETY: NUL-terminated strings; the write stays within `text`.
    unsafe {
        let f = fopen(PATH.as_ptr().cast(), mode.as_ptr().cast());
        if !f.is_null() {
            fwrite(text.as_ptr(), 1, text.len(), f);
            fclose(f);
        }
    }
    LOCK.unlock(&crate::HOST, 0);
}

pub fn clear() {
    put(c"w", b"");
}

pub fn line(text: &str) {
    let mut out = nxrs::alloc::vec::Vec::from(text.as_bytes());
    out.push(b'\n');
    put(c"a", &out);
}
