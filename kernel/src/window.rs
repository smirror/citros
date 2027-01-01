//! Opaque desktop windows, sampled in local coordinates.
use crate::{
    drawing::{Rect, Rgb},
    font::GLYPHS,
};

pub(super) const WIDTH: usize = 248;
pub(super) const HEIGHT: usize = 144;
pub(super) const TITLE: Rect = Rect::new(2, 2, 244, 28);

const FRAME: [Rgb; 2] = [[132, 55, 32], [18, 75, 87]];
const ACTIVE: [Rgb; 2] = [[175, 70, 36], [19, 106, 118]];
const TINT: [Rgb; 2] = [[255, 213, 171], [173, 227, 225]];
const LABEL: [&[u8]; 2] = [b"Notes", b"Palette"];

pub(super) fn title(x: usize, y: usize) -> bool {
    TITLE.contains(x, y)
}

// The console's 2x bitmap scale, with the origin at the first ink column.
fn text(line: &[u8], left: usize, top: usize, x: usize, y: usize) -> bool {
    if x < left || !(top..top + 14).contains(&y) {
        return false;
    }
    let dx = x - left;
    let Some(&ch) = line.get(dx / 12) else {
        return false;
    };
    GLYPHS[(ch - b' ') as usize][(y - top) / 2] & (16 >> (dx % 12 / 2)) != 0
}

pub(super) fn pixel(index: usize, active: bool, x: usize, y: usize) -> Rgb {
    sample(index, active, x, y, None)
}

fn sample(index: usize, active: bool, x: usize, y: usize, editor: Option<&Editor>) -> Rgb {
    let frame = FRAME[index];
    if title(x, y) {
        let label = LABEL[index];
        let ink = text(label, 14, 9, x, y);
        let rules = (26 + label.len() * 12..234).contains(&x) && matches!(y, 13 | 14 | 17 | 18);
        return match (active, ink || rules) {
            (true, true) => [255; 3],
            (true, false) => ACTIVE[index],
            (false, false) => TINT[index],
            (false, true) => frame,
        };
    }
    if !(2..WIDTH - 2).contains(&x) || !(32..HEIGHT - 2).contains(&y) {
        return frame;
    }
    if index == 0 {
        if active && editor.is_some_and(|e| e.caret().contains(x, y)) {
            return ACTIVE[0];
        }
        notes(x, y, editor)
    } else {
        palette(x, y)
    }
}

#[derive(Default)]
struct Line {
    bytes: [u8; 16],
    len: usize,
    wrapped: bool,
}

#[derive(Default)]
pub(crate) struct Editor {
    lines: [Line; 3],
    row: usize,
}

impl Editor {
    pub(crate) fn pixel(&self, active: bool, x: usize, y: usize) -> Rgb {
        sample(0, active, x, y, Some(self))
    }

    pub(crate) fn caret(&self) -> Rect {
        Rect::new(
            34 + 12 * self.lines[self.row].len,
            42 + 36 * self.row,
            2,
            16,
        )
    }

    fn advance(&mut self, wrapped: bool) -> Option<()> {
        if self.row + 1 == self.lines.len() {
            return None;
        }
        self.row += 1;
        self.lines[self.row].wrapped = wrapped;
        Some(())
    }

    /// Damage is the old and new caret, plus the glyph immediately before
    /// one of them. Keep the rectangles separate even across a line break.
    pub(crate) fn edit(&mut self, ch: u8) -> Option<[Rect; 2]> {
        let old = self.caret();
        let line = &mut self.lines[self.row];
        let deleted_glyph = ch == 8 && line.len != 0;
        match ch {
            8 if line.len == 0 => self.row = self.row.checked_sub(1)?,
            8 => {
                line.len -= 1;
                // The first byte of a wrapped line also caused the advance.
                if line.len == 0 && line.wrapped {
                    self.row -= 1;
                }
            }
            b'\n' => self.advance(false)?,
            b' '..=b'~' => {
                if line.len == line.bytes.len() {
                    self.advance(true)?;
                }
                let line = &mut self.lines[self.row];
                line.bytes[line.len] = ch;
                line.len += 1;
            }
            _ => return None,
        }
        let new = self.caret();
        let with_glyph = |r: Rect| Rect::new(r.x - 10, r.y, 12, r.height);
        Some(match ch {
            8 if deleted_glyph => [with_glyph(old), new],
            b' '..=b'~' => [old, with_glyph(new)],
            _ => [old, new],
        })
    }
}

