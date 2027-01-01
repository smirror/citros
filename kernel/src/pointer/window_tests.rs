//! Host-only input tests. The fake screen rejects writes outside the expected
//! damage, even if a redundant write would produce the correct final pixels.
extern crate std;

use self::std::{vec, vec::Vec};
use super::*;
use crate::{NOTES, PALETTE};

const W: usize = 800;
const H: usize = 600;
const A: Rect = Rect::new(192, 336, 248, 144);
const B: Rect = Rect::new(360, 408, 248, 144);

struct Screen {
    pixels: Vec<Rgb>,
    allowed: Vec<Rect>,
}

impl Screen {
    fn new() -> Self {
        Self {
            pixels: vec![[32; 3]; W * H],
            allowed: vec![Rect::new(0, 0, W, H)],
        }
    }
}

impl Target for Screen {
    fn resolution(&self) -> (usize, usize) {
        (W, H)
    }

    fn put(&mut self, x: usize, y: usize, color: Rgb) {
        assert!(
            x < W && y < H && self.allowed.iter().any(|r| r.contains(x, y)),
            "unexpected write at {x},{y}"
        );
        self.pixels[y * W + x] = color;
    }
}

fn send(p: &mut Pointer<Screen>, dx: i8, dy: i8, buttons: u8, damage: &[Rect]) {
    let tip = p.desktop.layers.bounds(CURSOR);
    let next = Rect {
        x: (tip.x as i32 + dx as i32).clamp(0, W as i32 - 1) as usize,
        y: (tip.y as i32 + dy as i32).clamp(0, H as i32 - 1) as usize,
        ..tip
    };
    p.target.allowed.clear();
    if tip != next || (buttons != 0) != p.desktop.pressed {
        p.target.allowed.extend([tip, next]);
    }
    p.target.allowed.extend_from_slice(damage);
    p.update(Report { dx, dy, buttons });
    assert_eq!(p.position(), (next.x, next.y));
    assert_eq!(p.target.pixels[next.y * W + next.x], [0; 3]);
    // Permit cursor removal on drop, independent of the last input.
    p.target.allowed.push(next);
}

fn full_redraw(p: &Pointer<Screen>) {
    let mut reference = Screen::new();
    p.desktop.paint(&mut reference, Rect::new(0, 0, W, H));
    assert!(
        p.target.pixels == reference.pixels,
        "stale pixels at {:?}",
        p.position()
    );
}

fn focus_damage() -> [Rect; 3] {
    [
        Rect::new(194, 338, 244, 28),
        Rect::new(362, 410, 244, 28),
        Rect::new(360, 408, 80, 72),
    ]
}

#[test]
fn focus_uses_tip_and_frontmost_hit_not_covered_title() {
    let mut screen = Screen::new();
    let mut d = Desktop::new(&mut screen, |_, _, _| [32; 3]);
    let mut p = Pointer::new(&mut d, &mut screen);
    assert_eq!(p.desktop.layers.bounds(NOTES), A);
    assert_eq!(p.desktop.layers.bounds(PALETTE), B);
    assert_eq!(p.desktop.windows().next(), Some(PALETTE));
    full_redraw(&p);
    // Press above Notes, pass over its title and release in the body.
    send(&mut p, 0, 120, 0, &[]);
    send(&mut p, 0, 120, 1, &[]);
    send(&mut p, 0, 35, 1, &[]);
    send(&mut p, 0, 50, 0, &[]);
    assert_eq!(p.desktop.windows().next(), Some(PALETTE));
    // Right press has no focus effect. Left rising while right is held does.
    send(&mut p, 0, 0, 2, &[]);
    send(&mut p, 0, 0, 3, &focus_damage());
    assert_eq!(p.desktop.windows().next(), Some(NOTES));
    send(&mut p, 120, 20, 1, &[]);
    send(&mut p, 0, 0, 0, &[]);
    // (386,420) now hits Notes body, not the title of Palette underneath.
    send(&mut p, 0, 0, 1, &[]);
    send(&mut p, 100, 0, 1, &[]);
    assert!(p.drag.is_none());
    assert_eq!(p.desktop.windows().next(), Some(NOTES));
    assert_eq!(p.desktop.layers.bounds(NOTES), A);
    full_redraw(&p);
    send(&mut p, 0, 0, 0, &[]);
    send(&mut p, 0, 0, 1, &focus_damage());
    assert_eq!(p.desktop.windows().next(), Some(PALETTE));
    full_redraw(&p);
}

