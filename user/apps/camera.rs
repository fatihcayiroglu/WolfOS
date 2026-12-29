//! WolfOS desktop application "camera" (ADR-0486), in Rust: shows what a USB
//! camera sees.
//!
//!     camera [WIDTHxHEIGHT]
//!
//! It asks for `camera allow PID` first and waits up to 30 s for it. Then the
//! picture moves in a window of its own, the largest the camera has within the
//! size asked for, 320x240 without one. S or the button keeps the picture that
//! is shown as data/camera/N.bmp, from 1.bmp on. Q, Escape or the close button
//! quits, and so does taking the consent back. It exits 0; 3 if it was not
//! allowed, 4 without a camera, 1 if anything else went wrong.
#![no_std]
#![no_main]

extern crate alloc;
#[macro_use]
extern crate wolfos;

#[path = "../../model/src/yuv.rs"]
mod yuv;

use alloc::{format, string::String, vec::Vec};
use wolfos::{camera, Gfx, Image, NewFile, Window, EV_BUTTON, EV_CLOSE, EV_KEY};

/// Pictures of WolfGPU's are at most this on a side.
const TILE: usize = 256;
/// The bar under the picture, and its button.
const BAR: u32 = 24;
const BUTTON: (i16, i16, u16, u16) = (6, 4, 48, 16);
const EACCES: u64 = 13;
const ENODEV: u64 = 19;
const EAGAIN: u64 = 11;

static mut LIST: Gfx = Gfx::new();

struct Shown {
    width: usize,
    height: usize,
    yuyv: Vec<u8>,
    tiles: Vec<Image>,
    row: Vec<u32>,
}

impl Shown {
    fn new((width, height): (u32, u32)) -> Option<Self> {
        let (width, height) = (width as usize, height as usize);
        let mut tiles = Vec::new();
        for y in (0..height).step_by(TILE) {
            for x in (0..width).step_by(TILE) {
                tiles.push(Image::new((width - x).min(TILE) as u32, (height - y).min(TILE) as u32).ok()?);
            }
        }
        let bytes = yuv::yuy2_bytes(width as u16, height as u16)?;
        let mut yuyv = Vec::new();
        yuyv.try_reserve_exact(bytes).ok()?;
        yuyv.resize(bytes, 0);
        Some(Self { width, height, yuyv, tiles, row: Vec::with_capacity(4 * TILE) })
    }

    /// Give WolfGPU the picture, as many rows at a time as a call takes.
    fn hand_over(&mut self) -> Result<(), u64> {
        let across = self.width.div_ceil(TILE);
        for (n, tile) in self.tiles.iter().enumerate() {
            let (left, top) = (n % across * TILE, n / across * TILE);
            let wide = (self.width - left).min(TILE);
            let rows = 1024 / wide;
            for first in (0..(self.height - top).min(TILE)).step_by(rows) {
                self.row.clear();
                for y in first..(first + rows).min((self.height - top).min(TILE)) {
                    let at = ((top + y) * self.width + left) * 2;
                    for pair in self.yuyv[at..at + wide * 2].chunks_exact(4) {
                        self.row.extend(yuv::rgb([pair[0], pair[1], pair[2], pair[3]]));
                    }
                }
                tile.write(first as u32, &self.row)?;
            }
        }
        Ok(())
    }

    fn draw(&self, window: &Window, words: &str) -> Result<(), u64> {
        // SAFETY: the program has one thread; nothing else refers to it.
        let list = unsafe { &mut *(&raw mut LIST) };
        list.reset().clear(0xff1d_2430);
        let across = self.width.div_ceil(TILE);
        for (n, tile) in self.tiles.iter().enumerate() {
            let (left, top) = (n % across * TILE, n / across * TILE);
            let size = ((self.width - left).min(TILE) as u16, (self.height - top).min(TILE) as u16);
            list.image(tile, (0, 0, size.0, size.1), (left as i16, top as i16));
        }
        let (x, y, w, h) = BUTTON;
        let top = self.height as i16;
        list.rect(x, top + y, w, h, 0xff31_3c50).text(x + 12, top + y + 4, 0xfff0_f0f0, 1, "Keep");
        list.text(x + w as i16 + 10, top + y + 4, 0xfff0_f0f0, 1, words);
        window.draw(list).map(|_| ())
    }

