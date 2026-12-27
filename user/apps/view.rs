//! WolfOS desktop application "view" (ADR-0444), in Rust: shows BMP
//! pictures.
//!
//!     view FILE.bmp
//!
//! A picture larger than the window is shown smaller, by whole steps. Left
//! and Right show the other pictures in its folder; Q, Escape or the close
//! button quits. It exits 0, or 2 if the first picture can't be shown.
#![no_std]
#![no_main]

extern crate alloc;
#[macro_use]
extern crate wolfos;

#[path = "../../model/src/bmp.rs"]
mod bmp;

use alloc::{format, string::String, vec, vec::Vec};
use bmp::{Error, Picture};
use wolfos::{File, Gfx, Image, Window, EV_CLOSE, EV_KEY, EV_RESIZE};

const LARGEST: (u32, u32) = (1024, 768);
const SMALLEST: (u32, u32) = (160, 120);
/// Pictures of WolfGPU's are at most this on a side.
const TILE: u32 = 256;
const BACKGROUND: u32 = 0xff11_151d;
const TEXT: u32 = 0xfff0_f0f0;

static mut LIST: Gfx = Gfx::new();

/// A picture in WolfGPU, in tiles.
struct Shown {
    width: u32,
    height: u32,
    tiles: Vec<(Image, u32, u32)>,
}

fn load(path: &str) -> Result<Vec<u8>, &'static str> {
    let info = wolfos::file_info(path).map_err(|_| "no such file")?;
    if info.folder {
        return Err("a folder");
    }
    let mut file = File::open(path).map_err(|_| "cannot be read")?;
    let mut bytes = vec![0; info.size as usize];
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

fn show(path: &str) -> Result<Shown, &'static str> {
    let bytes = load(path)?;
    let picture = Picture::parse(&bytes).map_err(|error| match error {
        Error::NotBmp => "not a BMP picture",
        Error::Damaged => "damaged",
        Error::Unsupported => "a kind of BMP not supported",
    })?;
    // Every `step`th pixel of every `step`th row.
    let step = picture.width.div_ceil(LARGEST.0).max(picture.height.div_ceil(LARGEST.1));
    let (width, height) = (picture.width.div_ceil(step), picture.height.div_ceil(step));
    let mut tiles = Vec::new();
    let mut pixels = Vec::new();
    for (row, column) in (0..height.div_ceil(TILE)).flat_map(|row| (0..width.div_ceil(TILE)).map(move |column| (row, column))) {
        let (left, top) = (column * TILE, row * TILE);
        let (w, h) = (TILE.min(width - left), TILE.min(height - top));
        pixels.clear();
        pixels.extend((0..h).flat_map(|y| (0..w).map(move |x| (x, y))).map(|(x, y)| picture.pixel((left + x) * step, (top + y) * step)));
        let image = Image::new(w, h).map_err(|_| "too many pictures are open")?;
        image.fill(&pixels).map_err(|_| "cannot be drawn")?;
        tiles.push((image, w, h));
    }
    Ok(Shown { width, height, tiles })
}

fn draw(window: &Window, list: &mut Gfx, shown: &Result<Shown, &'static str>, size: (u32, u32)) -> bool {
    list.reset().clear(BACKGROUND);
    match shown {
        Err(why) => {
            list.text(8, 8, TEXT, 1, why);
        }
        Ok(shown) => {
            // In the middle; what the window has no room for stays outside.
            let left = (size.0 as i32 - shown.width as i32).max(0) / 2;
            let top = (size.1 as i32 - shown.height as i32).max(0) / 2;
            for (n, (image, w, h)) in shown.tiles.iter().enumerate() {
                let across = shown.width.div_ceil(TILE);
                let (x, y) = (left as u32 + n as u32 % across * TILE, top as u32 + n as u32 / across * TILE);
                list.image(image, (0, 0, *w as u16, *h as u16), (x as i16, y as i16));
            }
        }
    }
    window.draw(list).is_ok()
}

/// The pictures in `path`'s folder, sorted by name, and which one it is.
fn beside(path: &str) -> (Vec<String>, usize) {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let mut names = Vec::new();
    let _ = wolfos::each_entry(if folder.is_empty() { "/" } else { folder }, |entry, is_folder| {
        if !is_folder && entry.ends_with(".bmp") {
            names.push(String::from(entry));
        }
    });
    names.sort_unstable();
    let at = names.iter().position(|entry| entry == name).unwrap_or(0);
    (names.into_iter().map(|entry| format!("{folder}/{entry}")).collect(), at)
}

fn main(args: wolfos::Args) -> i32 {
    let Some(path) = args.get(1) else {
        println!("view: view FILE.bmp");
        return 2;
    };
    let mut shown = show(path);
    let mut size = match &shown {
        Ok(shown) => (shown.width.max(SMALLEST.0), shown.height.max(SMALLEST.1)),
        Err(why) => {
            println!("view: {path}: {why}");
            return 2;
        }
    };
    // The title can't follow Left and Right.
    let Ok(window) = Window::new(size.0, size.1, "Pictures") else {
        println!("view: no window is free");
        return 3;
    };
    if let Ok(shown) = &shown {
        println!("view: {path} {}x{}", shown.width, shown.height);
    }
    // SAFETY: the program has one thread; nothing else refers to this.
    let list = unsafe { &mut *(&raw mut LIST) };
    let mut folder: Option<(Vec<String>, usize)> = None;
    if !draw(&window, list, &shown, size) {
        return 4;
    }
    loop {
        match window.event(1000) {
            Ok(Some(e)) if e.kind == EV_CLOSE => return 0,
            Ok(Some(e)) if e.kind == EV_RESIZE => size = (e.x as u32, e.y as u32),
            Ok(Some(e)) if e.kind == EV_KEY && e.down => match e.code {
                0x29 => return 0,
                _ if e.text_len == 1 && e.text[0] | 0x20 == b'q' => return 0,
                key @ (0x4f | 0x50) => {
                    let (names, at) = folder.get_or_insert_with(|| beside(path));
                    if names.len() < 2 {
                        continue;
                    }
                    *at = (*at + if key == 0x4f { 1 } else { names.len() - 1 }) % names.len();
                    // The old picture's place in WolfGPU is free first.
                    if let Ok(old) = &mut shown {
                        old.tiles.clear();
                    }
                    shown = show(&names[*at]);
                    match &shown {
                        Ok(shown) => println!("view: {} {}x{}", names[*at], shown.width, shown.height),
                        Err(why) => println!("view: {}: {why}", names[*at]),
                    }
                }
                _ => continue,
            },
            Ok(_) => continue,
            Err(_) => return 5,
        }
        if !draw(&window, list, &shown, size) {
            return 4;
        }
    }
}

entry!(main);
