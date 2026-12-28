//! Path cleanup. Linux resolves `.`, `..` and repeated slashes itself; the
//! Switch file system service is stricter.
use alloc::vec::Vec;

pub fn normalize(path: &[u8]) -> Vec<u8> {
    let absolute = path.first() == Some(&b'/');
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in path.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." if parts.last().is_some_and(|p| *p != b"..") => {
                parts.pop();
            }
            b".." if absolute => {}
            other => parts.push(other),
        }
    }
    let mut out = Vec::from(if absolute { &b"/"[..] } else { b"" });
    out.extend_from_slice(&parts.join(&b'/'));
    out
}
