//! AAudio output bridge backed by Horizon's `audout` PCM service.
use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicUsize, Ordering};
use nxrs::audio::AudioOut;

const AAUDIO_OK: i32 = 0;
const AAUDIO_ERROR_INVALID_STATE: i32 = -895;
const AAUDIO_FORMAT_PCM_I16: i32 = 1;
const AAUDIO_FORMAT_PCM_FLOAT: i32 = 2;
const FRAMES: usize = 1024;
const BUFFERS: usize = 4;
const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
type DataCallback = unsafe extern "C" fn(*mut Stream, *mut c_void, *mut c_void, i32) -> i32;
type ErrorCallback = unsafe extern "C" fn(*mut Stream, *mut c_void, i32);

#[repr(C)]
struct Builder {
    sample_rate: AtomicI32,
    channels: AtomicI32,
    format: AtomicI32,
    direction: AtomicI32,
    callback: AtomicUsize,
    error_callback: AtomicUsize,
    user_data: AtomicUsize,
}

#[repr(C)]
struct Stream {
    started: AtomicBool,
    closed: AtomicBool,
    channels: i32,
    format: i32,
    callback: AtomicUsize,
    error_callback: AtomicUsize,
    user_data: AtomicUsize,
}

impl Builder {
    fn new() -> Self {
        Self {
            sample_rate: AtomicI32::new(48_000),
            channels: AtomicI32::new(2),
            format: AtomicI32::new(AAUDIO_FORMAT_PCM_FLOAT),
            direction: AtomicI32::new(AAUDIO_DIRECTION_OUTPUT),
            callback: AtomicUsize::new(0),
            error_callback: AtomicUsize::new(0),
            user_data: AtomicUsize::new(0),
        }
    }
}

#[repr(align(4096))]
struct AlignedPcm<T>(T);
static WORKER_STARTED: AtomicBool = AtomicBool::new(false);
static STREAM: AtomicUsize = AtomicUsize::new(0);
static mut SOURCE_PCM: AlignedPcm<[f32; FRAMES * 2]> = AlignedPcm([0.0; FRAMES * 2]);
static mut SWITCH_PCM: [AlignedPcm<[i16; FRAMES * 2]>; BUFFERS] = [const { AlignedPcm([0; FRAMES * 2]) }; BUFFERS];

extern "C" fn audio_entry(_arg: u64) -> u64 {
    audio_worker();
    0
}

pub fn start_worker() -> Result<(), &'static str> {
    if WORKER_STARTED.swap(true, Ordering::AcqRel) { return Ok(()); }
    if compat::thread::create(&crate::HOST, 1 << 20, audio_entry, 0).is_err() {
        WORKER_STARTED.store(false, Ordering::Release);
        return Err("could not start audio output worker");
    }
    Ok(())
}