#[test]
fn capture_preserves_offset_across_other_window_and_clamping() {
    let mut screen = Screen::new();
    let mut d = Desktop::new(&mut screen, |_, _, _| [32; 3]);
    let mut p = Pointer::new(&mut d, &mut screen);
    for dy in [100, 100, 75] {
        send(&mut p, 0, dy, 0, &[]);
    }
    // Notes is behind Palette. Press at offset (74,14) and cross Palette.
    send(&mut p, 0, 0, 1, &focus_damage());
    let mut old = A;
    for (dx, dy, x, y) in [
        (120, 70, 312, 406),
        (120, 120, 432, 456),
        (120, 100, 552, 456),
        (120, 100, 552, 456),
        (-20, -20, 552, 456),
        (-110, -120, 542, 445),
    ] {
        let new = Rect { x, y, ..A };
        let dirty = [old, new];
        send(&mut p, dx, dy, 1, if old == new { &[] } else { &dirty });
        assert_eq!(p.desktop.layers.bounds(NOTES), new);
        assert_eq!(p.desktop.layers.bounds(PALETTE), B);
        old = new;
    }
    full_redraw(&p);
    // Release takes effect before movement in the same report. Keeping the
    // right button held must not prolong capture, even with a yellow cursor.
    send(&mut p, -20, -20, 2, &[]);
    assert!(p.drag.is_none());
    assert_eq!(p.desktop.layers.bounds(NOTES), old);
    send(&mut p, -120, -120, 0, &[]);
    assert_eq!(p.desktop.layers.bounds(NOTES), old);
    full_redraw(&p);
}

#[test]
fn layout_preserves_diagnostics_when_the_pair_does_not_fit() {
    for (w, h) in [(415, 600), (800, 447), (0, 0)] {
        assert_eq!(crate::window_bounds(w, h, 232), [Rect::new(0, 0, 0, 0); 2]);
    }
    for (w, h) in [(416, 448), (800, 600), (usize::MAX, usize::MAX)] {
        let [a, b] = crate::window_bounds(w, h, 232);
        assert!(a.y >= 232 && a.intersection(b).is_some());
        assert!(b.x + b.width <= w && b.y + b.height <= h);
    }
}

#[test]
fn editor_damage_tracks_focus_and_typing_during_capture() {
    let mut screen = Screen::new();
    let mut d = Desktop::new(&mut screen, |_, _, _| [32; 3]);
    let mut p = Pointer::new(&mut d, &mut screen);
    let paper = [255, 249, 225];
    let caret = [175, 70, 36];
    let origin = (A.y + 42) * W + A.x + 34;
    assert_eq!(p.target.pixels[origin + W + 2], [56, 47, 53]);
    p.target.allowed = vec![A];
    p.enable_keyboard();
    assert_eq!(p.target.pixels[origin + W + 2], paper);
    assert_eq!(p.target.pixels[origin], paper);
    p.target.allowed.clear();
    p.type_byte(b'X'); // Palette is front.
    for dy in [100, 100, 75] {
        send(&mut p, 0, dy, 0, &[]);
    }
    let mut damage = focus_damage().to_vec();
    damage.push(Rect::new(A.x + 34, A.y + 42, 2, 16));
    send(&mut p, 0, 0, 1, &damage);
    assert_eq!(p.target.pixels[origin], caret);
    full_redraw(&p);
    let moved = Rect::new(132, 286, 248, 144);
    send(&mut p, -60, -50, 1, &[A, moved]);
    p.target.allowed = vec![Rect::new(166, 328, 14, 16)];
    p.type_byte(b'M');
    assert_eq!(p.target.pixels[329 * W + 168], [56, 47, 53]);
    assert_eq!(p.target.pixels[328 * W + 178], caret);
    full_redraw(&p);
    // Keep dragging after the keystroke, returning to the original bounds.
    send(&mut p, 60, 50, 1, &[moved, A]);
    send(&mut p, 120, 70, 0, &[]);
    damage[3].x += 12;
    send(&mut p, 100, 0, 1, &damage);
    assert_eq!(p.target.pixels[origin + 12], paper);
    p.type_byte(8);
    assert_eq!(p.target.pixels[origin + W + 2], [56, 47, 53]);
    full_redraw(&p);
}
