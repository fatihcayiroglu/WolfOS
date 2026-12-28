//! How a screen shows the desktop: the interface scale, the size of the
//! canvas it leaves, and which of the screen's pixels show which part of it.
//! No allocation, physical mapping, or device writes.
//!
//! The canvas fills the whole screen. Where the scale doesn't divide the
//! screen evenly, its last row and column are partly off it.

pub const MIN_WIDTH: u32 = 640;
pub const MIN_HEIGHT: u32 = 480;
/// The largest canvas: 7680x4320 pixels at 75%.
pub const MAX_WIDTH: u32 = MAX_PHYSICAL_WIDTH * 100 / 75;
pub const MAX_HEIGHT: u32 = MAX_PHYSICAL_HEIGHT * 100 / 75;
/// The largest screen.
pub const MAX_PHYSICAL_WIDTH: u32 = 7680;
pub const MAX_PHYSICAL_HEIGHT: u32 = 4320;
/// The interface scales offered, in percent; `AUTO` picks one by the
/// screen's size and density.
pub const AUTO: u16 = 0;
pub const SCALES: [u16; 10] = [AUTO, 75, 100, 125, 150, 175, 200, 250, 300, 400];

/// A mirrored canvas is shown at any scale between these.
const LEAST_PERCENT: u32 = 8;
const MOST_PERCENT: u32 = 400;
/// The largest scale under the magnifier, with text of twice the size.
const MOST_MAGNIFIED: u32 = 800;

/// Pixels per inch shown at 100%.
const PLAIN_DENSITY: u32 = 96;
/// Densities a screen says it has are believed in this range only.
const DENSITIES: core::ops::RangeInclusive<u32> = 48..=640;
/// The smallest canvas chosen by density, and the one aimed at without one.
const DENSE_CANVAS: (u32, u32) = (960, 540);
const PLAIN_CANVAS: (u32, u32) = (1280, 720);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    width: u32,
    height: u32,
    percent: u32,
}

pub fn logical_valid(width: u32, height: u32) -> bool {
    (MIN_WIDTH..=MAX_WIDTH).contains(&width) && (MIN_HEIGHT..=MAX_HEIGHT).contains(&height)
}

/// A screen's pixels per inch from the size in millimetres it reports, if
/// that can be true: projectors and faulty tables say 0 or nonsense.
pub fn density(pixels: (u32, u32), millimetres: (u32, u32)) -> Option<u32> {
    let one = |pixels: u32, length: u32| (pixels.checked_mul(254)?).checked_div(length.checked_mul(10)?);
    let (across, down) = (one(pixels.0, millimetres.0)?, one(pixels.1, millimetres.1)?);
    // A mode of another shape than the screen's is stretched or has bars.
    // One further off than 4:3 on a 16:9 screen is not this screen's.
    let near = across.abs_diff(down) * 4 <= across.max(down) + 4;
    (near && DENSITIES.contains(&across) && DENSITIES.contains(&down)).then_some((across + down) / 2)
}

/// The scale `AUTO` stands for on a screen of this size, by its density if
/// that is known. Never below 100%, and never one that leaves too small a
/// canvas while a smaller scale leaves a larger one.
pub fn automatic(width: u32, height: u32, density: Option<u32>) -> u16 {
    let leaves = |percent: u16, least: (u32, u32)| {
        let percent = u32::from(percent);
        width * 100 >= least.0 * percent && height * 100 >= least.1 * percent
    };
    let offered = || SCALES.into_iter().filter(|&percent| percent >= 100);
    let best = match density {
        Some(density) => {
            let wanted = density * 100 / PLAIN_DENSITY;
            offered().filter(|&percent| leaves(percent, DENSE_CANVAS))
                .min_by_key(|&percent| (u32::from(percent).abs_diff(wanted), percent))
        }
        None => offered().rfind(|&percent| leaves(percent, PLAIN_CANVAS)),
    };
    // A small screen on its side is too narrow at 100%.
    let stands = width < MIN_WIDTH && leaves(100, (MIN_HEIGHT, MIN_WIDTH));
    best.unwrap_or(if stands { 75 } else { 100 })
}

impl Viewport {
    /// The desktop at `percent` of a pixel per unit, which must not be
    /// `AUTO`. None unless the canvas is then one the desktop can use.
    pub fn scaled(width: u64, height: u64, percent: u16) -> Option<Self> {
        if width > MAX_PHYSICAL_WIDTH.into() || height > MAX_PHYSICAL_HEIGHT.max(MAX_PHYSICAL_WIDTH).into()
            || percent == AUTO || !SCALES.contains(&percent)
        {
            return None;
        }
        let view = Self { width: width as u32, height: height as u32, percent: percent.into() };
        let (lw, lh) = view.logical_size();
        logical_valid(lw, lh).then_some(view)
    }

