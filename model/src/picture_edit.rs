//! What a person does to a picture (ADR-0529): turned, mirrored, cut and its
//! light changed. Nothing is made of it before the picture's rows are read,
//! so nothing is lost on the way. No allocation.

use crate::picture_view::View;

/// How a picture is held: mirrored left to right first, if at all, and then
/// turned clockwise by so many quarters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Way {
    pub mirror: bool,
    pub turns: u8,
}

impl Way {
    /// What a camera noted in a JPEG file, 1 to 8.
    pub const fn noted(number: u8) -> Self {
        let (mirror, turns) = match number {
            2 => (true, 0),
            3 => (false, 2),
            4 => (true, 2),
            5 => (true, 3),
            6 => (false, 1),
            7 => (true, 1),
            8 => (false, 3),
            _ => (false, 0),
        };
        Self { mirror, turns }
    }

    pub const fn turned(self, right: bool) -> Self {
        Self { turns: (self.turns + if right { 1 } else { 3 }) % 4, ..self }
    }

    /// Mirrored left to right as it is seen now.
    pub const fn mirrored(self) -> Self {
        Self { mirror: !self.mirror, turns: (4 - self.turns) % 4 }
    }

    /// Whether width and height change places.
    pub const fn lies(self) -> bool {
        self.turns % 2 == 1
    }

    const fn swap(self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.lies() { (h, w) } else { (w, h) }
    }

    /// Whether the rows stay in their order.
    pub const fn keeps_rows(self) -> bool {
        self.turns == 0
    }

    /// The pixel of a picture of `size` that is seen at (x, y).
    pub const fn from(self, (w, h): (u32, u32), (x, y): (u32, u32)) -> (u32, u32) {
        let (x, y) = match self.turns {
            0 => (x, y),
            1 => (y, h - 1 - x),
            2 => (w - 1 - x, h - 1 - y),
            _ => (w - 1 - y, x),
        };
        (if self.mirror { w - 1 - x } else { x }, y)
    }

    /// Where the pixel (x, y) of a picture of `size` is seen.
    pub const fn to(self, (w, h): (u32, u32), (x, y): (u32, u32)) -> (u32, u32) {
        let x = if self.mirror { w - 1 - x } else { x };
        match self.turns {
            0 => (x, y),
            1 => (h - 1 - y, x),
            2 => (w - 1 - x, h - 1 - y),
            _ => (y, w - 1 - x),
        }
    }

    /// The rectangle of a picture of `size` that is seen as (x, y, w, h).
    pub fn area(self, size: (u32, u32), (x, y, w, h): (u32, u32, u32, u32)) -> (u32, u32, u32, u32) {
        let (a, b) = (self.from(size, (x, y)), self.from(size, (x + w - 1, y + h - 1)));
        (a.0.min(b.0), a.1.min(b.1), a.0.abs_diff(b.0) + 1, a.1.abs_diff(b.1) + 1)
    }
}

/// Everything done to a picture since it was read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    /// What is left of it, in its own pixels: x, y, width and height.
    pub area: (u32, u32, u32, u32),
    pub way: Way,
    /// -100 to 100.
    pub light: i8,
    pub contrast: i8,
    pub grey: bool,
}

impl Edit {
    pub const STEP: i8 = 10;

    /// A picture of `size`, held as its camera was.
    pub const fn new((w, h): (u32, u32), way: Way) -> Self {
        Self { area: (0, 0, w, h), way, light: 0, contrast: 0, grey: false }
    }

    /// The size as it is seen.
    pub const fn size(&self) -> (u32, u32) {
        self.way.swap((self.area.2, self.area.3))
    }

    /// Keep only (x, y, w, h) of what is seen. False if that is nothing or
    /// everything.
    pub fn cut(&mut self, (x, y, w, h): (u32, u32, u32, u32)) -> bool {
        let size = self.size();
        if x >= size.0 || y >= size.1 {
            return false;
        }
        let (w, h) = (w.min(size.0 - x), h.min(size.1 - y));
        if w == 0 || h == 0 || (w, h) == size {
            return false;
        }
        let part = self.way.area((self.area.2, self.area.3), (x, y, w, h));
        self.area = (self.area.0 + part.0, self.area.1 + part.1, part.2, part.3);
        true
    }

