//! WolfDisplay layout (pure, allocation-free, no I/O): where each attached
//! output sits on the one desktop, and what the desktop does when outputs
//! come and go.
//!
//! [`crate::display_multi_connector`] decides which mode each connector
//! runs. This module takes the size each attached output ended up with and
//! arranges the outputs:
//!
//! - **Extended**: one desktop across every output. A new output joins at
//!   the right of the others, top-aligned. An output can be moved anywhere
//!   that keeps the outputs from overlapping and keeps them joined edge to
//!   edge, so the pointer can always reach every output.
//! - **Mirrored**: every output shows the same desktop, as large as the
//!   smallest output on each side, from its top-left corner.
//!
//! The pointer never leaves the outputs: a move that would end between
//! them stops at the edge of the output it started on. A window whose
//! output goes away moves to the primary output, and a window is always
//! placed so that its title bar can be reached.
//!
//! Every change raises the layout's generation, so a compositor that cached
//! anything about the layout knows to look again. This module programs no
//! scanout and proves nothing about real monitors.

/// VirtIO-GPU exposes at most sixteen scanouts, the most of any driver.
pub const MAX_OUTPUTS: usize = 16;
/// The largest side an output may have, in pixels.
pub const MAX_SIDE: u32 = 16384;
/// How much of a window's top edge must stay on an output so the window
/// can still be grabbed and moved.
pub const GRAB: u32 = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayoutError {
    /// Connector index outside `0..MAX_OUTPUTS`.
    InvalidConnector,
    AlreadyPresent,
    Absent,
    /// A side of zero or above [`MAX_SIDE`].
    BadSize,
    /// The move would lay one output over another.
    Overlap,
    /// The move would leave an output that shares no edge with the rest.
    Detached,
    /// The desktop would not fit in `i32` coordinates.
    TooLarge,
    /// Mirrored outputs all show the desktop at its origin.
    Mirrored,
}

impl LayoutError {
    pub const fn label(self) -> &'static str {
        match self {
            Self::InvalidConnector => "invalid_connector",
            Self::AlreadyPresent => "already_present",
            Self::Absent => "absent",
            Self::BadSize => "bad_size",
            Self::Overlap => "overlap",
            Self::Detached => "detached",
            Self::TooLarge => "too_large",
            Self::Mirrored => "mirrored",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrangement {
    Extended,
    Mirrored,
}

/// A rectangle in desktop coordinates; `w` and `h` are never zero for an
/// output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl Rect {
    const fn right(self) -> i64 {
        self.x as i64 + self.w as i64
    }

    const fn bottom(self) -> i64 {
        self.y as i64 + self.h as i64
    }

    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && (x as i64) < self.right() && y >= self.y && (y as i64) < self.bottom()
    }

    const fn overlaps(self, other: Rect) -> bool {
        (self.x as i64) < other.right()
            && (other.x as i64) < self.right()
            && (self.y as i64) < other.bottom()
            && (other.y as i64) < self.bottom()
    }

    /// Whether the two share a stretch of edge longer than one point, so
    /// the pointer can cross from one to the other.
    const fn touches(self, other: Rect) -> bool {
        let side_by_side = (self.right() == other.x as i64 || other.right() == self.x as i64)
            && span(self.y as i64, self.bottom(), other.y as i64, other.bottom()) > 0;
        let stacked = (self.bottom() == other.y as i64 || other.bottom() == self.y as i64)
            && span(self.x as i64, self.right(), other.x as i64, other.right()) > 0;
        side_by_side || stacked
    }

    /// The point of this rectangle nearest to `(x, y)`.
    const fn nearest(self, x: i32, y: i32) -> (i32, i32) {
        let right = (self.right() - 1) as i32;
        let bottom = (self.bottom() - 1) as i32;
        let cx = if x < self.x { self.x } else if x > right { right } else { x };
        let cy = if y < self.y { self.y } else if y > bottom { bottom } else { y };
        (cx, cy)
    }
}

/// Length of the overlap of `[a0, a1)` and `[b0, b1)`.
const fn span(a0: i64, a1: i64, b0: i64, b1: i64) -> i64 {
    let start = if a0 > b0 { a0 } else { b0 };
    let end = if a1 < b1 { a1 } else { b1 };
    end - start
}

/// One attached output and the part of the desktop it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub connector: u8,
    pub area: Rect,
}

