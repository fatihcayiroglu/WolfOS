//! The desktop's software pointer: an arrow drawn over the composed screen
//! when it is shown, never into the compositor's own pixels, so moving it
//! repaints only the two small areas it left and entered.
//!
//! At any other scale than its own its outline is drawn, smoothed, instead of
//! larger squares (ADR-0445).
//!
//! Pure: no devices. The hot spot is the arrow's tip, its top-left pixel.

use wolfos_model::comfort::Ink;
use wolfos_model::paint::mix;

pub const WIDTH: u32 = 11;
pub const HEIGHT: u32 = 17;

/// `#` outline, `o` fill, space shows the screen beneath.
const SHAPE: [&[u8; WIDTH as usize]; HEIGHT as usize] = [
    b"#          ",
    b"##         ",
    b"#o#        ",
    b"#oo#       ",
    b"#ooo#      ",
    b"#oooo#     ",
    b"#ooooo#    ",
    b"#oooooo#   ",
    b"#ooooooo#  ",
    b"#oooooooo# ",
    b"#ooooo#####",
    b"#oo#oo#    ",
    b"#o# #oo#   ",
    b"##  #oo#   ",
    b"#    #oo#  ",
    b"     #oo#  ",
    b"      ##   ",
];

/// Whether the arrow's pixel at (`col`, `row`) from its tip is of its fill or
/// of its outline, if it covers it.
fn pixel(col: u32, row: u32) -> Option<bool> {
    match SHAPE.get(row as usize)?.get(col as usize)? {
        b'#' => Some(false),
        b'o' => Some(true),
        _ => None,
    }
}

/// A screen area: x, y, width, height.
pub type Area = (u32, u32, u32, u32);

/// The part of a `width` x `height` screen the arrow covers with its tip
/// at (`x`, `y`) and `size` percent of its own; the tip is always on the screen.
pub fn area(x: u32, y: u32, width: u32, height: u32, size: u16) -> Option<Area> {
    if x >= width || y >= height {
        return None;
    }
    let length = |units: u32| (units * u32::from(size)).div_ceil(100);
    Some((x, y, length(WIDTH).min(width - x), length(HEIGHT).min(height - y)))
}

/// The units whose pixels it may touch: where units and pixels don't line up,
/// it ends in part of one more than `area` has.
pub fn reach((x, y, w, h): Area, width: u32, height: u32) -> Area {
    (x, y, (w + 1).min(width - x), (h + 1).min(height - y))
}

/// The smallest area holding both, for one repaint when they overlap.
pub fn union(a: Area, b: Area) -> Area {
    let x = a.0.min(b.0);
    let y = a.1.min(b.1);
    let right = (a.0 + a.2).max(b.0 + b.2);
    let bottom = (a.1 + a.3).max(b.1 + b.3);
    (x, y, right - x, bottom - y)
}

/// Whether two areas share a pixel.
pub fn overlap(a: Area, b: Area) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// The arrow's edge and, inside it, its fill, in tenths of a unit from the
/// tip: what `SHAPE` stands for where a unit has more pixels than one.
const EDGE: [(i32, i32); 7] = [(0, 0), (110, 110), (66, 110), (94, 160), (62, 170), (40, 122), (0, 160)];
const INSIDE: [(i32, i32); 7] = [(10, 25), (86, 100), (50, 100), (80, 155), (68, 160), (43, 104), (10, 136)];
/// The largest it is drawn, in percent, and its pixels then: twice its size
/// at the largest scale (ADR-0458).
const MOST: u32 = 800;
const PIXELS: usize = (WIDTH * MOST / 100 * HEIGHT * MOST / 100) as usize;

/// The arrow at one screen's scale.
pub struct Arrow {
    width: u32,
    height: u32,
    /// Its fill and its outline.
    ink: (u32, u32),
    /// How much of each pixel the edge covers, and the fill, in 255ths.
    cover: [[u8; 2]; PIXELS],
}

impl Arrow {
    /// Nothing yet.
    pub const fn new() -> Self {
        Self { width: 0, height: 0, ink: Ink::White.colours(), cover: [[0; 2]; PIXELS] }
    }

    /// Work it out for the screen's `scale` and the pointer's own `size`, both
    /// in percent. Together they can be more than either's type holds.
    pub fn shape(&mut self, scale: u16, size: u16, ink: Ink) {
        self.ink = ink.colours();
        let percent = (u32::from(scale) * u32::from(size) / 100).clamp(1, MOST);
        let length = |units: u32| (units * percent).div_ceil(100);
        (self.width, self.height) = (length(WIDTH), length(HEIGHT));
        for row in 0..self.height {
            for col in 0..self.width {
                self.cover[(row * self.width + col) as usize] = if percent == 100 {
                    match pixel(col, row) {
                        Some(false) => [255, 0],
                        Some(true) => [0, 255],
                        None => [0, 0],
                    }
                } else {
                    [covered(&EDGE, col, row, percent), covered(&INSIDE, col, row, percent)]
                };
            }
        }
    }

