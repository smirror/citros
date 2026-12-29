//! Monotonic, permanently reserved coherent DMA storage. No Rust references
//! into buffers shared with the device; a Block is a bounded volatile view.
use core::ptr::{read_volatile, write_volatile};

#[derive(Clone, Copy)]
pub struct Block {
    ptr: *mut u32,
    words: usize,
}

impl Block {
    pub fn address(self) -> u64 {
        self.ptr.addr() as u64
    }

    pub fn read(self, word: usize) -> u32 {
        assert!(word < self.words);
        // SAFETY: checked index into the aligned, permanently mapped allocation.
        unsafe { read_volatile(self.ptr.add(word)) }
    }

    pub fn write(self, word: usize, value: u32) {
        assert!(word < self.words);
        // SAFETY: same as read; no references to DMA storage are held.
        unsafe { write_volatile(self.ptr.add(word), value) }
    }

    pub fn clear(self) {
        for i in 0..self.words {
            self.write(i, 0);
        }
    }
}

pub struct Arena {
    base: *mut u32,
    next: usize,
    end: usize,
}

fn align_up(n: usize, alignment: usize) -> Option<usize> {
    n.checked_add(alignment - 1).map(|v| v & !(alignment - 1))
}

impl Arena {
    /// # Safety
    /// `base` names a dedicated, word-aligned, contiguous region. It must remain
    /// mapped and reserved for all issued blocks and any outstanding DMA.
    pub unsafe fn new(base: *mut u32, bytes: usize) -> Option<Self> {
        if base.is_null() || !base.is_aligned() || bytes > isize::MAX as usize {
            return None;
        }
        Some(Self {
            base,
            next: base.addr(),
            end: base.addr().checked_add(bytes)?,
        })
    }

    /// Sizes are bytes. A failed allocation never advances the cursor.
    pub fn allocate(&mut self, bytes: usize, align: usize, boundary: usize) -> Option<Block> {
        if bytes == 0
            || !bytes.is_multiple_of(4)
            || !align.is_power_of_two()
            || !boundary.is_power_of_two()
            || bytes > boundary
        {
            return None;
        }
        let mut start = align_up(self.next, align.max(4))?;
        if start % boundary > boundary - bytes {
            start = align_up(start, boundary)?;
        }
        let end = start.checked_add(bytes)?;
        if end > self.end {
            return None;
        }
        let block = Block {
            ptr: self.base.with_addr(start),
            words: bytes / 4,
        };
        block.clear();
        self.next = end;
        Some(block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn zero_aligned_non_overlapping_and_bounded() {
        #[repr(align(256))]
        struct Page([u32; 64]);
        let mut storage = Page([u32::MAX; 64]);
        // SAFETY: this test is the sole user and storage outlives the arena.
        let mut a = unsafe { Arena::new(storage.0.as_mut_ptr(), 256) }.unwrap();
        let first = a.allocate(48, 16, 64).unwrap();
        first.write(11, 42);
        assert!(a.allocate(68, 16, 64).is_none());
        assert!(a.allocate(4, 3, 64).is_none());
        let second = a.allocate(32, 16, 64).unwrap();
        assert_eq!(second.address(), first.address() + 64);
        assert!((0..8).all(|i| second.read(i) == 0));
        assert_eq!(first.read(11), 42);
        assert!(a.allocate(128, 128, 128).is_some());
        assert!(a.allocate(4, 4, 64).is_none());
        assert_eq!(align_up(usize::MAX, 64), None);
    }
}