fn render(out: &mut [i16; FRAMES * 2]) {
    let pointer = STREAM.load(Ordering::Acquire) as *mut Stream;
    let Some(stream) = (unsafe { pointer.as_ref() }) else {
        out.fill(0);
        return;
    };
    let callback = stream.callback.load(Ordering::Acquire);
    if callback == 0 || stream.closed.load(Ordering::Acquire) || !stream.started.load(Ordering::Acquire) {
        out.fill(0);
        return;
    }
    let cb: DataCallback = unsafe { core::mem::transmute(callback) };
    let source = unsafe { &mut (*core::ptr::addr_of_mut!(SOURCE_PCM)).0 };
    source.fill(0.0);
    let user = stream.user_data.load(Ordering::Relaxed) as *mut c_void;
    if unsafe { cb(pointer, user, source.as_mut_ptr().cast(), FRAMES as i32) } != 0 {
        stream.started.store(false, Ordering::Release);
    }
    let channels = stream.channels as usize;
    if stream.format == AAUDIO_FORMAT_PCM_I16 {
        let integers = source.as_ptr().cast::<i16>();
        if channels == 2 {
            // SAFETY: `source` holds `FRAMES * 2` f32s, which is larger than `FRAMES * 2` i16s.
            unsafe { core::ptr::copy_nonoverlapping(integers, out.as_mut_ptr(), FRAMES * 2) };
        } else {
            for (frame, pair) in out.chunks_exact_mut(2).enumerate() {
                // SAFETY: `frame < FRAMES` and `channels == 1`.
                let sample = unsafe { integers.add(frame).read() };
                pair[0] = sample;
                pair[1] = sample;
            }
        }
    } else if channels == 2 {
        for (dst, &src) in out.iter_mut().zip(source.iter()) {
            *dst = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
        }
    } else {
        for (pair, &src) in out.chunks_exact_mut(2).zip(source.iter().take(FRAMES)) {
            let sample = (src.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            pair[0] = sample;
            pair[1] = sample;
        }
    }
}

fn audio_worker() {
    let Ok(Some(output)) = AudioOut::open() else { return; };
    if output.start().is_err() { return; }
    unsafe { nxrs_sys::svcSetThreadPriority(0xFFFF_8000, 0x2B) };
    let mut records: [nxrs_sys::AudioOutBuffer; BUFFERS] = unsafe { core::mem::zeroed() };
    for (index, record) in records.iter_mut().enumerate() {
        let samples = unsafe { &mut (*core::ptr::addr_of_mut!(SWITCH_PCM))[index].0 };
        record.buffer = samples.as_mut_ptr().cast();
        record.buffer_size = core::mem::size_of_val(samples) as u64;
        record.data_size = record.buffer_size;
        render(samples);
        if unsafe { nxrs_sys::audoutAppendAudioOutBuffer(record) } != 0 { return; }
    }
    loop {
        let mut released = core::ptr::null_mut();
        let mut count = 0;
        if unsafe { nxrs_sys::audoutWaitPlayFinish(&mut released, &mut count, u64::MAX) } != 0 {
            unsafe { nxrs_sys::svcSleepThread(2_000_000) };
            continue;
        }
        while count > 0 && !released.is_null() {
            let samples = unsafe { &mut *(*released).buffer.cast::<[i16; FRAMES * 2]>() };
            render(samples);
            if unsafe { nxrs_sys::audoutAppendAudioOutBuffer(released) } != 0 { return; }
            if unsafe { nxrs_sys::audoutGetReleasedAudioOutBuffer(&mut released, &mut count) } != 0 { break; }
        }
    }
}

unsafe extern "C" fn create_builder(out: *mut *mut Builder) -> i32 {
    if out.is_null() { return AAUDIO_ERROR_INVALID_STATE; }
    let builder = nxrs::alloc::boxed::Box::into_raw(nxrs::alloc::boxed::Box::new(Builder::new()));
    unsafe { out.write(builder) };
    AAUDIO_OK
}
unsafe extern "C" fn delete_builder(builder: *mut Builder) {
    if !builder.is_null() { drop(unsafe { nxrs::alloc::boxed::Box::from_raw(builder) }); }
}
unsafe extern "C" fn set_callback(builder: *mut Builder, cb: Option<DataCallback>, user: *mut c_void) {
    if let Some(builder) = unsafe { builder.as_ref() } {
        builder.callback.store(cb.map_or(0, |f| f as usize), Ordering::Release);
        builder.user_data.store(user as usize, Ordering::Release);
    }
}
unsafe extern "C" fn set_error_callback(builder: *mut Builder, cb: Option<ErrorCallback>, _user: *mut c_void) {
    if let Some(builder) = unsafe { builder.as_ref() } {
        builder.error_callback.store(cb.map_or(0, |f| f as usize), Ordering::Release);
    }
}
unsafe extern "C" fn set_sample_rate(builder: *mut Builder, rate: i32) { if let Some(b) = unsafe { builder.as_ref() } { b.sample_rate.store(rate.clamp(8_000, 192_000), Ordering::Relaxed); } }
unsafe extern "C" fn set_channel_count(builder: *mut Builder, count: i32) { if let Some(b) = unsafe { builder.as_ref() } { b.channels.store(count.clamp(1, 2), Ordering::Relaxed); } }
unsafe extern "C" fn set_format(builder: *mut Builder, format: i32) { if let Some(b) = unsafe { builder.as_ref() } { b.format.store(if format == AAUDIO_FORMAT_PCM_I16 { format } else { AAUDIO_FORMAT_PCM_FLOAT }, Ordering::Relaxed); } }
unsafe extern "C" fn set_direction(builder: *mut Builder, direction: i32) { if let Some(b) = unsafe { builder.as_ref() } { b.direction.store(direction, Ordering::Relaxed); } }
unsafe extern "C" fn ignore_int(_builder: *mut Builder, _value: i32) {}

unsafe extern "C" fn open_stream(builder: *mut Builder, out: *mut *mut Stream) -> i32 {
    let (Some(builder), false) = (unsafe { builder.as_ref() }, out.is_null()) else { return AAUDIO_ERROR_INVALID_STATE; };
    if builder.direction.load(Ordering::Relaxed) != AAUDIO_DIRECTION_OUTPUT { return AAUDIO_ERROR_INVALID_STATE; }
    let stream = nxrs::alloc::boxed::Box::into_raw(nxrs::alloc::boxed::Box::new(Stream {
        started: AtomicBool::new(false), closed: AtomicBool::new(false),
        channels: builder.channels.load(Ordering::Relaxed),
        format: builder.format.load(Ordering::Relaxed),
        callback: AtomicUsize::new(builder.callback.load(Ordering::Acquire)),
        error_callback: AtomicUsize::new(builder.error_callback.load(Ordering::Acquire)),
        user_data: AtomicUsize::new(builder.user_data.load(Ordering::Acquire)),
    }));
    STREAM.store(stream as usize, Ordering::Release);
    unsafe { out.write(stream); }
    AAUDIO_OK
}
unsafe extern "C" fn request_start(stream: *mut Stream) -> i32 {
    let Some(s) = (unsafe { stream.as_ref() }) else { return AAUDIO_ERROR_INVALID_STATE; };
    if s.closed.load(Ordering::Acquire) { return AAUDIO_ERROR_INVALID_STATE; }
    s.started.store(true, Ordering::Release); AAUDIO_OK
}
unsafe extern "C" fn request_stop(stream: *mut Stream) -> i32 { if let Some(s) = unsafe { stream.as_ref() } { s.started.store(false, Ordering::Release); } AAUDIO_OK }
unsafe extern "C" fn request_pause(stream: *mut Stream) -> i32 { unsafe { request_stop(stream) } }
unsafe extern "C" fn close_stream(stream: *mut Stream) -> i32 { if let Some(s) = unsafe { stream.as_ref() } { s.started.store(false, Ordering::Release); s.closed.store(true, Ordering::Release); } AAUDIO_OK }
unsafe extern "C" fn get_sample_rate(_stream: *mut Stream) -> i32 { 48_000 }
unsafe extern "C" fn get_channel_count(stream: *mut Stream) -> i32 { unsafe { stream.as_ref() }.map_or(2, |s| s.channels) }
unsafe extern "C" fn get_format(stream: *mut Stream) -> i32 { unsafe { stream.as_ref() }.map_or(AAUDIO_FORMAT_PCM_FLOAT, |s| s.format) }
unsafe extern "C" fn get_buffer_size(_stream: *mut Stream) -> i32 { 1024 }
unsafe extern "C" fn get_frames_per_burst(_stream: *mut Stream) -> i32 { 256 }
unsafe extern "C" fn get_state(stream: *mut Stream) -> i32 { if unsafe { stream.as_ref().is_some_and(|s| s.started.load(Ordering::Acquire)) } { _started_state() } else { _stopped_state() } }
fn _started_state() -> i32 { 4 }
fn _stopped_state() -> i32 { 10 }
unsafe extern "C" fn get_xruns(_stream: *mut Stream) -> i32 { 0 }
unsafe extern "C" fn wait_state(stream: *mut Stream, _input: i32, _next: *mut i32, timeout: i64) -> i32 { if timeout > 0 { unsafe { nxrs_sys::svcSleepThread(timeout.min(10_000_000)) }; } unsafe { get_state(stream) } }
unsafe extern "C" fn stream_read(_stream: *mut Stream, _data: *mut c_void, _frames: i32, timeout: i64) -> i32 { if timeout > 0 { unsafe { nxrs_sys::svcSleepThread(timeout.min(10_000_000)) }; } AAUDIO_ERROR_INVALID_STATE }
unsafe extern "C" fn set_buffer_size(_stream: *mut Stream, requested: i32) -> i32 { requested.clamp(256, 4096) }

pub fn resolve(name: &str) -> Option<u64> {
    let address = match name {
        "AAudio_createStreamBuilder" => create_builder as *const (),
        "AAudioStreamBuilder_delete" => delete_builder as *const (),
        "AAudioStreamBuilder_setDataCallback" => set_callback as *const (),
        "AAudioStreamBuilder_setErrorCallback" => set_error_callback as *const (),
        "AAudioStreamBuilder_setBufferCapacityInFrames" | "AAudioStreamBuilder_setInputPreset" | "AAudioStreamBuilder_setPerformanceMode" | "AAudioStreamBuilder_setUsage" => ignore_int as *const (),
        "AAudioStreamBuilder_setDirection" => set_direction as *const (),
        "AAudioStreamBuilder_setFormat" => set_format as *const (),
        "AAudioStreamBuilder_setSampleRate" => set_sample_rate as *const (),
        "AAudioStreamBuilder_setChannelCount" => set_channel_count as *const (),
        "AAudioStreamBuilder_openStream" => open_stream as *const (),
        "AAudioStream_requestStart" => request_start as *const (),
        "AAudioStream_requestStop" => request_stop as *const (),
        "AAudioStream_requestPause" => request_pause as *const (),
        "AAudioStream_close" => close_stream as *const (),
        "AAudioStream_getSampleRate" => get_sample_rate as *const (),
        "AAudioStream_getChannelCount" => get_channel_count as *const (),
        "AAudioStream_getFormat" => get_format as *const (),
        "AAudioStream_getBufferCapacityInFrames" | "AAudioStream_getBufferSizeInFrames" => get_buffer_size as *const (),
        "AAudioStream_getFramesPerBurst" => get_frames_per_burst as *const (),
        "AAudioStream_getState" => get_state as *const (),
        "AAudioStream_getXRunCount" => get_xruns as *const (),
        "AAudioStream_waitForStateChange" => wait_state as *const (),
        "AAudioStream_read" => stream_read as *const (),
        "AAudioStream_setBufferSizeInFrames" => set_buffer_size as *const (),
        _ => return None,
    };
    Some(address as u64)
}
