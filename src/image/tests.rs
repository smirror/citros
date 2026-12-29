use super::{ImageError, KernelImage};
use alloc::{vec, vec::Vec};
use core::mem::MaybeUninit;

const BASE: u64 = 0x100000;
const PH: usize = 64;
const SECOND: usize = PH + 56;

fn put(data: &mut [u8], pos: usize, value: u64) {
    data[pos..pos + 8].copy_from_slice(&value.to_le_bytes());
}

fn fixture() -> Vec<u8> {
    let mut data = vec![0; 0x2002];
    data[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    data[16..21].copy_from_slice(&[2, 0, 62, 0, 1]);
    put(&mut data, 24, BASE);
    put(&mut data, 32, PH as u64);
    data[52..58].copy_from_slice(&[64, 0, 56, 0, 2, 0]);
    for (ph, offset, flags) in [(PH, 0x1000, 5), (SECOND, 0x2000, 6)] {
        data[ph] = 1;
        data[ph + 4] = flags;
        put(&mut data, ph + 8, offset);
        put(&mut data, ph + 16, BASE + offset - 0x1000);
        put(&mut data, ph + 24, BASE + offset - 0x1000);
        put(&mut data, ph + 32, 2);
        put(&mut data, ph + 40, 12);
        put(&mut data, ph + 48, 4096);
    }
    data[0x1000..0x1002].copy_from_slice(&[0xfa, 0xf4]);
    data[0x2000..].copy_from_slice(&[3, 4]);
    data
}

#[test]
fn copies_both_segments_and_zeroes_bss_and_padding() {
    let data = fixture();
    let plan = KernelImage::parse(&data).unwrap();
    assert_eq!((plan.pages(), plan.entry()), (2, BASE));
    let mut memory = vec![MaybeUninit::new(0xcc); plan.size()];
    plan.load(&mut memory);
    // SAFETY: all bytes were initialized even before load().
    let bytes = unsafe { memory.assume_init_ref() };
    let mut expected = vec![0; 8192];
    expected[..2].copy_from_slice(&[0xfa, 0xf4]);
    expected[4096..4098].copy_from_slice(&[3, 4]);
    assert_eq!(bytes, expected);
}

#[test]
fn load_page_offsets_must_match_even_when_alignment_is_relaxed() {
    for align in [0, 1, 2, 256] {
        let mut data = fixture();
        put(&mut data, SECOND + 48, align);
        assert!(KernelImage::parse(&data).is_ok());
        // Keep the offset in bounds and congruent modulo p_align, but move it
        // off the page boundary. Even a later segment must fail before load().
        put(&mut data, SECOND + 8, 0x1f00);
        assert_eq!(
            KernelImage::parse(&data).err(),
            Some(ImageError::InvalidLayout),
            "p_align={align}"
        );
    }
}

#[test]
fn relro_is_metadata_not_a_third_load() {
    let mut data = fixture();
    let relro = SECOND + 56;
    data[56] = 3;
    data.copy_within(SECOND..relro, relro);
    data[relro..relro + 4].copy_from_slice(&elf::abi::PT_GNU_RELRO.to_le_bytes());
    assert_eq!(KernelImage::parse(&data).unwrap().pages(), 2);
    put(&mut data, relro + 40, 4096);
    assert_eq!(
        KernelImage::parse(&data).err(),
        Some(ImageError::InvalidLayout)
    );
}

#[test]
fn rejects_any_truncation_including_the_second_segment() {
    let data = fixture();
    for n in [0, 63, PH + 1, SECOND + 55, 0x1001, 0x2001] {
        assert_eq!(
            KernelImage::parse(&data[..n]).err(),
            Some(ImageError::Truncated)
        );
    }
}

#[test]
fn rejects_invalid_headers_ranges_and_entry_before_placement() {
    use ImageError::*;
    for (pos, value, error) in [
        (32, u64::MAX, Overflow),
        (SECOND + 32, 13, FileLargerThanMemory),
        (SECOND + 40, u64::MAX, Overflow),
        (SECOND + 8, u64::MAX, Overflow),
        (SECOND + 48, 3, InvalidLayout),
        (PH + 40, 4097, InvalidLayout),
        (PH + 24, BASE + 1, InvalidLayout),
        (24, BASE + 2, InvalidEntry),
        (24, BASE + 4096, InvalidEntry),
    ] {
        let mut data = fixture();
        put(&mut data, pos, value);
        assert_eq!(KernelImage::parse(&data).err(), Some(error), "offset {pos}");
    }
    for (pos, value) in [
        (0, 0),
        (4, 1),
        (5, 2),
        (16, 3),
        (18, 183),
        (PH, 2),
        (PH + 4, 4),
    ] {
        let mut data = fixture();
        data[pos] = value;
        assert!(KernelImage::parse(&data).is_err(), "offset {pos}");
    }
}
