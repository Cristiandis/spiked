//! The login cookie on the SD card, encrypted with a key that only this
//! console's security engine can derive. The key never reaches our memory.
//!
//! This protects a copied or shared card. It does not protect against other
//! homebrew on the same console, which can ask the engine for the same key.
//!
//! Call these from the main thread only: `spl:mig` allows one guard at a time.

use crate::{integrity, log, read_sd_file};
use nxrs::alloc::{format, vec, vec::Vec};
use nxrs::fs::{FileSystem, OpenMode};
use nxrs::spl::SplCrypto;

/// Where a user puts a new cookie. Deleted once it has been encrypted.
const PLAIN: &core::ffi::CStr = c"/switch/spiked/auth-cookie.txt";
const SEALED: &core::ffi::CStr = c"/switch/spiked/auth-cookie.bin";
const TEMP: &core::ffi::CStr = c"/switch/spiked/auth-cookie.tmp";

// Not secrets: the engine mixes them with a key fused into this console.
// Changing either one makes every saved cookie unreadable.
const KEK_SOURCE: [u8; 16] = *b"spiked-cookie-kk";
const KEY_SOURCE: [u8; 16] = *b"spiked-cookie-k1";

/// File layout: MAGIC, IV, then AES-CTR of SHA-256(cookie), length, cookie, padding.
const MAGIC: &[u8; 4] = b"SPK1";
const HEADER: usize = 4 + 16;
const BODY_HEADER: usize = 32 + 4;
const LIMIT: usize = 16 * 1024;
const FILE_LIMIT: usize = HEADER + LIMIT + 64;

/// Page-aligned memory for the security engine's DMA.
#[derive(Clone, Copy)]
#[repr(C, align(4096))]
struct Page([u8; 4096]);

/// AES-CTR, so this both encrypts and decrypts. `data` is a multiple of 16 bytes.
fn crypt(data: &[u8], iv: &[u8; 16]) -> nxrs::Result<Option<Vec<u8>>> {
    let Some(spl) = SplCrypto::open()? else { return Ok(None) };
    let pages = data.len().div_ceil(4096);
    let mut input = vec![Page([0; 4096]); pages];
    let mut output = vec![Page([0; 4096]); pages];
    // SAFETY: `Page` is plain bytes without padding, and `pages` hold `data`.
    let (input, output) = unsafe {
        (
            core::slice::from_raw_parts_mut(input.as_mut_ptr().cast::<u8>(), data.len()),
            core::slice::from_raw_parts_mut(output.as_mut_ptr().cast::<u8>(), data.len()),
        )
    };
    input.copy_from_slice(data);
    let slot = spl.lock_aes_engine()?;
    // Option 1: a key unique to this console. Generation 0 survives firmware updates.
    let done = spl
        .generate_aes_kek(&KEK_SOURCE, 0, 1)
        .and_then(|kek| spl.load_aes_key(&kek, &KEY_SOURCE, slot))
        .and_then(|()| spl.crypt_aes_ctr(output, input, slot, iv));
    let _ = spl.unlock_aes_engine(slot);
    done?;
    Ok(Some(output.to_vec()))
}

fn run_crypt(data: &[u8], iv: &[u8; 16]) -> Option<Vec<u8>> {
    match crypt(data, iv) {
        Ok(out) => out,
        Err(e) => {
            log::line(&format!("cookie encryption unavailable: {e:?}"));
            None
        }
    }
}

fn seal(cookie: &[u8]) -> Option<Vec<u8>> {
    if cookie.is_empty() || cookie.len() > LIMIT {
        return None;
    }
    let mut body = Vec::from(integrity::sha256(cookie));
    body.extend_from_slice(&(cookie.len() as u32).to_le_bytes());
    body.extend_from_slice(cookie);
    body.resize(body.len().next_multiple_of(16), 0);
    let mut iv = [0u8; 16];
    // SAFETY: `iv` is writable for its length.
    unsafe { nxrs_sys::randomGet(iv.as_mut_ptr().cast(), iv.len() as _) };
    let mut file = Vec::from(&MAGIC[..]);
    file.extend_from_slice(&iv);
    file.extend_from_slice(&run_crypt(&body, &iv)?);
    Some(file)
}

/// `None` for a damaged file or one written by another console.
fn open(file: &[u8]) -> Option<Vec<u8>> {
    if file.len() < HEADER + BODY_HEADER || (file.len() - HEADER) % 16 != 0 || !file.starts_with(MAGIC) {
        return None;
    }
    let iv: [u8; 16] = file[4..HEADER].try_into().ok()?;
    let body = run_crypt(&file[HEADER..], &iv)?;
    let length = u32::from_le_bytes(body[32..BODY_HEADER].try_into().ok()?) as usize;
    let cookie = body[BODY_HEADER..].get(..length)?;
    (integrity::sha256(cookie)[..] == body[..32]).then(|| Vec::from(cookie))
}

fn load_sealed() -> Option<Vec<u8>> {
    open(&read_sd_file(SEALED.to_bytes(), FILE_LIMIT)?)
}

/// Encrypts `cookie` and replaces the saved file.
pub fn save(cookie: &[u8]) -> Option<()> {
    let data = seal(cookie)?;
    let mut sd = FileSystem::open_sd_card().ok()?;
    let _ = sd.delete_file(TEMP);
    sd.create_file(TEMP, data.len() as i64, 0).ok()?;
    {
        let mut file = sd.open_file(TEMP, OpenMode::WRITE).ok()?;
        file.write(0, &data).ok()?;
        file.flush().ok()?;
    }
    let _ = sd.delete_file(SEALED);
    sd.rename_file(TEMP, SEALED).ok()
}

/// Puts the saved cookie into memory. A plaintext file takes priority, so that
/// adding one signs in with it; it is removed after the encrypted copy reads back.
pub fn sign_in() {
    if let Some(plain) = read_sd_file(PLAIN.to_bytes(), LIMIT) {
        if jni::set_auth_cookie(&plain) {
            let mut buf = [0u8; LIMIT];
            let n = jni::auth_cookie(&mut buf);
            if save(&buf[..n]).is_some() && load_sealed().as_deref() == Some(&buf[..n]) {
                match FileSystem::open_sd_card().and_then(|mut sd| sd.delete_file(PLAIN)) {
                    Ok(()) => log::line("auth cookie encrypted; auth-cookie.txt removed"),
                    Err(e) => log::line(&format!("cannot remove auth-cookie.txt: {e:?}")),
                }
            } else {
                log::line("could not encrypt the auth cookie; auth-cookie.txt was kept");
            }
            return;
        }
        log::line("auth-cookie.txt was rejected; expected a printable .ROBLOSECURITY value");
    }
    match load_sealed() {
        Some(cookie) => {
            jni::set_auth_cookie(&cookie);
        }
        None if read_sd_file(SEALED.to_bytes(), FILE_LIMIT).is_some() => {
            log::line("auth-cookie.bin cannot be read; add auth-cookie.txt again");
        }
        None => {}
    }
}
