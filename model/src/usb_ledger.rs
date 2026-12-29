//! WolfDeviceManager's USB side (ADR-0479): what is plugged in where, what it
//! calls itself, and whether it is used; kept by whoever drives the
//! controller. And `Log`: what went wrong with devices of any kind.

use core::fmt;

/// Where a USB device is: a root port and the ports of the hubs behind it,
/// four bits each, nearest first (the route string of xHCI 8.9).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Port {
    pub root: u8,
    pub route: u32,
}

impl Port {
    /// `10.2`: port 2 of the hub in root port 10. A root port alone needs
    /// its word before it, `usb10`, for a number alone is a page.
    pub fn parse(text: &[u8]) -> Option<Self> {
        let mut parts = text.strip_prefix(b"usb")?.split(|&b| b == b'.').map(|part| {
            let text = core::str::from_utf8(part).ok().filter(|text| !text.starts_with('+'))?;
            text.parse::<u8>().ok().filter(|&port| port != 0)
        });
        let root = parts.next()??;
        let mut port = Self { root, route: 0 };
        for (tier, part) in parts.enumerate() {
            let part = part.filter(|&part| part < 16 && tier < 5)?;
            port.route |= u32::from(part) << (4 * tier);
        }
        Some(port)
    }

    /// Whether this is behind the hub at `hub`.
    pub fn behind(self, hub: Self) -> bool {
        let deep = (32 - hub.route.leading_zeros()).div_ceil(4);
        self.root == hub.root && self.route != hub.route && deep < 8 && self.route & ((1 << (4 * deep)) - 1) == hub.route
    }
}

impl fmt::Display for Port {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "usb{}", self.root)?;
        let mut route = self.route;
        while route != 0 {
            write!(f, ".{}", route & 0xf)?;
            route >>= 4;
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum State {
    #[default]
    InUse,
    NoDriver,
    /// It failed too often and is left alone.
    Failed(&'static str),
    /// The user had it let go.
    LetGo,
}

impl State {
    pub const fn label(self) -> &'static str {
        match self {
            Self::InUse => "in use",
            Self::NoDriver => "no driver",
            Self::Failed(why) => why,
            Self::LetGo => "let go, can be pulled out",
        }
    }

    /// One word for a narrow list.
    pub const fn word(self) -> &'static str {
        match self {
            Self::InUse => "in use",
            Self::NoDriver => "none",
            Self::Failed(_) => "failed",
            Self::LetGo => "let go",
        }
    }
}

/// What a device calls itself, as far as it is letters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Name {
    bytes: [u8; 28],
    len: u8,
}

impl Name {
    /// From a string descriptor: its length, its type 3, then UTF-16.
    pub fn from_descriptor(descriptor: &[u8]) -> Self {
        let mut name = Self::default();
        let [length, 3, ..] = *descriptor else { return name };
        let text = &descriptor[2..usize::from(length).clamp(2, descriptor.len())];
        let units = text.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        let mut gap = false;
        for c in char::decode_utf16(units) {
            let c = c.unwrap_or(' ');
            // Control characters could move a terminal's cursor.
            if c.is_control() || c.is_whitespace() || !c.is_alphanumeric() && !c.is_ascii_graphic() {
                gap = name.len > 0;
                continue;
            }
            let (mut space, at) = ([0; 5], name.len.into());
            let mut len = 0;
            if gap {
                (space[0], len) = (b' ', 1);
            }
            len += c.encode_utf8(&mut space[len..]).len();
            let Some(room) = name.bytes.get_mut(at..at + len) else { break };
            room.copy_from_slice(&space[..len]);
            name.len += len as u8;
            gap = false;
        }
        name
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len.into()]).unwrap_or("")
    }
}

