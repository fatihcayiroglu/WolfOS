//! WolfOS desktop application "view" (ADR-0444, ADR-0456), in Rust: shows
//! BMP, PNG and JPEG pictures.
//!
//!     view FILE
//!
//! A picture is shown whole and never larger than it is; + and - (or the
//! buttons) go through larger and smaller sizes, 1 shows every pixel once
//! and 0 the whole picture again. The arrows and the pointer move a picture
//! that is larger than the window. Page Up, Page Down, and the left and
//! right arrows of a whole picture, show the others in its folder. Q, Escape
//! or the close button quits. It exits 0, or 2 if the first picture can't
//! be shown.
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
#[path = "../../model/src/picture_view.rs"]
mod picture_view;
#[path = "../../model/src/png.rs"]
mod png;

use alloc::{boxed::Box, format, string::String, vec::Vec};
use picture_view::{Scaler, View, Zoom};
use wolfos::look::{Look, Theme};
use wolfos::{pixel, File, Gfx, Image, Window, EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_POINTER, EV_RESIZE, EV_SCALE, EV_WHEEL};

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Do {
    Before,
    Next,
    Smaller,
    Larger,
    Actual,
    Fit,
}

const BUTTONS: [(&str, Do); 6] =
    [("<", Do::Before), (">", Do::Next), ("-", Do::Smaller), ("+", Do::Larger), ("1:1", Do::Actual), ("Fit", Do::Fit)];

static mut LIST: Gfx = Gfx::new();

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
}

/// The window: its size in units, and its pixels to a hundred of them.
#[derive(Clone, Copy)]
struct Place {
    size: (u32, u32),
    percent: u16,
}

