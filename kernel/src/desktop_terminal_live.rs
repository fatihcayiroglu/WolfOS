//! The desktop terminal on a live PS/2 keyboard (P5). Bytes from the
//! keyboard's IRQ1 queue (scan code set 1) become USB HID key presses and
//! releases, go through the desktop's router to the focused terminal
//! window on the Turkish Q layout, and reach a program that echoes what it
//! reads. Every key is repainted by damage only and shown at once.
//!
//! The pure part, [`Live`], is host-tested against the byte stream QEMU's
//! `sendkey` produces for [`LIVE_KEYS`]. The kernel part, `run`, exists
//! only in the `ps2-desktop-terminal-smoke` flavor: BSP only, PIC IRQ1
//! only, CPU rendering, no GPU command submission, no DMA.

#[cfg(test)]
#[path = "ps2_set1_hid.rs"]
mod ps2_set1_hid;
#[cfg(test)]
#[path = "terminal_window.rs"]
mod terminal_window;
#[cfg(test)]
#[path = "usb_boot_hid.rs"]
mod usb_boot_hid;

#[cfg(all(not(test), feature = "ps2-desktop-terminal-smoke"))]
use crate::ps2_set1_hid;
#[cfg(not(test))]
use crate::terminal_window;
// Only the PS/2 flavor decodes scan code set 1; USB reports HID usages.
#[cfg(any(test, feature = "ps2-desktop-terminal-smoke"))]
use ps2_set1_hid::Set1;
use terminal_window::scene::{Played, SceneError, Session};

/// The keys the emulator smoke presses, as QEMU `sendkey` names, one
/// `sendkey` each, on a US-positioned keyboard read as Turkish Q:
/// "İş günü@", a stray "x" rubbed out, then Enter. Read by the emulator
/// harness and the host tests, not by the kernel.
#[cfg(test)]
pub const LIVE_KEYS: [&str; 11] = [
    "shift-apostrophe",
    "semicolon",
    "spc",
    "g",
    "bracket_right",
    "n",
    "bracket_right",
    "alt_r-q",
    "x",
    "backspace",
    "ret",
];
/// The bytes the program reads.
#[cfg(any(
    test,
    all(
        any(feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"),
        not(feature = "usb-desktop-pointer-smoke"),
    ),
))]
pub const LIVE_READ: &[u8] = "İş günü@x\x7f\r".as_bytes();
/// The screen once the line is read, composed incrementally.
#[cfg(any(
    test,
    all(
        any(feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"),
        not(feature = "usb-desktop-pointer-smoke"),
    ),
))]
pub const LIVE_FNV: u64 = 0x772c_8724_8c3d_e0c7;
/// Pixels written by every incremental repaint together.
#[cfg(any(
    test,
    all(
        any(feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"),
        not(feature = "usb-desktop-pointer-smoke"),
    ),
))]
pub const LIVE_WRITTEN: u64 = 150_400;
#[cfg(any(
    test,
    all(
        any(feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"),
        not(feature = "usb-desktop-pointer-smoke"),
    ),
))]
pub const LIVE_REPAINTS: u32 = 14;

/// What the finished session must show: the program's reads and the
/// screen, composed incrementally.
pub struct Expected {
    pub read: &'static [u8],
    pub fnv: u64,
    pub written: u64,
    pub repaints: u32,
}

/// The line typed on a keyboard alone.
#[cfg(any(
    test,
    all(
        any(feature = "ps2-desktop-terminal-smoke", feature = "usb-desktop-terminal-smoke"),
        not(feature = "usb-desktop-pointer-smoke"),
    ),
))]
pub const LIVE: Expected = Expected {
    read: LIVE_READ,
    fnv: LIVE_FNV,
    written: LIVE_WRITTEN,
    repaints: LIVE_REPAINTS,
};

/// The pointer proof, after the line: a USB tablet moves to a point on the
/// panel and clicks, `sendkey a` is pressed while the panel has the keys
/// (the program reads nothing), the tablet moves to a point on the
/// terminal and clicks, and `sendkey b` is read. Positions are the tablet's
/// absolute values, 0..=POINTER_MAX on each axis, spread over the desktop
/// (`scale`). Read by the emulator harness and the host tests.
#[cfg(test)]
pub const POINTER_MAX: i32 = 0x7fff;
#[cfg(test)]
pub const POINTER_PANEL: (i32, i32) = (4096, 6554);
#[cfg(test)]
pub const POINTER_TERMINAL: (i32, i32) = (23552, 21300);
#[cfg(test)]
pub const POINTER_PANEL_KEY: &str = "a";
#[cfg(test)]
pub const POINTER_TERMINAL_KEY: &str = "b";
/// The bytes the program reads: the line, then the key typed after the
/// click back into the terminal.
#[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
pub const POINTER_READ: &[u8] = "İş günü@x\x7f\rb".as_bytes();
/// The screen once the second key is read, composed incrementally.
#[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
pub const POINTER_FNV: u64 = 0x9055_d2fb_1f59_7d5b;
#[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
pub const POINTER_WRITTEN: u64 = 183_700;
#[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
pub const POINTER_REPAINTS: u32 = 17;