fn notes(x: usize, y: usize, editor: Option<&Editor>) -> Rgb {
    const LINES: [&[u8]; 3] = [b"Meet at the pier", b"before sunset.", b"Bring a camera!"];
    if (23..25).contains(&x) {
        return [239, 164, 143];
    }
    let index = (y - 32) / 36;
    let line = match editor {
        Some(e) => e.lines.get(index).map(|line| &line.bytes[..line.len]),
        None => LINES.get(index).copied(),
    };
    let row = (y - 32) % 36;
    if row == 30 {
        [200, 210, 203]
    } else if line.is_some_and(|line| text(line, 36, 11, x, row)) {
        [56, 47, 53]
    } else {
        [255, 249, 225]
    }
}

fn palette(x: usize, y: usize) -> Rgb {
    const COLORS: [Rgb; 12] = [
        [255, 205, 90],
        [255, 157, 75],
        [246, 103, 83],
        [212, 73, 104],
        [152, 66, 121],
        [88, 53, 112],
        [110, 219, 197],
        [35, 178, 170],
        [20, 144, 167],
        [34, 109, 157],
        [45, 75, 131],
        [32, 42, 81],
    ];
    if text(b"Harbor sunset", 18, 45, x, y) {
        return FRAME[1];
    }
    if (18..230).contains(&x) && (70..126).contains(&y) {
        let (dx, dy) = (x - 18, y - 70);
        if dx % 36 < 32 && dy % 30 < 26 {
            return COLORS[dy / 30 * 6 + dx / 36];
        }
    }
    [237, 247, 249]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_sample_reproduces_notes_except_for_active_caret() {
        let mut e = Editor::default();
        for ch in *b"Meet at the pier\nbefore sunset.\nBring a camera!" {
            e.edit(ch).unwrap();
        }
        for active in [false, true] {
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let expected = if active && Rect::new(214, 114, 2, 16).contains(x, y) {
                        [175, 70, 36]
                    } else {
                        pixel(0, active, x, y)
                    };
                    assert_eq!(e.pixel(active, x, y), expected);
                }
            }
        }
    }

    #[test]
    fn backspace_distinguishes_wrap_from_enter_after_full_line() {
        let mut e = Editor::default();
        for ch in *b"Meet at the pier" {
            e.edit(ch).unwrap();
        }
        let end = Rect::new(226, 42, 2, 16);
        assert_eq!(e.caret(), end);
        e.edit(b'M').unwrap();
        assert_eq!(e.caret(), Rect::new(46, 78, 2, 16));
        assert_eq!(e.pixel(false, 36, 79), [56, 47, 53]);
        e.edit(8).unwrap();
        assert_eq!(e.caret(), end);
        assert_eq!(e.pixel(true, 36, 79), [255, 249, 225]);
        e.edit(10).unwrap();
        e.edit(b' ').unwrap();
        e.edit(8).unwrap();
        assert_eq!(e.caret(), Rect::new(34, 78, 2, 16));
        e.edit(8).unwrap();
        assert_eq!(e.caret(), end);
    }

    #[test]
    fn editor_stops_at_both_ends_and_ignores_non_printing_bytes() {
        let mut e = Editor::default();
        for ch in [0, 8, 9, 13, 31, 127, 128, 255] {
            assert_eq!(e.edit(ch), None);
        }
        for _ in 0..48 {
            e.edit(b'~').unwrap();
        }
        assert_eq!(e.edit(b'!'), None);
        assert_eq!(e.edit(10), None);
        assert_eq!(e.caret(), Rect::new(226, 114, 2, 16));
        for _ in 0..48 {
            e.edit(8).unwrap();
        }
        assert_eq!(e.edit(8), None);
        e.edit(10).unwrap();
        e.edit(10).unwrap();
        assert_eq!(e.edit(10), None);
        assert_eq!(e.caret(), Rect::new(34, 114, 2, 16));
    }

    #[test]
    fn title_excludes_frame_and_divider() {
        for (x, y) in [(2, 2), (245, 29)] {
            assert!(title(x, y));
        }
        for (x, y) in [(1, 2), (246, 29), (2, 1), (245, 30), (0, 143), (247, 143)] {
            assert!(!title(x, y));
            for (index, frame) in FRAME.iter().enumerate() {
                assert_eq!(pixel(index, false, x, y), *frame);
            }
        }
    }

    #[test]
    fn distinct_frames_and_bodies_only_title_changes_on_focus() {
        for (x, y) in [(0, 0), (2, 2), (2, 32)] {
            assert_ne!(pixel(0, false, x, y), pixel(1, false, x, y));
        }
        for i in 0..2 {
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    assert_eq!(pixel(i, true, x, y) != pixel(i, false, x, y), title(x, y));
                }
            }
        }
        assert_ne!(pixel(0, false, 36, 43), pixel(0, false, 35, 43));
        assert_ne!(palette(49, 70), palette(50, 70));
        assert_ne!(palette(18, 70), palette(229, 125));
    }
}