    /// One step lighter or darker, or with more or less contrast. Whether
    /// there was one.
    pub fn step(&mut self, contrast: bool, more: bool) -> bool {
        let value = if contrast { &mut self.contrast } else { &mut self.light };
        let next = (*value + if more { Self::STEP } else { -Self::STEP }).clamp(-100, 100);
        core::mem::replace(value, next) != next
    }

    /// The part of the picture's own rows that `view` of what is seen shows,
    /// as a view of `area`.
    pub fn back(&self, view: &View) -> View {
        let part = view.part();
        let own = self.way.swap(view.shown);
        let (x, y, w, h) = self.way.area(own, (view.corner.0, view.corner.1, part.0, part.1));
        View { source: (self.area.2, self.area.3), shown: own, window: (w, h), corner: (x, y) }
    }

    /// The colours, each for each.
    pub fn tones(&self) -> Tones {
        let (light, contrast) = (i32::from(self.light), i32::from(self.contrast));
        // In 1/100: nothing is left at -100, and four times as much at 100.
        let factor = if contrast > 0 { 100 + 3 * contrast } else { 100 + contrast };
        let table = core::array::from_fn(|value| {
            let value = (value as i32 - 128) * factor / 100 + 128 + light * 128 / 100;
            value.clamp(0, 255) as u8
        });
        Tones { table, grey: self.grey, plain: light == 0 && contrast == 0 && !self.grey }
    }
}

pub struct Tones {
    table: [u8; 256],
    grey: bool,
    plain: bool,
}

impl Tones {
    /// 0xAARRGGBB as it is seen; what lets through still does.
    pub fn apply(&self, pixels: &mut [u32]) {
        if self.plain {
            return;
        }
        for pixel in pixels {
            let [mut b, mut g, mut r, a] = pixel.to_le_bytes();
            if self.grey {
                let y = ((u32::from(r) * 77 + u32::from(g) * 150 + u32::from(b) * 29 + 128) >> 8) as u8;
                (r, g, b) = (y, y, y);
            }
            let at = |value: u8| self.table[usize::from(value)];
            *pixel = u32::from_le_bytes([at(b), at(g), at(r), a]);
        }
    }
}

/// The place in the window that a drag from one corner to the other chose, as
/// the pixels of what is seen: (x, y, w, h). The points are pixels from the
/// top left of the shown part, wherever they are.
pub fn chosen(view: &View, from: (i32, i32), to: (i32, i32)) -> Option<(u32, u32, u32, u32)> {
    let part = view.part();
    let side = |a: i32, b: i32, part: u32, corner: u32, shown: u32, source: u32| {
        let (low, high) = (a.min(b).clamp(0, part as i32) as u32, a.max(b).clamp(0, part as i32) as u32);
        let own = |at: u32| (u64::from(corner + at) * u64::from(source) / u64::from(shown.max(1))) as u32;
        let (low, high) = (own(low), if high == part && corner + part == shown { source } else { own(high) });
        (high > low).then_some((low, high - low))
    };
    let (x, w) = side(from.0, to.0, part.0, view.corner.0, view.shown.0, view.source.0)?;
    let (y, h) = side(from.1, to.1, part.1, view.corner.1, view.shown.1, view.source.1)?;
    Some((x, y, w, h))
}

/// How the camera that took a JPEG file was held, 1 to 8: the Exif note in
/// the segments before the picture. 1, as it is, if there is none.
pub fn noted(bytes: &[u8]) -> u8 {
    find(bytes).filter(|number| (1..=8).contains(number)).map_or(1, |number| number as u8)
}

fn find(bytes: &[u8]) -> Option<u16> {
    let mut rest = bytes.strip_prefix(&[0xff, 0xd8])?;
    loop {
        let [0xff, kind, high, low, ..] = *rest else { return None };
        let len = usize::from(u16::from_be_bytes([high, low]));
        // The pictures' own data starts there.
        if kind == 0xda {
            return None;
        }
        let body = rest.get(4..2 + len)?;
        if kind == 0xe1 && let Some(tiff) = body.strip_prefix(b"Exif\0\0") {
            return directory(tiff);
        }
        rest = &rest[2 + len..];
    }
}

