#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum PixelFormat {
    Rgb = 0,
    Bgr = 1,
}

#[derive(Debug, Eq, PartialEq)]
pub enum FrameError {
    UnsupportedFormat,
    InvalidGeometry,
    OutOfBounds,
}

impl TryFrom<u32> for PixelFormat {
    type Error = FrameError;

    fn try_from(value: u32) -> Result<Self, FrameError> {
        match value {
            0 => Ok(Self::Rgb),
            1 => Ok(Self::Bgr),
            _ => Err(FrameError::UnsupportedFormat),
        }
    }
}

/// A single owner of a 32-bit linear framebuffer. Stride is in pixels.
#[repr(C)]
pub struct FrameBuffer {
    base: *mut u8,
    byte_len: usize,
    width: usize,
    height: usize,
    stride: usize,
    format: PixelFormat,
}

impl FrameBuffer {
    /// The loader and compositor must agree on every background pixel.
    /// For a visible x, `x * 3` fits since a validated row holds width * 4 bytes.
    pub fn color_bar(x: usize, width: usize) -> [u8; 3] {
        const COLORS: [[u8; 3]; 3] = [[255, 0, 0], [0, 255, 0], [0, 0, 255]];
        assert!(x < width && width <= usize::MAX / 4);
        COLORS[x * 3 / width]
    }

    /// # Safety
    /// `base` must remain mapped, readable and exclusively writable for `byte_len` bytes
    /// for the lifetime of this object. The display mode must not change.
    pub unsafe fn new(
        base: *mut u8,
        byte_len: usize,
        width: usize,
        height: usize,
        stride: usize,
        format: PixelFormat,
    ) -> Result<Self, FrameError> {
        let required = stride.checked_mul(height).and_then(|n| n.checked_mul(4));
        if base.is_null()
            || width == 0
            || height == 0
            || width > stride
            || required.is_none_or(|n| n > byte_len || n > isize::MAX as usize)
            || base.addr().checked_add(byte_len).is_none()
        {
            return Err(FrameError::InvalidGeometry);
        }
        Ok(Self {
            base,
            byte_len,
            width,
            height,
            stride,
            format,
        })
    }

    pub fn resolution(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    pub fn stride(&self) -> usize {
        self.stride
    }
    pub fn format(&self) -> PixelFormat {
        self.format
    }
    pub fn region(&self) -> (*mut u8, usize) {
        (self.base, self.byte_len)
    }

    pub fn get(&self, x: usize, y: usize) -> Option<[u8; 3]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let offset = (y * self.stride + x) * 4;
        // SAFETY: same mapped extent and one-byte alignment as put.
        let [a, g, b, _] = unsafe { self.base.add(offset).cast::<[u8; 4]>().read_volatile() };
        Some(match self.format {
            PixelFormat::Rgb => [a, g, b],
            PixelFormat::Bgr => [b, g, a],
        })
    }

    pub fn put(&mut self, x: usize, y: usize, [r, g, b]: [u8; 3]) -> Result<(), FrameError> {
        if x >= self.width || y >= self.height {
            return Err(FrameError::OutOfBounds);
        }
        let pixel = match self.format {
            PixelFormat::Rgb => [r, g, b, 0],
            PixelFormat::Bgr => [b, g, r, 0],
        };
        let offset = (y * self.stride + x) * 4;
        // SAFETY: constructor checked the entire stride * height extent. The
        // pixel array needs only byte alignment; use volatile stores for MMIO.
        unsafe {
            self.base
                .add(offset)
                .cast::<[u8; 4]>()
                .write_volatile(pixel)
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_stride_and_bounds() {
        for (format, expected) in [
            (PixelFormat::Rgb, [1, 2, 3, 0]),
            (PixelFormat::Bgr, [3, 2, 1, 0]),
        ] {
            let mut bytes = [0xaa; 24];
            // SAFETY: bytes outlives the framebuffer, including row padding.
            let mut fb =
                unsafe { FrameBuffer::new(bytes.as_mut_ptr(), 24, 2, 2, 3, format) }.unwrap();
            fb.put(1, 1, [1, 2, 3]).unwrap();
            for (x, y) in [(2, 0), (1, 2), (usize::MAX, usize::MAX)] {
                assert_eq!(fb.put(x, y, [0; 3]), Err(FrameError::OutOfBounds));
            }
            assert_eq!(&bytes[16..20], &expected);
            assert_eq!(&bytes[..16], &[0xaa; 16]);
            assert_eq!(&bytes[20..], &[0xaa; 4]);
        }
    }

    #[test]
    fn rejects_unsupported_formats_and_broken_extents() {
        for format in [2, 3, u32::MAX] {
            assert_eq!(
                PixelFormat::try_from(format),
                Err(FrameError::UnsupportedFormat)
            );
        }
        let mut bytes = [0; 16];
        for (width, height, stride) in [(2, 2, 1), (2, 3, 2), (2, 2, usize::MAX), (0, 2, 1)] {
            // SAFETY: the supplied backing buffer has exactly 16 bytes.
            let result = unsafe {
                FrameBuffer::new(
                    bytes.as_mut_ptr(),
                    16,
                    width,
                    height,
                    stride,
                    PixelFormat::Rgb,
                )
            };
            assert_eq!(result.err(), Some(FrameError::InvalidGeometry));
        }
    }
}
