//! WolfOS desktop application "view" (ADR-0444, ADR-0456, ADR-0529), in
//! Rust: shows BMP, PNG and JPEG pictures, and changes copies of them.
//!
//!     view FILE | FOLDER
//!
//! A picture is shown whole and never larger than it is, held as its camera
//! was; + and - (or the buttons) go through larger and smaller sizes, 1 shows
//! every pixel once and 0 the whole picture again. The arrows and the pointer
//! move a picture that is larger than the window. Page Up, Page Down, and the
//! left and right arrows of a whole picture, show the others in its folder; P
//! goes through them by itself, and T shows all of them small.
//!
//! E changes the picture: R and L turn it, F mirrors it, C cuts it to what is
//! dragged over, or an arrow's side a little shorter, [ ] and { } change light
//! and contrast, G takes the colours, U takes the last change back and S saves
//! a copy as data/view/NAME-N. Tab goes through the buttons. Q, Escape or the
//! close button quits. It exits 0, or 2 if the first picture can't be shown.
//!
//! The file stays in memory and is read again for each size: only the
//! pixels the window shows are ever made, so a picture may be far larger
//! than what a program can hold. Sizes are in the screen's own pixels
//! (ADR-0457).
#![no_std]
#![no_main]

extern crate alloc;
#[macro_use]
extern crate wolfos;

#[path = "../../model/src/bmp.rs"]
mod bmp;
#[path = "../../model/src/deflate.rs"]
mod deflate;
#[path = "../../model/src/jpeg.rs"]
mod jpeg;
#[path = "../../model/src/jpeg_writer.rs"]
mod jpeg_writer;
#[path = "../../model/src/picture_edit.rs"]
mod picture_edit;
#[path = "../../model/src/picture_view.rs"]
mod picture_view;
#[path = "../../model/src/png.rs"]
mod png;
#[path = "../../model/src/png_writer.rs"]
mod png_writer;

use alloc::{boxed::Box, format, string::String, vec::Vec};
use picture_edit::{Edit, Way};
use picture_view::{Scaler, View, Zoom};
use wolfos::access::{Access, Role, SELECTED};
use wolfos::look::{Language, Look, Theme};
use wolfos::{pixel, File, Gfx, Image, NewFile, Window, EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_POINTER, EV_RESIZE, EV_SCALE, EV_WHEEL};

/// The bar under the picture.
const BAR: u32 = 24;
/// Sizes there are to go through.
const SIZES: u32 = picture_view::STEPS.len() as u32;
/// The largest window a program gets, and the smallest this one asks for.
const LARGEST: (u32, u32) = (1024, 768);
const SMALLEST: (u32, u32) = (320, 120);
/// Pictures of WolfGPU's are at most this on a side.
const TILE: u32 = 256;
/// Three 8K screens: a small file can claim many more, and they would all be
/// read for each size.
const MOST_PIXELS: u64 = 100_000_000;
const BACKGROUND: u32 = 0xff11_151d;
/// What is around a picture is dark in every look; the bar is as the desktop.
const TEXT: u32 = 0xfff0_f0f0;
/// A letter's width and height.
const CELL: (i32, i32) = (6, 8);

/// Pixels held at once of a picture whose rows are not in the order seen.
const BAND: u32 = 2 << 20;
/// The most a file holds, and how well a copy is kept until it fits: quality
/// and whether the colours are at half size.
const FILE: usize = 4 << 20;
const QUALITIES: [(u8, bool); 4] = [(92, false), (85, true), (70, true), (50, true)];
/// A picture of all of them: its cell, and the room in it for the picture.
const CELLS: (i32, i32) = (112, 104);
const SMALL: (u32, u32) = (104, 80);
/// Between two pictures that are shown one after the other, in ticks.
const SHOW: u64 = 500;
/// The folder a program may write in.
const OWN: &str = "data/view";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Do {
    Before,
    Next,
    Smaller,
    Larger,
    Actual,
    Fit,
    All,
    Show,
    Edit,
    Done,
    Turn(bool),
    Mirror,
    Cut,
    /// Contrast or light, more or less.
    Tone(bool, bool),
    Grey,
    Undo,
    Save,
}

type Button = (&'static str, &'static str, Do);
const LOOKING: [Button; 9] = [
    ("<", "previous picture", Do::Before), (">", "next picture", Do::Next), ("-", "smaller", Do::Smaller), ("+", "larger", Do::Larger), ("1:1", "actual size", Do::Actual),
    ("Fit", "whole picture", Do::Fit), ("All", "all pictures", Do::All), ("Play", "one after the other", Do::Show), ("Edit", "change it", Do::Edit),
];
const CHANGING: [Button; 13] = [
    ("Done", "done changing", Do::Done), ("Left", "turn left", Do::Turn(false)), ("Right", "turn right", Do::Turn(true)), ("Flip", "mirror", Do::Mirror),
    ("Cut", "cut", Do::Cut), ("Light-", "darker", Do::Tone(false, false)), ("Light+", "lighter", Do::Tone(false, true)),
    ("Contrast-", "less contrast", Do::Tone(true, false)), ("Contrast+", "more contrast", Do::Tone(true, true)), ("Grey", "without colours", Do::Grey),
    ("Undo", "undo", Do::Undo), ("Save", "save a copy", Do::Save), ("Fit", "whole picture", Do::Fit),
];

static mut LIST: Gfx = Gfx::new();
static mut ACCESS: Access = Access::new();
static mut PACK: png_writer::Work = png_writer::Work::EMPTY;

/// `count` zeroes, or why not.
fn room<T: Clone + Default>(count: usize) -> Result<Vec<T>, &'static str> {
    let mut room = Vec::new();
    room.try_reserve_exact(count).map_err(|_| "too large for a program's memory")?;
    room.resize(count, T::default());
    Ok(room)
}

fn load(path: &str) -> Result<Vec<u8>, &'static str> {
    let info = wolfos::file_info(path).map_err(|_| "no such file")?;
    if info.folder {
        return Err("a folder");
    }
    let mut file = File::open(path).map_err(|_| "cannot be read")?;
    let mut bytes = room(info.size as usize)?;
    let mut at = 0;
    while at < bytes.len() {
        let end = bytes.len().min(at + 4096);
        match file.read(&mut bytes[at..end]) {
            Ok(n) if n > 0 => at += n,
            _ => return Err("cannot be read"),
        }
    }
    Ok(bytes)
}