impl Place {
    /// The units there are for a picture.
    fn room(&self) -> (u32, u32) {
        (self.size.0.clamp(1, LARGEST.0), self.size.1.saturating_sub(BAR).clamp(1, LARGEST.1))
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
    Ok(Shown { bytes, view: View::new(source, window, Zoom::Fit), zoom: Zoom::Fit })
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
        let (mut sums, mut out) = (room(w as usize)?, room(w as usize)?);
        let mut scaler = Scaler::new(self.view, BACKGROUND, &mut sums, &mut out).ok_or(DAMAGED)?;
        let (mut from, mut failed) = (y0, None);
        strip.pixels.fill(BACKGROUND);
        Picture::parse(&self.bytes)?.rows(|y, row| {
            let more = scaler.feed(y, row, |at, pixels| {
                let row = top + at;
                let line = ((row - first(from)) * strip.width + left - first(x0)) as usize;
                strip.pixels[line..line + w as usize].copy_from_slice(pixels);
                let to = (from + step).min(y1);
                if at + 1 == h || row + 1 == first(to) {
                    failed = failed.or(strip.show(window, list, place, (from, to)).err());
                    strip.pixels.fill(BACKGROUND);
                    from = to;
                }
            });
            more && failed.is_none()
        })?;
        failed.map_or(Ok(()), Err)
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

/// Button `n`'s left end and width.
fn button(n: usize) -> (i32, i32) {
    let width = |n: usize| BUTTONS[n].0.len() as i32 * CELL.0 + 14;
    (4 + (0..n).map(|n| width(n) + 4).sum::<i32>(), width(n))
}

/// The bar, and what is wrong with the picture if anything is.
fn draw_bar(window: &Window, list: &mut Gfx, shown: &Result<Shown, &'static str>, (size, look): ((u32, u32), Look), which: &str) -> bool {
    let colours = look.colours();
    list.reset();
    let mut about = String::from(which);
    match shown {
        Err(why) => {
            list.clear(BACKGROUND).text(8, 8, TEXT, 1, why);
        }
        Ok(shown) => {
            let (w, h) = shown.view.source;
            about = format!("{w}x{h}  {}%  {which}", shown.view.percent());
        }
    }
    let top = size.1.saturating_sub(BAR) as i32;
    list.rect(0, top as i16, size.0 as u16, BAR as u16, colours.ground);
    let text = top + (BAR as i32 - CELL.1) / 2;
    // Black buttons on black would not be seen.
    let (ground, ink) = if look.theme == Theme::Strong { (colours.text, colours.ground) } else { (colours.button, colours.text) };
    for (n, (name, _)) in BUTTONS.iter().enumerate() {
        let (x, width) = button(n);
        list.rect(x as i16, top as i16 + 3, width as u16, BAR as u16 - 6, ground).text(x as i16 + 7, text as i16, ink, 1, name);
    }
    let (x, width) = button(BUTTONS.len() - 1);
    let left = x + width + 10;
    let fits = ((size.0 as i32 - left - 4) / CELL.0).max(0) as usize;
    let end = about.char_indices().nth(fits).map_or(about.len(), |(at, _)| at);
    list.text(left as i16, text as i16, colours.text, 1, &about[..end]);
    window.draw(list).is_ok()
}

fn is_picture(name: &str) -> bool {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    ["bmp", "png", "jpg", "jpeg"].iter().any(|known| ending.eq_ignore_ascii_case(known))
}

/// The pictures in `path`'s folder, sorted by name, and which one it is.
fn beside(path: &str) -> (Vec<String>, usize) {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut names = Vec::new();
    let _ = wolfos::each_entry(if folder.is_empty() { "/" } else { folder }, |entry, is_folder| {
        if !is_folder && is_picture(entry) {
            names.push(String::from(entry));
        }
    });
    names.sort_unstable();
    let at = names.iter().position(|entry| entry == name).unwrap_or(0);
    (names.into_iter().map(|entry| format!("{folder}/{entry}")).collect(), at)
}

fn main(args: wolfos::Args) -> i32 {
    let Some(path) = args.get(1) else {
        println!("view: view FILE, a BMP, PNG or JPEG picture");
        return 2;
    };
    // The window is as large as the picture is shown, with a bar under it.
    let mut shown = open(path, None);
    let size = match &shown {
        Ok(shown) => (shown.view.shown.0.max(SMALLEST.0), (shown.view.shown.1 + BAR).max(SMALLEST.1)),
        Err(why) => {
            println!("view: {path}: {why}");
            return 2;
        }
    };
    let mut place = Place { size, percent: 100 };
    let mut look = Look::default();
    if let Ok(picture) = &mut shown {
        // All of it is read before a window opens for it.
        if let Err(why) = Picture::parse(&picture.bytes).and_then(|picture| picture.rows(|_, _| true)) {
            println!("view: {path}: {why}");
            return 2;
        }
        picture.view = View::new(picture.view.source, place.pixels(), Zoom::Fit);
    }
    // The title can't follow the picture.
    let Ok(window) = Window::new(size.0, size.1, "Pictures") else {
        println!("view: no window is free");
        return 3;
    };
    // SAFETY: the program has one thread; nothing else refers to this.
    let list = unsafe { &mut *(&raw mut LIST) };
    let (names, mut at) = beside(path);
    // Where the pointer took hold of the picture.
    let mut hold: Option<(i32, i32)> = None;
    // Whether the picture must be read again, and what it is told of.
    let (mut stale, mut tell) = (true, true);
    let mut dirty = true;
    loop {
        // Everything that already happened comes first: a picture is read
        // once for a whole drag.
        let event = match window.event(if stale || dirty { 0 } else { 1000 }) {
            Err(_) => return 5,
            Ok(Some(event)) => event,
            Ok(None) => {
                if stale && let Ok(picture) = &shown && let Err(why) = picture.draw(&window, list, place) {
                    shown = Err(why);
                }
                if stale || dirty {
                    let which = format!("{}/{}", at + 1, names.len().max(1));
                    if !draw_bar(&window, list, &shown, (place.size, look), &which) {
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
        match event.kind {
            EV_CLOSE => return 0,
            EV_LOOK => {
                look = event.look().unwrap_or(look);
                (stale, dirty) = (true, true);
            }
            EV_RESIZE | EV_SCALE => {
                if event.kind == EV_RESIZE {
                    place.size = (event.x as u32, event.y as u32);
                } else {
                    place.percent = event.x as u16;
                }
                // A resized window is empty.
                (stale, dirty) = (true, true);
                if let Ok(shown) = &mut shown {
                    tell |= shown.zoom(shown.zoom, place.pixels());
                }
            }
            EV_KEY if event.down => match event.code {
                0x29 => return 0,
                0x4b => ask = Some(Do::Before),
                0x4e => ask = Some(Do::Next),
                0x50 if !cut => ask = Some(Do::Before),
                0x4f if !cut => ask = Some(Do::Next),
                0x50 => pan.0 = -64,
                0x4f => pan.0 = 64,
                0x52 => pan.1 = -64,
                0x51 => pan.1 = 64,
                _ if event.text_len == 1 => ask = match event.text[0] {
                    b'q' | b'Q' => return 0,
                    b'+' | b'=' => Some(Do::Larger),
                    b'-' => Some(Do::Smaller),
                    b'1' => Some(Do::Actual),
                    b'0' => Some(Do::Fit),
                    _ => None,
                },
                _ => {}
            },
            EV_BUTTON if event.code == 0 => {
                let (x, y) = (i32::from(event.x), i32::from(event.y));
                hold = None;
                if event.down && y >= place.size.1.saturating_sub(BAR) as i32 {
                    ask = (0..BUTTONS.len()).find(|&n| (button(n).0..button(n).0 + button(n).1).contains(&x)).map(|n| BUTTONS[n].1);
                } else if event.down {
                    hold = Some((x, y));
                }
            }
            // Away from the user is closer, as on maps.
            EV_WHEEL => {
                ask = Some(if event.wheel() < 0 { Do::Larger } else { Do::Smaller });
                times = u32::from(event.wheel().unsigned_abs()).min(SIZES);
            }
            EV_POINTER => {
                if let Some(from) = hold {
                    let to = (i32::from(event.x), i32::from(event.y));
                    pan = (from.0 - to.0, from.1 - to.1);
                    hold = Some(to);
                }
            }
            _ => {}
        }
        if pan != (0, 0) && let Ok(shown) = &mut shown {
            let pixels = |units: i32| units * i32::from(place.percent) / 100;
            stale |= shown.pan(pixels(pan.0), pixels(pan.1));
        }
        match ask {
            Some(Do::Before | Do::Next) if names.len() > 1 => {
                at = (at + if ask == Some(Do::Next) { 1 } else { names.len() - 1 }) % names.len();
                // The old picture's memory is free
                // first.
                if let Ok(old) = &mut shown {
                    old.bytes = Vec::new();
                }
                shown = open(&names[at], Some(place.pixels()));
                (stale, tell) = (true, true);
            }
            None | Some(Do::Before | Do::Next) => {}
            Some(size_wanted) => {
                for _ in 0..times {
                    let Ok(shown) = &mut shown else { break };
                    let zoom = match size_wanted {
                        Do::Actual => Zoom::Percent(100),
                        Do::Larger | Do::Smaller => shown.view.step(size_wanted == Do::Larger),
                        _ => Zoom::Fit,
                    };
                    let changed = shown.zoom(zoom, place.pixels());
                    (stale, tell) = (stale | changed, tell | changed);
                }
            }
        }
    }
}

entry!(main);
