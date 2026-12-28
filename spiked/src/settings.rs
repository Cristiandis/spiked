//! Client settings: fetched from Roblox at every start, like Mocktail does,
//! with the last good copy on the SD card as the fallback.
//!
//! Derived from Mocktail (https://github.com/komaruworld/mocktail),
//! Copyright 2026 komaruworld, under the Apache License, Version 2.0.
//! See NOTICE and LICENSES/Apache-2.0.txt. Changed for the Switch port.
use core::ffi::CStr;
use core::sync::atomic::{AtomicPtr, Ordering};
use nxrs::alloc::{boxed::Box, ffi::CString, format, vec::Vec};

use crate::{log, reply, servers};

const HOST: &CStr = c"clientsettingscdn.roblox.com";
const PATH: &str = "/v2/settings/application/GoogleAndroidApp";
const LIMIT: usize = 8 * 1024 * 1024;
const CACHE: &[u8] = b"/switch/spiked/client-settings.json";
const CACHE_C: &CStr = c"sdmc:/switch/spiked/client-settings.json";
const TEMP_C: &CStr = c"sdmc:/switch/spiked/client-settings.json.tmp";

unsafe extern "C" {
    fn fopen(path: *const u8, mode: *const u8) -> *mut core::ffi::c_void;
    fn fwrite(p: *const u8, size: usize, n: usize, f: *mut core::ffi::c_void) -> usize;
    fn fclose(f: *mut core::ffi::c_void) -> i32;
    fn remove(path: *const u8) -> i32;
    fn rename(from: *const u8, to: *const u8) -> i32;
}

static LOADED: AtomicPtr<CString> = AtomicPtr::new(core::ptr::null_mut());

/// The settings for this run. The first call fetches them; later calls return
/// the same bytes. `None` only if there is neither a download nor a cache.
pub fn get() -> Option<&'static CStr> {
    let mut current = LOADED.load(Ordering::Acquire);
    if current.is_null() {
        let new = Box::into_raw(Box::new(load()?));
        current = match LOADED.compare_exchange(current, new, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => new,
            Err(first) => {
                // SAFETY: `new` was never published.
                drop(unsafe { Box::from_raw(new) });
                first
            }
        };
    }
    // SAFETY: a published value is never freed or changed.
    Some(unsafe { &*current }.as_c_str())
}

fn load() -> Option<CString> {
    match download() {
        Ok(bytes) => {
            log::line(&format!("client settings: downloaded {} bytes", bytes.len()));
            if save(&bytes).is_none() {
                log::line("client settings: could not update the cache");
            }
            CString::new(bytes).ok()
        }
        Err(why) => {
            log::line(&format!("client settings: download failed: {why}"));
            let cached = crate::read_sd_file(CACHE, LIMIT).filter(|bytes| valid(bytes));
            log::line(if cached.is_some() {
                "client settings: using the cached copy"
            } else {
                "client settings: no usable cache, textures may not load"
            });
            CString::new(cached?).ok()
        }
    }
}

fn download() -> Result<Vec<u8>, nxrs::alloc::string::String> {
    let raw = servers::get_public(HOST, PATH, LIMIT)?;
    let (status, body) = reply::parse(&raw)?;
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    if !valid(&body) {
        return Err("reply is not a settings file".into());
    }
    Ok(body)
}

/// Complete JSON with a non-empty `applicationSettings` object.
fn valid(bytes: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .and_then(|v| v["applicationSettings"].as_object().map(|o| !o.is_empty()))
        .unwrap_or(false)
}

/// Writes beside the old copy first, so a failed write leaves it intact.
fn save(bytes: &[u8]) -> Option<()> {
    // SAFETY: NUL-terminated strings; the write stays within `bytes`.
    unsafe {
        let f = fopen(TEMP_C.as_ptr().cast(), c"wb".as_ptr().cast());
        if f.is_null() {
            return None;
        }
        let written = fwrite(bytes.as_ptr(), 1, bytes.len(), f);
        if fclose(f) != 0 || written != bytes.len() {
            remove(TEMP_C.as_ptr().cast());
            return None;
        }
        // Horizon cannot rename over an existing file.
        remove(CACHE_C.as_ptr().cast());
        (rename(TEMP_C.as_ptr().cast(), CACHE_C.as_ptr().cast()) == 0).then_some(())
    }
}
