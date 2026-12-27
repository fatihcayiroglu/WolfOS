//! A Bluetooth Low Energy host: HCI, the fixed L2CAP channels and an ATT
//! client. It finds devices, connects to one, lists its services and reads
//! what it lets anyone read.
//!
//! Pure logic: packets in, packets out. The caller moves them over its
//! transport and keeps the clock. Neither side is trusted. A controller that
//! breaks HCI's rules is an `Error`, after which it must be reset; a peer that
//! breaks L2CAP's or ATT's is disconnected and leaves its reason in `fault`.
//!
//! There is no pairing and so no encryption. Pairing is refused, a value that
//! needs it stays unread, and nothing received here may be taken as input:
//! a keyboard is only usable once its link can be encrypted.
//!
//! Numbers are from the Bluetooth Core Specification 5.4: volume 4 part E
//! (HCI), volume 3 parts A (L2CAP), F (ATT), G (GATT) and H (SMP).

/// The longest event: its two header bytes and 255 parameters.
pub const EVENT_MAX: usize = 257;
/// The longest ACL packet accepted, header included.
pub const ACL_MAX: usize = 4 + 255;
/// The longest L2CAP payload accepted, and so the ATT MTU offered.
const MTU: usize = 128;
const DEFAULT_MTU: usize = 23;
/// Devices one scan remembers.
pub const FOUND_MAX: usize = 16;
pub const NAME_MAX: usize = 30;
pub const SERVICES_MAX: usize = 16;

const fn opcode(group: u16, command: u16) -> u16 {
    group << 10 | command
}
const DISCONNECT: u16 = opcode(1, 0x06);
const SET_EVENT_MASK: u16 = opcode(3, 0x01);
const RESET: u16 = opcode(3, 0x03);
const READ_VERSION: u16 = opcode(4, 0x01);
const READ_FEATURES: u16 = opcode(4, 0x03);
const READ_BUFFERS: u16 = opcode(4, 0x05);
const READ_ADDRESS: u16 = opcode(4, 0x09);
const LE_SET_EVENT_MASK: u16 = opcode(8, 0x01);
const LE_READ_BUFFERS: u16 = opcode(8, 0x02);
const LE_SET_RANDOM_ADDRESS: u16 = opcode(8, 0x05);
const LE_SCAN_PARAMETERS: u16 = opcode(8, 0x0b);
const LE_SCAN_ENABLE: u16 = opcode(8, 0x0c);
const LE_CONNECT: u16 = opcode(8, 0x0d);
const LE_CONNECT_CANCEL: u16 = opcode(8, 0x0e);

const EVENT_DISCONNECTED: u8 = 0x05;
const EVENT_COMPLETE: u8 = 0x0e;
const EVENT_STATUS: u8 = 0x0f;
const EVENT_HARDWARE: u8 = 0x10;
const EVENT_SENT: u8 = 0x13;
const EVENT_LE: u8 = 0x3e;
const LE_CONNECTED: u8 = 0x01;
const LE_REPORT: u8 = 0x02;
/// Disconnection Complete, Hardware Error and LE Meta; the answers to
/// commands and Number Of Completed Packets cannot be masked.
const EVENTS: u64 = 1 << 4 | 1 << 15 | 1 << 61;
const REMOTE_USER_TERMINATED: u8 = 0x13;
/// The LE Supported (Controller) feature: byte 4, bit 6.
const FEATURE_LE: u64 = 1 << 38;

const CID_ATT: u16 = 4;
const CID_SIGNAL: u16 = 5;
const CID_SECURITY: u16 = 6;

const ATT_ERROR: u8 = 0x01;
const ATT_MTU: u8 = 0x02;
const ATT_READ_BY_TYPE: u8 = 0x08;
const ATT_READ_BY_GROUP: u8 = 0x10;
const ATT_INDICATION: u8 = 0x1d;
const ATT_CONFIRM: u8 = 0x1e;
const ATT_NOT_SUPPORTED: u8 = 0x06;
const ATT_NOT_FOUND: u8 = 0x0a;
const PRIMARY_SERVICE: u16 = 0x2800;
/// The characteristic holding a device's name.
pub const DEVICE_NAME: u16 = 0x2a00;
pub const BATTERY_LEVEL: u16 = 0x2a19;
pub const HID_INFORMATION: u16 = 0x2a4a;
pub const SERVICE_HID: u16 = 0x1812;

/// The controller broke HCI's rules, or cannot be used.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Malformed,
    /// It answered a command nobody sent.
    UnexpectedAnswer,
    /// It refused a command that must work.
    Refused(u8),
    NoLowEnergy,
    NoBuffers,
    Hardware(u8),
    /// It named a connection that does not exist, or a second one.
    WrongConnection,
    /// It says more packets were sent than were given to it.
    WrongCredits,
    /// The caller asked for what this state does not allow.
    Busy,
}

impl Error {
    pub const fn reason(self) -> &'static str {
        match self {
            Self::Malformed => "bluetooth_malformed_packet",
            Self::UnexpectedAnswer => "bluetooth_unexpected_answer",
            Self::Refused(_) => "bluetooth_command_refused",
            Self::NoLowEnergy => "bluetooth_no_low_energy",
            Self::NoBuffers => "bluetooth_no_buffers",
            Self::Hardware(_) => "bluetooth_hardware_error",
            Self::WrongConnection => "bluetooth_wrong_connection",
            Self::WrongCredits => "bluetooth_wrong_credits",
            Self::Busy => "bluetooth_busy",
        }
    }
}

/// Collects one packet from the pieces a transport delivers. A packet's
/// header says where it ends; nothing may follow it in the same piece.
pub struct Assembler<const N: usize> {
    bytes: [u8; N],
    len: usize,
    /// Header bytes, the last one or two of which hold the length.
    header: usize,
    wide: bool,
}

impl Assembler<EVENT_MAX> {
    pub const fn events() -> Self {
        Self { bytes: [0; EVENT_MAX], len: 0, header: 2, wide: false }
    }
}

impl Assembler<ACL_MAX> {
    pub const fn acl() -> Self {
        Self { bytes: [0; ACL_MAX], len: 0, header: 4, wide: true }
    }
}

impl<const N: usize> Assembler<N> {
    /// Add `piece`; the length of the packet it completed, in `packet`.
    pub fn push(&mut self, piece: &[u8]) -> Result<bool, Error> {
        if self.len != 0 && self.whole() == Some(self.len) {
            self.len = 0;
        }
        let end = self.len + piece.len();
        let room = self.bytes.get_mut(self.len..end).ok_or(Error::Malformed)?;
        room.copy_from_slice(piece);
        self.len = end;
        match self.whole() {
            Some(whole) if whole > N || self.len > whole => Err(Error::Malformed),
            Some(whole) => Ok(self.len == whole),
            None => Ok(false),
        }
    }

    pub fn packet(&self) -> &[u8] {
        &self.bytes[..self.len]
    }

