//! Which picture of the desktop is asked for (ADR-0456), and one as a BMP
//! file (ADR-0444), made to fit a WolfFS file: 24 bits to a pixel if that is
//! small enough, else 16, else every second pixel of every second row. As
//! PNG, which `png_writer` makes, every pixel is kept.

/// What is in a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// Every screen, as they stand.
    All,
    /// The window in use, as far as it is on the screen.
    Window,
    /// A screen by its number, or the one with the pointer.
    Screen(Option<usize>),
}

/// A picture to be saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shot {
    pub what: What,
    pub bmp: bool,
}

impl Shot {
    pub const fn png(what: What) -> Self {
        Self { what, bmp: false }
    }

    /// What follows the word `screenshot`: `all`, `window`, `screen` or a
    /// screen's number, then `bmp` or `png`, each if wanted. None if it is
    /// anything else.
    pub fn asked(words: &[u8], screens: usize) -> Option<Self> {
        let mut shot = Self::png(What::All);
        let mut words = words.split(|&byte| byte == b' ').filter(|word| !word.is_empty());
        let mut word = words.next();
        let what = match word {
            Some(b"all") => Some(What::All),
            Some(b"window") => Some(What::Window),
            Some(b"screen") => Some(What::Screen(None)),
            Some(&[digit @ b'1'..=b'9']) if usize::from(digit - b'1') < screens => Some(What::Screen(Some(usize::from(digit - b'1')))),
            _ => None,
        };
        if let Some(what) = what {
            shot.what = what;
            word = words.next();
        }
        match word {
            None | Some(b"png") => {}
            Some(b"bmp") => shot.bmp = true,
            Some(_) => return None,
        }
        words.next().is_none().then_some(shot)
    }

    /// How its file's name ends.
    pub const fn ending(self) -> &'static str {
        if self.bmp { "bmp" } else { "png" }
    }
}

/// Where the pixels start.
const HEADER: usize = 14 + 40;
const MASKS: usize = 12;

/// A chosen format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub width: u32,
    pub height: u32,
    pub bits: u16,
    /// One of so many pixels is kept, both ways.
    pub step: u32,
    pub bytes: usize,
}

/// The best format for `width` x `height` pixels in at most `room` bytes.
pub fn plan(width: u32, height: u32, room: usize) -> Option<Plan> {
    if width == 0 || height == 0 {
        return None;
    }
    [(1, 24), (1, 16), (2, 24), (2, 16)].into_iter().find_map(|(step, bits)| {
        let (width, height) = (width.div_ceil(step), height.div_ceil(step));
        let start = if bits == 16 { HEADER + MASKS } else { HEADER };
        let bytes = pitch(width, bits).checked_mul(height as usize)?.checked_add(start)?;
        (bytes <= room).then_some(Plan { width, height, bits, step, bytes })
    })
}

/// A row's bytes, padded to four.
fn pitch(width: u32, bits: u16) -> usize {
    (width as usize * bits as usize).div_ceil(32) * 4
}

/// Start the file `plan` describes in `out`; none if it has no room there.
pub fn start(plan: &Plan, out: &mut [u8]) -> Option<()> {
    let out = out.get_mut(..plan.bytes)?;
    let start = plan.bytes - pitch(plan.width, plan.bits) * plan.height as usize;
    out[..start].fill(0);
    out[..2].copy_from_slice(b"BM");
    let mut put = |at: usize, value: u32| out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    put(2, plan.bytes as u32);
    put(10, start as u32);
    put(14, 40);
    put(18, plan.width);
    put(22, plan.height);
    put(26, 1 | u32::from(plan.bits) << 16);
    if plan.bits == 16 {
        // The colours have masks of their own.
        put(30, 3);
        put(54, 0xf800);
        put(58, 0x07e0);
        put(62, 0x001f);
    }
    put(34, (plan.bytes - start) as u32);
    Some(())
}

