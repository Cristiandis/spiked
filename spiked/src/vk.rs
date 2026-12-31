use core::ffi::{CStr, c_char, c_void};
use nxrs::alloc::vec::Vec;

type Handle = *mut c_void;

unsafe extern "C" {
    fn vkGetInstanceProcAddr(instance: Handle, name: *const c_char) -> usize;
    fn vkGetDeviceProcAddr(device: Handle, name: *const c_char) -> usize;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct InstanceInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    application: *const c_void,
    layer_count: u32,
    layers: *const *const c_char,
    extension_count: u32,
    extensions: *const *const c_char,
}

#[repr(C)]
struct SurfaceInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    window: *mut c_void,
}

#[repr(C)]
struct Extension {
    name: [u8; 256],
    version: u32,
}

const ANDROID_SURFACE: &CStr = c"VK_KHR_android_surface";
const VI_SURFACE: &CStr = c"VK_NN_vi_surface";
const VI_SURFACE_CREATE_INFO: u32 = 1_000_062_000;
const EXTENSION_NOT_PRESENT: i32 = -7;

unsafe fn global(name: &CStr) -> usize {
    unsafe { vkGetInstanceProcAddr(core::ptr::null_mut(), name.as_ptr()) }
}

unsafe extern "C" fn create_instance(info: *const InstanceInfo, allocator: *const c_void, out: *mut Handle) -> i32 {
    type Create = unsafe extern "C" fn(*const InstanceInfo, *const c_void, *mut Handle) -> i32;
    let address = unsafe { global(c"vkCreateInstance") };
    if address == 0 || info.is_null() {
        return EXTENSION_NOT_PRESENT;
    }
    // Cache compiled shaders per stage, so that a new combination of known shaders
    // does not compile them again. The driver reads it when it makes a device.
    unsafe extern "C" {
        fn setenv(name: *const c_char, value: *const c_char, replace: i32) -> i32;
    }
    unsafe { setenv(c"NVK_SWITCH_STAGE_CACHE".as_ptr(), c"1".as_ptr(), 1) };
    let mut info = unsafe { *info };
    let names: Vec<*const c_char> = (0..info.extension_count as usize)
        .map(|i| unsafe {
            let name = *info.extensions.add(i);
            if CStr::from_ptr(name) == ANDROID_SURFACE { VI_SURFACE.as_ptr() } else { name }
        })
        .collect();
    info.extensions = names.as_ptr();
    let create: Create = unsafe { core::mem::transmute(address) };
    let result = unsafe { create(&info, allocator, out) };
    crate::log::line(&nxrs::alloc::format!("vkCreateInstance = {result}"));
    if result == 0 {
        crate::vk_overlay::set_instance(unsafe { *out });
    }
    result
}

unsafe extern "C" fn enumerate_extensions(layer: *const c_char, count: *mut u32, out: *mut Extension) -> i32 {
    type Enumerate = unsafe extern "C" fn(*const c_char, *mut u32, *mut Extension) -> i32;
    let enumerate: Enumerate = unsafe { core::mem::transmute(global(c"vkEnumerateInstanceExtensionProperties")) };
    let result = unsafe { enumerate(layer, count, out) };
    if !out.is_null() {
        for i in 0..unsafe { *count } as usize {
            let entry = unsafe { &mut *out.add(i) };
            if entry.name.starts_with(VI_SURFACE.to_bytes_with_nul()) {
                let replacement = ANDROID_SURFACE.to_bytes_with_nul();
                entry.name[..replacement.len()].copy_from_slice(replacement);
            }
        }
    }
    result
}

unsafe extern "C" fn create_surface(instance: Handle, _info: *const c_void, allocator: *const c_void, out: *mut u64) -> i32 {
    type Create = unsafe extern "C" fn(Handle, *const SurfaceInfo, *const c_void, *mut u64) -> i32;
    let address = unsafe { vkGetInstanceProcAddr(instance, c"vkCreateViSurfaceNN".as_ptr()) };
    if address == 0 {
        return EXTENSION_NOT_PRESENT;
    }
    let info = SurfaceInfo {
        kind: VI_SURFACE_CREATE_INFO,
        next: core::ptr::null(),
        flags: 0,
        window: unsafe { nxrs_sys::nwindowGetDefault() }.cast(),
    };
    let create: Create = unsafe { core::mem::transmute(address) };
    let result = unsafe { create(instance, &info, allocator, out) };
    crate::log::line(&nxrs::alloc::format!("vkCreateViSurfaceNN = {result}"));
    result
}

fn hook(name: &[u8]) -> Option<usize> {
    let address = match name {
        b"vkGetInstanceProcAddr" => instance_proc as *const (),
        b"vkGetDeviceProcAddr" => device_proc as *const (),
        b"vkCreateInstance" => create_instance as *const (),
        b"vkEnumerateInstanceExtensionProperties" => enumerate_extensions as *const (),
        b"vkCreateAndroidSurfaceKHR" => create_surface as *const (),
        _ => return crate::vk_overlay::hook(name),
    };
    Some(address as usize)
}

unsafe extern "C" fn instance_proc(instance: Handle, name: *const c_char) -> usize {
    let bytes = unsafe { CStr::from_ptr(name) }.to_bytes();
    if let Some(address) = hook(bytes) {
        return address;
    }
    unsafe { vkGetInstanceProcAddr(instance, name) }
}

unsafe extern "C" fn device_proc(device: Handle, name: *const c_char) -> usize {
    let bytes = unsafe { CStr::from_ptr(name) }.to_bytes();
    if let Some(address) = hook(bytes) {
        return address;
    }
    unsafe { vkGetDeviceProcAddr(device, name) }
}

pub fn resolve(name: &str) -> u64 {
    if let Some(address) = hook(name.as_bytes()) {
        return address as u64;
    }
    let bytes = name.as_bytes();
    let mut stack = [0u8; 128];
    let mut heap = Vec::new();
    let ptr = if bytes.len() < stack.len() {
        stack[..bytes.len()].copy_from_slice(bytes);
        stack[bytes.len()] = 0;
        stack.as_ptr()
    } else {
        heap.reserve_exact(bytes.len() + 1);
        heap.extend_from_slice(bytes);
        heap.push(0);
        heap.as_ptr()
    };
    let address = unsafe { vkGetInstanceProcAddr(core::ptr::null_mut(), ptr.cast()) };
    if address == 0 {
        crate::log::line(&nxrs::alloc::format!("vulkan: dlsym missed {name}"));
    }
    address as u64
}
