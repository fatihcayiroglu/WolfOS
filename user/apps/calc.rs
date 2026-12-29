//! WolfOS desktop application "calc" (ADR-0444), in Rust: a calculator.
//!
//!     calc             a window with keys to click or type
//!     calc 2*(3+4)     prints the answer
//!
//! Enter puts the answer in place of the sum, Backspace takes the last key
//! back, Escape clears and the close button quits. Tab, Shift+Tab and the
//! arrows go to the window's keys, which Enter or Space then press; typing
//! goes back to the sum. The window tells the screen reader what is in it
//! (ADR-0460). It exits 0, or 1 if the
//! sum it was given has no answer.
#![no_std]
#![no_main]

#[macro_use]
extern crate wolfos;

#[path = "../../model/src/calculator.rs"]
mod calculator;

use calculator::TEXT;
use wolfos::access::{Access, Did, Focus, Role, LIVE};
use wolfos::look::{Look, Theme};
use wolfos::{Gfx, Window, EV_BUTTON, EV_CLOSE, EV_KEY, EV_LOOK, EV_RESIZE, EV_SCALE};

/// The keys, four to a row. C clears, < takes one key back.
const KEYS: &[u8; 20] = b"C()/789*456-123+0.%=";
const LONGEST: usize = 64;
/// One character of the font, and the display's height.
const CELL: (i32, i32) = (6, 10);
const TOP: i32 = 76;
const GAP: i32 = 6;

static mut LIST: Gfx = Gfx::new();
static mut ACCESS: Access = Access::new();
/// The keys' place among the window's parts, after the sum and its answer.
const FIRST: usize = 2;

/// A key's name, to be said.
fn name(key: &u8) -> &str {
    match key {
        b'C' => "clear",
        b'(' => "opening bracket",
        b')' => "closing bracket",
        b'/' => "divided by",
        b'*' => "times",
        b'+' => "plus",
        b'-' => "minus",
        b'.' => "point",
        b'%' => "percent",
        b'=' => "equals",
        _ => core::str::from_utf8(core::slice::from_ref(key)).unwrap_or("?"),
    }
}

struct Sum {
    text: [u8; LONGEST],
    len: usize,
    /// The sum is an answer: a digit starts a new one.
    answered: bool,
}

impl Sum {
    fn text(&self) -> &str { core::str::from_utf8(&self.text[..self.len]).unwrap_or("") }

    fn key(&mut self, key: u8) {
        match key {
            b'C' | b'c' => self.len = 0,
            b'<' => self.len = self.len.saturating_sub(1),
            b'=' => {
                let mut answer = [0; TEXT];
                if let Ok(value) = calculator::value(&self.text[..self.len]) {
                    let answer = calculator::write(value, &mut answer).as_bytes();
                    self.text[..answer.len()].copy_from_slice(answer);
                    self.len = answer.len();
                    self.answered = true;
                }
                return;
            }
            b'0'..=b'9' | b'.' | b',' | b'+' | b'-' | b'*' | b'/' | b'%' | b'(' | b')' => {
                if self.answered && matches!(key, b'0'..=b'9' | b'.' | b',' | b'(') {
                    self.len = 0;
                }
                if self.len < LONGEST {
                    self.text[self.len] = if key == b',' { b'.' } else { key };
                    self.len += 1;
                }
            }
            _ => return,
        }
        self.answered = false;
    }
}

/// Key `n`'s place in a window of `size`: x, y, width, height.
fn place(n: usize, (w, h): (i32, i32)) -> (i32, i32, i32, i32) {
    let (kw, kh) = ((w - GAP) / 4, (h - TOP - GAP) / 5);
    let (column, row) = ((n % 4) as i32, (n / 4) as i32);
    (GAP + column * kw, TOP + GAP + row * kh, (kw - GAP).max(1), (kh - GAP).max(1))
}

/// `text` from the right end, as much of its end as fits.
fn right(list: &mut Gfx, text: &str, y: i32, w: i32, scale: i32, colour: u32) {
    let fits = ((w - 2 * GAP) / (CELL.0 * scale)).max(1) as usize;
    let text = &text[text.len().saturating_sub(fits)..];
    let x = w - GAP - text.len() as i32 * CELL.0 * scale;
    list.text(x as i16, y as i16, colour, scale as u8, text);
}

