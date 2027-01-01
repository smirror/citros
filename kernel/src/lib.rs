//! Freestanding kernel components, including an allocation-free desktop.
#![no_std]

pub mod dma;
pub mod drawing;
mod font;
pub mod frames;
pub mod heap;
pub mod hid;
pub mod keyboard;
pub mod layers;
pub mod notifications;
pub mod pci;
pub mod pointer;
pub mod ring;
mod window;

use citros_boot::FrameBuffer;
use core::fmt::{self, Write};
use drawing::{Rect, Rgb, Target};
use layers::Layers;

const WIDTH: usize = 12;
const HEIGHT: usize = 20;
const COLUMNS: usize = 40;
const ROWS: usize = 10;
const INK: [u8; 3] = [240, 247, 255];
const PAPER: [u8; 3] = [12, 24, 42];

const BACKGROUND: usize = 0;
const PANEL: usize = 1;
const NOTES: usize = 2;
const PALETTE: usize = 3;
const CURSOR: usize = 4;

/// Keep the boot panel readable. A small mode still gets diagnostics and a
/// cursor, but no inaccessible, partially clipped windows.
fn window_bounds(width: usize, height: usize, panel_bottom: usize) -> [Rect; 2] {
    const DX: usize = 168;
    const DY: usize = 72;
    let pair_width = window::WIDTH + DX;
    let pair_height = window::HEIGHT + DY;
    if width < pair_width || height.saturating_sub(panel_bottom) < pair_height {
        return [Rect::new(0, 0, 0, 0); 2];
    }
    let x = (width - pair_width) / 2;
    let y = (height - pair_height).saturating_sub(48).max(panel_bottom);
    [
        Rect::new(x, y, window::WIDTH, window::HEIGHT),
        Rect::new(x + DX, y + DY, window::WIDTH, window::HEIGHT),
    ]
}

/// Retained content lives on the BSP's reserved stack, not in a screen-sized
/// allocation. Framebuffer access is borrowed only while presenting changes.
pub struct Desktop {
    layers: Layers<5>,
    background: fn(usize, usize, usize) -> Rgb,
    lines: [[u8; COLUMNS]; ROWS],
    column: usize,
    row: usize,
    pressed: bool,
    editor: Option<window::Editor>,
}

const _: () = assert!(size_of::<Desktop>() <= 1024);

impl Desktop {
    /// The loader has already painted the background. Keep its sampler so that
    /// exposed pixels can always be reconstructed, even before heap setup.
    pub fn new(target: &mut impl Target, background: fn(usize, usize, usize) -> Rgb) -> Self {
        let (width, height) = target.resolution();
        let w = COLUMNS.min(width / WIDTH) * WIDTH;
        let h = ROWS.min(height / HEIGHT) * HEIGHT;
        let panel = Rect::new((width - w) / 2, (height - h).min(32), w, h);
        let [notes, palette] = window_bounds(width, height, panel.y + panel.height);
        let mut layers = Layers::new([
            Rect::new(0, 0, width, height),
            panel,
            notes,
            palette,
            pointer::initial_bounds(width, height),
        ]);
        layers.set_visible(CURSOR, false);
        let desktop = Self {
            layers,
            background,
            lines: [[b' '; COLUMNS]; ROWS],
            column: 0,
            row: 0,
            pressed: false,
            editor: None,
        };
        for region in [panel, notes, palette] {
            desktop.paint(target, region);
        }
        desktop
    }

    fn windows(&self) -> impl Iterator<Item = usize> + '_ {
        self.layers
            .front_to_back()
            .filter(|&id| matches!(id, NOTES | PALETTE))
    }

    fn paint(&self, target: &mut impl Target, dirty: Rect) {
        let active = self.windows().next();
        self.layers.paint(target, dirty, |id, x, y| match id {
            BACKGROUND => Some((self.background)(
                x,
                y,
                self.layers.bounds(BACKGROUND).width,
            )),
            PANEL => Some(self.glyph_pixel(x, y)),
            NOTES => Some(match &self.editor {
                Some(editor) => editor.pixel(active == Some(NOTES), x, y),
                None => window::pixel(0, active == Some(NOTES), x, y),
            }),
            PALETTE => Some(window::pixel(1, active == Some(PALETTE), x, y)),
            CURSOR => pointer::pixel(x, y, self.pressed),
            _ => unreachable!(),
        });
    }

    fn glyph_pixel(&self, x: usize, y: usize) -> Rgb {
        let ch = self.lines[y / HEIGHT][x / WIDTH];
        let glyph = &font::GLYPHS[(ch - b' ') as usize];
        let (dx, dy) = (x % WIDTH, y % HEIGHT);
        // 5x7 at 2x, with a one-pixel side bearing and three-pixel leading.
        let lit = (1..11).contains(&dx)
            && (3..17).contains(&dy)
            && glyph[(dy - 3) / 2] & (16 >> ((dx - 1) / 2)) != 0;
        if lit { INK } else { PAPER }
    }
}

pub struct Console<'a> {
    desktop: &'a mut Desktop,
    frame: &'a mut FrameBuffer,
    cols: usize,
    rows: usize,
}

impl<'a> Console<'a> {
    pub fn new(desktop: &'a mut Desktop, frame: &'a mut FrameBuffer) -> Option<Self> {
        let panel = desktop.layers.bounds(PANEL);
        let (cols, rows) = (panel.width / WIDTH, panel.height / HEIGHT);
        (cols != 0 && rows != 0).then_some(Self {
            desktop,
            frame,
            cols,
            rows,
        })
    }

