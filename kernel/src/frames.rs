//! Physical frames from the final UEFI map. All intervals are half-open byte ranges.

pub const PAGE: usize = 4096;
const CONVENTIONAL: u32 = 7;
const RUNTIME: u64 = 1 << 63;
const MAX_RANGES: usize = 2048;
const MAX_LIVE: usize = 256;

// Higher priority wins independently of descriptor order. A partial conventional
// page is reported, but needs another full-page descriptor to become usable.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Unreported,
    Partial,
    Candidate,
    Reserved,
}

#[derive(Clone, Copy)]
struct Run {
    end: usize,
    class: Class,
}

/// Store statically. Runs partition [0, highest reported end), with implicit
/// starts. Live allocations are sorted separately so release never needs space.
pub struct Frames {
    runs: [Run; MAX_RANGES],
    len: usize,
    live: [(usize, usize); MAX_LIVE],
    used: usize,
}

fn down(address: usize) -> usize {
    address & !(PAGE - 1)
}

fn up(address: usize) -> Result<usize, &'static str> {
    address
        .checked_next_multiple_of(PAGE)
        .ok_or("page rounding overflow")
}

impl Default for Frames {
    fn default() -> Self {
        Self::new()
    }
}

impl Frames {
    pub const fn new() -> Self {
        Self {
            runs: [Run {
                end: 0,
                class: Class::Unreported,
            }; MAX_RANGES],
            len: 0,
            live: [(0, 0); MAX_LIVE],
            used: 0,
        }
    }

