//! Recompose damaged pixels from layer content, never from the framebuffer.
use crate::drawing::{Rect, Rgb, Target};

/// IDs are original array indices. Every method taking an ID requires `id < N`.
pub struct Layers<const N: usize> {
    bounds: [Rect; N],
    visible: [bool; N],
    order: [usize; N],
}

impl<const N: usize> Layers<N> {
    /// All layers start visible, ordered back to front.
    pub fn new(bounds: [Rect; N]) -> Self {
        Self {
            bounds,
            visible: [true; N],
            order: core::array::from_fn(|id| id),
        }
    }

    pub fn bounds(&self, id: usize) -> Rect {
        self.bounds[id]
    }

    /// Hit testing follows the same visible stack as compositing.
    pub(crate) fn front_to_back(&self) -> impl Iterator<Item = usize> + '_ {
        self.order
            .iter()
            .rev()
            .copied()
            .filter(|&id| self.visible[id])
    }

    pub fn set_visible(&mut self, id: usize, visible: bool) -> Rect {
        if self.visible[id] == visible {
            return Rect::new(0, 0, 0, 0);
        }
        self.visible[id] = visible;
        self.bounds[id]
    }

    /// Move to the front even if hidden; only visible order changes need repainting.
    pub fn raise(&mut self, id: usize) -> Rect {
        let i = self.order.iter().position(|&layer| layer == id).unwrap();
        let changed = self.visible[id] && self.order[i + 1..].iter().any(|&j| self.visible[j]);
        self.order[i..].rotate_left(1);
        if changed {
            self.bounds[id]
        } else {
            Rect::new(0, 0, 0, 0)
        }
    }

    /// Keep old and new damage separate. Content changes invalidate bounds separately.
    pub fn move_to(&mut self, id: usize, x: usize, y: usize) -> [Rect; 2] {
        let old = self.bounds[id];
        self.bounds[id] = Rect { x, y, ..old };
        if self.visible[id] && old != self.bounds[id] {
            [old, self.bounds[id]]
        } else {
            [Rect::new(0, 0, 0, 0); 2]
        }
    }

    /// Sample by ID and local coordinates, falling through transparent pixels.
    pub fn paint(
        &self,
        target: &mut impl Target,
        dirty: Rect,
        sample: impl Fn(usize, usize, usize) -> Option<Rgb>,
    ) {
        let (width, height) = target.resolution();
        let Some(area) = dirty.intersection(Rect::new(0, 0, width, height)) else {
            return;
        };
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                let color = self.front_to_back().find_map(|id| {
                    let r = self.bounds[id];
                    if r.contains(x, y) {
                        sample(id, x - r.x, y - r.y)
                    } else {
                        None
                    }
                });
                target.put(x, y, color.unwrap_or([0; 3]));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 16;
    const H: usize = 5;

    #[derive(Default)]
    struct Screen {
        pixels: [[Rgb; W]; H],
        writes: [[usize; W]; H],
    }

    impl Target for Screen {
        fn resolution(&self) -> (usize, usize) {
            (W, H)
        }

        fn put(&mut self, x: usize, y: usize, color: Rgb) {
            self.writes[y][x] += 1;
            self.pixels[y][x] = color;
        }
    }

    fn sample(id: usize, x: usize, y: usize) -> Option<Rgb> {
        (id != 1 || (x, y) != (1, 1)).then_some([id as u8 + 1, x as u8, y as u8])
    }

    // Reference: draw the supplied visible stack back to front onto fresh black.
    fn check(layers: &Layers<3>, screen: &mut Screen, damage: &[Rect], stack: &[(usize, Rect)]) {
        screen.writes = [[0; W]; H];
        for &r in damage {
            layers.paint(screen, r, sample);
        }
        let mut expected = [[[0; 3]; W]; H];
        for &(id, r) in stack {
            for dy in 0..r.height.min(H.saturating_sub(r.y)) {
                for dx in 0..r.width.min(W.saturating_sub(r.x)) {
                    if let Some(color) = sample(id, dx, dy) {
                        expected[r.y + dy][r.x + dx] = color;
                    }
                }
            }
        }
        assert_eq!(screen.pixels, expected);
        for (y, row) in screen.writes.iter().enumerate() {
            for (x, &count) in row.iter().enumerate() {
                assert_eq!(count, damage.iter().filter(|r| r.contains(x, y)).count());
            }
        }
    }

    #[test]
    fn incremental_damage_matches_full_redraw() {
        let a = Rect::new(0, 0, 6, 4);
        let b = Rect::new(1, 1, 4, 3);
        let c = Rect::new(3, 2, 5, 3);
        let mut layers = Layers::new([a, b, c]);
        let mut screen = Screen::default();
        let initial = [(0, a), (1, b), (2, c)];
        check(&layers, &mut screen, &[Rect::new(0, 0, W, H)], &initial);
        assert_eq!(screen.pixels[2][2], [1, 2, 2]); // Hole in b.
        let empty = Rect::new(0, 0, 0, 0);
        assert_eq!(layers.raise(2), empty);
        assert_eq!(layers.set_visible(1, true), empty);

        let raised = [(1, b), (2, c), (0, a)];
        let damage = layers.raise(0);
        assert_eq!(damage, a);
        check(&layers, &mut screen, &[damage], &raised);
        let damage = layers.set_visible(0, false);
        assert_eq!(damage, a);
        assert_eq!(layers.set_visible(0, false), empty);
        check(&layers, &mut screen, &[damage], &raised[..2]);
        let damage = layers.set_visible(0, true);
        check(&layers, &mut screen, &[damage], &raised);

        let moved = Rect::new(13, 3, 6, 4);
        let damage = layers.move_to(0, 13, 3);
        assert_eq!(damage, [a, moved]);
        assert_eq!(layers.bounds(0), moved);
        check(&layers, &mut screen, &damage, &[(1, b), (2, c), (0, moved)]);
        assert_eq!(screen.pixels[2][2], [0; 3]);
        assert_eq!(layers.move_to(0, 13, 3), [empty; 2]);
        let damage = layers.set_visible(0, false);
        check(&layers, &mut screen, &[damage], &raised[..2]);
        assert_eq!(layers.move_to(0, 0, 0), [empty; 2]);
        let damage = layers.set_visible(0, true);
        check(&layers, &mut screen, &[damage], &raised);
    }

    #[test]
    fn saturating_edges_and_empty_stack() {
        let m = usize::MAX;
        let mut screen = Screen::default();
        let giant = Rect::new(W - 3, H - 3, m, m);
        let far = Rect::new(m - 1, m - 1, 8, 8);
        let layers = Layers::new([giant, far, far]);
        let dirty = Rect::new(W - 2, H - 2, m, m);
        layers.paint(&mut screen, dirty, sample);
        layers.paint(&mut screen, far, |_, _, _| panic!());
        for (y, row) in screen.writes.iter().enumerate() {
            for (x, &count) in row.iter().enumerate() {
                assert_eq!(count, usize::from(x >= W - 2 && y >= H - 2));
            }
        }
        assert_eq!(screen.pixels[H - 1][W - 1], [1, 2, 2]);
        Layers::new([]).paint(&mut screen, dirty, |_, _, _| panic!());
        assert_eq!(screen.pixels, [[[0; 3]; W]; H]);
    }
}
