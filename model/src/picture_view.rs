//! Showing part of a picture at any size (ADR-0456): how large it is drawn,
//! which part of it a window has, and its pixels, from rows that are read
//! once from the top. Where it is drawn smaller, each pixel is the mean of
//! those it stands for; where larger, they stay sharp squares.

/// Steps of the magnifying keys, in percent.
pub const STEPS: [u32; 12] = [5, 10, 25, 50, 75, 100, 150, 200, 300, 400, 600, 800];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zoom {
    /// The whole picture, never larger than it is.
    Fit,
    /// So many percent of its size.
    Percent(u32),
}

/// A picture's size in the window, and the window's corner in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub source: (u32, u32),
    pub shown: (u32, u32),
    pub window: (u32, u32),
    pub corner: (u32, u32),
}

fn scaled(value: u32, by: u32, of: u32) -> u32 {
    (u64::from(value) * u64::from(by) / u64::from(of.max(1))).max(1) as u32
}

impl View {
    /// The picture in the middle of the window. No side may be 0.
    pub fn new(source: (u32, u32), window: (u32, u32), zoom: Zoom) -> Self {
        let shown = match zoom {
            Zoom::Percent(percent) => (scaled(source.0, percent, 100), scaled(source.1, percent, 100)),
            Zoom::Fit if source.0 <= window.0 && source.1 <= window.1 => source,
            Zoom::Fit if u64::from(source.0) * u64::from(window.1) >= u64::from(source.1) * u64::from(window.0) => {
                (window.0, scaled(source.1, window.0, source.0))
            }
            Zoom::Fit => (scaled(source.0, window.1, source.1), window.1),
        };
        let middle = |shown: u32, window: u32| shown.saturating_sub(window) / 2;
        Self { source, shown, window, corner: (middle(shown.0, window.0), middle(shown.1, window.1)) }
    }

    /// The same place of the picture in the middle, seen as `next` is.
    pub fn around(&self, next: Self) -> Self {
        let keep = |corner: u32, window: u32, from: u32, to: u32, room: u32| {
            let middle = u64::from(corner) * 2 + u64::from(window.min(from));
            ((middle * u64::from(to) / u64::from(from.max(1))).saturating_sub(room.min(to).into()) / 2) as u32
        };
        let x = keep(self.corner.0, self.window.0, self.shown.0, next.shown.0, next.window.0);
        let y = keep(self.corner.1, self.window.1, self.shown.1, next.shown.1, next.window.1);
        Self { corner: (0, 0), ..next }.moved(x as i32, y as i32)
    }

    /// The window over another part, as far as the picture goes.
    pub fn moved(&self, dx: i32, dy: i32) -> Self {
        let to = |corner: u32, by: i32, shown: u32, window: u32| corner.saturating_add_signed(by).min(shown.saturating_sub(window));
        let corner = (to(self.corner.0, dx, self.shown.0, self.window.0), to(self.corner.1, dy, self.shown.1, self.window.1));
        Self { corner, ..*self }
    }

    /// Whether some of the picture is outside the window.
    pub fn cut(&self) -> bool {
        self.shown.0 > self.window.0 || self.shown.1 > self.window.1
    }

    /// The part of the window the picture covers: its size.
    pub fn part(&self) -> (u32, u32) {
        (self.shown.0.min(self.window.0), self.shown.1.min(self.window.1))
    }

    pub fn percent(&self) -> u32 {
        // Along the longer side, which rounds least.
        let (shown, source) = if self.source.0 >= self.source.1 { (self.shown.0, self.source.0) } else { (self.shown.1, self.source.1) };
        ((u64::from(shown) * 100 + u64::from(source) / 2) / u64::from(source)) as u32
    }

    /// The next step larger or smaller than now.
    pub fn step(&self, larger: bool) -> Zoom {
        let now = self.percent();
        let next = if larger { STEPS.into_iter().find(|&step| step > now) } else { STEPS.into_iter().rev().find(|&step| step < now) };
        Zoom::Percent(next.unwrap_or(STEPS[if larger { STEPS.len() - 1 } else { 0 }]))
    }
}

/// The source pixels that pixel `at` of `shown` stands for.
fn range(at: u32, source: u32, shown: u32) -> (u32, u32) {
    let edge = |at: u32| (u64::from(at) * u64::from(source) / u64::from(shown)) as u32;
    let from = edge(at);
    (from, edge(at + 1).max(from + 1))
}

