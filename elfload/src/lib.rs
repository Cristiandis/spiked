//! Minimal loader for AArch64 Android shared objects.
//! Platform independent: the caller owns the memory and the page permissions.
#![no_std]
extern crate alloc;

mod reloc;

use alloc::{string::String, vec::Vec};

pub const PAGE: u64 = 0x1000;
pub const PF_X: u32 = 1;
pub const PF_W: u32 = 2;
pub const PF_R: u32 = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Truncated,
    NotAarch64SharedObject,
    Malformed(&'static str),
    WritableAndExecutable(u64),
}

#[derive(Clone, Copy, Debug)]
pub struct Segment {
    pub vaddr: u64,
    pub offset: u64,
    pub filesz: u64,
    pub memsz: u64,
    pub flags: u32,
}

/// A page run with uniform permissions. `flags == 0` marks a gap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub start: u64,
    pub len: u64,
    pub flags: u32,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Scan {
    /// Direct `svc` instructions: Linux syscalls that Horizon would misread.
    pub svc: usize,
    /// Reads and writes of TPIDR_EL0, where Bionic keeps its TLS.
    pub tpidr: usize,
}

#[derive(Debug, Default)]
pub struct Report {
    pub applied: usize,
    /// Undefined symbols the resolver could not provide (each listed once).
    pub unresolved: Vec<String>,
    /// TLS and IFUNC relocations, not implemented yet.
    pub unsupported: usize,
}

pub struct Elf<'a> {
    pub(crate) data: &'a [u8],
    pub segments: Vec<Segment>,
    pub(crate) dynamic: Vec<(u64, u64)>,
    pub has_tls: bool,
    base_vaddr: u64,
    image_size: u64,
}

pub(crate) fn bytes(d: &[u8], off: u64, len: u64) -> Result<&[u8], Error> {
    let end = off.checked_add(len).ok_or(Error::Truncated)?;
    if end > d.len() as u64 {
        return Err(Error::Truncated);
    }
    Ok(&d[off as usize..end as usize])
}

pub(crate) fn u16le(d: &[u8], off: u64) -> Result<u16, Error> {
    Ok(u16::from_le_bytes(bytes(d, off, 2)?.try_into().unwrap()))
}

pub(crate) fn u32le(d: &[u8], off: u64) -> Result<u32, Error> {
    Ok(u32::from_le_bytes(bytes(d, off, 4)?.try_into().unwrap()))
}

pub(crate) fn u64le(d: &[u8], off: u64) -> Result<u64, Error> {
    Ok(u64::from_le_bytes(bytes(d, off, 8)?.try_into().unwrap()))
}