/// A checked file of a known kind.
enum Picture<'a> {
    Bmp(bmp::Picture<'a>),
    Png(png::Picture<'a>),
    Jpeg(jpeg::Picture<'a>),
}

const DAMAGED: &str = "damaged";
const UNKNOWN: &str = "of a kind not supported";

impl<'a> Picture<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        match bmp::Picture::parse(bytes) {
            Err(bmp::Error::NotBmp) => {}
            Err(bmp::Error::Damaged) => return Err(DAMAGED),
            Err(bmp::Error::Unsupported) => return Err(UNKNOWN),
            Ok(picture) => return Ok(Self::Bmp(picture)),
        }
        match png::Picture::parse(bytes) {
            Err(png::Error::NotPng) => {}
            Err(png::Error::Unsupported) => return Err(UNKNOWN),
            Err(_) => return Err(DAMAGED),
            Ok(picture) => return Ok(Self::Png(picture)),
        }
        match jpeg::Picture::parse(bytes) {
            Err(jpeg::Error::NotJpeg) => Err("not a BMP, PNG or JPEG picture"),
            Err(jpeg::Error::Unsupported) => Err(UNKNOWN),
            Err(_) => Err(DAMAGED),
            Ok(picture) => Ok(Self::Jpeg(picture)),
        }
    }

    fn size(&self) -> (u32, u32) {
        match self {
            Self::Bmp(p) => (p.width, p.height),
            Self::Png(p) => (p.width, p.height),
            Self::Jpeg(p) => (p.width, p.height),
        }
    }

    /// Each row of pixels from the top, while `each` wants more.
    fn rows(&self, mut each: impl FnMut(u32, &[u32]) -> bool) -> Result<(), &'static str> {
        match self {
            Self::Bmp(p) => {
                let mut line = room(p.width as usize)?;
                for y in 0..p.height {
                    for (x, pixel) in (0..).zip(line.iter_mut()) {
                        *pixel = p.pixel(x, y) | 0xff00_0000;
                    }
                    if !each(y, &line) {
                        break;
                    }
                }
                Ok(())
            }
            Self::Png(p) => {
                let mut window = room::<u8>(deflate::WINDOW)?;
                let window = window.first_chunk_mut().ok_or(DAMAGED)?;
                match p.rows(window, &mut room(p.work())?, &mut room(p.kept())?, each) {
                    Ok(()) | Err(png::Error::Stopped) => Ok(()),
                    Err(_) => Err(DAMAGED),
                }
            }
            Self::Jpeg(p) => {
                let mut work = Box::new(jpeg::Work::EMPTY);
                let line = &mut room(p.width as usize)?;
                match p.rows(&mut work, &mut room(p.coefficients())?, &mut room(p.samples())?, line, each) {
                    Ok(()) | Err(jpeg::Error::Stopped) => Ok(()),
                    Err(jpeg::Error::Unsupported) => Err(UNKNOWN),
                    Err(_) => Err(DAMAGED),
                }
            }
        }
    }
}

/// The open file, and which part of it is shown how large, in pixels.
struct Shown {
    bytes: Vec<u8>,
    view: View,
    zoom: Zoom,
    edit: Edit,
    /// What it was before each change, and whether the last was not saved.
    before: Vec<Edit>,
    unsaved: bool,
}

/// The window: its size in units, and its pixels to a hundred of them.
#[derive(Clone, Copy)]
struct Place {
    size: (u32, u32),
    percent: u16,
    /// The bar's height.
    bar: u32,
}

impl Place {
    /// The units there are for a picture.
    fn room(&self) -> (u32, u32) {
        (self.size.0.clamp(1, LARGEST.0), self.size.1.saturating_sub(self.bar).clamp(1, LARGEST.1))
    }

    /// And their pixels.
    fn pixels(&self) -> (u32, u32) {
        let room = self.room();
        (pixel(room.0, self.percent), pixel(room.1, self.percent))
    }

    /// The units that show any of `len` pixels from pixel `at`.
    fn units(&self, at: u32, len: u32) -> (u32, u32) {
        let percent = u32::from(self.percent);
        (at * 100 / percent, ((at + len) * 100 - 1) / percent + 1)
    }
}

fn open(path: &str, window: Option<(u32, u32)>) -> Result<Shown, &'static str> {
    let bytes = load(path)?;
    let source = Picture::parse(&bytes)?.size();
    if u64::from(source.0) * u64::from(source.1) > MOST_PIXELS {
        return Err("of too many pixels");
    }
    let window = window.unwrap_or((LARGEST.0, LARGEST.1 - BAR));
    let edit = Edit::new(source, Way::noted(picture_edit::noted(&bytes)));
    Ok(Shown { view: View::new(edit.size(), window, Zoom::Fit), bytes, zoom: Zoom::Fit, edit, before: Vec::new(), unsaved: false })
}

/// A strip of the window, as wide as the picture in it: an image of WolfGPU's
/// for every so many units, used again for each strip.
struct Strip {
    /// Units to a tile, and the first tile's.
    step: u32,
    left: u32,
    images: Vec<(Image, u32, u32)>,
    /// Pixels in a row, and the rows it holds.
    width: u32,
    rows: u32,
    pixels: Vec<u32>,
}

impl Strip {
    fn new(place: Place, (left, right): (u32, u32)) -> Result<Self, &'static str> {
        let step = TILE * 100 / u32::from(place.percent.max(100));
        let first = |unit: u32| pixel(unit, place.percent);
        let width = first(right) - first(left);
        // Lower ones where other programs hold most of WolfGPU's memory.
        for rows in [TILE, TILE / 4, TILE / 16] {
            let mut images = Vec::new();
            for from in (left..right).step_by(step as usize) {
                let to = (from + step).min(right);
                match Image::new(first(to) - first(from), rows) {
                    Ok(image) => images.push((image, from, to)),
                    Err(_) => break,
                }
            }
            if images.last().is_some_and(|last| last.2 == right) {
                return Ok(Self { step, left, images, width, rows, pixels: room((width * rows) as usize)? });
            }
        }
        Err("cannot be shown: too many pictures are open")
    }

    /// Show the rows made so far as the units from `top` to `bottom`.
    fn show(&self, window: &Window, list: &mut Gfx, place: Place, (top, bottom): (u32, u32)) -> Result<(), &'static str> {
        const REFUSED: &str = "cannot be drawn";
        let first = |unit: u32| pixel(unit, place.percent);
        let height = first(bottom) - first(top);
        list.reset();
        let mut part = Vec::new();
        for (image, from, to) in &self.images {
            let (at, w) = (first(*from) - first(self.left), first(*to) - first(*from));
            part.clear();
            for row in self.pixels.chunks_exact(self.width as usize).take(height as usize) {
                part.extend_from_slice(&row[at as usize..(at + w) as usize]);
            }
            image.fill(&part).map_err(|_| REFUSED)?;
            list.stretch(image, (0, 0, w as u16, height as u16), (*from as i16, top as i16), ((to - from) as u16, (bottom - top) as u16));
        }
        window.draw(list).map(|_| ()).map_err(|_| REFUSED)
    }
}