/// Makes a view's pixels out of the picture's rows.
pub struct Scaler<'a> {
    view: View,
    /// Behind what isn't opaque.
    background: u32,
    sums: &'a mut [[u64; 3]],
    out: &'a mut [u32],
    /// The next row of the window's part.
    row: u32,
}

impl<'a> Scaler<'a> {
    /// `sums` and `out` are room for one row of the view's part.
    pub fn new(view: View, background: u32, sums: &'a mut [[u64; 3]], out: &'a mut [u32]) -> Option<Self> {
        let width = view.part().0 as usize;
        let (sums, out) = (sums.get_mut(..width)?, out.get_mut(..width)?);
        sums.fill([0; 3]);
        Some(Self { view, background, sums, out, row: 0 })
    }

    /// Take the picture's row `y` of 0xAARRGGBB; every row from 0 on in
    /// turn. The rows then finished go to `each`. False once all are.
    pub fn feed(&mut self, y: u32, pixels: &[u32], mut each: impl FnMut(u32, &[u32])) -> bool {
        let (source, shown) = (self.view.source, self.view.shown);
        while self.row < self.view.part().1 {
            let (from, to) = range(self.view.corner.1 + self.row, source.1, shown.1);
            if y < from {
                return true;
            }
            for (x, sums) in (self.view.corner.0..).zip(self.sums.iter_mut()) {
                let (left, right) = range(x, source.0, shown.0);
                for &pixel in pixels.get(left as usize..right as usize).unwrap_or(&[]) {
                    let pixel = over(pixel, self.background);
                    for (sum, shift) in sums.iter_mut().zip([16, 8, 0]) {
                        *sum += u64::from(pixel >> shift & 255);
                    }
                }
            }
            if y + 1 < to {
                return true;
            }
            for ((x, sums), out) in (self.view.corner.0..).zip(self.sums.iter_mut()).zip(self.out.iter_mut()) {
                let (left, right) = range(x, source.0, shown.0);
                let count = u64::from(right - left) * u64::from(to - from);
                let [red, green, blue] = sums.map(|sum| ((sum + count / 2) / count) as u32);
                *out = 0xff00_0000 | red << 16 | green << 8 | blue;
                *sums = [0; 3];
            }
            each(self.row, self.out);
            self.row += 1;
        }
        false
    }
}