/// What a class of interface is for its user, where WolfOS has no driver.
pub const fn class_name(class: u8) -> &'static str {
    match class {
        0x01 => "sound",
        0x02 | 0x0a => "modem or network",
        0x03 => "input",
        0x06 => "still camera",
        0x07 => "printer",
        0x08 => "disk",
        0x09 => "hub",
        0x0b => "smart card reader",
        0x0e => "camera",
        0xe0 => "wireless",
        _ => "device",
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Entry {
    pub port: Port,
    pub ids: Option<(u16, u16)>,
    pub kind: &'static str,
    pub name: Name,
    pub state: State,
}

/// What is plugged in, in the order it came.
#[derive(Clone, Copy, Debug)]
pub struct Ledger<const N: usize> {
    entries: [Option<Entry>; N],
}

impl<const N: usize> Default for Ledger<N> {
    fn default() -> Self {
        Self::NEW
    }
}

impl<const N: usize> Ledger<N> {
    pub const NEW: Self = Self { entries: [None; N] };

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().flatten()
    }

    pub fn find(&self, port: Port) -> Option<&Entry> {
        self.entries().find(|entry| entry.port == port)
    }

    /// What is in a port now; it takes the place of what was there.
    pub fn put(&mut self, entry: Entry) {
        let same = self.entries.iter().position(|old| old.is_some_and(|old| old.port == entry.port));
        if let Some(at) = same.or_else(|| self.entries.iter().position(Option::is_none)) {
            self.entries[at] = Some(entry);
        }
    }

    /// Pulled out, and with a hub what is behind it.
    pub fn gone(&mut self, port: Port) {
        self.keep(|entry| entry.port != port && !entry.port.behind(port));
    }

    /// What is behind a hub that is still there.
    pub fn behind_gone(&mut self, hub: Port) {
        self.keep(|entry| !entry.port.behind(hub));
    }

    /// The controller lost them all.
    pub fn clear(&mut self) {
        *self = Self::NEW;
    }

    /// In order and without gaps, so that new ones come last.
    fn keep(&mut self, wanted: impl Fn(&Entry) -> bool) {
        let mut kept = Self::NEW;
        for (free, entry) in kept.entries.iter_mut().zip(self.entries.iter().flatten().filter(|entry| wanted(entry))) {
            *free = Some(*entry);
        }
        *self = kept;
    }
}

/// What the user is told, in order; the oldest goes when nobody listens.
#[derive(Clone, Copy, Debug)]
pub struct News {
    /// What it is about, and whether it came.
    items: [Option<(Entry, bool)>; 4],
}

impl News {
    pub const NEW: Self = Self { items: [None; 4] };

    pub fn push(&mut self, entry: Entry, came: bool) {
        if self.items[3].is_some() {
            self.items.rotate_left(1);
            self.items[3] = None;
        }
        if let Some(free) = self.items.iter_mut().find(|item| item.is_none()) {
            *free = Some((entry, came));
        }
    }

    pub fn pop(&mut self) -> Option<(Entry, bool)> {
        let first = self.items[0].take();
        self.items.rotate_left(1);
        first
    }
}

/// What a line of the log is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum What {
    Usb(Port),
    UsbController,
    Disk,
    /// A device of the board, by its driver's name.
    Driver(&'static str),
}

impl fmt::Display for What {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Usb(port) => port.fmt(f),
            Self::UsbController => f.write_str("USB controller"),
            Self::Disk => f.write_str("disk"),
            Self::Driver(name) => f.write_str(name),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Trouble {
    /// Seconds since the start, of the last time.
    pub second: u32,
    pub what: What,
    pub why: &'static str,
    /// How often in a row.
    pub times: u32,
}

/// The last `N` kinds of trouble, the oldest first.
#[derive(Clone, Copy, Debug)]
pub struct Log<const N: usize> {
    lines: [Option<Trouble>; N],
}

impl<const N: usize> Log<N> {
    pub const NEW: Self = Self { lines: [None; N] };

    pub fn lines(&self) -> impl DoubleEndedIterator<Item = &Trouble> {
        self.lines.iter().flatten()
    }

