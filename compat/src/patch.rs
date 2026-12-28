//! Replaces each `svc #0` with a branch to a veneer that calls our handler.
//! All registers except x0 are preserved, like a real Linux system call.
use core::sync::atomic::{AtomicPtr, Ordering::*};

pub const SVC0: u32 = 0xD400_0001;
pub const VENEER: usize = 32;

/// Saved registers as the handler sees them.
#[repr(C)]
pub struct Frame {
    pub x: [u64; 19],
}

pub type Handler = extern "C" fn(&mut Frame);
static HANDLER: AtomicPtr<()> = AtomicPtr::new(core::ptr::null_mut());

pub fn set_handler(h: Handler) {
    HANDLER.store(h as *mut (), Release);
}

#[unsafe(no_mangle)]
extern "C" fn compat_svc_dispatch(frame: &mut Frame) {
    let h = HANDLER.load(Acquire);
    if h.is_null() {
        frame.x[0] = -i64::from(crate::ENOSYS) as u64;
        return;
    }
    // SAFETY: only `set_handler` stores here.
    let h: Handler = unsafe { core::mem::transmute(h) };
    h(frame);
}

fn branch(from: u64, to: u64) -> Option<u32> {
    let delta = to.wrapping_sub(from) as i64;
    (delta % 4 == 0 && (-(1 << 27)..(1 << 27)).contains(&delta))
        .then(|| 0x1400_0000 | ((delta >> 2) as u32 & 0x03FF_FFFF))
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Patched {
    pub done: usize,
    /// Sites out of branch range or without room; try another island.
    pub left: usize,
}

/// Patches `code` (which will run at `code_addr`) using veneers written to
/// `island` (to be mapped executable at `island_addr`). `used` is the number
/// of veneers already in this island.
pub fn patch(
    code: &mut [u8],
    code_addr: u64,
    island: &mut [u8],
    island_addr: u64,
    used: &mut usize,
    entry: u64,
) -> Patched {
    let mut out = Patched::default();
    for (i, word) in code.chunks_exact_mut(4).enumerate() {
        if u32::from_le_bytes((&*word).try_into().unwrap()) != SVC0 {
            continue;
        }
        let site = code_addr + i as u64 * 4;
        let at = *used * VENEER;
        let veneer = island_addr + at as u64;
        let (Some(there), Some(back), Some(slot)) = (
            branch(site, veneer),
            branch(veneer + 16, site + 4),
            island.get_mut(at..at + VENEER),
        ) else {
            out.left += 1;
            continue;
        };
        let body: [u32; 5] = [
            0xA9BF_7BF0, // stp x16, x30, [sp, #-16]!
            0x5800_0090, // ldr x16, #16
            0xD63F_0200, // blr x16
            0xA8C1_7BF0, // ldp x16, x30, [sp], #16
            back,
        ];
        for (dst, ins) in slot.chunks_exact_mut(4).zip(body) {
            dst.copy_from_slice(&ins.to_le_bytes());
        }
        slot[20..28].copy_from_slice(&entry.to_le_bytes());
        slot[28..].fill(0);
        word.copy_from_slice(&there.to_le_bytes());
        *used += 1;
        out.done += 1;
    }
    out
}

#[cfg(target_arch = "aarch64")]
core::arch::global_asm!(
    r#"
    .section .text.compat_svc_entry, "ax"
    .global compat_svc_entry
    .p2align 4
compat_svc_entry:
    sub sp, sp, #688
    stp x0, x1, [sp, #0]
    stp x2, x3, [sp, #16]
    stp x4, x5, [sp, #32]
    stp x6, x7, [sp, #48]
    stp x8, x9, [sp, #64]
    stp x10, x11, [sp, #80]
    stp x12, x13, [sp, #96]
    stp x14, x15, [sp, #112]
    stp x16, x17, [sp, #128]
    stp x18, x29, [sp, #144]
    mrs x9, nzcv
    stp x30, x9, [sp, #160]
    add x9, sp, #176
    stp q0, q1, [x9, #0]
    stp q2, q3, [x9, #32]
    stp q4, q5, [x9, #64]
    stp q6, q7, [x9, #96]
    stp q8, q9, [x9, #128]
    stp q10, q11, [x9, #160]
    stp q12, q13, [x9, #192]
    stp q14, q15, [x9, #224]
    stp q16, q17, [x9, #256]
    stp q18, q19, [x9, #288]
    stp q20, q21, [x9, #320]
    stp q22, q23, [x9, #352]
    stp q24, q25, [x9, #384]
    stp q26, q27, [x9, #416]
    stp q28, q29, [x9, #448]
    stp q30, q31, [x9, #480]
    mov x0, sp
    bl compat_svc_dispatch
    add x9, sp, #176
    ldp q0, q1, [x9, #0]
    ldp q2, q3, [x9, #32]
    ldp q4, q5, [x9, #64]
    ldp q6, q7, [x9, #96]
    ldp q8, q9, [x9, #128]
    ldp q10, q11, [x9, #160]
    ldp q12, q13, [x9, #192]
    ldp q14, q15, [x9, #224]
    ldp q16, q17, [x9, #256]
    ldp q18, q19, [x9, #288]
    ldp q20, q21, [x9, #320]
    ldp q22, q23, [x9, #352]
    ldp q24, q25, [x9, #384]
    ldp q26, q27, [x9, #416]
    ldp q28, q29, [x9, #448]
    ldp q30, q31, [x9, #480]
    ldp x30, x9, [sp, #160]
    msr nzcv, x9
    ldp x0, x1, [sp, #0]
    ldp x2, x3, [sp, #16]
    ldp x4, x5, [sp, #32]
    ldp x6, x7, [sp, #48]
    ldp x8, x9, [sp, #64]
    ldp x10, x11, [sp, #80]
    ldp x12, x13, [sp, #96]
    ldp x14, x15, [sp, #112]
    ldp x16, x17, [sp, #128]
    ldp x18, x29, [sp, #144]
    add sp, sp, #688
    ret
"#
);

/// Address to pass as `entry` to `patch`.
#[cfg(target_arch = "aarch64")]
pub fn entry() -> u64 {
    unsafe extern "C" {
        fn compat_svc_entry();
    }
    compat_svc_entry as *const () as u64
}
