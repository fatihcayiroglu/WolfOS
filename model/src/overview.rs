//! Where a picture of every open window goes when all are shown side by side
//! (ADR-0495): a strip with the desktops, and below it a cell for each window
//! with its name and picture. All pictures are equally small. Whole numbers
//! only, from the corner of what is shown.

/// Height of the strip with the desktops.
pub const STRIP: u32 = 32;
/// A desktop's box in it.
pub const BOX: (u32, u32) = (116, 22);
/// Between two of them.
const GAP: u32 = 6;
/// Around a cell's name and picture.
const PAD: u32 = 10;
/// Height of the row with a window's name.
pub const NAME: u32 = 20;

pub type Place = (i32, i32, u32, u32);

/// Whether a point is in it.
pub fn within((x, y, w, h): Place, (px, py): (i32, i32)) -> bool {
    (x..x.saturating_add_unsigned(w)).contains(&px) && (y..y.saturating_add_unsigned(h)).contains(&py)
}

/// The box of desktop `n` of `count`, in the middle of a strip `width` wide.
pub fn space(n: u8, count: u8, width: u32) -> Place {
    let step = (BOX.0 + GAP).min(width / u32::from(count.max(1)));
    let left = (width - (step * u32::from(count)).min(width)) / 2;
    ((left + step * u32::from(n)) as i32, ((STRIP - BOX.1) / 2) as i32, step.saturating_sub(GAP).max(1), BOX.1)
}

pub fn space_at(at: (i32, i32), count: u8, width: u32) -> Option<u8> {
    (0..count).find(|&n| within(space(n, count, width), at))
}

/// Where the button that removes that desktop is, at the end of its box, if
/// the box is wide enough to be gone to beside it.
pub fn closes_space(n: u8, count: u8, width: u32) -> Option<Place> {
    let (x, y, w, h) = space(n, count, width);
    (w >= 2 * h + 8).then_some((x + (w - h) as i32, y, h, h))
}

/// Which way to the next window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// Cells for `count` windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    count: usize,
    cols: usize,
    width: u32,
    cell: (u32, u32),
    /// How large the pictures are; never larger than the windows.
    pub percent: u16,
}

impl Grid {
    /// The one with the largest pictures of windows of `sizes`, in `width` x
    /// `height` with the strip.
    pub fn new((width, height): (u32, u32), sizes: &[(u32, u32)]) -> Self {
        let mut best = Self { count: sizes.len(), cols: 1, width, cell: (width, height.saturating_sub(STRIP)), percent: 0 };
        for cols in (1..=sizes.len()).rev() {
            let cell = (width / cols as u32, height.saturating_sub(STRIP) / sizes.len().div_ceil(cols) as u32);
            let room = (cell.0.saturating_sub(2 * PAD), cell.1.saturating_sub(2 * PAD + NAME));
            let fits = |&(w, h): &(u32, u32)| (room.0 * 100 / w.max(1)).min(room.1 * 100 / h.max(1));
            let percent = sizes.iter().map(fits).min().unwrap_or(100).clamp(1, 100) as u16;
            if percent > best.percent {
                best = Self { cols, cell, percent, ..best };
            }
        }
        best
    }

    /// The cell of window `n`. A last row that is not full is in the middle.
    pub fn cell(&self, n: usize) -> Place {
        let (row, col) = (n / self.cols, n % self.cols);
        let across = (self.count - row * self.cols).min(self.cols) as u32;
        let left = (self.width - across * self.cell.0) / 2;
        ((left + col as u32 * self.cell.0) as i32, (STRIP + row as u32 * self.cell.1) as i32, self.cell.0, self.cell.1)
    }

    /// The card it stands on: a little apart from those beside it.
    pub fn card(&self, n: usize) -> Place {
        let (x, y, w, h) = self.cell(n);
        (x + 4, y + 4, w.saturating_sub(8), h.saturating_sub(8))
    }

    /// Where its name goes: cells of text from here.
    pub fn name(&self, n: usize) -> Place {
        let (x, y, w, _) = self.cell(n);
        (x + PAD as i32, y + PAD as i32, w.saturating_sub(2 * PAD), NAME)
    }

    /// Where the button that closes it is, at the end of its name.
    pub fn close(&self, n: usize) -> Place {
        let (x, y, w, h) = self.name(n);
        (x + w.saturating_sub(h) as i32, y, h.min(w), h)
    }

    /// Where the picture of window `n`, of this size, goes.
    pub fn picture(&self, n: usize, (width, height): (u32, u32)) -> Place {
        let (x, y, w, h) = self.cell(n);
        let small = |size: u32| (size * u32::from(self.percent) / 100).max(1);
        let (pw, ph) = (small(width), small(height));
        let down = h.saturating_sub(NAME + ph) / 2 + NAME;
        (x + (w.saturating_sub(pw) / 2) as i32, y + down as i32, pw, ph)
    }