    pub fn note(&mut self, second: u32, what: What, why: &'static str) {
        let count = self.lines().count();
        if let Some(Some(last)) = count.checked_sub(1).map(|last| &mut self.lines[last])
            && (last.what, last.why) == (what, why)
        {
            last.times = last.times.saturating_add(1);
            last.second = second;
            return;
        }
        if count == N {
            self.lines.rotate_left(1);
        }
        if let Some(free) = self.lines.get_mut(count.min(N.saturating_sub(1))) {
            *free = Some(Trouble { second, what, why, times: 1 });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{format, string::ToString, vec, vec::Vec};

    fn port(text: &str) -> Port {
        Port::parse(text.as_bytes()).unwrap()
    }

    #[test]
    fn a_port_is_written_and_read_the_same_way() {
        for text in ["usb1", "usb10", "usb10.2", "usb255.15.1.4.2.7"] {
            assert_eq!(port(text).to_string(), text);
        }
        for bad in ["", "10", "10.2", "usb", "usb0", "usb1.", "usb1.0", "usb1.16", "usb1.1.1.1.1.1.1", "usb+1", "usb256", "usb1.2x", "usb 1"] {
            assert_eq!(Port::parse(bad.as_bytes()), None, "{bad}");
        }
    }

    #[test]
    fn what_is_behind_a_hub_goes_with_it() {
        let mut ledger = Ledger::<6>::NEW;
        for text in ["usb1", "usb1.2", "usb1.2.3", "usb1.12", "usb2.2"] {
            ledger.put(Entry { port: port(text), ..Entry::default() });
        }
        assert!(port("usb1.2.3").behind(port("usb1")) && port("usb1.2.3").behind(port("usb1.2")));
        assert!(!port("usb1.12").behind(port("usb1.2")) && !port("usb1").behind(port("usb1")) && !port("usb1").behind(port("usb1.2")));
        ledger.gone(port("usb1.2"));
        let left = |ledger: &Ledger<6>| ledger.entries().map(|entry| entry.port.to_string()).collect::<Vec<_>>();
        assert_eq!(left(&ledger), ["usb1", "usb1.12", "usb2.2"]);
        ledger.gone(port("usb1"));
        assert_eq!(left(&ledger), ["usb2.2"]);
        // One in the same port takes its place; a full ledger stays.
        ledger.put(Entry { port: port("usb2.2"), state: State::NoDriver, ..Entry::default() });
        assert_eq!((ledger.entries().count(), ledger.find(port("usb2.2")).unwrap().state), (1, State::NoDriver));
        for n in 3..20 {
            ledger.put(Entry { port: Port { root: n, route: 0 }, ..Entry::default() });
        }
        assert_eq!(ledger.entries().count(), 6);
        ledger.clear();
        assert_eq!(ledger.entries().count(), 0);
    }

    fn descriptor(text: &str) -> Vec<u8> {
        let units: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut all = vec![units.len() as u8 + 2, 3];
        all.extend(units);
        all
    }

    #[test]
    fn a_name_is_letters_only_and_as_long_as_there_is_room() {
        let name = |bytes: &[u8]| Name::from_descriptor(bytes).as_str().to_string();
        assert_eq!(name(&descriptor("QEMU USB Keyboard")), "QEMU USB Keyboard");
        assert_eq!(name(&descriptor("  Kl\u{fc}ç\u{1b}[2J\r\n x\0")), "Kl\u{fc}ç [2J x");
        assert_eq!(name(&descriptor(&"ş".repeat(40))), "ş".repeat(14));
        assert_eq!(name(&descriptor("a name that is far too long for a line")), "a name that is far too long");
        // Longer than what came, a lone surrogate, another type, nothing.
        assert_eq!(name(&[40, 3, b'a', 0, b'b']), "a");
        assert_eq!(name(&[6, 3, 0, 0xd8, b'b', 0]), "b");
        for bad in [&[4, 2, b'a', 0][..], &[2, 3], &[0, 3, b'a', 0], &[3], &[]] {
            assert_eq!(name(bad), "");
        }
    }

    #[test]
    fn news_come_in_order_and_the_oldest_is_dropped() {
        let mut news = News::NEW;
        assert_eq!(news.pop(), None);
        for root in 1..=6 {
            news.push(Entry { port: Port { root, route: 0 }, ..Entry::default() }, root % 2 == 0);
        }
        let heard: Vec<_> = core::iter::from_fn(|| news.pop()).map(|(entry, came)| (entry.port.root, came)).collect();
        assert_eq!(heard, [(3, false), (4, true), (5, false), (6, true)]);
        news.push(Entry::default(), true);
        assert_eq!((news.pop().is_some(), news.pop()), (true, None));
    }

    #[test]
    fn the_log_keeps_the_last_and_counts_what_repeats() {
        let mut log = Log::<3>::NEW;
        log.note(1, What::Disk, "a");
        log.note(2, What::Usb(port("usb3")), "b");
        log.note(5, What::Usb(port("usb3")), "b");
        log.note(6, What::Driver("nvme"), "c");
        log.note(7, What::UsbController, "d");
        let lines: Vec<_> = log.lines().map(|line| format!("{} {} {} {}", line.second, line.what, line.why, line.times)).collect();
        assert_eq!(lines, ["5 usb3 b 2", "6 nvme c 1", "7 USB controller d 1"]);
    }
}