impl<'a> Elf<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, Error> {
        // ELF64, little endian, ET_DYN, EM_AARCH64
        if bytes(data, 0, 6)? != b"\x7fELF\x02\x01" || u16le(data, 16)? != 3 || u16le(data, 18)? != 183
        {
            return Err(Error::NotAarch64SharedObject);
        }
        let phoff = u64le(data, 32)?;
        let phentsize = u16le(data, 54)? as u64;
        let phnum = u16le(data, 56)? as u64;

        let mut segments = Vec::new();
        let mut dynamic_at = None;
        let mut has_tls = false;
        for i in 0..phnum {
            let p = phoff
                .checked_add(i * phentsize)
                .ok_or(Error::Truncated)?;
            bytes(data, p, 56)?;
            let kind = u32le(data, p)?;
            let seg = Segment {
                flags: u32le(data, p + 4)?,
                offset: u64le(data, p + 8)?,
                vaddr: u64le(data, p + 16)?,
                filesz: u64le(data, p + 32)?,
                memsz: u64le(data, p + 40)?,
            };
            match kind {
                1 => {
                    bytes(data, seg.offset, seg.filesz)?;
                    if seg.filesz > seg.memsz || seg.vaddr.checked_add(seg.memsz).is_none() {
                        return Err(Error::Malformed("segment size"));
                    }
                    segments.push(seg);
                }
                2 => dynamic_at = Some((seg.offset, seg.filesz)),
                7 => has_tls = true,
                _ => {}
            }
        }

        let lo = segments.iter().map(|s| s.vaddr).min();
        let hi = segments.iter().map(|s| s.vaddr + s.memsz).max();
        let (Some(lo), Some(hi)) = (lo, hi) else {
            return Err(Error::Malformed("no PT_LOAD"));
        };
        let base_vaddr = lo & !(PAGE - 1);
        let image_size = hi
            .checked_next_multiple_of(PAGE)
            .ok_or(Error::Malformed("image size"))?
            - base_vaddr;
        if image_size > 1 << 31 {
            return Err(Error::Malformed("image larger than 2 GiB"));
        }

        let mut dynamic = Vec::new();
        if let Some((off, size)) = dynamic_at {
            for i in 0..size / 16 {
                let tag = u64le(data, off + i * 16)?;
                if tag == 0 {
                    break;
                }
                dynamic.push((tag, u64le(data, off + i * 16 + 8)?));
            }
        }

        Ok(Self { data, segments, dynamic, has_tls, base_vaddr, image_size })
    }

    pub fn image_size(&self) -> usize {
        self.image_size as usize
    }

    pub(crate) fn base_vaddr(&self) -> u64 {
        self.base_vaddr
    }

    pub(crate) fn tag(&self, tag: u64) -> Option<u64> {
        self.dynamic.iter().find(|d| d.0 == tag).map(|d| d.1)
    }

    /// File offset backing a virtual address.
    pub(crate) fn offset_of(&self, vaddr: u64) -> Result<u64, Error> {
        self.segments
            .iter()
            .find(|s| vaddr >= s.vaddr && vaddr - s.vaddr < s.filesz)
            .map(|s| s.offset + (vaddr - s.vaddr))
            .ok_or(Error::Malformed("address outside file"))
    }

    pub(crate) fn string(&self, off: u64) -> Result<&'a str, Error> {
        let strtab = self.offset_of(self.tag(5).ok_or(Error::Malformed("no DT_STRTAB"))?)?;
        let tail = self
            .data
            .get((strtab.saturating_add(off)) as usize..)
            .ok_or(Error::Truncated)?;
        let end = tail.iter().position(|&b| b == 0).ok_or(Error::Truncated)?;
        core::str::from_utf8(&tail[..end]).map_err(|_| Error::Malformed("string"))
    }

    /// Names of the DT_NEEDED libraries.
    pub fn needed(&self) -> Result<Vec<&'a str>, Error> {
        self.dynamic
            .iter()
            .filter(|d| d.0 == 1)
            .map(|d| self.string(d.1))
            .collect()
    }

    /// Copies the loadable segments into `image`, which must be
    /// `image_size()` bytes long.
    pub fn load(&self, image: &mut [u8]) -> Result<(), Error> {
        if image.len() != self.image_size() {
            return Err(Error::Malformed("wrong image buffer size"));
        }
        image.fill(0);
        for s in &self.segments {
            let dst = (s.vaddr - self.base_vaddr) as usize;
            image[dst..dst + s.filesz as usize]
                .copy_from_slice(bytes(self.data, s.offset, s.filesz)?);
        }
        Ok(())
    }

    /// Page permissions covering the whole image, gaps included.
    pub fn regions(&self) -> Result<Vec<Region>, Error> {
        let mut pages = alloc::vec![0u32; (self.image_size / PAGE) as usize];
        for s in self.segments.iter().filter(|s| s.memsz != 0) {
            let first = (s.vaddr - self.base_vaddr) / PAGE;
            let last = (s.vaddr + s.memsz - 1 - self.base_vaddr) / PAGE;
            for p in first..=last {
                pages[p as usize] |= s.flags & (PF_R | PF_W | PF_X);
            }
        }
        let mut out: Vec<Region> = Vec::new();
        for (i, &flags) in pages.iter().enumerate() {
            let start = i as u64 * PAGE;
            if flags & (PF_W | PF_X) == PF_W | PF_X {
                return Err(Error::WritableAndExecutable(start));
            }
            match out.last_mut() {
                Some(r) if r.flags == flags => r.len += PAGE,
                _ => out.push(Region { start, len: PAGE, flags }),
            }
        }
        Ok(out)
    }

    /// Counts instructions in executable segments that need emulation.
    /// Data embedded in code can produce a few false positives.
    pub fn scan(&self) -> Result<Scan, Error> {
        let mut scan = Scan::default();
        for s in self.segments.iter().filter(|s| s.flags & PF_X != 0) {
            for word in bytes(self.data, s.offset, s.filesz)?.chunks_exact(4) {
                let w = u32::from_le_bytes(word.try_into().unwrap());
                if w & 0xFFE0_001F == 0xD400_0001 {
                    scan.svc += 1;
                }
                if matches!(w & 0xFFFF_FFE0, 0xD53B_D040 | 0xD51B_D040) {
                    scan.tpidr += 1;
                }
            }
        }
        Ok(scan)
    }
}

