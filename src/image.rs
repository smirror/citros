use alloc::vec::Vec;
use core::mem::MaybeUninit;
use elf::{ElfBytes, ParseError, abi, endian::LittleEndian, file::Class};

#[cfg(test)]
mod tests;

const PAGE: usize = 4096;
const BASE: u64 = 0x100000; // kernel/kernel.ld, identity mapped

#[derive(Debug, PartialEq, Eq)]
pub enum ImageError {
    Truncated,
    InvalidElf,
    Unsupported,
    FileLargerThanMemory,
    InvalidLayout,
    Overflow,
    InvalidEntry,
}

impl From<ParseError> for ImageError {
    fn from(error: ParseError) -> Self {
        match error {
            ParseError::SliceReadError(_) => Self::Truncated,
            ParseError::IntegerOverflow => Self::Overflow,
            _ => Self::InvalidElf,
        }
    }
}

struct Segment<'a> {
    offset: usize,
    bytes: &'a [u8],
}

/// A validated placement plan. Never allocate physical pages while parsing.
pub struct KernelImage<'a> {
    segments: Vec<Segment<'a>>,
    size: usize,
    entry: u64,
}

impl<'a> KernelImage<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, ImageError> {
        use ImageError::*;
        if data.len() < 64 {
            return Err(Truncated);
        }
        let file = ElfBytes::<LittleEndian>::minimal_parse(data)?;
        let h = &file.ehdr;
        if h.class != Class::ELF64
            || h.e_machine != abi::EM_X86_64
            || h.e_type != abi::ET_EXEC
            || h.version != u32::from(abi::EV_CURRENT)
            || h.osabi != abi::ELFOSABI_SYSV
        {
            return Err(Unsupported);
        }
        if h.e_ehsize != 64
            || h.e_phentsize != 56
            || h.e_phoff < 64
            || h.e_phnum == 0
            || h.e_phnum == u16::MAX
            || (h.e_shoff == 0) != (h.e_shnum == 0)
        {
            return Err(InvalidElf);
        }
        let headers = file.segments().ok_or(InvalidElf)?;
        let mut segments = Vec::new();
        let mut end = BASE;
        let mut executable = false;
        for i in 0..usize::from(h.e_phnum) {
            let p = headers.get(i)?;
            match p.p_type {
                abi::PT_NULL => continue,
                abi::PT_GNU_STACK if p.p_filesz == 0 => continue,
                // LLD describes part of a preceding PT_LOAD a second time to
                // request read-only protection. It is not a second allocation.
                abi::PT_GNU_RELRO => {
                    file.segment_data(&p)?;
                    if p.p_filesz > p.p_memsz
                        || p.p_vaddr < BASE
                        || p.p_vaddr.checked_add(p.p_memsz).ok_or(Overflow)? > end
                    {
                        return Err(InvalidLayout);
                    }
                    continue;
                }
                abi::PT_LOAD => (),
                _ => return Err(Unsupported), // no interpreter or dynamic linker
            }
            if p.p_filesz > p.p_memsz {
                return Err(FileLargerThanMemory);
            }
            let bytes = file.segment_data(&p)?;
            // PT_LOAD must be ordered, non-overlapping and identity mapped.
            if p.p_vaddr != p.p_paddr
                || p.p_vaddr < end
                || p.p_memsz == 0
                || (segments.is_empty() && p.p_vaddr != BASE)
                // PT_LOAD requires congruent offsets within a page even when
                // p_align is 0 or 1 (no additional alignment constraint).
                || p.p_offset % PAGE as u64 != p.p_vaddr % PAGE as u64
                || (p.p_align > 1
                    && (!p.p_align.is_power_of_two()
                        || p.p_offset % p.p_align != p.p_vaddr % p.p_align))
            {
                return Err(InvalidLayout);
            }
            end = p.p_vaddr.checked_add(p.p_memsz).ok_or(Overflow)?;
            // The entry must be in file-backed instructions, never in BSS.
            if p.p_flags & abi::PF_X != 0
                && h.e_entry >= p.p_vaddr
                && h.e_entry - p.p_vaddr < p.p_filesz
            {
                executable = true;
            }
            segments.push(Segment {
                offset: usize::try_from(p.p_vaddr - BASE).map_err(|_| Overflow)?,
                bytes,
            });
        }
        if !executable || h.e_entry != BASE {
            return Err(InvalidEntry);
        }
        let end = end.checked_next_multiple_of(PAGE as u64).ok_or(Overflow)?;
        let size = usize::try_from(end - BASE).map_err(|_| Overflow)?;
        if size > isize::MAX as usize {
            return Err(Overflow);
        }
        Ok(Self {
            segments,
            size,
            entry: h.e_entry,
        })
    }

    pub fn base(&self) -> u64 {
        BASE
    }
    pub fn entry(&self) -> u64 {
        self.entry
    }
    pub fn pages(&self) -> usize {
        self.size / PAGE
    }
    pub fn size(&self) -> usize {
        self.size
    }

    /// Initialize every allocated byte, including BSS and inter-segment padding.
    pub fn load(&self, destination: &mut [MaybeUninit<u8>]) {
        assert_eq!(destination.len(), self.size);
        destination.fill(MaybeUninit::new(0));
        for segment in &self.segments {
            destination[segment.offset..segment.offset + segment.bytes.len()]
                .write_copy_of_slice(segment.bytes);
        }
    }
}
