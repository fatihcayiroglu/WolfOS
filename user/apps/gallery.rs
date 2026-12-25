//! WolfOS desktop application "gallery" (ADR-0382), in Rust: one image
//! kept in WolfGPU, drawn three times in a window of its own.
//!
//! It makes a 32 x 32 image once: an orange disc with a white ring, clear
//! around it. Every frame is then one short list that clears the window
//! and draws the image at three places that slide, without sending its
//! pixels again. The clear corners let the window's background show
//! through. Q or the close button quits; it prints how many frames it drew
//! and exits 0.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

use wolfos::{Gfx, Image, Window, EV_CLOSE, EV_KEY};

const SIDE: u32 = 32;
const BACKGROUND: u32 = 0xff10_3040;
const DISC: u32 = 0xffd9_904a;
const RING: u32 = 0xfff0_f0f0;

/// The list and the image's pixels, kept off the program's one-page stack.
static mut LIST: Gfx = Gfx::new();
static mut PIXELS: [u32; (SIDE * SIDE) as usize] = [0; (SIDE * SIDE) as usize];

/// The disc: inside radius 11 orange, out to 14 white, clear beyond.
fn emblem(pixels: &mut [u32]) {
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = ((i as i32 % SIDE as i32) * 2 - 31, (i as i32 / SIDE as i32) * 2 - 31);
        let d = x * x + y * y;
        *pixel = if d <= 22 * 22 { DISC } else if d <= 28 * 28 { RING } else { 0 };
    }
}

fn main(_args: wolfos::Args) -> i32 {
    let Ok(window) = Window::new(240, 160, "Gallery") else { return 3 };
    let Ok(image) = Image::new(SIDE, SIDE) else { return 4 };
    // SAFETY: the program has one thread; nothing else refers to these.
    let (list, pixels) = unsafe { (&mut *(&raw mut LIST), &mut *(&raw mut PIXELS)) };
    emblem(pixels);
    if image.fill(pixels).is_err() {
        return 5;
    }
    let mut drawn = 0u32;
    loop {
        let slide = (drawn % 64) as i16;
        list.reset().clear(BACKGROUND);
        for (n, (x, y)) in [(20, 30), (100, 60), (180, 90)].into_iter().enumerate() {
            let dx = if n % 2 == 0 { slide / 4 } else { -slide / 4 };
            list.image(&image, (0, 0, SIDE as u16, SIDE as u16), (x + dx, y));
        }
        if window.draw(list).is_err() {
            return 6;
        }
        drawn += 1;
        match window.event(5) {
            Ok(Some(e)) if e.kind == EV_CLOSE => break,
            Ok(Some(e)) if e.kind == EV_KEY && e.down && e.text_len == 1 && e.text[0] | 0x20 == b'q' => break,
            Ok(_) => {}
            Err(_) => return 7,
        }
    }
    println!("gallery drew {} frames", drawn);
    0
}

entry!(main);
