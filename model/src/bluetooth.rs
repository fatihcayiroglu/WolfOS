//! A Bluetooth Low Energy host: HCI, the fixed L2CAP channels and an ATT
//! client. It finds devices, connects to a few, lists their services, reads
//! what they let anyone read, and hears what is typed on them.
//!
//! Pure logic: packets in, packets out. The caller moves them over its
//! transport and keeps the clock. Neither side is trusted. A controller that
//! breaks HCI's rules is an `Error`, after which it must be reset; a peer that
//! breaks L2CAP's or ATT's is disconnected and leaves its reason in `fault`.
//!
//! Input comes only over an encrypted link, from devices the user paired
//! (`pairing`, `gatt_input`). A device nobody pairs is refused when it asks,
//! and a value that needs encryption stays unread.
//!
//! Numbers are from the Bluetooth Core Specification 5.4: volume 4 part E
//! (HCI), volume 3 parts A (L2CAP), F (ATT), G (GATT) and H (SMP).

use crate::gatt_input;
use crate::pairing::{self, Bond, Cipher, Failure, Pairing, Step};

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
const LE_ENCRYPT: u16 = opcode(8, 0x19);
const LE_READ_PUBLIC_KEY: u16 = opcode(8, 0x25);
const LE_SHARE_SECRET: u16 = opcode(8, 0x26);

/// Scan parameters: active, so names come too, half of every 60 ms, from our
/// random address, everyone welcome.
const SCAN_ACTIVE: [u8; 7] = [1, 0x60, 0, 0x30, 0, 1, 0];
/// Only listening, 30 of every 160 ms.
const SCAN_QUIET: [u8; 7] = [0, 0, 1, 0x30, 0, 1, 0];

const EVENT_DISCONNECTED: u8 = 0x05;
const EVENT_ENCRYPTION: u8 = 0x08;
const EVENT_COMPLETE: u8 = 0x0e;
const EVENT_STATUS: u8 = 0x0f;
const EVENT_HARDWARE: u8 = 0x10;
const EVENT_SENT: u8 = 0x13;
const EVENT_LE: u8 = 0x3e;
const LE_CONNECTED: u8 = 0x01;
const LE_REPORT: u8 = 0x02;
const LE_PUBLIC_KEY: u8 = 0x08;
const LE_SECRET: u8 = 0x09;
/// Disconnection Complete, Encryption Change, Hardware Error and LE Meta; the
/// answers to commands and Number Of Completed Packets cannot be masked.
const EVENTS: u64 = 1 << 4 | 1 << 7 | 1 << 15 | 1 << 61;
/// Connections, advertising, and the two about keys.
const LE_EVENTS: u64 = 1 << 0 | 1 << 1 | 1 << 7 | 1 << 8;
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
const ATT_NOTIFICATION: u8 = 0x1b;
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

    /// Whether a packet was begun and is not whole.
    pub fn is_amid(&self) -> bool {
        self.len != 0 && self.whole() != Some(self.len)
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

/// The longest packet given to it: a device's public key in a command.
pub const PACKET_MAX: usize = 3 + 64;

/// One packet for the controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Packet {
    pub kind: Kind,
    bytes: [u8; PACKET_MAX],
    len: usize,
}

impl Packet {
    const EMPTY: Self = Self { kind: Kind::Command, bytes: [0; PACKET_MAX], len: 0 };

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
    pub const EMPTY: Self = Self { bytes: [0; NAME_MAX], len: 0 };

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

