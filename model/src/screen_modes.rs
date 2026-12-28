//! Screen sizes changed while the desktop runs (ADR-0436): which sizes are
//! offered, the register sequence that sets one on a Bochs display adapter
//! and proves it by reading back, and the trial that takes a change back
//! unless the user confirms it.
//!
//! The registers are reached through [`Dispi`], so the sequence runs against
//! a model of the adapter on the host. The adapter exists in emulators only
//! (QEMU's `VGA`, `secondary-vga` and `bochs-display`, PCI 1234:1111); no
//! real card is programmed here.

/// The sizes offered, smallest first.
pub const MODES: [(u32, u32); 13] = [
    (640, 480), (800, 600), (1024, 768), (1280, 720), (1280, 800),
    (1366, 768), (1600, 900), (1920, 1080), (2560, 1440), (3440, 1440),
    (3840, 2160), (5120, 2880), (7680, 4320),
];
/// Screens the desktop drives: the one it booted on and one more.
pub const SCREENS: usize = 2;
/// Bytes per pixel in every mode set here.
const PIXEL: u64 = 4;
/// The most video memory any offered mode needs.
pub const MOST_BYTES: u64 = 7680 * 4320 * PIXEL;

const ID: u16 = 0;
const XRES: u16 = 1;
const YRES: u16 = 2;
const BPP: u16 = 3;
const ENABLE: u16 = 4;
const BANK: u16 = 5;
const VIRT_WIDTH: u16 = 6;
const X_OFFSET: u16 = 8;
const Y_OFFSET: u16 = 9;
/// Video memory in units of 64 KiB.
const MEMORY_64K: u16 = 10;
const IDS: core::ops::RangeInclusive<u16> = 0xb0c0..=0xb0c5;
/// ENABLE: the mode is on, and its pixels are linear in the first BAR.
const ON: u16 = 0x01 | 0x40;

/// The adapter's DISPI registers, by index.
pub trait Dispi {
    fn read(&mut self, index: u16) -> u16;
    fn write(&mut self, index: u16, value: u16);
}

/// What a screen shows and could show.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Info {
    /// None while it is switched off, or absent.
    pub size: Option<(u32, u32)>,
    /// Bit `n`: `MODES[n]` can be set. None for a screen whose size only the
    /// firmware chooses, and for an absent one.
    pub offered: u16,
    /// How large it says it is, across and down.
    pub millimetres: Option<(u32, u32)>,
}

impl Info {
    pub fn offers(self, size: (u32, u32)) -> bool {
        MODES.iter().position(|&mode| mode == size).is_some_and(|n| self.offered & 1 << n != 0)
    }

    /// The offered sizes, smallest first.
    pub fn modes(self) -> impl Iterator<Item = (u32, u32)> {
        MODES.into_iter().filter(move |&mode| self.offers(mode))
    }

    /// The offered size `step` places after the one shown, around the ends;
    /// with `off`, switched off is one more place.
    pub fn next(self, step: i8, off: bool) -> Option<Option<(u32, u32)>> {
        let count = self.modes().count() as isize;
        if count == 0 {
            return None;
        }
        let places = count + isize::from(off);
        // A size not offered lies before the first offered one it is
        // smaller than.
        let at = match self.size {
            None => count,
            Some(size) => self.modes().position(|mode| mode == size).map_or_else(
                || self.modes().filter(|&(w, h)| w * h < size.0 * size.1).count() as isize - isize::from(step > 0),
                |at| at as isize,
            ),
        };
        let next = (at + isize::from(step.signum())).rem_euclid(places);
        Some(if next == count { None } else { self.modes().nth(next as usize) })
    }
}

/// The adapter's video memory in bytes, if this is one.
pub fn memory(dispi: &mut impl Dispi) -> Option<u64> {
    let bytes = u64::from(dispi.read(MEMORY_64K)) << 16;
    (IDS.contains(&dispi.read(ID)) && bytes != 0).then_some(bytes)
}

