//! Places and pictures: what a surface shows, and what of a window changed.

use alloc::{vec, vec::Vec};

/// From `left`, `top` up to but not with `right`, `bottom`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Programs may write any number; nothing is further away than this, so that
/// sums of them stay numbers.
const FAR: i32 = 1 << 20;

pub fn near(n: i32) -> i32 {
    n.clamp(-FAR, FAR)
}

impl Place {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        let (left, top) = (near(x), near(y));
        Self { left, top, right: left + near(width).max(0), bottom: top + near(height).max(0) }
    }
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn is_empty(&self) -> bool {
        self.right <= self.left || self.bottom <= self.top
    }
    pub fn common(&self, other: &Self) -> Self {
        let both = Self { left: self.left.max(other.left), top: self.top.max(other.top), right: self.right.min(other.right), bottom: self.bottom.min(other.bottom) };
        if both.is_empty() { Self::default() } else { both }
    }
    /// The smallest with both in it.
    pub fn around(&self, other: &Self) -> Self {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        Self { left: self.left.min(other.left), top: self.top.min(other.top), right: self.right.max(other.right), bottom: self.bottom.max(other.bottom) }
    }
    pub fn moved(&self, x: i32, y: i32) -> Self {
        Self { left: self.left + x, top: self.top + y, right: self.right + x, bottom: self.bottom + y }
    }
    pub fn has(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
}

/// 0xAARRGGBB, the colours as much as they are there.
#[derive(Default)]
pub struct Picture {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u32>,
}

impl Picture {
    /// None: there is no memory for it.
    pub fn new(width: i32, height: i32) -> Option<Self> {
        let count = usize::try_from(width).ok()?.checked_mul(usize::try_from(height).ok()?)?;
        let mut pixels = Vec::new();
        pixels.try_reserve_exact(count).ok()?;
        pixels.resize(count, 0);
        Some(Self { width, height, pixels })
    }
    pub fn whole(&self) -> Place {
        Place { left: 0, top: 0, right: self.width, bottom: self.height }
    }
    pub fn row(&self, y: i32, left: i32, right: i32) -> &[u32] {
        let start = (y * self.width) as usize;
        &self.pixels[start + left as usize..start + right as usize]
    }
    pub fn row_mut(&mut self, y: i32, left: i32, right: i32) -> &mut [u32] {
        let start = (y * self.width) as usize;
        &mut self.pixels[start + left as usize..start + right as usize]
    }
    pub fn fill(&mut self, place: &Place, colour: u32) {
        let place = place.common(&self.whole());
        for y in place.top..place.bottom {
            self.row_mut(y, place.left, place.right).fill(colour);
        }
    }
    /// Lay `other` over it with its corner at `x`, `y`, within `place`.
    pub fn lay(&mut self, other: &Self, x: i32, y: i32, place: &Place) {
        let place = place.common(&self.whole()).common(&other.whole().moved(x, y));
        for row in place.top..place.bottom {
            let from = other.row(row - y, place.left - x, place.right - x);
            for (to, &from) in self.row_mut(row, place.left, place.right).iter_mut().zip(from) {
                *to = match from >> 24 {
                    255 => from,
                    0 if from == 0 => continue,
                    alpha => over(from, *to, 255 - alpha),
                };
            }
        }
    }
}

/// `from`, and `to` as much as is seen through it.
fn over(from: u32, to: u32, through: u32) -> u32 {
    [0, 8, 16, 24].into_iter().fold(0, |all, shift| {
        let below = (to >> shift & 0xff) * through;
        all | ((from >> shift & 0xff) + (below + 128 + (below >> 8) >> 8)).min(255) << shift
    })
}

/// What to draw: a place of one colour, or its pixels row by row.
pub enum Change<'a> {
    Plain(Place, u32),
    Pixels(Place, &'a [u32]),
}

/// Tiles of this side are compared with what is shown.
const TILE: i32 = 16;
/// The most pixels of a change, and the widest one with pixels.
pub const PIXELS: usize = 1000;
const WIDEST: i32 = 240;

