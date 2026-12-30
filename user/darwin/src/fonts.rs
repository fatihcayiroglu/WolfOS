//! Letters: WolfOS has one family of fonts, whatever a program asks for
//! (ADR-0517). They are drawn as elsewhere in WolfOS where a text stands
//! upright, and by their outlines where it is turned or very large.

use crate::{font, lock::Again};
pub use font::{Letter, Look};
use wolfos_cocoa::{path::Path, shape::Point};
use wolfos_model::font::Pen;

pub const FAMILY: &str = "Wolf Sans";
pub const FIXED: &str = "Wolf Mono";
/// Units to an em of all fonts.
const UNITS: f64 = 256.;

static LOCK: Again = Again::new();
fn alone<T>(what: impl FnOnce() -> T) -> T {
    LOCK.shut();
    let back = what();
    LOCK.open();
    back
}
pub fn advance(look: Look, ch: char) -> f64 {
    alone(|| font::advance(look, ch)).into()
}
/// How far a line reaches above and below where its letters stand.
pub fn height(look: Look) -> (f64, f64) {
    let (up, down) = font::height(look);
    (up.into(), down.into())
}
pub fn with_letter<T>(look: Look, ch: char, what: impl FnOnce(&Letter) -> T) -> T {
    alone(|| what(&font::letter(look, ch)))
}

struct Outline {
    path: Path,
    by: f64,
    slant: f64,
    open: bool,
}
impl Outline {
    fn place(&self, (x, y): (i32, i32)) -> Point {
        Point { x: (f64::from(x) + f64::from(y) * self.slant) * self.by, y: f64::from(y) * self.by }
    }
}
impl Pen for Outline {
    fn begin(&mut self, to: (i32, i32)) {
        if self.open {
            self.path.close();
        }
        self.open = true;
        let to = self.place(to);
        self.path.go(to.x, to.y);
    }
    fn line(&mut self, to: (i32, i32)) {
        let to = self.place(to);
        self.path.line(to.x, to.y);
    }
    fn curve(&mut self, by: (i32, i32), to: (i32, i32)) {
        self.path.bow(self.place(by), self.place(to));
    }
}
/// A letter's outline, upwards from where it stands, for an em of `size`.
pub fn outline(look: Look, size: f64, ch: char) -> Path {
    alone(|| {
        let mut fonts = font::FONTS.get();
        let (n, glyph) = fonts.find(ch);
        let mut pen = Outline { path: Path::default(), by: size / UNITS, slant: if look.slanted { 0.2 } else { 0. }, open: false };
        if let Some(font) = fonts.font(n)
            && font.draw(glyph, &mut pen).is_some()
        {
            pen.path.close();
            return pen.path;
        }
        Path::default()
    })
}