/// Where a desktop point falls: the output and the pixel on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OnOutput {
    pub connector: u8,
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Layout {
    sizes: [Option<(u32, u32)>; MAX_OUTPUTS],
    /// Extended placement of each output; unused while mirrored.
    origin: [(i32, i32); MAX_OUTPUTS],
    arrangement: Arrangement,
    primary: Option<u8>,
    generation: u64,
}

impl Layout {
    pub const fn new(arrangement: Arrangement) -> Self {
        Self {
            sizes: [None; MAX_OUTPUTS],
            origin: [(0, 0); MAX_OUTPUTS],
            arrangement,
            primary: None,
            generation: 0,
        }
    }

    pub const fn arrangement(&self) -> Arrangement {
        self.arrangement
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// The output the desktop opens windows on; the first attached until
    /// another is chosen.
    pub const fn primary(&self) -> Option<u8> {
        self.primary
    }

    pub fn count(&self) -> usize {
        self.sizes.iter().filter(|size| size.is_some()).count()
    }

    fn index(connector: u8) -> Result<usize, LayoutError> {
        let index = connector as usize;
        if index < MAX_OUTPUTS { Ok(index) } else { Err(LayoutError::InvalidConnector) }
    }

    /// The part of the desktop `connector` shows.
    pub fn area(&self, connector: u8) -> Option<Rect> {
        let index = Self::index(connector).ok()?;
        let (w, h) = self.sizes[index]?;
        Some(match self.arrangement {
            Arrangement::Extended => {
                let (x, y) = self.origin[index];
                Rect { x, y, w, h }
            }
            Arrangement::Mirrored => {
                let (w, h) = self.mirror_size()?;
                Rect { x: 0, y: 0, w, h }
            }
        })
    }

    /// Every attached output in connector order.
    pub fn outputs(&self) -> impl Iterator<Item = Placed> + '_ {
        (0..MAX_OUTPUTS as u8).filter_map(|connector| {
            self.area(connector).map(|area| Placed { connector, area })
        })
    }

    fn mirror_size(&self) -> Option<(u32, u32)> {
        self.sizes.iter().flatten().fold(None, |least, &(w, h)| match least {
            None => Some((w, h)),
            Some((lw, lh)) => Some((lw.min(w), lh.min(h))),
        })
    }

    /// The smallest rectangle that holds every output, or `None` with no
    /// outputs attached.
    pub fn bounds(&self) -> Option<Rect> {
        let mut outputs = self.outputs();
        let first = outputs.next()?.area;
        let (mut x0, mut y0, mut x1, mut y1) = (first.x as i64, first.y as i64, first.right(), first.bottom());
        for placed in outputs {
            let area = placed.area;
            x0 = x0.min(area.x as i64);
            y0 = y0.min(area.y as i64);
            x1 = x1.max(area.right());
            y1 = y1.max(area.bottom());
        }
        Some(Rect { x: x0 as i32, y: y0 as i32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
    }

    /// Attach `connector` with its active mode's size. Extended, it joins
    /// at the right of the outputs already there, top-aligned.
    pub fn attach(&mut self, connector: u8, width: u32, height: u32) -> Result<Rect, LayoutError> {
        let index = Self::index(connector)?;
        if self.sizes[index].is_some() {
            return Err(LayoutError::AlreadyPresent);
        }
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(LayoutError::BadSize);
        }
        let origin = match self.bounds() {
            None => (0, 0),
            Some(bounds) => {
                let right = bounds.right();
                if right + width as i64 > i32::MAX as i64 {
                    return Err(LayoutError::TooLarge);
                }
                let top = self.outputs().map(|placed| placed.area.y).min().unwrap_or(0);
                // The new output touches the rightmost output along its
                // top edge so it is joined to the rest.
                let rightmost = self.outputs().map(|placed| placed.area)
                    .filter(|area| area.right() == right).map(|area| area.y).min().unwrap_or(top);
                (right as i32, rightmost)
            }
        };
        self.sizes[index] = Some((width, height));
        self.origin[index] = origin;
        if self.primary.is_none() {
            self.primary = Some(connector);
        }
        self.generation += 1;
        Ok(self.area(connector).expect("just attached"))
    }

    /// Detach `connector`. Extended, the outputs to its right move left by
    /// its width, so the desktop closes up; the outputs stay joined. If it
    /// was the primary, the lowest remaining connector becomes primary.
    pub fn detach(&mut self, connector: u8) -> Result<Rect, LayoutError> {
        let index = Self::index(connector)?;
        let gone = self.area(connector).ok_or(LayoutError::Absent)?;
        self.sizes[index] = None;
        if self.arrangement == Arrangement::Extended {
            for other in 0..MAX_OUTPUTS {
                if self.sizes[other].is_some() && self.origin[other].0 as i64 >= gone.right() {
                    self.origin[other].0 -= gone.w as i32;
                }
            }
            if !self.valid_extended() {
                self.repack();
            }
        }
        if self.primary == Some(connector) {
            self.primary = (0..MAX_OUTPUTS as u8).find(|&c| self.sizes[c as usize].is_some());
        }
        self.generation += 1;
        Ok(gone)
    }

    /// Change an already attached output's active geometry without losing
    /// its identity or primary status. Preserve existing placement when
    /// all outputs remain connected and disjoint; otherwise reflow to a
    /// deterministic safe row. Invalid requests leave the layout untouched.
    /// This is layout bookkeeping only: a display driver must still prove
    /// its mode was applied, and restore its old layout after a rollback.
    pub fn resize(&mut self, connector: u8, width: u32, height: u32) -> Result<Rect, LayoutError> {
        let index = Self::index(connector)?;
        let old = self.sizes[index].ok_or(LayoutError::Absent)?;
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(LayoutError::BadSize);
        }
        if old == (width, height) {
            return self.area(connector).ok_or(LayoutError::Absent);
        }
        let mut next = *self;
        next.sizes[index] = Some((width, height));
        if next.arrangement == Arrangement::Extended && !next.valid_extended() {
            next.repack();
        }
        next.generation += 1;
        let area = next.area(connector).ok_or(LayoutError::Absent)?;
        *self = next;
        Ok(area)
    }

