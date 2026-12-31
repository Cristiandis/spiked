//! Saves files to a disk so that a crash at any moment leaves either the old or
//! the new state of all of them, never a mix.
//!
//! A save first writes everything it needs next to the files: `.tmp` holds a whole
//! new file, `.patch` only the parts of one that changed. Then it writes `.commit`,
//! which lists the files to delete and ends with `end` so that a partial one is
//! ignored. From there on `recover` can finish the job, as often as it takes: each
//! of its steps can be repeated.
use crate::cow::Contents;
use alloc::vec::Vec;

/// Failures are final: a method that returns false may have done half its work.
pub trait Disk {
    fn exists(&self, path: &[u8]) -> bool;
    fn read(&self, path: &[u8]) -> Option<Vec<u8>>;
    /// Replaces or creates the file.
    fn write(&self, path: &[u8], pieces: &mut dyn Iterator<Item = &[u8]>) -> bool;
    /// Overwrites parts of an existing file, and extends it if they reach past its end.
    fn write_at(&self, path: &[u8], parts: &mut dyn Iterator<Item = (u64, &[u8])>) -> bool;
    fn remove(&self, path: &[u8]);
    fn rename(&self, from: &[u8], to: &[u8]) -> bool;
}

pub struct Change<'a> {
    pub path: &'a [u8],
    /// `None` deletes the file.
    pub new: Option<&'a Contents>,
    /// What the disk holds, if that is known.
    pub old: Option<&'a Contents>,
}

const MAGIC: &[u8; 8] = b"SPKPATCH";

fn join(path: &[u8], suffix: &[u8]) -> Vec<u8> {
    [path, suffix].concat()
}

/// The parts to write if `change` is better done in place than as a whole file.
fn patch<'a>(change: &Change<'a>) -> Option<Vec<(u64, &'a [u8])>> {
    let (new, old) = (change.new?, change.old?);
    if old.is_empty() || new.len() < old.len() {
        return None;
    }
    let parts: Vec<_> = new.changes_since(old).collect();
    let size: usize = parts.iter().map(|(_, data)| data.len()).sum();
    // The parts are written twice. This also bounds what `recover` has to load.
    (size <= new.len() / 4).then_some(parts)
}

/// `MAGIC`, the number of parts, then offset and size of each, then their data.
fn header(parts: &[(u64, &[u8])]) -> Vec<u8> {
    let mut out = Vec::from(&MAGIC[..]);
    out.extend_from_slice(&(parts.len() as u64).to_le_bytes());
    for (at, data) in parts {
        out.extend_from_slice(&at.to_le_bytes());
        out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    }
    out
}

fn parse(patch: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    let mut rest = patch.strip_prefix(MAGIC)?;
    let mut number = || {
        let (n, tail) = rest.split_first_chunk::<8>()?;
        rest = tail;
        Some(u64::from_le_bytes(*n))
    };
    let mut index = Vec::new();
    for _ in 0..number()? {
        index.push((number()?, number()? as usize));
    }
    let mut parts = Vec::with_capacity(index.len());
    for (at, size) in index {
        let (data, tail) = rest.split_at_checked(size)?;
        rest = tail;
        parts.push((at, data));
    }
    rest.is_empty().then_some(parts)
}

/// Carries out a committed save. False if the disk refused something.
fn finish(disk: &dyn Disk, base: &[u8], parts: &[&[u8]]) -> bool {
    let marker = join(base, b".commit");
    let Some(list) = disk.read(&marker) else { return true };
    let mut ok = true;
    if list.ends_with(b"end\n") {
        for part in parts {
            let path = join(base, part);
            if list.split(|&b| b == b'\n').any(|line| line == &path[..]) {
                disk.remove(&path);
                continue;
            }
            let (tmp, patch) = (join(&path, b".tmp"), join(&path, b".patch"));
            if disk.exists(&tmp) {
                disk.remove(&path);
                ok &= disk.rename(&tmp, &path);
            } else if disk.exists(&patch) {
                let done = disk.read(&patch).is_some_and(|patch| {
                    parse(&patch).is_some_and(|parts| disk.write_at(&path, &mut parts.into_iter()))
                });
                ok &= done;
            }
        }
    }
    if ok {
        // Before the patches: without the marker they mean nothing.
        disk.remove(&marker);
        for part in parts {
            disk.remove(&join(&join(base, part), b".patch"));
        }
    }
    ok
}

/// Finishes a save that was cut off. To be called before the files are read.
pub fn recover(disk: &dyn Disk, base: &[u8], parts: &[&[u8]]) {
    finish(disk, base, parts);
    // If that failed there is nothing better to do than to go on without.
    disk.remove(&join(base, b".commit"));
}

/// Saves the files `base` + one of `parts`. Files that did not change need not be
/// in `changes`. Returns the bytes of file data written, or `None` if it failed;
/// then the disk's contents are not known any more, and `old` must be `None` for
/// these files the next time.
pub fn save(disk: &dyn Disk, base: &[u8], parts: &[&[u8]], changes: &[Change]) -> Option<usize> {
    recover(disk, base, parts);
    for part in parts {
        let path = join(base, part);
        disk.remove(&join(&path, b".tmp"));
        disk.remove(&join(&path, b".patch"));
    }
    let mut list = Vec::new();
    let mut written = 0;
    for change in changes {
        let Some(new) = change.new else {
            list.extend_from_slice(change.path);
            list.push(b'\n');
            continue;
        };
        let ok = if let Some(parts) = patch(change) {
            written += parts.iter().map(|(_, data)| data.len()).sum::<usize>();
            let header = header(&parts);
            let mut pieces = core::iter::once(&header[..]).chain(parts.iter().map(|p| p.1));
            disk.write(&join(change.path, b".patch"), &mut pieces)
        } else {
            written += new.len();
            disk.write(&join(change.path, b".tmp"), &mut new.pieces())
        };
        if !ok {
            return None;
        }
    }
    list.extend_from_slice(b"end\n");
    if !disk.write(&join(base, b".commit"), &mut core::iter::once(&list[..])) {
        return None;
    }
    finish(disk, base, parts).then_some(written)
}
