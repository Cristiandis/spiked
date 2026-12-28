//! `mmap` emulation inside one block of ordinary heap memory. Horizon has no
//! anonymous mmap, and everything here is always readable and writable.
use crate::sync::Mutex;
use crate::{EACCES, EINVAL, ENOMEM, Host};
use alloc::collections::BTreeMap;
use core::cell::UnsafeCell;

pub const PAGE: u64 = 0x1000;

pub struct Arena {
    lock: Mutex,
    base: u64,
    size: u64,
    /// Used ranges: start -> length.
    used: UnsafeCell<BTreeMap<u64, u64>>,
}

// SAFETY: `used` is only touched while `lock` is held.
unsafe impl Sync for Arena {}

fn round(len: u64) -> Option<u64> {
    len.checked_next_multiple_of(PAGE).filter(|&l| l != 0)
}

impl Arena {
    /// # Safety
    /// `base..base + size` must be page aligned memory owned by this arena.
    pub unsafe fn new(base: u64, size: u64) -> Self {
        Self { lock: Mutex::new(), base, size, used: UnsafeCell::new(BTreeMap::new()) }
    }

    fn with<R>(&self, host: &dyn Host, f: impl FnOnce(&mut BTreeMap<u64, u64>) -> R) -> R {
        self.lock.lock(host, 0);
        // SAFETY: the lock gives exclusive access.
        let r = f(unsafe { &mut *self.used.get() });
        self.lock.unlock(host, 0);
        r
    }

    fn contains(&self, addr: u64, len: u64) -> bool {
        addr >= self.base && len <= self.size && addr - self.base <= self.size - len
    }

    pub fn map(&self, host: &dyn Host, hint: u64, len: u64, fixed: bool) -> Result<u64, i32> {
        let len = round(len).ok_or(EINVAL)?;
        if fixed && (!hint.is_multiple_of(PAGE) || !self.contains(hint, len)) {
            return Err(ENOMEM);
        }
        let start = self.with(host, |used| {
            if fixed {
                // MAP_FIXED replaces whatever was there.
                remove(used, hint, len);
                used.insert(hint, len);
                return Some(hint);
            }
            let mut at = self.base;
            for (&s, &l) in used.iter() {
                if s - at >= len {
                    break;
                }
                at = s + l;
            }
            (self.base + self.size - at >= len).then(|| {
                used.insert(at, len);
                at
            })
        });
        let start = start.ok_or(ENOMEM)?;
        // SAFETY: the range is inside the arena and reserved for the caller.
        unsafe { core::ptr::write_bytes(start as *mut u8, 0, len as usize) };
        Ok(start)
    }

    pub fn usage(&self, host: &dyn Host) -> (u64, u64) {
        (self.with(host, |used| used.values().sum()), self.size)
    }

    pub fn unmap(&self, host: &dyn Host, addr: u64, len: u64) -> Result<(), i32> {
        let len = round(len).ok_or(EINVAL)?;
        if !addr.is_multiple_of(PAGE) || !self.contains(addr, len) {
            return Err(EINVAL);
        }
        self.with(host, |used| remove(used, addr, len));
        Ok(())
    }

    /// `PROT_EXEC` is refused: heap memory cannot become code this way.
    pub fn protect(&self, prot: u64) -> Result<(), i32> {
        if prot & 4 != 0 { Err(EACCES) } else { Ok(()) }
    }

    /// `MADV_DONTNEED` promises zero pages on the next read.
    pub fn advise(&self, addr: u64, len: u64, advice: u64) -> Result<(), i32> {
        let len = round(len).ok_or(EINVAL)?;
        if advice == 4 {
            if !self.contains(addr, len) {
                return Err(EINVAL);
            }
            // SAFETY: inside the arena.
            unsafe { core::ptr::write_bytes(addr as *mut u8, 0, len as usize) };
        }
        Ok(())
    }
}

fn remove(used: &mut BTreeMap<u64, u64>, addr: u64, len: u64) {
    let end = addr + len;
    let hit: alloc::vec::Vec<(u64, u64)> = used
        .range(..end)
        .filter(|&(&s, &l)| s + l > addr)
        .map(|(&s, &l)| (s, l))
        .collect();
    for (s, l) in hit {
        used.remove(&s);
        if s < addr {
            used.insert(s, addr - s);
        }
        if s + l > end {
            used.insert(end, s + l - end);
        }
    }
}
