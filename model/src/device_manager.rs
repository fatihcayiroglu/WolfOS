//! WolfDeviceManager's ledger (ADR-0470): which PCI functions there are now,
//! what uses each one and whether it can reach memory.
//!
//! The kernel reads configuration space bus by bus, again and again, and
//! tells what it found; the ledger says what came and what went. A function
//! counts as gone once it was missing twice in a row, so a single failed
//! read takes nothing away. Stopping and resetting are decided here and done
//! by the kernel: neither is allowed while a driver has the device.

use crate::hardware::{Found, Support};

/// Whether a function can reach memory by itself.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Dma {
    /// Bus mastering is off.
    #[default]
    Off,
    /// It is on, and no unit limits what it reaches.
    On,
    /// It is on, inside a domain of its own of the IOMMU.
    Isolated,
}

impl Dma {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "ON",
            Self::Isolated => "own domain",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    /// A driver has it.
    InUse(&'static str),
    /// WolfOS could use it and does not.
    Idle(&'static str),
    NotNeeded,
    NoDriver,
    /// The user had it switched off.
    Stopped,
}

impl State {
    pub const fn label(self) -> &'static str {
        match self {
            Self::InUse(driver) => driver,
            Self::Idle(why) => why,
            Self::NotNeeded => "none needed",
            Self::NoDriver => "no driver",
            Self::Stopped => "stopped",
        }
    }

    /// One word for a narrow list.
    pub const fn word(self) -> &'static str {
        match self {
            Self::InUse(_) => "in use",
            Self::Idle(_) => "idle",
            Self::NotNeeded => "system",
            Self::NoDriver => "none",
            Self::Stopped => "stopped",
        }
    }
}

/// Bus, device, function.
pub type At = (u8, u8, u8);

/// COMMAND register bits.
pub const IO_SPACE: u16 = 1 << 0;
pub const MEMORY_SPACE: u16 = 1 << 1;
pub const BUS_MASTER: u16 = 1 << 2;
pub const INTX_DISABLE: u16 = 1 << 10;

/// COMMAND for a function nothing may use: it answers at no address, starts
/// no transfer and raises no interrupt line.
pub const fn stopped_command(command: u16) -> u16 {
    command & !(IO_SPACE | MEMORY_SPACE | BUS_MASTER) | INTX_DISABLE
}

/// What one look at a function read.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Look {
    pub found: Found,
    pub command: u16,
    /// Function 0 says there are others.
    pub multifunction: bool,
    /// The buses behind a PCI bridge, first and last.
    pub behind: Option<(u8, u8)>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Entry {
    pub found: Found,
    command: u16,
    behind: Option<(u8, u8)>,
    driver: Option<&'static str>,
    isolated: bool,
    stopped: bool,
    missed: u8,
}

impl Entry {
    pub const fn at(&self) -> At {
        (self.found.bus, self.found.device, self.found.function)
    }

    /// The buses behind it, if it is a bridge.
    pub const fn behind(&self) -> Option<(u8, u8)> {
        self.behind
    }

    pub const fn state(&self) -> State {
        match (self.driver, self.found.support()) {
            (Some(driver), _) => State::InUse(driver),
            _ if self.stopped => State::Stopped,
            (None, Support::Used(why) | Support::Held(why)) => State::Idle(why),
            (None, Support::NotNeeded) => State::NotNeeded,
            (None, Support::None) => State::NoDriver,
        }
    }

    pub const fn dma(&self) -> Dma {
        match (self.command & BUS_MASTER != 0, self.isolated) {
            (false, _) => Dma::Off,
            (true, false) => Dma::On,
            (true, true) => Dma::Isolated,
        }
    }

    /// Bridges, memory and the like: part of the machine rather than a
    /// device of its user.
    pub const fn system(&self) -> bool {
        matches!(self.found.class, 0x05 | 0x06 | 0x08)
    }
}

/// What came or went.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Added(Found),
    /// And whether a driver still had it.
    Removed(Found, bool),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Manager<const N: usize> {
    entries: [Option<Entry>; N],
    /// Found at boot beyond that.
    unlisted: usize,
}

impl<const N: usize> Default for Manager<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Manager<N> {
    pub const fn new() -> Self {
        Self { entries: [None; N], unlisted: 0 }
    }