    /// Split a run at an interior boundary, returning the index to its right.
    fn split(&mut self, at: usize) -> Result<usize, &'static str> {
        let i = self.runs[..self.len].partition_point(|r| r.end <= at);
        if i == self.len || at == 0 || (i > 0 && self.runs[i - 1].end == at) {
            return Ok(i);
        }
        if self.len == MAX_RANGES {
            return Err("frame range capacity exhausted");
        }
        self.runs.copy_within(i..self.len, i + 1);
        self.len += 1;
        self.runs[i].end = at;
        Ok(i + 1)
    }

    fn mark(&mut self, start: usize, end: usize, class: Class) -> Result<(), &'static str> {
        if start >= end {
            return Ok(());
        }
        let first = self.split(start)?;
        let last = self.split(end)?;
        for run in &mut self.runs[first..last] {
            run.class = run.class.max(class);
        }
        Ok(())
    }

    fn merge(&mut self) {
        let mut n = 0;
        for i in 0..self.len {
            let run = self.runs[i];
            if n > 0 && self.runs[n - 1].class == run.class {
                self.runs[n - 1].end = run.end;
            } else {
                self.runs[n] = run;
                n += 1;
            }
        }
        self.len = n;
    }

    /// `reserved` contains (base, byte length) pairs. Reservations remove
    /// candidates but never turn gaps into firmware-reported memory.
    pub fn init(
        &mut self,
        bytes: &[u8],
        stride: usize,
        reserved: &[(usize, usize)],
    ) -> Result<(), &'static str> {
        if self.used != 0 {
            return Err("frames still allocated");
        }
        self.len = 0;
        let result = self.build(bytes, stride, reserved);
        if result.is_err() {
            self.len = 0;
        }
        result
    }

    fn build(
        &mut self,
        bytes: &[u8],
        stride: usize,
        reserved: &[(usize, usize)],
    ) -> Result<(), &'static str> {
        if stride < 40 || bytes.is_empty() || !bytes.len().is_multiple_of(stride) {
            return Err("invalid memory map size or stride");
        }
        for d in bytes.chunks_exact(stride) {
            // The stride check guarantees the complete x86_64 descriptor prefix.
            let kind = u32::from_le_bytes(d[..4].try_into().unwrap());
            let base = usize::from_le_bytes(d[8..16].try_into().unwrap());
            let pages = usize::from_le_bytes(d[24..32].try_into().unwrap());
            let attrs = u64::from_le_bytes(d[32..40].try_into().unwrap());
            if pages == 0 {
                return Err("empty memory descriptor");
            }
            let size = pages.checked_mul(PAGE).ok_or("descriptor size overflow")?;
            let end = base.checked_add(size).ok_or("descriptor end overflow")?;
            let limit = up(end)?;
            if self.len == 0 || self.runs[self.len - 1].end < limit {
                if self.len == MAX_RANGES {
                    return Err("frame range capacity exhausted");
                }
                self.runs[self.len] = Run {
                    end: limit,
                    class: Class::Unreported,
                };
                self.len += 1;
            }
            if kind == CONVENTIONAL && attrs & RUNTIME == 0 {
                self.mark(down(base), limit, Class::Partial)?;
                self.mark(up(base)?, down(end), Class::Candidate)?;
            } else {
                self.mark(down(base), limit, Class::Reserved)?;
            }
            self.merge();
        }
        for run in &mut self.runs[..self.len] {
            if run.class == Class::Partial {
                run.class = Class::Reserved;
            }
        }
        let limit = self.runs[self.len - 1].end;
        for &(base, size) in reserved {
            if size == 0 {
                continue;
            }
            let end = up(base.checked_add(size).ok_or("reservation end overflow")?)?;
            if base >= limit {
                continue;
            }
            let first = self.split(down(base))?;
            let last = self.split(end.min(limit))?;
            for run in &mut self.runs[first..last] {
                if run.class == Class::Candidate {
                    run.class = Class::Reserved;
                }
            }
            self.merge();
        }
        self.merge();
        Ok(())
    }

    /// Initial candidate, reserved and unreported page counts, not free space.
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut counts = (0, 0, 0);
        let mut start = 0;
        for run in &self.runs[..self.len] {
            let pages = (run.end - start) / PAGE;
            match run.class {
                Class::Candidate => counts.0 += pages,
                Class::Reserved | Class::Partial => counts.1 += pages,
                Class::Unreported => counts.2 += pages,
            }
            start = run.end;
        }
        counts
    }

    pub fn ranges(&self) -> impl Iterator<Item = (usize, usize, &'static str)> {
        let mut start = 0;
        self.runs[..self.len].iter().map(move |run| {
            let label = match run.class {
                Class::Candidate => "candidate",
                Class::Reserved | Class::Partial => "reserved",
                Class::Unreported => "unreported",
            };
            (core::mem::replace(&mut start, run.end), run.end, label)
        })
    }

    pub fn candidate(&self, base: usize) -> bool {
        let runs = &self.runs[..self.len];
        let i = runs.partition_point(|r| r.end <= base);
        base.is_multiple_of(PAGE) && i < runs.len() && runs[i].class == Class::Candidate
    }

    /// First fit across the gaps between live allocations in each candidate run.
    pub fn allocate(&mut self, pages: usize) -> Option<usize> {
        if pages == 0 || self.used == MAX_LIVE {
            return None;
        }
        let size = pages.checked_mul(PAGE)?;
        let mut i = 0;
        let mut base = 0;
        for run in &self.runs[..self.len] {
            if run.class == Class::Candidate {
                loop {
                    let end = if i < self.used {
                        run.end.min(self.live[i].0)
                    } else {
                        run.end
                    };
                    if size <= end - base {
                        self.live.copy_within(i..self.used, i + 1);
                        self.live[i] = (base, base + size);
                        self.used += 1;
                        return Some(base);
                    }
                    if end == run.end {
                        break;
                    }
                    base = self.live[i].1;
                    i += 1;
                }
            }
            base = run.end;
        }
        None
    }

    pub fn release(&mut self, base: usize, pages: usize) -> Result<(), &'static str> {
        let end = pages
            .checked_mul(PAGE)
            .and_then(|size| base.checked_add(size))
            .ok_or("release overflow")?;
        let i = self.live[..self.used]
            .binary_search(&(base, end))
            .map_err(|_| "not an exact allocation")?;
        self.live.copy_within(i + 1..self.used, i);
        self.used -= 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn descriptor(kind: u32, base: usize, pages: usize, attrs: u64) -> [u8; 48] {
        let mut d = [0xaa; 48];
        d[..4].copy_from_slice(&kind.to_le_bytes());
        d[8..16].copy_from_slice(&base.to_le_bytes());
        d[24..32].copy_from_slice(&pages.to_le_bytes());
        d[32..40].copy_from_slice(&attrs.to_le_bytes());
        d
    }

    #[test]
    fn padded_unsorted_map_and_holes() {
        let map = [
            descriptor(7, 8 * PAGE, 2, 0),
            descriptor(7, 3 * PAGE, 1, RUNTIME | 8),
            descriptor(7, PAGE, 5, 8),
            descriptor(0xffff_ffff, 4 * PAGE, 1, 0),
            descriptor(7, 2 * PAGE, 3, 0),
        ];
        let mut f = Frames::new();
        f.init(
            map.as_flattened(),
            48,
            &[(6 * PAGE, PAGE), (11 * PAGE, PAGE)],
        )
        .unwrap();
        assert_eq!(f.counts(), (5, 2, 3));
        assert!(f.ranges().eq([
            (0, PAGE, "unreported"),
            (PAGE, 3 * PAGE, "candidate"),
            (3 * PAGE, 5 * PAGE, "reserved"),
            (5 * PAGE, 6 * PAGE, "candidate"),
            (6 * PAGE, 8 * PAGE, "unreported"),
            (8 * PAGE, 10 * PAGE, "candidate"),
        ]));
        assert_eq!(f.allocate(3), None);
        assert_eq!(f.allocate(2), Some(PAGE));
        assert_eq!(f.allocate(2), Some(8 * PAGE));
        assert_eq!(f.allocate(1), Some(5 * PAGE));
        assert_eq!(f.allocate(1), None);
        assert_eq!(f.counts(), (5, 2, 3));
        assert!(f.candidate(PAGE));
        for base in [0, PAGE + 1, 3 * PAGE, 6 * PAGE, 10 * PAGE, usize::MAX] {
            assert!(!f.candidate(base));
        }
    }

    #[test]
    fn partial_pages_and_overlapping_reservations() {
        let map = [descriptor(7, 1, 10, 0), descriptor(4, 2 * PAGE + 1, 1, 0)];
        let mut f = Frames::new();
        f.init(
            map.as_flattened(),
            48,
            &[
                (6 * PAGE - 1, 2),
                (6 * PAGE - 1, 2),
                (6 * PAGE, PAGE + 1),
                (9 * PAGE + 1, 0),
            ],
        )
        .unwrap();
        assert_eq!(f.counts(), (4, 7, 0));
        for n in 0..11 {
            assert_eq!(f.candidate(n * PAGE), matches!(n, 1 | 4 | 8 | 9));
        }
        assert_eq!(f.allocate(2), Some(8 * PAGE));
        assert_eq!(f.allocate(2), None);
    }

    #[test]
    fn invalid_inputs_leave_no_candidates() {
        let mut f = Frames::new();
        let good = descriptor(7, 0, 1, 0);
        f.init(&good[..40], 40, &[]).unwrap();
        assert!(f.init(&good, 0, &[]).is_err());
        assert_eq!(f.allocate(1), None);
        assert!(f.init(&[], 40, &[]).is_err());
        assert!(f.init(&good, 24, &[]).is_err());
        assert!(f.init(&good, 40, &[]).is_err());
        for bad in [
            descriptor(7, 0, 0, 0),
            descriptor(7, 0, usize::MAX / PAGE + 1, 0),
            descriptor(7, usize::MAX - PAGE + 1, 1, 0),
            descriptor(7, usize::MAX - PAGE, 1, 0),
        ] {
            assert!(f.init([good, bad].as_flattened(), 48, &[]).is_err());
            assert_eq!(f.counts(), (0, 0, 0));
            assert_eq!(f.allocate(1), None);
        }
        for base in [usize::MAX, usize::MAX - 1] {
            assert!(f.init(&good, 48, &[(base, 1)]).is_err());
            assert!(!f.candidate(0));
        }
    }

    #[test]
    fn exact_release_fragmentation_and_reuse() {
        let mut f = Frames::new();
        assert_eq!(f.allocate(1), None);
        let map = [descriptor(7, 3 * PAGE, 3, 0), descriptor(7, 0, 3, 0)];
        f.init(map.as_flattened(), 48, &[]).unwrap();
        assert_eq!(f.allocate(0), None);
        assert_eq!(f.allocate(usize::MAX), None);
        assert_eq!(f.allocate(2), Some(0));
        assert_eq!(f.allocate(3), Some(2 * PAGE));
        assert_eq!(f.allocate(1), Some(5 * PAGE));
        assert!(f.init(map.as_flattened(), 48, &[]).is_err());
        for (base, pages) in [
            (0, 0),
            (0, 1),
            (0, 5),
            (1, 2),
            (PAGE, 1),
            (2 * PAGE, 4),
            (6 * PAGE, 1),
            (usize::MAX, 1),
            (0, usize::MAX),
        ] {
            assert!(f.release(base, pages).is_err());
        }
        assert_eq!(f.allocate(1), None);
        f.release(0, 2).unwrap();
        assert!(f.release(0, 2).is_err());
        f.release(5 * PAGE, 1).unwrap();
        assert_eq!(f.allocate(3), None);
        f.release(2 * PAGE, 3).unwrap();
        assert_eq!(f.allocate(6), Some(0));
    }

    #[test]
    fn bounded_metadata_fails_closed() {
        let mut f = Frames::new();
        f.init(&descriptor(7, 0, MAX_LIVE + 1, 0), 48, &[]).unwrap();
        for i in 0..MAX_LIVE {
            assert_eq!(f.allocate(1), Some(i * PAGE));
        }
        assert_eq!(f.allocate(1), None);
        f.release(10 * PAGE, 1).unwrap();
        assert_eq!(f.allocate(1), Some(10 * PAGE));
        for i in (0..MAX_LIVE).rev() {
            f.release(i * PAGE, 1).unwrap();
        }
        let holes: [_; MAX_RANGES / 2] = core::array::from_fn(|i| ((2 * i + 1) * PAGE, PAGE));
        assert!(
            f.init(&descriptor(7, 0, MAX_RANGES + 1, 0), 48, &holes)
                .is_err()
        );
        assert_eq!(f.ranges().count(), 0);
        assert_eq!(f.allocate(1), None);
    }
}
