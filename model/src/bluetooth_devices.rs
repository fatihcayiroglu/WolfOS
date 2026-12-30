//! The Bluetooth keyboards and mice of the desktop: which are known, which
//! are there, and what is to be done next with each.
//!
//! Pure logic over `bluetooth::Host`. The user has it look for devices and
//! picks one to pair; it is asked what it is, paired, and its input opened.
//! One that is known is waited for quietly, and taken back over a link
//! encrypted with the key of its pairing whenever it calls. Whatever a
//! device does not do in time ends its link, never the others'.
//!
//! Keys are held here in memory, and nothing prints them. Which of them may be
//! kept over a restart, `kept` says; `bond_seal` seals those.

use crate::bluetooth::{Address, Error, Found, Host, LINKS, Name, News, Packet, SERVICE_HID};
use crate::pairing::{Bond, Cipher, resolves};

/// Devices remembered.
pub const KNOWN: usize = 8;

/// Milliseconds: for a user's look around, for a device to answer a call,
/// for each step after that, and for a passkey to be typed.
const LOOK: u64 = 8_000;
const CALL: u64 = 10_000;
const STEP: u64 = 5_000;
const TYPE: u64 = 60_000;
/// Before a device that failed is called again, or one that forgot us.
const AGAIN: u64 = 1_000;
const LONG: u64 = 30_000;

/// A device that was paired.
#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub name: Name,
    /// Its lasting address where it told one, else the one it was paired at.
    pub address: Address,
    pub bond: Bond,
    /// The address it knows this computer by.
    pub ours: [u8; 6],
    /// Paired by who is here now, whose file may have it.
    mine: bool,
    /// Not to be called before.
    rest: u64,
}

impl Known {
    /// One that was kept.
    pub const fn kept(name: Name, address: Address, bond: Bond, ours: [u8; 6]) -> Self {
        Self { name, address, bond, ours, mine: true, rest: 0 }
    }
}

/// What the caller is to do, or to tell the user.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Happening {
    /// The look around is over.
    Looked,
    /// To be typed on the device that is being paired.
    Passkey(u32, Name),
    /// This link's `map` is to be judged: call `accept` or `refuse`.
    Opened(usize),
    /// This link's `report` is one more of its reports.
    Report(usize),
    /// This link is gone, with what was held down on it.
    Gone(usize),
    /// A device the user picked cannot be used.
    Failed(Name, &'static str),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Next {
    Nothing,
    Discover,
    Pair,
    Encrypt,
    Open,
}

/// One of the host's links.
#[derive(Clone, Copy)]
struct Link {
    used: bool,
    name: Name,
    /// Which of the known devices it is, once it is one.
    known: Option<usize>,
    /// The user picked it just now.
    new: bool,
    next: Next,
    /// Its input is in use; until then `until` ends it.
    open: bool,
    until: u64,
}

impl Link {
    const FREE: Self = Self { used: false, name: Name::EMPTY, known: None, new: false, next: Next::Nothing, open: false, until: 0 };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Scan {
    Off,
    Looking,
    Watching,
}

pub struct Devices {
    pub host: Host,
    known: [Option<Known>; KNOWN],
    /// What is to be kept is not what it was.
    changed: bool,
    /// The address devices paired from now on know us by.
    lasting: [u8; 6],
    links: [Link; LINKS],
    scan: Scan,
    /// When the look around that the user wants ends.
    look: Option<u64>,
    /// The device to call next, and which of the known ones it is.
    call: Option<(Address, Name, Option<usize>)>,
    now: u64,
    ready: bool,
}

impl Devices {
    pub const OFF: Self = Self {
        host: Host::OFF, known: [None; KNOWN], changed: false, lasting: [0; 6], links: [Link::FREE; LINKS], scan: Scan::Off, look: None, call: None,
        now: 0, ready: false,
    };

    /// A controller was plugged in. `passing` and `lasting` are random; the
    /// second one is what paired devices know us by, so it must stay the
    /// same for as long as they are known.
    pub fn begin(&mut self, passing: [u8; 6], lasting: [u8; 6]) {
        self.host = Host::OFF;
        self.host.begin(passing);
        self.lasting = lasting;
        self.lasting[5] |= 0xc0;
        self.end();
    }