    /// The name, or a word for a device that told none.
    pub fn shown(&self) -> &str {
        if self.len == 0 { "a device without a name" } else { self.as_str() }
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

impl Found {
    const EMPTY: Self = Self {
        address: Address { bytes: [0; 6], random: false }, name: Name::EMPTY,
        connectable: false, rssi: 0, input: false,
    };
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

/// What a packet changed, for the caller. All but the first three are about
/// the device `Host::at` names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum News {
    /// The controller can scan and connect.
    Ready,
    /// `found` has a new device, or more about one.
    Found,
    ScanEnded,
    /// While watching: `heard` has who can be connected to.
    Heard,
    Connected,
    /// No connection was made: HCI's error code.
    NotConnected(u8),
    /// `services` is complete.
    Services,
    /// `value` holds the value asked for, or here is why not.
    Read(Result<(), Unread>),
    /// The link is gone: HCI's reason.
    Disconnected(u8),
    /// `secure` has something to work out.
    Security,
    /// Show it, for the device to be typed on.
    Passkey(u32),
    Paired(Bond),
    NotPaired(Failure),
    /// The link is encrypted with the key of a device that was paired.
    Encrypted,
    /// It would not be: HCI's error code. The device may have forgotten us.
    NotEncrypted(u8),
    /// `input_map` explains what is going to come.
    InputReady,
    InputFailed(&'static str),
    /// `value` holds one report, its number first where the map has them.
    Input,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Free,
    Connecting,
    Linked,
    /// Disconnect was asked for.
    Leaving,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Scan {
    Off,
    /// The first answer says it has begun, the second that it has ended.
    Asked { watch: bool },
    On { watch: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Asked {
    Nothing,
    Mtu,
    /// Services from this handle on.
    Services(u16),
    Value,
    Input,
}

const SETUP: [u16; 10] = [
    RESET, READ_VERSION, READ_FEATURES, READ_ADDRESS, SET_EVENT_MASK, LE_SET_EVENT_MASK, LE_READ_BUFFERS,
    READ_BUFFERS, LE_SET_RANDOM_ADDRESS, LE_SCAN_PARAMETERS,
];

/// Devices connected to at once.
pub const LINKS: usize = 3;
/// Commands waiting: one of the caller's with what it needs first, and for
/// each link one to encrypt and one to end it.
const COMMANDS: usize = 3 + 2 * LINKS;

/// One L2CAP message on its way out.
#[derive(Clone, Copy)]
struct Outgoing {
    bytes: [u8; 4 + pairing::MESSAGE_MAX],
    len: usize,
}

impl Outgoing {
    const EMPTY: Self = Self { bytes: [0; 4 + pairing::MESSAGE_MAX], len: 0 };
}

/// One device, connected to or being connected to.
struct Link {
    state: State,
    handle: u16,
    peer: Address,
    /// The lasting address it was connected to from.
    ours: Option<[u8; 6]>,
    answers: [Outgoing; 8],
    queued: usize,
    /// How much of the first of them has gone out.
    gone: usize,
    /// ACL packets with the controller.
    sent: u16,
    asked: Asked,
    message: [u8; 4 + MTU],
    have: usize,
    /// The longest attribute message both sides take.
    mtu: usize,
    services: [u16; SERVICES_MAX],
    /// The first and last handle of each.
    ranges: [(u16, u16); SERVICES_MAX],
    service_count: usize,
    value: [u8; MTU],
    value_len: usize,
    /// Encrypted, with a key from Secure Connections.
    secure: bool,
    input: Option<gatt_input::Client>,
    /// The rule it broke.
    fault: Option<&'static str>,
}

impl Link {
    const FREE: Self = Self {
        state: State::Free, handle: 0, peer: Address { bytes: [0; 6], random: false }, ours: None,
        answers: [Outgoing::EMPTY; 8], queued: 0, gone: 0, sent: 0, asked: Asked::Nothing,
        message: [0; 4 + MTU], have: 0, mtu: DEFAULT_MTU, services: [0; SERVICES_MAX],
        ranges: [(0, 0); SERVICES_MAX], service_count: 0, value: [0; MTU], value_len: 0, secure: false,
        input: None, fault: None,
    };

    fn there(&self) -> bool {
        matches!(self.state, State::Linked | State::Leaving)
    }
}

/// Where the one pairing at a time is.
enum Bonding {
    None,
    /// For the controller's new key.
    Key { link: usize, passkey: u32 },
    On { link: usize, pairing: Pairing },
}

/// What waits for `secure`.
#[derive(Clone, Copy)]
enum Pending {
    Nothing,
    /// The message of the link that is paired with, this long.
    Message(usize),
    Secret(Option<[u8; 32]>),
}

pub struct Host {
    /// The next command of `SETUP` to be answered, until all were.
    setup: Option<usize>,
    /// Our address on air while looking for devices: random, so the
    /// controller's own is never sent.
    own: [u8; 6],
    /// The one devices that were paired know us by, and which is set now.
    lasting: Option<[u8; 6]>,
    on_air: [u8; 6],
    pub controller: Controller,
    commands: [Packet; COMMANDS],
    ordered: usize,
    /// The command sent and not answered yet.
    waiting: Option<u16>,
    /// Whether the controller takes another command.
    ready: bool,
    scan: Scan,
    /// The scan parameters the controller has are those of `watch`.
    watchful: bool,
    found: [Found; FOUND_MAX],
    count: usize,
    /// Devices the list had no room for.
    pub overlooked: u32,
    heard: [Address; 4],
    heard_count: usize,
    links: [Link; LINKS],
    /// The link that news, questions and answers are about.
    pub at: usize,
    bonding: Bonding,
    pending: Pending,
}

impl Host {
    /// A host for a controller just plugged in. `random` makes the address it
    /// uses on air: a non-resolvable private one, new each time.
    pub fn new(random: [u8; 6]) -> Self {
        let mut host = Self::OFF;
        host.begin(random);
        host
    }

    /// One without a controller, for a static; `begin` starts it.
    pub const OFF: Self = Self {
        setup: Some(0),
        own: [0; 6],
        lasting: None,
        on_air: [0; 6],
        controller: Controller { address: [0; 6], hci_version: 0, manufacturer: 0, acl_length: 0, acl_packets: 0 },
        commands: [Packet::EMPTY; COMMANDS],
        ordered: 0,
        waiting: None,
        ready: true,
        scan: Scan::Off,
        watchful: false,
        found: [Found::EMPTY; FOUND_MAX],
        count: 0,
        overlooked: 0,
        heard: [Address { bytes: [0; 6], random: false }; 4],
        heard_count: 0,
        links: [Link::FREE; LINKS],
        at: 0,
        bonding: Bonding::None,
        pending: Pending::Nothing,
    };

    /// Begin on one that is `OFF`.
    pub fn begin(&mut self, random: [u8; 6]) {
        self.own = random;
        self.own[5] &= 0x3f;
        // Neither all zeros nor all ones is allowed.
        if self.own[..5].iter().all(|&b| b == self.own[0]) {
            self.own[0] ^= 0x5a;
        }
        self.on_air = self.own;
        self.order(RESET, &[]);
    }

    /// Connect from this address, which devices that are paired know us by,
    /// from now on. It is a static random one: its two highest bits are set.
    pub fn known_as(&mut self, mut address: [u8; 6]) {
        address[5] |= 0xc0;
        self.lasting = Some(address);
    }

    pub fn found(&self) -> &[Found] {
        &self.found[..self.count]
    }

    /// Who can be connected to, by the last `News::Heard`.
    pub fn heard(&self) -> &[Address] {
        &self.heard[..self.heard_count]
    }

    fn link(&self) -> &Link {
        &self.links[self.at]
    }

    fn link_mut(&mut self) -> &mut Link {
        &mut self.links[self.at]
    }

    /// The device connected to, or being connected to.
    pub fn peer(&self) -> Address {
        self.link().peer
    }

    /// The primary services with 16-bit names.
    pub fn services(&self) -> &[u16] {
        &self.link().services[..self.link().service_count]
    }

    pub fn value(&self) -> &[u8] {
        &self.link().value[..self.link().value_len]
    }

    /// The rule the device broke that was left for it.
    pub fn fault(&self) -> Option<&'static str> {
        self.link().fault
    }

    /// The report descriptor of its input service.
    pub fn input_map(&self) -> &[u8] {
        self.link().input.as_ref().map_or(&[], gatt_input::Client::map)
    }

    /// The link with this device, if there is one.
    pub fn link_to(&self, peer: Address) -> Option<usize> {
        self.links.iter().position(|link| link.state != State::Free && link.peer == peer)
    }

    pub fn has_room(&self) -> bool {
        self.links.iter().any(|link| link.state == State::Free)
    }

    /// Whether nothing is under way that a scan or a connection would have
    /// to wait for.
    pub fn is_idle(&self) -> bool {
        self.setup.is_none() && self.scan == Scan::Off && self.connecting().is_none() && self.quiet()
    }

    pub fn is_pairing(&self) -> bool {
        !matches!(self.bonding, Bonding::None)
    }

    fn connecting(&self) -> Option<usize> {
        self.links.iter().position(|link| link.state == State::Connecting)
    }

    fn quiet(&self) -> bool {
        self.ordered == 0 && self.waiting.is_none()
    }

    /// The next packet to give to the controller.
    pub fn next(&mut self) -> Option<Packet> {
        if self.ready && self.waiting.is_none() && self.ordered != 0 {
            let command = self.commands[0];
            self.commands.copy_within(1.., 0);
            self.commands[COMMANDS - 1] = Packet::EMPTY;
            self.ordered -= 1;
            self.waiting = Some(le16(&command.bytes, 0));
            return Some(command);
        }
        if self.links.iter().map(|link| link.sent).sum::<u16>() >= self.controller.acl_packets {
            return None;
        }
        // The one with the fewest on their way comes first.
        let link = self.links.iter_mut().filter(|link| link.queued != 0).min_by_key(|link| link.sent)?;
        let whole = &link.answers[0];
        let room = usize::from(self.controller.acl_length).min(PACKET_MAX - 4);
        let end = whole.len.min(link.gone + room);
        // The rest of a message that was begun is marked as such.
        let handle = link.handle | if link.gone == 0 { 0 } else { 1 << 12 };
        let piece = &whole.bytes[link.gone..end];
        let packet = Packet::new(Kind::Acl, &[&handle.to_le_bytes(), &(piece.len() as u16).to_le_bytes(), piece]);
        link.gone = end;
        if end == whole.len {
            link.answers.copy_within(1.., 0);
            (link.queued, link.gone) = (link.queued - 1, 0);
        }
        link.sent += 1;
        Some(packet)
    }

    pub fn scan(&mut self) -> Result<(), Error> {
        self.free_to_scan()?;
        self.count = 0;
        self.overlooked = 0;
        self.come_from(self.own);
        if core::mem::take(&mut self.watchful) {
            self.order(LE_SCAN_PARAMETERS, &[&SCAN_ACTIVE]);
        }
        self.scan = Scan::Asked { watch: false };
        // Report each device once.
        self.order(LE_SCAN_ENABLE, &[&[1, 1]]);
        Ok(())
    }

    /// Listen now and then for devices that want to be connected to, and say
    /// nothing. It ends like a scan.
    pub fn watch(&mut self) -> Result<(), Error> {
        self.free_to_scan()?;
        self.come_from(self.own);
        if !core::mem::replace(&mut self.watchful, true) {
            self.order(LE_SCAN_PARAMETERS, &[&SCAN_QUIET]);
        }
        self.scan = Scan::Asked { watch: true };
        self.order(LE_SCAN_ENABLE, &[&[1, 0]]);
        Ok(())
    }

    pub fn stop_scan(&mut self) -> Result<(), Error> {
        if !matches!(self.scan, Scan::On { .. }) || !self.quiet() {
            return Err(Error::Busy);
        }
        self.order(LE_SCAN_ENABLE, &[&[0, 0]]);
        Ok(())
    }

    fn free_to_scan(&self) -> Result<(), Error> {
        if self.is_idle() { Ok(()) } else { Err(Error::Busy) }
    }

    /// The address used on air: the lasting one towards a device to be
    /// connected to, if there is one.
    fn come_from(&mut self, address: [u8; 6]) {
        if self.on_air != address {
            self.on_air = address;
            self.order(LE_SET_RANDOM_ADDRESS, &[&address]);
        }
    }

    pub fn connect(&mut self, to: Address) -> Result<(), Error> {
        // 30 to 50 ms between exchanges, none skipped.
        self.connect_at(to, 24, 40, 0)
    }

    /// Connect to a keyboard or a mouse, which needs to be heard sooner:
    /// every 11 to 15 ms. It need not answer while nothing is done with it.
    pub fn connect_input(&mut self, to: Address) -> Result<(), Error> {
        self.connect_at(to, 9, 12, 20)
    }

    fn connect_at(&mut self, to: Address, least: u16, most: u16, skipped: u16) -> Result<(), Error> {
        self.free_to_scan()?;
        if self.link_to(to).is_some() {
            return Err(Error::Busy);
        }
        self.at = self.links.iter().position(|link| link.state == State::Free).ok_or(Error::Busy)?;
        *self.link_mut() = Link { state: State::Connecting, peer: to, ours: self.lasting, ..Link::FREE };
        self.come_from(self.lasting.unwrap_or(self.own));
        self.order(LE_CONNECT, &[
            // Listen 30 of every 60 ms for this one address.
            &0x60u16.to_le_bytes(), &0x30u16.to_le_bytes(), &[0, to.random.into()], &to.bytes, &[1],
            // Lost after 4 s.
            &least.to_le_bytes(), &most.to_le_bytes(), &skipped.to_le_bytes(), &400u16.to_le_bytes(), &[0; 4],
        ]);
        Ok(())
    }

    /// Stop trying; `NotConnected` or, if it was too late, `Connected` follows.
    pub fn cancel(&mut self) -> Result<(), Error> {
        if self.connecting().is_none() || !self.quiet() {
            return Err(Error::Busy);
        }
        self.order(LE_CONNECT_CANCEL, &[]);
        Ok(())
    }

    pub fn disconnect(&mut self) -> Result<(), Error> {
        if self.link().state != State::Linked {
            return Err(Error::Busy);
        }
        self.leave();
        Ok(())
    }

    /// Ask for the connected device's services.
    pub fn discover(&mut self) -> Result<(), Error> {
        self.free_to_ask()?;
        self.link_mut().service_count = 0;
        self.ask_services(1);
        Ok(())
    }

    /// Ask for the first characteristic named `uuid`.
    pub fn read(&mut self, uuid: u16) -> Result<(), Error> {
        self.free_to_ask()?;
        let link = self.link_mut();
        (link.value_len, link.asked) = (0, Asked::Value);
        self.att(&[&[ATT_READ_BY_TYPE, 1, 0, 0xff, 0xff], &uuid.to_le_bytes()]);
        Ok(())
    }

    /// Have the device send what is done with it. Only over a link that is
    /// encrypted, and after its services are known.
    pub fn open_input(&mut self) -> Result<(), Error> {
        self.free_to_ask()?;
        let link = self.link_mut();
        let service = link.services[..link.service_count].iter().position(|&uuid| uuid == SERVICE_HID);
        let (true, Some(service)) = (link.secure, service) else { return Err(Error::Busy) };
        let (start, end) = link.ranges[service];
        (link.input, link.asked) = (Some(gatt_input::Client::new(start, end)), Asked::Input);
        self.ask_input();
        Ok(())
    }

    /// Pair with the connected device, one at a time. `passkey` is random.
    pub fn pair(&mut self, passkey: u32) -> Result<(), Error> {
        self.free_to_ask()?;
        if self.is_pairing() || self.link().secure || !self.quiet() || self.link().ours.is_none() {
            return Err(Error::Busy);
        }
        self.bonding = Bonding::Key { link: self.at, passkey };
        self.order(LE_READ_PUBLIC_KEY, &[]);
        Ok(())
    }

    /// Encrypt the link with the key of a device that was paired.
    pub fn encrypt(&mut self, key: &[u8; 16]) -> Result<(), Error> {
        if self.link().state != State::Linked || self.link().secure || self.is_pairing() {
            return Err(Error::Busy);
        }
        self.order_encryption(key);
        Ok(())
    }

    fn order_encryption(&mut self, key: &[u8; 16]) {
        // No random number nor diversifier with Secure Connections.
        let handle = self.link().handle.to_le_bytes();
        self.order(LE_ENCRYPT, &[&handle, &[0; 10], key]);
    }

    fn free_to_ask(&self) -> Result<(), Error> {
        if self.link().state == State::Linked && self.link().asked == Asked::Nothing { Ok(()) } else { Err(Error::Busy) }
    }

    fn order(&mut self, opcode: u16, parameters: &[&[u8]]) {
        let length: usize = parameters.iter().map(|part| part.len()).sum();
        let mut packet = Packet::new(Kind::Command, &[&opcode.to_le_bytes(), &[length as u8]]);
        for part in parameters {
            packet.bytes[packet.len..packet.len + part.len()].copy_from_slice(part);
            packet.len += part.len();
        }
        // There is room: see `COMMANDS`.
        if let Some(place) = self.commands.get_mut(self.ordered) {
            *place = packet;
            self.ordered += 1;
        }
    }

    /// Commands about a link that is gone are not sent any more.
    fn withdraw(&mut self, handle: u16) {
        let mut kept = 0;
        for index in 0..self.ordered {
            let command = self.commands[index];
            let about = matches!(le16(&command.bytes, 0), DISCONNECT | LE_ENCRYPT) && le16(&command.bytes, 3) == handle;
            if !about {
                self.commands[kept] = command;
                kept += 1;
            }
        }
        self.commands[kept..self.ordered].fill(Packet::EMPTY);
        self.ordered = kept;
    }

    fn leave(&mut self) {
        let link = self.link_mut();
        if link.state != State::Linked {
            return;
        }
        (link.state, link.queued, link.gone, link.asked) = (State::Leaving, 0, 0, Asked::Nothing);
        let handle = link.handle;
        self.withdraw(handle);
        self.order(DISCONNECT, &[&handle.to_le_bytes(), &[REMOTE_USER_TERMINATED]]);
    }

    /// The peer broke `rule`.
    fn refuse(&mut self, rule: &'static str) {
        self.link_mut().fault = Some(rule);
        self.leave();
    }

    /// Queue one L2CAP message. A peer that makes us queue more than eight
    /// does not wait for what we send, and is left.
    fn send(&mut self, channel: u16, parts: &[&[u8]]) {
        let link = self.link_mut();
        if link.queued == link.answers.len() {
            return self.refuse("peer_floods");
        }
        let length: usize = parts.iter().map(|part| part.len()).sum();
        let whole = &mut link.answers[link.queued];
        whole.len = 0;
        for part in [&(length as u16).to_le_bytes()[..], &channel.to_le_bytes()].iter().chain(parts) {
            whole.bytes[whole.len..whole.len + part.len()].copy_from_slice(part);
            whole.len += part.len();
        }
        link.queued += 1;
    }

    fn att(&mut self, parts: &[&[u8]]) {
        self.send(CID_ATT, parts);
    }

    fn ask_services(&mut self, from: u16) {
        self.link_mut().asked = Asked::Services(from);
        self.att(&[&[ATT_READ_BY_GROUP], &from.to_le_bytes(), &[0xff, 0xff], &PRIMARY_SERVICE.to_le_bytes()]);
    }

    fn ask_input(&mut self) {
        if let Some(question) = self.link().input.as_ref().and_then(gatt_input::Client::question) {
            self.att(&[question.bytes()]);
        }
    }

    /// Turn to the link with this handle, if there is one.
    fn turn_to(&mut self, handle: u16) -> bool {
        let at = self.links.iter().position(|link| link.there() && link.handle == handle & 0xfff);
        self.at = at.unwrap_or(self.at);
        at.is_some()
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
                    (LE_CONNECT | DISCONNECT | LE_READ_PUBLIC_KEY | LE_SHARE_SECRET | LE_ENCRYPT, 0) => Ok(None),
                    (LE_CONNECT, status) => Ok(self.not_connected(status)),
                    // The link ended by itself first; its event says so.
                    (DISCONNECT | LE_ENCRYPT, 0x02) => Ok(None),
                    (LE_READ_PUBLIC_KEY | LE_SHARE_SECRET, _) => Ok(self.cannot_pair()),
                    (_, 0) => Err(Error::UnexpectedAnswer),
                    (_, status) => Err(Error::Refused(status)),
                }
            }
            EVENT_DISCONNECTED => {
                let &[status, low, high, reason] = body else { return Err(Error::Malformed) };
                if status != 0 {
                    return Err(Error::Refused(status));
                }
                if !self.turn_to(u16::from_le_bytes([low, high])) {
                    return Err(Error::WrongConnection);
                }
                // A Disconnect not sent yet has nothing left to end.
                self.withdraw(self.link().handle);
                let link = self.link_mut();
                (link.state, link.queued, link.gone, link.sent) = (State::Free, 0, 0, 0);
                (link.have, link.asked, link.secure, link.input) = (0, Asked::Nothing, false, None);
                self.end_pairing();
                Ok(Some(News::Disconnected(reason)))
            }
            EVENT_ENCRYPTION => {
                let &[status, low, high, on] = body else { return Err(Error::Malformed) };
                if !self.turn_to(u16::from_le_bytes([low, high])) {
                    return Err(Error::WrongConnection);
                }
                Ok(self.encryption(status, on != 0))
            }
            EVENT_SENT => {
                let (&count, pairs) = body.split_first().ok_or(Error::Malformed)?;
                if pairs.len() != 4 * usize::from(count) {
                    return Err(Error::Malformed);
                }
                for pair in pairs.chunks_exact(4) {
                    let handle = le16(pair, 0) & 0xfff;
                    let link = self.links.iter_mut().find(|link| link.there() && link.handle == handle);
                    let link = link.ok_or(Error::WrongConnection)?;
                    link.sent = link.sent.checked_sub(le16(pair, 2)).ok_or(Error::WrongCredits)?;
                }
                Ok(None)
            }
            EVENT_HARDWARE => Err(Error::Hardware(body.first().copied().unwrap_or(0))),
            EVENT_LE => match body.split_first() {
                Some((&LE_CONNECTED, rest)) => self.linked(rest),
                Some((&LE_REPORT, rest)) => self.reports(rest),
                Some((&LE_PUBLIC_KEY, rest)) => self.public_key(rest),
                Some((&LE_SECRET, rest)) => {
                    let (&status, secret) = rest.split_first().ok_or(Error::Malformed)?;
                    let secret: [u8; 32] = secret.try_into().map_err(|_| Error::Malformed)?;
                    let Bonding::On { link, .. } = self.bonding else { return Ok(None) };
                    self.at = link;
                    self.pending = Pending::Secret((status == 0).then_some(secret));
                    Ok(Some(News::Security))
                }
                Some(_) => Ok(None),
                None => Err(Error::Malformed),
            },
            _ => Ok(None),
        }
    }

    fn not_connected(&mut self, status: u8) -> Option<News> {
        self.at = self.connecting()?;
        self.link_mut().state = State::Free;
        Some(News::NotConnected(status))
    }

    /// Command Complete's return parameters.
    fn answered(&mut self, opcode: u16, rest: &[u8]) -> Result<Option<News>, Error> {
        let (&status, rest) = rest.split_first().ok_or(Error::Malformed)?;
        if status != 0 {
            return match opcode {
                // It connected, or failed to, just before: that event tells.
                LE_CONNECT_CANCEL => Ok(None),
                // One that does not know these answers so.
                LE_READ_PUBLIC_KEY | LE_SHARE_SECRET => Ok(self.cannot_pair()),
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
                if let Scan::Asked { watch } = self.scan {
                    self.scan = Scan::On { watch };
                    return Ok(None);
                }
                self.scan = Scan::Off;
                return Ok(Some(News::ScanEnded));
            }
            _ => {}
        }
        let Some(done) = self.setup else { return Ok(None) };
        let Some(&next) = SETUP.get(done + 1) else {
            self.setup = None;
            return Ok(Some(News::Ready));
        };
        self.setup = Some(done + 1);
        let own = self.own;
        match next {
            SET_EVENT_MASK => self.order(next, &[&EVENTS.to_le_bytes()]),
            LE_SET_EVENT_MASK => self.order(next, &[&LE_EVENTS.to_le_bytes()]),
            LE_SET_RANDOM_ADDRESS => self.order(next, &[&own]),
            LE_SCAN_PARAMETERS => self.order(next, &[&SCAN_ACTIVE]),
            _ => self.order(next, &[]),
        }
        Ok(None)
    }

    fn linked(&mut self, body: &[u8]) -> Result<Option<News>, Error> {
        if body.len() != 18 {
            return Err(Error::Malformed);
        }
        self.at = self.connecting().ok_or(Error::WrongConnection)?;
        if body[0] != 0 {
            return Ok(self.not_connected(body[0]));
        }
        let (handle, peer) = (le16(body, 1) & 0xfff, self.link().peer);
        let taken = self.links.iter().any(|link| link.there() && link.handle == handle);
        if taken || body[3] != 0 || (body[4] & 1 != 0, &body[5..11]) != (peer.random, &peer.bytes[..]) {
            return Err(Error::WrongConnection);
        }
        let link = self.link_mut();
        (link.handle, link.state, link.asked) = (handle, State::Linked, Asked::Mtu);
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
            let (Scan::Asked { watch } | Scan::On { watch }) = self.scan else { continue };
            if data.len() > 31 {
                continue;
            }
            let mut address = Address { bytes: [0; 6], random: head[1] & 1 != 0 };
            address.bytes.copy_from_slice(&head[2..8]);
            if watch {
                // For anyone, or for us alone.
                if matches!(head[0], 0 | 1) {
                    if news.is_none() {
                        self.heard_count = 0;
                    }
                    if let Some(place) = self.heard.get_mut(self.heard_count) {
                        *place = address;
                        self.heard_count += 1;
                    }
                    news = Some(News::Heard);
                }
                continue;
            }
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
        self.connecting().is_none()
    }

    /// The same for one packet that begins with `start`: those of the
    /// devices that are there need not wait for the one that is not.
    pub fn takes(&self, start: &[u8]) -> bool {
        self.takes_data()
            || start.len() >= 2 && self.links.iter().any(|link| link.there() && link.handle == le16(start, 0) & 0xfff)
    }

    /// One whole ACL packet from the controller.
    pub fn acl(&mut self, packet: &[u8]) -> Result<Option<News>, Error> {
        let (head, body) = packet.split_at_checked(4).ok_or(Error::Malformed)?;
        if body.len() != usize::from(le16(head, 2)) {
            return Err(Error::Malformed);
        }
        if !self.turn_to(le16(head, 0)) {
            // What was on its way when a link ended. Of one that is only
            // about to be there the caller has kept it: see `takes`.
            return Ok(None);
        }
        let link = self.link_mut();
        if link.state == State::Leaving {
            return Ok(None);
        }
        match le16(head, 0) >> 12 & 0b11 {
            0b10 if link.have != 0 => return Ok(self.broken("message_cut_short")),
            0b10 => {}
            0b01 if link.have == 0 => return Ok(self.broken("message_without_start")),
            0b01 => {}
            _ => return Err(Error::Malformed),
        }
        let end = link.have + body.len();
        let Some(room) = link.message.get_mut(link.have..end) else { return Ok(self.broken("message_too_long")) };
        room.copy_from_slice(body);
        link.have = end;
        if end < 4 {
            return Ok(if end == 0 { self.broken("empty_message") } else { None });
        }
        let length = usize::from(le16(&link.message, 0));
        if length > MTU || end > 4 + length {
            return Ok(self.broken("message_too_long"));
        }
        if end < 4 + length {
            return Ok(None);
        }
        link.have = 0;
        let (channel, message) = (le16(&link.message, 2), link.message);
        let message = &message[4..4 + length];
        Ok(match channel {
            CID_ATT => self.attribute(message),
            CID_SIGNAL => self.signal(message),
            CID_SECURITY => self.security(message),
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

    /// Only who the user pairs is paired with. All others are told so, but
    /// for their own Pairing Failed, which is not answered.
    fn security(&mut self, message: &[u8]) -> Option<News> {
        match self.bonding {
            Bonding::On { link, .. } if link == self.at => {
                self.pending = Pending::Message(message.len());
                Some(News::Security)
            }
            // It asks for what is about to come.
            Bonding::Key { link, .. } if link == self.at && message.first() == Some(&0x0b) => None,
            // It asks for the encryption it is to get, or has.
            _ if message.first() == Some(&0x0b) && (self.link().secure || self.is_encrypting()) => None,
            _ => {
                if message.first() != Some(&0x05) {
                    self.send(CID_SECURITY, &[&[0x05, 0x05]]);
                }
                None
            }
        }
    }

    fn is_encrypting(&self) -> bool {
        self.waiting == Some(LE_ENCRYPT) || self.commands[..self.ordered].iter().any(|command| le16(&command.bytes, 0) == LE_ENCRYPT)
    }

    fn public_key(&mut self, body: &[u8]) -> Result<Option<News>, Error> {
        let (&status, key) = body.split_first().ok_or(Error::Malformed)?;
        let key: [u8; 64] = key.try_into().map_err(|_| Error::Malformed)?;
        let Bonding::Key { link, passkey } = self.bonding else { return Ok(None) };
        self.at = link;
        let (0, Some(own)) = (status, self.link().ours) else { return Ok(self.cannot_pair()) };
        let us = Address { bytes: own, random: true };
        self.bonding = Bonding::On { link, pairing: Pairing::new(us, self.peer(), key, passkey) };
        self.send_pairing();
        Ok(None)
    }

    /// The controller has no part in Secure Connections.
    fn cannot_pair(&mut self) -> Option<News> {
        let (Bonding::Key { link, .. } | Bonding::On { link, .. }) = self.bonding else { return None };
        self.at = link;
        self.end_pairing();
        Some(News::NotPaired(Failure::Controller))
    }

    /// The pairing with the present link is over.
    fn end_pairing(&mut self) {
        if let Bonding::Key { link, .. } | Bonding::On { link, .. } = self.bonding
            && link == self.at
        {
            (self.bonding, self.pending) = (Bonding::None, Pending::Nothing);
        }
    }

    fn send_pairing(&mut self) {
        while let Bonding::On { pairing, .. } = &mut self.bonding
            && let Some(message) = pairing.next()
        {
            self.send(CID_SECURITY, &[message.bytes()]);
        }
    }

    /// Work out what `News::Security` told of. `random` is new each time.
    pub fn secure(&mut self, cipher: &dyn Cipher, random: [u8; 16]) -> Option<News> {
        let pending = core::mem::replace(&mut self.pending, Pending::Nothing);
        let Bonding::On { link, pairing } = &mut self.bonding else { return None };
        self.at = *link;
        let step = match pending {
            Pending::Nothing => return None,
            Pending::Message(length) => pairing.message(cipher, random, &self.links[*link].message[4..4 + length]),
            Pending::Secret(secret) => pairing.secret(cipher, secret),
        };
        self.paired(step)
    }

    fn paired(&mut self, step: Step) -> Option<News> {
        self.send_pairing();
        match step {
            Step::Wait => None,
            Step::Show(passkey) => Some(News::Passkey(passkey)),
            Step::Secret(key) => {
                self.order(LE_SHARE_SECRET, &[&key]);
                None
            }
            Step::Encrypt(key) => {
                self.order_encryption(&key);
                None
            }
            Step::Done(bond) => {
                self.end_pairing();
                Some(News::Paired(bond))
            }
            Step::Failed(why) => {
                self.end_pairing();
                Some(News::NotPaired(why))
            }
        }
    }

    fn encryption(&mut self, status: u8, on: bool) -> Option<News> {
        let was = self.link().secure;
        self.link_mut().secure = status == 0 && on;
        if !self.link().secure {
            // Nothing may go on in the clear.
            self.end_pairing();
            self.refuse("not_encrypted");
            return if was { None } else { Some(News::NotEncrypted(status)) };
        }
        match &mut self.bonding {
            Bonding::On { link, pairing } if *link == self.at => {
                let step = pairing.encrypted();
                self.paired(step)
            }
            _ if was => None,
            _ => Some(News::Encrypted),
        }
    }

    fn attribute(&mut self, message: &[u8]) -> Option<News> {
        let Some((&code, body)) = message.split_first() else { return self.broken("empty_attribute_message") };
        match (code, self.link().asked) {
            // An error, or a response.
            (ATT_ERROR | 0x05 | 0x09 | 0x0b | 0x0d | 0x13, Asked::Input) => {
                let link = self.link_mut();
                let (mtu, Some(input)) = (link.mtu, &mut link.input) else { return None };
                match input.answer(message, mtu) {
                    Ok(gatt_input::Progress::Ask) => {
                        self.ask_input();
                        None
                    }
                    Ok(gatt_input::Progress::Ready) => {
                        link.asked = Asked::Nothing;
                        Some(News::InputReady)
                    }
                    Err(why) => {
                        (link.asked, link.input) = (Asked::Nothing, None);
                        Some(News::InputFailed(why))
                    }
                }
            }
            (ATT_ERROR, asked) => {
                let &[request, _, _, why] = body else { return self.broken("bad_attribute_error") };
                let expected = match asked {
                    Asked::Mtu => ATT_MTU,
                    Asked::Services(_) => ATT_READ_BY_GROUP,
                    Asked::Value => ATT_READ_BY_TYPE,
                    Asked::Nothing | Asked::Input => return self.broken("answer_without_question"),
                };
                if request != expected {
                    return self.broken("answer_to_other_question");
                }
                self.link_mut().asked = Asked::Nothing;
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
                    let link = self.link_mut();
                    link.mtu = MTU.min(u16::from_le_bytes([low, high]).into());
                    link.asked = Asked::Nothing;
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
                    let link = self.link_mut();
                    if each == 6 && let Some(slot) = link.services.get_mut(link.service_count) {
                        *slot = le16(service, 4);
                        link.ranges[link.service_count] = (start, end);
                        link.service_count += 1;
                    }
                    if end == 0xffff {
                        link.asked = Asked::Nothing;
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
                let link = self.link_mut();
                link.value_len = each - 2;
                link.value[..each - 2].copy_from_slice(&list[2..each]);
                link.asked = Asked::Nothing;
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
            (ATT_NOTIFICATION, _) => self.notified(body),
            // Commands and a confirmation nobody waits for.
            (0x23 | ATT_CONFIRM, _) => None,
            (command, _) if command & 0x40 != 0 => None,
            _ => self.broken("answer_without_question"),
        }
    }

    /// Something was done with a device whose input was opened, which only an
    /// encrypted link allows. Any other notification is of no interest.
    fn notified(&mut self, body: &[u8]) -> Option<News> {
        let link = self.link_mut();
        let (handle, report) = body.split_first_chunk::<2>()?;
        let id = link.input.as_ref().filter(|_| link.secure)?.report(u16::from_le_bytes(*handle))?;
        // A number the map does not use is not there.
        let numbered = usize::from(id != 0);
        link.value[0] = id;
        link.value.get_mut(numbered..numbered + report.len())?.copy_from_slice(report);
        link.value_len = numbered + report.len();
        Some(News::Input)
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
        assert_eq!((host.fault(), host.link().queued), (Some("peer_floods"), 0));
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
            assert_eq!((host.link().state, host.fault()), (State::Linked, None));
        }
    }

    #[test]
    fn a_peer_that_breaks_a_rule_is_disconnected() {
        let left = |host: &mut Host, rule: &str| {
            assert_eq!(host.fault(), Some(rule));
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

    /// Everything the host sends goes to `heard`; its commands are answered
    /// as a controller would, and its data told to be gone.
    fn serve(host: &mut Host, handle: u16, mut heard: impl FnMut(u16, &[u8]) -> Vec<(u16, Vec<u8>)>) -> Vec<News> {
        let (mut news, mut whole) = (vec![], vec![]);
        let mut random = 0;
        while let Some(packet) = host.next() {
            let bytes = packet.bytes();
            let mut events = vec![];
            if packet.kind == Kind::Acl {
                assert!(bytes.len() <= 4 + 27 && le16(bytes, 0) & 0xfff == handle);
                assert_eq!(le16(bytes, 0) >> 12 == 0, whole.is_empty(), "only a message's first piece begins one");
                whole.extend_from_slice(&bytes[4..]);
                events.push((false, event(EVENT_SENT, &[&[1], &handle.to_le_bytes()[..], &[1, 0]].concat())));
                if whole.len() == 4 + usize::from(le16(&whole, 0)) {
                    let message = std::mem::take(&mut whole);
                    for (channel, answer) in heard(le16(&message, 2), &message[4..]) {
                        for (at, piece) in self::message(channel, &answer).chunks(27).enumerate() {
                            let mark = handle | if at == 0 { 2 } else { 1 } << 12;
                            events.push((true, [&mark.to_le_bytes()[..], &(piece.len() as u16).to_le_bytes(), piece].concat()));
                        }
                    }
                }
            } else {
                match le16(bytes, 0) {
                    opcode @ LE_READ_PUBLIC_KEY => {
                        events.push((false, status(opcode, 0)));
                        events.push((false, event(EVENT_LE, &[&[LE_PUBLIC_KEY, 0][..], &[0x22; 64]].concat())));
                    }
                    opcode @ LE_SHARE_SECRET => {
                        events.push((false, status(opcode, 0)));
                        events.push((false, event(EVENT_LE, &[&[LE_SECRET, 0][..], &pairing::tests::SECRET].concat())));
                    }
                    opcode @ LE_ENCRYPT => {
                        events.push((false, status(opcode, 0)));
                        events.push((false, event(EVENT_ENCRYPTION, &[0, handle as u8, 0, 1])));
                    }
                    opcode => panic!("{opcode:#x}"),
                }
            }
            for (data, packet) in events {
                let mut said = if data { host.acl(&packet) } else { host.event(&packet) }.unwrap();
                if said == Some(News::Security) {
                    random += 1;
                    said = host.secure(&pairing::tests::Plain, [random; 16]);
                }
                news.extend(said);
            }
        }
        news
    }

    fn linked_as(host: &mut Host, peer: Address, handle: u16) {
        host.connect_input(peer).unwrap();
        loop {
            let packet = host.next().unwrap();
            if le16(packet.bytes(), 0) == LE_CONNECT { break; }
            host.event(&answer(le16(packet.bytes(), 0))).unwrap();
        }
        host.event(&status(LE_CONNECT, 0)).unwrap();
        let body = [&[1, 0], &handle.to_le_bytes()[..], &[0, u8::from(peer.random)], &peer.bytes, &[12, 0, 0, 0, 0x90, 1, 0]].concat();
        host.event(&event(EVENT_LE, &body)).unwrap();
        assert_eq!(serve(host, handle, |_, _| vec![(CID_ATT, vec![3, 185, 0])]), [News::Connected]);
    }

    fn services(_: u16, asked: &[u8]) -> Vec<(u16, Vec<u8>)> {
        assert_eq!(asked[0], ATT_READ_BY_GROUP);
        vec![(CID_ATT, vec![0x11, 6, 9, 0, 0xff, 0xff, 0x12, 0x18])]
    }

    /// The input service of a keyboard with one report, its map 100 bytes.
    fn input(_: u16, asked: &[u8]) -> Vec<(u16, Vec<u8>)> {
        let answer: &[u8] = match asked {
            [8, 9, ..] => &[9, 7, 9, 0, 2, 10, 0, 0x4b, 0x2a, 11, 0, 0x12, 12, 0, 0x4d, 0x2a],
            [8, 13, ..] => &[1, 8, 13, 0, 10],
            [4, 13, ..] => &[5, 1, 13, 0, 0x02, 0x29, 14, 0, 0x08, 0x29],
            [4, 15, ..] => &[1, 4, 15, 0, 10],
            [10, 14, 0] => &[11, 1, 1],
            [10, 10, 0] => &[&[11][..], &[5; 100]].concat(),
            [18, 13, 0, 1, 0] => &[19],
            _ => panic!("{asked:x?}"),
        };
        vec![(CID_ATT, answer.to_vec())]
    }

    #[test]
    fn a_keyboard_is_paired_and_heard_beside_a_mouse_that_is_known() {
        let mouse = Address { bytes: [7, 7, 7, 7, 7, 7], random: false };
        let mut host = ready();
        host.known_as([1, 2, 3, 4, 5, 6]);
        linked_as(&mut host, PEER, 0x40);
        assert_eq!(host.open_input(), Err(Error::Busy), "not before it is known and encrypted");
        host.discover().unwrap();
        assert_eq!(serve(&mut host, 0x40, services), [News::Services]);
        assert_eq!(host.open_input(), Err(Error::Busy));
        host.pair(481_516).unwrap();
        assert_eq!(host.pair(1), Err(Error::Busy));
        let mut device = pairing::tests::Device::between(Address { bytes: [1, 2, 3, 4, 5, 0xc6], random: true }, PEER, 2);
        // It has one address, always.
        (device.typed, device.gives) = (481_516, 0);
        let news = serve(&mut host, 0x40, |channel, said| {
            assert_eq!(channel, CID_SECURITY);
            device.hears(said).into_iter().map(|answer| (CID_SECURITY, answer)).collect()
        });
        let [News::Passkey(481_516), News::Paired(bond)] = news[..] else { panic!("{news:?}") };
        assert!(bond.proven && !host.is_pairing());
        host.open_input().unwrap();
        assert_eq!(serve(&mut host, 0x40, input), [News::InputReady]);
        assert_eq!(host.input_map(), [5; 100]);

        // The mouse was paired before: its key is enough.
        linked_as(&mut host, mouse, 0x41);
        assert_eq!((host.at, host.peer(), host.link_to(PEER)), (1, mouse, Some(0)));
        host.encrypt(&[9; 16]).unwrap();
        assert_eq!(serve(&mut host, 0x41, |_, _| vec![]), [News::Encrypted]);
        // What it says before its input was opened is not taken as any.
        let says = |handle: u16, body: &[u8]| {
            let mut packet = acl(true, &message(CID_ATT, body));
            packet[0] = handle as u8;
            packet
        };
        assert_eq!(host.acl(&says(0x41, &[0x1b, 12, 0, 1, 2])), Ok(None));
        assert_eq!(host.acl(&says(0x40, &[0x1b, 12, 0, 0, 0, 4])), Ok(Some(News::Input)));
        assert_eq!((host.at, host.value()), (0, &[1, 0, 0, 4][..]));
        assert_eq!(host.acl(&says(0x40, &[0x1b, 13, 0, 0])), Ok(None), "no report");

        // One that ends its encryption is left, the other stays.
        assert_eq!(host.event(&event(EVENT_ENCRYPTION, &[0, 0x40, 0, 0])), Ok(None));
        assert_eq!((host.fault(), host.link().state), (Some("not_encrypted"), State::Leaving));
        assert_eq!(host.acl(&says(0x40, &[0x1b, 12, 0, 0, 0, 4])), Ok(None));
        host.event(&event(EVENT_DISCONNECTED, &[0, 0x40, 0, 0x13])).unwrap();
        assert_eq!((host.link_to(PEER), host.link_to(mouse), host.ordered), (None, Some(1), 0));
    }

    #[test]
    fn a_device_that_forgot_us_is_left() {
        let mut host = ready();
        host.known_as([1; 6]);
        linked_as(&mut host, PEER, HANDLE);
        host.encrypt(&[9; 16]).unwrap();
        host.next().unwrap();
        host.event(&status(LE_ENCRYPT, 0)).unwrap();
        assert_eq!(host.event(&event(EVENT_ENCRYPTION, &[6, 0x40, 0, 0])), Ok(Some(News::NotEncrypted(6))));
        assert_eq!(host.next().unwrap().bytes(), [0x06, 0x04, 3, 0x40, 0, 0x13]);
    }

    #[test]
    fn a_controller_without_safe_keys_pairs_nothing() {
        for answer in [complete(LE_READ_PUBLIC_KEY, &[1]), status(LE_READ_PUBLIC_KEY, 1)] {
            let mut host = ready();
            host.known_as([1; 6]);
            linked_as(&mut host, PEER, HANDLE);
            host.pair(5).unwrap();
            host.next().unwrap();
            assert_eq!(host.event(&answer), Ok(Some(News::NotPaired(Failure::Controller))));
            assert!(!host.is_pairing());
        }
    }

    #[test]
    fn known_devices_are_waited_for_quietly() {
        let mut host = ready();
        host.known_as([1; 6]);
        let orders = |host: &mut Host| {
            let mut orders = vec![];
            while let Some(packet) = host.next() {
                orders.push(packet.bytes().to_vec());
                assert_eq!(host.event(&answer(le16(packet.bytes(), 0))).map(|news| news.is_none_or(|n| n == News::ScanEnded)), Ok(true));
            }
            orders
        };
        host.watch().unwrap();
        assert_eq!(orders(&mut host), [[&[0x0b, 0x20, 7][..], &SCAN_QUIET].concat(), vec![0x0c, 0x20, 2, 1, 0]]);
        assert_eq!(host.event(&report(3, 1, &[])), Ok(None), "it takes no connection");
        assert_eq!(host.event(&report(0, 2, &[])), Ok(Some(News::Heard)));
        assert_eq!(host.heard(), [Address { bytes: [2, 0, 0, 0, 0, 0xc0], random: true }]);
        assert!(host.found().is_empty());
        host.stop_scan().unwrap();
        orders(&mut host);
        host.scan().unwrap();
        assert_eq!(orders(&mut host), [[&[0x0b, 0x20, 7][..], &SCAN_ACTIVE].concat(), vec![0x0c, 0x20, 2, 1, 1]]);
        // A device to connect to sees the address it knows, others do not.
        host.stop_scan().unwrap();
        orders(&mut host);
        host.connect(PEER).unwrap();
        assert_eq!(host.next().unwrap().bytes(), [5, 0x20, 6, 1, 1, 1, 1, 1, 0xc1]);
    }

    #[test]
    fn no_packet_panics() {
        // Every host state against pseudo-random packets.
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut byte = || { seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; (seed >> 32) as u8 };
        for round in 0..60_000 {
            let mut host = match round % 4 { 0 => ready(), 1 => scanning(), _ => connected() };
            if round % 8 == 6 {
                host = ready();
                host.known_as([1; 6]);
                linked_as(&mut host, PEER, HANDLE);
                host.pair(5).unwrap();
                host.next().unwrap();
                host.event(&status(LE_READ_PUBLIC_KEY, 0)).unwrap();
                host.event(&event(EVENT_LE, &[&[LE_PUBLIC_KEY, 0][..], &[0x22; 64]].concat())).unwrap();
            }
            if round % 8 == 2 { host.discover().unwrap(); }
            if round % 4 == 3 { host.read(DEVICE_NAME).unwrap(); }
            for _ in 0..4 {
                let body: Vec<u8> = (0..byte() % 40).map(|_| byte()).collect();
                let result = if byte() & 1 == 0 {
                    let code = [EVENT_COMPLETE, EVENT_STATUS, EVENT_DISCONNECTED, EVENT_SENT, EVENT_LE, EVENT_ENCRYPTION][usize::from(byte()) % 6];
                    host.event(&event(code, &body))
                } else {
                    host.acl(&acl(byte() & 3 != 0, &if byte() & 3 == 0 { body } else { message(4 + u16::from(byte() % 3), &body) }))
                };
                if result == Ok(Some(News::Security)) { host.secure(&pairing::tests::Plain, [7; 16]); }
                if result.is_err() { break; }
                while host.next().is_some() {}
            }
        }
    }
}