impl Shown {
    /// Read the picture for the part of it that is shown, and draw that in
    /// the middle of what the window has above the bar, strip by strip.
    fn draw(&self, window: &Window, list: &mut Gfx, place: Place) -> Result<(), &'static str> {
        let ((all_w, all_h), (w, h)) = (place.pixels(), self.view.part());
        let (left, top) = ((all_w - w.min(all_w)) / 2, (all_h - h.min(all_h)) / 2);
        // Whole units, so a pixel or so around the picture too.
        let ((x0, x1), (y0, y1)) = (place.units(left, w), place.units(top, h));
        let ((x1, y1), first) = ((x1.min(place.room().0), y1.min(place.room().1)), |unit: u32| pixel(unit, place.percent));
        let mut strip = Strip::new(place, (x0, x1))?;
        let room_units = place.room();
        list.reset();
        for (x, y, to_x, to_y) in [(0, 0, room_units.0, y0), (0, y1, room_units.0, room_units.1), (0, y0, x0, y1), (x1, y0, room_units.0, y1)] {
            if x < to_x && y < to_y {
                list.rect(x as i16, y as i16, (to_x - x) as u16, (to_y - y) as u16, BACKGROUND);
            }
        }
        window.draw(list).map_err(|_| "cannot be drawn")?;
        // As many units to a strip as it has rows for.
        let step = (strip.rows * 100 / u32::from(place.percent.max(100))).min(strip.step).max(1);
        let (mut from, mut failed) = (y0, None);
        strip.pixels.fill(BACKGROUND);
        self.rows(self.view, BACKGROUND, |at, pixels| {
            let row = top + at;
            let line = ((row - first(from)) * strip.width + left - first(x0)) as usize;
            strip.pixels[line..line + w as usize].copy_from_slice(pixels);
            let to = (from + step).min(y1);
            if at + 1 == h || row + 1 == first(to) {
                failed = failed.or(strip.show(window, list, place, (from, to)).err());
                strip.pixels.fill(BACKGROUND);
                from = to;
            }
            failed.is_none()
        })?;
        failed.map_or(Ok(()), Err)
    }

    /// Each row of what `view` shows of the changed picture, from the top,
    /// while `each` wants more.
    fn rows(&self, view: View, background: u32, mut each: impl FnMut(u32, &[u32]) -> bool) -> Result<(), &'static str> {
        let picture = Picture::parse(&self.bytes)?;
        let (tones, way) = (self.edit.tones(), self.edit.way);
        let (left, top, wide, high) = self.edit.area;
        let (w, h) = view.part();
        // Turned, the rows seen first may be the last ones read: a band of
        // them is collected at a time.
        let band = if way.keeps_rows() { h } else { (BAND / w).clamp(1, h) };
        let mut held: Vec<u32> = room(if way.keeps_rows() { w } else { w * band } as usize)?;
        let mut wanted = true;
        for from in (0..h).step_by(band as usize) {
            let part = View { corner: (view.corner.0, view.corner.1 + from), window: (w, band.min(h - from)), ..view };
            let back = self.edit.back(&part);
            let own = back.part();
            let (mut sums, mut out) = (room(own.0 as usize)?, room(own.0 as usize)?);
            let mut scaler = Scaler::new(back, background, &mut sums, &mut out).ok_or(DAMAGED)?;
            picture.rows(|y, row| {
                let Some(y) = y.checked_sub(top) else { return true };
                let Some(row) = row.get(left as usize..(left + wide) as usize).filter(|_| y < high) else { return false };
                let more = scaler.feed(y, row, |at, pixels| {
                    if way.keeps_rows() {
                        held.copy_from_slice(pixels);
                        if way.mirror {
                            held.reverse();
                        }
                        tones.apply(&mut held);
                        wanted = wanted && each(at, &held);
                        return;
                    }
                    for (x, pixel) in (0..).zip(pixels) {
                        let (x, y) = way.to(own, (x, at));
                        held[(y * w + x) as usize] = *pixel;
                    }
                });
                more && wanted
            })?;
            if !way.keeps_rows() {
                tones.apply(&mut held);
                for (at, row) in (from..h.min(from + band)).zip(held.chunks_exact(w as usize)) {
                    wanted = wanted && each(at, row);
                }
            }
            if !wanted {
                break;
            }
        }
        Ok(())
    }

    /// Something was done to it.
    fn changed(&mut self, edit: Edit, window: (u32, u32)) -> bool {
        if edit == self.edit {
            return false;
        }
        self.before.push(core::mem::replace(&mut self.edit, edit));
        self.show_edit(window);
        true
    }

    fn undo(&mut self, window: (u32, u32)) -> bool {
        let Some(edit) = self.before.pop() else { return false };
        self.edit = edit;
        self.show_edit(window);
        true
    }

    fn show_edit(&mut self, window: (u32, u32)) {
        self.unsaved = !self.before.is_empty();
        if self.edit.size() != self.view.source {
            self.zoom = Zoom::Fit;
            self.view = View::new(self.edit.size(), window, Zoom::Fit);
        }
    }

    /// Save it as it is seen, beside the other copies: the name it got.
    fn save(&self, path: &str) -> Result<String, &'static str> {
        let size = self.edit.size();
        let whole = View::new(size, size, Zoom::Percent(100));
        let mut out: Vec<u8> = room(FILE)?;
        let photo = matches!(Picture::parse(&self.bytes)?, Picture::Jpeg(_));
        // What lets through is on white then.
        const PAPER: u32 = 0xffff_ffff;
        let len = if photo {
            // Four samples a pixel are too much for the largest from the start.
            let first = usize::from(u64::from(size.0) * u64::from(size.1) > 6_000_000);
            let mut len = None;
            for (quality, half) in &QUALITIES[first..] {
                let mut band = room(jpeg_writer::Writer::band(size.0, *half))?;
                let mut writer = jpeg_writer::Writer::new(size, *quality, *half, &mut band, &mut out).ok_or(UNKNOWN)?;
                self.rows(whole, PAPER, |_, row| writer.row(row))?;
                len = writer.finish();
                if len.is_some() {
                    break;
                }
            }
            len
        } else {
            let mut above = room(3 * size.0 as usize)?;
            // SAFETY: the program has one thread; only this refers to it.
            let work = unsafe { &mut *(&raw mut PACK) };
            *work = png_writer::Work::EMPTY;
            let mut writer = png_writer::Writer::new(size.0, size.1, work, &mut above, &mut out).ok_or(UNKNOWN)?;
            self.rows(whole, PAPER, |_, row| writer.row(row))?;
            writer.finish()
        }
        .ok_or("larger than a file may be: cut it")?;
        let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
        let base = name.rsplit_once('.').map_or(name, |(base, _)| base);
        // A copy of a copy is the next copy.
        let base = base.rsplit_once('-').filter(|(_, n)| !n.is_empty() && n.bytes().all(|byte| byte.is_ascii_digit())).map_or(base, |(base, _)| base);
        let ending = if photo { "jpg" } else { "png" };
        let end = (0..=base.len().min(23)).rfind(|&at| base.is_char_boundary(at)).unwrap_or(0);
        let name = (1..10_000).map(|n| format!("{}-{n}.{ending}", &base[..end])).find(|name| wolfos::file_info(&format!("{OWN}/{name}")).is_err());
        let name = name.ok_or("not saved: too many copies")?;
        let saved = NewFile::create(&name).and_then(|mut file| file.write(&out[..len]).and_then(|()| file.save()));
        saved.map_err(|_| "not saved: the disk is full or takes no files")?;
        Ok(name)
    }

    /// The same place seen in another size.
    fn zoom(&mut self, zoom: Zoom, window: (u32, u32)) -> bool {
        let next = self.view.around(View::new(self.view.source, window, zoom));
        self.zoom = zoom;
        core::mem::replace(&mut self.view, next) != next
    }

    fn pan(&mut self, dx: i32, dy: i32) -> bool {
        let next = self.view.moved(dx, dy);
        core::mem::replace(&mut self.view, next) != next
    }
}

