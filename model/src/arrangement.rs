//! How windows stood when the desktop was left, as lines of a file
//! (ADR-0498): what is open, on which screen and desktop, how large, and
//! which part of the screen it fills. The lines go from the lowest window to
//! the topmost.

use crate::snap::Zone;

/// The windows that can be opened again as they were, by their names here.
pub const WINDOWS: [&str; 5] = ["terminal", "monitor", "settings", "files", "editor"];
const ZONES: [&str; Zone::ALL.len()] = ["whole", "left", "right", "topleft", "topright", "bottomleft", "bottomright"];
/// The most bytes one line takes, without the file at its end.
pub const LINE: usize = 80;
/// Nothing is farther from a screen's corner, or larger.
const FAR: i32 = 16_384;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stood {
    /// Its place in `WINDOWS`.
    pub window: usize,
    pub screen: u8,
    /// The desktop it was on.
    pub space: u8,
    pub minimised: bool,
    pub zone: Option<Zone>,
    /// From the corner of what windows can fill on its screen, in units.
    pub at: (i32, i32),
    /// Columns and rows, 0 for a window of one size.
    pub size: (u32, u32),
}

/// A number's digits, with a sign if it is less than nothing.
fn number(value: i32, out: &mut impl FnMut(&[u8])) {
    if value < 0 {
        out(b"-");
    }
    let mut rest = value.unsigned_abs();
    let (mut digits, mut at) = ([0u8; 10], 10);
    loop {
        at -= 1;
        digits[at] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    out(&digits[at..]);
}

impl Stood {
    /// Its line, with the `file` that was open in it.
    pub fn store(&self, file: &str, out: &mut impl FnMut(&[u8])) {
        out(b"window=");
        out(WINDOWS[self.window].as_bytes());
        for value in [self.screen.into(), self.space.into(), self.at.0, self.at.1, self.size.0 as i32, self.size.1 as i32] {
            out(b" ");
            number(value, out);
        }
        out(if self.minimised { b" minimised " } else { b" open " });
        out(self.zone.map_or("free", |zone| ZONES[zone as usize]).as_bytes());
        if !file.is_empty() {
            out(b" ");
            out(file.as_bytes());
        }
        out(b"\n");
    }

    /// What a line says, and the file in it. None if it is not such a line,
    /// or says anything no window does.
    pub fn load(line: &[u8]) -> Option<(Self, &str)> {
        let line = core::str::from_utf8(line).ok()?.strip_prefix("window=")?;
        let mut parts = line.splitn(10, ' ');
        let name = parts.next()?;
        let window = WINDOWS.iter().position(|&own| own == name)?;
        let mut value = |least: i32, most: i32| parts.next()?.parse().ok().filter(|value| (least..=most).contains(value));
        let (screen, space) = (value(0, 255)?, value(0, 255)?);
        let at = (value(-FAR, FAR)?, value(-FAR, FAR)?);
        let size = (value(0, FAR)?, value(0, FAR)?);
        let minimised = match parts.next()? {
            "open" => false,
            "minimised" => true,
            _ => return None,
        };
        let zone = match parts.next()? {
            "free" => None,
            zone => Some(Zone::ALL[ZONES.iter().position(|&own| own == zone)?]),
        };
        let stood = Self { window, screen: screen as u8, space: space as u8, minimised, zone, at, size: (size.0 as u32, size.1 as u32) };
        Some((stood, parts.next().unwrap_or("")))
    }
}

/// When windows that go on being moved are written: once they have stood
/// still for a while and differ from what is on the disk.
#[derive(Clone, Copy, Debug, Default)]
pub struct Watch {
    /// What is on the disk, and what was seen last and since when.
    kept: u64,
    seen: (u64, u64),
    /// When it is looked again.
    next: u64,
}

impl Watch {
    pub const NEW: Self = Self { kept: 0, seen: (0, 0), next: 0 };
    /// Ticks they have to stand still.
    pub const STILL: u64 = 300;

    /// Whether it is time to look, about once a second.
    pub fn due(&mut self, now: u64) -> bool {
        let due = now >= self.next;
        if due {
            self.next = now + 100;
        }
        due
    }

    /// How the windows stand now, as a number, at tick `now`: whether to
    /// write it. That is asked for once.
    pub fn look(&mut self, state: u64, now: u64) -> bool {
        if self.seen.0 != state {
            self.seen = (state, now);
        }
        let due = state != self.kept && now.saturating_sub(self.seen.1) >= Self::STILL;
        if due {
            self.kept = state;
        }
        due
    }
}

/// A number for a text that differs for texts that do, but for one in 2^64.
pub fn mark(text: &[u8]) -> u64 {
    text.iter().fold(0xcbf2_9ce4_8422_2325, |sum, &b| (sum ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(stood: &Stood, file: &str) -> Vec<u8> {
        let mut out = vec![];
        stood.store(file, &mut |part| out.extend_from_slice(part));
        out
    }

    #[test]
    fn every_window_is_read_as_it_was_written() {
        let mut longest = 0;
        for window in 0..WINDOWS.len() {
            for zone in Zone::ALL.map(Some).into_iter().chain([None]) {
                for (at, size, minimised) in [((-FAR, -FAR), (16_384, 16_384), true), ((0, 7), (0, 0), false), ((120, -3), (80, 25), false)] {
                    let stood = Stood { window, screen: 255, space: 255, minimised, zone, at, size };
                    for file in ["", "notes/my text ü.txt"] {
                        let line = text(&stood, file);
                        assert_eq!(Stood::load(line.strip_suffix(b"\n").unwrap()), Some((stood, file)));
                        longest = longest.max(line.len() - file.len());
                    }
                }
            }
        }
        assert!(longest <= LINE, "{longest}");
        assert_eq!(text(&Stood { window: 3, screen: 1, space: 2, minimised: false, zone: Some(Zone::Left), at: (0, -5), size: (90, 30) }, ""), b"window=files 1 2 0 -5 90 30 open left\n");
    }

    #[test]
    fn a_line_that_says_anything_else_is_nothing() {
        for bad in ["", "window=", "window=shell 0 0 0 0 0 0 open free", "window=files 0 0 0 0 0 0 open", "window=files 0 0 0 0 0 open free", "window=files 0 0 0 0 0 0 shut free",
            "window=files 0 0 0 0 0 0 open middle", "window=files 256 0 0 0 0 0 open free", "window=files 0 -1 0 0 0 0 open free", "window=files 0 0 99999999999 0 0 0 open free",
            "window=files 0 0 0 16385 0 0 open free", "window=files 0 0 0 0 -4 0 open free", "desktop=files 0 0 0 0 0 0 open free"] {
            assert_eq!(Stood::load(bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(Stood::load(b"window=files 0 0 0 0 0 0 open free \xff"), None);
    }

    #[test]
    fn they_are_written_once_when_they_stand_still() {
        let mut watch = Watch::NEW;
        // Moved all the time nothing is written.
        assert!((1..50).all(|n| !watch.look(n, n * 100)));
        assert!(!watch.look(50, 5000) && !watch.look(50, 5299));
        assert!(watch.look(50, 5300) && !watch.look(50, 9000));
        // Moved and put back there is nothing new.
        assert!(!watch.look(51, 9100) && !watch.look(50, 9200) && !watch.look(50, 9999));
        assert!(watch.due(9999) && !watch.due(10_098) && watch.due(10_099));
        assert_ne!(mark(b"window=files 0"), mark(b"window=files 1"));
    }
}
