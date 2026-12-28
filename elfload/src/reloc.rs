//! RELA, RELR and Android packed (APS2) relocations.
use crate::{Elf, Error, Report, bytes, u32le, u64le};
use alloc::{collections::BTreeMap, string::String, vec::Vec};

struct Rela {
    offset: u64,
    info: u64,
    addend: u64,
}

fn sleb(d: &[u8], pos: &mut usize) -> Result<u64, Error> {
    let (mut value, mut shift) = (0u64, 0u32);
    loop {
        let byte = *d.get(*pos).ok_or(Error::Truncated)?;
        *pos += 1;
        if shift >= 64 {
            return Err(Error::Malformed("sleb128"));
        }
        value |= u64::from(byte & 0x7f) << shift;
        shift += 7;
        if byte & 0x80 == 0 {
            if shift < 64 && byte & 0x40 != 0 {
                value |= !0u64 << shift;
            }
            return Ok(value);
        }
    }
}

fn unpack_aps2(d: &[u8], limit: u64, out: &mut Vec<Rela>) -> Result<(), Error> {
    const BY_INFO: u64 = 1;
    const BY_DELTA: u64 = 2;
    const BY_ADDEND: u64 = 4;
    const HAS_ADDEND: u64 = 8;

    if d.get(..4) != Some(b"APS2") {
        return Err(Error::Malformed("APS2 magic"));
    }
    let pos = &mut 4;
    let mut left = sleb(d, pos)?;
    let mut offset = sleb(d, pos)?;
    let mut addend = 0u64;
    if left > limit {
        return Err(Error::Malformed("APS2 count"));
    }
    while left > 0 {
        let count = sleb(d, pos)?;
        let flags = sleb(d, pos)?;
        if count == 0 || count > left {
            return Err(Error::Malformed("APS2 group"));
        }
        let delta = if flags & BY_DELTA != 0 { sleb(d, pos)? } else { 0 };
        let group_info = if flags & BY_INFO != 0 { sleb(d, pos)? } else { 0 };
        if flags & HAS_ADDEND == 0 {
            addend = 0;
        } else if flags & BY_ADDEND != 0 {
            addend = addend.wrapping_add(sleb(d, pos)?);
        }
        for _ in 0..count {
            let step = if flags & BY_DELTA != 0 { delta } else { sleb(d, pos)? };
            offset = offset.wrapping_add(step);
            let info = if flags & BY_INFO != 0 { group_info } else { sleb(d, pos)? };
            if flags & (HAS_ADDEND | BY_ADDEND) == HAS_ADDEND {
                addend = addend.wrapping_add(sleb(d, pos)?);
            }
            out.push(Rela { offset, info, addend });
        }
        left -= count;
    }
    Ok(())
}

impl<'a> Elf<'a> {
    fn table(&self, vaddr_tag: u64, size_tag: u64) -> Result<Option<&'a [u8]>, Error> {
        let (Some(vaddr), Some(size)) = (self.tag(vaddr_tag), self.tag(size_tag)) else {
            return Ok(None);
        };
        Ok(Some(bytes(self.data, self.offset_of(vaddr)?, size)?))
    }

    /// Relocates a loaded image for execution at address `base`.
    /// `resolve` gets an imported name and whether it is weak.
    pub fn relocate(
        &self,
        image: &mut [u8],
        base: u64,
        mut resolve: impl FnMut(&str, bool) -> Option<u64>,
    ) -> Result<Report, Error> {
        let bias = base.wrapping_sub(self.base_vaddr());
        let limit = self.image_size() as u64 / 8;
        let mut report = Report::default();

        let slot = |image: &mut [u8], vaddr: u64, value: Option<u64>| -> Result<(), Error> {
            let at = vaddr.wrapping_sub(self.base_vaddr()) as usize;
            let dst = at
                .checked_add(8)
                .and_then(|end| image.get_mut(at..end))
                .ok_or(Error::Malformed("relocation target"))?;
            // `None` means "add the load bias to what is already there" (RELR).
            let v = value.unwrap_or_else(|| {
                u64::from_le_bytes((&*dst).try_into().unwrap()).wrapping_add(bias)
            });
            dst.copy_from_slice(&v.to_le_bytes());
            Ok(())
        };

        // RELR, standard or old Android tag numbers.
        for (addr, size) in [(36, 35), (0x6fff_e000, 0x6fff_e001)] {
            let Some(table) = self.table(addr, size)? else { continue };
            let mut next = 0u64;
            for entry in table.chunks_exact(8) {
                let e = u64::from_le_bytes(entry.try_into().unwrap());
                if e & 1 == 0 {
                    slot(image, e, None)?;
                    report.applied += 1;
                    next = e.wrapping_add(8);
                } else {
                    for bit in 1..64 {
                        if e >> bit & 1 != 0 {
                            slot(image, next.wrapping_add((bit - 1) * 8), None)?;
                            report.applied += 1;
                        }
                    }
                    next = next.wrapping_add(63 * 8);
                }
            }
        }

        let mut relas = Vec::new();
        // DT_RELA and DT_JMPREL
        for (addr, size) in [(7, 8), (23, 2)] {
            for r in self.table(addr, size)?.unwrap_or_default().chunks_exact(24) {
                relas.push(Rela { offset: u64le(r, 0)?, info: u64le(r, 8)?, addend: u64le(r, 16)? });
            }
        }
        if let Some(packed) = self.table(0x6000_0011, 0x6000_0012)? {
            unpack_aps2(packed, limit, &mut relas)?;
        }

        // Symbol index -> address, so each import is resolved once.
        let mut cache: BTreeMap<u32, u64> = BTreeMap::new();
        for r in relas {
            let (kind, sym) = (r.info as u32, (r.info >> 32) as u32);
            let value = match kind {
                0 => continue,
                1027 => bias.wrapping_add(r.addend), // RELATIVE
                257 | 1025 | 1026 => {
                    // ABS64, GLOB_DAT, JUMP_SLOT
                    let s = match cache.get(&sym) {
                        Some(&v) => v,
                        None => {
                            let v = self.symbol(sym, bias, &mut resolve, &mut report.unresolved)?;
                            cache.insert(sym, v);
                            v
                        }
                    };
                    s.wrapping_add(r.addend)
                }
                _ => {
                    report.unsupported += 1;
                    continue;
                }
            };
            slot(image, r.offset, Some(value))?;
            report.applied += 1;
        }
        Ok(report)
    }

    fn symbol(
        &self,
        index: u32,
        bias: u64,
        resolve: &mut impl FnMut(&str, bool) -> Option<u64>,
        unresolved: &mut Vec<String>,
    ) -> Result<u64, Error> {
        if index == 0 {
            return Ok(0);
        }
        let symtab = self.offset_of(self.tag(6).ok_or(Error::Malformed("no DT_SYMTAB"))?)?;
        let at = symtab + u64::from(index) * 24;
        bytes(self.data, at, 24)?;
        let shndx = crate::u16le(self.data, at + 6)?;
        if shndx != 0 {
            return Ok(bias.wrapping_add(u64le(self.data, at + 8)?));
        }
        let name = self.string(u64::from(u32le(self.data, at)?))?;
        let weak = bytes(self.data, at + 4, 1)?[0] >> 4 == 2;
        if let Some(v) = resolve(name, weak) {
            return Ok(v);
        }
        if weak {
            return Ok(0);
        }
        unresolved.push(String::from(name));
        // Recognizable poison: a call faults with the symbol index in the address.
        Ok(0xDEAD_0000_0000_0000 | u64::from(index) << 4)
    }
}
