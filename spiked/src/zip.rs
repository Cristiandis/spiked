//! Streaming ZIP reader for the APKs. Pure, so it can be tested on a PC.
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};
use nxrs::alloc::{format, string::String, vec, vec::Vec};

pub trait Source {
    fn len(&mut self) -> Result<u64, String>;
    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), String>;
}

pub struct Entry {
    pub name: String,
    pub size: u64,
    method: u16,
    packed: u64,
    header: u64,
}

const CHUNK: usize = 256 * 1024;

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}

fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]])
}

fn bad() -> String {
    String::from("damaged APK")
}

pub fn entries(src: &mut impl Source) -> Result<Vec<Entry>, String> {
    let len = src.len()?;
    let mut tail = vec![0; len.min(0x10000 + 22) as usize];
    src.read_exact_at(len - tail.len() as u64, &mut tail)?;
    let end = (0..tail.len().saturating_sub(21))
        .rev()
        .find(|&at| u32_at(&tail, at) == 0x0605_4b50)
        .ok_or_else(bad)?;
    let count = u16_at(&tail, end + 10);
    let size = u64::from(u32_at(&tail, end + 12));
    let start = u64::from(u32_at(&tail, end + 16));
    if size > 16 << 20 || start + size > len {
        return Err(bad());
    }
    let mut directory = vec![0; size as usize];
    src.read_exact_at(start, &mut directory)?;
    let mut entries = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        let fixed = directory.get(at..at + 46).ok_or_else(bad)?;
        if u32_at(fixed, 0) != 0x0201_4b50 {
            return Err(bad());
        }
        let name_len = usize::from(u16_at(fixed, 28));
        let skip = usize::from(u16_at(fixed, 30)) + usize::from(u16_at(fixed, 32));
        let name = directory.get(at + 46..at + 46 + name_len).ok_or_else(bad)?;
        entries.push(Entry {
            name: String::from_utf8_lossy(name).into_owned(),
            method: u16_at(fixed, 10),
            packed: u64::from(u32_at(fixed, 20)),
            size: u64::from(u32_at(fixed, 24)),
            header: u64::from(u32_at(fixed, 42)),
        });
        at += 46 + name_len + skip;
    }
    Ok(entries)
}

pub fn extract(
    src: &mut impl Source,
    entry: &Entry,
    mut sink: impl FnMut(&[u8]) -> Result<(), String>,
) -> Result<(), String> {
    let mut local = [0u8; 30];
    src.read_exact_at(entry.header, &mut local)?;
    if u32_at(&local, 0) != 0x0403_4b50 {
        return Err(bad());
    }
    let mut at = entry.header + 30 + u64::from(u16_at(&local, 26)) + u64::from(u16_at(&local, 28));
    let mut left = entry.packed;
    let mut written = 0u64;
    let mut input = vec![0; CHUNK];
    match entry.method {
        0 => {
            while left > 0 {
                let n = left.min(CHUNK as u64) as usize;
                src.read_exact_at(at, &mut input[..n])?;
                sink(&input[..n])?;
                at += n as u64;
                left -= n as u64;
                written += n as u64;
            }
        }
        8 => {
            let mut state = InflateState::new_boxed(DataFormat::Raw);
            let mut output = vec![0; CHUNK];
            let (mut from, mut to) = (0, 0);
            loop {
                if from == to && left > 0 {
                    to = left.min(CHUNK as u64) as usize;
                    src.read_exact_at(at, &mut input[..to])?;
                    from = 0;
                    at += to as u64;
                    left -= to as u64;
                }
                let step = inflate(&mut state, &input[from..to], &mut output, MZFlush::None);
                from += step.bytes_consumed;
                written += step.bytes_written as u64;
                if written > entry.size {
                    return Err(bad());
                }
                sink(&output[..step.bytes_written])?;
                match step.status {
                    Ok(MZStatus::StreamEnd) => break,
                    Ok(_) | Err(MZError::Buf) => {
                        if step.bytes_consumed == 0 && step.bytes_written == 0 && left == 0 {
                            return Err(bad());
                        }
                    }
                    Err(_) => return Err(bad()),
                }
            }
        }
        other => return Err(format!("unsupported ZIP method {other}")),
    }
    if written != entry.size {
        return Err(bad());
    }
    Ok(())
}

/// Where an APK entry goes under the spiked folder, the same layout the old PC helper made.
pub fn targets(name: &str) -> Vec<String> {
    if name.ends_with('/') || name.contains('\\') || name.split('/').any(|p| p.is_empty() || p == "." || p == "..") {
        return Vec::new();
    }
    if name == "lib/arm64-v8a/libroblox.so" {
        vec![String::from("libroblox.so")]
    } else if let Some(rest) = name.strip_prefix("assets/ssl/") {
        vec![format!("exe/ssl/{rest}")]
    } else if let Some(rest) = name.strip_prefix("assets/android/") {
        vec![format!("android/{rest}"), format!("assets/android/{rest}")]
    } else if name.starts_with("assets/") {
        vec![String::from(name)]
    } else {
        Vec::new()
    }
}