/// The bar: its buttons, which of them the keyboard is on, and what it says.
/// The window's own words, for a desktop in Turkish (ADR-0533).
const TURKISH: &[(&str, &str)] = &[
    ("Pictures", "Resimler"), ("Fit", "Sığdır"), ("All", "Tümü"), ("Play", "Oynat"), ("Edit", "Düzenle"), ("Done", "Bitti"), ("Left", "Sola"),
    ("Right", "Sağa"), ("Flip", "Çevir"), ("Cut", "Kes"), ("Light-", "Işık-"), ("Light+", "Işık+"), ("Contrast-", "Karşıt-"),
    ("Contrast+", "Karşıt+"), ("Grey", "Gri"), ("Undo", "Geri al"), ("Save", "Kaydet"), ("previous picture", "önceki resim"),
    ("next picture", "sonraki resim"), ("smaller", "küçült"), ("larger", "büyüt"), ("actual size", "asıl boyut"), ("whole picture", "bütün resim"),
    ("all pictures", "bütün resimler"), ("one after the other", "birbiri ardına"), ("change it", "değiştir"), ("done changing", "değiştirme bitti"),
    ("turn left", "sola döndür"), ("turn right", "sağa döndür"), ("mirror", "aynala"), ("cut", "kes"), ("darker", "daha koyu"),
    ("lighter", "daha açık"), ("less contrast", "daha az karşıtlık"), ("more contrast", "daha çok karşıtlık"), ("without colours", "renksiz"),
    ("undo", "geri al"), ("save a copy", "kopya kaydet"), ("status", "durum"), ("No pictures here", "Burada resim yok"),
    ("can't be shown", "gösterilemiyor"), ("too large for a program's memory", "bir programın belleği için çok büyük"),
    ("no such file", "böyle bir dosya yok"), ("a folder", "bir klasör"), ("cannot be read", "okunamıyor"), ("damaged", "bozuk"),
    ("of a kind not supported", "desteklenmeyen bir tür"), ("not a BMP, PNG or JPEG picture", "BMP, PNG ya da JPEG resmi değil"),
    ("of too many pixels", "çok fazla piksel var"), ("cannot be shown: too many pictures are open", "gösterilemiyor: çok fazla resim açık"),
    ("cannot be drawn", "çizilemiyor"), ("larger than a file may be: cut it", "bir dosya için çok büyük: kırpın"),
    ("not saved: too many copies", "kaydedilmedi: çok fazla kopya"),
    ("not saved: the disk is full or takes no files", "kaydedilmedi: disk dolu ya da dosya almıyor"), ("no picture is chosen", "seçili resim yok"),
    ("Not saved: S saves a copy, the same again leaves it", "Kaydedilmedi: S kopya kaydeder, aynısı bir daha bırakır"),
    ("Drag over what stays, or arrows move an edge in", "Kalacak yeri sürükleyin ya da oklar kenarı içeri alır"),
];

struct Bar {
    /// Whose language it is written in.
    look: Look,
    changing: bool,
    on: Option<usize>,
    /// Whether what is dragged over next stays and the rest is cut off.
    cutting: bool,
    playing: bool,
    said: String,
}