#[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
pub const POINTER: Expected = Expected {
    read: POINTER_READ,
    fnv: POINTER_FNV,
    written: POINTER_WRITTEN,
    repaints: POINTER_REPAINTS,
};

/// An absolute pointer value, `0..=max`, as a coordinate on a desktop axis
/// `span` pixels long: the device's whole range covers the desktop.
#[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
pub fn scale(value: i32, max: i32, span: u32) -> Option<i32> {
    if max <= 0 || value < 0 || value > max || span == 0 {
        return None;
    }
    Some((i64::from(value) * i64::from(span) / (i64::from(max) + 1)) as i32)
}

/// What one keyboard byte did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Nothing the program reads (a release, a modifier, a prefix byte).
    Nothing,
    /// The program read something; this many reads so far.
    Read(u32),
    /// The program read Enter: the line is complete.
    Line(u32),
}

pub struct Live<'a> {
    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke"))]
    set1: Set1,
    session: Session<'a>,
    reads: u32,
    /// The pointer's buttons and position as last reported.
    #[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
    buttons: u32,
    #[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
    at: Option<(i32, i32)>,
}

impl<'a> Live<'a> {
    /// The desktop, composed, with the terminal focused.
    pub fn open(
        panel: &'a mut [u32],
        terminal: &'a mut [u32],
        screen: &mut [u32],
    ) -> Result<Self, SceneError> {
        let mut session = Session::open(panel, terminal)?;
        session.compose(screen)?;
        session.focus_terminal(screen)?;
        Ok(Self {
            #[cfg(any(test, feature = "ps2-desktop-terminal-smoke"))]
            set1: Set1::new(),
            session,
            reads: 0,
            #[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
            buttons: 0,
            #[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
            at: None,
        })
    }

    /// One report from an absolute pointer, in desktop coordinates: a move
    /// if the position changed, then a press or release for each button
    /// that changed, lowest first. Buttons are bits 0..8. Returns the
    /// window that has the keys afterwards.
    #[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
    pub fn pointer(
        &mut self,
        buttons: u32,
        x: i32,
        y: i32,
        screen: &mut [u32],
    ) -> Result<Option<u32>, SceneError> {
        if buttons >> 8 != 0 {
            return Err(SceneError::Read);
        }
        if self.at != Some((x, y)) {
            self.session.pointer_to(x, y, screen)?;
            self.at = Some((x, y));
        }
        let changed = self.buttons ^ buttons;
        for button in 0..8u8 {
            let bit = 1u32 << button;
            if changed & bit != 0 {
                self.session.button(button, buttons & bit != 0, screen)?;
            }
        }
        self.buttons = buttons;
        Ok(self.session.focused())
    }

    /// Incremental repaints so far.
    #[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
    pub fn repaints(&self) -> u32 {
        self.session.repaints()
    }

    /// One byte from the PS/2 keyboard.
    #[cfg(any(test, feature = "ps2-desktop-terminal-smoke"))]
    pub fn byte(&mut self, byte: u8, screen: &mut [u32]) -> Result<Step, SceneError> {
        let mut step = Step::Nothing;
        for event in self.set1.feed(byte).as_slice() {
            let next = self.hid(event.usage, event.down, screen)?;
            if next != Step::Nothing {
                step = next;
            }
        }
        Ok(step)
    }

    /// One press or release of a HID keyboard usage, from any keyboard.
    pub fn hid(&mut self, usage: u16, down: bool, screen: &mut [u32]) -> Result<Step, SceneError> {
        if self.session.key(u32::from(usage), down, screen)? == 0 {
            return Ok(Step::Nothing);
        }
        self.reads += 1;
        Ok(if self.session.read().last() == Some(&b'\r') {
            Step::Line(self.reads)
        } else {
            Step::Read(self.reads)
        })
    }

    pub fn read(&self) -> &[u8] {
        self.session.read()
    }

    pub fn finish(self, screen: &mut [u32]) -> Result<Played, SceneError> {
        self.session.finish(screen)
    }
}

