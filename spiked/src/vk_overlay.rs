//! Draws the UI frame into the swapchain image with the GPU just before it is
//! presented.
use core::cell::UnsafeCell;
use core::ffi::{CStr, c_char, c_void};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering::*};
use nxrs::alloc::{format, vec::Vec};
use nxrs_gui::{VkRenderer, VkTarget};

use crate::overlay;

type Handle = *mut c_void;

unsafe extern "C" {
    fn vkGetInstanceProcAddr(instance: Handle, name: *const c_char) -> usize;
    fn vkGetDeviceProcAddr(device: Handle, name: *const c_char) -> usize;
}

const ALL_COMMANDS: u32 = 0x10000;
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SwapchainInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    surface: u64,
    min_images: u32,
    format: u32,
    color_space: u32,
    width: u32,
    height: u32,
    layers: u32,
    usage: u32,
    sharing: u32,
    family_count: u32,
    families: *const u32,
    transform: u32,
    alpha: u32,
    mode: u32,
    clipped: u32,
    old: u64,
}

#[repr(C)]
pub struct QueueInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    family: u32,
}

#[repr(C)]
pub struct DeviceInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    queue_count: u32,
    queues: *const QueueInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PresentInfo {
    kind: u32,
    next: *const c_void,
    wait_count: u32,
    waits: *const u64,
    count: u32,
    swapchains: *const u64,
    indices: *const u32,
    results: *mut i32,
}

