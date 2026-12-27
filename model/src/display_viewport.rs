//! Bounded WolfDesktop logical canvas and aspect-preserving framebuffer
//! presentation. No allocations, physical mapping, or device mode writes.
//! A damage rectangle uses the same integer transform as a full repaint.

pub const MIN_WIDTH: u32 = 640;
pub const MIN_HEIGHT: u32 = 480;
/// The largest canvas: the windows' buffers are this large.
pub const MAX_WIDTH: u32 = 1920;
pub const MAX_HEIGHT: u32 = 1080;
/// The largest canvas chosen without being asked.
const AUTO_WIDTH: u32 = 1280;
const AUTO_HEIGHT: u32 = 720;
/// The interface scales offered, in percent; `AUTO` picks the canvas by the
/// screen's size.
pub const AUTO: u16 = 0;
pub const SCALES: [u16; 9] = [AUTO, 100, 125, 150, 175, 200, 250, 300, 400];
const MAX_PHYSICAL_SIDE: u64 = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Viewport {
    logical_width: u32,
    logical_height: u32,
    physical: Area,
}

pub fn logical_valid(width: u32, height: u32) -> bool {
    (MIN_WIDTH..=MAX_WIDTH).contains(&width) && (MIN_HEIGHT..=MAX_HEIGHT).contains(&height)
}

impl Viewport {
    pub fn logical_size(self) -> (u32, u32) { (self.logical_width, self.logical_height) }
    pub fn physical(self) -> Area { self.physical }

    pub fn for_screen(width: u64, height: u64) -> Option<Self> {
        if width < u64::from(MIN_WIDTH) || height < u64::from(MIN_HEIGHT)
            || width > MAX_PHYSICAL_SIDE || height > MAX_PHYSICAL_SIDE
        {
            return None;
        }
        let (w, h) = (width as u32, height as u32);
        // Preserve the established default BIOS and UEFI boot desktop/pointer
        // contracts, including the unscaled surrounding area. Other modes
        // use the largest bounded aspect-fit canvas.
        if matches!((w, h), (1024, 768) | (1280, 800)) {
            return Some(Self {
                logical_width: 800,
                logical_height: 600,
                physical: Area { x: (w - 800) / 2, y: (h - 600) / 2, width: 800, height: 600 },
            });
        }
        let (lw, lh) = if w <= AUTO_WIDTH && h <= AUTO_HEIGHT {
            (w, h)
        } else if w * AUTO_HEIGHT >= h * AUTO_WIDTH {
            (AUTO_WIDTH.min(w), (h * AUTO_WIDTH / w).clamp(MIN_HEIGHT, AUTO_HEIGHT).min(h))
        } else {
            ((w * AUTO_HEIGHT / h).clamp(MIN_WIDTH, AUTO_WIDTH).min(w), AUTO_HEIGHT.min(h))
        };
        // The minimum logical UI fits even extreme aspect ratios; fit the
        // output without stretching, leaving only necessary letterboxing.
        let (pw, ph) = if w * lh >= h * lw {
            (h * lw / lh, h)
        } else {
            (w, w * lh / lw)
        };
        Some(Self {
            logical_width: lw,
            logical_height: lh,
            physical: Area { x: (w - pw) / 2, y: (h - ph) / 2, width: pw, height: ph },
        })
    }

    /// The desktop at `percent` of a pixel per pixel, or as `for_screen`
    /// chooses for `AUTO`. None unless the canvas is then one the desktop can
    /// draw. Whole hundreds show every pixel as an exact square.
    pub fn scaled(width: u64, height: u64, percent: u16) -> Option<Self> {
        if percent == AUTO {
            return Self::for_screen(width, height);
        }
        if width > MAX_PHYSICAL_SIDE || height > MAX_PHYSICAL_SIDE || !SCALES.contains(&percent) {
            return None;
        }
        let (w, h, percent) = (width as u32, height as u32, u32::from(percent));
        let (lw, lh) = (w * 100 / percent, h * 100 / percent);
        if !logical_valid(lw, lh) {
            return None;
        }
        let (pw, ph) = (lw * percent / 100, lh * percent / 100);
        Some(Self {
            logical_width: lw,
            logical_height: lh,
            physical: Area { x: (w - pw) / 2, y: (h - ph) / 2, width: pw, height: ph },
        })
    }

    /// The scale `step` places after `from` among those this screen can show.
    pub fn next_scale(width: u64, height: u64, from: u16, step: i8) -> u16 {
        let count = SCALES.len() as isize;
        let mut at = SCALES.iter().position(|&s| s == from).unwrap_or(0) as isize;
        for _ in 0..count {
            at = (at + isize::from(step.signum())).rem_euclid(count);
            if Self::scaled(width, height, SCALES[at as usize]).is_some() {
                return SCALES[at as usize];
            }
        }
        AUTO
    }

    pub fn damage(self, area: Area) -> Option<Area> {
        let (right, bottom) = (area.x.checked_add(area.width)?, area.y.checked_add(area.height)?);
        if area.width == 0 || area.height == 0 || right > self.logical_width || bottom > self.logical_height {
            return None;
        }
        let p = self.physical;
        // Nearest-neighbor inverse mapping uses floor; the exact matching
        // boundary for a logical start (or exclusive end) is ceil.
        let map_x = |x: u32| (x * p.width).div_ceil(self.logical_width) + p.x;
        let map_y = |y: u32| (y * p.height).div_ceil(self.logical_height) + p.y;
        let (x, y) = (map_x(area.x), map_y(area.y));
        Some(Area { x, y, width: map_x(right) - x, height: map_y(bottom) - y })
    }