    fn whole(&self) -> Option<usize> {
        if self.len < self.header {
            return None;
        }
        let length: usize = if self.wide { le16(&self.bytes, self.header - 2).into() } else { self.bytes[self.header - 1].into() };
        Some(self.header + length)
    }
}

fn le16(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Command,
    Acl,
}

/// One packet for the controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Packet {
    pub kind: Kind,
    bytes: [u8; 32],
    len: usize,
}

impl Packet {
    const EMPTY: Self = Self { kind: Kind::Command, bytes: [0; 32], len: 0 };

    fn new(kind: Kind, parts: &[&[u8]]) -> Self {
        let mut packet = Self { kind, ..Self::EMPTY };
        for part in parts {
            packet.bytes[packet.len..packet.len + part.len()].copy_from_slice(part);
            packet.len += part.len();
        }
        packet
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// A device's address, lowest byte first, and whether it is a random one.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Address {
    pub bytes: [u8; 6],
    pub random: bool,
}

/// Text from another device: printable, bounded, never empty when shown.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Name {
    bytes: [u8; NAME_MAX],
    len: usize,
}

impl Name {
    /// `bytes` as far as they are UTF-8, with every control character, a
    /// terminal's escape among them, replaced.
    pub fn new(bytes: &[u8]) -> Self {
        let text = match core::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(error) => core::str::from_utf8(&bytes[..error.valid_up_to()]).unwrap_or(""),
        };
        let mut name = Self::default();
        for c in text.chars().map(|c| if c.is_control() { '?' } else { c }) {
            if name.len + c.len_utf8() > NAME_MAX {
                break;
            }
            name.len += c.encode_utf8(&mut name.bytes[name.len..]).len();
        }
        name
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Found {
    pub address: Address,
    pub name: Name,
    pub connectable: bool,
    /// dBm, or 127 for unknown.
    pub rssi: i8,
    /// It says it offers the HID service.
    pub input: bool,
}

/// What the controller said about itself.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Controller {
    pub address: [u8; 6],
    pub hci_version: u8,
    pub manufacturer: u16,
    pub acl_length: u16,
    pub acl_packets: u16,
}

/// Why a device did not give a value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unread {
    /// Only over an encrypted or authenticated link, which needs pairing.
    NeedsPairing,
    NotThere,
    Other(u8),
}

/// What a packet changed, for the caller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum News {
    /// The controller can scan and connect.
    Ready,
    /// `found` has a new device, or more about one.
    Found,
    ScanEnded,
    Connected,
    /// No connection was made: HCI's error code.
    NotConnected(u8),
    /// `services` is complete.
    Services,
    /// `value` holds the value asked for, or here is why not.
    Read(Result<(), Unread>),
    /// The link is gone: HCI's reason.
    Disconnected(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    /// The next command of `SETUP` to be answered.
    Setup(usize),
    Idle,
    Scanning,
    Connecting,
    Linked,
    /// Disconnect was asked for.
    Leaving,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Nothing,
    Mtu,
    /// Services from this handle on.
    Services(u16),
    Value,
}

const SETUP: [u16; 10] = [
    RESET, READ_VERSION, READ_FEATURES, READ_ADDRESS, SET_EVENT_MASK, LE_SET_EVENT_MASK, LE_READ_BUFFERS,
    READ_BUFFERS, LE_SET_RANDOM_ADDRESS, LE_SCAN_PARAMETERS,
];

pub struct Host {
    state: State,
    /// Our address on air: random, so the controller's own is never sent.
    own: [u8; 6],
    pub controller: Controller,
    command: Option<Packet>,
    /// The command sent and not answered yet.
    waiting: Option<u16>,
    /// Whether the controller takes another command.
    ready: bool,
    answers: [Packet; 8],
    queued: usize,
    /// ACL packets with the controller.
    sent: u16,
    found: [Found; FOUND_MAX],
    count: usize,
    /// Devices the list had no room for.
    pub overlooked: u32,
    handle: u16,
    peer: Address,
    asked: Asked,
    message: [u8; 4 + MTU],
    have: usize,
    services: [u16; SERVICES_MAX],
    service_count: usize,
    value: [u8; MTU],
    value_len: usize,
    /// The rule the last peer broke.
    pub fault: Option<&'static str>,
}

impl Host {
    /// A host for a controller just plugged in. `random` makes the address it
    /// uses on air: a non-resolvable private one, new each time.
    pub fn new(random: [u8; 6]) -> Self {
        let mut own = random;
        own[5] &= 0x3f;
        // Neither all zeros nor all ones is allowed.
        if own[..5].iter().all(|&b| b == own[0]) {
            own[0] ^= 0x5a;
        }
        let mut host = Self {
            state: State::Setup(0),
            own,
            controller: Controller::default(),
            command: None,
            waiting: None,
            ready: true,
            answers: [Packet::EMPTY; 8],
            queued: 0,
            sent: 0,
            found: [Found::default(); FOUND_MAX],
            count: 0,
            overlooked: 0,
            handle: 0,
            peer: Address::default(),
            asked: Asked::Nothing,
            message: [0; 4 + MTU],
            have: 0,
            services: [0; SERVICES_MAX],
            service_count: 0,
            value: [0; MTU],
            value_len: 0,
            fault: None,
        };
        host.order(RESET, &[]);
        host
    }

    pub fn found(&self) -> &[Found] {
        &self.found[..self.count]
    }

    /// The device connected to, or being connected to.
    pub fn peer(&self) -> Address {
        self.peer
    }

    /// The primary services with 16-bit names.
    pub fn services(&self) -> &[u16] {
        &self.services[..self.service_count]
    }

    pub fn value(&self) -> &[u8] {
        &self.value[..self.value_len]
    }

    /// The next packet to give to the controller.
    pub fn next(&mut self) -> Option<Packet> {
        if self.ready && self.waiting.is_none()
            && let Some(command) = self.command.take()
        {
            self.waiting = Some(le16(&command.bytes, 0));
            return Some(command);
        }
        if self.queued == 0 || self.sent >= self.controller.acl_packets {
            return None;
        }
        let packet = self.answers[0];
        self.answers.copy_within(1.., 0);
        self.queued -= 1;
        self.sent += 1;
        Some(packet)
    }

    pub fn scan(&mut self) -> Result<(), Error> {
        self.free_in(State::Idle)?;
        self.count = 0;
        self.overlooked = 0;
        self.state = State::Scanning;
        // Report each device once.
        self.order(LE_SCAN_ENABLE, &[&[1, 1]]);
        Ok(())
    }

    pub fn stop_scan(&mut self) -> Result<(), Error> {
        self.free_in(State::Scanning)?;
        self.order(LE_SCAN_ENABLE, &[&[0, 0]]);
        Ok(())
    }