    /// Every function, in the order of their addresses.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().flatten()
    }

    pub fn find(&self, at: At) -> Option<&Entry> {
        self.entries().find(|entry| entry.at() == at)
    }

    fn find_mut(&mut self, at: At) -> Option<&mut Entry> {
        self.entries.iter_mut().flatten().find(|entry| entry.at() == at)
    }

    /// The first bus after `last` (or of all) that can have functions: bus
    /// 0, one with a known function, or one behind a bridge.
    pub fn next_bus(&self, last: Option<u8>) -> Option<u8> {
        let Some(last) = last else { return Some(0) };
        let next = last.checked_add(1)?;
        self.entries()
            .flat_map(|entry| {
                let behind = entry.behind.filter(|&(first, end)| first != 0 && first <= end && end >= next);
                [Some(entry.found.bus).filter(|&bus| bus >= next), behind.map(|(first, _)| first.max(next))]
            })
            .flatten()
            .min()
    }

    /// Look at one bus: `read` gives what is at a device and function now.
    pub fn look(&mut self, bus: u8, mut read: impl FnMut(u8, u8) -> Option<Look>, mut event: impl FnMut(Event)) {
        for device in 0..32 {
            let first = read(device, 0);
            let more = first.is_some_and(|look| look.multifunction);
            for function in 0..8 {
                let look = match function {
                    0 => first,
                    _ if more => read(device, function),
                    _ => None,
                };
                self.take((bus, device, function), look, &mut event);
            }
        }
    }

    fn take(&mut self, at: At, look: Option<Look>, event: &mut impl FnMut(Event)) {
        let known = self.find_mut(at);
        let Some(look) = look else {
            let Some(entry) = known else { return };
            entry.missed += 1;
            if entry.missed >= 2 {
                let (found, used) = (entry.found, entry.driver.is_some());
                self.forget(at);
                event(Event::Removed(found, used));
            }
            return;
        };
        if let Some(entry) = known {
            if entry.found == look.found {
                (entry.missed, entry.command, entry.behind) = (0, look.command, look.behind);
                // Something switched it on again.
                entry.stopped &= look.command & (IO_SPACE | MEMORY_SPACE | BUS_MASTER) == 0;
                return;
            }
            // Another card in the same place.
            let (found, used) = (entry.found, entry.driver.is_some());
            self.forget(at);
            event(Event::Removed(found, used));
        }
        if self.insert(look) {
            event(Event::Added(look.found));
        }
    }

    /// Keep a function; false if there is no room for it.
    pub fn insert(&mut self, look: Look) -> bool {
        let entry = Entry { found: look.found, command: look.command, behind: look.behind, ..Entry::default() };
        let count = self.entries().count();
        if count == N || self.find(entry.at()).is_some() {
            return false;
        }
        let place = self.entries().position(|other| other.at() > entry.at()).unwrap_or(count);
        self.entries.copy_within(place..count, place + 1);
        self.entries[place] = Some(entry);
        true
    }

    /// A function found at boot, counted even where there is no room.
    pub fn discovered(&mut self, look: Look) {
        self.unlisted += usize::from(!self.insert(look));
    }

    /// Every function counted, listed or not.
    pub fn total(&self) -> usize {
        self.entries().count() + self.unlisted
    }

    fn forget(&mut self, at: At) {
        let place = self.entries().position(|entry| entry.at() == at);
        if let Some(place) = place {
            self.entries.copy_within(place + 1.., place);
            self.entries[N - 1] = None;
        }
    }

    /// A driver took the device; `isolated`: in a domain of its own.
    pub fn claim(&mut self, at: At, driver: &'static str, isolated: bool) {
        if let Some(entry) = self.find_mut(at) {
            (entry.driver, entry.isolated, entry.stopped) = (Some(driver), isolated, false);
        }
    }

    pub fn release(&mut self, at: At) {
        if let Some(entry) = self.find_mut(at) {
            (entry.driver, entry.isolated) = (None, false);
        }
    }

    /// Whether a driver has anything on these buses.
    pub fn owned_below(&self, first: u8, last: u8) -> bool {
        self.entries().any(|entry| entry.driver.is_some() && (first..=last).contains(&entry.found.bus))
    }

    /// Whether the user may have this device switched off or reset.
    pub fn may_stop(&self, at: At) -> Result<(), &'static str> {
        let entry = self.find(at).ok_or("no such device")?;
        match entry.found.class {
            _ if entry.driver.is_some() => Err("a driver uses it"),
            0x03 => Err("it may show this screen"),
            // Its registers may belong to the firmware, which plays a PS/2
            // keyboard for a USB one.
            0x0c if entry.found.subclass == 0x03 => Err("the keyboard may depend on it"),
            _ if entry.system() => Err("other devices depend on it"),
            // In compatibility mode it answers at fixed ports.
            0x01 if entry.found.subclass == 0x01 => Err("it may have the disk"),
            _ => Ok(()),
        }
    }

    /// The kernel switched it off, and `command` reads back like that.
    pub fn stopped(&mut self, at: At, command: u16) -> Result<(), &'static str> {
        self.may_stop(at)?;
        if command & (IO_SPACE | MEMORY_SPACE | BUS_MASTER) != 0 {
            return Err("it stayed on");
        }
        let entry = self.find_mut(at).ok_or("no such device")?;
        (entry.command, entry.stopped) = (command, true);
        Ok(())
    }

    /// Functions that reach memory with neither a driver nor a domain, but
    /// for what is part of the machine. The firmware left them like that.
    pub fn loose(&self) -> usize {
        self.entries().filter(|entry| !entry.system() && entry.driver.is_none() && entry.dma() == Dma::On).count()
    }
}

