//! WolfTerminal as a desktop window (P5): a terminal drawn into an editable
//! compositor window, fed by the desktop's key deliveries.
//!
//! - Output from the program goes through [`TerminalWindow::write`]; only
//!   the rows that changed are redrawn and repainted.
//! - Key deliveries for this window go through the keyboard layout and the
//!   terminal's key encoding; the bytes come back for the program to read.
//! - Key codes are USB HID keyboard usages.
//!
//! Pure: no devices, no allocation. The caller owns the pixel buffer.

#[cfg(test)]
#[path = "desktop_input.rs"]
mod desktop_input;
#[cfg(test)]
#[path = "hid_keymap.rs"]
mod hid_keymap;
#[cfg(test)]
#[path = "terminal_render.rs"]
mod terminal_render;

#[cfg(not(test))]
use crate::{
    compositor, desktop_input, gfx_raster, hid_keymap, terminal, terminal_keys, terminal_render,
};
#[cfg(test)]
use compositor::gfx_raster;
#[cfg(test)]
use desktop_input::compositor;
#[cfg(test)]
use hid_keymap::terminal_keys;
#[cfg(test)]
use terminal_render::terminal;

use compositor::{Compositor, Error};
use desktop_input::Delivery;
use hid_keymap::{Keymap, Layout};
use terminal::{DEFAULT_BG, Terminal};
use terminal_keys::{Encoded, encode};
use terminal_render::{CELL_H, CELL_W, PALETTE, Renderer, Target};

pub struct TerminalWindow<const COLS: usize, const ROWS: usize> {
    id: u32,
    term: Terminal<COLS, ROWS>,
    renderer: Renderer,
    keys: Keymap,
}

impl<const COLS: usize, const ROWS: usize> TerminalWindow<COLS, ROWS> {
    pub const WIDTH: u32 = (COLS * CELL_W) as u32;
    pub const HEIGHT: u32 = (ROWS * CELL_H) as u32;
    /// Pixels the window's buffer must hold.
    pub const PIXELS: usize = COLS * CELL_W * ROWS * CELL_H;