// The USB terminal drives the session itself; the PS/2 one runs `run`.
#[cfg(all(not(test), feature = "usb-desktop-terminal-smoke"))]
pub use kernel::{Desk, Evidence, open};
#[cfg(all(not(test), feature = "ps2-desktop-terminal-smoke"))]
pub use kernel::run;

#[cfg(not(test))]
mod kernel {
    use super::{Expected, Live, SceneError, Step};
    // The pointer flavor checks its own expectation, not the typed line.
    #[cfg(not(feature = "usb-desktop-pointer-smoke"))]
    use super::LIVE;
    use crate::{serial, terminal_window::scene};

    /// Top-left pixel of the region the desktop is shown in.
    const X0: usize = 640;
    const Y0: usize = 96;
    const ROWS: usize = scene::HEIGHT as usize;
    const COLS: usize = scene::WIDTH as usize;

    struct Buffers {
        screen: [u32; scene::SCREEN_PIXELS],
        saved: [u32; scene::SCREEN_PIXELS],
        panel: [u32; scene::PANEL_PIXELS],
        terminal: [u32; scene::TERMINAL_PIXELS],
    }

    static mut BUFFERS: Buffers = Buffers {
        screen: [0; scene::SCREEN_PIXELS],
        saved: [0; scene::SCREEN_PIXELS],
        panel: [0; scene::PANEL_PIXELS],
        terminal: [0; scene::TERMINAL_PIXELS],
    };

    fn fail(stage: &str) -> ! {
        serial::write_fmt(format_args!("WOLFOS_DESKTOP_LIVE_FAIL stage={}\n", stage));
        crate::halt_forever()
    }

    /// Like `fail`, naming the layer that refused and its error.
    fn refused(stage: &str, error: &SceneError) -> ! {
        let (layer, cause) = error.cause();
        serial::write_fmt(format_args!(
            "WOLFOS_DESKTOP_LIVE_FAIL stage={} layer={} error={:?}\n",
            stage, layer, cause
        ));
        crate::halt_forever()
    }

    /// The input path's counts, checked when the line is done.
    pub struct Evidence {
        /// `keyboard=` in the evidence line.
        pub keyboard: &'static str,
        pub irqs: usize,
        pub eois: usize,
        pub dropped: usize,
        pub poisoned: bool,
    }

    /// The desktop shown in a framebuffer region, typed key by key.
    pub struct Desk {
        live: Live<'static>,
        screen: &'static mut [u32; scene::SCREEN_PIXELS],
        saved: &'static [u32; scene::SCREEN_PIXELS],
        out: Shown,
        reads: u32,
    }

    /// Show the desktop, the terminal focused, in the framebuffer. Call once.
    pub fn open(width: u64, height: u64, pitch: u64, shifts: (u8, u8, u8), pointer: *mut u8) -> Desk {
        // The scene's pixels are 0xAARRGGBB, so the framebuffer must be
        // 32 bpp x8r8g8b8 (the caller checked 32 bpp and 8-bit masks).
        if shifts != (16, 8, 0)
            || width < (X0 + COLS) as u64
            || height < (Y0 + ROWS) as u64
            || pitch % 4 != 0
            || pitch / 4 < width
            || pointer.is_null()
            || (pointer as usize) % 4 != 0
        {
            fail("layout");
        }
        let stride = pitch as usize / 4;
        let framebuffer = pointer.cast::<u32>();
        // SAFETY: BSP only, called once; no other reference to BUFFERS.
        let buffers = unsafe { &mut *(&raw mut BUFFERS) };
        for row in 0..ROWS {
            for col in 0..COLS {
                // SAFETY: inside the checked framebuffer, aligned.
                buffers.saved[row * COLS + col] = unsafe {
                    framebuffer
                        .add((Y0 + row) * stride + X0 + col)
                        .read_volatile()
                };
            }
        }
        let live = match Live::open(&mut buffers.panel, &mut buffers.terminal, &mut buffers.screen) {
            Ok(live) => live,
            Err(error) => refused("open", &error),
        };
        let out = Shown { framebuffer, stride };
        out.show(&buffers.screen);
        Desk {
            live,
            screen: &mut buffers.screen,
            saved: &buffers.saved,
            out,
            reads: 0,
        }
    }

    impl Desk {
        fn after(&mut self, step: Step) -> Step {
            if let Step::Read(reads) | Step::Line(reads) = step {
                self.out.show(self.screen);
                serial::write_fmt(format_args!("WOLFOS_DESKTOP_TYPED reads={}\n", reads));
                self.reads = reads;
            }
            step
        }

