//! Sets up the memory arena and the syscall handler before the library runs.
use compat::{abi, mem::Arena, patch, syscall, thread};
use core::fmt::Write;
use core::sync::atomic::Ordering::*;
use nxrs::alloc::{boxed::Box, format, string::String};
use nxrs::console::Console;

unsafe extern "C" {
    fn memalign(align: usize, size: usize) -> *mut u8;
}

use crate::HOST;
static RUNTIME: core::sync::atomic::AtomicPtr<abi::Runtime> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
extern "C" fn on_svc(frame: &mut patch::Frame) {
    // SAFETY: set before any patched code runs and never freed.
    let rt = unsafe { &*RUNTIME.load(Acquire) };
    let args = frame.x[..6].try_into().unwrap();
    // SAFETY: the caller's pointers, as for a real system call.
    frame.x[0] = unsafe { syscall::dispatch(rt.host, &rt.arena, frame.x[8], args) } as u64;
}

/// The arena's size and how much of it is free, in bytes. It is what the library
/// allocates from, so it is what "free memory" has to mean to it.
pub fn memory() -> Option<(u64, u64)> {
    // SAFETY: null, or set once by `run` and never freed.
    let rt = unsafe { RUNTIME.load(Acquire).as_ref() }?;
    let (used, size) = rt.arena.usage(rt.host);
    Some((size, size.saturating_sub(used)))
}

pub fn run(console: &mut Console) -> Result<(), String> {
    // Also serves the library's own mmap calls, which is its main heap. Take
    // the largest block that fits and leave room for our own newlib heap.
    const SIZES: [usize; 8] = [
        2816 << 20, 2688 << 20, 2560 << 20, 2304 << 20, 2048 << 20, 1792 << 20,
        1536 << 20, 1280 << 20,
    ];
    let mut arena_size = 0usize;
    let mut base = core::ptr::null_mut();
    for size in SIZES {
        // SAFETY: page aligned, checked for null, and never freed.
        base = unsafe { memalign(0x1000, size) };
        if !base.is_null() {
            arena_size = size;
            break;
        }
    }
    if base.is_null() {
        return Err(String::from("no memory for the arena"));
    }
    let _ = writeln!(console, "arena: {} MiB", arena_size >> 20);
    crate::log::line(&format!("arena: {} MiB", arena_size >> 20));
    let runtime: &'static abi::Runtime = Box::leak(Box::new(abi::Runtime {
        host: &HOST,
        // SAFETY: the allocation above, owned by the arena from now on.
        arena: unsafe { Arena::new(base as u64, arena_size as u64) },
    }));
    crate::shim::install(runtime);
    RUNTIME.store(core::ptr::from_ref(runtime).cast_mut(), Release);
    patch::set_handler(on_svc);
    thread::attach(&HOST);
    crate::shim::init_streams();
    // Zeroing fresh memory took place inside the engine's mmap calls. Do it early
    // instead. The pause lets a waiting mmap have the lock.
    compat::Host::spawn(&HOST, 0x4000, Box::new(|| {
        while runtime.arena.zero_ahead(&HOST, 1 << 20) {
            compat::Host::sleep_ns(&HOST, 50_000);
        }
    }));

    Ok(())
}