/// A pixel over an opaque one.
fn over(pixel: u32, behind: u32) -> u32 {
    let alpha = pixel >> 24;
    if alpha == 255 {
        return pixel;
    }
    let mix = |shift: u32| ((pixel >> shift & 255) * alpha + (behind >> shift & 255) * (255 - alpha) + 127) / 255;
    0xff00_0000 | mix(16) << 16 | mix(8) << 8 | mix(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scale(view: View, background: u32, picture: impl Fn(u32, u32) -> u32) -> Vec<Vec<u32>> {
        let width = view.part().0 as usize;
        let (mut sums, mut out, mut rows) = (vec![[9; 3]; width], vec![0; width], Vec::new());
        let mut scaler = Scaler::new(view, background, &mut sums, &mut out).unwrap();
        let mut more = true;
        for y in 0..view.source.1 {
            let row: Vec<u32> = (0..view.source.0).map(|x| picture(x, y)).collect();
            assert!(more || rows.len() as u32 == view.part().1);
            more = scaler.feed(y, &row, |at, row| {
                assert_eq!(at as usize, rows.len());
                rows.push(row.to_vec());
            });
        }
        assert_eq!((rows.len() as u32, more), (view.part().1, false));
        rows
    }

    #[test]
    fn a_picture_fits_with_its_shape_kept() {
        let fit = |source, window| View::new(source, window, Zoom::Fit).shown;
        assert_eq!(fit((800, 600), (1024, 768)), (800, 600), "never larger than it is");
        assert_eq!(fit((3840, 2160), (1024, 744)), (1024, 576));
        assert_eq!(fit((2160, 3840), (1024, 744)), (418, 744));
        assert_eq!(fit((16384, 1), (1024, 744)), (1024, 1));
        assert_eq!(fit((1, 16384), (1024, 744)), (1, 744));
        for (w, h) in [(1u32, 1u32), (999, 1), (1023, 745), (1025, 743), (16384, 16384), (5000, 3333)] {
            let shown = fit((w, h), (1024, 744));
            assert!(shown.0 <= 1024 && shown.1 <= 744);
            // Within one pixel of the right shape.
            assert!((i64::from(shown.0) * i64::from(h) - i64::from(shown.1) * i64::from(w)).abs() <= i64::from(w.max(h)), "{w}x{h} {shown:?}");
        }
    }

    #[test]
    fn steps_go_through_every_size_and_stop_at_the_ends() {
        let window = (400, 300);
        let mut view = View::new((4000, 3000), window, Zoom::Fit);
        assert_eq!((view.percent(), view.shown), (10, window));
        let mut seen = vec![];
        for _ in 0..14 {
            view = view.around(View::new(view.source, window, view.step(true)));
            seen.push(view.percent());
        }
        assert_eq!(seen, [25, 50, 75, 100, 150, 200, 300, 400, 600, 800, 800, 800, 800, 800]);
        for _ in 0..14 {
            view = view.around(View::new(view.source, window, view.step(false)));
        }
        assert_eq!((view.percent(), view.shown, view.corner, view.cut()), (5, (200, 150), (0, 0), false));
    }

    #[test]
    fn the_middle_stays_and_the_edges_hold() {
        let window = (400, 300);
        let actual = View::new((4000, 3000), window, Zoom::Percent(100));
        assert_eq!(actual.corner, (1800, 1350));
        let twice = actual.moved(200, 150).around(View::new(actual.source, window, Zoom::Percent(200)));
        assert_eq!(twice.corner, (4200, 3150), "2200, 1650 is the middle still");
        assert_eq!(actual.moved(-9999, 9999).corner, (0, 2700));
        assert_eq!(actual.moved(i32::MAX, i32::MIN).corner, (3600, 0));
        assert_eq!(View::new((10, 10), window, Zoom::Fit).moved(5, 5).corner, (0, 0));
    }

    #[test]
    fn smaller_is_the_mean_and_larger_is_sharp() {
        let checks = |x: u32, y: u32| if (x + y).is_multiple_of(2) { 0xff00_0000 } else { 0xffff_ffff };
        let view = View::new((8, 6), (100, 100), Zoom::Percent(50));
        assert_eq!(scale(view, 0, checks), vec![vec![0xff80_8080; 4]; 3]);
        // Each pixel once, whatever the ratio: the mean of all stays.
        let view = View::new((1000, 700), (333, 233), Zoom::Fit);
        let rows = scale(view, 0, |x, y| 0xff00_0000 | (x * 255 / 999) << 16 | (y * 255 / 699) << 8);
        let mean = |shift: u32| rows.iter().flatten().map(|p| p >> shift & 255).sum::<u32>() / (333 * 233);
        assert!((126..=128).contains(&mean(16)) && (126..=128).contains(&mean(8)));
        let name = |x: u32, y: u32| 0xff00_0000 | x << 8 | y;
        let view = View::new((4, 3), (100, 100), Zoom::Percent(300));
        for (y, row) in scale(view, 0, name).iter().enumerate() {
            for (x, &pixel) in row.iter().enumerate() {
                assert_eq!(pixel, name(x as u32 / 3, y as u32 / 3));
            }
        }
    }

    #[test]
    fn only_the_windows_part_is_made() {
        let name = |x: u32, y: u32| 0xff00_0000 | x << 12 | y;
        let view = View::new((300, 200), (40, 30), Zoom::Percent(100)).moved(7, -3);
        let rows = scale(view, 0, name);
        assert_eq!((rows.len(), rows[0].len()), (30, 40));
        assert_eq!((rows[0][0], rows[29][39]), (name(137, 82), name(176, 111)));
        let room = &mut [[0; 3]; 39];
        assert!(Scaler::new(view, 0, room, &mut [0; 40]).is_none());
    }

    #[test]
    fn what_is_clear_shows_the_background() {
        let view = View::new((3, 1), (9, 9), Zoom::Fit);
        let rows = scale(view, 0xff10_2030, |x, _| [0x00ff_ffff, 0x80ff_ffff, 0xff01_0203][x as usize]);
        assert_eq!(rows[0], [0xff10_2030, 0xff88_9098, 0xff01_0203]);
    }
}