        /// One byte from the PS/2 keyboard; what the program read is shown.
        #[cfg(any(test, feature = "ps2-desktop-terminal-smoke"))]
        pub fn byte(&mut self, byte: u8) -> Step {
            match self.live.byte(byte, self.screen) {
                Ok(step) => self.after(step),
                Err(error) => refused("key", &error),
            }
        }

        /// One press or release of a HID usage; what the program read is
        /// shown.
        #[cfg(any(test, feature = "usb-desktop-terminal-smoke"))]
        pub fn hid(&mut self, usage: u16, down: bool) -> Step {
            match self.live.hid(usage, down, self.screen) {
                Ok(step) => self.after(step),
                Err(error) => refused("key", &error),
            }
        }

        /// One report from an absolute pointer, in desktop coordinates;
        /// shown if anything was repainted. Returns the window that has the
        /// keys.
        #[cfg(feature = "usb-desktop-pointer-smoke")]
        pub fn pointer(&mut self, buttons: u32, x: i32, y: i32) -> Option<u32> {
            let before = self.live.repaints();
            match self.live.pointer(buttons, x, y, self.screen) {
                Ok(focus) => {
                    if self.live.repaints() != before {
                        self.out.show(self.screen);
                    }
                    focus
                }
                Err(error) => refused("pointer", &error),
            }
        }

        /// Reads so far.
        #[cfg(any(test, feature = "usb-desktop-pointer-smoke"))]
        pub fn reads(&self) -> u32 {
            self.reads
        }

        /// The line is done: compare with the host's result, scanout memory
        /// included, put back what was on the screen, and print the
        /// evidence line. Halts on any difference.
        #[cfg(any(
            test,
            all(
                any(
                    feature = "ps2-desktop-terminal-smoke",
                    feature = "usb-desktop-terminal-smoke",
                ),
                not(feature = "usb-desktop-pointer-smoke"),
            ),
        ))]
        pub fn finish(self, input: &Evidence) {
            self.finish_with(input, &LIVE)
        }

        /// As `finish`, against another published session.
        pub fn finish_with(self, input: &Evidence, expected: &Expected) {
            let read_ok = self.live.read() == expected.read;
            // Read the region back from scanout memory before the full repaint.
            let mut hash = crate::gfx_raster::scene::Fnv::new();
            for row in 0..ROWS {
                for col in 0..COLS {
                    hash.bytes(&self.out.pixel(row, col).to_le_bytes());
                }
            }
            let scanout_fnv = hash.0;
            let Desk { live, screen, saved, out, reads } = self;
            let played = match live.finish(screen) {
                Ok(played) => played,
                Err(error) => refused("finish", &error),
            };
            out.show(saved);
            let mut restored = true;
            for row in 0..ROWS {
                for col in 0..COLS {
                    restored &= out.pixel(row, col) == saved[row * COLS + col];
                }
            }
            let matched = read_ok
                && played.fnv == expected.fnv
                && played.full_fnv == expected.fnv
                && scanout_fnv == expected.fnv
                && played.written == expected.written
                && played.repaints == expected.repaints;
            if !matched || !restored || input.eois != input.irqs || input.dropped != 0 || input.poisoned {
                serial::write_fmt(format_args!(
                    "WOLFOS_DESKTOP_LIVE_FAIL stage=compare reads={} read_len={} image_fnv={:#018x} full_fnv={:#018x} scanout_fnv={:#018x} written={} repaints={} irqs={} eois={} dropped={}\n",
                    reads,
                    played.read_len,
                    played.fnv,
                    played.full_fnv,
                    scanout_fnv,
                    played.written,
                    played.repaints,
                    input.irqs,
                    input.eois,
                    input.dropped,
                ));
                crate::halt_forever();
            }
            serial::write_fmt(format_args!(
                "WOLFOS_DESKTOP_LIVE_OK keyboard={} layout=tr-q reads={} read={} read_fnv={:#018x} irqs={} eois={} dropped=0 repaints={} written={} image_fnv={:#018x} full_fnv={:#018x} scanout_fnv={:#018x} match=1 restored=1 native_accel=0\n",
                input.keyboard,
                reads,
                played.read_len,
                played.read_fnv,
                input.irqs,
                input.eois,
                played.repaints,
                played.written,
                played.fnv,
                played.full_fnv,
                scanout_fnv,
            ));
        }
    }

    /// The framebuffer region the desktop is shown in.
    struct Shown {
        framebuffer: *mut u32,
        stride: usize,
    }

    impl Shown {
        fn show(&self, pixels: &[u32]) {
            for row in 0..ROWS {
                for col in 0..COLS {
                    // SAFETY: `open` bounds-checked the region and alignment.
                    unsafe {
                        self.framebuffer
                            .add((Y0 + row) * self.stride + X0 + col)
                            .write_volatile(pixels[row * COLS + col]);
                    }
                }
            }
        }

        fn pixel(&self, row: usize, col: usize) -> u32 {
            // SAFETY: as in `show`.
            unsafe {
                self.framebuffer
                    .add((Y0 + row) * self.stride + X0 + col)
                    .read_volatile()
            }
        }
    }

    /// Wait for the next keyboard byte without missing a wake-up: the
    /// queue is checked with interrupts off, then `sti; hlt` together.
    #[cfg(feature = "ps2-desktop-terminal-smoke")]
    fn next_byte() -> u8 {
        loop {
            x86_64::instructions::interrupts::disable();
            match crate::ps2_irq::take() {
                Ok(Some(byte)) => {
                    x86_64::instructions::interrupts::enable();
                    return byte;
                }
                Ok(None) => x86_64::instructions::interrupts::enable_and_hlt(),
                Err(()) => {
                    x86_64::instructions::interrupts::enable();
                    fail("input_lost")
                }
            }
        }
    }

    /// The desktop terminal on the PS/2 keyboard's IRQ1.
    #[cfg(feature = "ps2-desktop-terminal-smoke")]
    pub fn run(width: u64, height: u64, pitch: u64, shifts: (u8, u8, u8), pointer: *mut u8) -> ! {
        let mut desk = open(width, height, pitch, shifts, pointer);
        crate::ps2_irq::start();
        serial::write_line("WOLFOS_DESKTOP_LIVE_READY vector=33 layout=tr-q focus=terminal");
        while !matches!(desk.byte(next_byte()), Step::Line(_)) {}
        x86_64::instructions::interrupts::disable();
        let (irqs, eois, dropped, poisoned) = crate::ps2_irq::evidence();
        desk.finish(&Evidence {
            keyboard: "ps2-irq1",
            irqs,
            eois,
            dropped,
            poisoned,
        });
        crate::halt_forever()
    }
}