    pub fn connect(&mut self, to: Address) -> Result<(), Error> {
        self.free_in(State::Idle)?;
        self.state = State::Connecting;
        self.peer = to;
        self.fault = None;
        (self.sent, self.queued, self.have) = (0, 0, 0);
        (self.asked, self.service_count, self.value_len) = (Asked::Nothing, 0, 0);
        self.order(LE_CONNECT, &[
            // Listen 30 of every 60 ms for this one address.
            &0x60u16.to_le_bytes(), &0x30u16.to_le_bytes(), &[0, to.random.into()], &to.bytes, &[1],
            // 30 to 50 ms between exchanges, none skipped, lost after 4 s.
            &24u16.to_le_bytes(), &40u16.to_le_bytes(), &0u16.to_le_bytes(), &400u16.to_le_bytes(), &[0; 4],
        ]);
        Ok(())
    }

    /// Stop trying; `NotConnected` or, if it was too late, `Connected` follows.
    pub fn cancel(&mut self) -> Result<(), Error> {
        self.free_in(State::Connecting)?;
        self.order(LE_CONNECT_CANCEL, &[]);
        Ok(())
    }

    pub fn disconnect(&mut self) -> Result<(), Error> {
        self.free_in(State::Linked)?;
        self.leave();
        Ok(())
    }

    /// Ask for the connected device's services.
    pub fn discover(&mut self) -> Result<(), Error> {
        self.free_to_ask()?;
        self.service_count = 0;
        self.ask_services(1);
        Ok(())
    }

    /// Ask for the first characteristic named `uuid`.
    pub fn read(&mut self, uuid: u16) -> Result<(), Error> {
        self.free_to_ask()?;
        self.value_len = 0;
        self.asked = Asked::Value;
        self.att(&[&[ATT_READ_BY_TYPE, 1, 0, 0xff, 0xff], &uuid.to_le_bytes()]);
        Ok(())
    }

    fn free_in(&self, state: State) -> Result<(), Error> {
        if self.state == state && self.command.is_none() && self.waiting.is_none() { Ok(()) } else { Err(Error::Busy) }
    }

    fn free_to_ask(&self) -> Result<(), Error> {
        if self.state == State::Linked && self.asked == Asked::Nothing { Ok(()) } else { Err(Error::Busy) }
    }

    fn order(&mut self, opcode: u16, parameters: &[&[u8]]) {
        let length: usize = parameters.iter().map(|part| part.len()).sum();
        let mut packet = Packet::new(Kind::Command, &[&opcode.to_le_bytes(), &[length as u8]]);
        for part in parameters {
            packet.bytes[packet.len..packet.len + part.len()].copy_from_slice(part);
            packet.len += part.len();
        }
        self.command = Some(packet);
    }

    fn leave(&mut self) {
        self.state = State::Leaving;
        self.queued = 0;
        self.asked = Asked::Nothing;
        let handle = self.handle.to_le_bytes();
        self.order(DISCONNECT, &[&handle, &[REMOTE_USER_TERMINATED]]);
    }

    /// The peer broke `rule`.
    fn refuse(&mut self, rule: &'static str) {
        self.fault = Some(rule);
        self.leave();
    }

    /// Queue one L2CAP message. Every one here fits the 27 bytes any
    /// controller takes. A peer that makes us queue more than eight does not
    /// wait for what we send, and is left.
    fn send(&mut self, channel: u16, parts: &[&[u8]]) {
        if self.queued == self.answers.len() {
            return self.refuse("peer_floods");
        }
        let length: usize = parts.iter().map(|part| part.len()).sum();
        let mut packet = Packet::new(Kind::Acl, &[
            &self.handle.to_le_bytes(), &(length as u16 + 4).to_le_bytes(),
            &(length as u16).to_le_bytes(), &channel.to_le_bytes(),
        ]);
        for part in parts {
            packet.bytes[packet.len..packet.len + part.len()].copy_from_slice(part);
            packet.len += part.len();
        }
        self.answers[self.queued] = packet;
        self.queued += 1;
    }

    fn att(&mut self, parts: &[&[u8]]) {
        self.send(CID_ATT, parts);
    }

    fn ask_services(&mut self, from: u16) {
        self.asked = Asked::Services(from);
        self.att(&[&[ATT_READ_BY_GROUP], &from.to_le_bytes(), &[0xff, 0xff], &PRIMARY_SERVICE.to_le_bytes()]);
    }

    /// One whole event from the controller.
    pub fn event(&mut self, packet: &[u8]) -> Result<Option<News>, Error> {
        let (&[code, length], body) = packet.split_first_chunk().ok_or(Error::Malformed)?;
        if body.len() != usize::from(length) {
            return Err(Error::Malformed);
        }
        match code {
            EVENT_COMPLETE => {
                let (&[room, low, high], rest) = body.split_first_chunk().ok_or(Error::Malformed)?;
                self.ready = room != 0;
                let opcode = u16::from_le_bytes([low, high]);
                // Opcode 0 only says there is room for commands again.
                if opcode == 0 {
                    return Ok(None);
                }
                if self.waiting.take_if(|waiting| *waiting == opcode).is_none() {
                    return Err(Error::UnexpectedAnswer);
                }
                self.answered(opcode, rest)
            }
            EVENT_STATUS => {
                let &[status, room, low, high] = body else { return Err(Error::Malformed) };
                self.ready = room != 0;
                let opcode = u16::from_le_bytes([low, high]);
                if opcode == 0 {
                    return Ok(None);
                }
                if self.waiting.take_if(|waiting| *waiting == opcode).is_none() {
                    return Err(Error::UnexpectedAnswer);
                }
                match (opcode, status) {
                    (LE_CONNECT | DISCONNECT, 0) => Ok(None),
                    (LE_CONNECT, status) => {
                        self.state = State::Idle;
                        Ok(Some(News::NotConnected(status)))
                    }
                    // The link ended by itself first; its event says so.
                    (DISCONNECT, 0x02) => Ok(None),
                    (_, 0) => Err(Error::UnexpectedAnswer),
                    (_, status) => Err(Error::Refused(status)),
                }
            }
            EVENT_DISCONNECTED => {
                let &[status, low, high, reason] = body else { return Err(Error::Malformed) };
                if status != 0 {
                    return Err(Error::Refused(status));
                }
                let linked = matches!(self.state, State::Linked | State::Leaving);
                if !linked || u16::from_le_bytes([low, high]) & 0xfff != self.handle {
                    return Err(Error::WrongConnection);
                }
                self.state = State::Idle;
                // A Disconnect not sent yet has nothing left to end.
                self.command = None;
                (self.queued, self.sent, self.have, self.asked) = (0, 0, 0, Asked::Nothing);
                Ok(Some(News::Disconnected(reason)))
            }
            EVENT_SENT => {
                let (&count, pairs) = body.split_first().ok_or(Error::Malformed)?;
                if pairs.len() != 4 * usize::from(count) {
                    return Err(Error::Malformed);
                }
                for pair in pairs.chunks_exact(4) {
                    if !matches!(self.state, State::Linked | State::Leaving) || le16(pair, 0) & 0xfff != self.handle {
                        return Err(Error::WrongConnection);
                    }
                    self.sent = self.sent.checked_sub(le16(pair, 2)).ok_or(Error::WrongCredits)?;
                }
                Ok(None)
            }
            EVENT_HARDWARE => Err(Error::Hardware(body.first().copied().unwrap_or(0))),
            EVENT_LE => match body.split_first() {
                Some((&LE_CONNECTED, rest)) => self.linked(rest),
                Some((&LE_REPORT, rest)) => self.reports(rest),
                Some(_) => Ok(None),
                None => Err(Error::Malformed),
            },
            _ => Ok(None),
        }
    }

