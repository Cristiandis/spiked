//! File checksums.
use nxrs_sys as sys;

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hash = [0u8; 32];
    // SAFETY: `hash` holds the 32 output bytes and `data` is readable for its length.
    unsafe { sys::sha256CalculateHash(hash.as_mut_ptr().cast(), data.as_ptr().cast(), data.len()) };
    hash
}
