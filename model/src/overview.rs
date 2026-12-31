//! Where a picture of every open window goes when all are shown side by side
//! (ADR-0495): a strip with the desktops, and below it a cell for each window
//! with its name and picture. A cell is as wide as its picture needs, and a
//! row's pictures are as small as the row needs, so a small window beside a
//! large one can still be read (ADR-0625). Whole numbers only, from the corner
//! of what is shown.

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

/// The most windows there are cells for.
const MOST: usize = 16;
/// The narrowest cell: a name can still be read in it.
const NARROW: u32 = 140;

/// Cells for some windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    count: usize,
    cells: [Place; MOST],
    /// Which row each is in.
    rows: [u8; MOST],
    /// How large each picture is; never larger than the window.
    percents: [u8; MOST],
}

/// Some rows of cells below each other, as large as they can be.
struct Rows {
    cells: [Place; MOST],
    rows: [u8; MOST],
    percents: [u8; MOST],
    /// The pixels of all pictures.
    seen: u64,
}

impl Rows {
    fn new((width, height): (u32, u32), sizes: &[(u32, u32)], rows: usize) -> Self {
        let mut made = Self { cells: [(0, 0, 0, 0); MOST], rows: [0; MOST], percents: [100; MOST], seen: 0 };
        let room = height.saturating_sub(STRIP) / rows as u32;
        let high = room.saturating_sub(2 * PAD + NAME);
        let (mut from, mut tall) = (0, [0; MOST]);
        for (row, tall) in tall.iter_mut().enumerate().take(rows) {
            let to = (row + 1) * sizes.len() / rows;
            let own = &sizes[from..to];
            // The highest that all of them still fit beside each other with:
            // only those that are higher get smaller.
            let share = (width / own.len().max(1) as u32).max(1);
            let percent = |&(w, h): &(u32, u32), high: u32| {
                (high * 100 / h.max(1)).min(width.saturating_sub(2 * PAD) * 100 / w.max(1)).clamp(1, 100)
            };
            let wide = |size: &(u32, u32), high: u32| (size.0 * percent(size, high) / 100 + 2 * PAD).max(NARROW.min(share));
            let all = |high: u32| own.iter().map(|size| wide(size, high)).sum::<u32>();
            let (mut fits, mut over) = (0, high + 1);
            while over - fits > 1 {
                let middle = fits + (over - fits) / 2;
                if all(middle) <= width { fits = middle } else { over = middle }
            }
            let crowded = all(fits) > width;
            let all = if crowded { share * own.len() as u32 } else { all(fits) };
            let mut x = width.saturating_sub(all) / 2;
            for (n, size) in own.iter().enumerate() {
                // Where nothing helps, they share the row.
                let cell = if crowded { share } else { wide(size, fits) };
                let percent = percent(size, fits);
                let own = (size.1 * percent / 100 + 2 * PAD + NAME).min(room);
                *tall = (*tall).max(own);
                made.cells[from + n] = (x as i32, 0, cell, own);
                made.rows[from + n] = row as u8;
                made.percents[from + n] = percent as u8;
                made.seen += u64::from(size.0 * percent / 100) * u64::from(size.1 * percent / 100);
                x += cell;
            }
            from = to;
        }
        // The rows are as high as their highest cell, all of them in the
        // middle, and so are the cells in them.
        let mut y = STRIP + (height.saturating_sub(STRIP) - tall[..rows].iter().sum::<u32>()) / 2;
        for (row, tall) in tall.iter().enumerate().take(rows) {
            for cell in &mut made.cells[row * sizes.len() / rows..(row + 1) * sizes.len() / rows] {
                cell.1 = (y + (tall - cell.3) / 2) as i32;
            }
            y += tall;
        }
        made
    }
}

impl Grid {
    /// The one with the most to see of windows of `sizes`, in `width` x
    /// `height` with the strip.
    pub fn new(area: (u32, u32), sizes: &[(u32, u32)]) -> Self {
        let sizes = &sizes[..sizes.len().min(MOST)];
        let best = (1..=sizes.len()).map(|rows| Rows::new(area, sizes, rows)).reduce(|best, next| if next.seen > best.seen { next } else { best });
        best.map_or(Self { count: 0, cells: [(0, 0, 0, 0); MOST], rows: [0; MOST], percents: [100; MOST] }, |best| Self { count: sizes.len(), cells: best.cells, rows: best.rows, percents: best.percents })
    }

    /// The cell of window `n`.
    pub fn cell(&self, n: usize) -> Place {
        self.cells[n]
    }

    /// How large its picture is.
    pub fn percent(&self, n: usize) -> u16 {
        self.percents[n].into()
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
        let small = |size: u32| (size * u32::from(self.percents[n]) / 100).max(1);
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
    /// row to row; up and down go to the one that is nearest.
    pub fn step(&self, n: usize, way: Way) -> usize {
        let last = self.count.saturating_sub(1);
        let middle = |n: usize| 2 * self.cells[n].0 + self.cells[n].2 as i32;
        let near = |row: Option<u8>| {
            let row = row?;
            (0..self.count).filter(|&other| self.rows[other] == row).min_by_key(|&other| (middle(other) - middle(n)).abs())
        };
        let rows = || self.rows[..self.count].iter().copied();
        match way {
            Way::Left => n.saturating_sub(1),
            Way::Right => (n + 1).min(last),
            Way::Up => near(rows().filter(|&row| row < self.rows[n]).max()).unwrap_or(n),
            Way::Down => near(rows().filter(|&row| row > self.rows[n]).min()).unwrap_or(n),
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
            for n in 0..sizes.len() {
                let (cell, picture) = (grid.cell(n), grid.picture(n, sizes[n]));
                assert!((1..=100).contains(&grid.percent(n)));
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
        assert_eq!(Grid::new((1280, 760), &[(600, 360)]).percent(0), 100);
        let two = Grid::new((1000, 1032), &[(1000, 400); 2]);
        assert!(two.cell(0).0 == two.cell(1).0 && two.percent(0) > 95, "{two:?}");
        let two = Grid::new((1280, 760), &[(300, 300); 2]);
        assert_eq!((two.cell(0).1, two.percent(0)), (two.cell(1).1, 100));
        // A small one beside a large one stays readable, and there is no
        // more between them than between any two.
        let two = Grid::new((1280, 760), &[(270, 340), (1276, 650)]);
        let (small, large) = (two.cell(0), two.cell(1));
        assert!(two.percent(0) > two.percent(1) && small.0 + small.2 as i32 == large.0, "{two:?}");
        assert!(two.percent(0) == 100 && two.percent(1) >= 75, "{two:?}");
        // Nothing open is nowhere.
        assert_eq!(Grid::new((1280, 760), &[]).at((600, 300)), None);
    }

    #[test]
    fn the_arrows_reach_every_window() {
        let grid = Grid::new((1280, 760), &[(600, 400); 5]);
        let go = |n, ways: &[Way]| ways.iter().fold(n, |n, &way| grid.step(n, way));
        // Two above, three below them.
        assert!(grid.cell(0).1 == grid.cell(1).1 && grid.cell(2).1 == grid.cell(4).1 && grid.cell(1).1 < grid.cell(2).1, "{grid:?}");
        assert_eq!((go(0, &[Way::Left]), go(0, &[Way::Up]), go(4, &[Way::Right]), go(4, &[Way::Down])), (0, 0, 4, 4));
        assert_eq!((go(1, &[Way::Right]), go(0, &[Way::Down]), go(1, &[Way::Down]), go(4, &[Way::Up]), go(2, &[Way::Up])), (2, 2, 4, 1, 0));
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