    /// It was pulled out. The links are gone; who is known stays.
    pub fn end(&mut self) {
        (self.links, self.scan, self.look, self.call, self.ready) = ([Link::FREE; LINKS], Scan::Off, None, None, false);
        self.known.iter_mut().flatten().for_each(|known| known.rest = 0);
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    pub fn is_looking(&self) -> bool {
        self.look.is_some()
    }

    pub fn found(&self) -> &[Found] {
        self.host.found()
    }

    /// The devices that were paired, each with whether it is in use now.
    pub fn known(&self) -> impl Iterator<Item = (usize, &Known, bool)> {
        self.known.iter().enumerate().filter_map(|(at, known)| {
            let known = known.as_ref()?;
            Some((at, known, (0..LINKS).any(|link| self.links[link].open && self.links[link].known == Some(at))))
        })
    }

    /// The devices of who is here now, to be kept: none whose pairing is not
    /// over.
    pub fn kept(&self) -> impl Iterator<Item = &Known> {
        self.known.iter().enumerate().filter(|(at, _)| !self.links.iter().any(|link| link.used && link.new && link.known == Some(*at)))
            .filter_map(|(_, known)| known.as_ref().filter(|known| known.mine))
    }

    /// Whether `kept` has something else to say than when it was last asked
    /// this.
    pub fn changed(&mut self) -> bool {
        core::mem::take(&mut self.changed)
    }

    /// Who was here has left. Their devices may be used until the restart, as
    /// somebody has to type the next passphrase, but nobody keeps them.
    pub fn leave_all(&mut self) {
        self.known.iter_mut().flatten().for_each(|known| known.mine = false);
        self.changed = false;
    }

    /// These were kept by who came in now.
    pub fn take_back(&mut self, kept: &[Option<Known>]) {
        for known in kept.iter().flatten() {
            let same = |other: &Known| other.address == known.address;
            if let Some(there) = self.known.iter_mut().flatten().find(|there| same(there)) {
                // Paired again since the restart, or the very same.
                there.mine |= there.bond.key == known.bond.key;
                continue;
            }
            let place = self.known.iter().position(Option::is_none).or_else(|| {
                (0..KNOWN).find(|&at| self.known[at].is_some_and(|known| !known.mine) && !self.links.iter().any(|link| link.used && link.known == Some(at)))
            });
            if let Some(place) = place {
                self.known[place] = Some(Known { rest: 0, ..*known });
            }
        }
    }

    /// Look for devices for a while.
    pub fn look(&mut self) -> Result<(), &'static str> {
        if !self.ready {
            return Err("there is no Bluetooth adapter");
        }
        self.look = Some(self.now + LOOK);
        Ok(())
    }

    /// Pair with a device that was found.
    pub fn pair(&mut self, at: usize) -> Result<Name, &'static str> {
        let found = *self.host.found().get(at).ok_or("no such device was found")?;
        if !self.ready {
            return Err("there is no Bluetooth adapter");
        }
        if !found.connectable || !found.input {
            return Err("it is not a keyboard or a mouse");
        }
        if self.links.iter().any(|link| link.new) || matches!(self.call, Some((.., None))) {
            return Err("another device is being paired");
        }
        if !self.host.has_room() {
            return Err("too many devices are connected");
        }
        if self.host.link_to(found.address).is_some() {
            return Err("it is in use");
        }
        if self.room_for(found.address).is_none() {
            return Err("too many devices are known: forget one");
        }
        (self.call, self.look) = (Some((found.address, found.name, None)), None);
        Ok(found.name)
    }