    /// The framebuffer pitch is in pixels, not the map descriptor stride in bytes.
    pub fn gop_line(&mut self) -> fmt::Result {
        let (format, stride) = (self.frame.format(), self.frame.stride());
        writeln!(self, " GOP: {format:?}  stride: {stride} px")
    }

    fn newline(&mut self) {
        let d = &mut self.desktop;
        d.column = 0;
        if d.row + 1 < self.rows {
            d.row += 1;
        } else {
            d.lines.copy_within(1..self.rows, 0);
            d.lines[d.row].fill(b' ');
            d.paint(self.frame, d.layers.bounds(PANEL));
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
            if self.desktop.column == self.cols {
                self.newline();
            }
            let d = &mut self.desktop;
            d.lines[d.row][d.column] = match ch {
                ' '..='~' => ch as u8,
                _ => b'?',
            };
            let panel = d.layers.bounds(PANEL);
            let cell = Rect::new(
                panel.x + d.column * WIDTH,
                panel.y + d.row * HEIGHT,
                WIDTH,
                HEIGHT,
            );
            d.paint(self.frame, cell);
            d.column += 1;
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
        let mut desktop = Desktop::new(&mut frame, |_, _, _| [0xaa; 3]);
        let mut console = Console::new(&mut desktop, &mut frame).unwrap();
        console.write_str("AB\nCD").unwrap();
        assert_eq!(&console.desktop.lines[0][..2], b"AB");
        console.write_str("E").unwrap();
        assert_eq!(&console.desktop.lines[0][..2], b"CD");
        assert_eq!(&console.desktop.lines[1][..2], b"E ");
        console.write_str("\nH橙").unwrap();
        assert_eq!(&console.desktop.lines[0][..2], b"E ");
        assert_eq!(&console.desktop.lines[1][..2], b"H?");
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
            let mut desktop = Desktop::new(&mut frame, |_, _, _| [0xaa; 3]);
            let mut console = Console::new(&mut desktop, &mut frame).unwrap();
            console.write_str("early\nfirst\n").unwrap();
            console.gop_line().unwrap();
            let text = match format {
                PixelFormat::Rgb => b" GOP: Rgb  stride: 512 px",
                PixelFormat::Bgr => b" GOP: Bgr  stride: 512 px",
            };
            assert_eq!(&console.desktop.lines[1][..text.len()], text);
            assert_eq!(frame.get(0, 20), Some(PAPER));
            assert!(
                pixels
                    .as_chunks::<{ STRIDE * 4 }>()
                    .0
                    .iter()
                    .all(|row| row[480 * 4..].iter().all(|&x| x == 0xaa))
            );
        }
    }

    #[test]
    fn cursor_exposes_scrolled_text_and_exact_loader_bars() {
        use crate::{drawing::Surface, hid::Report, pointer::Pointer};
        const W: usize = 49;
        const H: usize = 45;
        const PITCH: usize = 52;
        let mut bytes = [0xab; PITCH * H * 4];
        // SAFETY: the exclusive backing covers H padded rows throughout the test.
        let mut frame = unsafe {
            FrameBuffer::new(
                bytes.as_mut_ptr(),
                bytes.len(),
                W,
                H,
                PITCH,
                PixelFormat::Bgr,
            )
        }
        .unwrap();
        let bar = |x, _, width| FrameBuffer::color_bar(x, width);
        for y in 0..H {
            for x in 0..W {
                frame.put(x, y, bar(x, y, W)).unwrap();
            }
        }
        let mut desktop = Desktop::new(&mut frame, bar);
        let mut console = Console::new(&mut desktop, &mut frame).unwrap();
        console.write_str("old\nABCD\n1234").unwrap();
        let mut storage = [[0; 3]; PITCH * H];
        let mut ram = Surface::new(&mut storage, W, H, PITCH).unwrap();
        desktop.paint(&mut ram, Rect::new(0, 0, W, H));
        assert_eq!(ram.get(16, 0), Some([255, 0, 0]));
        assert_eq!(ram.get(17, 0), Some([0, 255, 0]));
        assert_eq!(ram.get(33, 0), Some([0, 0, 255]));
        {
            let mut pointer = Pointer::new(&mut desktop, &mut ram);
            for (dx, dy, buttons) in [(0, 0, 1), (4, 0, 1), (127, -128, 0)] {
                pointer.update(Report { dx, dy, buttons });
            }
            assert_eq!(pointer.position(), (W - 1, 0));
        }
        for y in 0..H {
            for x in 0..W {
                assert_eq!(ram.get(x, y), frame.get(x, y), "{x},{y}");
            }
        }
        assert!(
            storage
                .as_chunks::<PITCH>()
                .0
                .iter()
                .all(|row| row[W..] == [[0; 3]; PITCH - W])
        );
        assert!(
            bytes
                .as_chunks::<{ PITCH * 4 }>()
                .0
                .iter()
                .all(|row| row[W * 4..].iter().all(|&b| b == 0xab))
        );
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
            let mut desktop = Desktop::new(&mut frame, |_, _, _| [0; 3]);
            if width < WIDTH {
                assert!(Console::new(&mut desktop, &mut frame).is_none());
            } else {
                let mut console = Console::new(&mut desktop, &mut frame).unwrap();
                console.write_str("A\nBC").unwrap();
                assert_eq!(console.desktop.lines[0][0], b'C');
            }
        }
        assert!(font::GLYPHS.iter().flatten().all(|&row| row < 32));
    }
}