impl Bar {
    fn buttons(&self) -> &'static [Button] {
        if self.changing { &CHANGING } else { &LOOKING }
    }

    /// Where button `n` is in a bar so many units wide: left end, row and
    /// width.
    fn button(&self, n: usize, wide: u32) -> (i32, i32, i32) {
        let (mut x, mut row) = (4, 0);
        for (at, (label, ..)) in self.buttons().iter().enumerate() {
            let width = self.look.own(label, TURKISH).chars().count() as i32 * CELL.0 + 14;
            if x + width + 4 > wide as i32 && x > 4 {
                (x, row) = (4, row + 1);
            }
            if at == n {
                return (x, row, width);
            }
            x += width + 4;
        }
        (x, row, 0)
    }

    /// With a line of its own for what is said while the picture is changed.
    fn height(&self, wide: u32) -> u32 {
        (self.button(usize::MAX, wide).1 as u32 + 1 + u32::from(self.changing)) * BAR
    }

    fn at(&self, (x, y): (i32, i32), place: Place) -> Option<Do> {
        let y = y - place.size.1.saturating_sub(place.bar) as i32;
        let buttons = self.buttons().iter().enumerate();
        buttons.map(|(n, button)| (self.button(n, place.size.0), button.2)).find(|((left, row, width), _)| y / BAR as i32 == *row && (*left..left + width).contains(&x)).map(|found| found.1)
    }

    fn pressed(&self, does: Do) -> bool {
        self.cutting && does == Do::Cut || self.playing && does == Do::Show
    }

    /// Draw it, and what is wrong with the picture if anything is.
    fn draw(&self, window: &Window, list: &mut Gfx, shown: &Result<Shown, &'static str>, (place, look): (Place, Look), (which, name): (&str, &str)) -> bool {
        let (colours, size) = (look.colours(), place.size);
        list.reset();
        let mut about = String::from(which);
        match shown {
            Err(why) => {
                list.clear(BACKGROUND).text(8, 8, TEXT, 1, look.own(why, TURKISH));
            }
            Ok(shown) => {
                let (w, h) = shown.view.source;
                about = format!("{w}x{h}  {}%  {which}", shown.view.percent());
            }
        }
        // SAFETY: the program has one thread; only this refers to it.
        let access = unsafe { &mut *(&raw mut ACCESS) };
        access.reset();
        let top = size.1.saturating_sub(place.bar) as i32;
        access.add(Role::Picture, name, &about, (0, 0, size.0 as i32, top));
        list.rect(0, top as i16, size.0 as u16, place.bar as u16, colours.ground);
        // Black buttons on black would not be seen.
        let (ground, ink) = if look.theme == Theme::Strong { (colours.text, colours.ground) } else { (colours.button, colours.text) };
        let (mut left, mut line) = (0, 0);
        for (n, (label, whole, does)) in self.buttons().iter().enumerate() {
            let (x, row, width) = self.button(n, size.0);
            let y = top + row * BAR as i32 + 3;
            let high = BAR as i32 - 6;
            if self.on == Some(n) {
                list.rect(x as i16 - 2, y as i16 - 2, width as u16 + 4, high as u16 + 4, colours.text);
                list.rect(x as i16 - 1, y as i16 - 1, width as u16 + 2, high as u16 + 2, colours.ground);
            }
            let (ground, ink) = if self.pressed(*does) { (colours.accent, colours.on_accent) } else { (ground, ink) };
            list.rect(x as i16, y as i16, width as u16, high as u16, ground);
            list.text(x as i16 + 7, (y + (high - CELL.1) / 2) as i16, ink, 1, look.own(label, TURKISH));
            if let Some(part) = access.add(Role::Button, look.own(whole, TURKISH), "", (x, y, width, high)) {
                access.state(part, if self.pressed(*does) { SELECTED } else { 0 });
            }
            (left, line) = (x + width + 10, row);
        }
        if self.changing {
            (left, line) = (4, line + 1);
        }
        let about = if self.said.is_empty() { &about } else { look.own(&self.said, TURKISH) };
        let fits = ((size.0 as i32 - left - 4) / CELL.0).max(0) as usize;
        let end = about.char_indices().nth(fits).map_or(about.len(), |(at, _)| at);
        list.text(left as i16, (top + line * BAR as i32 + (BAR as i32 - CELL.1) / 2) as i16, colours.text, 1, &about[..end]);
        if let Some(part) = access.add(Role::Label, look.own("status", TURKISH), about, (left, top + line * BAR as i32, size.0 as i32 - left, BAR as i32)) {
            access.state(part, wolfos::access::LIVE);
        }
        let _ = window.describe(access, self.on.map(|n| n + 1));
        window.draw(list).is_ok()
    }
}

/// All pictures of a folder, small.
struct All {
    chosen: usize,
    /// The next one to be drawn, and what the page begins with.
    next: usize,
    first: usize,
}

impl All {
    fn grid(place: Place) -> (usize, usize) {
        (((place.size.0 as i32 / CELLS.0).max(1)) as usize, ((place.size.1 as i32 / CELLS.1).max(1)) as usize)
    }

    /// Where picture `n` is, if it is on the page.
    fn cell(&self, n: usize, place: Place) -> Option<(i32, i32)> {
        let (columns, rows) = Self::grid(place);
        let at = n.checked_sub(self.first).filter(|&at| at < columns * rows)?;
        Some(((at % columns) as i32 * CELLS.0, (at / columns) as i32 * CELLS.1))
    }

    fn at(&self, (x, y): (i32, i32), place: Place, count: usize) -> Option<usize> {
        (self.first..count).find(|&n| self.cell(n, place).is_some_and(|(left, top)| (left..left + CELLS.0).contains(&x) && (top..top + CELLS.1).contains(&y)))
    }

    /// Choose another. Whether the page is to be drawn again.
    fn choose(&mut self, to: usize, place: Place) -> bool {
        self.chosen = to;
        let (columns, rows) = Self::grid(place);
        let page = to / (columns * rows) * columns * rows;
        let other = page != self.first;
        if other {
            (self.first, self.next) = (page, page);
        }
        other
    }

    /// The page without its pictures, or only the frames around them.
    fn frames(&self, window: &Window, list: &mut Gfx, names: &[String], (place, look): (Place, Look), empty: bool) -> bool {
        let colours = look.colours();
        // SAFETY: the program has one thread; only this refers to it.
        let access = unsafe { &mut *(&raw mut ACCESS) };
        access.reset();
        list.reset();
        let mut focus = None;
        if empty {
            list.clear(BACKGROUND);
        }
        let mut fine = true;
        for (n, path) in names.iter().enumerate().skip(self.first) {
            let Some((x, y)) = self.cell(n, place) else { break };
            let name = path.rsplit_once('/').map_or(path.as_str(), |(_, name)| name);
            if list.left() < 256 || (n - self.first) % 40 == 39 {
                fine &= window.draw(list).is_ok();
                list.reset();
            }
            let colour = if n == self.chosen { colours.accent } else { BACKGROUND };
            let (w, h) = (CELLS.0 as u16 - 2, CELLS.1 as u16 - 2);
            let (x0, y0) = (x as i16 + 1, y as i16 + 1);
            list.rect(x0, y0, w, 2, colour).rect(x0, y0 + h as i16 - 2, w, 2, colour).rect(x0, y0, 2, h, colour).rect(x0 + w as i16 - 2, y0, 2, h, colour);
            if empty {
                let end = name.char_indices().nth(17).map_or(name.len(), |(at, _)| at);
                let left = (CELLS.0 - name[..end].chars().count() as i32 * CELL.0) / 2;
                list.text((x + left) as i16, (y + CELLS.1 - 14) as i16, TEXT, 1, &name[..end]);
            }
            let part = access.add(Role::Item, name, "", (x, y, CELLS.0, CELLS.1));
            if n == self.chosen && let Some(part) = part {
                access.state(part, SELECTED);
                focus = Some(part);
            }
        }
        if names.is_empty() {
            list.text(8, 8, TEXT, 1, look.own("No pictures here", TURKISH));
        }
        let _ = window.describe(access, focus);
        fine && window.draw(list).is_ok()
    }

    /// Draw the next picture of the page. False if there is none left.
    fn step(&mut self, window: &Window, list: &mut Gfx, names: &[String], place: Place) -> bool {
        let n = self.next;
        let (Some((x, y)), Some(path)) = (self.cell(n, place), names.get(n)) else { return false };
        self.next += 1;
        let (x, y) = (x + (CELLS.0 - SMALL.0 as i32) / 2, y + 5);
        if let Err(why) = small(window, list, path, (x, y), place.percent) {
            println!("view: {path}: {why}");
            list.reset().text(x as i16 + 4, y as i16 + 32, TEXT, 1, "can't be shown");
            let _ = window.draw(list);
        }
        true
    }
}

