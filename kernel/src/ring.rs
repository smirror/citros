//! xHCI single-segment rings. Producers are synchronous: submit at most one
//! TD per ring and wait for its completion before reusing storage.
use crate::dma::Block;
use core::sync::atomic::{Ordering, fence};

#[derive(Clone, Copy, Debug)]
pub struct Trb {
    pub parameter: u64,
    pub status: u32,
    pub control: u32,
}

impl Trb {
    pub fn new(kind: u32, parameter: u64, status: u32, flags: u32) -> Self {
        Self {
            parameter,
            status,
            control: kind << 10 | flags,
        }
    }
    pub fn kind(self) -> u32 {
        (self.control >> 10) & 0x3f
    }
    pub fn code(self) -> u32 {
        self.status >> 24
    }
    pub fn slot(self) -> u32 {
        self.control >> 24
    }
}

pub struct Ring<const N: usize> {
    block: Block,
    pos: usize,
    cycle: u32,
}

impl<const N: usize> Ring<N> {
    pub fn new(block: Block) -> Self {
        assert!(N >= 16);
        Self {
            block,
            pos: 0,
            cycle: 1,
        }
    }
    pub fn base(&self) -> u64 {
        self.block.address()
    }
    pub fn current(&self) -> u64 {
        self.base() + self.pos as u64 * 16
    }
    fn advance(&mut self) {
        self.pos += 1;
        if self.pos == N {
            self.pos = 0;
            self.cycle ^= 1;
        }
    }
    fn publish(&mut self, trb: Trb) {
        let i = self.pos * 4;
        self.block.write(i, trb.parameter as u32);
        self.block.write(i + 1, (trb.parameter >> 32) as u32);
        self.block.write(i + 2, trb.status);
        fence(Ordering::Release);
        self.block.write(i + 3, trb.control | self.cycle);
        self.advance();
    }
    pub fn push(&mut self, trb: Trb) -> u64 {
        let addr = self.current();
        self.publish(trb);
        if self.pos == N - 1 {
            // Link TRB with Toggle Cycle. Nested TDs never run concurrently.
            self.publish(Trb::new(6, self.base(), 0, 1 << 1));
        }
        addr
    }
    pub fn pop_event(&mut self) -> Option<Trb> {
        let i = self.pos * 4;
        let control = self.block.read(i + 3);
        if control & 1 != self.cycle {
            return None;
        }
        fence(Ordering::Acquire);
        let trb = Trb {
            parameter: self.block.read(i) as u64 | (self.block.read(i + 1) as u64) << 32,
            status: self.block.read(i + 2),
            control,
        };
        self.advance();
        Some(trb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dma::Arena;
    #[test]
    fn link_and_event_cycles() {
        let mut data = [0u32; 128];
        // SAFETY: this storage is used exclusively for these rings.
        let mut arena = unsafe { Arena::new(data.as_mut_ptr(), 512) }.unwrap();
        let block = arena.allocate(256, 4, 4096).unwrap();
        let mut p = Ring::<16>::new(block);
        for _ in 0..15 {
            p.push(Trb::new(23, 0, 0, 0));
        }
        assert_eq!(block.read(63), 6 << 10 | 3);
        assert_eq!(p.current(), p.base());
        p.push(Trb::new(23, 0, 0, 0));
        assert_eq!(block.read(3) & 1, 0);
        block.clear();
        let mut e = Ring::<16>::new(block);
        assert!(e.pop_event().is_none());
        for i in 0..16 {
            block.write(i * 4 + 3, 1);
            assert!(e.pop_event().is_some());
        }
        assert!(e.pop_event().is_none());
        block.write(3, 0);
        assert!(e.pop_event().is_some());
    }
}