    fn valid_extended(&self) -> bool {
        for placed in self.outputs() {
            let area = placed.area;
            if area.right() > i32::MAX as i64 || area.bottom() > i32::MAX as i64
                || self.outputs().any(|other| other.connector != placed.connector && area.overlaps(other.area))
            {
                return false;
            }
        }
        self.joined()
    }

    /// Lay the outputs left to right in connector order, top-aligned; the
    /// arrangement every output count can fall back to.
    fn repack(&mut self) {
        let mut x = 0i32;
        for index in 0..MAX_OUTPUTS {
            if let Some((w, _)) = self.sizes[index] {
                self.origin[index] = (x, 0);
                x += w as i32;
            }
        }
    }

    /// Whether every extended output can be reached from every other by
    /// crossing shared edges.
    fn joined(&self) -> bool {
        let areas: [Option<Rect>; MAX_OUTPUTS] = core::array::from_fn(|i| self.area(i as u8));
        let Some(start) = areas.iter().position(Option::is_some) else { return true };
        let mut reached = [false; MAX_OUTPUTS];
        reached[start] = true;
        let mut grew = true;
        while grew {
            grew = false;
            for a in 0..MAX_OUTPUTS {
                let Some(area) = areas[a] else { continue };
                if reached[a] {
                    continue;
                }
                if (0..MAX_OUTPUTS).any(|b| reached[b] && areas[b].is_some_and(|other| area.touches(other))) {
                    reached[a] = true;
                    grew = true;
                }
            }
        }
        (0..MAX_OUTPUTS).all(|i| areas[i].is_none() || reached[i])
    }

    /// Move an extended output's top-left corner to `(x, y)`. Refused,
    /// with nothing changed, if it would overlap another output or leave
    /// any output unreachable.
    pub fn place(&mut self, connector: u8, x: i32, y: i32) -> Result<Rect, LayoutError> {
        let index = Self::index(connector)?;
        if self.arrangement == Arrangement::Mirrored {
            return Err(LayoutError::Mirrored);
        }
        let (w, h) = self.sizes[index].ok_or(LayoutError::Absent)?;
        if x as i64 + w as i64 > i32::MAX as i64 || y as i64 + h as i64 > i32::MAX as i64 {
            return Err(LayoutError::TooLarge);
        }
        let moved = Rect { x, y, w, h };
        if self.outputs().any(|placed| placed.connector != connector && placed.area.overlaps(moved)) {
            return Err(LayoutError::Overlap);
        }
        let before = self.origin[index];
        self.origin[index] = (x, y);
        if !self.joined() {
            self.origin[index] = before;
            return Err(LayoutError::Detached);
        }
        self.generation += 1;
        Ok(moved)
    }