fn draw(window: &Window, list: &mut Gfx, access: &mut Access, sum: &Sum, on: usize, (size, look): ((i32, i32), Look)) -> bool {
    let colours = look.colours();
    list.reset().clear(colours.ground).rect(0, 0, size.0 as u16, TOP as u16, colours.field);
    right(list, sum.text(), 12, size.0, 2, colours.text);
    // The answer so far; an unfinished sum has none yet.
    let mut buffer = [0; TEXT];
    let answer = match calculator::value(sum.text().as_bytes()) {
        Ok(value) => calculator::write(value, &mut buffer),
        Err(calculator::Error::Syntax(at)) if at >= sum.len => "",
        Err(error) => error.text(),
    };
    right(list, answer, 46, size.0, 2, colours.dim);
    access.reset();
    access.add(Role::Edit, "sum", sum.text(), (0, 0, size.0, 40));
    access.state(0, LIVE);
    access.add(Role::Label, "answer", answer, (0, 40, size.0, TOP - 40));
    for (n, key) in KEYS.iter().enumerate() {
        let (x, y, w, h) = place(n, size);
        let (colour, text) = match key {
            b'=' => (colours.accent, colours.on_accent),
            b'0'..=b'9' | b'.' => (colours.button, colours.text),
            _ => (colours.other, colours.text),
        };
        access.add(Role::Button, name(key), "", (x, y, w, h));
        if on == FIRST + n {
            list.rect(x as i16 - 3, y as i16 - 3, w as u16 + 6, h as u16 + 6, colours.text);
        }
        // Black keys on black have an edge.
        if look.theme == Theme::Strong {
            list.rect(x as i16 - 1, y as i16 - 1, w as u16 + 2, h as u16 + 2, colours.text);
        }
        let label = core::slice::from_ref(key);
        list.rect(x as i16, y as i16, w as u16, h as u16, colour);
        list.text((x + w / 2 - CELL.0) as i16, (y + h / 2 - CELL.1) as i16, text, 2, core::str::from_utf8(label).unwrap_or("?"));
    }
    window.draw(list).is_ok() && window.describe(access, Some(on)).is_ok()
}

fn window() -> i32 {
    let mut size = (232, 330);
    let mut look = Look::default();
    let Ok(window) = Window::new(size.0 as u32, size.1 as u32, "Calculator") else { return 3 };
    // SAFETY: the program has one thread; nothing else refers to this.
    let (list, access) = unsafe { (&mut *(&raw mut LIST), &mut *(&raw mut ACCESS)) };
    let mut focus = Focus::new();
    let mut sum = Sum { text: [0; LONGEST], len: 0, answered: false };
    let mut changed = true;
    loop {
        if changed && !draw(&window, list, access, &sum, focus.on, (size, look)) {
            return 4;
        }
        changed = true;
        match window.event(1000) {
            Ok(Some(e)) if e.kind == EV_CLOSE => return 0,
            Ok(Some(e)) if e.kind == EV_SCALE => {}
            Ok(Some(e)) if e.kind == EV_LOOK => look = e.look().unwrap_or(look),
            Ok(Some(e)) if e.kind == EV_RESIZE => size = (i32::from(e.x), i32::from(e.y)),
            Ok(Some(e)) if e.kind == EV_BUTTON && e.down && e.code == 0 => {
                let (x, y) = (i32::from(e.x), i32::from(e.y));
                let hit = (0..KEYS.len()).find(|&n| {
                    let (left, top, w, h) = place(n, size);
                    (left..left + w).contains(&x) && (top..top + h).contains(&y)
                });
                match hit {
                    Some(n) => {
                        sum.key(KEYS[n]);
                        focus.on = 0;
                    }
                    None => changed = false,
                }
            }
            Ok(Some(e)) if e.kind == EV_KEY => match focus.key(e.code, e.down, access) {
                Did::Moved => {}
                Did::Pressed(n) => sum.key(KEYS[n - FIRST]),
                Did::Nothing if !e.down => changed = false,
                Did::Nothing => {
                    // Enter, Escape and Backspace; then what the key types.
                    match e.code {
                        0x28 | 0x58 => sum.key(b'='),
                        0x29 => sum.key(b'C'),
                        0x2a => sum.key(b'<'),
                        _ if e.text_len == 1 => sum.key(e.text[0]),
                        _ => changed = false,
                    }
                    if changed {
                        focus.on = 0;
                    }
                }
            },
            Ok(_) => changed = false,
            Err(_) => return 5,
        }
    }
}

fn main(args: wolfos::Args) -> i32 {
    if args.len() < 2 {
        return window();
    }
    let mut sum = Sum { text: [0; LONGEST], len: 0, answered: false };
    for byte in (1..args.len()).flat_map(|n| args.get(n).unwrap_or("?").bytes().chain(*b" ")) {
        if sum.len == LONGEST {
            println!("calc: too long");
            return 1;
        }
        sum.text[sum.len] = byte;
        sum.len += 1;
    }
    match calculator::value(sum.text().as_bytes()) {
        Ok(value) => {
            println!("{}", calculator::write(value, &mut [0; TEXT]));
            0
        }
        Err(error) => {
            println!("calc: {}", error.text());
            1
        }
    }
}

entry!(main);
