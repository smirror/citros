//! Fixed-size queue of interrupt sequence numbers, not mouse deltas.
//! On overflow, keep existing wakeups and count the merged notification.
//! Each consumer drains the hardware event ring, which owns the actual reports.
pub struct Notifications<const N: usize> {
    slots: [u64; N],
    head: usize,
    len: usize,
    sequence: u64,
    merged: u64,
}

impl<const N: usize> Notifications<N> {
    pub const fn empty() -> Self {
        assert!(N != 0);
        Self {
            slots: [0; N],
            head: 0,
            len: 0,
            sequence: 0,
            merged: 0,
        }
    }
    pub fn notify(&mut self) {
        self.sequence = self.sequence.wrapping_add(1);
        if self.len == N {
            self.merged = self.merged.saturating_add(1);
        } else {
            self.slots[(self.head + self.len) % N] = self.sequence;
            self.len += 1;
        }
    }
    pub fn take(&mut self) -> Option<(u64, u64)> {
        if self.len == 0 {
            return None;
        }
        let n = self.slots[self.head];
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some((n, self.merged))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_fifo_retains_wakeup_and_counts_merges() {
        let mut q = Notifications::<2>::empty();
        assert_eq!(q.take(), None);
        q.notify();
        q.notify();
        q.notify();
        assert_eq!(q.take(), Some((1, 1)));
        q.notify();
        assert_eq!(q.take(), Some((2, 1)));
        assert_eq!(q.take(), Some((4, 1)));
        assert_eq!(q.take(), None);
    }
}