    /// Command Complete's return parameters.
    fn answered(&mut self, opcode: u16, rest: &[u8]) -> Result<Option<News>, Error> {
        let (&status, rest) = rest.split_first().ok_or(Error::Malformed)?;
        if status != 0 {
            return match opcode {
                // It connected, or failed to, just before: that event tells.
                LE_CONNECT_CANCEL => Ok(None),
                _ => Err(Error::Refused(status)),
            };
        }
        let exact = |length: usize| if rest.len() == length { Ok(rest) } else { Err(Error::Malformed) };
        match opcode {
            READ_VERSION => {
                let r = exact(8)?;
                self.controller.hci_version = r[0];
                self.controller.manufacturer = le16(r, 4);
            }
            READ_FEATURES => {
                let features = u64::from_le_bytes(exact(8)?.try_into().map_err(|_| Error::Malformed)?);
                if features & FEATURE_LE == 0 {
                    return Err(Error::NoLowEnergy);
                }
            }
            READ_ADDRESS => self.controller.address.copy_from_slice(exact(6)?),
            LE_READ_BUFFERS => {
                let r = exact(3)?;
                (self.controller.acl_length, self.controller.acl_packets) = (le16(r, 0), r[2].into());
            }
            // Asked in case LE shares the classic buffers.
            READ_BUFFERS => {
                let r = exact(7)?;
                if self.controller.acl_length == 0 || self.controller.acl_packets == 0 {
                    (self.controller.acl_length, self.controller.acl_packets) = (le16(r, 0), le16(r, 3));
                }
                if self.controller.acl_length < 27 || self.controller.acl_packets == 0 {
                    return Err(Error::NoBuffers);
                }
            }
            // Turned on it answers here too; only the end is news.
            LE_SCAN_ENABLE => {
                if self.state == State::Scanning && core::mem::replace(&mut self.have, 0) == 0 {
                    // `have` marks the first answer; a scan holds no message.
                    self.have = 1;
                    return Ok(None);
                }
                self.state = State::Idle;
                return Ok(Some(News::ScanEnded));
            }
            _ => {}
        }
        let State::Setup(done) = self.state else { return Ok(None) };
        let Some(&next) = SETUP.get(done + 1) else {
            self.state = State::Idle;
            return Ok(Some(News::Ready));
        };
        self.state = State::Setup(done + 1);
        let own = self.own;
        match next {
            SET_EVENT_MASK => self.order(next, &[&EVENTS.to_le_bytes()]),
            LE_SET_EVENT_MASK => self.order(next, &[&0b11u64.to_le_bytes()]),
            LE_SET_RANDOM_ADDRESS => self.order(next, &[&own]),
            // Active, so names come too, half of every 60 ms, from our
            // random address, everyone welcome.
            LE_SCAN_PARAMETERS => self.order(next, &[&[1, 0x60, 0, 0x30, 0, 1, 0]]),
            _ => self.order(next, &[]),
        }
        Ok(None)
    }

    fn linked(&mut self, body: &[u8]) -> Result<Option<News>, Error> {
        if body.len() != 18 {
            return Err(Error::Malformed);
        }
        if self.state != State::Connecting {
            return Err(Error::WrongConnection);
        }
        if body[0] != 0 {
            self.state = State::Idle;
            return Ok(Some(News::NotConnected(body[0])));
        }
        if body[3] != 0 || (body[4] & 1 != 0, &body[5..11]) != (self.peer.random, &self.peer.bytes[..]) {
            return Err(Error::WrongConnection);
        }
        self.handle = le16(body, 1) & 0xfff;
        self.state = State::Linked;
        self.asked = Asked::Mtu;
        self.att(&[&[ATT_MTU], &(MTU as u16).to_le_bytes()]);
        Ok(None)
    }

    fn reports(&mut self, body: &[u8]) -> Result<Option<News>, Error> {
        let (&count, mut rest) = body.split_first().ok_or(Error::Malformed)?;
        let mut news = None;
        for _ in 0..count {
            let (head, tail) = rest.split_at_checked(9).ok_or(Error::Malformed)?;
            let (data, tail) = tail.split_at_checked(head[8].into()).ok_or(Error::Malformed)?;
            let (&rssi, tail) = tail.split_first().ok_or(Error::Malformed)?;
            rest = tail;
            // Late ones may follow the end of a scan.
            if self.state != State::Scanning || data.len() > 31 {
                continue;
            }
            let mut address = Address { bytes: [0; 6], random: head[1] & 1 != 0 };
            address.bytes.copy_from_slice(&head[2..8]);
            let known = self.found[..self.count].iter().position(|f| f.address == address);
            let at = known.unwrap_or(self.count);
            let Some(entry) = self.found.get_mut(at) else {
                self.overlooked = self.overlooked.saturating_add(1);
                continue;
            };
            let old = *entry;
            if known.is_none() {
                *entry = Found { address, ..Found::default() };
                self.count += 1;
            }
            entry.rssi = rssi as i8;
            // ADV_IND; a scan response (4) says nothing about it.
            entry.connectable |= head[0] == 0;
            advertised(data, entry);
            if known.is_none() || (old.name, old.connectable, old.input) != (entry.name, entry.connectable, entry.input) {
                news = Some(News::Found);
            }
        }
        if rest.is_empty() { Ok(news) } else { Err(Error::Malformed) }
    }

    /// Whether data may be handed over now. A transport keeps no order
    /// between events and data (over USB they have different endpoints), so
    /// a device's first words can overtake the event that says it is there;
    /// the caller keeps them until then.
    pub fn takes_data(&self) -> bool {
        self.state != State::Connecting
    }