/// `VkCommandPoolCreateInfo`, `VkFenceCreateInfo` and `VkSemaphoreCreateInfo`.
#[repr(C)]
struct SmallInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    family: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryType {
    flags: u32,
    heap: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct MemoryHeap {
    size: u64,
    flags: u32,
}

#[repr(C)]
struct MemoryProperties {
    type_count: u32,
    types: [MemoryType; 32],
    heap_count: u32,
    heaps: [MemoryHeap; 16],
}

#[repr(C)]
struct CommandAllocateInfo {
    kind: u32,
    next: *const c_void,
    pool: u64,
    level: u32,
    count: u32,
}

#[repr(C)]
struct BeginInfo {
    kind: u32,
    next: *const c_void,
    flags: u32,
    inheritance: *const c_void,
}

#[repr(C)]
struct SubmitInfo {
    kind: u32,
    next: *const c_void,
    wait_count: u32,
    waits: *const u64,
    wait_stages: *const u32,
    command_count: u32,
    commands: *const Handle,
    signal_count: u32,
    signals: *const u64,
}

macro_rules! device_functions {
    ($($field:ident = $name:literal: fn($($arg:ty),*) $(-> $out:ty)?;)*) => {
        #[derive(Clone, Copy)]
        struct Functions { $($field: unsafe extern "C" fn($($arg),*) $(-> $out)?,)* }

        impl Functions {
            unsafe fn load(device: Handle) -> Option<Self> {
                Some(Self { $($field: {
                    let address = unsafe { vkGetDeviceProcAddr(device, $name.as_ptr()) };
                    if address == 0 {
                        return None;
                    }
                    unsafe { core::mem::transmute::<usize, unsafe extern "C" fn($($arg),*) $(-> $out)?>(address) }
                },)* })
            }
        }
    };
}

device_functions! {
    create_swapchain = c"vkCreateSwapchainKHR": fn(Handle, *const SwapchainInfo, *const c_void, *mut u64) -> i32;
    destroy_swapchain = c"vkDestroySwapchainKHR": fn(Handle, u64, *const c_void);
    swapchain_images = c"vkGetSwapchainImagesKHR": fn(Handle, u64, *mut u32, *mut u64) -> i32;
    present = c"vkQueuePresentKHR": fn(Handle, *const PresentInfo) -> i32;
    destroy_device = c"vkDestroyDevice": fn(Handle, *const c_void);
    wait_idle = c"vkDeviceWaitIdle": fn(Handle) -> i32;
    create_pool = c"vkCreateCommandPool": fn(Handle, *const SmallInfo, *const c_void, *mut u64) -> i32;
    destroy_pool = c"vkDestroyCommandPool": fn(Handle, u64, *const c_void);
    allocate_commands = c"vkAllocateCommandBuffers": fn(Handle, *const CommandAllocateInfo, *mut Handle) -> i32;
    begin = c"vkBeginCommandBuffer": fn(Handle, *const BeginInfo) -> i32;
    end = c"vkEndCommandBuffer": fn(Handle) -> i32;
    submit = c"vkQueueSubmit": fn(Handle, u32, *const SubmitInfo, u64) -> i32;
    create_fence = c"vkCreateFence": fn(Handle, *const SmallInfo, *const c_void, *mut u64) -> i32;
    destroy_fence = c"vkDestroyFence": fn(Handle, u64, *const c_void);
    wait_fences = c"vkWaitForFences": fn(Handle, u32, *const u64, u32, u64) -> i32;
    reset_fences = c"vkResetFences": fn(Handle, u32, *const u64) -> i32;
    create_semaphore = c"vkCreateSemaphore": fn(Handle, *const SmallInfo, *const c_void, *mut u64) -> i32;
    destroy_semaphore = c"vkDestroySemaphore": fn(Handle, u64, *const c_void);
}

#[derive(Clone, Copy)]
struct Slot {
    command: Handle,
    fence: u64,
    ready: u64,
}

/// What one swapchain needs. Zero handles are ignored by the destroy calls.
struct Chain {
    swapchain: u64,
    pool: u64,
    renderer: Option<VkRenderer>,
    slots: Vec<Slot>,
    uploaded: u32,
}

#[derive(Clone, Copy)]
struct Device {
    handle: Handle,
    family: u32,
    memory_type: u32,
    vk: Functions,
}

struct State {
    device: Option<Device>,
    chain: Option<Chain>,
}

static INSTANCE: AtomicUsize = AtomicUsize::new(0);
static LOCK: AtomicBool = AtomicBool::new(false);

struct Shared(UnsafeCell<State>);
// SAFETY: only touched through `with_state`, which holds `LOCK`.
unsafe impl Sync for Shared {}
static STATE: Shared = Shared(UnsafeCell::new(State { device: None, chain: None }));

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> R {
    while LOCK.compare_exchange(false, true, Acquire, Relaxed).is_err() {
        core::hint::spin_loop();
    }
    // SAFETY: the lock is held.
    let result = f(unsafe { &mut *STATE.0.get() });
    LOCK.store(false, Release);
    result
}

/// Frames the engine has presented: tells a stalled renderer from a black one.
pub static SWAPS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

pub fn set_instance(instance: Handle) {
    INSTANCE.store(instance as usize, Release);
}

pub fn hook(name: &[u8]) -> Option<usize> {
    let address = match name {
        b"vkCreateDevice" => create_device as *const (),
        b"vkDestroyDevice" => destroy_device as *const (),
        b"vkCreateSwapchainKHR" => create_swapchain as *const (),
        b"vkDestroySwapchainKHR" => destroy_swapchain as *const (),
        b"vkQueuePresentKHR" => present as *const (),
        _ => return crate::pipeline_cache::hook(name),
    };
    Some(address as usize)
}

fn instance_function(name: &CStr) -> usize {
    unsafe { vkGetInstanceProcAddr(INSTANCE.load(Acquire) as Handle, name.as_ptr()) }
}

/// Host-visible, host-coherent memory. A buffer's type mask always includes one such type.
unsafe fn host_memory_type(physical: Handle) -> Option<u32> {
    type Get = unsafe extern "C" fn(Handle, *mut MemoryProperties);
    let address = instance_function(c"vkGetPhysicalDeviceMemoryProperties");
    if address == 0 {
        return None;
    }
    let get: Get = unsafe { core::mem::transmute(address) };
    let mut properties: MemoryProperties = unsafe { core::mem::zeroed() };
    unsafe { get(physical, &mut properties) };
    (0..properties.type_count).find(|&i| properties.types[i as usize].flags & 0b110 == 0b110)
}

unsafe extern "C" fn create_device(physical: Handle, info: *const DeviceInfo, allocator: *const c_void, out: *mut Handle) -> i32 {
    let address = instance_function(c"vkCreateDevice");
    if address == 0 {
        return -3; // VK_ERROR_INITIALIZATION_FAILED
    }
    type Create = unsafe extern "C" fn(Handle, *const DeviceInfo, *const c_void, *mut Handle) -> i32;
    // SAFETY: `address` is the driver's `vkCreateDevice`.
    let create: Create = unsafe { core::mem::transmute(address) };
    let result = unsafe { create(physical, info, allocator, out) };
    if result == 0 {
        crate::pipeline_cache::attach(unsafe { *out });
        let info = unsafe { &*info };
        let memory_type = unsafe { host_memory_type(physical) };
        let vk = unsafe { Functions::load(*out) };
        match (memory_type, vk) {
            (Some(memory_type), Some(vk)) if info.queue_count > 0 => {
                // The Switch GPU has one queue family.
                let family = unsafe { (*info.queues).family };
                with_state(|state| state.device = Some(Device { handle: unsafe { *out }, family, memory_type, vk }));
            }
            _ => crate::log::line("vulkan overlay: device not usable"),
        }
    }
    result
}

unsafe fn release(device: &Device, chain: Chain) {
    let (d, vk) = (device.handle, &device.vk);
    unsafe {
        (vk.wait_idle)(d);
        for slot in &chain.slots {
            (vk.destroy_fence)(d, slot.fence, null());
            (vk.destroy_semaphore)(d, slot.ready, null());
        }
        (vk.destroy_pool)(d, chain.pool, null());
        if let Some(mut renderer) = chain.renderer {
            renderer.destroy();
        }
    }
}

unsafe fn build(device: &Device, swapchain: u64, info: &SwapchainInfo) -> Option<Chain> {
    let mut chain = Chain { swapchain, pool: 0, renderer: None, slots: Vec::new(), uploaded: 0 };
    if unsafe { fill(device, &mut chain, info) } {
        Some(chain)
    } else {
        unsafe { release(device, chain) };
        None
    }
}

unsafe fn fill(device: &Device, chain: &mut Chain, info: &SwapchainInfo) -> bool {
    let (d, vk) = (device.handle, &device.vk);
    unsafe {
        let mut count = 0;
        if (vk.swapchain_images)(d, chain.swapchain, &mut count, null_mut()) != 0 {
            return false;
        }
        let mut images = Vec::new();
        images.resize(count as usize, 0u64);
        if (vk.swapchain_images)(d, chain.swapchain, &mut count, images.as_mut_ptr()) != 0 {
            return false;
        }
        // Flag 2: command buffers may be re-recorded one at a time.
        let pool = SmallInfo { kind: 39, next: null(), flags: 2, family: device.family };
        if (vk.create_pool)(d, &pool, null(), &mut chain.pool) != 0 {
            return false;
        }
        let target = VkTarget {
            device: d,
            get_proc: vkGetDeviceProcAddr,
            host_memory_type: device.memory_type,
            format: info.format,
            width: info.width,
            height: info.height,
            images: &images,
        };
        chain.renderer = VkRenderer::new(&target);
        if chain.renderer.is_none() {
            return false;
        }
        for _ in &images {
            let mut slot = Slot { command: null_mut(), fence: 0, ready: 0 };
            let commands = CommandAllocateInfo { kind: 40, next: null(), pool: chain.pool, level: 0, count: 1 };
            // Fences start signalled so the first wait returns.
            let fence = SmallInfo { kind: 8, next: null(), flags: 1, family: 0 };
            let semaphore = SmallInfo { kind: 9, next: null(), flags: 0, family: 0 };
            let ok = (vk.allocate_commands)(d, &commands, &mut slot.command) == 0
                && (vk.create_fence)(d, &fence, null(), &mut slot.fence) == 0
                && (vk.create_semaphore)(d, &semaphore, null(), &mut slot.ready) == 0;
            chain.slots.push(slot);
            if !ok {
                return false;
            }
        }
    }
    true
}

unsafe extern "C" fn create_swapchain(device: Handle, info: *const SwapchainInfo, allocator: *const c_void, out: *mut u64) -> i32 {
    let Some(vk) = (unsafe { Functions::load(device) }) else { return -3; };
    let original = unsafe { &*info };
    let mut wanted = *original;
    wanted.usage |= 0x10; // COLOR_ATTACHMENT
    // With only two images a frame that just misses vsync stalls for a whole one.
    wanted.min_images = wanted.min_images.max(3);
    crate::log::line(&format!(
        "vulkan: swapchain present mode {}, images {} -> {}",
        original.mode, original.min_images, wanted.min_images
    ));
    with_state(|state| {
        let ours = state.device.filter(|d| d.handle == device);
        if let (Some(ours), Some(old)) = (ours, state.chain.take()) {
            unsafe { release(&ours, old) };
        }
        let result = unsafe { (vk.create_swapchain)(device, &wanted, allocator, out) };
        if result != 0 {
            crate::log::line(&format!("vulkan overlay: swapchain with COLOR_ATTACHMENT failed: {result}"));
            return unsafe { (vk.create_swapchain)(device, original, allocator, out) };
        }
        if let Some(ours) = ours {
            state.chain = unsafe { build(&ours, *out, &wanted) };
            crate::log::line(&format!(
                "vulkan overlay: {}x{} format {} ready={}",
                wanted.width, wanted.height, wanted.format, state.chain.is_some()
            ));
        }
        result
    })
}

unsafe extern "C" fn destroy_swapchain(device: Handle, swapchain: u64, allocator: *const c_void) {
    with_state(|state| {
        if let Some(ours) = state.device.filter(|d| d.handle == device)
            && let Some(chain) = state.chain.take_if(|chain| chain.swapchain == swapchain)
        {
            unsafe { release(&ours, chain) };
        }
    });
    if let Some(vk) = unsafe { Functions::load(device) } {
        unsafe { (vk.destroy_swapchain)(device, swapchain, allocator) };
    }
}

unsafe extern "C" fn destroy_device(device: Handle, allocator: *const c_void) {
    crate::pipeline_cache::detach(device);
    with_state(|state| {
        if let Some(ours) = state.device.filter(|d| d.handle == device) {
            if let Some(chain) = state.chain.take() {
                unsafe { release(&ours, chain) };
            }
            state.device = None;
        }
    });
    if let Some(vk) = unsafe { Functions::load(device) } {
        unsafe { (vk.destroy_device)(device, allocator) };
    }
}

/// Records and submits the draw. Returns the semaphore the present must wait on.
unsafe fn compose(device: &Device, chain: &mut Chain, queue: Handle, info: &PresentInfo) -> Option<u64> {
    let (d, vk) = (device.handle, &device.vk);
    let index = unsafe { *info.indices } as usize;
    let slot = *chain.slots.get(index)?;
    let renderer = chain.renderer.as_mut()?;

    // If the app thread is writing, the previous frame stays.
    let slots = &chain.slots;
    let newer = overlay::with_newer_frame(chain.uploaded, |mesh| {
        // Every earlier draw must have finished reading the buffers.
        for slot in slots {
            unsafe { (vk.wait_fences)(d, 1, &slot.fence, 1, u64::MAX) };
        }
        unsafe { renderer.upload(mesh) };
    });
    if let Some(version) = newer {
        chain.uploaded = version;
    }
    if chain.uploaded == 0 {
        return None;
    }

    unsafe {
        if (vk.wait_fences)(d, 1, &slot.fence, 1, u64::MAX) != 0 {
            return None;
        }
        let begin = BeginInfo { kind: 42, next: null(), flags: 1, inheritance: null() };
        if (vk.begin)(slot.command, &begin) != 0 {
            return None;
        }
        renderer.record(slot.command, index);
        if (vk.end)(slot.command) != 0 {
            return None;
        }

        let mut stages = Vec::new();
        stages.resize(info.wait_count as usize, ALL_COMMANDS);
        let submit = SubmitInfo {
            kind: 4,
            next: null(),
            wait_count: info.wait_count,
            waits: info.waits,
            wait_stages: stages.as_ptr(),
            command_count: 1,
            commands: &slot.command,
            signal_count: 1,
            signals: &slot.ready,
        };
        (vk.reset_fences)(d, 1, &slot.fence);
        if (vk.submit)(queue, 1, &submit, slot.fence) != 0 {
            // Signal it again, or the next wait never returns.
            (vk.submit)(queue, 0, null(), slot.fence);
            return None;
        }
    }
    Some(slot.ready)
}

unsafe extern "C" fn present(queue: Handle, info: *const PresentInfo) -> i32 {
    SWAPS.fetch_add(1, Relaxed);
    let original = unsafe { &*info };
    let (vk, ready) = with_state(|state| {
        let Some(device) = state.device else { return (None, None); };
        let mut ready = None;
        if overlay::visible()
            && original.count == 1
            && let Some(chain) = state.chain.as_mut().filter(|c| c.swapchain == unsafe { *original.swapchains })
        {
            ready = unsafe { compose(&device, chain, queue, original) };
        }
        (Some(device.vk), ready)
    });
    let Some(vk) = vk else { return -3; };
    let mut patched = *original;
    if let Some(ready) = &ready {
        patched.wait_count = 1;
        patched.waits = ready;
    }
    unsafe { (vk.present)(queue, &patched) }
}