/// Bring `shown` to `picture` within `place`, telling what is new. Both are as
/// large.
pub fn changes(shown: &mut Picture, picture: &Picture, place: &Place, mut tell: impl FnMut(Change<'_>)) {
    let place = place.common(&picture.whole()).common(&shown.whole());
    let mut pixels = vec![0; PIXELS];
    let mut end = |run: Option<(Place, Option<u32>)>| {
        let Some((place, plain)) = run else { return };
        if let Some(colour) = plain {
            return tell(Change::Plain(place, colour));
        }
        // As many rows as may go at once.
        let rows = (PIXELS as i32 / place.width()).max(1);
        for top in (place.top..place.bottom).step_by(rows as usize) {
            let part = Place { top, bottom: (top + rows).min(place.bottom), ..place };
            let count = (part.width() * part.height()) as usize;
            for (y, to) in (part.top..part.bottom).zip(pixels.chunks_mut(part.width() as usize)) {
                to.copy_from_slice(picture.row(y, part.left, part.right));
            }
            tell(Change::Pixels(part, &pixels[..count]));
        }
    };
    for top in (place.top / TILE * TILE..place.bottom).step_by(TILE as usize) {
        let bottom = (top + TILE).min(picture.height);
        let mut run: Option<(Place, Option<u32>)> = None;
        for left in (place.left / TILE * TILE..place.right).step_by(TILE as usize) {
            let right = (left + TILE).min(picture.width);
            let first = picture.row(top, left, right)[0];
            let (mut same, mut plain) = (true, true);
            for y in top..bottom {
                let new = picture.row(y, left, right);
                let old = shown.row_mut(y, left, right);
                same &= new == old;
                plain &= new.iter().all(|&p| p == first);
                old.copy_from_slice(new);
            }
            if same {
                end(run.take());
                continue;
            }
            let plain = plain.then_some(first);
            // Neighbours of one colour go together, and so do others.
            run = match run {
                Some((place, was)) if was == plain && (plain.is_some() || right - place.left <= WIDEST) => Some((Place { right, ..place }, was)),
                before => {
                    end(before);
                    Some((Place { left, top, right, bottom }, plain))
                }
            };
        }
        end(run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_hold_any_number() {
        let far = Place::new(i32::MIN, i32::MAX, i32::MAX, i32::MAX);
        assert!(far.moved(near(i32::MIN), near(i32::MAX)).common(&Place::new(0, 0, 10, 10)).is_empty());
        assert!(Place::new(3, 3, -5, 2).is_empty());
        assert_eq!(Place::new(0, 0, 10, 10).common(&Place::new(5, 6, 10, 10)), Place { left: 5, top: 6, right: 10, bottom: 10 });
        assert_eq!(Place::default().around(&Place::new(1, 2, 3, 4)), Place::new(1, 2, 3, 4));
        assert_eq!(Place::new(0, 0, 1, 1).around(&Place::new(5, 5, 1, 1)), Place::new(0, 0, 6, 6));
    }

    #[test]
    fn a_picture_is_laid_over_another() {
        let mut below = Picture::new(4, 2).unwrap();
        below.fill(&below.whole(), 0xff00_00ff);
        let mut above = Picture::new(2, 2).unwrap();
        above.pixels.copy_from_slice(&[0xffff_0000, 0, 0x8080_0000, 0xff00_ff00]);
        below.lay(&above, 3, -1, &Place::new(0, 0, 4, 2));
        assert_eq!(below.pixels[..4], [0xff00_00ff, 0xff00_00ff, 0xff00_00ff, 0xff80_007f]);
        below.lay(&above, -1, 0, &Place::new(0, 0, 4, 1));
        // It has nothing at its second place, and the row below is not asked for.
        assert_eq!(below.pixels[0], 0xff00_00ff);
        assert_eq!(below.pixels[4], 0xff00_00ff);
    }

    #[test]
    fn only_what_changed_is_told_and_all_of_it() {
        let (width, height) = (301, 77);
        let mut picture = Picture::new(width, height).unwrap();
        let (mut shown, mut drawn) = (Picture::new(width, height).unwrap(), Picture::new(width, height).unwrap());
        let mut seed = 5u32;
        for round in 0..20 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let place = Place::new((seed >> 8) as i32 % 300, (seed >> 16) as i32 % 70, 1 + (seed >> 4) as i32 % 299, 1 + round * 4).common(&picture.whole());
            for y in place.top..place.bottom {
                for (n, pixel) in picture.row_mut(y, place.left, place.right).iter_mut().enumerate() {
                    *pixel = if round % 2 == 0 { 0xff12_3400 + round as u32 } else { seed ^ (n as u32 * 77 + y as u32) };
                }
            }
            let mut told = 0;
            changes(&mut shown, &picture, &place, |change| match change {
                Change::Plain(place, colour) => {
                    told += place.width() * place.height();
                    drawn.fill(&place, colour);
                }
                Change::Pixels(place, pixels) => {
                    assert!(pixels.len() <= PIXELS && place.width() <= 255);
                    assert_eq!(pixels.len() as i32, place.width() * place.height());
                    told += pixels.len() as i32;
                    for (y, row) in (place.top..place.bottom).zip(pixels.chunks(place.width() as usize)) {
                        drawn.row_mut(y, place.left, place.right).copy_from_slice(row);
                    }
                }
            });
            assert!(drawn.pixels == picture.pixels && shown.pixels == picture.pixels, "round {round}");
            assert!(told <= (place.width() + 32) * (place.height() + 32));
        }
        changes(&mut shown, &picture, &picture.whole(), |_| panic!("nothing is new"));
    }
}
