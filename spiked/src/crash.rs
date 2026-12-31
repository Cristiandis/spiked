//! libnx calls this when a thread faults. It writes where, relative to
//! libroblox.so, to crash.txt and then lets Atmosphère make its usual report.
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering::{Acquire, Relaxed, Release}};
use nxrs_sys as sys;

/// libnx's default exception stack is too small to write a file from.
#[repr(C, align(16))]
pub struct Stack([u8; 0x10000]);

#[unsafe(no_mangle)]
pub static mut __nx_exception_stack: Stack = Stack([0; 0x10000]);
#[unsafe(no_mangle)]
pub static __nx_exception_stack_size: u64 = 0x10000;

static APPBRIDGE_RECOVERY_ACTIVE: AtomicUsize = AtomicUsize::new(0);
static APPBRIDGE_RECOVERY_SP: AtomicUsize = AtomicUsize::new(0);
static APPBRIDGE_RECOVERY_THREAD: AtomicUsize = AtomicUsize::new(0);

core::arch::global_asm!(
    r#"
    .section .text.roblox_appbridge_guard, "ax"
    .global roblox_appbridge_guarded_call
    .p2align 2
roblox_appbridge_guarded_call:
    stp x29, x30, [sp, #-96]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    stp x25, x26, [sp, #64]
    stp x27, x28, [sp, #80]
    mov x19, x3
    mov x20, x0
    mov x21, x1
    mov x22, x2
    adrp x9, {recovery_sp}
    add x9, x9, :lo12:{recovery_sp}
    mov x10, sp
    str x10, [x9]
    adrp x9, {active}
    add x9, x9, :lo12:{active}
    mov x10, #1
    stlr x10, [x9]
    mov x0, x20
    mov x1, x21
    mov x2, x22
    blr x19
    adrp x9, {active}
    add x9, x9, :lo12:{active}
    stlr xzr, [x9]
    mov x0, #0
    ldp x19, x20, [sp, #16]
    ldp x21, x22, [sp, #32]
    ldp x23, x24, [sp, #48]
    ldp x25, x26, [sp, #64]
    ldp x27, x28, [sp, #80]
    ldp x29, x30, [sp], #96
    ret
    "#,
    recovery_sp = sym APPBRIDGE_RECOVERY_SP,
    active = sym APPBRIDGE_RECOVERY_ACTIVE,
);

unsafe extern "C" {
    fn roblox_appbridge_guarded_call(env: *const *const usize, class: *mut core::ffi::c_void,
        params: *mut core::ffi::c_void, function: usize) -> i32;
}

pub fn guarded_appbridge_call(env: *const *const usize, class: *mut core::ffi::c_void,
    params: *mut core::ffi::c_void, function: u64) -> bool {
    // SAFETY: the target has the JNI (JNIEnv*, jclass, jobject) ABI. The
    // guard records whether an exception occurred during this call; libnx's
    // exception callback runs after the kernel exception return and cannot
    // safely resume this frame.
    let mut thread_id = 0u64;
    unsafe { sys::svcGetThreadId(&mut thread_id, sys::CUR_THREAD_HANDLE); }
    APPBRIDGE_RECOVERY_THREAD.store(thread_id as usize, Release);
    let result = unsafe { roblox_appbridge_guarded_call(env, class, params, function as usize) };
    result == 0
}

unsafe extern "C" {
    fn fopen(path: *const u8, mode: *const u8) -> *mut core::ffi::c_void;
    fn fwrite(p: *const u8, size: usize, n: usize, f: *mut core::ffi::c_void) -> usize;
    fn fflush(f: *mut core::ffi::c_void) -> i32;
    fn fclose(f: *mut core::ffi::c_void) -> i32;
}

/// Writes straight through: no heap and no lock, either of which may be the
/// thing that broke. Flushes each piece in case the next read faults.
struct Out(*mut core::ffi::c_void);

impl Write for Out {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        // SAFETY: an open stream and a valid slice.
        unsafe {
            fwrite(s.as_ptr(), 1, s.len(), self.0);
            fflush(self.0);
        }
        Ok(())
    }
}

pub fn readable(address: u64) -> bool {
    // SAFETY: zero is valid and both out pointers are writable.
    let mut info: sys::MemoryInfo = unsafe { core::mem::zeroed() };
    let mut page = 0;
    unsafe { sys::svcQueryMemory(&mut info, &mut page, address) == 0 && info.perm & 1 != 0 }
}

/// `+offset (nearest export + distance)` for addresses inside the library.
fn place(out: &mut Out, label: &str, address: u64) {
    let _ = write!(out, "{label} {address:#x}");
    if let Some((offset, symbol)) = crate::android::locate(address) {
        let _ = write!(out, "  libroblox+{offset:#x}");
        if let Some((name, past)) = symbol {
            let _ = write!(out, " ({name}+{past:#x})");
        }
    }
    let _ = writeln!(out);
}

#[unsafe(no_mangle)]
pub extern "C" fn __libnx_exception_handler(dump: *const sys::ThreadExceptionDump) {
    static ENTERED: AtomicBool = AtomicBool::new(false);
    // Keep exception handling diagnostic. libnx has already issued
    // svcReturnFromException before calling this hook, so issuing it here
    // would be a second, invalid return and would hide the original fault.
    let saved_sp = APPBRIDGE_RECOVERY_SP.load(Acquire) as u64;
    let guarded_thread = APPBRIDGE_RECOVERY_THREAD.load(Acquire) as u64;
    let mut exception_thread = 0u64;
    unsafe { sys::svcGetThreadId(&mut exception_thread, sys::CUR_THREAD_HANDLE); }
    let (fault_sp, recovery_active) = unsafe {
        (
            (*dump).sp.x,
            APPBRIDGE_RECOVERY_ACTIVE.load(Acquire) != 0,
        )
    };
    if ENTERED.swap(true, Relaxed) {
        return;
    }
    // SAFETY: NUL-terminated strings.
    let file = unsafe {
        fopen(c"sdmc:/switch/spiked/crash.txt".as_ptr().cast(), c"w".as_ptr().cast())
    };
    if file.is_null() {
        return;
    }
    let mut out = Out(file);
    // SAFETY: libnx passes a complete dump; every union member is a u64.
    unsafe {
        let d = &*dump;
        // SVC exception PCs are reported after the SVC instruction. Data
        // abort and other synchronous fault PCs identify the faulting
        // instruction itself.
        let exception_class = (d.esr >> 26) & 0x3f;
        let pc = if exception_class == 0x15 {
            d.pc.x.wrapping_sub(4)
        } else {
            d.pc.x
        };
        let (lr, mut fp) = (d.lr.x, d.fp.x);
        let _ = writeln!(out, "exception {:#x}, esr {:#x}", d.error_desc, d.esr);
        let _ = writeln!(
            out,
            "appbridge recovery active={}, guarded_thread={:#x}, exception_thread={:#x}, saved_sp={:#x}, fault_sp={:#x}, gap={:#x}",
            recovery_active,
            guarded_thread,
            exception_thread,
            saved_sp,
            fault_sp,
            saved_sp.saturating_sub(fault_sp)
        );
        let _ = writeln!(out, "JNI ExceptionCheck calls={}", jni::exception_check_calls());
        let (jni_table, exception_slot, exception_impl) = jni::exception_check_table_addresses();
        let (jni_env, env_table) = jni::environment_addresses();
        let _ = writeln!(
            out,
            "JNI table={jni_table:#x}, ExceptionCheck slot={exception_slot:#x}, implementation={exception_impl:#x}"
        );
        let _ = writeln!(out, "canonical JNIEnv wrapper={jni_env:#x}, table={env_table:#x}");
        place(&mut out, "pc ", pc);
        place(&mut out, "lr ", lr);
        let _ = writeln!(out, "far {:#x}", d.far.x);
        if readable(pc) {
            let _ = writeln!(out, "instruction {:#010x}", *((pc & !3) as *const u32));
        }
        for (i, r) in d.cpu_gprs.iter().enumerate() {
            let _ = writeln!(out, "x{i} {:#x}", r.x);
        }
        let call_env = d.cpu_gprs[19].x;
        if readable(call_env) {
            let call_table = *(call_env as *const u64);
            if call_table == jni_table as u64 && readable(call_table.saturating_add(228 * 8)) {
                let call_slot = *((call_table + 228 * 8) as *const u64);
                let _ = writeln!(
                    out,
                    "fault x19 table={call_table:#x}, ExceptionCheck slot={call_slot:#x}"
                );
            } else {
                let _ = writeln!(out, "fault x19 is not a base-table JNIEnv (value={call_env:#x}, first={call_table:#x})");
            }
        }
        for _ in 0..40 {
            if fp == 0 || !fp.is_multiple_of(8) || !readable(fp) || !readable(fp + 8) {
                break;
            }
            let frame = *(fp as *const [u64; 2]);
            let _ = writeln!(out, "frame fp={fp:#x}, next={:#x}", frame[0]);
            place(&mut out, "from", frame[1]);
            if frame[0] <= fp {
                break;
            }
            fp = frame[0];
        }
        fclose(file);
    }
    crate::log::flush_after_crash();
}
