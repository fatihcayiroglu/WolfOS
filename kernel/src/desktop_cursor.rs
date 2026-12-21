//! The desktop's software pointer: an arrow drawn over the composed screen
//! when it is shown, never into the compositor's own pixels, so moving it
//! repaints only the two small areas it left and entered.
//!
//! Pure: no devices. The hot spot is the arrow's tip, its top-left pixel.

pub const WIDTH: u32 = 11;
pub const HEIGHT: u32 = 17;

const OUTLINE: u32 = 0xff00_0000;
const FILL: u32 = 0xffff_ffff;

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

/// The arrow's pixel at (`col`, `row`) from its tip, if it covers it.
pub fn pixel(col: u32, row: u32) -> Option<u32> {
    match SHAPE.get(row as usize)?.get(col as usize)? {
        b'#' => Some(OUTLINE),
        b'o' => Some(FILL),
        _ => None,
    }
}

/// A screen area: x, y, width, height.
pub type Area = (u32, u32, u32, u32);

/// The part of a `width` x `height` screen the arrow covers with its tip
/// at (`x`, `y`); the tip is always on the screen.
pub fn area(x: u32, y: u32, width: u32, height: u32) -> Option<Area> {
    if x >= width || y >= height {
        return None;
    }
    Some((x, y, WIDTH.min(width - x), HEIGHT.min(height - y)))
}

/// What is shown at screen pixel (`px`, `py`): the arrow's pixel with its
/// tip at (`x`, `y`), else the composed one beneath.
pub fn shown(x: u32, y: u32, px: u32, py: u32, beneath: u32) -> u32 {
    match (px.checked_sub(x), py.checked_sub(y)) {
        (Some(col), Some(row)) => pixel(col, row).unwrap_or(beneath),
        _ => beneath,
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrow_is_outlined_filled_and_transparent_elsewhere() {
        assert_eq!(pixel(0, 0), Some(OUTLINE));
        assert_eq!(pixel(1, 0), None);
        assert_eq!(pixel(1, 2), Some(FILL));
        assert_eq!(pixel(WIDTH, 0), None);
        assert_eq!(pixel(0, HEIGHT), None);
        let mut outline = 0;
        let mut fill = 0;
        for row in 0..HEIGHT {
            // Every row has an outline pixel, so the arrow reads on any colour.
            assert!((0..WIDTH).any(|c| pixel(c, row) == Some(OUTLINE)), "row {row}");
            for col in 0..WIDTH {
                match pixel(col, row) {
                    Some(OUTLINE) => outline += 1,
                    Some(FILL) => fill += 1,
                    _ => {}
                }
            }
        }
        assert!(outline > 20 && fill > 30, "{outline} {fill}");
    }

    #[test]
    fn the_area_is_clipped_at_the_screen_edges() {
        assert_eq!(area(0, 0, 640, 480), Some((0, 0, WIDTH, HEIGHT)));
        assert_eq!(area(635, 470, 640, 480), Some((635, 470, 5, 10)));
        assert_eq!(area(639, 479, 640, 480), Some((639, 479, 1, 1)));
        assert_eq!(area(640, 0, 640, 480), None);
        assert_eq!(area(0, 480, 640, 480), None);
    }

    #[test]
    fn shown_keeps_the_screen_outside_the_arrow() {
        let under = 0xff12_3456;
        assert_eq!(shown(10, 10, 10, 10, under), OUTLINE);
        assert_eq!(shown(10, 10, 12, 13, under), FILL);
        assert_eq!(shown(10, 10, 11, 10, under), under);
        assert_eq!(shown(10, 10, 9, 10, under), under);
        assert_eq!(shown(10, 10, 10, 9, under), under);
        assert_eq!(shown(10, 10, 10 + WIDTH, 10, under), under);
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
