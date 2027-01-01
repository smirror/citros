//! The cursor is a transparent top layer, not a saved copy of screen pixels.
use crate::{
    CURSOR, Desktop, NOTES,
    drawing::{Rect, Rgb, Target},
    hid::Report,
    window,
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

struct Drag {
    id: usize,
    offset_x: usize,
    offset_y: usize,
}

pub struct Pointer<'a, T: Target> {
    desktop: &'a mut Desktop,
    target: &'a mut T,
    left_down: bool,
    drag: Option<Drag>,
}

impl<'a, T: Target> Pointer<'a, T> {
    pub fn new(desktop: &'a mut Desktop, target: &'a mut T) -> Self {
        desktop.pressed = false;
        let dirty = desktop.layers.set_visible(CURSOR, true);
        desktop.paint(target, dirty);
        Self {
            desktop,
            target,
            left_down: false,
            drag: None,
        }
    }

    pub fn enable_keyboard(&mut self) {
        self.desktop.editor = Some(window::Editor::default());
        self.desktop
            .paint(self.target, self.desktop.layers.bounds(NOTES));
    }

    pub fn type_byte(&mut self, ch: u8) {
        let d = &mut self.desktop;
        if d.windows().next() != Some(NOTES) {
            return;
        }
        if let Some(damage) = d.editor.as_mut().and_then(|editor| editor.edit(ch)) {
            for rect in damage {
                self.paint_notes(rect);
            }
        }
    }

    fn paint_notes(&mut self, local: Rect) {
        let bounds = self.desktop.layers.bounds(NOTES);
        self.desktop.paint(
            self.target,
            Rect {
                x: bounds.x + local.x,
                y: bounds.y + local.y,
                ..local
            },
        );
    }

    pub fn position(&self) -> (usize, usize) {
        let r = self.desktop.layers.bounds(CURSOR);
        (r.x, r.y)
    }

    /// Only a fresh left press can change focus or capture a title bar.
    fn press(&mut self, x: usize, y: usize) {
        let d = &mut self.desktop;
        let hit = d.windows().find(|&id| d.layers.bounds(id).contains(x, y));
        let Some(id) = hit else { return };
        let r = d.layers.bounds(id);
        let (offset_x, offset_y) = (x - r.x, y - r.y);
        if window::title(offset_x, offset_y) {
            self.drag = Some(Drag {
                id,
                offset_x,
                offset_y,
            });
        }
        let front = d.windows().next().unwrap(); // At least the hit window is visible.
        if id != front {
            let old = d.layers.bounds(front);
            d.layers.raise(id);
            d.layers.raise(CURSOR);
            // Both captions and the overlap change, plus the optional caret.
            for bounds in [old, r] {
                let title = window::TITLE;
                d.paint(
                    self.target,
                    Rect {
                        x: bounds.x + title.x,
                        y: bounds.y + title.y,
                        ..title
                    },
                );
            }
            if let Some(overlap) = old.intersection(r) {
                d.paint(self.target, overlap);
            }
            if let Some(caret) = d.editor.as_ref().map(window::Editor::caret) {
                self.paint_notes(caret);
            }
        }
    }

    fn move_window(&mut self, x: usize, y: usize) {
        let Some(drag) = &self.drag else { return };
        let (w, h) = self.target.resolution();
        let r = self.desktop.layers.bounds(drag.id);
        let left = x
            .saturating_sub(drag.offset_x)
            .min(w.saturating_sub(r.width));
        let top = y
            .saturating_sub(drag.offset_y)
            .min(h.saturating_sub(r.height));
        for dirty in self.desktop.layers.move_to(drag.id, left, top) {
            self.desktop.paint(self.target, dirty);
        }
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
        let pressed = report.buttons != 0;
        let changed = pressed != self.desktop.pressed;
        self.desktop.pressed = pressed;
        let cursor = self.desktop.layers.move_to(CURSOR, nx, ny);
        let left = report.buttons & 1 != 0;
        if !left {
            self.drag = None;
        } else if !self.left_down {
            self.press(nx, ny);
        } else {
            self.move_window(nx, ny);
        }
        self.left_down = left;
        if (x, y) != (nx, ny) {
            for dirty in cursor {
                self.desktop.paint(self.target, dirty);
            }
        } else if changed {
            self.desktop
                .paint(self.target, self.desktop.layers.bounds(CURSOR));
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
mod window_tests;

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