    pub fn source_at(self, x: u32, y: u32) -> Option<(u32, u32)> {
        let p = self.physical;
        let (x, y) = (x.checked_sub(p.x)?, y.checked_sub(p.y)?);
        if x >= p.width || y >= p.height { return None; }
        Some((x * self.logical_width / p.width, y * self.logical_height / p.height))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_native_modes_fit_and_high_modes_keep_readable_logical_pixels() {
        for (w,h,lw,lh) in [(640,480,640,480),(800,600,800,600),(1024,768,800,600),(1280,800,800,600),
            (1280,720,1280,720),(1920,1080,1280,720),(2560,1440,1280,720),
            (3840,2160,1280,720),(5120,2880,1280,720),(7680,4320,1280,720)] {
            let v = Viewport::for_screen(w,h).unwrap();
            assert_eq!((v.logical_width,v.logical_height),(lw,lh));
            if (w,h) != (1024,768) && (w,h) != (1280,800) {
                assert_eq!(v.physical,Area{x:0,y:0,width:w as u32,height:h as u32});
            }
            assert!(logical_valid(lw,lh));
            if (w,h) == (1280,800) {
                assert_eq!(v.physical,Area{x:240,y:100,width:800,height:600});
            }
        }
        for (w,h) in [(639,480),(640,479),(8193,4320),(u64::MAX,1080)] {
            assert_eq!(Viewport::for_screen(w,h),None);
        }
    }

    #[test]
    fn chosen_scales_are_exact_or_refused() {
        for (w, h, percent, logical) in [(1920, 1080, 100, (1920, 1080)), (1920, 1080, 150, (1280, 720)),
            (3840, 2160, 200, (1920, 1080)), (7680, 4320, 400, (1920, 1080)), (2560, 1440, 200, (1280, 720)),
            (1280, 800, 100, (1280, 800)), (800, 600, 125, (640, 480)), (1366, 768, 150, (910, 512))] {
            let v = Viewport::scaled(w, h, percent).unwrap();
            assert_eq!(v.logical_size(), logical);
            let p = v.physical();
            assert!(u64::from(p.x + p.width) <= w && u64::from(p.y + p.height) <= h);
            assert!(w - u64::from(p.width) < 5 && h - u64::from(p.height) < 5, "no border beyond a rounded pixel");
            if percent % 100 == 0 {
                let n = u32::from(percent / 100);
                for (x, y) in [(0, 0), (n, n), (p.width - 1, p.height - 1), (n * 7 + n - 1, n * 5)] {
                    assert_eq!(v.source_at(p.x + x, p.y + y), Some((x / n, y / n)));
                }
            }
        }
        // Too large a canvas, too small a one, or a scale nobody offers.
        for (w, h, percent) in [(2560, 1440, 100), (3840, 2160, 175), (640, 480, 125), (1280, 720, 200), (1920, 1080, 110),
            (8193, 4320, 400), (u64::MAX, 1080, 100)] {
            assert_eq!(Viewport::scaled(w, h, percent), None, "{w}x{h} {percent}");
        }
        assert_eq!(Viewport::scaled(1280, 800, AUTO), Viewport::for_screen(1280, 800));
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
        assert_eq!(offered(1920, 1080, 1), [AUTO, 100, 125, 150, 175, 200]);
        assert_eq!(offered(1920, 1080, -1), [AUTO, 200, 175, 150, 125, 100]);
        assert_eq!(offered(3840, 2160, 1), [AUTO, 200, 250, 300, 400]);
        assert_eq!(offered(640, 480, 1), [AUTO, 100]);
        assert_eq!(Viewport::next_scale(1920, 1080, 999, 1), 100);
    }

    #[test]
    fn extreme_aspects_letterbox_without_distorting_or_leaving_bounds() {
        for (w,h) in [(3440,1440),(5120,1440),(1080,1920),(640,4320),(8192,480)] {
            let v=Viewport::for_screen(w,h).unwrap();
            let p=v.physical;
            assert!(logical_valid(v.logical_width,v.logical_height));
            assert!(p.x+p.width<=w as u32 && p.y+p.height<=h as u32);
            assert!(p.width>=v.logical_width && p.height>=v.logical_height);
            assert_eq!(v.source_at(p.x,p.y),Some((0,0)));
            assert_eq!(v.source_at(p.x+p.width-1,p.y+p.height-1),
                Some((v.logical_width-1,v.logical_height-1)));
            assert_eq!(v.source_at(p.x+p.width,p.y),None);
        }
    }

    #[test]
    fn damage_matches_full_inverse_map_even_at_fractional_scales_and_edges() {
        for (w,h) in [(1366,768),(1920,1080),(3840,2160),(7680,4320),(1080,1920)] {
            let v=Viewport::for_screen(w,h).unwrap();
            let full=Area{x:0,y:0,width:v.logical_width,height:v.logical_height};
            assert_eq!(v.damage(full),Some(v.physical));
            for a in [Area{x:7,y:11,width:2,height:5},
                Area{x:v.logical_width-1,y:v.logical_height-1,width:1,height:1}] {
                let p=v.damage(a).unwrap();
                for y in p.y.saturating_sub(1)..=p.y+p.height {
                    for x in p.x.saturating_sub(1)..=p.x+p.width {
                        let inside = v.source_at(x,y).is_some_and(|(sx,sy)|
                            (a.x..a.x+a.width).contains(&sx) && (a.y..a.y+a.height).contains(&sy));
                        assert_eq!(inside,(p.x..p.x+p.width).contains(&x)&&(p.y..p.y+p.height).contains(&y));
                    }
                }
            }
            assert_eq!(v.damage(Area{x:u32::MAX,y:0,width:2,height:1}),None);
            assert_eq!(v.damage(Area{x:0,y:0,width:0,height:1}),None);
        }
    }
}