fn directory(tiff: &[u8]) -> Option<u16> {
    let little = match tiff.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let short = |at: usize| {
        let bytes = [*tiff.get(at)?, *tiff.get(at.checked_add(1)?)?];
        Some(if little { u16::from_le_bytes(bytes) } else { u16::from_be_bytes(bytes) })
    };
    let (one, two) = (short(4)?, short(6)?);
    let at = if little { u32::from(two) << 16 | u32::from(one) } else { u32::from(one) << 16 | u32::from(two) } as usize;
    let count = usize::from(short(at)?);
    // Number 0x112, one 16-bit value.
    let entry = (0..count).map(|n| at + 2 + n * 12).find(|&entry| short(entry) == Some(0x112))?;
    if short(entry + 2)? != 3 { None } else { short(entry + 8) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture_view::{Scaler, Zoom};

    const ALL: [Way; 8] = {
        let mut all = [Way { mirror: false, turns: 0 }; 8];
        let mut n = 0;
        while n < 8 {
            all[n] = Way { mirror: n >= 4, turns: n as u8 % 4 };
            n += 1;
        }
        all
    };

    /// `way` of a picture, pixel by pixel.
    fn seen(way: Way, size: (u32, u32), pixels: &[u32]) -> Vec<u32> {
        let out = way.swap(size);
        (0..out.1).flat_map(|y| (0..out.0).map(move |x| (x, y))).map(|at| way.from(size, at)).map(|(x, y)| pixels[(y * size.0 + x) as usize]).collect()
    }

    #[test]
    fn turning_and_mirroring_are_what_they_say() {
        let own = [1, 2, 3, 4, 5, 6];
        let right = Way::default().turned(true);
        assert_eq!(seen(right, (3, 2), &own), [4, 1, 5, 2, 6, 3]);
        assert_eq!(seen(Way::default().turned(false), (3, 2), &own), [3, 6, 2, 5, 1, 4]);
        assert_eq!(seen(Way::default().mirrored(), (3, 2), &own), [3, 2, 1, 6, 5, 4]);
        for way in ALL {
            let (size, pixels) = (way.swap((3, 2)), seen(way, (3, 2), &own));
            // One more thing done to what is seen is the same as at once.
            for (next, alone) in [(way.turned(true), right), (way.turned(false), right.turned(true).turned(true)), (way.mirrored(), Way::default().mirrored())] {
                assert_eq!(seen(next, (3, 2), &own), seen(alone, size, &pixels), "{way:?} {next:?}");
            }
            for (n, at) in (0..2).flat_map(|y| (0..3).map(move |x| (x, y))).enumerate() {
                let to = way.to((3, 2), at);
                assert_eq!((pixels[(to.1 * size.0 + to.0) as usize], way.from((3, 2), to)), (own[n], at));
            }
        }
    }

    #[test]
    fn a_camera_s_note_is_found_and_undone() {
        // What the camera saw upright, as it is stored for each note.
        let want = [1, 2, 3, 4, 5, 6];
        let stored: [(&[u32], (u32, u32)); 8] = [
            (&[1, 2, 3, 4, 5, 6], (3, 2)), (&[3, 2, 1, 6, 5, 4], (3, 2)), (&[6, 5, 4, 3, 2, 1], (3, 2)), (&[4, 5, 6, 1, 2, 3], (3, 2)),
            (&[1, 4, 2, 5, 3, 6], (2, 3)), (&[3, 6, 2, 5, 1, 4], (2, 3)), (&[6, 3, 5, 2, 4, 1], (2, 3)), (&[4, 1, 5, 2, 6, 3], (2, 3)),
        ];
        for (n, (pixels, size)) in stored.into_iter().enumerate() {
            assert_eq!(seen(Way::noted(n as u8 + 1), size, pixels), want, "{}", n + 1);
        }
        for little in [true, false] {
            let short = |v: u16| if little { v.to_le_bytes() } else { v.to_be_bytes() };
            let long = |v: u32| if little { v.to_le_bytes() } else { v.to_be_bytes() };
            let mut tiff = if little { b"II*\0".to_vec() } else { b"MM\0*".to_vec() };
            tiff.extend(long(8));
            tiff.extend(short(2));
            tiff.extend([&short(0x100)[..], &short(3), &long(1), &short(9), &[0; 2]].concat());
            tiff.extend([&short(0x112)[..], &short(3), &long(1), &short(6), &[0; 2]].concat());
            let body = [b"Exif\0\0", &tiff[..]].concat();
            let file = [&[0xff, 0xd8, 0xff, 0xe0, 0, 4, 1, 2, 0xff, 0xe1][..], &(body.len() as u16 + 2).to_be_bytes(), &body, &[0xff, 0xda, 0, 2]].concat();
            assert_eq!(noted(&file), 6);
            for end in 0..file.len() - 4 {
                assert_eq!(noted(&file[..end]), 1);
            }
            for at in 0..file.len() {
                for bit in 0..8 {
                    let mut other = file.clone();
                    other[at] ^= 1 << bit;
                    assert!((1..=8).contains(&noted(&other)));
                }
            }
        }
        assert_eq!(noted(b"\x89PNG"), 1);
    }

    #[test]
    fn a_view_of_what_is_seen_is_made_of_the_picture_s_rows() {
        let (w, h) = (23, 17);
        let pixels: Vec<u32> = (0..w * h).map(|n| 0xff00_0000 | n * 0x0305).collect();
        for way in ALL {
            let mut edit = Edit::new((w, h), way);
            assert!(edit.cut((3, 2, 11, 9)) && !edit.cut((0, 0, 11, 9)) && !edit.cut((11, 0, 1, 1)) && !edit.cut((0, 0, 0, 4)));
            assert_eq!(edit.size(), (11, 9));
            // The same, done at once on all pixels.
            let turned = seen(way, (w, h), &pixels);
            let width = way.swap((w, h)).0;
            let left: Vec<u32> = (2..11).flat_map(|y| (3..14).map(move |x| y * width + x)).map(|at| turned[at as usize]).collect();
            for (window, zoom) in [((40, 40), Zoom::Fit), ((7, 5), Zoom::Percent(300)), ((10, 9), Zoom::Percent(200))] {
                let view = View::new((11, 9), window, zoom).moved(2, -3);
                let draw = |view: View, source: &dyn Fn(u32) -> Vec<u32>| {
                    let part = view.part();
                    let (mut sums, mut out, mut all) = (vec![[0; 3]; part.0 as usize], vec![0; part.0 as usize], Vec::new());
                    let mut scaler = Scaler::new(view, 0, &mut sums, &mut out).unwrap();
                    for y in 0..view.source.1 {
                        scaler.feed(y, &source(y), |_, row| all.extend_from_slice(row));
                    }
                    all
                };
                let want = draw(view, &|y| left[y as usize * 11..][..11].to_vec());
                let back = edit.back(&view);
                let own = draw(back, &|y| pixels[((y + edit.area.1) * w + edit.area.0) as usize..][..edit.area.2 as usize].to_vec());
                assert!(seen(way, back.part(), &own) == want, "{way:?} {zoom:?}");
            }
        }
    }

    #[test]
    fn a_drag_chooses_what_is_under_it() {
        let view = View::new((100, 50), (200, 200), Zoom::Percent(200));
        assert_eq!(chosen(&view, (20, 30), (60, 10)), Some((10, 5, 20, 10)));
        assert_eq!(chosen(&view, (-50, -1), (999, 999)), Some((0, 0, 100, 50)));
        assert_eq!(chosen(&view, (20, 30), (20, 90)), None);
        let small = View::new((1000, 500), (100, 100), Zoom::Fit);
        assert_eq!(chosen(&small, (10, 10), (100, 50)), Some((100, 100, 900, 400)));
        let part = View::new((100, 100), (50, 50), Zoom::Percent(100));
        assert_eq!((part.corner, chosen(&part, (0, 0), (50, 25))), ((25, 25), Some((25, 25, 50, 25))));
    }

    #[test]
    fn light_and_contrast_go_in_steps_and_grey_is_grey() {
        let mut edit = Edit::new((4, 4), Way::default());
        let tone = |edit: &Edit, pixel: u32| {
            let mut one = [pixel];
            edit.tones().apply(&mut one);
            one[0]
        };
        assert_eq!(tone(&edit, 0x8012_80fe), 0x8012_80fe);
        assert!(edit.step(false, true));
        assert_eq!(tone(&edit, 0x8012_80fe), 0x801e_8cff);
        for _ in 0..9 {
            assert!(edit.step(false, true));
        }
        assert!(!edit.step(false, true) && tone(&edit, 0xff00_0000) == 0xff80_8080);
        edit = Edit { light: 0, contrast: -100, ..edit };
        assert_eq!((tone(&edit, 0xff00_33ff), edit.step(true, false)), (0xff80_8080, false));
        edit = Edit { contrast: 0, grey: true, ..edit };
        assert_eq!((tone(&edit, 0xffff_ffff), tone(&edit, 0xff00_ff00)), (0xffff_ffff, 0xff95_9595));
        edit = Edit { contrast: 100, grey: false, ..edit };
        assert_eq!(tone(&edit, 0xff80_9070), 0xff80_c040);
    }
}
