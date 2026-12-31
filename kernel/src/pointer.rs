//! The cursor is a transparent top layer, not a saved copy of screen pixels.
use crate::{
    CURSOR, Desktop,
    drawing::{Rect, Rgb, Target},
    hid::Report,
};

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

pub(super) fn initial_bounds(width: usize, height: usize) -> Rect {
    Rect::new(width / 3, height / 8, ARROW[0].len(), ARROW.len())
}

pub(super) fn pixel(x: usize, y: usize, pressed: bool) -> Option<Rgb> {
    match ARROW[y][x] {
        b'#' => Some([0; 3]),
        b'.' if pressed => Some([255, 184, 0]),
        b'.' => Some([255; 3]),
        _ => None,
    }
}

pub struct Pointer<'a, T: Target> {
    desktop: &'a mut Desktop,
    target: &'a mut T,
}

impl<'a, T: Target> Pointer<'a, T> {
    pub fn new(desktop: &'a mut Desktop, target: &'a mut T) -> Self {
        desktop.pressed = false;
        let dirty = desktop.layers.set_visible(CURSOR, true);
        desktop.paint(target, dirty);
        Self { desktop, target }
    }

    pub fn position(&self) -> (usize, usize) {
        let r = self.desktop.layers.bounds(CURSOR);
        (r.x, r.y)
    }

    pub fn update(&mut self, report: Report) {
        let (w, h) = self.target.resolution();
        let (x, y) = self.position();
        let nx = x
            .saturating_add_signed(report.dx as isize)
            .min(w.saturating_sub(1));
        let ny = y
            .saturating_add_signed(report.dy as isize)
            .min(h.saturating_sub(1));
        let d = &mut self.desktop;
        let pressed = report.buttons != 0;
        let changed = pressed != d.pressed;
        d.pressed = pressed;
        if (x, y) != (nx, ny) {
            for dirty in d.layers.move_to(CURSOR, nx, ny) {
                d.paint(self.target, dirty);
            }
        } else if changed {
            d.paint(self.target, d.layers.bounds(CURSOR));
        }
    }
}

impl<T: Target> Drop for Pointer<'_, T> {
    fn drop(&mut self) {
        let dirty = self.desktop.layers.set_visible(CURSOR, false);
        self.desktop.paint(self.target, dirty);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citros_boot::{FrameBuffer, PixelFormat};

    #[test]
    fn restores_gradient_and_padding_at_all_four_corners() {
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
            let mut desktop = Desktop::new(&mut fb, |x, y, _| [x as u8, y as u8, 99]);
            let mut p = Pointer::new(&mut desktop, &mut fb);
            for (dx, dy, x, y) in [
                (-128, -128, 0, 0),
                (127, 0, 16, 0),
                (0, 127, 16, 17),
                (-128, 0, 0, 17),
            ] {
                p.update(Report { buttons: 1, dx, dy });
                assert_eq!(p.position(), (x, y));
                assert_eq!(p.target.get(x, y), Some([0; 3]));
            }
            drop(p);
            assert_eq!(pixels, original);
        }
    }
}
