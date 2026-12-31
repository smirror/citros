//! Half-open damage rectangles and RGB destinations. Only the GOP adapter
//! knows the hardware pixel order and performs volatile writes.
use citros_boot::FrameBuffer;

pub type Rgb = [u8; 3];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Rect {
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn contains(self, x: usize, y: usize) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    fn right(self) -> usize {
        self.x.saturating_add(self.width)
    }

    fn bottom(self) -> usize {
        self.y.saturating_add(self.height)
    }

    pub fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (x < right && y < bottom).then(|| Self::new(x, y, right - x, bottom - y))
    }
}

pub trait Target {
    fn resolution(&self) -> (usize, usize);
    /// The caller must clip to the visible area before writing.
    fn put(&mut self, x: usize, y: usize, color: Rgb);
}

impl Target for FrameBuffer {
    fn resolution(&self) -> (usize, usize) {
        FrameBuffer::resolution(self)
    }

    fn put(&mut self, x: usize, y: usize, color: Rgb) {
        FrameBuffer::put(self, x, y, color).expect("clipped framebuffer coordinate");
    }
}

/// A borrowed RGB surface. Stride counts pixels, including row padding.
pub struct Surface<'a> {
    pixels: &'a mut [Rgb],
    width: usize,
    height: usize,
    stride: usize,
}

impl<'a> Surface<'a> {
    pub fn new(pixels: &'a mut [Rgb], width: usize, height: usize, stride: usize) -> Option<Self> {
        if width == 0 || height == 0 || width > stride {
            return None;
        }
        let pixels = pixels.get_mut(..stride.checked_mul(height)?)?;
        Some(Self {
            pixels,
            width,
            height,
            stride,
        })
    }

    pub fn get(&self, x: usize, y: usize) -> Option<Rgb> {
        (x < self.width && y < self.height).then(|| self.pixels[y * self.stride + x])
    }
}

impl Target for Surface<'_> {
    fn resolution(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    fn put(&mut self, x: usize, y: usize, color: Rgb) {
        assert!(x < self.width && y < self.height);
        self.pixels[y * self.stride + x] = color;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citros_boot::PixelFormat;

    #[test]
    fn clip_empty_touching_and_overflowing_extents() {
        let screen = Rect::new(0, 0, 800, 600);
        for r in [
            Rect::new(0, 0, 0, 1),
            Rect::new(1, 1, 1, 0),
            Rect::new(800, 0, 3, 1),
            Rect::new(0, 600, 2, 2),
            Rect::new(usize::MAX, 2, 4, 5),
        ] {
            assert_eq!(screen.intersection(r), None);
            assert_eq!(r.intersection(screen), None);
        }
        let r = Rect::new(799, 599, usize::MAX, usize::MAX);
        assert!(r.contains(799, 599));
        assert!(!r.contains(798, 599));
        assert!(!screen.contains(799, 600));
        assert_eq!(r.intersection(screen), Some(Rect::new(799, 599, 1, 1)));
    }

    #[test]
    fn reject_invalid_capacity_and_reborrow_storage() {
        let mut pixels = [[7; 3]; 6];
        for (w, h, stride) in [
            (0, 1, 1),
            (1, 0, 1),
            (3, 2, 2),
            (2, 2, 4),
            (1, 2, usize::MAX),
        ] {
            assert!(Surface::new(&mut pixels, w, h, stride).is_none());
        }
        assert_eq!(pixels, [[7; 3]; 6]);
        Surface::new(&mut pixels, 2, 2, 3)
            .unwrap()
            .put(1, 1, [9; 3]);
        let surface = Surface::new(&mut pixels, 2, 2, 3).unwrap();
        assert_eq!(surface.get(1, 1), Some([9; 3]));
        assert_eq!(surface.get(2, 0), None);
        assert_eq!(surface.get(0, usize::MAX), None);
    }

    #[test]
    fn same_writes_to_ram_and_both_gop_orders_preserve_padding() {
        fn mark(target: &mut impl Target) {
            assert_eq!(target.resolution(), (2, 2));
            target.put(1, 1, [1, 2, 3]);
        }
        let mut pixels = [[7; 3]; 6];
        mark(&mut Surface::new(&mut pixels, 2, 2, 3).unwrap());
        assert_eq!(pixels[4], [1, 2, 3]);
        assert_eq!(pixels[5], [7; 3]);
        for (format, raw) in [
            (PixelFormat::Rgb, [1, 2, 3, 0]),
            (PixelFormat::Bgr, [3, 2, 1, 0]),
        ] {
            let mut bytes = [7; 24];
            // SAFETY: exclusive storage covers both rows including their padding.
            let mut frame =
                unsafe { FrameBuffer::new(bytes.as_mut_ptr(), 24, 2, 2, 3, format) }.unwrap();
            mark(&mut frame);
            assert_eq!(frame.get(1, 1), Some(pixels[4]));
            assert_eq!(&bytes[16..20], &raw);
            assert_eq!(&bytes[..16], &[7; 16]);
            assert_eq!(&bytes[20..], &[7; 4]);
        }
    }
}