    /// One whole ACL packet from the controller.
    pub fn acl(&mut self, packet: &[u8]) -> Result<Option<News>, Error> {
        let (head, body) = packet.split_at_checked(4).ok_or(Error::Malformed)?;
        if body.len() != usize::from(le16(head, 2)) {
            return Err(Error::Malformed);
        }
        match self.state {
            State::Linked if le16(head, 0) & 0xfff == self.handle => {}
            // What was on its way when the link was given up.
            State::Leaving | State::Idle => return Ok(None),
            _ => return Err(Error::WrongConnection),
        }
        match le16(head, 0) >> 12 & 0b11 {
            0b10 if self.have != 0 => return Ok(self.broken("message_cut_short")),
            0b10 => {}
            0b01 if self.have == 0 => return Ok(self.broken("message_without_start")),
            0b01 => {}
            _ => return Err(Error::Malformed),
        }
        let end = self.have + body.len();
        let Some(room) = self.message.get_mut(self.have..end) else { return Ok(self.broken("message_too_long")) };
        room.copy_from_slice(body);
        self.have = end;
        if end < 4 {
            return Ok(if end == 0 { self.broken("empty_message") } else { None });
        }
        let length = usize::from(le16(&self.message, 0));
        if length > MTU || end > 4 + length {
            return Ok(self.broken("message_too_long"));
        }
        if end < 4 + length {
            return Ok(None);
        }
        self.have = 0;
        let (channel, message) = (le16(&self.message, 2), self.message);
        let message = &message[4..4 + length];
        Ok(match channel {
            CID_ATT => self.attribute(message),
            CID_SIGNAL => self.signal(message),
            // Security Request and the rest: pairing is not supported. Its
            // own Pairing Failed is not answered.
            CID_SECURITY => {
                if message.first() != Some(&0x05) {
                    self.send(CID_SECURITY, &[&[0x05, 0x05]]);
                }
                None
            }
            _ => None,
        })
    }

    fn broken(&mut self, rule: &'static str) -> Option<News> {
        self.refuse(rule);
        None
    }

    fn signal(&mut self, message: &[u8]) -> Option<News> {
        let Some((&[code, id, low, high], body)) = message.split_first_chunk() else { return self.broken("bad_signal") };
        if id == 0 || body.len() != usize::from(u16::from_le_bytes([low, high])) {
            return self.broken("bad_signal");
        }
        match code {
            // Connection Parameter Update Request: rejected, ours stay.
            0x12 => self.send(CID_SIGNAL, &[&[0x13, id, 2, 0, 1, 0]]),
            // Answers to requests we never make.
            0x01 | 0x13 | 0x15 => {}
            _ => self.send(CID_SIGNAL, &[&[0x01, id, 2, 0, 0, 0]]),
        }
        None
    }

    fn attribute(&mut self, message: &[u8]) -> Option<News> {
        let Some((&code, body)) = message.split_first() else { return self.broken("empty_attribute_message") };
        match (code, self.asked) {
            (ATT_ERROR, asked) => {
                let &[request, _, _, why] = body else { return self.broken("bad_attribute_error") };
                let expected = match asked {
                    Asked::Mtu => ATT_MTU,
                    Asked::Services(_) => ATT_READ_BY_GROUP,
                    Asked::Value => ATT_READ_BY_TYPE,
                    Asked::Nothing => return self.broken("answer_without_question"),
                };
                if request != expected {
                    return self.broken("answer_to_other_question");
                }
                self.asked = Asked::Nothing;
                match (asked, why) {
                    (Asked::Mtu, ATT_NOT_SUPPORTED) => Some(News::Connected),
                    (Asked::Services(_), ATT_NOT_FOUND) => Some(News::Services),
                    (Asked::Value, why) => Some(News::Read(Err(match why {
                        // Authentication, authorization, key size, encryption.
                        0x05 | 0x08 | 0x0c | 0x0f => Unread::NeedsPairing,
                        ATT_NOT_FOUND => Unread::NotThere,
                        other => Unread::Other(other),
                    }))),
                    _ => self.broken("question_refused"),
                }
            }
            (0x03, Asked::Mtu) => match body {
                &[low, high] if usize::from(u16::from_le_bytes([low, high])) >= DEFAULT_MTU => {
                    self.asked = Asked::Nothing;
                    Some(News::Connected)
                }
                _ => self.broken("bad_mtu"),
            },
            (0x11, Asked::Services(from)) => {
                let Some((&each, list)) = body.split_first() else { return self.broken("bad_service_list") };
                if !matches!(each, 6 | 20) || list.is_empty() || list.len() % usize::from(each) != 0 {
                    return self.broken("bad_service_list");
                }
                // Each answer must go on past the last, or it never ends.
                let mut next = from;
                for service in list.chunks_exact(each.into()) {
                    let (start, end) = (le16(service, 0), le16(service, 2));
                    if start < next || end < start {
                        return self.broken("services_out_of_order");
                    }
                    if each == 6 && let Some(slot) = self.services.get_mut(self.service_count) {
                        *slot = le16(service, 4);
                        self.service_count += 1;
                    }
                    if end == 0xffff {
                        self.asked = Asked::Nothing;
                        return Some(News::Services);
                    }
                    next = end + 1;
                }
                self.ask_services(next);
                None
            }
            (0x09, Asked::Value) => {
                let Some((&each, list)) = body.split_first() else { return self.broken("bad_value_list") };
                let each = usize::from(each);
                if each < 2 || list.is_empty() || list.len() % each != 0 {
                    return self.broken("bad_value_list");
                }
                self.value_len = each - 2;
                self.value[..each - 2].copy_from_slice(&list[2..each]);
                self.asked = Asked::Nothing;
                Some(News::Read(Ok(())))
            }
            (ATT_INDICATION, _) => {
                self.att(&[&[ATT_CONFIRM]]);
                None
            }
            // Its MTU request; ours went first, but the answer is owed.
            (ATT_MTU, _) => {
                self.att(&[&[0x03], &(MTU as u16).to_le_bytes()]);
                None
            }
            // Requests are even, below the command bit: this host has no
            // attributes to give.
            (request, _) if request & 0x41 == 0 && request != ATT_CONFIRM => {
                self.att(&[&[ATT_ERROR, request, 0, 0, ATT_NOT_SUPPORTED]]);
                None
            }
            // Notifications, commands and a confirmation nobody waits for.
            (0x1b | 0x23 | ATT_CONFIRM, _) => None,
            (command, _) if command & 0x40 != 0 => None,
            _ => self.broken("answer_without_question"),
        }
    }
}

