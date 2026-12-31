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
        notes(x, y)
    } else {
        palette(x, y)
    }
}

fn notes(x: usize, y: usize) -> Rgb {
    const LINES: [&[u8]; 3] = [b"Meet at the pier", b"before sunset.", b"Bring a camera!"];
    if (23..25).contains(&x) {
        return [239, 164, 143];
    }
    let row = (y - 32) % 36;
    if row == 30 {
        [200, 210, 203]
    } else if LINES
        .get((y - 32) / 36)
        .is_some_and(|line| text(line, 36, 11, x, row))
    {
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
        assert_ne!(notes(36, 43), notes(35, 43));
        assert_ne!(palette(49, 70), palette(50, 70));
        assert_ne!(palette(18, 70), palette(229, 125));
    }
}
