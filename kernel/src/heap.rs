//! First-fit heap with one bit per 16 bytes. A static Heap keeps all metadata
//! in BSS. Interrupt handlers must not re-enter the heap while the lock is held.
use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::hint::spin_loop;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, Ordering};

const BLOCK: usize = 16;
const CAPACITY: usize = 64 * 4096;

struct State {
    base: *mut u8,
    blocks: usize,
    bitmap: [u8; CAPACITY / BLOCK / 8],
}

impl State {
    fn mark(&mut self, first: usize, count: usize, occupied: bool) {
        for i in first..first + count {
            let mask = 1 << (i % 8);
            let byte = &mut self.bitmap[i / 8];
            if occupied {
                *byte |= mask;
            } else {
                *byte &= !mask;
            }
        }
    }

    fn allocate(&mut self, layout: Layout) -> *mut u8 {
        let count = layout.size().div_ceil(BLOCK);
        if count == 0 || count > self.blocks {
            return null_mut();
        }
        let mut run = 0;
        for i in 0..self.blocks {
            if self.bitmap[i / 8] & (1 << (i % 8)) != 0 {
                run = 0;
                continue;
            }
            // Only the first block of a free run needs to be aligned.
            if run == 0 && !(self.base.addr() + i * BLOCK).is_multiple_of(layout.align()) {
                continue;
            }
            run += 1;
            if run == count {
                let first = i + 1 - count;
                self.mark(first, count, true);
                return self.base.wrapping_add(first * BLOCK);
            }
        }
        null_mut()
    }
}

pub struct Heap {
    locked: AtomicBool,
    state: UnsafeCell<State>,
}

// SAFETY: the spin lock serializes all access to state, and the backing
// memory is dedicated to the heap, independent of the initializing thread.
unsafe impl Sync for Heap {}

impl Default for Heap {
    fn default() -> Self {
        Self::new()
    }
}

impl Heap {
    pub const fn new() -> Self {
        Self {
            locked: AtomicBool::new(false),
            state: UnsafeCell::new(State {
                base: null_mut(),
                blocks: 0,
                bitmap: [0; CAPACITY / BLOCK / 8],
            }),
        }
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        while self.locked.swap(true, Ordering::Acquire) {
            spin_loop();
        }
        // SAFETY: only this lock holder can access the state.
        let result = f(unsafe { &mut *self.state.get() });
        self.locked.store(false, Ordering::Release);
        result
    }

    /// Initialize once with up to 256 KiB. Only whole aligned blocks are used.
    ///
    /// # Safety
    /// `start` must grant exclusive read/write access to `bytes` contiguous
    /// bytes that remain mapped and reserved for the lifetime of the heap
    /// and all allocations made from it.
    pub unsafe fn init(&self, start: *mut u8, bytes: usize) -> Result<(), &'static str> {
        if start.is_null() || bytes > CAPACITY || start.addr().checked_add(bytes).is_none() {
            return Err("invalid heap region");
        }
        let skip = start.align_offset(BLOCK);
        let blocks = bytes.saturating_sub(skip) / BLOCK;
        if blocks == 0 {
            return Err("heap region too small");
        }
        self.with_state(|state| {
            if state.blocks != 0 {
                return Err("heap already initialized");
            }
            state.base = start.wrapping_add(skip);
            state.blocks = blocks;
            Ok(())
        })
    }

    /// Live bytes, including rounding to whole blocks.
    pub fn used(&self) -> usize {
        self.with_state(|state| {
            state
                .bitmap
                .iter()
                .map(|b| b.count_ones() as usize)
                .sum::<usize>()
                * BLOCK
        })
    }
}

// SAFETY: allocation reserves disjoint aligned runs under the lock. The
// original layout determines exactly which blocks to release, without headers.
unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        self.with_state(|state| state.allocate(layout))
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        self.with_state(|state| {
            // GlobalAlloc requires a live pointer and its original layout.
            let first = (ptr.addr() - state.base.addr()) / BLOCK;
            state.mark(first, layout.size().div_ceil(BLOCK), false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(4096))]
    struct Storage([u8; CAPACITY]);

    #[test]
    fn pre_init_and_single_initialization() {
        let mut storage = Storage([0; CAPACITY]);
        let mut other = [0u8; 64];
        let heap = Heap::new();
        // SAFETY: nonzero layout and dedicated buffers outliving the heap.
        unsafe {
            assert!(heap.alloc(Layout::new::<u64>()).is_null());
            assert!(heap.init(other.as_mut_ptr(), 1).is_err());
            assert_eq!(heap.used(), 0);
            heap.init(storage.0.as_mut_ptr(), CAPACITY).unwrap();
            assert!(heap.init(other.as_mut_ptr(), 64).is_err());
        }
    }

    #[test]
    fn mixed_alignments_and_gap_reuse() {
        let mut storage = Storage([0; CAPACITY]);
        let heap = Heap::new();
        let base = storage.0.as_mut_ptr();
        let small = Layout::from_size_align(17, 1).unwrap();
        let page = Layout::from_size_align(4097, 4096).unwrap();
        let medium = Layout::from_size_align(128, 64).unwrap();
        // SAFETY: storage is exclusive and each pointer is freed once with its layout.
        unsafe {
            heap.init(base.add(BLOCK), CAPACITY - BLOCK).unwrap();
            let a = heap.alloc(small);
            let b = heap.alloc(page);
            let c = heap.alloc(medium);
            assert_eq!(a, base.add(BLOCK));
            assert_eq!(b, base.add(4096));
            assert_eq!(c, base.add(64));
            assert!(a.addr() + small.size() <= c.addr());
            assert!(c.addr() + medium.size() <= b.addr());
            assert_eq!(heap.used(), 32 + 4112 + 128);
            heap.dealloc(b, page);
            heap.dealloc(a, small);
            heap.dealloc(c, medium);
            assert_eq!(heap.used(), 0);
        }
    }

    #[test]
    fn exhaustion_failure_and_reclamation() {
        let mut storage = Storage([0; CAPACITY]);
        let heap = Heap::new();
        let base = storage.0.as_mut_ptr();
        let all = Layout::from_size_align(CAPACITY, 4096).unwrap();
        let one = Layout::new::<u8>();
        // SAFETY: storage is exclusive and each pointer is freed once with its layout.
        unsafe {
            heap.init(base, CAPACITY).unwrap();
            let a = heap.alloc(one);
            let b = heap.alloc(one);
            assert_eq!(a, base);
            assert_eq!(b, base.add(BLOCK));
            heap.dealloc(a, one);
            assert!(heap.alloc(all).is_null());
            assert_eq!(heap.used(), BLOCK);
            let reused = heap.alloc(one);
            assert_eq!(reused, a);
            heap.dealloc(reused, one);
            heap.dealloc(b, one);
            let full = heap.alloc(all);
            assert_eq!(full, base);
            assert!(heap.alloc(one).is_null());
            assert_eq!(heap.used(), CAPACITY);
            heap.dealloc(full, all);
            assert_eq!(heap.used(), 0);
        }
    }
}