/// Put row `y` of the canvas, all of its opaque pixels, into the file; none
/// if the row or the file is too short.
pub fn row(plan: &Plan, y: u32, pixels: &[u32], out: &mut [u8]) -> Option<()> {
    if y % plan.step != 0 {
        return Some(());
    }
    let pitch = pitch(plan.width, plan.bits);
    // The file's first row is the bottom one.
    let below = (y / plan.step).checked_add(1).filter(|&rows| rows <= plan.height)?;
    let at = plan.bytes - below as usize * pitch;
    // Counted from the end, the last row of the file is the top one.
    let line = out.get_mut(at..at + pitch)?;
    if pixels.len().div_ceil(plan.step as usize) < plan.width as usize {
        return None;
    }
    line[pitch - 3..].fill(0);
    for (x, pixel) in pixels.iter().step_by(plan.step as usize).take(plan.width as usize).enumerate() {
        let [b, g, r, _] = pixel.to_le_bytes();
        if plan.bits == 24 {
            line[3 * x..3 * x + 3].copy_from_slice(&[b, g, r]);
        } else {
            let short = u16::from(r >> 3) << 11 | u16::from(g >> 2) << 5 | u16::from(b >> 3);
            line[2 * x..2 * x + 2].copy_from_slice(&short.to_le_bytes());
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bmp::Picture;

    const FILE: usize = 4 << 20;

    fn write(plan: &Plan, canvas: &[u32], width: u32, out: &mut [u8]) -> Option<usize> {
        start(plan, out)?;
        for (y, line) in canvas.chunks(width as usize).enumerate() {
            row(plan, y as u32, line, out)?;
        }
        Some(plan.bytes)
    }

    #[test]
    fn words_name_a_picture() {
        let shot = |what, bmp| Some(Shot { what, bmp });
        for (words, want) in [
            ("", shot(What::All, false)), ("  all ", shot(What::All, false)), ("window", shot(What::Window, false)),
            ("screen bmp", shot(What::Screen(None), true)), ("2 png", shot(What::Screen(Some(1)), false)), ("bmp", shot(What::All, true)),
            ("3", None), ("0", None), ("now", None), ("bmp window", None), ("all bmp x", None), ("allbmp", None),
        ] {
            assert_eq!(Shot::asked(words.as_bytes(), 2), want, "{words}");
        }
    }

    #[test]
    fn every_canvas_fits_a_file() {
        let chosen = |w, h| plan(w, h, FILE).map(|p| (p.width, p.height, p.bits));
        assert_eq!(chosen(1280, 720), Some((1280, 720, 24)));
        assert_eq!(chosen(1920, 1080), Some((1920, 1080, 16)));
        // Two screens side by side.
        assert_eq!(chosen(3840, 1080), Some((1920, 540, 24)));
        assert_eq!(chosen(0, 5), None);
        assert_eq!(plan(1280, 720, 100), None);
    }

    #[test]
    fn a_written_picture_reads_back() {
        let (width, height) = (7u32, 5u32);
        let canvas: Vec<u32> = (0..width * height).map(|i| 0xff00_0000 | i * 0x0007_0b05).collect();
        for step in [1, 2] {
            for bits in [16, 24] {
                let (w, h) = (width.div_ceil(step), height.div_ceil(step));
                let start = if bits == 16 { 66 } else { 54 };
                let plan = Plan { width: w, height: h, bits, step, bytes: start + pitch(w, bits) * h as usize };
                let mut out = vec![0xaa; plan.bytes + 9];
                assert_eq!(write(&plan, &canvas, width, &mut out), Some(plan.bytes));
                assert!(out[plan.bytes..].iter().all(|&b| b == 0xaa));
                let picture = Picture::parse(&out[..plan.bytes]).unwrap();
                assert_eq!((picture.width, picture.height), (w, h));
                for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
                    let (want, got) = (canvas[(y * step * width + x * step) as usize], picture.pixel(x, y));
                    let near = want.to_le_bytes().into_iter().zip(got.to_le_bytes()).all(|(a, b)| a.abs_diff(b) < 8);
                    assert!(if bits == 24 { want == got } else { near }, "{want:#x} {got:#x}");
                }
                // Too little room for the file, or a canvas cut short.
                assert_eq!(write(&plan, &canvas, width, &mut out[..plan.bytes - 1]), None);
                assert_eq!(write(&plan, &canvas[..3], width, &mut out), None);
            }
        }
    }
}