    /// The desktop as `percent` or, for `AUTO`, the screen's density asks.
    pub fn chosen(width: u64, height: u64, percent: u16, density: Option<u32>) -> Option<Self> {
        let percent = match percent {
            AUTO => automatic(u32::try_from(width).ok()?, u32::try_from(height).ok()?, density),
            percent => percent,
        };
        Self::scaled(width, height, percent)
    }

    /// All of a canvas laid out for another screen, as large as this one has
    /// room for, and how far in it begins to stand in the middle.
    pub fn mirrored((width, height): (u32, u32), canvas: (u32, u32)) -> Option<(Self, (u32, u32))> {
        let percent = |pixels: u32, units: u32| (u64::from(pixels) * 100).checked_div(units.into());
        let percent = percent(width, canvas.0)?.min(percent(height, canvas.1)?).min(MOST_PERCENT.into()) as u32;
        if percent < LEAST_PERCENT || width > MAX_PHYSICAL_WIDTH || height > MAX_PHYSICAL_WIDTH {
            return None;
        }
        let shown = |units: u32, pixels: u32| (units * percent).div_ceil(100).min(pixels);
        let view = Self { width: shown(canvas.0, width), height: shown(canvas.1, height), percent };
        Some((view, ((width - view.width) / 2, (height - view.height) / 2)))
    }

    /// A whole canvas at `percent`, or as large as `most` pixels a side
    /// allow: for a picture of several screens together.
    pub fn whole(canvas: (u32, u32), percent: u16, most: u32) -> Option<Self> {
        let percent = (u64::from(most) * 100).checked_div(canvas.0.max(canvas.1).into())?.min(percent.into()) as u32;
        let shown = |units: u32| (units * percent).div_ceil(100).min(most);
        (percent >= LEAST_PERCENT && canvas.0.min(canvas.1) > 0)
            .then(|| Self { width: shown(canvas.0), height: shown(canvas.1), percent })
    }

    /// The same screen with everything `zoom` percent as large, or as large
    /// as it can be drawn: a part of the canvas then.
    pub fn magnified(self, zoom: u16) -> Self {
        let percent = (self.percent * u32::from(zoom) / 100).min(MOST_MAGNIFIED.max(self.percent));
        Self { percent, ..self }
    }

    /// The same scale on a part of the screen of this many pixels.
    pub fn part(self, width: u32, height: u32) -> Self {
        Self { width, height, ..self }
    }

    /// The canvas.
    pub fn logical_size(self) -> (u32, u32) {
        // Up to the unit the last pixel shows.
        let units = |pixels: u32| (pixels.saturating_sub(1) * 100 / self.percent) + 1;
        (units(self.width), units(self.height))
    }

    /// The screen's pixels.
    pub fn physical(self) -> Area {
        Area { x: 0, y: 0, width: self.width, height: self.height }
    }

    pub fn percent(self) -> u16 {
        self.percent as u16
    }

    /// The first pixel, across or down, of the unit `at`; it may lie outside
    /// the screen. A shape ends where the next one starts.
    pub fn pixel(self, at: i32) -> i32 {
        let scaled = i64::from(at) * i64::from(self.percent);
        -((-scaled).div_euclid(100)) as i32
    }

    /// The unit that pixel `at` shows.
    pub fn unit(self, at: i32) -> i32 {
        (i64::from(at) * 100).div_euclid(i64::from(self.percent)) as i32
    }

    /// The scale `step` places after `from` among those this screen can show.
    pub fn next_scale(width: u64, height: u64, from: u16, step: i8) -> u16 {
        let count = SCALES.len() as isize;
        let mut at = SCALES.iter().position(|&s| s == from).unwrap_or(0) as isize;
        for _ in 0..count {
            at = (at + isize::from(step.signum())).rem_euclid(count);
            let percent = SCALES[at as usize];
            if percent == AUTO || Self::scaled(width, height, percent).is_some() {
                return percent;
            }
        }
        AUTO
    }

    /// The screen's pixels that show any of a part of the canvas.
    pub fn damage(self, area: Area) -> Option<Area> {
        let (right, bottom) = (area.x.checked_add(area.width)?, area.y.checked_add(area.height)?);
        let (lw, lh) = self.logical_size();
        if area.width == 0 || area.height == 0 || right > lw || bottom > lh {
            return None;
        }
        let x = |at: u32| (self.pixel(at as i32) as u32).min(self.width);
        let y = |at: u32| (self.pixel(at as i32) as u32).min(self.height);
        let (left, top) = (x(area.x), y(area.y));
        let area = Area { x: left, y: top, width: x(right) - left, height: y(bottom) - top };
        // At 75% a single unit can fall between two pixels.
        (area.width != 0 && area.height != 0).then_some(area)
    }

