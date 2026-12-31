//! The Linux and Bionic behaviour Android code expects, on top of a small
//! `Host` trait that the Switch app (or a test) implements.
#![no_std]
extern crate alloc;

/// Declares C functions and a `resolve` function that looks them up by name.
macro_rules! exports {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $ret:ty $body:block)*) => {
        $(
            /// # Safety
            /// Same contract as the libc function of this name.
            unsafe extern "C" fn $name($($arg: $ty),*) -> $ret $body
        )*
        /// Address of an implemented import.
        pub fn resolve(name: &str) -> Option<u64> {
            match name {
                $(stringify!($name) => Some($name as *const () as u64),)*
                _ => None,
            }
        }
    };
}

pub mod abi;
pub mod cow;
pub mod events;
pub mod journal;
pub mod libc;
pub mod mem;
pub mod objects;
pub mod path;
pub mod patch;
pub mod posix;
pub mod sync;
pub mod syscall;
pub mod thread;

use core::sync::atomic::AtomicU32;

#[derive(Debug, PartialEq, Eq)]
pub enum Wait {
    Woken,
    Mismatch,
    TimedOut,
}

pub trait Host: Sync {
    /// Sleeps while `*addr == expected`.
    fn wait(&self, addr: &AtomicU32, expected: u32, timeout_ns: Option<u64>) -> Wait;
    fn wake(&self, addr: &AtomicU32, count: u32);
    fn monotonic_ns(&self) -> u64;
    fn realtime_ns(&self) -> u64;
    fn sleep_ns(&self, ns: u64);
    /// TPIDR_EL0, where Bionic keeps the thread block.
    fn thread_pointer(&self) -> u64;
    fn set_thread_pointer(&self, value: u64);
    /// Starts a detached native thread running `entry`.
    fn spawn(&self, stack: usize, entry: alloc::boxed::Box<dyn FnOnce() + Send>) -> bool;
    /// Applies a Linux nice value to the calling thread.
    fn set_nice(&self, _nice: i32) {}
    fn random(&self, out: &mut [u8]);
    /// Ends the process: Android code called abort or exit and must not resume.
    fn terminate(&self, why: &str) -> !;
    fn log(&self, line: &str);

    /// Ready events (as for `poll`) on a socket, without blocking.
    /// Fills in `revents` for every socket in `fds`, in one call, without
    /// blocking. Other descriptors are left alone.
    fn poll_sockets(&self, _fds: &mut [events::PollFd]) {}
    fn socket_fcntl(&self, _fd: i32, _command: i32, _arg: u64) -> Option<i32> {
        None
    }

    // File I/O helpers, used by the read/write/openat/close/lseek syscalls.
    fn open_file(&self, _path: *const u8, _flags: u32, _mode: u32) -> i64 {
        -38 // ENOSYS
    }
    fn close_file(&self, _fd: u64) -> i32 {
        0
    }
    fn read_file(&self, _fd: u64, _buf: *mut u8, _len: usize) -> i64 {
        -38 // ENOSYS
    }
    fn write_file(&self, _fd: u64, _buf: *const u8, _len: usize) -> i64 {
        -38 // ENOSYS
    }
    fn seek_file(&self, _fd: u64, _off: i64, _whence: i32) -> i64 {
        -38 // ENOSYS
    }
    /// `statfs`: writes a `struct statfs` and returns 0 or an errno.
    fn statfs(&self, _path: *const u8, _buf: *mut u8) -> i32 {
        ENOSYS
    }
    /// `fstatfs`: writes a `struct statfs` and returns 0 or an errno.
    fn fstatfs(&self, _fd: i32, _buf: *mut u8) -> i32 {
        ENOSYS
    }
}

// Linux errno values, which Bionic shares.
pub const EPERM: i32 = 1;
pub const EAGAIN: i32 = 11;
pub const ENOMEM: i32 = 12;
pub const EACCES: i32 = 13;
pub const EBUSY: i32 = 16;
pub const EINVAL: i32 = 22;
pub const EDEADLK: i32 = 35;
pub const ENOSYS: i32 = 38;
pub const ETIMEDOUT: i32 = 110;

/// Address of an import this crate implements.
pub fn resolve(name: &str) -> Option<u64> {
    abi::resolve(name)
        .or_else(|| objects::resolve(name))
        .or_else(|| libc::resolve(name))
        .or_else(|| posix::resolve(name))
        .or_else(|| libc::data(name))
        .or_else(|| posix::data(name))
}