/// The adapter's widths are multiples of this; it rounds others down.
const WIDTHS: u32 = 8;

/// The modes the adapter can show with `bytes` of video memory, as
/// [`Info::offered`].
pub fn fitting(bytes: u64) -> u16 {
    MODES.iter().enumerate()
        .filter(|(_, (w, h))| w % WIDTHS == 0 && u64::from(*w) * u64::from(*h) * PIXEL <= bytes)
        .fold(0, |bits, (n, _)| bits | 1 << n)
}

/// The size shown now, if the adapter shows 32-bit linear pixels without
/// padding from the start of its memory.
pub fn shown(dispi: &mut impl Dispi) -> Option<(u32, u32)> {
    let (width, height) = (dispi.read(XRES), dispi.read(YRES));
    let plain = dispi.read(ENABLE) & ON == ON && dispi.read(BPP) == 32 && dispi.read(VIRT_WIDTH) == width
        && dispi.read(X_OFFSET) == 0 && dispi.read(Y_OFFSET) == 0;
    (plain && width != 0 && height != 0).then_some((width.into(), height.into()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetError {
    /// Not a size this adapter can hold; nothing was written.
    Size,
    /// The adapter did not take it, and shows what it did before.
    Refused,
    /// Nor would it go back.
    Lost,
}

/// Show `size` with 32-bit pixels, cleared, and prove it by reading every
/// register back. If the adapter shows anything else, the size it had is set
/// again.
pub fn set(dispi: &mut impl Dispi, size: (u32, u32)) -> Result<(), SetError> {
    let bytes = memory(dispi).ok_or(SetError::Size)?;
    let (Ok(width), Ok(height)) = (u16::try_from(size.0), u16::try_from(size.1)) else {
        return Err(SetError::Size);
    };
    if width == 0 || height == 0 || u64::from(width) * u64::from(height) * PIXEL > bytes {
        return Err(SetError::Size);
    }
    let before = (dispi.read(XRES), dispi.read(YRES), dispi.read(ENABLE) & 1 != 0);
    program(dispi, width, height);
    if shown(dispi) == Some(size) {
        return Ok(());
    }
    if !before.2 {
        off(dispi);
        return Err(SetError::Refused);
    }
    program(dispi, before.0, before.1);
    Err(if shown(dispi) == Some((before.0.into(), before.1.into())) { SetError::Refused } else { SetError::Lost })
}

fn program(dispi: &mut impl Dispi, width: u16, height: u16) {
    // The size registers take a new value only while the mode is off.
    for (index, value) in [
        (ENABLE, 0), (BPP, 32), (XRES, width), (YRES, height), (BANK, 0),
        (VIRT_WIDTH, width), (X_OFFSET, 0), (Y_OFFSET, 0), (ENABLE, ON),
    ] {
        dispi.write(index, value);
    }
}

/// Show nothing.
pub fn off(dispi: &mut impl Dispi) {
    dispi.write(ENABLE, 0);
}

/// How long a changed screen waits to be confirmed, in clock ticks (100 Hz).
pub const TRIAL_TICKS: u64 = 1500;

/// A changed screen waiting for the user to say it can be read. It goes back
/// by itself: a user who sees nothing need do nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trial {
    pub screen: usize,
    /// What it showed before.
    pub before: Option<(u32, u32)>,
    until: u64,
    /// Enter keeps it: not until the Enter that asked for it is let go.
    armed: bool,
}

/// What a key does to a [`Trial`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Keep,
    Back,
    Wait,
}

impl Trial {
    pub const fn new(screen: usize, before: Option<(u32, u32)>, now: u64, enter_held: bool) -> Self {
        Self { screen, before, until: now.saturating_add(TRIAL_TICKS), armed: !enter_held }
    }

    /// Whole seconds left, rounded up; none once the time is over.
    pub const fn left(&self, now: u64) -> Option<u64> {
        if now >= self.until { None } else { Some((self.until - now).div_ceil(100)) }
    }

    /// A key, by HID usage.
    pub fn key(&mut self, usage: u16, down: bool) -> Verdict {
        const ENTER: u16 = 0x28;
        const ESCAPE: u16 = 0x29;
        match (usage, down) {
            (ENTER, true) if self.armed => Verdict::Keep,
            (ENTER, false) => {
                self.armed = true;
                Verdict::Wait
            }
            (ESCAPE, true) => Verdict::Back,
            _ => Verdict::Wait,
        }
    }
}

/// A size as `1920x1080`.
pub fn parse(text: &[u8]) -> Option<(u32, u32)> {
    let at = text.iter().position(|&b| b == b'x')?;
    let side = |digits: &[u8]| {
        let plain = (1..=5).contains(&digits.len()) && digits.iter().all(u8::is_ascii_digit) && digits[0] != b'0';
        plain.then(|| digits.iter().fold(0, |n, b| n * 10 + u32::from(b - b'0')))
    };
    Some((side(&text[..at])?, side(&text[at + 1..])?))
}

/// `size` as [`parse`] reads it.
pub fn text((width, height): (u32, u32), out: &mut [u8; 11]) -> &[u8] {
    let mut n = 0;
    for (at, side) in [width, height].into_iter().enumerate() {
        if at == 1 {
            out[n] = b'x';
            n += 1;
        }
        let mut place = 10_000;
        while place > 1 && side / place == 0 {
            place /= 10;
        }
        while place > 0 {
            out[n] = b'0' + (side / place % 10) as u8;
            n += 1;
            place /= 10;
        }
    }
    &out[..n]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// QEMU's adapter: sizes change only while it is off, and one it has no
    /// memory for is cut short.
    struct Adapter {
        regs: [u16; 11],
        /// It takes no height above this.
        tallest: u16,
        broken: bool,
        writes: usize,
    }

    impl Dispi for Adapter {
        fn read(&mut self, index: u16) -> u16 {
            self.regs[index as usize]
        }
        fn write(&mut self, index: u16, value: u16) {
            self.writes += 1;
            let off = self.regs[ENABLE as usize] & 1 == 0;
            match index {
                XRES | YRES | BPP if !off => {}
                YRES => self.regs[2] = value.min(self.tallest),
                ENABLE if self.broken => self.regs[4] = 0,
                _ => self.regs[index as usize] = value,
            }
        }
    }

    fn adapter(mib: u16) -> Adapter {
        Adapter { regs: [0xb0c5, 1024, 768, 32, 0x41, 0, 1024, 768, 0, 0, mib * 16], tallest: u16::MAX, broken: false, writes: 0 }
    }

    #[test]
    fn every_offered_size_is_set_and_read_back() {
        let mut card = adapter(256);
        assert_eq!(memory(&mut card), Some(256 << 20));
        assert_eq!(shown(&mut card), Some((1024, 768)));
        for size in MODES.into_iter().filter(|size| size.0 % 8 == 0) {
            set(&mut card, size).unwrap();
            assert_eq!(shown(&mut card), Some(size));
        }
        off(&mut card);
        assert_eq!(shown(&mut card), None);
        // All but 1366 pixels, which this adapter cannot make a row of.
        assert_eq!(fitting(256 << 20), 0x1fdf);
        assert_eq!(fitting(MOST_BYTES), 0x1fdf);
        assert!(MODES.is_sorted_by_key(|(w, h)| w * h));
        // 16 MiB, QEMU's default, holds 1440p but not 4K.
        assert_eq!(fitting(16 << 20), 0x1df);
        assert_eq!(fitting(0), 0);
    }

    #[test]
    fn a_size_that_does_not_fit_writes_nothing() {
        let mut card = adapter(16);
        for size in [(3840, 2160), (0, 480), (640, 0), (70_000, 1), (u32::MAX, u32::MAX)] {
            assert_eq!(set(&mut card, size), Err(SetError::Size));
        }
        let mut other = adapter(16);
        other.regs[0] = 0xffff;
        assert_eq!((memory(&mut other), set(&mut other, (640, 480))), (None, Err(SetError::Size)));
        assert_eq!((card.writes, other.writes), (0, 0));
    }

    #[test]
    fn a_refused_size_goes_back_to_the_one_before() {
        let mut card = adapter(64);
        card.tallest = 1000;
        assert_eq!(set(&mut card, (1920, 1080)), Err(SetError::Refused));
        assert_eq!(shown(&mut card), Some((1024, 768)));
        // One that was off stays off.
        off(&mut card);
        assert_eq!(set(&mut card, (1920, 1080)), Err(SetError::Refused));
        assert_eq!(card.regs[4], 0);
        let mut card = adapter(64);
        card.broken = true;
        assert_eq!(set(&mut card, (1920, 1080)), Err(SetError::Lost));
    }

    #[test]
    fn padded_or_shifted_pixels_are_not_a_plain_screen() {
        for (index, value) in [(BPP, 24), (VIRT_WIDTH, 2048), (X_OFFSET, 1), (Y_OFFSET, 1), (ENABLE, 1), (ENABLE, 0x40), (XRES, 0)] {
            let mut card = adapter(64);
            card.regs[index as usize] = value;
            assert_eq!(shown(&mut card), None, "{index}");
        }
    }

    #[test]
    fn stepping_goes_through_what_is_offered() {
        let mut info = Info { size: Some((2560, 1440)), offered: fitting(16 << 20), millimetres: None };
        assert_eq!(info.next(1, false), Some(Some((640, 480))));
        assert_eq!(info.next(1, true), Some(None));
        assert_eq!(info.next(-1, true), Some(Some((1920, 1080))));
        info.size = None;
        assert_eq!(info.next(1, true), Some(Some((640, 480))));
        assert_eq!(info.next(-1, true), Some(Some((2560, 1440))));
        // From a size of the firmware's own.
        info.size = Some((1440, 900));
        assert_eq!(info.next(1, false), Some(Some((1600, 900))));
        assert_eq!(info.next(-1, false), Some(Some((1280, 800))));
        assert_eq!(Info::default().next(1, true), None);
        assert!(!info.offers((3840, 2160)) && !info.offers((1440, 900)) && info.offers((640, 480)));
    }

    #[test]
    fn a_trial_is_kept_only_by_a_new_enter_and_ends_by_itself() {
        let mut trial = Trial::new(0, Some((800, 600)), 50, true);
        // The Enter that ran the command repeats, then is let go.
        assert_eq!(trial.key(0x28, true), Verdict::Wait);
        assert_eq!(trial.key(0x28, false), Verdict::Wait);
        assert_eq!(trial.key(0x04, true), Verdict::Wait);
        assert_eq!(trial.key(0x28, true), Verdict::Keep);
        assert_eq!(trial.key(0x29, true), Verdict::Back);
        assert_eq!(trial.left(50), Some(15));
        assert_eq!(trial.left(1549), Some(1));
        assert_eq!((trial.left(1550), trial.left(u64::MAX)), (None, None));
        assert_eq!(Trial::new(1, None, 0, false).key(0x28, true), Verdict::Keep);
    }

    #[test]
    fn sizes_are_written_as_they_are_read() {
        let mut out = [0; 11];
        for size in MODES.into_iter().chain([(1, 1), (99_999, 99_999), (10, 100)]) {
            assert_eq!(parse(text(size, &mut out)), Some(size));
        }
        assert_eq!(text((1920, 1080), &mut out), b"1920x1080");
        for bad in [&b""[..], b"x", b"640", b"640x", b"x480", b"0640x480", b"640x480x32", b"640X480", b"100000x1", b"-1x5", b"0x0"] {
            assert_eq!(parse(bad), None);
        }
    }
}