#[cfg(test)]
mod tests {
    use super::terminal_window::scene::{self, PANEL_PIXELS, SCREEN_PIXELS, TERMINAL_PIXELS};
    use super::*;

    /// Set-1 make codes for the QEMU key names used here (US positions).
    fn make(name: &str) -> &'static [u8] {
        match name {
            "shift" => &[0x2a],
            "alt_r" => &[0xe0, 0x38],
            "apostrophe" => &[0x28],
            "semicolon" => &[0x27],
            "spc" => &[0x39],
            "g" => &[0x22],
            "bracket_right" => &[0x1b],
            "n" => &[0x31],
            "q" => &[0x10],
            "x" => &[0x2d],
            "backspace" => &[0x0e],
            "ret" => &[0x1c],
            _ => panic!("no set-1 code for {name}"),
        }
    }

    fn brk(name: &str) -> Vec<u8> {
        let mut bytes = make(name).to_vec();
        *bytes.last_mut().unwrap() |= 0x80;
        bytes
    }

    /// The bytes one `sendkey` produces: every key pressed in order, then
    /// released in reverse order.
    fn sendkey(combo: &str) -> Vec<u8> {
        let names: Vec<&str> = combo.split('-').collect();
        let mut bytes = Vec::new();
        for name in &names {
            bytes.extend_from_slice(make(name));
        }
        for name in names.iter().rev() {
            bytes.extend(brk(name));
        }
        bytes
    }

    struct Bufs {
        screen: Vec<u32>,
        panel: Vec<u32>,
        terminal: Vec<u32>,
    }

    fn bufs() -> Bufs {
        Bufs {
            screen: vec![0; SCREEN_PIXELS],
            panel: vec![0; PANEL_PIXELS],
            terminal: vec![0; TERMINAL_PIXELS],
        }
    }

    /// Play the keys; the steps each `sendkey` ended on, and the result.
    fn play(keys: &[&str]) -> (Vec<Step>, Vec<u8>, Played) {
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        let mut steps = Vec::new();
        for key in keys {
            let mut last = Step::Nothing;
            for byte in sendkey(key) {
                let step = live.byte(byte, &mut b.screen).unwrap();
                if step != Step::Nothing {
                    assert_eq!(last, Step::Nothing, "{key} read twice");
                    last = step;
                }
            }
            steps.push(last);
        }
        let read = live.read().to_vec();
        let played = live.finish(&mut b.screen).unwrap();
        (steps, read, played)
    }

    #[test]
    fn the_qemu_keys_type_the_published_line() {
        let (steps, read, played) = play(&LIVE_KEYS);
        // One read per key, the last one completing the line.
        let want: Vec<Step> = (1..=LIVE_KEYS.len() as u32)
            .map(|n| {
                if n == LIVE_KEYS.len() as u32 {
                    Step::Line(n)
                } else {
                    Step::Read(n)
                }
            })
            .collect();
        assert_eq!(steps, want);
        assert_eq!(read, LIVE_READ);
        assert_eq!(std::str::from_utf8(&read).unwrap(), "İş günü@x\u{7f}\r");
        assert_eq!(played.read_len as usize, LIVE_READ.len());
        assert_eq!(played.read_fnv, scene::bytes_fnv(LIVE_READ));
        assert_eq!(
            (played.fnv, played.full_fnv, played.written, played.repaints),
            (LIVE_FNV, LIVE_FNV, LIVE_WRITTEN, LIVE_REPAINTS),
            "{:#018x} {:#018x} {} {}",
            played.fnv,
            played.full_fnv,
            played.written,
            played.repaints
        );
        // Damage only: well under a full repaint per step.
        let full = u64::from(scene::WIDTH * scene::HEIGHT);
        assert!(played.repaints > 10);
        assert!(played.written < full * u64::from(played.repaints) / 4);
    }

    #[test]
    fn the_live_screen_differs_from_the_scripted_one() {
        let (_, _, played) = play(&LIVE_KEYS);
        assert_ne!(played.fnv, scene::FNV);
    }

    #[test]
    fn a_dropped_release_or_extra_prefix_changes_the_result() {
        // Without the Enter key the line never completes.
        let (steps, read, _) = play(&LIVE_KEYS[..10]);
        assert!(!steps.iter().any(|s| matches!(s, Step::Line(_))));
        assert_eq!(read, &LIVE_READ[..LIVE_READ.len() - 1]);
        // Left Alt is not AltGr: "alt-q" types nothing on Turkish Q.
        let mut keys = LIVE_KEYS.to_vec();
        keys[7] = "alt-q";
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        for key in &keys {
            let bytes = if *key == "alt-q" {
                // Left Alt is 38 / B8 without a prefix.
                vec![0x38, 0x10, 0x90, 0xb8]
            } else {
                sendkey(key)
            };
            for byte in bytes {
                live.byte(byte, &mut b.screen).unwrap();
            }
        }
        assert!(!live.read().contains(&b'@'));
    }

    #[test]
    fn noise_and_controller_replies_are_ignored() {
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        for byte in [0xfa, 0xfe, 0xee, 0x00, 0xff] {
            assert_eq!(live.byte(byte, &mut b.screen).unwrap(), Step::Nothing);
        }
        for byte in sendkey("g") {
            live.byte(byte, &mut b.screen).unwrap();
        }
        assert_eq!(live.read(), b"g");
    }

    /// Boot keyboard reports as QEMU's usb-kbd makes them: QEMU turns each
    /// key into set-1 bytes and its USB keyboard takes one byte per report
    /// (a prefix byte gives an unchanged report). Modelled here with the
    /// kernel's own set-1 decoder holding the modifier bits and key slots.
    fn usb_reports(keys: &[&str]) -> Vec<(u8, [u8; 6])> {
        let mut set1 = ps2_set1_hid::Set1::new();
        let (mut modifiers, mut held) = (0u8, Vec::<u8>::new());
        let mut reports = Vec::new();
        for key in keys {
            for byte in sendkey(key) {
                for event in set1.feed(byte).as_slice() {
                    let usage = event.usage as u8;
                    if (0xe0..=0xe7).contains(&usage) {
                        let bit = 1 << (usage - 0xe0);
                        if event.down { modifiers |= bit } else { modifiers &= !bit }
                    } else if event.down {
                        held.push(usage);
                    } else {
                        held.retain(|held| *held != usage);
                    }
                }
                let mut slots = [0u8; 6];
                slots[..held.len()].copy_from_slice(&held);
                reports.push((modifiers, slots));
            }
        }
        reports
    }

    #[test]
    fn the_usb_keyboard_types_the_same_line_and_screen() {
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        let mut diff = usb_boot_hid::BootDiff::new();
        let mut set1 = ps2_set1_hid::Set1::new();
        let set1_events: Vec<(u16, bool)> = LIVE_KEYS
            .iter()
            .flat_map(|key| sendkey(key))
            .flat_map(|byte| {
                set1.feed(byte).as_slice().iter().map(|e| (e.usage, e.down)).collect::<Vec<_>>()
            })
            .collect();
        let mut usb_events = Vec::new();
        let mut last = Step::Nothing;
        let reports = usb_reports(&LIVE_KEYS);
        // One report per set-1 byte: shift-apostrophe gives 4, alt_r-q 6
        // (Right Alt's E0 prefix comes with its press and its release),
        // every other key 2.
        assert_eq!(reports.len(), 28);
        for (modifiers, keys) in reports {
            let usb_boot_hid::Outcome::Changes(changes) = diff.feed(modifiers, keys) else {
                panic!("rollover");
            };
            for event in changes.as_slice() {
                usb_events.push((event.usage, event.down));
                let step = live.hid(event.usage, event.down, &mut b.screen).unwrap();
                if step != Step::Nothing {
                    last = step;
                }
            }
        }
        assert_eq!(usb_events, set1_events);
        assert_eq!(last, Step::Line(LIVE_KEYS.len() as u32));
        assert!(diff.idle());
        assert_eq!(live.read(), LIVE_READ);
        let played = live.finish(&mut b.screen).unwrap();
        assert_eq!(
            (played.fnv, played.full_fnv, played.written, played.repaints),
            (LIVE_FNV, LIVE_FNV, LIVE_WRITTEN, LIVE_REPAINTS)
        );
    }

    /// The HID usage of a one-letter QEMU key name.
    fn letter(name: &str) -> u16 {
        let byte = name.as_bytes();
        assert!(byte.len() == 1 && byte[0].is_ascii_lowercase());
        0x04 + u16::from(byte[0] - b'a')
    }

    /// The line from QEMU's USB keyboard, every press and release fed in.
    fn usb_line(live: &mut Live<'_>, screen: &mut [u32]) {
        let mut diff = usb_boot_hid::BootDiff::new();
        for (modifiers, keys) in usb_reports(&LIVE_KEYS) {
            let usb_boot_hid::Outcome::Changes(changes) = diff.feed(modifiers, keys) else {
                panic!("rollover");
            };
            for event in changes.as_slice() {
                live.hid(event.usage, event.down, screen).unwrap();
            }
        }
        assert_eq!(live.read(), LIVE_READ);
    }

    /// The tablet's three reports for one click at an absolute position:
    /// the move, the press, the release. Returns the focus after each.
    fn click(live: &mut Live<'_>, at: (i32, i32), screen: &mut [u32]) -> [Option<u32>; 3] {
        let x = scale(at.0, POINTER_MAX, scene::WIDTH).unwrap();
        let y = scale(at.1, POINTER_MAX, scene::HEIGHT).unwrap();
        [0, 1, 0].map(|buttons| live.pointer(buttons, x, y, screen).unwrap())
    }

    fn key(live: &mut Live<'_>, name: &str, screen: &mut [u32]) -> [Step; 2] {
        let usage = letter(name);
        [true, false].map(|down| live.hid(usage, down, screen).unwrap())
    }

    #[test]
    fn the_published_tablet_points_land_on_the_panel_and_the_terminal() {
        let panel = (
            scale(POINTER_PANEL.0, POINTER_MAX, scene::WIDTH).unwrap(),
            scale(POINTER_PANEL.1, POINTER_MAX, scene::HEIGHT).unwrap(),
        );
        let terminal = (
            scale(POINTER_TERMINAL.0, POINTER_MAX, scene::WIDTH).unwrap(),
            scale(POINTER_TERMINAL.1, POINTER_MAX, scene::HEIGHT).unwrap(),
        );
        assert_eq!((panel, terminal), ((40, 40), (230, 130)));
        let (px, py, pw, ph) = scene::PANEL;
        assert!(px <= panel.0 && panel.0 < px + pw as i32 && py <= panel.1 && panel.1 < py + ph as i32);
        // Away from the terminal, which starts at TERMINAL_AT.
        assert!(panel.0 < scene::TERMINAL_AT.0 && panel.1 < scene::TERMINAL_AT.1);
        assert!(terminal.0 >= px + pw as i32 || terminal.1 >= py + ph as i32);
    }

    #[test]
    fn scaling_covers_the_desktop_and_refuses_values_out_of_range() {
        assert_eq!(scale(0, POINTER_MAX, 320), Some(0));
        assert_eq!(scale(POINTER_MAX, POINTER_MAX, 320), Some(319));
        assert_eq!(scale(POINTER_MAX, POINTER_MAX, 200), Some(199));
        assert_eq!(scale(POINTER_MAX + 1, POINTER_MAX, 320), None);
        assert_eq!(scale(-1, POINTER_MAX, 320), None);
        assert_eq!(scale(0, 0, 320), None);
        assert_eq!(scale(5, 10, 0), None);
    }

    #[test]
    fn a_click_on_the_panel_takes_the_keys_and_a_click_back_returns_them() {
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        usb_line(&mut live, &mut b.screen);
        let terminal = Some(scene::TERMINAL_ID);
        let panel = Some(scene::PANEL_ID);
        assert_eq!(click(&mut live, POINTER_PANEL, &mut b.screen), [terminal, panel, panel]);
        assert_eq!(key(&mut live, POINTER_PANEL_KEY, &mut b.screen), [Step::Nothing; 2]);
        assert_eq!(click(&mut live, POINTER_TERMINAL, &mut b.screen), [panel, terminal, terminal]);
        let reads = LIVE_KEYS.len() as u32 + 1;
        assert_eq!(key(&mut live, POINTER_TERMINAL_KEY, &mut b.screen), [Step::Read(reads), Step::Nothing]);
        assert_eq!(live.read(), POINTER_READ);
        let played = live.finish(&mut b.screen).unwrap();
        println!(
            "pointer fnv={:#018x} full={:#018x} written={} repaints={}",
            played.fnv, played.full_fnv, played.written, played.repaints
        );
        assert_eq!(
            (played.fnv, played.full_fnv, played.written, played.repaints),
            (POINTER_FNV, POINTER_FNV, POINTER_WRITTEN, POINTER_REPAINTS)
        );
        assert_ne!(POINTER_FNV, LIVE_FNV);
    }

    #[test]
    fn without_the_panel_click_the_first_key_is_read() {
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        usb_line(&mut live, &mut b.screen);
        // A click on the terminal itself leaves the keys with it.
        click(&mut live, POINTER_TERMINAL, &mut b.screen);
        let reads = LIVE_KEYS.len() as u32 + 1;
        assert_eq!(key(&mut live, POINTER_PANEL_KEY, &mut b.screen)[0], Step::Read(reads));
        // A move alone, with no press, gives the panel nothing either.
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        usb_line(&mut live, &mut b.screen);
        let x = scale(POINTER_PANEL.0, POINTER_MAX, scene::WIDTH).unwrap();
        let y = scale(POINTER_PANEL.1, POINTER_MAX, scene::HEIGHT).unwrap();
        assert_eq!(live.pointer(0, x, y, &mut b.screen).unwrap(), Some(scene::TERMINAL_ID));
        assert_eq!(key(&mut live, POINTER_PANEL_KEY, &mut b.screen)[0], Step::Read(reads));
    }

    #[test]
    fn the_panel_click_and_the_click_back_repaint_and_a_bare_move_does_not() {
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        usb_line(&mut live, &mut b.screen);
        let line_screen = b.screen.clone();
        let before = live.repaints();
        let x = scale(POINTER_PANEL.0, POINTER_MAX, scene::WIDTH).unwrap();
        let y = scale(POINTER_PANEL.1, POINTER_MAX, scene::HEIGHT).unwrap();
        live.pointer(0, x, y, &mut b.screen).unwrap();
        assert_eq!(live.repaints(), before);
        live.pointer(1, x, y, &mut b.screen).unwrap();
        assert_eq!(live.repaints(), before + 1);
        assert_ne!(b.screen, line_screen, "the raised panel covers part of the terminal");
        live.pointer(0, x, y, &mut b.screen).unwrap();
        assert_eq!(live.repaints(), before + 1);
        click(&mut live, POINTER_TERMINAL, &mut b.screen);
        assert_eq!(live.repaints(), before + 2);
        assert_eq!(b.screen, line_screen, "raising the terminal again restores the screen");
    }

    #[test]
    fn buttons_past_the_eighth_are_refused() {
        let mut b = bufs();
        let mut live = Live::open(&mut b.panel, &mut b.terminal, &mut b.screen).unwrap();
        assert!(live.pointer(1 << 8, 10, 10, &mut b.screen).is_err());
    }

    #[test]
    fn short_buffers_are_refused() {
        let mut b = bufs();
        let mut short = vec![0u32; PANEL_PIXELS - 1];
        assert!(Live::open(&mut short, &mut b.terminal, &mut b.screen).is_err());
        let mut b = bufs();
        let mut screen = vec![0u32; SCREEN_PIXELS - 1];
        assert!(Live::open(&mut b.panel, &mut b.terminal, &mut screen).is_err());
    }
}
