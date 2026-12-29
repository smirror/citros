//! Single cursor over a static desktop. No other writer while the cursor owns it.
use crate::hid::Report;
use citros_boot::FrameBuffer;

const ARROW: [&[u8; 12]; 16] = [
    b"#           ",
    b"##          ",
    b"#.#         ",
    b"#..#        ",
    b"#...#       ",
    b"#....#      ",
    b"#.....#     ",
    b"#......#    ",
    b"#.......#   ",
    b"#........#  ",
    b"#.....##### ",
    b"#..##.#     ",
    b"#.# #..#    ",
    b"##   #..#   ",
    b"#    #..#   ",
    b"      ##    ",
];

pub struct Pointer<'a> {
    frame: &'a mut FrameBuffer,
    x: usize,
    y: usize,
    saved: [[[u8; 3]; 12]; 16],
}

impl<'a> Pointer<'a> {
    pub fn new(frame: &'a mut FrameBuffer) -> Self {
        let (w, h) = frame.resolution();
        let mut p = Self {
            frame,
            x: w / 3,
            y: h / 8,
            saved: [[[0; 3]; 12]; 16],
        };
        p.draw(0);
        p
    }
    pub fn position(&self) -> (usize, usize) {
        (self.x, self.y)
    }

    fn draw(&mut self, buttons: u8) {
        let fill = if buttons == 0 {
            [255; 3]
        } else {
            [255, 184, 0]
        };
        for (dy, row) in ARROW.iter().enumerate() {
            for (dx, &part) in row.iter().enumerate() {
                let color = match part {
                    b'#' => [0; 3],
                    b'.' => fill,
                    _ => continue,
                };
                let (x, y) = (self.x + dx, self.y + dy);
                if let Some(bg) = self.frame.get(x, y) {
                    self.saved[dy][dx] = bg;
                    self.frame.put(x, y, color).unwrap();
                }
            }
        }
    }
    fn restore(&mut self) {
        for (dy, row) in ARROW.iter().enumerate() {
            for (dx, &part) in row.iter().enumerate() {
                if part != b' ' {
                    // The same clipping as draw: off-screen cells were never saved.
                    let _ = self.frame.put(self.x + dx, self.y + dy, self.saved[dy][dx]);
                }
            }
        }
    }
    pub fn update(&mut self, report: Report) {
        self.restore();
        let (w, h) = self.frame.resolution();
        self.x = self.x.saturating_add_signed(report.dx as isize).min(w - 1);
        self.y = self.y.saturating_add_signed(report.dy as isize).min(h - 1);
        self.draw(report.buttons);
    }
}

impl Drop for Pointer<'_> {
    fn drop(&mut self) {
        self.restore();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citros_boot::PixelFormat;
    #[test]
    fn restores_text_and_padding_at_all_four_corners() {
        for format in [PixelFormat::Rgb, PixelFormat::Bgr] {
            let mut pixels = [0xaa; 20 * 18 * 4];
            // SAFETY: exclusive backing store including three padding pixels per row.
            let mut fb =
                unsafe { FrameBuffer::new(pixels.as_mut_ptr(), pixels.len(), 17, 18, 20, format) }
                    .unwrap();
            for y in 0..18 {
                for x in 0..17 {
                    fb.put(x, y, [x as u8, y as u8, 99]).unwrap();
                }
            }
            let original = pixels;
            let mut p = Pointer::new(&mut fb);
            for (dx, dy, x, y) in [
                (-128, -128, 0, 0),
                (127, 0, 16, 0),
                (0, 127, 16, 17),
                (-128, 0, 0, 17),
            ] {
                p.update(Report { buttons: 1, dx, dy });
                assert_eq!(p.position(), (x, y));
            }
            drop(p);
            assert_eq!(pixels, original);
        }
    }
}
