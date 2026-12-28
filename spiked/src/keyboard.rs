use crate::android;
use nxrs::alloc::{ffi::CString, vec};
use nxrs::swkbd::Swkbd;

type PassText = extern "C" fn(*const jni::JNIEnv, jni::JClass, i64, jni::JString, u8, i32);
type SyncText = extern "C" fn(*const jni::JNIEnv, jni::JClass, jni::JString, i32);
type TextBox = extern "C" fn(*const jni::JNIEnv, jni::JClass, i64);

const CLASS: jni::JClass = 1 as jni::JClass;

fn export(name: &str) -> Option<*const u8> {
    android::export_symbol(&nxrs::alloc::format!("Java_com_roblox_engine_jni_NativeGLInterface_{name}")).map(|at| at as *const u8)
}

pub fn service() {
    let Some((textbox, initial)) = jni::take_keyboard_request() else { return; };
    let (Some(sync), Some(pass), Some(enter), Some(release)) = (
        export("syncTextboxTextAndCursorPosition2"),
        export("nativePassText"),
        export("nativeReturnPressedFromOnScreenKeyboard"),
        export("nativeReleaseFocus"),
    ) else {
        crate::log::line("keyboard: text exports missing");
        return;
    };
    let (sync, pass, enter, release) = unsafe {
        (
            core::mem::transmute::<*const u8, SyncText>(sync),
            core::mem::transmute::<*const u8, PassText>(pass),
            core::mem::transmute::<*const u8, TextBox>(enter),
            core::mem::transmute::<*const u8, TextBox>(release),
        )
    };
    let env = jni::new_environment();
    let mut keyboard = match Swkbd::new() {
        Ok(keyboard) => keyboard,
        Err(error) => {
            crate::log::line(&nxrs::alloc::format!("keyboard: {error:?}"));
            release(env, CLASS, textbox);
            return;
        }
    };
    keyboard.set_max_length(500);
    if let Ok(text) = CString::new(initial) {
        let _ = keyboard.set_initial_text(&text);
    }
    let mut out = vec![0u8; 2048];
    let Ok(bytes) = keyboard.show(&mut out) else {
        release(env, CLASS, textbox);
        return;
    };
    let units = core::str::from_utf8(bytes).map_or(0, |s| s.encode_utf16().count()) as i32;
    let Ok(text) = CString::new(bytes) else {
        release(env, CLASS, textbox);
        return;
    };
    let text = jni::new_utf8(&text);
    crate::log::line(&nxrs::alloc::format!("keyboard: forwarding {units} characters"));
    sync(env, CLASS, text, units);
    enter(env, CLASS, textbox);
    pass(env, CLASS, textbox, text, 1, units);
}