/// Draw one picture into `SMALL` units at (x, y).
fn small(window: &Window, list: &mut Gfx, path: &str, (x, y): (i32, i32), percent: u16) -> Result<(), &'static str> {
    const REFUSED: &str = "cannot be drawn";
    // Within one of WolfGPU's pictures at any scale.
    let fine = |units: u32| (units * u32::from(percent) / 100).min(TILE);
    let picture = open(path, Some((fine(SMALL.0), fine(SMALL.1))))?;
    let (w, h) = picture.view.part();
    let mut pixels = room((w * h) as usize)?;
    picture.rows(picture.view, BACKGROUND, |at, row| {
        pixels[(at * w) as usize..][..w as usize].copy_from_slice(row);
        true
    })?;
    let image = Image::new(w, h).map_err(|_| REFUSED)?;
    image.fill(&pixels).map_err(|_| REFUSED)?;
    let units = |pixels: u32, full: u32, most: u32| if pixels == full { most } else { (pixels * 100 / u32::from(percent)).clamp(1, most) };
    let (wide, high) = (units(w, fine(SMALL.0), SMALL.0), units(h, fine(SMALL.1), SMALL.1));
    let at = (x + (SMALL.0 - wide) as i32 / 2, y + (SMALL.1 - high) as i32 / 2);
    list.reset().stretch(&image, (0, 0, w as u16, h as u16), (at.0 as i16, at.1 as i16), (wide as u16, high as u16));
    window.draw(list).map(|_| ()).map_err(|_| REFUSED)
}

fn is_picture(name: &str) -> bool {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    ["bmp", "png", "jpg", "jpeg"].iter().any(|known| ending.eq_ignore_ascii_case(known))
}

/// The pictures in `folder`, sorted by name.
fn within(folder: &str) -> Vec<String> {
    let mut names = Vec::new();
    let _ = wolfos::each_entry(if folder.is_empty() { "/" } else { folder }, |entry, is_folder| {
        if !is_folder && is_picture(entry) {
            names.push(String::from(entry));
        }
    });
    names.sort_unstable();
    names.into_iter().map(|entry| if folder.is_empty() { entry } else { format!("{folder}/{entry}") }).collect()
}

/// What the person asked for, by a key without the pointer.
fn asked(event: &wolfos::Event, changing: bool) -> Option<Do> {
    if event.text_len != 1 {
        return None;
    }
    Some(match event.text[0].to_ascii_lowercase() {
        b'+' | b'=' => Do::Larger,
        b'-' => Do::Smaller,
        b'1' => Do::Actual,
        b'0' => Do::Fit,
        b't' => Do::All,
        b'p' => Do::Show,
        b'e' => if changing { Do::Done } else { Do::Edit },
        _ if !changing => return None,
        b'r' => Do::Turn(true),
        b'l' => Do::Turn(false),
        b'f' => Do::Mirror,
        b'c' => Do::Cut,
        b'[' => Do::Tone(false, false),
        b']' => Do::Tone(false, true),
        b'{' => Do::Tone(true, false),
        b'}' => Do::Tone(true, true),
        b'g' => Do::Grey,
        b'u' => Do::Undo,
        b's' => Do::Save,
        _ => return None,
    })
}