    /// The window whose cell this is in.
    pub fn at(&self, at: (i32, i32)) -> Option<usize> {
        (0..self.count).find(|&n| within(self.cell(n), at))
    }

    /// Whether this is in the button that closes window `n`.
    pub fn closes(&self, n: usize, at: (i32, i32)) -> bool {
        within(self.close(n), at)
    }

    /// The window beside `n`, or `n` at an edge. Left and right go on from
    /// row to row.
    pub fn step(&self, n: usize, way: Way) -> usize {
        let last = self.count.saturating_sub(1);
        match way {
            Way::Left => n.saturating_sub(1),
            Way::Right => (n + 1).min(last),
            Way::Up => n.checked_sub(self.cols).unwrap_or(n),
            // To the last one if the row below ends before.
            Way::Down if n / self.cols < last / self.cols => (n + self.cols).min(last),
            Way::Down => n,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apart(a: Place, b: Place) -> bool {
        a.0 + a.2 as i32 <= b.0 || b.0 + b.2 as i32 <= a.0 || a.1 + a.3 as i32 <= b.1 || b.1 + b.3 as i32 <= a.1
    }

    fn inside(a: Place, b: Place) -> bool {
        a.0 >= b.0 && a.1 >= b.1 && a.0 + a.2 as i32 <= b.0 + b.2 as i32 && a.1 + a.3 as i32 <= b.1 + b.3 as i32
    }

    #[test]
    fn everything_has_its_own_place() {
        let mut seed = 7u32;
        let mut random = |most: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 8) % most
        };
        for round in 0..2000 {
            let area = (640 + random(7040), 400 + random(3900));
            let sizes: Vec<(u32, u32)> = (0..1 + round % 9).map(|_| (60 + random(area.0), 40 + random(area.1))).collect();
            let grid = Grid::new(area, &sizes);
            assert!((1..=100).contains(&grid.percent));
            for n in 0..sizes.len() {
                let (cell, picture) = (grid.cell(n), grid.picture(n, sizes[n]));
                assert!(inside(cell, (0, STRIP as i32, area.0, area.1 - STRIP)), "{area:?} {sizes:?}");
                assert!(inside(grid.card(n), cell) && inside(picture, grid.card(n)) && inside(grid.name(n), grid.card(n)));
                assert!(inside(picture, cell) && inside(grid.name(n), cell) && inside(grid.close(n), grid.name(n)));
                assert!(apart(picture, grid.name(n)), "{area:?} {sizes:?} {n}");
                assert!((0..n).all(|m| apart(cell, grid.cell(m))));
                assert_eq!(grid.at((picture.0, picture.1)), Some(n));
            }
        }
    }

    #[test]
    fn pictures_are_as_large_as_there_is_room_for() {
        // One is its own size; two wide ones go below each other.
        assert_eq!(Grid::new((1280, 760), &[(600, 360)]).percent, 100);
        let two = Grid::new((1000, 1032), &[(1000, 400); 2]);
        assert_eq!((two.cols, two.percent), (1, 98));
        assert_eq!(Grid::new((1280, 760), &[(300, 300); 2]).cols, 2);
        // Nothing open is nowhere.
        assert_eq!(Grid::new((1280, 760), &[]).at((600, 300)), None);
    }

    #[test]
    fn the_arrows_reach_every_window() {
        let grid = Grid::new((1280, 760), &[(600, 400); 5]);
        assert_eq!(grid.cols, 3);
        let go = |n, ways: &[Way]| ways.iter().fold(n, |n, &way| grid.step(n, way));
        assert_eq!((go(0, &[Way::Left]), go(0, &[Way::Up]), go(4, &[Way::Right]), go(4, &[Way::Down])), (0, 0, 4, 4));
        assert_eq!((go(2, &[Way::Right]), go(0, &[Way::Down]), go(2, &[Way::Down]), go(4, &[Way::Up])), (3, 3, 4, 1));
        let none = Grid::new((1280, 760), &[]);
        for way in [Way::Left, Way::Right, Way::Up, Way::Down] {
            assert_eq!(none.step(0, way), 0);
        }
    }

    #[test]
    fn the_desktops_are_side_by_side() {
        // Eight and the button for more on the narrowest screen.
        assert!((0..9).all(|n| closes_space(n, 9, 640).is_some()));
        for width in [200, 640, 1280, 7680] {
            for n in 0..4 {
                let (x, y, w, h) = space(n, 4, width);
                assert!(inside((x, y, w, h), (0, 0, width, STRIP)));
                assert_eq!(space_at((x + w as i32 / 2, y + h as i32 / 2), 4, width), Some(n));
                let closes = closes_space(n, 4, width);
                assert_eq!(closes.is_some(), width > 200);
                assert!(closes.is_none_or(|place| inside(place, (x, y, w, h)) && !within(place, (x + w as i32 / 2, y + 2))));
            }
            assert_eq!(space_at((0, 0), 4, width), None);
        }
    }
}