    pub fn source_at(self, x: u32, y: u32) -> Option<(u32, u32)> {
        (x < self.width && y < self.height).then(|| (self.unit(x as i32) as u32, self.unit(y as i32) as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZES: [(u32, u32); 13] = [
        (640, 480), (800, 600), (1024, 768), (1280, 720), (1280, 800), (1366, 768), (1600, 900),
        (1920, 1080), (2560, 1440), (3440, 1440), (3840, 2160), (5120, 2880), (7680, 4320),
    ];

    #[test]
    fn a_screen_on_its_side_has_a_scale_and_a_mirror_shows_the_whole_canvas() {
        for (w, h) in SIZES {
            // The smallest is a unit too narrow on its side at any scale.
            let turned = Viewport::chosen(h.into(), w.into(), AUTO, None);
            assert_eq!(turned.map(|view| (view.physical().width, view.physical().height)), (h > 480).then_some((h, w)));
            // Mirrored on every other size, all of the canvas is there, in
            // the middle, and touches two sides or is as large as it gets.
            for (cw, ch) in SIZES {
                let (view, (x, y)) = Viewport::mirrored((w, h), (cw, ch)).unwrap();
                let shown = view.physical();
                assert!(shown.width <= w && shown.height <= h);
                assert!(shown.width.abs_diff(cw * view.percent as u32 / 100) <= 1 && shown.height.abs_diff(ch * view.percent as u32 / 100) <= 1);
                assert!((w - shown.width) / 2 == x && (h - shown.height) / 2 == y);
                assert!(view.percent == 400 || x <= cw.div_ceil(200) || y <= ch.div_ceil(200), "{w}x{h} {cw}x{ch}");
            }
        }
        assert!(Viewport::mirrored((640, 480), (20_000, 480)).is_none());
        assert!(Viewport::mirrored((640, 480), (0, 480)).is_none());
    }

    #[test]
    fn every_size_and_scale_offered_fills_the_screen() {
        for (w, h) in SIZES {
            assert!(Viewport::scaled(w.into(), h.into(), 100).is_some());
            for percent in &SCALES[1..] {
                let Some(v) = Viewport::scaled(w.into(), h.into(), *percent) else {
                    assert!(w * 100 / u32::from(*percent) < MIN_WIDTH || h * 100 / u32::from(*percent) < MIN_HEIGHT);
                    continue;
                };
                let (lw, lh) = v.logical_size();
                assert!(logical_valid(lw, lh));
                assert_eq!(v.damage(Area { x: 0, y: 0, width: lw, height: lh }), Some(v.physical()));
                assert_eq!(v.physical(), Area { x: 0, y: 0, width: w, height: h });
                assert_eq!(v.source_at(0, 0), Some((0, 0)));
                assert_eq!(v.source_at(w - 1, h - 1).unwrap(), (lw - 1, lh - 1));
                assert_eq!(v.source_at(w, 0), None);
            }
        }
    }

    #[test]
    fn whole_hundreds_are_exact_squares() {
        for (w, h, percent, logical) in [(1920, 1080, 100, (1920, 1080)), (1920, 1080, 150, (1280, 720)),
            (3840, 2160, 200, (1920, 1080)), (7680, 4320, 400, (1920, 1080)), (7680, 4320, 100, (7680, 4320)),
            (3440, 1440, 100, (3440, 1440)), (7680, 4320, 75, (10239, 5759)), (1366, 768, 150, (911, 512)),
            (1080, 1920, 100, (1080, 1920))] {
            let v = Viewport::scaled(w, h, percent).unwrap();
            assert_eq!(v.logical_size(), logical);
            if percent % 100 == 0 {
                let n = u32::from(percent / 100);
                for (x, y) in [(0, 0), (n, n), (w as u32 - 1, h as u32 - 1), (n * 7 + n - 1, n * 5)] {
                    assert_eq!(v.source_at(x, y), Some((x / n, y / n)));
                }
            }
        }
        // Too small a canvas, a scale nobody offers, or no screen at all.
        for (w, h, percent) in [(640, 480, 125), (1280, 720, 200), (1920, 1080, 110), (1920, 1080, AUTO), (639, 480, 100),
            (640, 479, 100), (7681, 4320, 400), (u64::MAX, 1080, 100), (1920, u64::MAX, 100)] {
            assert_eq!(Viewport::scaled(w, h, percent), None, "{w}x{h} {percent}");
        }
    }

    #[test]
    fn automatic_follows_the_density_and_has_a_safe_default() {
        // 24 inches of 1920x1080, 14 of them, 27 of 3840x2160.
        for (size, mm, percent) in [((1920, 1080), (531, 299), 100), ((1920, 1080), (309, 174), 175),
            ((3840, 2160), (597, 336), 175), ((2880, 1800), (302, 189), 250), ((1024, 768), (400, 300), 100),
            // QEMU's screens: 1280x800 at 100 to the inch, whatever the mode.
            ((1280, 800), (325, 203), 100), ((1920, 1080), (325, 203), 150), ((3840, 2160), (325, 203), 300),
            ((7680, 4320), (325, 203), 400), ((800, 600), (325, 203), 100)] {
            let density = density(size, mm);
            assert!(density.is_some());
            assert_eq!(automatic(size.0, size.1, density), percent, "{size:?} {mm:?} {density:?}");
        }
        // What can't be true counts as not known.
        for mm in [(0, 0), (1600, 900), (16, 9), (531, 0), (531, 100), (u32::MAX, u32::MAX)] {
            assert_eq!(density((1920, 1080), mm), None, "{mm:?}");
        }
        assert_eq!(density((3440, 1440), (325, 203)), None, "21:9 on a 16:10 screen");
        assert!(density((3440, 1440), (797, 334)).is_some() && density((1024, 768), (531, 299)).is_some());
        for (w, h) in SIZES {
            for known in [None, Some(48), Some(96), Some(640)] {
                let v = Viewport::chosen(w.into(), h.into(), AUTO, known).unwrap();
                assert!(v.percent() >= 100);
            }
        }
        for (w, h, percent) in [(640, 480, 100), (1280, 800, 100), (1366, 768, 100), (1920, 1080, 150),
            (2560, 1440, 200), (3440, 1440, 200), (3840, 2160, 300), (7680, 4320, 400)] {
            assert_eq!(automatic(w, h, None), percent, "{w}x{h}");
        }
        assert_eq!(Viewport::chosen(1920, 1080, 125, Some(300)), Viewport::scaled(1920, 1080, 125));
    }

    #[test]
    fn stepping_through_the_scales_skips_what_does_not_fit() {
        let offered = |w, h, step| {
            let mut seen = vec![AUTO];
            loop {
                let next = Viewport::next_scale(w, h, *seen.last().unwrap(), step);
                if next == AUTO { return seen }
                seen.push(next);
            }
        };
        assert_eq!(offered(1920, 1080, 1), [AUTO, 75, 100, 125, 150, 175, 200]);
        assert_eq!(offered(1920, 1080, -1), [AUTO, 200, 175, 150, 125, 100, 75]);
        assert_eq!(offered(7680, 4320, 1), SCALES);
        assert_eq!(offered(640, 480, 1), [AUTO, 75, 100]);
        assert_eq!(Viewport::next_scale(1920, 1080, 999, 1), 75);
    }

    #[test]
    fn damage_is_every_pixel_that_shows_the_part() {
        for (w, h, percent) in [(1366, 768, 125), (1920, 1080, 150), (3840, 2160, 175), (1920, 1080, 75), (1080, 1920, 125)] {
            let v = Viewport::scaled(w, h, percent).unwrap();
            let (lw, lh) = v.logical_size();
            for a in [Area { x: 7, y: 11, width: 2, height: 5 }, Area { x: lw - 2, y: lh - 2, width: 2, height: 2 }] {
                let p = v.damage(a).unwrap();
                for y in p.y.saturating_sub(1)..=p.y + p.height {
                    for x in p.x.saturating_sub(1)..=p.x + p.width {
                        let shows = v.source_at(x, y).is_some_and(|(sx, sy)| {
                            (a.x..a.x + a.width).contains(&sx) && (a.y..a.y + a.height).contains(&sy)
                        });
                        assert_eq!(shows, (p.x..p.x + p.width).contains(&x) && (p.y..p.y + p.height).contains(&y));
                    }
                }
            }
            assert_eq!(v.damage(Area { x: u32::MAX, y: 0, width: 2, height: 1 }), None);
            assert_eq!(v.damage(Area { x: 0, y: 0, width: 0, height: 1 }), None);
            assert_eq!(v.damage(Area { x: lw, y: 0, width: 1, height: 1 }), None);
        }
    }
}