fn main(args: wolfos::Args) -> i32 {
    let Some(path) = args.get(1) else {
        println!("view: view FILE or FOLDER, with BMP, PNG or JPEG pictures");
        return 2;
    };
    let folder = wolfos::file_info(path).is_ok_and(|info| info.folder);
    // The window is as large as the picture is shown, with a bar under it.
    let mut shown = if folder { Err("no picture is chosen") } else { open(path, None) };
    let size = match &shown {
        Ok(shown) => (shown.view.shown.0.max(SMALLEST.0), (shown.view.shown.1 + BAR).max(SMALLEST.1)),
        Err(_) if folder => (CELLS.0 as u32 * 5, CELLS.1 as u32 * 4),
        Err(why) => {
            println!("view: {path}: {why}");
            return 2;
        }
    };
    let mut bar = Bar { look: Look::default(), changing: false, on: None, cutting: false, playing: false, said: String::new() };
    let mut place = Place { size, percent: 100, bar: bar.height(size.0) };
    let mut look = Look::default();
    if let Ok(picture) = &mut shown {
        // All of it is read before a window opens for it.
        if let Err(why) = Picture::parse(&picture.bytes).and_then(|picture| picture.rows(|_, _| true)) {
            println!("view: {path}: {why}");
            return 2;
        }
        picture.view = View::new(picture.view.source, place.pixels(), Zoom::Fit);
    }
    let Ok(window) = Window::new(size.0, size.1, "Pictures") else {
        println!("view: no window is free");
        return 3;
    };
    // SAFETY: the program has one thread; nothing else refers to this.
    let list = unsafe { &mut *(&raw mut LIST) };
    let names = within(if folder { path.trim_end_matches('/') } else { path.rsplit_once('/').map_or("", |(folder, _)| folder) });
    let mut at = names.iter().position(|entry| entry == path).unwrap_or(0);
    let mut all = folder.then_some(All { chosen: 0, next: 0, first: 0 });
    if folder {
        println!("view: {path} has {} pictures", names.len());
    }
    // Where the pointer took hold of the picture, and where it is.
    let mut hold: Option<((i32, i32), (i32, i32))> = None;
    let mut shift = false;
    // Whether the person was told that leaving loses what they changed.
    let mut warned = false;
    // Whether the picture must be read again, and what it is told of.
    let (mut stale, mut tell) = (true, true);
    let mut dirty = true;
    loop {
        // Everything that already happened comes first: a picture is read
        // once for a whole drag.
        let busy = stale || dirty || all.as_ref().is_some_and(|all| all.cell(all.next, place).is_some() && all.next < names.len());
        let event = match window.event(if busy { 0 } else if bar.playing { SHOW } else { 1000 }) {
            Err(_) => return 5,
            Ok(Some(event)) => event,
            Ok(None) => {
                if let Some(all) = &mut all {
                    if stale {
                        all.next = all.first;
                    }
                    if (stale || dirty) && !all.frames(&window, list, &names, (place, look), stale) {
                        return 4;
                    }
                    (stale, dirty, tell) = (false, false, false);
                    all.step(&window, list, &names, place);
                    continue;
                }
                if !busy && bar.playing && names.len() > 1 {
                    at = (at + 1) % names.len();
                    // The old picture's memory is free first.
                    drop(core::mem::replace(&mut shown, Err("")));
                    shown = open(&names[at], Some(place.pixels()));
                    (stale, tell) = (true, true);
                }
                if stale && let Ok(picture) = &shown && let Err(why) = picture.draw(&window, list, place) {
                    shown = Err(why);
                }
                if stale || dirty {
                    if let Some((from, to)) = hold.filter(|_| bar.cutting) {
                        let ((x0, x1), (y0, y1)) = ((from.0.min(to.0) as i16, from.0.max(to.0) as i16), (from.1.min(to.1) as i16, from.1.max(to.1) as i16));
                        list.reset();
                        for (by, colour) in [(0, TEXT), (1, BACKGROUND)] {
                            let (x0, x1, y0, y1) = (x0 + by, x1 - by, y0 + by, y1 - by);
                            list.line(x0, y0, x1, y0, colour).line(x1, y0, x1, y1, colour).line(x1, y1, x0, y1, colour).line(x0, y1, x0, y0, colour);
                        }
                        if window.draw(list).is_err() {
                            return 4;
                        }
                    }
                    let which = format!("{}/{}", at + 1, names.len().max(1));
                    let name = names.get(at).map_or(path, String::as_str);
                    if !bar.draw(&window, list, &shown, (place, look), (&which, name)) {
                        return 4;
                    }
                }
                if tell {
                    let name = names.get(at).map_or(path, String::as_str);
                    match &shown {
                        Ok(s) => println!("view: {name} {}x{} {}%", s.view.source.0, s.view.source.1, s.view.percent()),
                        Err(why) => println!("view: {name}: {why}"),
                    }
                }
                (stale, dirty, tell) = (false, false, false);
                continue;
            }
        };
        let cut = shown.as_ref().is_ok_and(|shown| shown.view.cut());
        let mut pan = (0, 0);
        let mut ask = None;
        let mut times = 1;
        // The side an arrow makes shorter, or where a drag ended.
        let mut trim = None;
        let mut leave = false;
        match event.kind {
            EV_CLOSE => leave = true,
            EV_LOOK => {
                look = event.look().unwrap_or(look);
                bar.look = look;
                place.bar = bar.height(place.size.0);
                let _ = window.title(look.own("Pictures", TURKISH));
                (stale, dirty) = (true, true);
            }
            EV_RESIZE | EV_SCALE => {
                if event.kind == EV_RESIZE {
                    place.size = (event.x as u32, event.y as u32);
                } else {
                    place.percent = event.x as u16;
                }
                place.bar = bar.height(place.size.0);
                // A resized window is empty.
                (stale, dirty) = (true, true);
                if let Ok(shown) = &mut shown {
                    tell |= shown.zoom(shown.zoom, place.pixels());
                }
                if let Some(all) = &mut all {
                    all.choose(all.chosen, place);
                }
            }
            EV_KEY if matches!(event.code, 0xe1 | 0xe5) => shift = event.down,
            EV_KEY if event.down && all.is_some() => {
                let Some(page) = &mut all else { continue };
                let (columns, rows) = All::grid(place);
                let last = names.len().saturating_sub(1);
                let to = match event.code {
                    0x29 => {
                        leave = true;
                        page.chosen
                    }
                    0x50 => page.chosen.saturating_sub(1),
                    0x4f => page.chosen + 1,
                    0x52 => page.chosen.checked_sub(columns).unwrap_or(page.chosen),
                    0x51 => page.chosen + columns,
                    0x4b => page.chosen.saturating_sub(columns * rows),
                    0x4e => page.chosen + columns * rows,
                    0x4a => 0,
                    0x4d => last,
                    0x28 | 0x58 | 0x2c => {
                        ask = Some(Do::All);
                        page.chosen
                    }
                    _ => {
                        leave = event.text_len == 1 && event.text[0].eq_ignore_ascii_case(&b'q');
                        page.chosen
                    }
                };
                stale |= page.choose(to.min(last), place);
                dirty = true;
            }
            EV_KEY if event.down => match event.code {
                0x29 if bar.cutting => ask = Some(Do::Cut),
                0x29 => leave = true,
                0x2b => {
                    let count = bar.buttons().len();
                    let step = if shift { count - 1 } else { 1 };
                    bar.on = Some(bar.on.map_or(if shift { count - 1 } else { 0 }, |on| (on + step) % count));
                    dirty = true;
                }
                0x28 | 0x58 | 0x2c => ask = bar.on.and_then(|on| bar.buttons().get(on)).map(|button| button.2),
                0x4f..=0x52 if bar.cutting => trim = Some(event.code),
                0x4b => ask = Some(Do::Before),
                0x4e => ask = Some(Do::Next),
                0x50 if !cut => ask = Some(Do::Before),
                0x4f if !cut => ask = Some(Do::Next),
                0x50 => pan.0 = -64,
                0x4f => pan.0 = 64,
                0x52 => pan.1 = -64,
                0x51 => pan.1 = 64,
                _ if event.text_len == 1 && event.text[0].eq_ignore_ascii_case(&b'q') => leave = true,
                _ => ask = asked(&event, bar.changing),
            },
            EV_BUTTON if event.code == 0 => {
                let to = (i32::from(event.x), i32::from(event.y));
                if let Some(page) = &mut all {
                    if event.down && let Some(n) = page.at(to, place, names.len()) {
                        page.chosen = n;
                        ask = Some(Do::All);
                    }
                } else if event.down && to.1 >= place.size.1.saturating_sub(place.bar) as i32 {
                    ask = bar.at(to, place);
                    bar.on = None;
                    dirty = true;
                } else if event.down {
                    hold = Some((to, to));
                } else if let Some((from, _)) = hold.take()
                    && bar.cutting && let Ok(shown) = &mut shown
                {
                    // From the corner of what is shown, in pixels.
                    let ((all_w, all_h), part) = (place.pixels(), shown.view.part());
                    let own = |(x, y): (i32, i32)| {
                        let fine = |units: i32| units * i32::from(place.percent) / 100;
                        (fine(x) - (all_w.saturating_sub(part.0) / 2) as i32, fine(y) - (all_h.saturating_sub(part.1) / 2) as i32)
                    };
                    let mut edit = shown.edit;
                    if let Some(area) = picture_edit::chosen(&shown.view, own(from), own(to)) && edit.cut(area) {
                        tell |= shown.changed(edit, place.pixels());
                        bar.cutting = false;
                        bar.said.clear();
                    }
                    (stale, dirty) = (true, true);
                }
            }
            // Away from the user is closer, as on maps.
            EV_WHEEL => match &mut all {
                Some(page) => {
                    let (columns, rows) = All::grid(place);
                    let to = if event.wheel() > 0 { (page.first + columns * rows).min(names.len().saturating_sub(1)) } else { page.first.saturating_sub(columns * rows) };
                    stale |= page.choose(to, place);
                    dirty = true;
                }
                None => {
                    ask = Some(if event.wheel() < 0 { Do::Larger } else { Do::Smaller });
                    times = u32::from(event.wheel().unsigned_abs()).min(SIZES);
                }
            },
            EV_POINTER => {
                if let Some((from, last)) = &mut hold {
                    let to = (i32::from(event.x), i32::from(event.y));
                    if bar.cutting {
                        stale |= *last != to;
                    } else {
                        pan = (from.0 - to.0, from.1 - to.1);
                        *from = to;
                    }
                    *last = to;
                }
            }
            _ => {}
        }
        // What was changed and not saved is not lost without a word.
        let loses = leave || matches!(ask, Some(Do::Before | Do::Next | Do::All | Do::Show)) && all.is_none();
        if loses && !warned && shown.as_ref().is_ok_and(|shown| shown.unsaved) {
            bar.said = String::from("Not saved: S saves a copy, the same again leaves it");
            (warned, dirty, ask) = (true, true, None);
            if !bar.changing {
                ask = Some(Do::Edit);
            }
        } else if leave {
            return 0;
        } else if ask.is_some() || trim.is_some() {
            warned = false;
        }
        if pan != (0, 0) && let Ok(shown) = &mut shown {
            let pixels = |units: i32| units * i32::from(place.percent) / 100;
            stale |= shown.pan(pixels(pan.0), pixels(pan.1));
        }
        if let (Some(side), Ok(shown)) = (trim, &mut shown) {
            let (w, h) = shown.edit.size();
            let less = |side: u32| (side / 20).max(1).min(side - 1);
            let mut edit = shown.edit;
            // Right and down take from the left and the top: the edge goes
            // the way of the arrow; with Shift the other edge does.
            let area = match (side, shift) {
                (0x4f, false) => (less(w), 0, w - less(w), h),
                (0x50, false) => (0, 0, w - less(w), h),
                (0x51, false) => (0, less(h), w, h - less(h)),
                (_, false) => (0, 0, w, h - less(h)),
                _ => (0, 0, w, h),
            };
            if edit.cut(area) {
                stale |= shown.changed(edit, place.pixels());
                tell = true;
            }
        }
        match ask {
            None => {}
            Some(Do::Before | Do::Next) => {
                if names.len() > 1 {
                    at = (at + if ask == Some(Do::Next) { 1 } else { names.len() - 1 }) % names.len();
                    // The old picture's memory is free first.
                    drop(core::mem::replace(&mut shown, Err("")));
                    shown = open(&names[at], Some(place.pixels()));
                    bar.said.clear();
                    (stale, tell) = (true, true);
                }
            }
            Some(Do::All) => match all.take() {
                Some(page) if names.is_empty() => all = Some(page),
                Some(page) => {
                    at = page.chosen;
                    shown = open(&names[at], Some(place.pixels()));
                    (stale, dirty, tell) = (true, true, true);
                }
                None => {
                    shown = Err("");
                    (bar.playing, bar.cutting) = (false, false);
                    bar.said.clear();
                    let mut page = All { chosen: at, next: 0, first: usize::MAX };
                    page.choose(at, place);
                    all = Some(page);
                    stale = true;
                }
            },
            Some(Do::Show) => {
                bar.playing = !bar.playing;
                dirty = true;
            }
            Some(Do::Edit | Do::Done) => {
                bar.changing = ask == Some(Do::Edit);
                (bar.playing, bar.cutting, bar.on) = (false, false, None);
                if !warned {
                    bar.said.clear();
                }
                let before = core::mem::replace(&mut place.bar, bar.height(place.size.0));
                // The picture keeps its room if the window can grow.
                let high = (place.size.1 + place.bar).saturating_sub(before).max(SMALLEST.1);
                if high <= LARGEST.1 && window.size(place.size.0, high).is_ok() {
                    place.size.1 = high;
                }
                if let Ok(shown) = &mut shown {
                    tell |= shown.zoom(shown.zoom, place.pixels());
                }
                (stale, dirty) = (true, true);
            }
            Some(Do::Actual | Do::Larger | Do::Smaller | Do::Fit) => {
                for _ in 0..times {
                    let Ok(shown) = &mut shown else { break };
                    let zoom = match ask {
                        Some(Do::Actual) => Zoom::Percent(100),
                        Some(Do::Fit) => Zoom::Fit,
                        _ => shown.view.step(ask == Some(Do::Larger)),
                    };
                    let changed = shown.zoom(zoom, place.pixels());
                    (stale, tell) = (stale | changed, tell | changed);
                }
            }
            Some(change) => {
                let Ok(shown) = &mut shown else { continue };
                bar.said.clear();
                dirty = true;
                let mut edit = shown.edit;
                match change {
                    Do::Cut => {
                        bar.cutting = !bar.cutting;
                        if bar.cutting {
                            bar.said = String::from("Drag over what stays, or arrows move an edge in");
                        }
                    }
                    Do::Turn(right) => edit.way = edit.way.turned(right),
                    Do::Mirror => edit.way = edit.way.mirrored(),
                    Do::Tone(contrast, more) => {
                        edit.step(contrast, more);
                        bar.said = match look.language {
                            Language::Turkish => format!("ışık {}, karşıtlık {}", edit.light, edit.contrast),
                            Language::English => format!("light {}, contrast {}", edit.light, edit.contrast),
                        };
                    }
                    Do::Grey => edit.grey = !edit.grey,
                    Do::Undo => {
                        if shown.undo(place.pixels()) {
                            edit = shown.edit;
                            (stale, tell) = (true, true);
                        }
                    }
                    _ => {
                        let name = names.get(at).map_or(path, String::as_str);
                        let (w, h) = shown.edit.size();
                        match shown.save(name) {
                            Ok(name) => {
                                println!("view: saved {OWN}/{name} {w}x{h}");
                                bar.said = match look.language {
                                    Language::Turkish => format!("{OWN}/{name} olarak kaydedildi"),
                                    Language::English => format!("Saved as {OWN}/{name}"),
                                };
                                shown.unsaved = false;
                            }
                            Err(why) => {
                                println!("view: {why}");
                                bar.said = String::from(why);
                            }
                        }
                    }
                }
                if shown.changed(edit, place.pixels()) {
                    (stale, tell) = (true, true);
                }
            }
        }
    }
}

entry!(main);