    pub fn set_primary(&mut self, connector: u8) -> Result<(), LayoutError> {
        let index = Self::index(connector)?;
        if self.sizes[index].is_none() {
            return Err(LayoutError::Absent);
        }
        if self.primary != Some(connector) {
            self.primary = Some(connector);
            self.generation += 1;
        }
        Ok(())
    }

    /// Switch between extended and mirrored. Going back to extended lays
    /// the outputs out left to right again.
    pub fn arrange(&mut self, arrangement: Arrangement) {
        if self.arrangement != arrangement {
            self.arrangement = arrangement;
            if arrangement == Arrangement::Extended {
                self.repack();
            }
            self.generation += 1;
        }
    }

    /// The first output, in connector order, that shows desktop point
    /// `(x, y)`, and the pixel there. Mirrored, every output shows it; this
    /// names the primary.
    pub fn locate(&self, x: i32, y: i32) -> Option<OnOutput> {
        let on = |placed: Placed| OnOutput {
            connector: placed.connector,
            x: (x - placed.area.x) as u32,
            y: (y - placed.area.y) as u32,
        };
        if self.arrangement == Arrangement::Mirrored {
            let primary = self.primary?;
            let area = self.area(primary)?;
            return area.contains(x, y).then(|| on(Placed { connector: primary, area }));
        }
        self.outputs().find(|placed| placed.area.contains(x, y)).map(on)
    }

    /// Where the pointer ends when it moves from `from` toward `to`: `to`
    /// itself when an output shows it, otherwise along the edge it is pushed
    /// against, onto the next output too, or the nearest point of the output
    /// it started on, so it never stops between outputs.
    pub fn pointer(&self, from: (i32, i32), to: (i32, i32)) -> Option<(i32, i32)> {
        if self.locate(to.0, to.1).is_some() {
            return Some(to);
        }
        let start = match self.locate(from.0, from.1) {
            Some(on) => self.area(on.connector)?,
            None => self.area(self.primary?)?,
        };
        let nearest = start.nearest(to.0, to.1);
        let along = [(to.0, nearest.1), (nearest.0, to.1)];
        Some(along.into_iter().find(|&(x, y)| self.locate(x, y).is_some()).unwrap_or(nearest))
    }