/// Take what is known from advertising data into `entry`; a structure that
/// does not fit ends it.
fn advertised(mut data: &[u8], entry: &mut Found) {
    while let Some((&length, rest)) = data.split_first() {
        let Some((field, rest)) = rest.split_at_checked(length.into()) else { return };
        data = rest;
        let Some((&kind, value)) = field.split_first() else { return };
        match kind {
            // The complete name, or a short one if there is none yet.
            0x09 => entry.name = Name::new(value),
            0x08 if entry.name.len == 0 => entry.name = Name::new(value),
            0x02 | 0x03 => entry.input |= value.chunks_exact(2).any(|uuid| le16(uuid, 0) == SERVICE_HID),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PEER: Address = Address { bytes: [1, 2, 3, 4, 5, 0xc6], random: true };
    const HANDLE: u16 = 0x40;

    fn event(code: u8, body: &[u8]) -> Vec<u8> { [&[code, body.len() as u8], body].concat() }
    fn complete(opcode: u16, body: &[u8]) -> Vec<u8> { event(EVENT_COMPLETE, &[&[1], &opcode.to_le_bytes()[..], body].concat()) }
    fn status(opcode: u16, status: u8) -> Vec<u8> { event(EVENT_STATUS, &[&[status, 1], &opcode.to_le_bytes()[..]].concat()) }
    fn acl(start: bool, body: &[u8]) -> Vec<u8> {
        [&(HANDLE | if start { 2 } else { 1 } << 12).to_le_bytes()[..], &(body.len() as u16).to_le_bytes(), body].concat()
    }
    fn message(channel: u16, body: &[u8]) -> Vec<u8> {
        [&(body.len() as u16).to_le_bytes()[..], &channel.to_le_bytes(), body].concat()
    }
    fn sent(count: u16) -> Vec<u8> { event(EVENT_SENT, &[&[1], &HANDLE.to_le_bytes()[..], &count.to_le_bytes()].concat()) }

    fn answer(opcode: u16) -> Vec<u8> {
        let body: &[u8] = match opcode {
            READ_VERSION => &[0, 12, 0, 0, 12, 0x5d, 0, 1, 2],
            READ_FEATURES => &[0, 0, 0, 0, 0, 0x40, 0, 0, 0],
            READ_ADDRESS => &[0, 6, 5, 4, 3, 2, 1],
            LE_READ_BUFFERS => &[0, 27, 0, 3],
            READ_BUFFERS => &[0, 0xfd, 3, 64, 8, 0, 1, 0],
            _ => &[0],
        };
        complete(opcode, body)
    }

    /// Run the set-up, with `change` able to alter an answer.
    fn set_up(change: impl Fn(u16) -> Option<Vec<u8>>) -> Result<(Host, Vec<u16>), Error> {
        let mut host = Host::new([0xff; 6]);
        let mut orders = vec![];
        loop {
            let packet = host.next().expect("a command");
            assert_eq!((packet.kind, packet.bytes().len()), (Kind::Command, 3 + usize::from(packet.bytes()[2])));
            assert_eq!(host.next(), None, "one command at a time");
            let opcode = le16(packet.bytes(), 0);
            orders.push(opcode);
            if host.event(&change(opcode).unwrap_or(answer(opcode)))? == Some(News::Ready) {
                return Ok((host, orders));
            }
        }
    }

    fn ready() -> Host { set_up(|_| None).unwrap().0 }

    fn connection(status: u8) -> Vec<u8> {
        event(EVENT_LE, &[&[1, status], &HANDLE.to_le_bytes()[..], &[0, 1], &PEER.bytes, &[24, 0, 0, 0, 0x90, 1, 0]].concat())
    }

    fn connected() -> Host {
        let mut host = ready();
        host.connect(PEER).unwrap();
        assert_eq!(host.next().unwrap().bytes().len(), 3 + 25);
        assert_eq!(host.event(&status(LE_CONNECT, 0)), Ok(None));
        assert!(!host.takes_data());
        assert_eq!(host.event(&connection(0)), Ok(None));
        assert!(host.takes_data());
        assert_eq!(host.next().unwrap().bytes(), acl_out(&message(CID_ATT, &[2, 128, 0])));
        assert_eq!(host.event(&sent(1)), Ok(None));
        assert_eq!(host.acl(&acl(true, &message(CID_ATT, &[3, 0, 2]))), Ok(Some(News::Connected)));
        host
    }
    fn acl_out(body: &[u8]) -> Vec<u8> { [&HANDLE.to_le_bytes()[..], &(body.len() as u16).to_le_bytes(), body].concat() }

    #[test]
    fn packets_are_put_together_from_pieces() {
        let whole = event(0x3e, &[7; 40]);
        let mut events = Assembler::events();
        for piece in whole.chunks(16).take(2) { assert_eq!(events.push(piece), Ok(false)); }
        assert_eq!(events.push(&whole[32..]), Ok(true));
        assert_eq!(events.packet(), whole);
        // The next starts anew; one byte at a time works too.
        for (i, byte) in whole.iter().enumerate() { assert_eq!(events.push(&[*byte]), Ok(i + 1 == whole.len())); }
        assert_eq!(events.packet(), whole);
        assert_eq!(events.push(&[0x0e, 1, 0, 0]), Err(Error::Malformed));
        let mut data = Assembler::acl();
        assert_eq!(data.push(&acl(true, &[9; 255])), Ok(true));
        assert_eq!(data.push(&[0x40, 0x20, 0, 1]), Err(Error::Malformed));
        assert_eq!(Assembler::acl().push(&[0; ACL_MAX + 1]), Err(Error::Malformed));
    }

    #[test]
    fn the_controller_is_set_up_in_order_and_our_address_is_private() {
        let (host, orders) = set_up(|_| None).unwrap();
        assert_eq!(orders, SETUP);
        assert_eq!(host.controller, Controller { address: [6, 5, 4, 3, 2, 1], hci_version: 12, manufacturer: 0x5d, acl_length: 27, acl_packets: 3 });
        for random in [[0; 6], [0xff; 6], [1, 2, 3, 4, 5, 0xc6]] {
            let own = Host::new(random).own;
            assert_eq!(own[5] >> 6, 0);
            assert!(own != [0; 6] && own != [0xff, 0xff, 0xff, 0xff, 0xff, 0x3f]);
        }
        // LE without buffers of its own shares the classic ones.
        let shared = set_up(|o| (o == LE_READ_BUFFERS).then(|| complete(o, &[0, 0, 0, 0]))).unwrap().0;
        assert_eq!((shared.controller.acl_length, shared.controller.acl_packets), (1021, 8));
    }

    #[test]
    fn a_controller_that_cannot_be_used_or_breaks_rules_is_refused() {
        let refused = |at: u16, body: &[u8]| set_up(|o| (o == at).then(|| complete(o, body))).err().unwrap();
        assert_eq!(refused(RESET, &[0x0c]), Error::Refused(0x0c));
        assert_eq!(refused(READ_FEATURES, &[0; 9]), Error::NoLowEnergy);
        assert_eq!(refused(READ_ADDRESS, &[0; 6]), Error::Malformed);
        assert_eq!(refused(READ_VERSION, &[]), Error::Malformed);
        assert_eq!(refused(LE_READ_BUFFERS, &[0, 26, 0, 3]), Error::NoBuffers);
        let mut host = ready();
        assert_eq!(host.event(&complete(RESET, &[0])), Err(Error::UnexpectedAnswer));
        assert_eq!(host.event(&[0x0e]), Err(Error::Malformed));
        assert_eq!(host.event(&[0x0e, 9, 1]), Err(Error::Malformed));
        assert_eq!(host.event(&event(EVENT_HARDWARE, &[3])), Err(Error::Hardware(3)));
        assert_eq!(host.event(&connection(0)), Err(Error::WrongConnection));
        assert_eq!(host.event(&sent(1)), Err(Error::WrongConnection));
        assert_eq!(host.event(&event(EVENT_DISCONNECTED, &[0, 0x40, 0, 8])), Err(Error::WrongConnection));
        assert_eq!(host.event(&event(0x99, &[1, 2])), Ok(None), "events of no interest");
    }

    #[test]
    fn a_controller_without_room_gets_no_command() {
        let mut host = ready();
        host.scan().unwrap();
        host.event(&event(EVENT_COMPLETE, &[0, 0, 0])).unwrap();
        assert_eq!(host.next(), None);
        host.event(&event(EVENT_COMPLETE, &[1, 0, 0])).unwrap();
        assert_eq!(host.next().unwrap().bytes(), [0x0c, 0x20, 2, 1, 1]);
    }

    fn report(kind: u8, address: u8, data: &[u8]) -> Vec<u8> {
        event(EVENT_LE, &[&[2, 1, kind, 1, address, 0, 0, 0, 0, 0xc0, data.len() as u8], data, &[(-60i8) as u8]].concat())
    }
    fn scanning() -> Host {
        let mut host = ready();
        host.scan().unwrap();
        host.next().unwrap();
        assert_eq!(host.event(&answer(LE_SCAN_ENABLE)), Ok(None));
        host
    }

    #[test]
    fn a_scan_lists_each_device_once_with_what_it_said() {
        let mut host = scanning();
        assert_eq!(host.event(&report(0, 1, &[2, 1, 6, 3, 3, 0x12, 0x18])), Ok(Some(News::Found)));
        assert_eq!(host.event(&report(0, 1, &[2, 1, 6])), Ok(None), "nothing new");
        assert_eq!(host.event(&report(4, 1, &[4, 9, b'K', b'e', b'y'])), Ok(Some(News::Found)));
        assert_eq!(host.event(&report(3, 2, &[4, 8, b'a', 0x1b, b'[', 9, 9, b'x'])), Ok(Some(News::Found)));
        let [keys, beacon] = host.found() else { panic!() };
        assert_eq!((keys.name.as_str(), keys.connectable, keys.input, keys.rssi), ("Key", true, true, -60));
        assert_eq!((beacon.name.as_str(), beacon.connectable, beacon.input), ("a?[", false, false));
        assert_eq!(host.connect(PEER), Err(Error::Busy));
        host.stop_scan().unwrap();
        assert_eq!(host.next().unwrap().bytes(), [0x0c, 0x20, 2, 0, 0]);
        assert_eq!(host.event(&answer(LE_SCAN_ENABLE)), Ok(Some(News::ScanEnded)));
        assert_eq!(host.event(&report(0, 9, &[])), Ok(None), "a late report");
        assert_eq!(host.found().len(), 2);
        host.scan().unwrap();
        host.next().unwrap();
        assert_eq!(host.event(&answer(LE_SCAN_ENABLE)), Ok(None), "a second scan starts like the first");
    }

    #[test]
    fn a_crowd_is_counted_and_malformed_reports_are_errors() {
        let mut host = scanning();
        for n in 0..20 { host.event(&report(0, n, &[])).unwrap(); }
        assert_eq!((host.found().len(), host.overlooked), (FOUND_MAX, 4));
        for cut in 1..11 {
            let mut bad = report(0, 1, &[2, 1, 6]);
            bad.truncate(bad.len() - cut);
            bad[1] -= cut as u8;
            assert_eq!(host.event(&bad), Err(Error::Malformed), "{cut}");
        }
        let long = report(0, 50, &[0xff; 40]);
        assert_eq!(host.event(&long), Ok(None), "more than advertising can hold");
    }

    #[test]
    fn names_are_bounded_text() {
        assert_eq!(Name::new("Kulaklık".as_bytes()).as_str(), "Kulaklık");
        assert_eq!(Name::new(&[b'a', 0xff, b'b']).as_str(), "a");
        assert_eq!(Name::new("é".repeat(20).as_bytes()).as_str(), "é".repeat(15));
        assert_eq!(Name::new(&[b'x'; 31]).as_str().len(), NAME_MAX);
        assert_eq!(Name::new(b"\r\n\x9b\x1b]0;").as_str(), "??");
    }

    #[test]
    fn a_failed_or_cancelled_connection_leaves_the_host_idle() {
        let mut host = ready();
        host.connect(PEER).unwrap();
        host.next().unwrap();
        assert_eq!(host.event(&status(LE_CONNECT, 0x0c)), Ok(Some(News::NotConnected(0x0c))));
        host.connect(PEER).unwrap();
        host.next().unwrap();
        host.event(&status(LE_CONNECT, 0)).unwrap();
        host.cancel().unwrap();
        assert_eq!(host.next().unwrap().bytes(), [0x0e, 0x20, 0]);
        assert_eq!(host.event(&answer(LE_CONNECT_CANCEL)), Ok(None));
        assert_eq!(host.event(&connection(2)), Ok(Some(News::NotConnected(2))));
        assert_eq!(host.scan(), Ok(()));
        // Another device than the one asked for.
        let mut host = ready();
        host.connect(Address { random: false, ..PEER }).unwrap();
        host.next().unwrap();
        host.event(&status(LE_CONNECT, 0)).unwrap();
        assert_eq!(host.event(&connection(0)), Err(Error::WrongConnection));
    }

    #[test]
    fn services_and_values_are_read_across_fragments() {
        let mut host = connected();
        host.discover().unwrap();
        assert_eq!(host.read(DEVICE_NAME), Err(Error::Busy));
        assert_eq!(host.next().unwrap().bytes(), acl_out(&message(CID_ATT, &[0x10, 1, 0, 0xff, 0xff, 0, 0x28])));
        let list = message(CID_ATT, &[0x11, 6, 1, 0, 5, 0, 0, 0x18, 6, 0, 9, 0, 0x0f, 0x18]);
        assert_eq!(host.acl(&acl(true, &list[..3])), Ok(None));
        assert_eq!(host.acl(&acl(false, &list[3..10])), Ok(None));
        assert_eq!(host.acl(&acl(false, &list[10..])), Ok(None));
        assert_eq!(host.next().unwrap().bytes(), acl_out(&message(CID_ATT, &[0x10, 10, 0, 0xff, 0xff, 0, 0x28])));
        assert_eq!(host.acl(&acl(true, &message(CID_ATT, &[1, 0x10, 10, 0, 0x0a]))), Ok(Some(News::Services)));
        assert_eq!(host.services(), [0x1800, 0x180f]);
        host.read(BATTERY_LEVEL).unwrap();
        assert_eq!(host.acl(&acl(true, &message(CID_ATT, &[9, 3, 8, 0, 87]))), Ok(Some(News::Read(Ok(())))));
        assert_eq!(host.value(), [87]);
        for (code, why) in [(5, Unread::NeedsPairing), (15, Unread::NeedsPairing), (10, Unread::NotThere), (14, Unread::Other(14))] {
            host.read(HID_INFORMATION).unwrap();
            while host.next().is_some() { host.event(&sent(1)).unwrap(); }
            assert_eq!(host.acl(&acl(true, &message(CID_ATT, &[1, 8, 1, 0, code]))), Ok(Some(News::Read(Err(why)))));
            assert!(host.value().is_empty());
        }
    }

    #[test]
    fn no_more_is_sent_than_the_controller_has_room_for() {
        let mut host = connected();
        for _ in 0..4 { host.acl(&acl(true, &message(CID_ATT, &[ATT_INDICATION, 1, 0, 5]))).unwrap(); }
        for _ in 0..3 { assert_eq!(host.next().unwrap().bytes(), acl_out(&message(CID_ATT, &[ATT_CONFIRM]))); }
        assert_eq!(host.next(), None);
        host.event(&sent(2)).unwrap();
        assert!(host.next().is_some());
        assert_eq!(host.event(&sent(3)), Err(Error::WrongCredits));
        // A peer that keeps asking while nothing gets out is left.
        let mut host = connected();
        for _ in 0..9 { host.acl(&acl(true, &message(CID_ATT, &[ATT_INDICATION, 1, 0, 5]))).unwrap(); }
        assert_eq!((host.fault, host.queued), (Some("peer_floods"), 0));
    }

    #[test]
    fn what_the_peer_asks_is_answered_and_pairing_refused() {
        for (channel, asks, answer) in [
            (CID_ATT, &[2, 23, 0][..], Some(&[3, 128, 0][..])),
            (CID_ATT, &[0x0a, 1, 0], Some(&[1, 0x0a, 0, 0, 6])),
            (CID_ATT, &[0x52, 1, 0, 9], None),
            (CID_ATT, &[0x1b, 1, 0, 9], None),
            (CID_SIGNAL, &[0x12, 7, 8, 0, 6, 0, 6, 0, 0, 0, 100, 0], Some(&[0x13, 7, 2, 0, 1, 0])),
            (CID_SIGNAL, &[0x14, 8, 0, 0], Some(&[1, 8, 2, 0, 0, 0])),
            (CID_SECURITY, &[0x0b, 1], Some(&[5, 5])),
            (CID_SECURITY, &[5, 3], None),
            (0x40, &[1, 2, 3], None),
        ] {
            let mut host = connected();
            assert_eq!(host.acl(&acl(true, &message(channel, asks))), Ok(None));
            assert_eq!(host.next().map(|p| p.bytes().to_vec()), answer.map(|a| acl_out(&message(channel, a))), "{asks:x?}");
            assert_eq!((host.state, host.fault), (State::Linked, None));
        }
    }

    #[test]
    fn a_peer_that_breaks_a_rule_is_disconnected() {
        let left = |host: &mut Host, rule: &str| {
            assert_eq!(host.fault, Some(rule));
            assert_eq!(host.next().unwrap().bytes(), [0x06, 0x04, 3, 0x40, 0, 0x13]);
            assert_eq!(host.event(&status(DISCONNECT, 0)), Ok(None));
            assert_eq!(host.acl(&acl(true, &[1])), Ok(None), "nothing more is taken from it");
            assert_eq!(host.event(&event(EVENT_DISCONNECTED, &[0, 0x40, 0, 0x16])), Ok(Some(News::Disconnected(0x16))));
            assert_eq!(host.connect(PEER), Ok(()));
        };
        for (rule, pieces) in [
            ("message_without_start", vec![acl(false, &[1])]),
            ("message_cut_short", vec![acl(true, &[9, 0, 4]), acl(true, &[1])]),
            ("empty_message", vec![acl(true, &[])]),
            ("message_too_long", vec![acl(true, &[1, 0, 4, 0, 1, 2])]),
            ("message_too_long", vec![acl(true, &message(4, &[0; 200])[..100])]),
            ("empty_attribute_message", vec![acl(true, &message(4, &[]))]),
            ("answer_without_question", vec![acl(true, &message(4, &[9, 3, 1, 0, 1]))]),
            ("answer_without_question", vec![acl(true, &message(4, &[1, 8, 0, 0, 5]))]),
            ("bad_attribute_error", vec![acl(true, &message(4, &[1, 8]))]),
            ("bad_signal", vec![acl(true, &message(5, &[0x12, 0, 0, 0]))]),
            ("bad_signal", vec![acl(true, &message(5, &[0x12, 1, 9, 0, 0]))]),
        ] {
            let mut host = connected();
            for piece in pieces { assert_eq!(host.acl(&piece), Ok(None)); }
            left(&mut host, rule);
        }
        for (rule, list) in [
            ("services_out_of_order", &[0x11, 6, 0, 0, 5, 0, 0, 0x18][..]),
            ("services_out_of_order", &[0x11, 6, 5, 0, 4, 0, 0, 0x18]),
            ("bad_service_list", &[0x11, 6, 1, 0, 5]),
            ("bad_service_list", &[0x11, 0]),
            ("bad_service_list", &[0x11, 7, 1, 0, 5, 0, 0, 0x18, 1]),
            ("answer_to_other_question", &[1, 8, 0, 0, 10]),
            ("question_refused", &[1, 0x10, 0, 0, 5]),
        ] {
            let mut host = connected();
            host.discover().unwrap();
            host.next().unwrap();
            assert_eq!(host.acl(&acl(true, &message(4, list))), Ok(None));
            left(&mut host, rule);
        }
    }

    #[test]
    fn a_service_list_that_never_ends_ends() {
        let mut host = connected();
        host.discover().unwrap();
        for n in 1..=40u8 {
            host.next().unwrap();
            host.event(&sent(1)).unwrap();
            assert_eq!(host.acl(&acl(true, &message(4, &[0x11, 6, n, 0, n, 0, n, 0x18]))), Ok(None));
        }
        assert_eq!(host.services().len(), SERVICES_MAX);
        assert_eq!(host.acl(&acl(true, &message(4, &[0x11, 6, 41, 0, 0xff, 0xff, 1, 0x18]))), Ok(Some(News::Services)));
    }

    #[test]
    fn no_packet_panics() {
        // Every host state against pseudo-random packets.
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut byte = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 32) as u8 };
        for round in 0..60_000 {
            let mut host = match round % 4 { 0 => ready(), 1 => scanning(), _ => connected() };
            if round % 4 == 2 { host.discover().unwrap(); }
            if round % 4 == 3 { host.read(DEVICE_NAME).unwrap(); }
            for _ in 0..4 {
                let body: Vec<u8> = (0..byte() % 40).map(|_| byte()).collect();
                let result = if byte() & 1 == 0 {
                    let code = [EVENT_COMPLETE, EVENT_STATUS, EVENT_DISCONNECTED, EVENT_SENT, EVENT_LE][usize::from(byte()) % 5];
                    host.event(&event(code, &body))
                } else {
                    host.acl(&acl(byte() & 3 != 0, &if byte() & 3 == 0 { body } else { message(4 + u16::from(byte() % 3), &body) }))
                };
                if result.is_err() { break; }
                while host.next().is_some() {}
            }
        }
    }
}
