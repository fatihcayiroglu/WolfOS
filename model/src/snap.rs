//! Parts of a screen a window can fill: all of it, a half or a quarter
//! (ADR-0493).

/// Left, top, width and height.
pub type Area = (i32, i32, u32, u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Whole,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// An arrow pressed with Left GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Left,
    Right,
    Up,
    Down,
}

/// What it does to a window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    To(Zone),
    /// Where and as large as it was before.
    Back,
    /// It fills no part: minimise it.
    Aside,
}

impl Zone {
    pub const ALL: [Self; 7] = [Self::Whole, Self::Left, Self::Right, Self::TopLeft, Self::TopRight, Self::BottomLeft, Self::BottomRight];

    /// Whether it ends at the right and at the bottom, where a window that is
    /// smaller stands too.
    pub const fn ends(self) -> (bool, bool) {
        (matches!(self, Self::Right | Self::TopRight | Self::BottomRight), matches!(self, Self::BottomLeft | Self::BottomRight))
    }

    /// The part of `area`. The two halves are all of it.
    pub const fn of(self, (x, y, w, h): Area) -> Area {
        let (right, bottom) = self.ends();
        let (x, w) = match (self, right) {
            (Self::Whole, _) => (x, w),
            (_, false) => (x, w / 2),
            (_, true) => (x + (w / 2) as i32, w - w / 2),
        };
        match (self, bottom) {
            (Self::Whole | Self::Left | Self::Right, _) => (x, y, w, h),
            (_, false) => (x, y, w, h / 2),
            (_, true) => (x, y + (h / 2) as i32, w, h - h / 2),
        }
    }

    /// Whether windows in both parts leave each other alone.
    pub fn beside(self, other: Self) -> bool {
        let ((x, y, w, h), (ox, oy, ow, oh)) = (self.of((0, 0, 2, 2)), other.of((0, 0, 2, 2)));
        x + w as i32 <= ox || ox + ow as i32 <= x || y + h as i32 <= oy || oy + oh as i32 <= y
    }

    /// Where a window goes that is let go with the pointer at (`x`, `y`) of a
    /// screen: at its left and right edges to that half, near their ends to the
    /// quarter, and at the upper edge to all of it. The lower edge has the
    /// taskbar.
    pub fn at((x, y): (i32, i32), (left, top, w, h): Area) -> Option<Self> {
        let (x, y) = (i64::from(x) - i64::from(left), i64::from(y) - i64::from(top));
        let (w, h) = (i64::from(w), i64::from(h));
        if !(0..w).contains(&x) || !(0..h).contains(&y) {
            return None;
        }
        let near = h / 5;
        let side = match x {
            0 => Some(false),
            _ if x == w - 1 => Some(true),
            // Along the upper edge the corners reach as far.
            _ if y == 0 && x < near.min(w / 4) => Some(false),
            _ if y == 0 && x >= w - near.min(w / 4) => Some(true),
            _ => None,
        };
        Some(match (side, y < near, y >= h - near) {
            (None, ..) if y == 0 => Self::Whole,
            (None, ..) => return None,
            (Some(false), true, _) => Self::TopLeft,
            (Some(true), true, _) => Self::TopRight,
            (Some(false), _, true) => Self::BottomLeft,
            (Some(true), _, true) => Self::BottomRight,
            (Some(false), ..) => Self::Left,
            (Some(true), ..) => Self::Right,
        })
    }
}