/// `BB:DD.F` in hexadecimal.
pub fn parse_at(text: &[u8]) -> Option<At> {
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let [a, b, b':', c, d, b'.', e] = *text else { return None };
    let at = (digit(a)? << 4 | digit(b)?, digit(c)? << 4 | digit(d)?, digit(e)?);
    (at.1 < 32 && at.2 < 8).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::vec::Vec;

    fn look(at: At, class: (u8, u8, u8)) -> Look {
        let (bus, device, function) = at;
        let found = Found { bus, device, function, vendor_id: 0x8086, device_id: 1, class: class.0, subclass: class.1, interface: class.2 };
        Look { found, ..Look::default() }
    }

    const NVME: (u8, u8, u8) = (1, 8, 2);
    const NET: (u8, u8, u8) = (2, 0, 0);

    fn round<const N: usize>(manager: &mut Manager<N>, machine: &BTreeMap<At, Look>) -> Vec<Event> {
        let (mut events, mut bus) = (Vec::new(), None);
        while let Some(now) = manager.next_bus(bus) {
            manager.look(now, |device, function| machine.get(&(now, device, function)).copied(), |event| events.push(event));
            bus = Some(now);
        }
        events
    }

    fn machine(looks: &[Look]) -> BTreeMap<At, Look> {
        looks.iter().map(|look| ((look.found.bus, look.found.device, look.found.function), *look)).collect()
    }

    #[test]
    fn a_card_behind_a_port_comes_and_goes() {
        let mut manager = Manager::<8>::new();
        let mut now = machine(&[look((0, 0, 0), (6, 0, 0)), Look { behind: Some((3, 4)), ..look((0, 2, 0), (6, 4, 0)) }]);
        assert_eq!(round(&mut manager, &now).len(), 2);
        assert!(round(&mut manager, &now).is_empty());
        let card = look((4, 0, 0), NVME);
        now.insert((4, 0, 0), card);
        assert_eq!(round(&mut manager, &now), [Event::Added(card.found)]);
        // Missing once is not gone.
        now.remove(&(4, 0, 0));
        assert!(round(&mut manager, &now).is_empty());
        now.insert((4, 0, 0), card);
        assert!(round(&mut manager, &now).is_empty());
        manager.claim((4, 0, 0), "NVMe", true);
        now.remove(&(4, 0, 0));
        assert!(round(&mut manager, &now).is_empty());
        assert_eq!(round(&mut manager, &now), [Event::Removed(card.found, true)]);
        assert!(round(&mut manager, &now).is_empty() && manager.find((4, 0, 0)).is_none());
    }

    #[test]
    fn another_card_in_the_same_place_is_another_device() {
        let mut manager = Manager::<4>::new();
        let old = look((0, 3, 0), NET);
        round(&mut manager, &machine(&[old]));
        manager.claim((0, 3, 0), "net", false);
        let new = look((0, 3, 0), NVME);
        assert_eq!(round(&mut manager, &machine(&[new])), [Event::Removed(old.found, true), Event::Added(new.found)]);
        assert_eq!(manager.find((0, 3, 0)).unwrap().state(), State::Idle("NVMe, held"));
    }

    #[test]
    fn other_functions_are_looked_at_only_where_there_are_some() {
        let mut manager = Manager::<8>::new();
        let first = look((0, 5, 0), NET);
        let second = look((0, 5, 1), NET);
        assert_eq!(round(&mut manager, &machine(&[first, second])).len(), 1);
        assert_eq!(round(&mut manager, &machine(&[Look { multifunction: true, ..first }, second])), [Event::Added(second.found)]);
        // Without the first, the rest is gone as well.
        let empty = machine(&[]);
        round(&mut manager, &empty);
        assert_eq!(round(&mut manager, &empty).len(), 2);
    }

    #[test]
    fn a_full_ledger_stays_as_it_is_and_in_order() {
        let mut manager = Manager::<3>::new();
        for device in [9, 1, 5] {
            assert!(manager.insert(look((0, device, 0), NET)));
        }
        assert!(!manager.insert(look((0, 2, 0), NET)));
        manager.discovered(look((0, 3, 0), NET));
        assert_eq!((manager.total(), manager.entries().count()), (4, 3));
        let order = |m: &Manager<3>| m.entries().map(|e| e.at().1).collect::<Vec<_>>();
        assert_eq!(order(&manager), [1, 5, 9]);
        let four = machine(&[1, 2, 5, 9].map(|device| look((0, device, 0), NET)));
        assert!(round(&mut manager, &four).is_empty());
        manager.forget((0, 5, 0));
        assert_eq!((order(&manager), round(&mut manager, &four).len(), order(&manager)), (std::vec![1, 9], 1, std::vec![1, 2, 9]));
    }

    #[test]
    fn buses_end_and_a_bridge_that_leads_nowhere_is_no_trap() {
        let mut manager = Manager::<8>::new();
        for (device, behind) in [(1, (0, 0)), (2, (9, 3)), (3, (255, 255)), (4, (2, 3))] {
            manager.insert(Look { behind: Some(behind), ..look((0, device, 0), (6, 4, 0)) });
        }
        let mut buses = std::vec![0];
        while let Some(bus) = manager.next_bus(buses.last().copied()) {
            buses.push(bus);
        }
        assert_eq!(buses, [0, 2, 3, 255]);
    }

    #[test]
    fn who_has_it_and_what_it_reaches() {
        let mut manager = Manager::<8>::new();
        let master = |look: Look| Look { command: BUS_MASTER | MEMORY_SPACE, ..look };
        round(&mut manager, &machine(&[master(look((0, 0, 0), (6, 0, 0))), master(look((0, 1, 0), NVME)), look((0, 2, 0), NET), look((0, 3, 0), (0xff, 0, 0))]));
        let of = |m: &Manager<8>, device| { let e = m.find((0, device, 0)).unwrap(); (e.state(), e.dma()) };
        assert_eq!(of(&manager, 1), (State::Idle("NVMe, held"), Dma::On));
        assert_eq!((of(&manager, 2), of(&manager, 3)), ((State::NoDriver, Dma::Off), (State::NoDriver, Dma::Off)));
        assert_eq!((of(&manager, 0).0, manager.loose()), (State::NotNeeded, 1));
        manager.claim((0, 1, 0), "NVMe", true);
        assert_eq!((of(&manager, 1), manager.loose()), ((State::InUse("NVMe"), Dma::Isolated), 0));
        manager.release((0, 1, 0));
        assert_eq!((of(&manager, 1), manager.loose()), ((State::Idle("NVMe, held"), Dma::On), 1));
        manager.claim((7, 7, 7), "nothing", true);
        manager.claim((0, 2, 0), "net", false);
        assert!(manager.owned_below(0, 0) && !manager.owned_below(1, 255));
    }

    #[test]
    fn only_what_nothing_needs_is_stopped() {
        let mut manager = Manager::<8>::new();
        let nvme = Look { command: 0x0007, ..look((0, 1, 0), NVME) };
        let kinds = [nvme, look((0, 2, 0), (3, 0, 0)), look((0, 3, 0), (6, 4, 0)), look((0, 4, 0), (0x0c, 3, 0x30)), look((0, 5, 0), (1, 1, 0x80)), look((0, 6, 0), NET)];
        round(&mut manager, &machine(&kinds));
        for (device, allowed) in [(1, true), (2, false), (3, false), (4, false), (5, false), (6, true), (7, false)] {
            assert_eq!(manager.may_stop((0, device, 0)).is_ok(), allowed, "{device}");
        }
        manager.claim((0, 1, 0), "NVMe", true);
        assert_eq!(manager.may_stop((0, 1, 0)), Err("a driver uses it"));
        manager.release((0, 1, 0));
        assert_eq!(manager.stopped((0, 1, 0), 0x0402), Err("it stayed on"));
        assert_eq!(manager.stopped((0, 1, 0), stopped_command(0x0147)), Ok(()));
        assert_eq!((stopped_command(0x0147), manager.find((0, 1, 0)).unwrap().state(), manager.loose()), (0x0540, State::Stopped, 0));
        // It stays so until something switches it on again.
        let off = Look { command: 0x0540, ..nvme };
        round(&mut manager, &machine(&[off]));
        assert_eq!(manager.find((0, 1, 0)).unwrap().state(), State::Stopped);
        round(&mut manager, &machine(&[nvme]));
        assert_eq!(manager.find((0, 1, 0)).unwrap().state(), State::Idle("NVMe, held"));
    }

    #[test]
    fn addresses_are_read_as_they_are_shown() {
        assert_eq!((parse_at(b"00:1f.2"), parse_at(b"Ff:00.0")), (Some((0, 0x1f, 2)), Some((255, 0, 0))));
        for bad in [&b"0:1f.2"[..], b"00:20.0", b"00:00.8", b"00-00.0", b"00:0g.0", b"00:00.0 ", b""] {
            assert_eq!(parse_at(bad), None);
        }
    }
}