    /// Put a new terminal window on top of the desktop, drawn and focused.
    pub fn open<'a, const N: usize>(
        desktop: &mut Compositor<'a, N>,
        id: u32,
        x: i32,
        y: i32,
        pixels: &'a mut [u32],
        layout: Layout,
    ) -> Result<Self, Error> {
        if pixels.len() < Self::PIXELS {
            return Err(Error::InvalidImage);
        }
        // Opaque from the start: the background colour, then the first frame.
        pixels[..Self::PIXELS].fill(PALETTE[usize::from(DEFAULT_BG)]);
        desktop.add_editable(id, x, y, Self::WIDTH, Self::HEIGHT, pixels, true)?;
        let mut window = Self {
            id,
            term: Terminal::new(),
            renderer: Renderer::default(),
            keys: Keymap::new(layout),
        };
        window.redraw(desktop)?;
        Ok(window)
    }

    pub fn id(&self) -> u32 {
        self.id
    }

    pub fn terminal(&self) -> &Terminal<COLS, ROWS> {
        &self.term
    }

    pub fn keymap(&mut self) -> &mut Keymap {
        &mut self.keys
    }

    /// Show what the program wrote.
    pub fn write<const N: usize>(
        &mut self,
        desktop: &mut Compositor<'_, N>,
        bytes: &[u8],
    ) -> Result<(), Error> {
        self.term.feed(bytes);
        self.redraw(desktop)
    }

    /// Draw the rows that changed into the window and mark them for repaint.
    fn redraw<const N: usize>(&mut self, desktop: &mut Compositor<'_, N>) -> Result<(), Error> {
        let (term, renderer) = (&mut self.term, &mut self.renderer);
        desktop.edit(self.id, |pixels, width| {
            let mut target = Target {
                width: Self::WIDTH as usize,
                height: Self::HEIGHT as usize,
                pitch: width as usize,
                pixels,
            };
            let frame = renderer
                .frame(term, &mut target)
                .expect("the window is exactly the terminal's size");
            if frame.rows == 0 {
                return None;
            }
            let first = frame.rows.trailing_zeros();
            let last = 63 - frame.rows.leading_zeros();
            Some(gfx_raster::Rect {
                x: 0,
                y: first * CELL_H as u32,
                width: Self::WIDTH,
                height: (last - first + 1) * CELL_H as u32,
            })
        })?;
        Ok(())
    }

    /// A delivery from the desktop. Key presses for this window come back
    /// as the bytes the program reads; anything else gives nothing.
    pub fn deliver(&mut self, delivery: Delivery) -> Option<Encoded> {
        let Delivery::Key { id, code, down } = delivery else {
            return None;
        };
        if id != self.id {
            return None;
        }
        let usage = u16::try_from(code).ok()?;
        let first = self.keys.key(usage, down);
        // After a dead key, the key that didn't compose comes second.
        let second = self.keys.pending();
        let cursor = self.term.application_cursor();
        let mut bytes = encode(first?.0, first?.1, cursor);
        if let Some((key, mods)) = second {
            // `^` is one byte and no key encodes to more than seven.
            bytes = bytes.then(&encode(key, mods, cursor))?;
        }
        (!bytes.as_bytes().is_empty()).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::desktop_input::{Event, Router};
    use super::gfx_raster::Surface;
    use super::*;

    const W: u32 = 200;
    const H: u32 = 120;
    const BG: u32 = 0xff10_2030;
    const COLS: usize = 20;
    const ROWS: usize = 6;
    type Term = TerminalWindow<COLS, ROWS>;
    const MOVE_KEY: u32 = 0xe3;

    fn compose<const N: usize>(c: &mut Compositor<'_, N>, screen: &mut [u32]) {
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: screen,
            depth: None,
        };
        c.compose(&mut target).unwrap();
    }

    /// The terminal's own rendering of everything it has been sent.
    fn reference(bytes: &[u8]) -> Vec<u32> {
        let mut term = Terminal::<COLS, ROWS>::new();
        term.feed(bytes);
        let mut pixels = vec![0; Term::PIXELS];
        let mut target = Target {
            width: Term::WIDTH as usize,
            height: Term::HEIGHT as usize,
            pitch: Term::WIDTH as usize,
            pixels: &mut pixels,
        };
        Renderer::default().frame(&mut term, &mut target).unwrap();
        pixels
    }

    fn region(screen: &[u32], x: u32, y: u32) -> Vec<u32> {
        (0..Term::HEIGHT)
            .flat_map(|row| {
                let start = ((y + row) * W + x) as usize;
                screen[start..start + Term::WIDTH as usize].to_vec()
            })
            .collect()
    }

    /// A program that echoes what it reads, the way a shell's line editor
    /// does: Enter starts a new line, Backspace rubs out.
    fn echo(input: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for &b in input {
            match b {
                b'\r' => out.extend_from_slice(b"\r\n"),
                0x7f => out.extend_from_slice(b"\x08 \x08"),
                _ => out.push(b),
            }
        }
        out
    }

    #[test]
    fn typing_on_the_desktop_reaches_the_terminal_and_the_screen() {
        let wallpaper = vec![0xff40_4040u32; 60 * 40];
        let mut pixels = vec![0u32; Term::PIXELS];
        let mut c = Compositor::<4>::new(W, H, BG).unwrap();
        c.add(1, 5, 5, 60, 40, &wallpaper, true).unwrap();
        let (tx, ty) = (30, 40);
        let mut term = Term::open(&mut c, 7, tx, ty, &mut pixels, Layout::TurkishQ).unwrap();
        assert_eq!(c.focused(), Some(7));
        let mut screen = vec![0u32; (W * H) as usize];
        compose(&mut c, &mut screen);
        let mut sent = b"$ ".to_vec();
        term.write(&mut c, b"$ ").unwrap();

        // A click on the wallpaper moves the focus away: keys go nowhere.
        let mut router = Router::new(MOVE_KEY);
        let deliver = |router: &mut Router, c: &mut Compositor<'_, 4>, event| {
            router.handle(c, event).unwrap()
        };
        deliver(&mut router, &mut c, Event::PointerTo { x: 10, y: 10 });
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: true,
            },
        );
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        );
        assert_eq!(c.focused(), Some(1));
        let stray = deliver(
            &mut router,
            &mut c,
            Event::Key {
                code: 0x04,
                down: true,
            },
        );
        assert_eq!(stray.and_then(|d| term.deliver(d)), None);
        deliver(
            &mut router,
            &mut c,
            Event::Key {
                code: 0x04,
                down: false,
            },
        );
        // A click on the terminal, where the raised wallpaper doesn't
        // cover it, gives it the keyboard and brings it back on top.
        deliver(
            &mut router,
            &mut c,
            Event::PointerTo {
                x: tx + 50,
                y: ty + 20,
            },
        );
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: true,
            },
        );
        deliver(
            &mut router,
            &mut c,
            Event::Button {
                button: 0,
                down: false,
            },
        );
        assert_eq!(c.focused(), Some(7));

        // "Işık ls" with a typo rubbed out, then Enter, on Turkish Q.
        const SHIFT: u32 = 0xe1;
        let events: &[(u32, bool)] = &[
            (SHIFT, true),
            (0x0c, true),
            (0x0c, false),
            (SHIFT, false),
            (0x33, true),
            (0x33, false),
            (0x0c, true),
            (0x0c, false),
            (0x0e, true),
            (0x0e, false),
            (0x2c, true),
            (0x2c, false),
            (0x0f, true),
            (0x0f, false),
            (0x16, true),
            (0x16, false),
            (0x16, true),
            (0x16, false),
            (0x2a, true),
            (0x2a, false),
            (0x28, true),
            (0x28, false),
        ];
        let mut read = Vec::new();
        for &(code, down) in events {
            let delivery = deliver(&mut router, &mut c, Event::Key { code, down });
            if let Some(bytes) = delivery.and_then(|d| term.deliver(d)) {
                read.extend_from_slice(bytes.as_bytes());
                let shown = echo(bytes.as_bytes());
                sent.extend_from_slice(&shown);
                term.write(&mut c, &shown).unwrap();
            }
            compose(&mut c, &mut screen);
        }
        assert_eq!(read, "Işık lss\x7f\r".as_bytes());
        // The program read UTF-8; the terminal keeps Latin-5 and draws the
        // Turkish letters.
        assert_eq!(
            term.terminal().row_text(0).trim_ascii_end(),
            b"$ I\xfe\xfdk ls"
        );
        assert_eq!(term.terminal().cursor(), (1, 0));
        // What the screen shows is the terminal's own rendering, unchanged
        // by the trip through the compositor.
        assert_eq!(region(&screen, tx as u32, ty as u32), reference(&sent));
        // And the incremental repaints add up to a full one.
        let mut full = vec![0u32; (W * H) as usize];
        c.damage_all();
        compose(&mut c, &mut full);
        assert_eq!(screen, full);
    }

    #[test]
    fn dead_circumflex_reaches_the_program_as_utf8() {
        let mut pixels = vec![0u32; Term::PIXELS];
        let mut c = Compositor::<4>::new(W, H, BG).unwrap();
        let mut term = Term::open(&mut c, 3, 0, 0, &mut pixels, Layout::TurkishQ).unwrap();
        let send = |term: &mut Term, code: u32, down: bool| {
            term.deliver(Delivery::Key { id: 3, code, down })
        };
        let dead = |term: &mut Term| {
            assert_eq!(send(term, 0xe1, true), None);
            assert_eq!(send(term, 0x20, true), None, "dead key sends nothing yet");
            send(term, 0x20, false);
            send(term, 0xe1, false);
        };
        dead(&mut term);
        assert_eq!(
            send(&mut term, 0x04, true).unwrap().as_bytes(),
            "â".as_bytes()
        );
        send(&mut term, 0x04, false);
        dead(&mut term);
        assert_eq!(send(&mut term, 0x28, true).unwrap().as_bytes(), b"^\r");
        // Every key after the dead key arrives whole, behind the `^`,
        // with every modifier mix and both cursor modes.
        for app in [false, true] {
            term.write(&mut c, if app { b"\x1b[?1h" } else { b"\x1b[?1l" })
                .unwrap();
            for held in 0u8..8 {
                for usage in (0x04u32..=0x65).filter(|u| ![0x20, 0x29, 0x2a, 0x2c].contains(u)) {
                    let mods: Vec<u32> = [0xe0, 0xe1, 0xe2]
                        .into_iter()
                        .enumerate()
                        .filter(|(i, _)| held & (1 << i) != 0)
                        .map(|(_, m)| m)
                        .collect();
                    // What the key sends on its own.
                    for &m in &mods {
                        send(&mut term, m, true);
                    }
                    let plain = send(&mut term, usage, true);
                    send(&mut term, usage, false);
                    for &m in &mods {
                        send(&mut term, m, false);
                    }
                    if usage == 0x39 || usage == 0x53 {
                        // Caps Lock and Num Lock toggle: put them back.
                        send(&mut term, usage, true);
                        send(&mut term, usage, false);
                        continue;
                    }
                    dead(&mut term);
                    for &m in &mods {
                        send(&mut term, m, true);
                    }
                    let after = send(&mut term, usage, true);
                    send(&mut term, usage, false);
                    for &m in &mods {
                        send(&mut term, m, false);
                    }
                    let typed = plain
                        .and_then(|e| core::str::from_utf8(e.as_bytes()).ok().map(String::from));
                    let vowel = typed
                        .as_deref()
                        .filter(|t| "aeiouAEIOUİ".contains(t) && t.chars().count() == 1);
                    if held & 0b101 == 0 && vowel.is_some() {
                        // Vowels typed without Ctrl or Alt compose instead.
                        let got = core::str::from_utf8(after.unwrap().as_bytes())
                            .unwrap()
                            .to_string();
                        assert!(
                            "âêîôûÂÊÎÔÛ".contains(got.as_str()) && got.chars().count() == 1,
                            "{got}"
                        );
                        continue;
                    }
                    let mut want = b"^".to_vec();
                    want.extend_from_slice(
                        plain
                            .map(|e| e.as_bytes().to_vec())
                            .unwrap_or_default()
                            .as_slice(),
                    );
                    assert_eq!(
                        after.unwrap().as_bytes(),
                        want.as_slice(),
                        "usage {usage:#x} held {held:#b} app {app}"
                    );
                }
            }
        }
    }

    #[test]
    fn open_and_delivery_rules() {
        let mut short = vec![0u32; Term::PIXELS - 1];
        let mut pixels = vec![0u32; Term::PIXELS];
        let mut c = Compositor::<4>::new(W, H, BG).unwrap();
        assert!(matches!(
            Term::open(&mut c, 3, 0, 0, &mut short, Layout::Us),
            Err(Error::InvalidImage)
        ));
        let mut term = Term::open(&mut c, 3, 10, 20, &mut pixels, Layout::Us).unwrap();
        assert_eq!(term.id(), 3);
        let mut screen = vec![0u32; (W * H) as usize];
        compose(&mut c, &mut screen);
        let key = |id, code, down| Delivery::Key { id, code, down };
        assert_eq!(
            term.deliver(key(4, 0x04, true)),
            None,
            "another window's key"
        );
        assert_eq!(term.deliver(key(3, 0x04, false)), None, "a release");
        assert_eq!(
            term.deliver(key(3, 0x1_0004, true)),
            None,
            "not a HID usage"
        );
        let pointer = Delivery::Pointer {
            id: 3,
            x: 1,
            y: 1,
            buttons: 0,
        };
        assert_eq!(term.deliver(pointer), None);
        assert_eq!(term.deliver(key(3, 0x04, true)).unwrap().as_bytes(), b"a");
        // The program asks for application cursor keys.
        let up = key(3, 0x52, true);
        assert_eq!(term.deliver(up).unwrap().as_bytes(), b"\x1b[A");
        term.write(&mut c, b"\x1b[?1h").unwrap();
        assert_eq!(term.deliver(up).unwrap().as_bytes(), b"\x1bOA");
        // The layout can change while the window is open.
        term.keymap().set_layout(Layout::TurkishQ);
        assert_eq!(
            term.deliver(key(3, 0x0c, true)).unwrap().as_bytes(),
            "ı".as_bytes()
        );
        // Text on the third row repaints only that row of cells. The cursor
        // starts and ends on that row, so no other row changes.
        term.write(&mut c, b"\x1b[3;1H").unwrap();
        compose(&mut c, &mut screen);
        term.write(&mut c, b"hi").unwrap();
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut screen,
            depth: None,
        };
        let repaint = c.compose(&mut target).unwrap().unwrap();
        assert_eq!(
            repaint.area,
            gfx_raster::Rect {
                x: 10,
                y: 20 + 2 * CELL_H as u32,
                width: Term::WIDTH,
                height: CELL_H as u32,
            }
        );
        // Nothing written, nothing repainted.
        term.write(&mut c, b"").unwrap();
        let mut target = Surface {
            width: W,
            height: H,
            pitch: W,
            color: &mut screen,
            depth: None,
        };
        assert_eq!(c.compose(&mut target).unwrap(), None);
    }
}