    /// A 24-bit BMP of it, from the bottom row up.
    fn keep(&self, name: &str) -> Result<(), u64> {
        let line = (self.width * 3).next_multiple_of(4);
        let mut head = [0u8; 54];
        head[..2].copy_from_slice(b"BM");
        for (at, value) in [(2, 54 + line * self.height), (10, 54), (14, 40), (18, self.width), (22, self.height), (34, line * self.height)] {
            head[at..at + 4].copy_from_slice(&(value as u32).to_le_bytes());
        }
        (head[26], head[28]) = (1, 24);
        let mut file = NewFile::create(name)?;
        file.write(&head)?;
        let mut row = Vec::with_capacity(line);
        for pairs in self.yuyv.chunks_exact(self.width * 2).rev() {
            row.clear();
            for pair in pairs.chunks_exact(4) {
                for pixel in yuv::rgb([pair[0], pair[1], pair[2], pair[3]]) {
                    row.extend(&pixel.to_le_bytes()[..3]);
                }
            }
            row.resize(line, 0);
            file.write(&row)?;
        }
        file.save()
    }
}

fn size(words: &str) -> Option<(u32, u32)> {
    let (width, height) = words.split_once('x')?;
    let size = (width.parse().ok()?, height.parse().ok()?);
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// Wait for the user's word.
fn allowed() -> bool {
    let has = || camera::status().is_ok_and(|status| status & camera::ALLOWED != 0);
    if !has() {
        println!("camera: answer the question, or type camera allow {}", wolfos::pid());
    }
    wolfos::ask::wait(wolfos::ask::CAMERA, "", 3000).is_ok()
}

/// The first name that is free.
fn free() -> Option<String> {
    (1..1000).map(|n| format!("{n}.bmp")).find(|name| wolfos::file_info(&format!("data/camera/{name}")).is_err())
}

fn main(args: wolfos::Args) -> i32 {
    let wanted = match args.get(1) {
        None => Some((320, 240)),
        Some(words) => size(words).filter(|_| args.len() == 2),
    };
    let Some(wanted) = wanted else {
        println!("camera: camera [WIDTHxHEIGHT]");
        return 2;
    };
    if !allowed() {
        println!("camera: not allowed");
        return 3;
    }
    let size = match camera::open(wanted) {
        Ok(size) => size,
        Err(ENODEV) => {
            println!("camera: there is none that can be used");
            return 4;
        }
        Err(why) => {
            println!("camera: it cannot be used now ({why})");
            return 1;
        }
    };
    println!("camera: {}x{}", size.0, size.1);
    let done = watch(size);
    let _ = camera::close();
    done
}

fn watch(size: (u32, u32)) -> i32 {
    let Some(mut shown) = Shown::new(size) else { return 1 };
    let Ok(window) = Window::new(size.0.max(160), size.1 + BAR, "Camera") else { return 1 };
    let (mut last, mut drawn) = (0, 0u32);
    let mut words = String::from("S keeps the picture, Q quits");
    if shown.draw(&window, "waiting for the first picture").is_err() { return 1; }
    let from = wolfos::ticks();
    let code = loop {
        match camera::read(&mut shown.yuyv, last) {
            Ok(number) => {
                last = number;
                if shown.hand_over().and_then(|()| shown.draw(&window, &words)).is_err() { break 1; }
                drawn += 1;
            }
            Err(EAGAIN) => {}
            Err(EACCES) => {
                println!("camera: the consent was taken back");
                break 0;
            }
            Err(ENODEV) => {
                println!("camera: it is gone");
                break 4;
            }
            Err(_) => break 1,
        }
        let Ok(event) = window.event(1) else { break 1 };
        let Some(event) = event else { continue };
        let letter = if event.kind == EV_KEY && event.down && event.text_len == 1 { event.text[0] | 0x20 } else { 0 };
        let (x, y, w, h) = BUTTON;
        let on = event.kind == EV_BUTTON && event.down && (x..x + w as i16).contains(&event.x)
            && (0..h as i16).contains(&(event.y - size.1 as i16 - y));
        if event.kind == EV_CLOSE || letter == b'q' || event.kind == EV_KEY && event.down && event.code == 0x29 {
            break 0;
        }
        if (letter == b's' || on) && last != 0 {
            words = match free().map(|name| shown.keep(&name).map(|()| name)) {
                Some(Ok(name)) => {
                    println!("camera: kept data/camera/{name}");
                    format!("kept as {name}")
                }
                _ => String::from("it could not be kept"),
            };
            if shown.draw(&window, &words).is_err() { break 1; }
        }
    };
    println!("camera: {drawn} of {last} pictures shown in {} ms", (wolfos::ticks() - from) * 10);
    code
}

entry!(main);
