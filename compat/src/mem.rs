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
    state: UnsafeCell<State>,
}

struct State {
    /// Used ranges: start -> length.
    used: BTreeMap<u64, u64>,
    /// Nothing from here on has ever been handed out.
    touched: u64,
    /// `touched..zeroed` is known to hold zeros (empty if `zeroed` is lower).
    zeroed: u64,
}

// SAFETY: `state` is only touched while `lock` is held.
unsafe impl Sync for Arena {}

fn round(len: u64) -> Option<u64> {
    len.checked_next_multiple_of(PAGE).filter(|&l| l != 0)
}

impl Arena {
    /// # Safety
    /// `base..base + size` must be page aligned memory owned by this arena.
    pub unsafe fn new(base: u64, size: u64) -> Self {
        Self { lock: Mutex::new(), base, size, state: UnsafeCell::new(State { used: BTreeMap::new(), touched: base, zeroed: base }) }
    }

    fn with<R>(&self, host: &dyn Host, f: impl FnOnce(&mut State) -> R) -> R {
        self.lock.lock(host, 0);
        // SAFETY: the lock gives exclusive access.
        let r = f(unsafe { &mut *self.state.get() });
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
        let found = self.with(host, |state| {
            let start = self.place(&mut state.used, hint, len, fixed)?;
            let (end, touched) = (start + len, state.touched);
            state.touched = touched.max(end);
            // What was handed out before, then what is new but not zeroed yet.
            let old = start..end.min(touched);
            let new = start.max(touched).max(state.zeroed)..end;
            Some((start, [old, new]))
        });
        let (start, dirty) = found.ok_or(ENOMEM)?;
        for range in dirty.into_iter().filter(|r| !r.is_empty()) {
            let len = (range.end - range.start) as usize;
            // SAFETY: the range is inside the arena and reserved for the caller.
            unsafe { core::ptr::write_bytes(range.start as *mut u8, 0, len) };
        }
        Ok(start)
    }

    /// Zeroes the next `step` bytes that were never handed out, so that `map` need
    /// not. False once there is nothing left to do.
    pub fn zero_ahead(&self, host: &dyn Host, step: u64) -> bool {
        self.with(host, |state| {
            let at = state.zeroed.max(state.touched);
            let len = step.min(self.base + self.size - at);
            // SAFETY: inside the arena, and `map` hands nothing out meanwhile.
            unsafe { core::ptr::write_bytes(at as *mut u8, 0, len as usize) };
            state.zeroed = at + len;
            len != 0
        })
    }

    /// Reserves a range, the lowest that fits unless `fixed`.
    fn place(&self, used: &mut BTreeMap<u64, u64>, hint: u64, len: u64, fixed: bool) -> Option<u64> {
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
    }

    pub fn usage(&self, host: &dyn Host) -> (u64, u64) {
        (self.with(host, |state| state.used.values().sum()), self.size)
    }

    pub fn unmap(&self, host: &dyn Host, addr: u64, len: u64) -> Result<(), i32> {
        let len = round(len).ok_or(EINVAL)?;
        if !addr.is_multiple_of(PAGE) || !self.contains(addr, len) {
            return Err(EINVAL);
        }
        self.with(host, |state| remove(&mut state.used, addr, len));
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