    /// Draw it with its tip at `tip` over a tile, `width` pixels to a row,
    /// whose corner is at `corner` of the screen.
    pub fn draw(&self, tile: &mut [u32], corner: (i32, i32), width: u32, tip: (i32, i32)) {
        if width == 0 {
            return;
        }
        for (y, line) in (corner.1..).zip(tile.chunks_exact_mut(width as usize)) {
            let Some(row) = y.checked_sub(tip.1).and_then(|row| u32::try_from(row).ok()).filter(|&row| row < self.height) else { continue };
            for col in 0..self.width {
                let at = tip.0 + col as i32 - corner.0;
                let Some(pixel) = usize::try_from(at).ok().and_then(|at| line.get_mut(at)) else { continue };
                let [edge, fill] = self.cover[(row * self.width + col) as usize].map(u32::from);
                *pixel = mix(self.ink.0, mix(self.ink.1, *pixel, edge), fill);
            }
        }
    }
}

/// How much of a pixel lies within `shape`, by sixteen samples.
fn covered(shape: &[(i32, i32)], col: u32, row: u32, percent: u32) -> u8 {
    // A sample stands in eighths of a pixel; both sides of each comparison
    // are in tenths of a unit times 8 * percent / 1000.
    let sample = |pixel: u32, n: u32| i64::from(8 * pixel + 2 * n + 1) * 1000;
    let place = |(x, y): (i32, i32)| (i64::from(x) * 8 * i64::from(percent), i64::from(y) * 8 * i64::from(percent));
    let inside = |n: u32| {
        let (x, y) = (sample(col, n % 4), sample(row, n / 4));
        let mut inside = false;
        for (n, &from) in shape.iter().enumerate() {
            let ((ax, ay), (bx, by)) = (place(from), place(shape[(n + 1) % shape.len()]));
            // Whether the line from here to the right meets this side.
            if (ay > y) != (by > y) && ((bx - ax) * (y - ay) - (x - ax) * (by - ay) > 0) == (by > ay) {
                inside = !inside;
            }
        }
        inside
    };
    ((0..16).filter(|&n| inside(n)).count() * 255 / 16) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILL: u32 = Ink::White.colours().0;
    const OUTLINE: u32 = Ink::White.colours().1;

    #[test]
    fn the_arrow_is_outlined_filled_and_transparent_elsewhere() {
        assert_eq!(pixel(0, 0), Some(false));
        assert_eq!(pixel(1, 0), None);
        assert_eq!(pixel(1, 2), Some(true));
        assert_eq!(pixel(WIDTH, 0), None);
        assert_eq!(pixel(0, HEIGHT), None);
        let mut outline = 0;
        let mut fill = 0;
        for row in 0..HEIGHT {
            // Every row has an outline pixel, so the arrow reads on any colour.
            assert!((0..WIDTH).any(|c| pixel(c, row) == Some(false)), "row {row}");
            for col in 0..WIDTH {
                match pixel(col, row) {
                    Some(false) => outline += 1,
                    Some(true) => fill += 1,
                    _ => {}
                }
            }
        }
        assert!(outline > 20 && fill > 30, "{outline} {fill}");
    }

    #[test]
    fn the_area_is_clipped_at_the_screen_edges() {
        assert_eq!(area(0, 0, 640, 480, 100), Some((0, 0, WIDTH, HEIGHT)));
        assert_eq!(area(635, 470, 640, 480, 100), Some((635, 470, 5, 10)));
        assert_eq!(area(639, 479, 640, 480, 100), Some((639, 479, 1, 1)));
        assert_eq!(area(640, 0, 640, 480, 100), None);
        assert_eq!(area(0, 480, 640, 480, 100), None);
        assert_eq!(area(10, 10, 640, 480, 150), Some((10, 10, 17, 26)));
        assert_eq!(area(620, 470, 640, 480, 200), Some((620, 470, 20, 10)));
    }

    fn drawn(percent: u16, corner: (i32, i32), size: (u32, u32), tip: (i32, i32), under: u32) -> Vec<u32> {
        let mut arrow = Box::new(Arrow::new());
        arrow.shape(percent, 100, Ink::White);
        let mut tile = vec![under; (size.0 * size.1) as usize];
        arrow.draw(&mut tile, corner, size.0, tip);
        tile
    }

    #[test]
    fn it_has_the_colour_chosen() {
        let mut arrow = Box::new(Arrow::new());
        for &(ink, name) in Ink::ALL {
            for percent in [100, 300] {
                arrow.shape(percent, 100, ink);
                let mut tile = vec![0xff40_8020; 40 * 60];
                arrow.draw(&mut tile, (0, 0), 40, (0, 0));
                let (fill, edge) = ink.colours();
                assert!(tile.contains(&fill) && tile.contains(&edge), "{name} at {percent}%");
            }
        }
    }

    #[test]
    fn at_its_own_size_it_is_its_shape() {
        let under = 0xff12_3456;
        // Tiles that hold all of it, and that cut it on every side.
        for corner in [(0, 0), (12, 14), (-3, -2), (30, 30)] {
            let tile = drawn(100, corner, (20, 25), (10, 9), under);
            for (n, &got) in tile.iter().enumerate() {
                let (x, y) = (corner.0 + n as i32 % 20 - 10, corner.1 + n as i32 / 20 - 9);
                let of_arrow = (x >= 0 && y >= 0).then(|| pixel(x as u32, y as u32)).flatten();
                assert_eq!(got, of_arrow.map_or(under, |fill| if fill { FILL } else { OUTLINE }), "{x},{y}");
            }
        }
    }

    #[test]
    fn larger_it_is_smooth_and_stays_in_its_area() {
        let under = 0xff40_8020;
        for percent in [75, 125, 150, 175, 200, 250, 300, 400, 600, 800] {
            let scale = |units: u32| (units * u32::from(percent)).div_ceil(100);
            let (w, h) = (scale(WIDTH), scale(HEIGHT));
            let tile = drawn(percent, (-5, -5), (w + 10, h + 10), (0, 0), under);
            let at = |x: i32, y: i32| tile[((y + 5) as u32 * (w + 10) + (x + 5) as u32) as usize];
            let mut counts = [0u32; 3];
            for y in -5..h as i32 + 5 {
                for x in -5..w as i32 + 5 {
                    let got = at(x, y);
                    assert_eq!(got >> 24, 0xff);
                    if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
                        assert_eq!(got, under, "{percent}: {x},{y}");
                    }
                    counts[if got == OUTLINE { 0 } else if got == FILL { 1 } else if got != under { 2 } else { continue }] += 1;
                }
            }
            // An edge all around the fill, both in the shape's proportions.
            let area = w * h;
            assert!(counts[1] * 100 > area * if percent < 200 { 10 } else { 15 }, "{percent}: {counts:?} of {area}");
            assert!(percent < 150 || counts[0] * 100 > area * 5, "{percent}: {counts:?} of {area}");
            // The left side is straight down from the tip.
            let below = (scale(8)) as i32;
            assert_ne!(at(0, below), under);
            assert_eq!(at(-1, below), under);
        }
    }

    #[test]
    fn a_large_pointer_on_a_fine_screen_is_as_large_as_asked() {
        let mut arrow = Box::new(Arrow::new());
        for (scale, size, percent) in [(100, 100, 100), (75, 150, 112), (400, 150, 600), (400, 200, 800), (800, 200, MOST)] {
            arrow.shape(scale, size, Ink::White);
            assert_eq!((arrow.width, arrow.height), ((WIDTH * percent).div_ceil(100), (HEIGHT * percent).div_ceil(100)), "{scale} {size}");
        }
    }

    #[test]
    fn nothing_of_it_is_left_where_it_was_at_any_scale() {
        use wolfos_model::display_viewport::Viewport;
        for percent in [75, 100, 125, 150, 175, 200, 250, 300, 400] {
            for size in [100, 150, 200] {
                let view = Viewport::scaled(3840, 2160, percent).unwrap();
                let (width, height) = view.logical_size();
                let mut arrow = Box::new(Arrow::new());
                arrow.shape(percent, size, Ink::White);
                for at in 0..8 {
                    let own = area(100 + at, 90 + at, width, height, size).unwrap();
                    let (x, y, w, h) = reach(own, width, height);
                    let painted = |from: u32, length: u32| view.pixel(from as i32)..view.pixel((from + length) as i32);
                    let end = |from: u32, length: u32| view.pixel(from as i32) + length as i32;
                    assert!(end(x, arrow.width) <= painted(x, w).end, "{percent}% {size}% at {x}");
                    assert!(end(y, arrow.height) <= painted(y, h).end, "{percent}% {size}% at {y}");
                }
            }
        }
        assert_eq!(reach((630, 470, 10, 10), 640, 480), (630, 470, 10, 10));
    }

    #[test]
    fn union_and_overlap() {
        let a = (10, 10, WIDTH, HEIGHT);
        let b = (15, 20, WIDTH, HEIGHT);
        assert!(overlap(a, b));
        assert_eq!(union(a, b), (10, 10, 5 + WIDTH, 10 + HEIGHT));
        let far = (100, 100, WIDTH, HEIGHT);
        assert!(!overlap(a, far));
        // Touching edges share no pixel.
        assert!(!overlap(a, (10 + WIDTH, 10, 1, 1)));
        assert_eq!(union(a, a), a);
    }
}