/// What an arrow does to a window that fills `now`.
pub const fn next(now: Option<Zone>, way: Way) -> Next {
    use Zone::*;
    Next::To(match (way, now) {
        (Way::Left, Some(TopLeft | TopRight)) => TopLeft,
        (Way::Left, Some(BottomLeft | BottomRight)) => BottomLeft,
        (Way::Left, _) => Left,
        (Way::Right, Some(TopLeft | TopRight)) => TopRight,
        (Way::Right, Some(BottomLeft | BottomRight)) => BottomRight,
        (Way::Right, _) => Right,
        (Way::Up, Some(Left)) => TopLeft,
        (Way::Up, Some(Right)) => TopRight,
        (Way::Up, Some(BottomLeft)) => Left,
        (Way::Up, Some(BottomRight)) => Right,
        (Way::Up, _) => Whole,
        (Way::Down, None) => return Next::Aside,
        (Way::Down, Some(Left)) => BottomLeft,
        (Way::Down, Some(Right)) => BottomRight,
        (Way::Down, Some(TopLeft)) => Left,
        (Way::Down, Some(TopRight)) => Right,
        (Way::Down, Some(Whole | BottomLeft | BottomRight)) => return Next::Back,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_beside_each_other_or_not() {
        use Zone::*;
        for zone in Zone::ALL {
            assert!(!zone.beside(zone) && !zone.beside(Whole) && !Whole.beside(zone));
        }
        assert!(Left.beside(Right) && Left.beside(BottomRight) && TopLeft.beside(BottomLeft) && TopLeft.beside(BottomRight));
        assert!(!Left.beside(TopLeft) && !BottomRight.beside(Right));
    }

    #[test]
    fn the_parts_make_up_the_whole() {
        for area in [(0, 32, 1280, 740), (-7, 3, 641, 479), (0, 0, 1, 1)] {
            let cells = |zones: &[Zone]| zones.iter().map(|zone| zone.of(area)).map(|(.., w, h)| u64::from(w) * u64::from(h)).sum::<u64>();
            let all = cells(&[Zone::Whole]);
            assert_eq!(cells(&[Zone::Left, Zone::Right]), all);
            assert_eq!(cells(&[Zone::TopLeft, Zone::TopRight, Zone::BottomLeft, Zone::BottomRight]), all);
            for zone in Zone::ALL {
                let ((x, y, w, h), (right, bottom)) = (zone.of(area), zone.ends());
                assert!(x >= area.0 && y >= area.1);
                assert!(x + w as i32 <= area.0 + area.2 as i32 && y + h as i32 <= area.1 + area.3 as i32);
                assert!(!right || x + w as i32 == area.0 + area.2 as i32);
                assert!(!bottom || y + h as i32 == area.1 + area.3 as i32);
            }
        }
    }

    #[test]
    fn only_the_edges_of_a_screen_take_a_window() {
        let screen = (100, -50, 1000, 500);
        let at = |x, y| Zone::at((100 + x, -50 + y), screen);
        assert_eq!((at(0, 250), at(999, 250), at(500, 0)), (Some(Zone::Left), Some(Zone::Right), Some(Zone::Whole)));
        assert_eq!((at(0, 0), at(0, 99), at(0, 100)), (Some(Zone::TopLeft), Some(Zone::TopLeft), Some(Zone::Left)));
        assert_eq!((at(99, 0), at(100, 0), at(900, 0)), (Some(Zone::TopLeft), Some(Zone::Whole), Some(Zone::TopRight)));
        assert_eq!((at(0, 400), at(999, 499)), (Some(Zone::BottomLeft), Some(Zone::BottomRight)));
        for (x, y) in [(1, 1), (500, 499), (998, 250), (-1, 0), (1000, 0), (0, -1), (0, 500)] {
            assert_eq!(at(x, y), None, "{x},{y}");
        }
        assert_eq!(Zone::at((i32::MIN, i32::MAX), screen), None);
        assert_eq!(Zone::at((0, 0), (0, 0, 0, 0)), None);
    }

    #[test]
    fn the_arrows_reach_every_part_and_lead_back() {
        let ways = [Way::Left, Way::Right, Way::Up, Way::Down];
        let mut found = vec![None];
        let mut at = 0;
        while at < found.len() {
            for way in ways {
                if let Next::To(zone) = next(found[at], way) && !found.contains(&Some(zone)) {
                    found.push(Some(zone));
                }
            }
            at += 1;
        }
        assert_eq!(found.len(), 1 + Zone::ALL.len());
        // Down ends where it began, and only then puts it aside.
        for zone in Zone::ALL {
            let mut now = zone;
            for _ in 0..3 {
                match next(Some(now), Way::Down) {
                    Next::To(zone) => now = zone,
                    Next::Back => break,
                    Next::Aside => panic!("{zone:?}"),
                }
            }
            assert_eq!(next(Some(now), Way::Down), Next::Back, "{zone:?}");
        }
        assert_eq!(next(None, Way::Down), Next::Aside);
    }
}