    /// Where a window of `window`'s size should go so its title bar can be
    /// reached: unchanged when at least [`GRAB`] pixels of its top edge lie
    /// on one output, otherwise moved to the primary output's top-left
    /// corner, kept inside it as far as its size allows.
    pub fn reachable(&self, window: Rect) -> Option<Rect> {
        let grabbable = self.outputs().any(|placed| {
            let area = placed.area;
            area.contains(area.x.max(window.x), window.y)
                && span(window.x as i64, window.right(), area.x as i64, area.right()) >= GRAB.min(window.w) as i64
        });
        if grabbable {
            return Some(window);
        }
        let home = self.area(self.primary?)?;
        Some(Rect { x: home.x, y: home.y, ..window })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn extended(sizes: &[(u8, u32, u32)]) -> Layout {
        let mut layout = Layout::new(Arrangement::Extended);
        for &(connector, w, h) in sizes {
            layout.attach(connector, w, h).unwrap();
        }
        layout
    }

    #[test]
    fn a_pointer_pushed_along_an_edge_goes_on_to_the_next_output() {
        let layout = extended(&[(0, 800, 500), (1, 1280, 720)]);
        // From the second's upper left corner on, up and to the left.
        assert_eq!(layout.pointer((800, 0), (680, -120)), Some((680, 0)));
        assert_eq!(layout.pointer((799, 0), (900, -5)), Some((900, 0)));
        // The first ends higher: no way there from below, and no jump.
        assert_eq!(layout.pointer((810, 700), (600, 700)), Some((800, 700)));
        assert_eq!(layout.pointer((810, 700), (600, 900)), Some((800, 719)));
        assert_eq!(layout.pointer((790, 499), (820, 520)), Some((820, 520)));
        assert_eq!(layout.pointer((400, 400), (300, 600)), Some((300, 499)));
    }

    fn areas(layout: &Layout) -> Vec<(u8, Rect)> {
        layout.outputs().map(|placed| (placed.connector, placed.area)).collect()
    }

    const fn rect(x: i32, y: i32, w: u32, h: u32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn outputs_join_at_the_right_and_the_first_is_primary() {
        let layout = extended(&[(2, 1920, 1080), (0, 1280, 1024), (5, 800, 600)]);
        assert_eq!(
            areas(&layout),
            [(0, rect(1920, 0, 1280, 1024)), (2, rect(0, 0, 1920, 1080)), (5, rect(3200, 0, 800, 600))]
        );
        assert_eq!(layout.primary(), Some(2));
        assert_eq!(layout.bounds(), Some(rect(0, 0, 4000, 1080)));
        assert_eq!(layout.generation(), 3);
        assert_eq!(layout.count(), 3);
    }

    #[test]
    fn attach_refuses_bad_connectors_sizes_and_repeats() {
        let mut layout = extended(&[(0, 1024, 768)]);
        let generation = layout.generation();
        assert_eq!(layout.attach(16, 640, 480), Err(LayoutError::InvalidConnector));
        assert_eq!(layout.attach(0, 640, 480), Err(LayoutError::AlreadyPresent));
        assert_eq!(layout.attach(1, 0, 480), Err(LayoutError::BadSize));
        assert_eq!(layout.attach(1, 640, MAX_SIDE + 1), Err(LayoutError::BadSize));
        assert_eq!(layout.generation(), generation);
        assert_eq!(layout.detach(3), Err(LayoutError::Absent));
        assert_eq!(layout.set_primary(3), Err(LayoutError::Absent));
    }

    #[test]
    fn the_desktop_never_outgrows_its_coordinates() {
        let mut layout = Layout::new(Arrangement::Extended);
        for connector in 0..MAX_OUTPUTS as u8 {
            if let Err(error) = layout.attach(connector, MAX_SIDE, MAX_SIDE) {
                panic!("{connector}: {error:?}");
            }
        }
        assert_eq!(layout.bounds().unwrap().w, MAX_SIDE * MAX_OUTPUTS as u32);
        let mut far = extended(&[(0, 100, 100)]);
        assert_eq!(far.place(0, i32::MAX - 50, 0), Err(LayoutError::TooLarge));
    }

    #[test]
    fn detaching_closes_the_gap_and_hands_primary_on() {
        let mut layout = extended(&[(0, 1920, 1080), (1, 1280, 1024), (2, 800, 600)]);
        assert_eq!(layout.detach(1), Ok(rect(1920, 0, 1280, 1024)));
        assert_eq!(areas(&layout), [(0, rect(0, 0, 1920, 1080)), (2, rect(1920, 0, 800, 600))]);
        assert_eq!(layout.detach(0), Ok(rect(0, 0, 1920, 1080)));
        assert_eq!(areas(&layout), [(2, rect(0, 0, 800, 600))]);
        assert_eq!(layout.primary(), Some(2));
        layout.detach(2).unwrap();
        assert_eq!((layout.primary(), layout.bounds(), layout.count()), (None, None, 0));
    }

    #[test]
    fn resolution_change_preserves_primary_and_compatible_placement() {
        let mut layout = extended(&[(0, 1024, 768), (1, 800, 600)]);
        layout.set_primary(1).unwrap();
        layout.place(1, 1024, 100).unwrap();
        let generation = layout.generation();
        assert_eq!(layout.resize(1, 640, 480), Ok(rect(1024, 100, 640, 480)));
        assert_eq!(layout.primary(), Some(1));
        assert_eq!(layout.generation(), generation + 1);
        assert_eq!(layout.resize(1, 640, 480), Ok(rect(1024, 100, 640, 480)));
        assert_eq!(layout.generation(), generation + 1);
        assert_eq!(layout.resize(1, 7680, 4320), Ok(rect(1024, 100, 7680, 4320)));
        assert_eq!(layout.resize(1, 0, 480), Err(LayoutError::BadSize));
        assert_eq!(layout.resize(2, 640, 480), Err(LayoutError::Absent));
        assert_eq!(layout.generation(), generation + 2);
        assert_eq!(layout.primary(), Some(1));
        assert_eq!(layout.bounds(), Some(rect(0, 0, 8704, 4420)));
    }

    #[test]
    fn resolution_change_reflows_conflicting_neighbors_without_detaching() {
        let mut layout = extended(&[(0, 640, 480), (1, 1024, 768), (2, 800, 600)]);
        layout.set_primary(1).unwrap();
        let generation = layout.generation();
        assert_eq!(layout.resize(0, 3840, 2160), Ok(rect(0, 0, 3840, 2160)));
        assert_eq!(layout.area(1), Some(rect(3840, 0, 1024, 768)));
        assert_eq!(layout.area(2), Some(rect(4864, 0, 800, 600)));
        assert_eq!(layout.primary(), Some(1));
        assert_eq!(layout.generation(), generation + 1);
        // Growing at x near the coordinate limit also takes the safe row.
        let mut lone = extended(&[(0, 640, 480)]);
        lone.place(0, i32::MAX - 1000, 0).unwrap();
        assert_eq!(lone.resize(0, 1920, 1080), Ok(rect(0, 0, 1920, 1080)));
    }

    #[test]
    fn mirrored_resize_changes_shared_bounds_without_losing_primary() {
        let mut layout = extended(&[(0, 3840, 2160), (1, 1920, 1080)]);
        layout.arrange(Arrangement::Mirrored);
        layout.set_primary(1).unwrap();
        let generation = layout.generation();
        assert_eq!(layout.resize(1, 640, 480), Ok(rect(0, 0, 640, 480)));
        assert_eq!(layout.bounds(), Some(rect(0, 0, 640, 480)));
        assert_eq!(layout.primary(), Some(1));
        assert_eq!(layout.generation(), generation + 1);
        assert_eq!(layout.reachable(rect(700, 500, 300, 200)), Some(rect(0, 0, 300, 200)));
    }

    #[test]
    fn a_detach_that_would_strand_an_output_lays_them_out_again() {
        // 1 sits under 0; 2 joins 0 on the right. Removing 0 would leave 1
        // and 2 apart, so they go back to a left-to-right row.
        let mut layout = extended(&[(0, 1000, 800), (2, 600, 600)]);
        layout.attach(1, 1000, 500).unwrap();
        layout.place(1, 0, 800).unwrap();
        layout.detach(0).unwrap();
        assert_eq!(areas(&layout), [(1, rect(0, 0, 1000, 500)), (2, rect(1000, 0, 600, 600))]);
    }

    #[test]
    fn outputs_move_only_where_they_stay_joined_and_apart() {
        let mut layout = extended(&[(0, 1920, 1080), (1, 1280, 1024)]);
        let generation = layout.generation();
        // Overlapping 0, and floating away from it, are both refused.
        assert_eq!(layout.place(1, 1000, 0), Err(LayoutError::Overlap));
        assert_eq!(layout.place(1, 1921, 0), Err(LayoutError::Detached));
        // Touching only at a corner is not joined.
        assert_eq!(layout.place(1, 1920, 1080), Err(LayoutError::Detached));
        assert_eq!(layout.generation(), generation);
        assert_eq!(layout.area(1), Some(rect(1920, 0, 1280, 1024)));
        // Above, sharing part of 0's top edge, and to the left, both work.
        assert_eq!(layout.place(1, 300, -1024), Ok(rect(300, -1024, 1280, 1024)));
        assert_eq!(layout.place(1, -1280, 200), Ok(rect(-1280, 200, 1280, 1024)));
        assert_eq!(layout.bounds(), Some(rect(-1280, 0, 3200, 1224)));
        assert_eq!(layout.generation(), generation + 2);
    }

    #[test]
    fn points_map_to_the_output_and_pixel_that_shows_them() {
        let mut layout = extended(&[(0, 1920, 1080), (1, 1280, 1024)]);
        assert_eq!(layout.locate(0, 0), Some(OnOutput { connector: 0, x: 0, y: 0 }));
        assert_eq!(layout.locate(1919, 1079), Some(OnOutput { connector: 0, x: 1919, y: 1079 }));
        assert_eq!(layout.locate(1920, 5), Some(OnOutput { connector: 1, x: 0, y: 5 }));
        // Below the smaller output is no output at all.
        assert_eq!(layout.locate(2000, 1050), None);
        assert_eq!(layout.locate(-1, 0), None);
        layout.place(1, -1280, 0).unwrap();
        assert_eq!(layout.locate(-1, 0), Some(OnOutput { connector: 1, x: 1279, y: 0 }));
    }

    #[test]
    fn the_pointer_crosses_shared_edges_but_never_stops_between_outputs() {
        let layout = extended(&[(0, 1920, 1080), (1, 1280, 1024)]);
        // Straight across the shared edge.
        assert_eq!(layout.pointer((1910, 500), (1930, 500)), Some((1930, 500)));
        // Down past the shorter output's bottom: it stays on that output.
        assert_eq!(layout.pointer((2500, 1000), (2500, 1060)), Some((2500, 1023)));
        // Off the far edges of the desktop.
        assert_eq!(layout.pointer((10, 10), (-40, -40)), Some((0, 0)));
        assert_eq!(layout.pointer((3190, 10), (3300, 10)), Some((3199, 10)));
        // From nowhere (an output just went away), it lands on the primary.
        assert_eq!(layout.pointer((5000, 5000), (5100, 5100)), Some((1919, 1079)));
        assert_eq!(Layout::new(Arrangement::Extended).pointer((0, 0), (1, 1)), None);
    }

    #[test]
    fn windows_keep_a_reachable_title_bar() {
        let mut layout = extended(&[(0, 1920, 1080), (1, 1280, 1024)]);
        let window = rect(2000, 100, 600, 400);
        assert_eq!(layout.reachable(window), Some(window));
        // Its output goes away: the window comes to the primary output.
        layout.detach(1).unwrap();
        assert_eq!(layout.reachable(window), Some(rect(0, 0, 600, 400)));
        // A title bar mostly off the left edge, or above the top, is lost.
        assert_eq!(layout.reachable(rect(-590, 10, 600, 400)), Some(rect(0, 0, 600, 400)));
        assert_eq!(layout.reachable(rect(100, -5, 600, 400)), Some(rect(0, 0, 600, 400)));
        // Enough of it on the desktop is left where it is.
        let edge = rect(-570, 10, 600, 400);
        assert_eq!(layout.reachable(edge), Some(edge));
    }

    #[test]
    fn mirrored_outputs_show_the_largest_desktop_they_all_hold() {
        let mut layout = Layout::new(Arrangement::Mirrored);
        layout.attach(0, 1920, 1080).unwrap();
        layout.attach(1, 1280, 1024).unwrap();
        assert_eq!(areas(&layout), [(0, rect(0, 0, 1280, 1024)), (1, rect(0, 0, 1280, 1024))]);
        assert_eq!(layout.place(1, 1280, 0), Err(LayoutError::Mirrored));
        layout.set_primary(1).unwrap();
        assert_eq!(layout.locate(10, 10), Some(OnOutput { connector: 1, x: 10, y: 10 }));
        assert_eq!(layout.locate(1500, 10), None);
        assert_eq!(layout.pointer((10, 10), (1500, 2000)), Some((1279, 1023)));
        // A smaller output narrows the shared desktop; its loss widens it.
        layout.attach(2, 800, 600).unwrap();
        assert_eq!(layout.bounds(), Some(rect(0, 0, 800, 600)));
        layout.detach(2).unwrap();
        assert_eq!(layout.bounds(), Some(rect(0, 0, 1280, 1024)));
    }

    #[test]
    fn switching_arrangement_lays_outputs_out_again() {
        let mut layout = extended(&[(0, 1920, 1080), (1, 1280, 1024)]);
        layout.place(1, -1280, 0).unwrap();
        let generation = layout.generation();
        layout.arrange(Arrangement::Mirrored);
        layout.arrange(Arrangement::Mirrored);
        assert_eq!(layout.generation(), generation + 1);
        layout.arrange(Arrangement::Extended);
        assert_eq!(areas(&layout), [(0, rect(0, 0, 1920, 1080)), (1, rect(1920, 0, 1280, 1024))]);
        assert_eq!(layout.generation(), generation + 2);
        layout.set_primary(1).unwrap();
        layout.set_primary(1).unwrap();
        assert_eq!(layout.generation(), generation + 3);
    }

    #[test]
    fn every_error_has_its_own_report_word() {
        let all = [
            LayoutError::InvalidConnector, LayoutError::AlreadyPresent, LayoutError::Absent,
            LayoutError::BadSize, LayoutError::Overlap, LayoutError::Detached, LayoutError::TooLarge,
            LayoutError::Mirrored,
        ];
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.label(), b.label());
            }
        }
    }
}
