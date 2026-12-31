//! Small text console for the interval before the kernel has an allocator.
#![no_std]

pub mod dma;
mod font;
pub mod frames;
pub mod heap;
pub mod hid;
pub mod notifications;
pub mod pci;
pub mod pointer;
pub mod ring;

use citros_boot::FrameBuffer;
use core::fmt::{self, Write};

const WIDTH: usize = 12;
const HEIGHT: usize = 20;
const COLUMNS: usize = 40;
const ROWS: usize = 10;
const INK: [u8; 3] = [240, 247, 255];
const PAPER: [u8; 3] = [12, 24, 42];

pub struct Console<'a> {
    frame: &'a mut FrameBuffer,
    lines: [[u8; COLUMNS]; ROWS],
    cols: usize,
    rows: usize,
    column: usize,
    row: usize,
    left: usize,
    top: usize,
}

impl<'a> Console<'a> {
    pub fn new(frame: &'a mut FrameBuffer) -> Option<Self> {
        let (width, height) = frame.resolution();
        let cols = COLUMNS.min(width / WIDTH);
        let rows = ROWS.min(height / HEIGHT);
        if cols == 0 || rows == 0 {
            return None;
        }
        // Keep the loader's RGB samples visible above and below the console.
        let mut console = Self {
            frame,
            lines: [[b' '; COLUMNS]; ROWS],
            cols,
            rows,
            column: 0,
            row: 0,
            left: (width - cols * WIDTH) / 2,
            top: (height - rows * HEIGHT).min(32),
        };
        console.repaint();
        Some(console)
    }

    /// The framebuffer pitch is in pixels, not the map descriptor stride in bytes.
    pub fn gop_line(&mut self) -> fmt::Result {
        let (format, stride) = (self.frame.format(), self.frame.stride());
        writeln!(self, " GOP: {format:?}  stride: {stride} px")
    }

    fn paint(&mut self, col: usize, row: usize) {
        let glyph = &font::GLYPHS[(self.lines[row][col] - b' ') as usize];
        let x = self.left + col * WIDTH;
        let y = self.top + row * HEIGHT;
        for dy in 0..HEIGHT {
            for dx in 0..WIDTH {
                // 5x7 at 2x, with a one-pixel side bearing and three-pixel leading.
                let lit = (1..11).contains(&dx)
                    && (3..17).contains(&dy)
                    && glyph[(dy - 3) / 2] & (16 >> ((dx - 1) / 2)) != 0;
                self.frame
                    .put(x + dx, y + dy, if lit { INK } else { PAPER })
                    .expect("complete cells fit inside framebuffer");
            }
        }
    }

    fn repaint(&mut self) {
        for row in 0..self.rows {
            for column in 0..self.cols {
                self.paint(column, row);
            }
        }
    }

    fn newline(&mut self) {
        self.column = 0;
        if self.row + 1 < self.rows {
            self.row += 1;
        } else {
            self.lines.copy_within(1..self.rows, 0);
            self.lines[self.row].fill(b' ');
            self.repaint();
        }
    }
}

impl Write for Console<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for ch in text.chars() {
            if ch == '\n' {
                self.newline();
                continue;
            }
            // Defer wrap: a newline immediately after a full row advances only once.
            if self.column == self.cols {
                self.newline();
            }
            self.lines[self.row][self.column] = match ch {
                ' '..='~' => ch as u8,
                _ => b'?',
            };
            self.paint(self.column, self.row);
            self.column += 1;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use citros_boot::PixelFormat;

    #[test]
    fn wrap_newline_and_scroll_on_padded_display() {
        const STRIDE: usize = 28;
        let mut pixels = [0xaa; STRIDE * 41 * 4];
        // SAFETY: the backing array covers all rows and outlives both owners.
        let mut frame = unsafe {
            FrameBuffer::new(
                pixels.as_mut_ptr(),
                pixels.len(),
                25,
                41,
                STRIDE,
                PixelFormat::Rgb,
            )
        }
        .unwrap();
        let mut console = Console::new(&mut frame).unwrap();
        console.write_str("AB\nCD").unwrap();
        assert_eq!(&console.lines[0][..2], b"AB");
        console.write_str("E").unwrap();
        assert_eq!(&console.lines[0][..2], b"CD");
        assert_eq!(&console.lines[1][..2], b"E ");
        console.write_str("\nH橙").unwrap();
        assert_eq!(&console.lines[0][..2], b"E ");
        assert_eq!(&console.lines[1][..2], b"H?");
        let rgb = |x: usize, y: usize| &pixels[(y * STRIDE + x) * 4..][..3];
        assert_eq!(rgb(1, 24), INK);
        assert_eq!(rgb(4, 24), PAPER);
        assert_eq!(rgb(1, 0), [0xaa; 3]);
        let (rows, _) = pixels.as_chunks::<{ STRIDE * 4 }>();
        for row in rows {
            assert!(row[24 * 4..].iter().all(|&b| b == 0xaa));
        }
    }

    #[test]
    fn gop_line_uses_pitch_in_both_pixel_orders() {
        const STRIDE: usize = 512;
        for format in [PixelFormat::Rgb, PixelFormat::Bgr] {
            let mut pixels = [0xaa; STRIDE * 60 * 4];
            // SAFETY: padded backing covers the entire display for this iteration.
            let mut frame = unsafe {
                FrameBuffer::new(pixels.as_mut_ptr(), pixels.len(), 480, 60, STRIDE, format)
            }
            .unwrap();
            let mut console = Console::new(&mut frame).unwrap();
            console.write_str("early\nfirst\n").unwrap();
            console.gop_line().unwrap();
            let text = match format {
                PixelFormat::Rgb => b" GOP: Rgb  stride: 512 px",
                PixelFormat::Bgr => b" GOP: Bgr  stride: 512 px",
            };
            assert_eq!(&console.lines[1][..text.len()], text);
            assert_eq!(frame.get(0, 20), Some(PAPER));
            assert!(
                pixels
                    .chunks_exact(STRIDE * 4)
                    .all(|row| row[480 * 4..].iter().all(|&x| x == 0xaa))
            );
        }
    }

    #[test]
    fn tiny_mode_and_single_cell() {
        let mut pixels = [0; WIDTH * HEIGHT * 4];
        for width in [WIDTH - 1, WIDTH] {
            // SAFETY: storage is large enough for one complete cell, including stride.
            let mut frame = unsafe {
                FrameBuffer::new(
                    pixels.as_mut_ptr(),
                    pixels.len(),
                    width,
                    HEIGHT,
                    WIDTH,
                    PixelFormat::Bgr,
                )
            }
            .unwrap();
            if width < WIDTH {
                assert!(Console::new(&mut frame).is_none());
            } else {
                let mut console = Console::new(&mut frame).unwrap();
                console.write_str("A\nBC").unwrap();
                assert_eq!(console.lines[0][0], b'C');
            }
        }
        assert!(font::GLYPHS.iter().flatten().all(|&row| row < 32));
    }
}