    /// Forget a device, and let go of it.
    pub fn forget(&mut self, at: usize) -> Result<Name, &'static str> {
        let known = self.known.get(at).copied().flatten().ok_or("no such device is known")?;
        if let Some(link) = (0..LINKS).find(|&link| self.links[link].known == Some(at)) {
            self.leave(link);
            self.links[link].known = None;
        }
        self.known[at] = None;
        self.changed |= known.mine;
        Ok(known.name)
    }

    /// Its name, and whether it proved a passkey.
    pub fn who(&self, link: usize) -> (Name, bool) {
        (self.links[link].name, self.links[link].known.and_then(|at| self.known[at]).is_some_and(|known| known.bond.proven))
    }

    /// The input of this link is used from now on.
    pub fn accept(&mut self, link: usize) {
        let link = &mut self.links[link];
        self.changed |= link.new;
        (link.open, link.new) = (true, false);
    }

    /// Nothing here can use it. One that was just paired is not kept.
    pub fn refuse(&mut self, link: usize, why: &'static str) -> Option<Happening> {
        let known = self.links[link].known.take();
        self.leave(link);
        if let Some(at) = known {
            if self.links[link].new {
                self.known[at] = None;
            } else if let Some(known) = &mut self.known[at] {
                known.rest = self.now + LONG;
            }
        }
        core::mem::take(&mut self.links[link].new).then_some(Happening::Failed(self.links[link].name, why))
    }

    fn room_for(&self, address: Address) -> Option<usize> {
        let same = self.known.iter().position(|known| known.is_some_and(|known| known.address == address));
        same.or_else(|| self.known.iter().position(Option::is_none))
    }

    fn leave(&mut self, link: usize) {
        self.host.at = link;
        // One that is only called, or on its way out, needs nothing.
        let _ = self.host.disconnect();
        self.links[link].next = Next::Nothing;
    }

    /// One packet for the controller, if there is one.
    pub fn next(&mut self) -> Option<Packet> {
        self.host.next()
    }

    /// Go on with what has to wait for its time or its turn; many times a
    /// second. `random` is new each time.
    pub fn tick(&mut self, now: u64, random: [u8; 16]) {
        self.now = now;
        if !self.ready {
            return;
        }
        for at in 0..LINKS {
            let link = &mut self.links[at];
            if link.used && !link.open && now >= link.until {
                // Asked again after a while, should the host be busy.
                link.until = now + AGAIN;
                self.host.at = at;
                if self.host.disconnect().is_err() {
                    let _ = self.host.cancel();
                }
            }
            self.go_on(at, random);
        }
        let wanted = match (self.call, self.look) {
            (Some(_), _) => Scan::Off,
            (None, Some(until)) if now < until => Scan::Looking,
            (None, Some(_)) => Scan::Off,
            _ if self.is_missed() => Scan::Watching,
            _ => Scan::Off,
        };
        if self.scan != Scan::Off {
            if self.scan != wanted {
                let _ = self.host.stop_scan();
            }
            return;
        }
        if !self.host.is_idle() || self.host.is_pairing() {
            return;
        }
        if let Some((address, name, known)) = self.call.take() {
            self.host.known_as(known.and_then(|at| self.known[at]).map_or(self.lasting, |known| known.ours));
            if self.host.connect_input(address).is_ok() {
                self.links[self.host.at] = Link { used: true, name, known, new: known.is_none(), until: now + CALL, ..Link::FREE };
            }
            return;
        }
        let begun = match wanted {
            Scan::Off => return,
            Scan::Looking => self.host.scan(),
            Scan::Watching => self.host.watch(),
        };
        if begun.is_ok() {
            self.scan = wanted;
        }
    }

    /// Whether a known device is not there and may be called.
    fn is_missed(&self) -> bool {
        self.host.has_room() && (0..KNOWN).any(|at| self.may_call(at))
    }

    fn may_call(&self, at: usize) -> bool {
        self.known[at].is_some_and(|known| known.rest <= self.now) && !self.links.iter().any(|link| link.used && link.known == Some(at))
    }

    /// The next step with a device, if the host takes it now.
    fn go_on(&mut self, at: usize, random: [u8; 16]) {
        let link = self.links[at];
        self.host.at = at;
        let done = match link.next {
            Next::Nothing => return,
            Next::Discover => self.host.discover(),
            // Below a million, and no number likelier by more than 1 in 4000.
            Next::Pair => self.host.pair(u32::from_le_bytes([random[0], random[1], random[2], random[3]]) % 1_000_000),
            Next::Encrypt => match link.known.and_then(|known| self.known[known]) {
                Some(known) => self.host.encrypt(&known.bond.key),
                None => return self.leave(at),
            },
            Next::Open => self.host.open_input(),
        };
        if done.is_ok() {
            self.links[at].next = Next::Nothing;
        }
    }

    fn then(&mut self, at: usize, next: Next, limit: u64) -> Option<Happening> {
        (self.links[at].next, self.links[at].until) = (next, self.now + limit);
        None
    }

    /// One whole event from the controller.
    pub fn event(&mut self, cipher: &dyn Cipher, random: [u8; 16], packet: &[u8]) -> Result<Option<Happening>, Error> {
        let news = self.host.event(packet)?;
        Ok(news.and_then(|news| self.heard(cipher, random, news)))
    }

    /// One whole packet of data from it.
    pub fn acl(&mut self, cipher: &dyn Cipher, random: [u8; 16], packet: &[u8]) -> Result<Option<Happening>, Error> {
        let news = self.host.acl(packet)?;
        Ok(news.and_then(|news| self.heard(cipher, random, news)))
    }

    fn heard(&mut self, cipher: &dyn Cipher, random: [u8; 16], news: News) -> Option<Happening> {
        let news = if news == News::Security { self.host.secure(cipher, random)? } else { news };
        let at = self.host.at;
        match news {
            News::Ready => {
                self.ready = true;
                None
            }
            // `found` is looked at when the look around is over.
            News::Found | News::Read(_) | News::Security => None,
            News::ScanEnded => {
                let looked = core::mem::replace(&mut self.scan, Scan::Off) == Scan::Looking && self.look.take().is_some();
                looked.then_some(Happening::Looked)
            }
            News::Heard => {
                self.call = self.call.or_else(|| self.caller(cipher));
                None
            }
            // A new one says what it is first: only a keyboard or a mouse is
            // worth a passkey.
            News::Connected if self.links[at].new => self.then(at, Next::Discover, STEP),
            News::Connected => self.then(at, Next::Encrypt, STEP),
            News::Encrypted => self.then(at, Next::Discover, STEP),
            News::Services => {
                let new = self.links[at].new;
                if !self.host.services().contains(&SERVICE_HID) {
                    return self.refuse(at, "it is not a keyboard or a mouse");
                }
                self.then(at, if new { Next::Pair } else { Next::Open }, STEP)
            }
            News::Passkey(passkey) => {
                self.then(at, Next::Nothing, TYPE);
                Some(Happening::Passkey(passkey, self.links[at].name))
            }
            News::Paired(bond) => {
                let address = bond.identity.map_or(self.host.peer(), |(_, address)| address);
                let Some(place) = self.room_for(address) else { return self.refuse(at, "too many devices are known: forget one") };
                self.known[place] = Some(Known::kept(self.links[at].name, address, bond, self.lasting));
                self.links[at].known = Some(place);
                self.then(at, Next::Open, STEP)
            }
            News::NotPaired(why) => self.refuse(at, why.reason()),
            News::NotEncrypted(_) => {
                let link = &self.links[at];
                if let Some(known) = link.known.and_then(|known| self.known[known].as_mut()) {
                    known.rest = self.now + LONG;
                }
                Some(Happening::Failed(link.name, "it does not know this computer any more: forget it here and pair again"))
            }
            News::InputReady => {
                self.links[at].until = self.now + STEP;
                Some(Happening::Opened(at))
            }
            News::InputFailed(why) => self.refuse(at, why),
            News::Input => self.links[at].open.then_some(Happening::Report(at)),
            News::NotConnected(_) | News::Disconnected(_) => {
                let link = core::mem::replace(&mut self.links[at], Link::FREE);
                if let Some(known) = link.known.and_then(|known| self.known[known].as_mut()) {
                    known.rest = known.rest.max(self.now + AGAIN);
                }
                let why = if matches!(news, News::NotConnected(_)) { "it did not answer" } else { "it went away" };
                if link.new {
                    // Paired, but never used.
                    link.known.map(|known| self.known[known] = None);
                    return Some(Happening::Failed(link.name, why));
                }
                link.open.then_some(Happening::Gone(at))
            }
        }
    }

    /// Who of those that were heard is known and may be called.
    fn caller(&self, cipher: &dyn Cipher) -> Option<(Address, Name, Option<usize>)> {
        self.host.heard().iter().find_map(|&heard| {
            let is = |known: &Known| {
                known.address == heard || known.bond.identity.is_some_and(|(key, _)| resolves(cipher, &key, heard))
            };
            let at = (0..KNOWN).find(|&at| self.may_call(at) && self.known[at].as_ref().is_some_and(is))?;
            Some((heard, self.known[at]?.name, Some(at)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::tests::{Device as Pairs, Plain, SECRET};
    use std::{vec, vec::Vec};

    const KEYS: Address = Address { bytes: [1, 0, 0, 0, 0, 0xc6], random: true };
    const MOUSE: Address = Address { bytes: [2, 0, 0, 0, 0, 0xc6], random: true };
    const LASTING: [u8; 6] = [6, 6, 6, 6, 6, 0xc6];

    /// A controller, and one keyboard or mouse in the air at a time.
    struct Air {
        devices: Devices,
        now: u64,
        /// Who can be heard, whether it can be typed on, and is a HID device.
        near: Vec<(Address, bool, bool)>,
        handles: Vec<(u16, Address)>,
        calls: Option<Address>,
        whole: Vec<u8>,
        pairs: Option<Pairs>,
        /// Types another passkey than the one shown.
        wrong: bool,
        forgot: bool,
        happened: Vec<Happening>,
        random: u8,
        /// The address we have on the air.
        air: [u8; 6],
    }

    fn event(code: u8, body: &[u8]) -> Vec<u8> {
        [&[code, body.len() as u8], body].concat()
    }

    impl Air {
        fn new() -> Self {
            let mut devices = Devices::OFF;
            devices.begin([1, 2, 3, 4, 5, 6], LASTING);
            let mut air = Self {
                devices, now: 0, near: vec![], handles: vec![], calls: None, whole: vec![], pairs: None, wrong: false,
                forgot: false, happened: vec![], random: 0, air: [0; 6],
            };
            air.run(50);
            assert!(air.devices.is_ready());
            air
        }

        fn run(&mut self, ms: u64) {
            let until = self.now + ms;
            while self.now < until {
                self.now += 10;
                self.random = self.random.wrapping_add(1);
                self.devices.tick(self.now, [self.random; 16]);
                while let Some(packet) = self.devices.next() {
                    self.random = self.random.wrapping_add(1);
                    if packet.kind == crate::bluetooth::Kind::Command { self.command(packet.bytes()) } else { self.data(packet.bytes()) }
                }
            }
        }

        fn tell(&mut self, data: bool, packet: &[u8]) {
            let random = [self.random; 16];
            let happened = if data { self.devices.acl(&Plain, random, packet) } else { self.devices.event(&Plain, random, packet) }.unwrap();
            if let (Some(Happening::Passkey(passkey, _)), Some(pairs)) = (happened, &mut self.pairs) {
                pairs.typed = passkey ^ u32::from(self.wrong);
            }
            self.happened.extend(happened);
        }

        fn say(&mut self, handle: u16, channel: u16, body: &[u8]) {
            let message = [&(body.len() as u16).to_le_bytes()[..], &channel.to_le_bytes(), body].concat();
            for (at, piece) in message.chunks(27).enumerate() {
                let mark = handle | if at == 0 { 2 } else { 1 } << 12;
                self.tell(true, &[&mark.to_le_bytes()[..], &(piece.len() as u16).to_le_bytes(), piece].concat());
            }
        }

        fn advertise(&mut self) {
            for (address, _, hid) in self.near.clone() {
                if self.handles.iter().any(|(_, there)| *there == address) { continue; }
                let data: &[u8] = if hid { &[3, 3, 0x12, 0x18, 2, 9, b'K'] } else { &[3, 3, 0x0f, 0x18, 2, 9, b'S'] };
                let body = [&[2, 1, 0, address.random.into()][..], &address.bytes, &[data.len() as u8], data, &[200]].concat();
                self.tell(false, &event(0x3e, &body));
            }
        }

        fn command(&mut self, bytes: &[u8]) {
            let (opcode, body) = (u16::from_le_bytes([bytes[0], bytes[1]]), &bytes[3..]);
            let complete = |rest: &[u8]| event(0x0e, &[&[1][..], &opcode.to_le_bytes(), rest].concat());
            let status = event(0x0f, &[0, 1, bytes[0], bytes[1]]);
            match opcode {
                0x1001 => self.tell(false, &complete(&[0; 9])),
                0x1003 => self.tell(false, &complete(&[0, 0, 0, 0, 0, 0x40, 0, 0, 0])),
                0x1005 => self.tell(false, &complete(&[0, 27, 0, 0, 3, 0, 0, 0])),
                0x1009 => self.tell(false, &complete(&[0; 7])),
                0x2002 => self.tell(false, &complete(&[0, 27, 0, 3])),
                0x2005 => {
                    self.air = body.try_into().unwrap();
                    self.tell(false, &complete(&[0]));
                }
                0x200c => {
                    self.tell(false, &complete(&[0]));
                    if body[0] == 1 { self.advertise(); }
                }
                0x200d => {
                    self.tell(false, &status);
                    let to = Address { bytes: body[6..12].try_into().unwrap(), random: body[5] == 1 };
                    if self.near.iter().any(|near| near.0 == to) { self.connected(to); } else { self.calls = Some(to); }
                }
                0x200e => {
                    self.tell(false, &complete(&[0]));
                    let to = self.calls.take().unwrap();
                    self.tell(false, &event(0x3e, &[&[1, 2, 0, 0, 0, 1][..], &to.bytes, &[0; 7]].concat()));
                }
                0x2025 => {
                    self.tell(false, &status);
                    self.tell(false, &event(0x3e, &[&[8, 0][..], &[0x22; 64]].concat()));
                }
                0x2026 => {
                    self.tell(false, &status);
                    self.tell(false, &event(0x3e, &[&[9, 0][..], &SECRET].concat()));
                }
                0x2019 => {
                    self.tell(false, &status);
                    self.tell(false, &event(8, &[if self.forgot { 6 } else { 0 }, body[0], 0, u8::from(!self.forgot)]));
                }
                0x0406 => {
                    self.tell(false, &status);
                    self.gone(body[0].into());
                }
                _ => self.tell(false, &complete(&[0])),
            }
        }

        fn connected(&mut self, to: Address) {
            let handle = (0x40..).find(|handle| self.handles.iter().all(|(there, _)| there != handle)).unwrap();
            self.handles.push((handle, to));
            let mut pairs = Pairs::between(Address { bytes: self.air, random: true }, to, if self.near.iter().any(|n| n.0 == to && n.1) { 2 } else { 3 });
            pairs.gives = 0;
            self.pairs = Some(pairs);
            self.tell(false, &event(0x3e, &[&[1, 0][..], &handle.to_le_bytes(), &[0, 1], &to.bytes, &[12, 0, 0, 0, 0x90, 1, 0]].concat()));
        }

        fn gone(&mut self, handle: u16) {
            self.handles.retain(|link| link.0 != handle);
            self.tell(false, &event(5, &[0, handle as u8, 0, 0x16]));
        }

        fn data(&mut self, bytes: &[u8]) {
            let handle = u16::from_le_bytes([bytes[0], bytes[1]]) & 0xfff;
            self.tell(false, &event(0x13, &[1, bytes[0], bytes[1] & 0xf, 1, 0]));
            self.whole.extend_from_slice(&bytes[4..]);
            if self.whole.len() < 4 + usize::from(self.whole[0]) { return; }
            let whole = core::mem::take(&mut self.whole);
            let hid = self.near.iter().any(|near| near.2 && self.handles.contains(&(handle, near.0)));
            if whole[2] == 6 {
                for answer in self.pairs.as_mut().unwrap().hears(&whole[4..]) { self.say(handle, 6, &answer); }
                return;
            }
            let answer: &[u8] = match whole[4..] {
                [2, ..] => &[3, 185, 0],
                [0x10, ..] => if hid { &[0x11, 6, 9, 0, 0xff, 0xff, 0x12, 0x18] } else { &[0x11, 6, 9, 0, 0xff, 0xff, 0x0f, 0x18] },
                [8, 9, ..] => &[9, 7, 9, 0, 2, 10, 0, 0x4b, 0x2a, 11, 0, 0x12, 12, 0, 0x4d, 0x2a],
                [8, ..] => &[1, 8, 13, 0, 10],
                [4, 13, ..] => &[5, 1, 13, 0, 0x02, 0x29, 14, 0, 0x08, 0x29],
                [4, ..] => &[1, 4, 15, 0, 10],
                [10, 14, 0] => &[11, 1, 1],
                [10, ..] => &[11, 5, 5, 5],
                [18, ..] => &[19],
                _ => panic!("{whole:x?}"),
            };
            self.say(handle, 4, answer);
        }

        fn paired(near: (Address, bool, bool)) -> Self {
            let mut air = Self::new();
            air.add(near);
            air
        }

        fn add(&mut self, near: (Address, bool, bool)) {
            self.near.push(near);
            self.devices.look().unwrap();
            self.run(LOOK + 100);
            assert_eq!(self.happened.pop(), Some(Happening::Looked));
            let at = self.devices.found().iter().position(|found| found.address == near.0).unwrap();
            self.devices.pair(at).unwrap();
            self.run(200);
            let Some(Happening::Opened(link)) = self.happened.pop() else { panic!() };
            assert_eq!(self.devices.who(link).1, near.1);
            assert_eq!(matches!(self.happened.pop(), Some(Happening::Passkey(..))), near.1);
            self.devices.accept(link);
        }
    }

    #[test]
    fn a_keyboard_and_a_mouse_are_paired_used_and_taken_back() {
        let mut air = Air::paired((KEYS, true, true));
        air.add((MOUSE, false, true));
        assert_eq!(air.devices.known().map(|(_, known, used)| (known.address, used)).collect::<Vec<_>>(), [(KEYS, true), (MOUSE, true)]);
        air.say(0x41, 4, &[0x1b, 12, 0, 3, 4]);
        assert_eq!(air.happened, [Happening::Report(1)]);
        assert_eq!(air.devices.host.value(), [1, 3, 4]);
        // Away and back, without a passkey; the other one stays.
        let away = air.near.remove(0);
        air.gone(0x40);
        assert_eq!(air.happened.pop(), Some(Happening::Gone(0)));
        air.run(5_000);
        assert_eq!(air.handles.len(), 1);
        air.near.push(away);
        air.advertise();
        air.run(200);
        assert_eq!(air.happened.pop(), Some(Happening::Opened(0)));
        air.devices.accept(0);
        // Unplugged and plugged in again, both come back.
        air.devices.end();
        air.devices.begin([3; 6], LASTING);
        air.handles.clear();
        air.happened.clear();
        air.run(500);
        assert_eq!(air.happened, [Happening::Opened(0), Happening::Opened(1)]);
        air.happened.clear();
        (0..2).for_each(|link| air.devices.accept(link));
        // Forgotten, it is let go and not called again.
        air.devices.forget(0).unwrap();
        air.run(200);
        assert!(matches!(air.happened.pop(), Some(Happening::Gone(_))));
        air.advertise();
        air.run(5_000);
        assert_eq!((air.handles.len(), air.devices.known().count()), (1, 1));
    }

    #[test]
    fn what_is_kept_comes_back_in_another_start() {
        let mut air = Air::paired((KEYS, true, true));
        assert!(air.devices.changed() && !air.devices.changed());
        let kept: Vec<Option<Known>> = air.devices.kept().copied().map(Some).collect();
        assert_eq!((kept.len(), kept[0].unwrap().ours), (1, LASTING));
        // The next start has another address for whom it pairs.
        let mut next = Air::new();
        next.devices.begin([1, 2, 3, 4, 5, 6], [7; 6]);
        next.run(50);
        next.near.push((KEYS, true, true));
        next.advertise();
        next.run(1_000);
        assert!(next.handles.is_empty(), "nobody is known yet");
        next.devices.take_back(&kept);
        next.devices.take_back(&kept);
        assert_eq!((next.devices.known().count(), next.devices.changed()), (1, false));
        next.run(500);
        next.advertise();
        next.run(200);
        assert_eq!((next.happened.pop(), next.air), (Some(Happening::Opened(0)), LASTING), "it is called from the address it knows");
        next.devices.accept(0);
        assert!(!next.devices.changed(), "nothing new to keep");
        // Somebody else comes: it goes on, and is not theirs.
        next.devices.leave_all();
        assert_eq!((next.devices.known().count(), next.devices.kept().count()), (1, 0));
        next.devices.forget(0).unwrap();
        assert!(!next.devices.changed());
    }

    #[test]
    fn who_comes_in_has_their_devices_before_those_of_others() {
        let device = |n: u8| Known::kept(Name::EMPTY, Address { bytes: [n; 6], random: true }, Bond { key: [n; 16], proven: true, identity: None }, LASTING);
        let mut devices = Devices::OFF;
        devices.take_back(&(0..KNOWN as u8).map(|n| Some(device(n))).collect::<Vec<_>>());
        devices.leave_all();
        devices.links[0] = Link { used: true, known: Some(0), open: true, ..Link::FREE };
        devices.take_back(&[Some(device(20)), None, Some(device(3)), Some(device(21))]);
        assert_eq!(devices.kept().map(|known| known.bond.key[0]).collect::<Vec<_>>(), [20, 21, 3]);
        assert!(devices.known[0].is_some_and(|known| known.bond.key[0] == 0), "in use");
        // Another key at the same address is newer than the file.
        let old = Known { bond: Bond { key: [99; 16], ..device(0).bond }, ..device(0) };
        devices.take_back(&[Some(old)]);
        assert_eq!((devices.kept().count(), devices.known[0].unwrap().bond.key), (3, [0; 16]));
    }

    #[test]
    fn what_cannot_be_paired_is_not_kept() {
        let try_one = |near: (Address, bool, bool), change: &dyn Fn(&mut Air)| {
            let mut air = Air::new();
            air.near.push(near);
            change(&mut air);
            air.devices.look().unwrap();
            air.run(LOOK + 100);
            let picked = air.devices.pair(0);
            assert_eq!(air.devices.pair(9), Err("no such device was found"));
            if picked.is_ok() { assert_eq!(air.devices.pair(0), Err("another device is being paired")); }
            air.run(200);
            let last = air.happened.pop();
            assert_eq!((air.devices.known().count(), air.handles.len()), (0, 0));
            air.run(2_000);
            assert_eq!(air.devices.known().count(), 0);
            // Another try is welcome.
            if picked.is_ok() { assert!(air.devices.pair(0).is_ok()); }
            (picked.err(), last)
        };
        let failed = |last| if let Some(Happening::Failed(_, why)) = last { Some(why) } else { None };
        assert_eq!(try_one((KEYS, true, false), &|_| {}).0, Some("it is not a keyboard or a mouse"));
        assert_eq!(failed(try_one((KEYS, true, true), &|air| air.wrong = true).1), Some("the passkey was not right"));
    }

    #[test]
    fn one_that_does_not_answer_is_given_up() {
        let mut air = Air::new();
        air.near.push((KEYS, true, true));
        air.devices.look().unwrap();
        air.run(LOOK + 100);
        air.near.clear();
        air.devices.pair(0).unwrap();
        air.run(CALL - 500);
        assert_eq!(air.happened, [Happening::Looked]);
        air.run(1_000);
        assert!(matches!(air.happened[1..], [Happening::Failed(_, "it did not answer")]));
    }

    #[test]
    fn a_map_nothing_can_use_ends_the_link() {
        let mut air = Air::paired((KEYS, true, true));
        assert_eq!(air.devices.refuse(0, "no use"), None, "it was used");
        air.run(100);
        assert_eq!(air.devices.known().count(), 1);
        let mut air = Air::new();
        air.near.push((MOUSE, false, true));
        air.devices.look().unwrap();
        air.run(LOOK + 100);
        air.devices.pair(0).unwrap();
        air.run(200);
        assert!(matches!(air.devices.refuse(0, "no use"), Some(Happening::Failed(_, "no use"))));
        air.happened.clear();
        air.run(100);
        assert_eq!((air.devices.known().count(), air.happened.len(), air.handles.len()), (0, 0, 0), "told once");
    }

    #[test]
    fn one_that_forgot_us_is_not_called_all_the_time() {
        let mut air = Air::paired((KEYS, true, true));
        air.forgot = true;
        air.gone(0x40);
        for _ in 0..20 {
            air.advertise();
            air.run(1_000);
        }
        assert!(matches!(air.happened[..], [Happening::Gone(0), Happening::Failed(..)]), "{:?}", air.happened);
    }

    #[test]
    fn a_passing_address_finds_its_device() {
        let mut air = Air::paired((KEYS, true, true));
        let identity = [9; 16];
        air.devices.known[0].as_mut().unwrap().bond.identity = Some((identity, MOUSE));
        air.gone(0x40);
        // Made from the key by the specification's `ah`.
        let mut block = [0; 16];
        block[13..].copy_from_slice(&[0x41, 0x22, 0x33]);
        let hash = Plain.aes(&identity, block);
        let passing = Address { bytes: [hash[15], hash[14], hash[13], 0x33, 0x22, 0x41], random: true };
        air.near = vec![(passing, true, true)];
        air.run(2_000);
        air.advertise();
        air.run(200);
        assert_eq!(air.happened.last(), Some(&Happening::Opened(0)));
    }
}
