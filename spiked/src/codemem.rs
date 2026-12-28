//! Turns a prepared heap image into executable memory.
use elfload::{PF_W, PF_X, Region};
use nxrs::alloc::{format, string::String};
use nxrs_sys as sys;

unsafe extern "C" {
    fn memalign(align: usize, size: usize) -> *mut u8;
    fn free(ptr: *mut u8);
}

fn check(what: &str, rc: u32) -> Result<(), String> {
    if rc == 0 { Ok(()) } else { Err(format!("{what} failed: {rc:#x}")) }
}

pub struct CodeMapping {
    source: *mut u8,
    pub address: u64,
    size: usize,
    reservation: *mut sys::VirtmemReservation,
    mapped: &'static [Region],
    process: u32,
}

impl CodeMapping {
    pub fn reserve(size: usize) -> Result<Self, String> {
        // SAFETY: these only read the homebrew loader configuration.
        let (hinted, process) = unsafe {
            (
                [0x73, 0x77, 0x78].iter().all(|&n| sys::envIsSyscallHinted(n)),
                sys::envGetOwnProcessHandle(),
            )
        };
        if !hinted || process == 0 || process == u32::MAX {
            return Err(String::from("no code memory access; use hbmenu on Atmosphere"));
        }
        // SAFETY: page aligned allocation, checked below.
        let source = unsafe { memalign(0x1000, size) };
        if source.is_null() {
            return Err(String::from("out of memory (launch in title override mode)"));
        }
        // SAFETY: find and reserve happen under the virtmem lock.
        let (address, reservation) = unsafe {
            sys::virtmemLock();
            let dst = sys::virtmemFindAslr(size, 0x1000);
            let rv = sys::virtmemAddReservation(dst, size);
            sys::virtmemUnlock();
            (dst as u64, rv)
        };
        let this = Self { source, address, size, reservation, mapped: &[], process };
        if address == 0 || reservation.is_null() {
            return Err(String::from("no address space"));
        }
        Ok(this)
    }

    /// The writable image. Only valid before `commit`.
    pub fn image(&mut self) -> &mut [u8] {
        assert!(self.mapped.is_empty());
        // SAFETY: our allocation, not mapped yet.
        unsafe { core::slice::from_raw_parts_mut(self.source, self.size) }
    }

    /// `regions` must cover the whole image.
    pub fn commit(&mut self, regions: nxrs::alloc::vec::Vec<Region>) -> Result<(), String> {
        // SAFETY: page aligned ranges of `size` bytes.
        unsafe {
            sys::armDCacheFlush(self.source.cast(), self.size);
            check(
                "map",
                sys::svcMapProcessCodeMemory(
                    self.process,
                    self.address,
                    self.source as u64,
                    self.size as u64,
                ),
            )?;
        }
        // Kept for unmapping; a handful of entries per load.
        self.mapped = regions.leak();
        for r in self.mapped.iter().filter(|r| r.flags != 0) {
            let perm = if r.flags & PF_X != 0 {
                sys::Permission_Perm_Rx
            } else if r.flags & PF_W != 0 {
                sys::Permission_Perm_Rw
            } else {
                sys::Permission_Perm_R
            };
            let at = self.address + r.start;
            // SAFETY: inside the mapping made above.
            unsafe {
                check("protect", sys::svcSetProcessMemoryPermission(self.process, at, r.len, perm))?;
                if r.flags & PF_X != 0 {
                    sys::armICacheInvalidate(at as *mut _, r.len as usize);
                }
            }
        }
        Ok(())
    }
}

impl Drop for CodeMapping {
    fn drop(&mut self) {
        let mut unmapped = true;
        // Each region is a separate kernel memory block.
        for r in self.mapped.iter().rev() {
            // SAFETY: the ranges mapped in `commit`; nothing runs there now.
            unmapped &= unsafe {
                sys::svcUnmapProcessCodeMemory(
                    self.process,
                    self.address + r.start,
                    self.source as u64 + r.start,
                    r.len,
                )
            } == 0;
        }
        // SAFETY: the reservation is ours, and `source` is only freed once the
        // kernel has given it back.
        unsafe {
            if !self.reservation.is_null() {
                sys::virtmemLock();
                sys::virtmemRemoveReservation(self.reservation);
                sys::virtmemUnlock();
            }
            if unmapped {
                free(self.source);
            }
        }
    }
}