impl Elf<'_> {
    /// Number of dynamic symbols, taken from whichever hash table exists.
    fn symbol_count(&self) -> Result<u64, Error> {
        if let Some(at) = self.tag(4) {
            return Ok(u64::from(u32le(self.data, self.offset_of(at)? + 4)?));
        }
        let at = self.offset_of(self.tag(0x6fff_fef5).ok_or(Error::Malformed("no hash table"))?)?;
        let buckets = u64::from(u32le(self.data, at)?);
        let first = u64::from(u32le(self.data, at + 4)?);
        let bloom = u64::from(u32le(self.data, at + 8)?);
        let table = at + 16 + bloom * 8;
        let mut last = 0;
        for i in 0..buckets {
            last = last.max(u64::from(u32le(self.data, table + i * 4)?));
        }
        if last < first {
            return Ok(first);
        }
        // Walk the last chain to its end marker.
        while u32le(self.data, table + buckets * 4 + (last - first) * 4)? & 1 == 0 {
            last += 1;
        }
        Ok(last + 1)
    }

    /// Offset within the image of a symbol the library defines.
    pub fn export(&self, name: &str) -> Result<Option<u64>, Error> {
        let symtab = self.offset_of(self.tag(6).ok_or(Error::Malformed("no DT_SYMTAB"))?)?;
        for i in 1..self.symbol_count()? {
            let at = symtab + i * 24;
            if u16le(self.data, at + 6)? != 0
                && self.string(u64::from(u32le(self.data, at)?))? == name
            {
                return Ok(Some(u64le(self.data, at + 8)?.wrapping_sub(self.base_vaddr)));
            }
        }
        Ok(None)
    }

    /// Image offsets of `DT_INIT` and of the `DT_INIT_ARRAY` table, with its
    /// entry count. The table holds relocated function addresses.
    pub fn initializers(&self) -> (Option<u64>, u64, u64) {
        let rel = |v: u64| v.wrapping_sub(self.base_vaddr);
        let array = self.tag(25).map_or(0, rel);
        let count = if array == 0 { 0 } else { self.tag(27).unwrap_or(0) / 8 };
        (self.tag(12).map(rel), array, count)
    }
}

/// Rewrites `mrs xN, cntvct_el0` to read `cntpct_el0`. Returns the count.
pub fn use_physical_counter(code: &mut [u8]) -> usize {
    let mut changed = 0;
    for word in code.chunks_exact_mut(4) {
        let w = u32::from_le_bytes((&*word).try_into().unwrap());
        if w & 0xFFFF_FFE0 == 0xD53B_E040 {
            word.copy_from_slice(&(0xD53B_E020 | (w & 31)).to_le_bytes());
            changed += 1;
        }
    }
    changed
}

impl<'a> Elf<'a> {
    /// The raw program header table and its entry count.
    pub fn program_headers(&self) -> Result<(&'a [u8], u16), Error> {
        let count = u16le(self.data, 56)?;
        let size = u64::from(count) * u64::from(u16le(self.data, 54)?);
        Ok((bytes(self.data, u64le(self.data, 32)?, size)?, count))
    }

    /// Every symbol the library defines, with its offset within the image.
    pub fn exports(&self) -> Result<Vec<(&'a str, u64)>, Error> {
        let symtab = self.offset_of(self.tag(6).ok_or(Error::Malformed("no DT_SYMTAB"))?)?;
        let mut out = Vec::new();
        for i in 1..self.symbol_count()? {
            let at = symtab + i * 24;
            if u16le(self.data, at + 6)? != 0 {
                let name = self.string(u64::from(u32le(self.data, at)?))?;
                out.push((name, u64le(self.data, at + 8)?.wrapping_sub(self.base_vaddr)));
            }
        }
        Ok(out)
    }
}
