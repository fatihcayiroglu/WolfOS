//! The bounded, PID-scoped connection service (ADR-0431). A program
//! names a host and a port and gets a handle to a byte stream; it never sees
//! a packet, an interface or another program's connection. Datagrams to one
//! host work the same way; and it may be called itself, on a port, once the
//! user said so (ADR-0463).
//!
//! Default deny: the user allows one verified program at a time, and taking
//! the permission back ends its connections. Without a device, or without a
//! network, every call answers at once and the rest of the system goes on.
use crate::app_permissions::{AppPermissions, Permission, PermissionError};
use crate::net_policy::{Access, Mask, Name, Policy};
pub use crate::audio_service::UserMemory;

pub const SYS_NET_STATUS: u64 = 68;
pub const SYS_NET_CONNECT: u64 = 69;
pub const SYS_NET_SEND: u64 = 70;
pub const SYS_NET_RECEIVE: u64 = 71;
pub const SYS_NET_CLOSE: u64 = 72;
/// A datagram socket that speaks to one host and port.
pub const SYS_NET_DATAGRAM: u64 = 83;
/// Be called: `KIND_STREAM` or `KIND_DATAGRAM`, and the port.
pub const SYS_NET_LISTEN: u64 = 84;
/// Take the next caller; who it is goes to the second argument, unless 0.
pub const SYS_NET_ACCEPT: u64 = 85;
/// A datagram to, or from, anybody, behind an `Address` of `ADDRESS` bytes.
pub const SYS_NET_SEND_TO: u64 = 86;
pub const SYS_NET_RECEIVE_FROM: u64 = 87;
pub const KIND_STREAM: u64 = 0;
pub const KIND_DATAGRAM: u64 = 1;
/// The most data in a datagram; a buffer to receive one has room for it.
pub const MAX_DATAGRAM: usize = 1232;
/// An address as programs see it: 4 or 6, a zero byte, the port (little
/// endian), four zero bytes, and the address's 4 or 16 bytes.
pub const ADDRESS: usize = 24;
/// The most bytes one call moves in a stream.
pub const MAX_BYTES: usize = 1024;
/// A host name's or address's longest text (RFC 1035: 253 characters).
pub const MAX_NAME: usize = 253;
/// Connections, datagram sockets and listeners of all programs together, and
/// of one.
pub const CONNECTIONS: usize = 12;
pub const CONNECTIONS_PER_APP: usize = 6;
/// What `SYS_NET_STATUS` reports, in its first argument: the network; or,
/// for the handle in the second, the connection's `Phase`, or the bytes sent
/// but not yet acknowledged by the other side.
pub const STATUS_NETWORK: u64 = 0;
pub const STATUS_CONNECTION: u64 = 1;
pub const STATUS_UNSENT: u64 = 2;
/// Who the other side is (ADR-0519): the `ADDRESS` bytes go to the third
/// argument. EAGAIN while its name is being looked up. Added to it, 256 times
/// n: the n-th address its name has besides; ENOENT if it has not so many.
pub const STATUS_OTHER: u64 = 3;
/// This side's address and port, likewise.
pub const STATUS_OWN: u64 = 4;
/// Bits of `STATUS_NETWORK`: a device was admitted, its link is up, it has an
/// address, the caller may use it, be called by this network, and by all.
pub const DEVICE: u64 = 1;
pub const LINK: u64 = 2;
pub const ONLINE: u64 = 4;
pub const ALLOWED: u64 = 8;
pub const SERVE: u64 = 16;
pub const SERVE_ALL: u64 = 32;

pub const fn is_net_call(number: u64) -> bool {
    matches!(number, SYS_NET_STATUS..=SYS_NET_CLOSE | SYS_NET_DATAGRAM..=SYS_NET_RECEIVE_FROM)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// The name does not exist.
    NoName = 2,
    Io = 5,
    BadHandle = 9,
    /// Nothing to receive yet, or no room to send yet.
    Again = 11,
    Denied = 13,
    Fault = 14,
    Busy = 16,
    NoDevice = 19,
    Invalid = 22,
    NotImplemented = 38,
    /// There is no network now.
    Offline = 100,
    /// The host's network cannot be reached.
    Unreachable = 101,
    /// The other side ended the connection, or refused it.
    Reset = 104,
    TimedOut = 110,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// The name is being looked up, or the other side has not answered.
    Connecting = 0,
    Open = 1,
    /// The other side has sent everything; what arrived can still be read.
    Finished = 2,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Network {
    pub device: bool,
    pub link: bool,
    pub address: Option<[u8; 4]>,
    pub gateway: Option<[u8; 4]>,
    pub dns: Option<[u8; 4]>,
    pub address6: Option<[u8; 16]>,
    pub gateway6: Option<[u8; 16]>,
    pub dns6: Option<[u8; 16]>,
    /// Bytes of the frames that came and went since the device was started.
    pub moved: (u64, u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Stream,
    Datagram,
}

/// Another host's address and port.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Address {
    V4([u8; 4], u16),
    V6([u8; 16], u16),
}

impl Address {
    pub fn bytes(self) -> [u8; ADDRESS] {
        let mut out = [0; ADDRESS];
        let port = match self {
            Self::V4(ip, port) => { out[0] = 4; out[8..12].copy_from_slice(&ip); port }
            Self::V6(ip, port) => { out[0] = 6; out[8..].copy_from_slice(&ip); port }
        };
        out[2..4].copy_from_slice(&port.to_le_bytes());
        out
    }

    pub fn read(bytes: &[u8; ADDRESS]) -> Option<Self> {
        let port = u16::from_le_bytes([bytes[2], bytes[3]]);
        let address = match bytes[0] {
            4 => Self::V4(bytes[8..12].try_into().ok()?, port),
            6 => Self::V6(bytes[8..].try_into().ok()?, port),
            _ => return None,
        };
        // Whatever is not said here may mean something later.
        (port != 0 && address.bytes() == *bytes).then_some(address)
    }
}

/// Only an admitted, kernel-owned interface implements this. A connection is
/// a number the backend chose, valid until `close`; after a failure every
/// call on it gives the reason. All operations are bounded and nonblocking.
/// `peek` must not consume until `consume` is called.
pub trait Backend {
    fn network(&self) -> Network;
    /// How much came from there so far (`rest.rs`).
    fn news(&self) -> u64 { 0 }
    /// Follow the hardware and the clock.
    fn poll(&mut self) {}
    /// The user's switch and the firewall's rules from now on; `mask` tells
    /// which of them are about whoever has a connection.
    fn decide(&mut self, _policy: &Policy, _mask: &dyn Fn(usize) -> Option<Mask>) {}
    /// Start to look `host` up, unless it is an address, and to connect.
    /// `mask` is of the rules about whoever asks.
    fn connect(&mut self, mask: Mask, kind: Kind, host: &str, port: u16) -> Result<usize, Error>;
    /// Wait for callers on `port`, of this network or of all if `all`.
    fn listen(&mut self, _mask: Mask, _kind: Kind, _port: u16, _all: bool) -> Result<usize, Error> { Err(Error::NoDevice) }
    /// The next caller, and who it is; None if there is none now.
    fn accept(&mut self, _listener: usize) -> Result<Option<(usize, Address)>, Error> { Err(Error::NoDevice) }
    /// Queue a whole datagram; 0 if there is no room now.
    fn send_to(&mut self, _socket: usize, _to: Address, _data: &[u8]) -> Result<usize, Error> { Err(Error::NoDevice) }
    /// The first datagram that came, if any: who sent it, and its length.
    fn peek_from(&self, _socket: usize, _data: &mut [u8]) -> Result<Option<(Address, usize)>, Error> { Err(Error::NoDevice) }
    /// The other side's `n`-th address, the one in use first; None if there are
    /// not so many.
    fn other(&self, _connection: usize, _n: usize) -> Result<Option<Address>, Error> { Err(Error::NoDevice) }
    /// This side's; None if it has none yet.
    fn own(&self, _connection: usize) -> Result<Option<Address>, Error> { Err(Error::NoDevice) }
    fn phase(&self, connection: usize) -> Result<Phase, Error>;
    fn unsent(&self, connection: usize) -> usize;
    /// Take as much as there is room for; how much that was.
    fn send(&mut self, connection: usize, data: &[u8]) -> Result<usize, Error>;
    /// Bytes of the stream, or the first datagram, without consuming them.
    fn peek(&self, connection: usize, data: &mut [u8]) -> Result<usize, Error>;
    fn consume(&mut self, connection: usize, bytes: usize);
    /// Send what was accepted and then say that there is no more; what the other
    /// side still sends is heard.
    fn finish(&mut self, _connection: usize) -> Result<(), Error> { Err(Error::NoDevice) }
    /// Forget the connection. What was accepted is still sent.
    fn close(&mut self, connection: usize);
    /// Forget the connection and send nothing more of it.
    fn reset(&mut self, connection: usize);
    /// Whether `poll` has to be called at each tick.
    fn polled(&self) -> bool { false }
    /// End everything, as before the machine stops.
    fn stop(&mut self) {}
}

/// Normal boot has no admitted network device yet.
pub struct NoDevice;
impl Backend for NoDevice {
    fn network(&self) -> Network { Network::default() }
    fn connect(&mut self, _: Mask, _: Kind, _: &str, _: u16) -> Result<usize, Error> { Err(Error::NoDevice) }
    fn phase(&self, _: usize) -> Result<Phase, Error> { Err(Error::NoDevice) }
    fn unsent(&self, _: usize) -> usize { 0 }
    fn send(&mut self, _: usize, _: &[u8]) -> Result<usize, Error> { Err(Error::NoDevice) }
    fn peek(&self, _: usize, _: &mut [u8]) -> Result<usize, Error> { Err(Error::NoDevice) }
    fn consume(&mut self, _: usize, _: usize) {}
    fn close(&mut self, _: usize) {}
    fn reset(&mut self, _: usize) {}
}

#[derive(Clone, Copy)]
struct Connection { pid: u64, handle: u64, at: usize, role: Role }

/// What a handle stands for.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Role {
    Stream,
    /// Datagrams with one host.
    Datagram,
    Listener,
    /// Datagrams with everybody.
    Open,
}

pub struct Service<const SLOTS: usize> {
    permissions: AppPermissions<SLOTS>,
    connections: [Option<Connection>; CONNECTIONS],
    next: u64,
    /// What each enrolled program is called, and what the user decided.
    names: [Option<(u64, Name)>; SLOTS],
    policy: Policy,
}

impl<const SLOTS: usize> Service<SLOTS> {
    pub const fn new() -> Self {
        Self { permissions: AppPermissions::new(), connections: [None; CONNECTIONS], next: 1, names: [None; SLOTS], policy: Policy::new() }
    }

    /// The process was admitted, not merely named by an untrusted caller. Only
    /// one that runs an image the kernel approves can be allowed later, and
    /// only such a one gets what the user decided for its name.
    pub fn enroll(&mut self, pid: u64, name: &str, admitted: &[u8], approved: Option<&'static [u8]>) -> Result<(), PermissionError> {
        self.permissions.enroll(pid)?;
        if let Some(approved) = approved
            && let Err(error) = self.permissions.bind_verified_image(pid, admitted, approved)
        {
            let _ = self.permissions.retire(pid);
            return Err(error);
        }
        if let Some(name) = Name::new(name)
            && let Some(free) = self.names.iter_mut().find(|entry| entry.is_none())
        {
            *free = Some((pid, name));
        }
        if self.permissions.image_verified(pid) { self.begin(pid) } else { Ok(()) }
    }

    /// The process runs an installed package that may be allowed the network
    /// (ADR-0536): from now on it is as one the kernel approves.
    pub fn vouch(&mut self, pid: u64) -> Result<(), PermissionError> {
        for permission in [Permission::Network, Permission::Serve, Permission::ServeAll] {
            self.permissions.vouch(pid, permission)?;
        }
        self.begin(pid)
    }

    /// What is decided about the network, or about being called, without the
    /// person: whether the program may. None if it is theirs to say.
    pub fn decided(&self, pid: u64, serve: bool) -> Option<bool> {
        if self.permissions.allows(pid, if serve { Permission::Serve } else { Permission::Network }) { return Some(true) }
        if self.access(pid) == Access::Block || !self.permissions.grantable(pid, Permission::Network) { return Some(false) }
        None
    }

    /// Give a program what the user decided it has from its start.
    fn begin(&mut self, pid: u64) -> Result<(), PermissionError> {
        match self.access(pid) {
            Access::Ask | Access::Block => Ok(()),
            Access::Allow => self.permissions.grant(pid, Permission::Network),
            access => self.serve(pid, access == Access::ServeAll),
        }
    }

    fn name(&self, pid: u64) -> Option<Name> {
        self.names.iter().flatten().find(|(of, _)| *of == pid).map(|(_, name)| *name)
    }

    fn access(&self, pid: u64) -> Access {
        self.name(pid).map_or(Access::Ask, |name| self.policy.access(name.as_str()))
    }

    /// The rules about a program; all of them for one without a name.
    fn mask(&self, pid: u64) -> Mask {
        self.name(pid).map_or(Mask::MAX, |name| self.policy.mask(name.as_str()))
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// The user decided anew, from a trusted action: programs that run have
    /// what is decided for them now, and what is refused ends at once.
    /// Consent given to a run stays where nothing was changed for its name.
    pub fn decide(&mut self, policy: &Policy, backend: &mut (impl Backend + ?Sized)) {
        let before = core::mem::replace(&mut self.policy, *policy);
        for (pid, name) in self.names.into_iter().flatten() {
            let app = name.as_str();
            if before.access(app) == policy.access(app) || !self.permissions.grantable(pid, Permission::Network) { continue }
            // Neither can fail: the program is enrolled and verified.
            let _ = self.allow(pid, false, backend);
            let _ = self.begin(pid);
        }
        let masks = self.connections.map(|c| c.map(|c| (c.at, self.mask(c.pid))));
        backend.decide(policy, &|at| masks.iter().flatten().find(|(of, _)| *of == at).map(|(_, mask)| *mask));
    }

    /// Called exclusively by the trusted desktop consent action. Denial ends
    /// the program's connections before returning; what it had queued is not
    /// sent any more.
    pub fn allow(&mut self, pid: u64, allow: bool, backend: &mut (impl Backend + ?Sized)) -> Result<(), PermissionError> {
        if allow {
            if self.access(pid) == Access::Block { return Err(PermissionError::Blocked); }
            return self.permissions.grant(pid, Permission::Network);
        }
        for permission in [Permission::Network, Permission::Serve, Permission::ServeAll] {
            self.permissions.revoke(pid, permission)?;
        }
        for slot in &mut self.connections {
            if let Some(c) = slot.take_if(|c| c.pid == pid) { backend.reset(c.at); }
        }
        Ok(())
    }

    /// Also let the program be called, by this network or by everybody: from
    /// the same trusted action, and only on top of what `allow` gives.
    pub fn serve(&mut self, pid: u64, all: bool) -> Result<(), PermissionError> {
        if self.access(pid) == Access::Block { return Err(PermissionError::Blocked); }
        self.permissions.grant(pid, Permission::Network)?;
        self.permissions.grant(pid, Permission::Serve)?;
        if all { self.permissions.grant(pid, Permission::ServeAll) } else { Ok(()) }
    }

    pub fn allowed(&self, pid: u64) -> bool {
        self.permissions.allows(pid, Permission::Network)
    }

    /// It changes when something came that may be for `pid`.
    pub fn news(&self, pid: u64, backend: &(impl Backend + ?Sized)) -> u64 {
        if self.connections.iter().flatten().any(|c| c.pid == pid) { backend.news() } else { 0 }
    }
    pub fn retire(&mut self, pid: u64, backend: &mut (impl Backend + ?Sized)) {
        self.end(backend, |c| c.pid == pid);
        let _ = self.permissions.retire(pid);
        for entry in &mut self.names { entry.take_if(|(of, _)| *of == pid); }
    }

    /// End every connection. Handles are dead afterwards; consent stays.
    pub fn end_all(&mut self, backend: &mut (impl Backend + ?Sized)) {
        self.end(backend, |_| true);
    }

    fn end(&mut self, backend: &mut (impl Backend + ?Sized), ends: impl Fn(&Connection) -> bool) {
        for slot in &mut self.connections {
            if let Some(c) = slot.take_if(|c| ends(c)) { backend.close(c.at); }
        }
    }

    /// Every connection's owner, state and bytes not yet acknowledged.
    pub fn each(&self, backend: &(impl Backend + ?Sized), mut each: impl FnMut(u64, Result<Phase, Error>, usize)) {
        for c in self.connections.iter().flatten() {
            each(c.pid, backend.phase(c.at), backend.unsent(c.at));
        }
    }

    pub fn call(&mut self, pid: u64, number: u64, args: [u64; 3],
        backend: &mut (impl Backend + ?Sized), memory: &mut (impl UserMemory + ?Sized)) -> u64
    {
        self.execute(pid, number, args, backend, memory).unwrap_or_else(|error| (-(error as i64)) as u64)
    }

    fn connection(&self, pid: u64, handle: u64) -> Result<Connection, Error> {
        self.connections.iter().flatten().find(|c| c.pid == pid && c.handle == handle).copied().ok_or(Error::BadHandle)
    }

    /// The place for one more, and the handle after its own. One program
    /// cannot take every connection the others share.
    fn place(&self, pid: u64) -> Result<(usize, u64), Error> {
        let mine = self.connections.iter().flatten().filter(|c| c.pid == pid).count();
        let slot = self.connections.iter().position(Option::is_none).filter(|_| mine < CONNECTIONS_PER_APP).ok_or(Error::Busy)?;
        Ok((slot, self.next.checked_add(1).filter(|n| *n <= i64::MAX as u64).ok_or(Error::Io)?))
    }

    fn keep(&mut self, (slot, next): (usize, u64), pid: u64, at: usize, role: Role) -> u64 {
        let handle = core::mem::replace(&mut self.next, next);
        self.connections[slot] = Some(Connection { pid, handle, at, role });
        handle
    }

    fn execute(&mut self, pid: u64, number: u64, [a, b, c]: [u64; 3],
        backend: &mut (impl Backend + ?Sized), memory: &mut (impl UserMemory + ?Sized)) -> Result<u64, Error>
    {
        if pid == 0 { return Err(Error::Denied); }
        let allowed = self.allowed(pid);
        if number == SYS_NET_STATUS && a == STATUS_NETWORK && b == 0 && c == 0 {
            // Whether there is a network at all is no secret; its address is
            // not told.
            let now = backend.network();
            return Ok(if now.device { DEVICE } else { 0 } | if now.link { LINK } else { 0 }
                | if now.address.is_some() || now.address6.is_some() { ONLINE } else { 0 } | if allowed { ALLOWED } else { 0 }
                | if self.permissions.allows(pid, Permission::Serve) { SERVE } else { 0 }
                | if self.permissions.allows(pid, Permission::ServeAll) { SERVE_ALL } else { 0 });
        }
        if !is_net_call(number) { return Err(Error::NotImplemented); }
        // Before any other check: a program without the permission learns
        // nothing about handles or the network.
        if !allowed { return Err(Error::Denied); }
        match number {
            SYS_NET_STATUS if a == STATUS_CONNECTION && c == 0 => Ok(backend.phase(self.connection(pid, b)?.at)? as u64),
            SYS_NET_STATUS if a == STATUS_UNSENT && c == 0 => Ok(backend.unsent(self.connection(pid, b)?.at) as u64),
            SYS_NET_STATUS if a & 0xff == STATUS_OTHER && a >> 16 == 0 || a == STATUS_OWN => {
                let Connection { at, role, .. } = self.connection(pid, b)?;
                let who = if a == STATUS_OWN {
                    backend.own(at)?.ok_or(Error::Again)?
                } else {
                    // Listeners have nobody on the other side.
                    if matches!(role, Role::Listener | Role::Open) { return Err(Error::Invalid); }
                    if backend.phase(at)? == Phase::Connecting && backend.other(at, 0)?.is_none() { return Err(Error::Again); }
                    backend.other(at, (a >> 8) as usize)?.ok_or(Error::NoName)?
                };
                if memory.write(c, &who.bytes()) { Ok(0) } else { Err(Error::Fault) }
            }
            SYS_NET_CONNECT | SYS_NET_DATAGRAM => {
                let port = u16::try_from(c).ok().filter(|port| *port != 0).ok_or(Error::Invalid)?;
                if b == 0 || b > MAX_NAME as u64 || a.checked_add(b).is_none() { return Err(Error::Invalid); }
                let mut name = [0; MAX_NAME];
                let name = &mut name[..b as usize];
                if !memory.read(a, name) { return Err(Error::Fault); }
                let host = core::str::from_utf8(name).ok()
                    .filter(|host| host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')))
                    .ok_or(Error::Invalid)?;
                let place = self.place(pid)?;
                let (kind, role) = if number == SYS_NET_CONNECT { (Kind::Stream, Role::Stream) } else { (Kind::Datagram, Role::Datagram) };
                let at = backend.connect(self.mask(pid), kind, host, port)?;
                Ok(self.keep(place, pid, at, role))
            }
            SYS_NET_LISTEN if c == 0 => {
                if !self.permissions.allows(pid, Permission::Serve) { return Err(Error::Denied); }
                let port = u16::try_from(b).ok().filter(|port| *port != 0).ok_or(Error::Invalid)?;
                let (kind, role) = match a {
                    KIND_STREAM => (Kind::Stream, Role::Listener),
                    KIND_DATAGRAM => (Kind::Datagram, Role::Open),
                    _ => return Err(Error::Invalid),
                };
                let place = self.place(pid)?;
                let at = backend.listen(self.mask(pid), kind, port, self.permissions.allows(pid, Permission::ServeAll))?;
                Ok(self.keep(place, pid, at, role))
            }
            SYS_NET_ACCEPT if c == 0 => {
                let listener = self.connection(pid, a)?;
                if listener.role != Role::Listener { return Err(Error::Invalid); }
                // Before a caller is taken: where it and its address go. Zeros
                // written now show that the address can be written later.
                let place = self.place(pid)?;
                if b != 0 && !memory.write(b, &[0; ADDRESS]) { return Err(Error::Fault); }
                let (at, who) = backend.accept(listener.at)?.ok_or(Error::Again)?;
                if b != 0 && !memory.write(b, &who.bytes()) {
                    backend.reset(at);
                    return Err(Error::Fault);
                }
                Ok(self.keep(place, pid, at, Role::Stream))
            }
            SYS_NET_SEND_TO | SYS_NET_RECEIVE_FROM => {
                let socket = self.connection(pid, a)?;
                if socket.role != Role::Open || b.checked_add(c).is_none() { return Err(Error::Invalid); }
                let mut letter = [0; ADDRESS + MAX_DATAGRAM];
                if number == SYS_NET_SEND_TO {
                    let letter = letter.get_mut(..usize::try_from(c).unwrap_or(usize::MAX)).filter(|letter| letter.len() > ADDRESS).ok_or(Error::Invalid)?;
                    if !memory.read(b, letter) { return Err(Error::Fault); }
                    let (head, data) = letter.split_first_chunk().ok_or(Error::Invalid)?;
                    return match backend.send_to(socket.at, Address::read(head).ok_or(Error::Invalid)?, data)? {
                        0 => Err(Error::Again),
                        n => Ok(n as u64),
                    };
                }
                // Never a part of a datagram.
                if c < letter.len() as u64 { return Err(Error::Invalid); }
                let (from, n) = backend.peek_from(socket.at, &mut letter[ADDRESS..])?.ok_or(Error::Again)?;
                letter[..ADDRESS].copy_from_slice(&from.bytes());
                if !memory.write(b, letter.get(..ADDRESS + n).ok_or(Error::Io)?) { return Err(Error::Fault); }
                backend.consume(socket.at, n);
                Ok(n as u64)
            }
            SYS_NET_SEND | SYS_NET_RECEIVE => {
                let Connection { at, role, .. } = self.connection(pid, a)?;
                let bytes = match role {
                    Role::Stream => 1..=MAX_BYTES as u64,
                    Role::Datagram if number == SYS_NET_SEND => 1..=MAX_DATAGRAM as u64,
                    // Never a part of a datagram.
                    Role::Datagram => MAX_DATAGRAM as u64..=u64::MAX,
                    Role::Listener | Role::Open => return Err(Error::Invalid),
                };
                if !bytes.contains(&c) || b.checked_add(c).is_none() { return Err(Error::Invalid); }
                let mut data = [0; MAX_DATAGRAM];
                let data = &mut data[..c.min(MAX_DATAGRAM as u64) as usize];
                if number == SYS_NET_SEND {
                    if !memory.read(b, data) { return Err(Error::Fault); }
                    return match backend.send(at, data)? {
                        0 => Err(Error::Again),
                        n => Ok(n as u64),
                    };
                }
                let n = backend.peek(at, data)?;
                if n > data.len() { return Err(Error::Io); }
                if n == 0 {
                    // 0 is the end of the stream.
                    return if backend.phase(at)? == Phase::Finished { Ok(0) } else { Err(Error::Again) };
                }
                if !memory.write(b, &data[..n]) { return Err(Error::Fault); }
                backend.consume(at, n);
                Ok(n as u64)
            }
            // Only this side is done (ADR-0519).
            SYS_NET_CLOSE if b == 1 && c == 0 => {
                let Connection { at, role: Role::Stream, .. } = self.connection(pid, a)? else { return Err(Error::Invalid) };
                backend.finish(at).map(|()| 0)
            }
            SYS_NET_CLOSE if b == 0 && c == 0 => {
                self.connection(pid, a)?;
                self.end(backend, |c| c.pid == pid && c.handle == a);
                Ok(0)
            }
            _ => Err(Error::Invalid),
        }
    }
}

impl<const SLOTS: usize> Default for Service<SLOTS> {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ELF: &[u8] = b"\x7fELF-approved";
    const A: u64 = 3;
    const B: u64 = 4;
    /// What B and A are called.
    const NAMES: [&str; 2] = ["ask", "fetch"];

    #[derive(Default)]
    struct Net {
        online: Network,
        open: [Option<Result<Phase, Error>>; 8],
        sent: Vec<u8>,
        room: usize,
        received: Vec<u8>,
        asked: Vec<(String, u16)>,
        resets: usize,
        callers: Vec<Address>,
        letters: Vec<(Address, Vec<u8>)>,
        listening: Vec<(Kind, u16, bool)>,
        masks: Vec<Mask>,
        decided: Vec<(bool, [Option<Mask>; 3])>,
    }
    impl Backend for Net {
        fn network(&self) -> Network { self.online }
        fn news(&self) -> u64 { 5 }
        fn decide(&mut self, policy: &Policy, mask: &dyn Fn(usize) -> Option<Mask>) {
            self.decided.push((policy.off, core::array::from_fn(mask)));
        }
        fn connect(&mut self, mask: Mask, _: Kind, host: &str, port: u16) -> Result<usize, Error> {
            if self.online.address.is_none() { return Err(Error::Offline); }
            self.masks.push(mask);
            self.asked.push((host.into(), port));
            let at = self.open.iter().position(Option::is_none).ok_or(Error::Busy)?;
            self.open[at] = Some(Ok(Phase::Open));
            Ok(at)
        }
        fn listen(&mut self, _: Mask, kind: Kind, port: u16, all: bool) -> Result<usize, Error> {
            self.listening.push((kind, port, all));
            let at = self.open.iter().position(Option::is_none).ok_or(Error::Busy)?;
            self.open[at] = Some(Ok(Phase::Open));
            Ok(at)
        }
        fn accept(&mut self, _: usize) -> Result<Option<(usize, Address)>, Error> {
            let Some(who) = self.callers.pop() else { return Ok(None) };
            let at = self.open.iter().position(Option::is_none).ok_or(Error::Busy)?;
            self.open[at] = Some(Ok(Phase::Open));
            Ok(Some((at, who)))
        }
        fn send_to(&mut self, _: usize, to: Address, data: &[u8]) -> Result<usize, Error> {
            self.letters.push((to, data.into()));
            Ok(data.len())
        }
        fn peek_from(&self, _: usize, data: &mut [u8]) -> Result<Option<(Address, usize)>, Error> {
            Ok(self.letters.first().map(|(from, letter)| { data[..letter.len()].copy_from_slice(letter); (*from, letter.len()) }))
        }
        fn phase(&self, at: usize) -> Result<Phase, Error> { self.open[at].unwrap() }
        fn other(&self, at: usize, n: usize) -> Result<Option<Address>, Error> {
            self.phase(at)?;
            Ok(self.callers.get(n).copied())
        }
        fn own(&self, at: usize) -> Result<Option<Address>, Error> {
            self.phase(at).map(|_| self.online.address.map(|ip| Address::V4(ip, 49152)))
        }
        fn finish(&mut self, at: usize) -> Result<(), Error> {
            self.phase(at)?;
            self.sent.extend(b"FIN");
            Ok(())
        }
        fn unsent(&self, _: usize) -> usize { self.sent.len() }
        fn send(&mut self, at: usize, data: &[u8]) -> Result<usize, Error> {
            self.phase(at)?;
            let n = data.len().min(self.room);
            self.sent.extend(&data[..n]);
            self.room -= n;
            Ok(n)
        }
        fn peek(&self, at: usize, data: &mut [u8]) -> Result<usize, Error> {
            if self.received.is_empty() { self.phase(at)?; }
            let n = data.len().min(self.received.len());
            data[..n].copy_from_slice(&self.received[..n]);
            Ok(n)
        }
        fn consume(&mut self, _: usize, n: usize) {
            if self.letters.is_empty() { self.received.drain(..n); } else { self.letters.remove(0); }
        }
        fn close(&mut self, at: usize) { assert!(self.open[at].take().is_some(), "closed twice"); }
        fn reset(&mut self, at: usize) { self.close(at); self.resets += 1; }
    }

    struct Memory { bytes: [u8; 4096], broken: bool }
    impl UserMemory for Memory {
        fn read(&mut self, at: u64, out: &mut [u8]) -> bool {
            let Some(from) = self.bytes.get(at as usize..at as usize + out.len()) else { return false };
            out.copy_from_slice(from);
            true
        }
        fn write(&mut self, at: u64, data: &[u8]) -> bool {
            if self.broken { return false; }
            self.bytes[at as usize..at as usize + data.len()].copy_from_slice(data);
            true
        }
    }

    fn up() -> Net {
        let online = Network { device: true, link: true, address: Some([10, 0, 2, 15]), ..Network::default() };
        Net { online, room: 1 << 20, ..Net::default() }
    }
    fn setup() -> (Service<4>, Net, Memory) {
        let mut service = Service::new();
        for pid in [A, B] {
            service.enroll(pid, NAMES[pid as usize % 2], ELF, Some(ELF)).unwrap();
            service.allow(pid, true, &mut NoDevice).unwrap();
        }
        let mut memory = Memory { bytes: [0; 4096], broken: false };
        memory.bytes[..11].copy_from_slice(b"wolfos.test");
        (service, up(), memory)
    }
    fn no(error: Error) -> u64 { (-(error as i64)) as u64 }

    #[test]
    fn nothing_works_without_consent_and_little_is_told() {
        let (mut s, mut net, mut m) = setup();
        let h = s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m);
        assert_eq!(s.call(A, SYS_NET_STATUS, [0; 3], &mut net, &mut m), DEVICE | LINK | ONLINE | ALLOWED);
        s.allow(A, false, &mut net).unwrap();
        assert!(net.open.iter().all(Option::is_none), "its connection ended with the permission");
        assert_eq!(net.resets, 1, "and nothing it had queued goes on");
        assert_eq!(s.call(A, SYS_NET_STATUS, [0; 3], &mut net, &mut m), DEVICE | LINK | ONLINE);
        for (n, args) in [(SYS_NET_CONNECT, [0, 11, 80]), (SYS_NET_SEND, [h, 0, 4]), (SYS_NET_RECEIVE, [h, 0, 4]),
            (SYS_NET_CLOSE, [h, 0, 0]), (SYS_NET_STATUS, [1, h, 0]), (SYS_NET_STATUS, [9, 9, 9])] {
            assert_eq!(s.call(A, n, args, &mut net, &mut m), no(Error::Denied));
        }
        s.allow(A, true, &mut net).unwrap();
        assert_eq!(s.call(A, SYS_NET_SEND, [h, 0, 4], &mut net, &mut m), no(Error::BadHandle), "consent revives no handle");
        // An image the kernel does not know cannot be allowed.
        s.enroll(9, "ask", ELF, None).unwrap();
        assert_eq!(s.allow(9, true, &mut net), Err(PermissionError::UnverifiedImage));
        assert_eq!((s.decided(9, false), s.decided(9, true)), (Some(false), Some(false)));
        assert_eq!(s.enroll(10, "ask", b"other", Some(ELF)), Err(PermissionError::ImageMismatch));
        // One of an installed package can, once that is known.
        s.enroll(11, "plot", ELF, None).unwrap();
        s.vouch(11).unwrap();
        assert_eq!((s.decided(11, false), s.decided(11, true)), (None, None));
        s.allow(11, true, &mut net).unwrap();
        assert_eq!((s.decided(11, false), s.decided(11, true)), (Some(true), None));
        s.serve(11, false).unwrap();
        assert_eq!(s.decided(11, true), Some(true));
        // What the person decided for its name holds for it as well.
        s.decide(&Policy::parse("app plot block\n").unwrap(), &mut net);
        assert_eq!((s.decided(11, false), s.decided(11, true)), (Some(false), Some(false)));
        assert_eq!(s.call(0, SYS_NET_STATUS, [0; 3], &mut net, &mut m), no(Error::Denied));
    }

    #[test]
    fn what_the_user_decided_for_a_program_holds_from_its_start_and_at_once() {
        let policy = |text| Policy::parse(text).unwrap();
        let (mut s, mut net, mut m) = (Service::<4>::new(), up(), setup().2);
        let status = |s: &mut Service<4>, net: &mut Net, m: &mut Memory, pid| s.call(pid, SYS_NET_STATUS, [0; 3], net, m) & (ALLOWED | SERVE | SERVE_ALL);
        s.decide(&policy("app fetch allow\napp serve serve\napp ask block\nrule block any 25\nrule block any for ask\n"), &mut net);
        s.enroll(1, "fetch", ELF, Some(ELF)).unwrap();
        s.enroll(2, "serve", ELF, Some(ELF)).unwrap();
        // The name alone is nothing: this image is not the kernel's.
        s.enroll(3, "fetch", ELF, None).unwrap();
        s.enroll(4, "ask", ELF, Some(ELF)).unwrap();
        assert_eq!([1, 2, 3, 4].map(|pid| status(&mut s, &mut net, &mut m, pid)), [ALLOWED, ALLOWED | SERVE, 0, 0]);
        assert_eq!((s.allow(4, true, &mut net), s.serve(4, true)), (Err(PermissionError::Blocked), Err(PermissionError::Blocked)));
        for pid in [1, 2] { s.call(pid, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m); }
        assert_eq!(net.masks, [1, 1], "the rule about another program is not theirs");
        // Changing one leaves the other's connection.
        s.decide(&policy("network off\napp fetch allow\nrule block any for fetch\n"), &mut net);
        assert_eq!(net.resets, 1);
        assert_eq!(net.decided[1], (true, [Some(1), None, None]));
        assert_eq!([1, 2, 4].map(|pid| status(&mut s, &mut net, &mut m, pid)), [ALLOWED, 0, 0]);
        s.allow(4, true, &mut net).unwrap();
        // Consent for one run survives a change that is not about it.
        s.decide(&policy("app serve serve-all\n"), &mut net);
        assert_eq!([1, 2, 4].map(|pid| status(&mut s, &mut net, &mut m, pid)), [0, ALLOWED | SERVE | SERVE_ALL, ALLOWED]);
        // A process that ended leaves its place to others.
        for pid in 1..5 { s.retire(pid, &mut net); }
        for pid in 5..50 {
            s.enroll(pid, "serve", ELF, Some(ELF)).unwrap();
            assert_eq!(status(&mut s, &mut net, &mut m, pid), ALLOWED | SERVE | SERVE_ALL);
            s.retire(pid, &mut net);
        }
    }

    #[test]
    fn a_connection_is_its_owners_only() {
        let (mut s, mut net, mut m) = setup();
        let h = s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m);
        assert_eq!(net.asked, [("wolfos.test".into(), 80)]);
        for (n, args) in [(SYS_NET_SEND, [h, 0, 4]), (SYS_NET_RECEIVE, [h, 0, 4]), (SYS_NET_CLOSE, [h, 0, 0]),
            (SYS_NET_STATUS, [1, h, 0]), (SYS_NET_STATUS, [2, h, 0])] {
            assert_eq!(s.call(B, n, args, &mut net, &mut m), no(Error::BadHandle));
        }
        assert_eq!(s.call(A, SYS_NET_SEND, [h, 0, 6], &mut net, &mut m), 6);
        assert_eq!(net.sent, b"wolfos");
        assert_eq!(s.call(A, SYS_NET_STATUS, [2, h, 0], &mut net, &mut m), 6);
        assert_eq!(s.call(A, SYS_NET_CLOSE, [h, 0, 0], &mut net, &mut m), 0);
        assert_eq!(s.call(A, SYS_NET_CLOSE, [h, 0, 0], &mut net, &mut m), no(Error::BadHandle));
    }

    #[test]
    fn the_network_has_news_only_for_who_has_a_connection() {
        let (mut s, mut net, mut m) = setup();
        let h = s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m);
        assert_eq!([A, B].map(|pid| s.news(pid, &net)), [5, 0]);
        s.call(A, SYS_NET_CLOSE, [h, 0, 0], &mut net, &mut m);
        assert_eq!(s.news(A, &net), 0);
    }

    #[test]
    fn connections_are_bounded_and_end_with_their_program() {
        let (mut s, mut net, mut m) = setup();
        for _ in 0..CONNECTIONS_PER_APP { assert!(s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m) < 10); }
        assert_eq!(s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m), no(Error::Busy));
        assert!(s.call(B, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m) < 10);
        let mut seen = vec![];
        s.each(&net, |pid, phase, _| seen.push((pid, phase)));
        let mut want = vec![(A, Ok(Phase::Open)); CONNECTIONS_PER_APP];
        want.push((B, Ok(Phase::Open)));
        assert_eq!(seen, want);
        s.retire(A, &mut net);
        assert_eq!(net.open.iter().flatten().count(), 1);
        assert!(!s.allowed(A));
        s.end_all(&mut net);
        assert_eq!(net.open.iter().flatten().count(), 0);
        assert!(s.allowed(B));
    }

    #[test]
    fn a_stream_gives_what_arrived_before_its_end_or_failure() {
        let (mut s, mut net, mut m) = setup();
        let h = s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m);
        let mut receive = |net: &mut Net, m: &mut Memory, n| s.call(A, SYS_NET_RECEIVE, [h, 100, n], net, m);
        assert_eq!(receive(&mut net, &mut m, 8), no(Error::Again));
        net.received = b"hello".into();
        m.broken = true;
        assert_eq!(receive(&mut net, &mut m, 8), no(Error::Fault));
        m.broken = false;
        assert_eq!(receive(&mut net, &mut m, 3), 3, "nothing was lost to the fault");
        net.open[0] = Some(Ok(Phase::Finished));
        assert_eq!(receive(&mut net, &mut m, 8), 2);
        assert_eq!(&m.bytes[100..103], b"lol");
        assert_eq!(receive(&mut net, &mut m, 8), 0);
        net.open[0] = Some(Err(Error::Reset));
        assert_eq!(receive(&mut net, &mut m, 8), no(Error::Reset));
        net.room = 0;
        net.open[0] = Some(Ok(Phase::Open));
        assert_eq!(s.call(A, SYS_NET_SEND, [h, 0, 4], &mut net, &mut m), no(Error::Again));
    }

    #[test]
    fn bad_arguments_reach_no_backend() {
        let (mut s, mut net, mut m) = setup();
        m.bytes[200..204].copy_from_slice(b"a b\n");
        for args in [[0, 0, 80], [0, 254, 80], [0, 11, 0], [0, 11, 65536], [u64::MAX, 11, 80], [200, 4, 80]] {
            assert_eq!(s.call(A, SYS_NET_CONNECT, args, &mut net, &mut m), no(Error::Invalid), "{args:?}");
        }
        assert_eq!(s.call(A, SYS_NET_CONNECT, [5000, 11, 80], &mut net, &mut m), no(Error::Fault));
        assert!(net.asked.is_empty());
        let h = s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m);
        for args in [[h, 0, 0], [h, 0, 1025], [h, u64::MAX, 2]] {
            assert_eq!(s.call(A, SYS_NET_SEND, args, &mut net, &mut m), no(Error::Invalid));
            assert_eq!(s.call(A, SYS_NET_RECEIVE, args, &mut net, &mut m), no(Error::Invalid));
        }
        assert_eq!(s.call(A, SYS_NET_CLOSE, [h, 2, 0], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(A, SYS_NET_STATUS, [5, h, 0], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(A, 73, [0; 3], &mut net, &mut m), no(Error::NotImplemented));
    }

    #[test]
    fn being_called_needs_its_own_consent() {
        let (mut s, mut net, mut m) = setup();
        for kind in [KIND_STREAM, KIND_DATAGRAM] {
            assert_eq!(s.call(A, SYS_NET_LISTEN, [kind, 80, 0], &mut net, &mut m), no(Error::Denied));
        }
        assert!(net.listening.is_empty());
        s.serve(A, false).unwrap();
        assert_eq!(s.call(A, SYS_NET_STATUS, [0; 3], &mut net, &mut m), DEVICE | LINK | ONLINE | ALLOWED | SERVE);
        assert_eq!(s.call(B, SYS_NET_LISTEN, [0, 80, 0], &mut net, &mut m), no(Error::Denied));
        for args in [[2, 80, 0], [0, 0, 0], [0, 65536, 0], [0, 80, 1]] {
            assert_eq!(s.call(A, SYS_NET_LISTEN, args, &mut net, &mut m), no(Error::Invalid));
        }
        let h = s.call(A, SYS_NET_LISTEN, [0, 80, 0], &mut net, &mut m);
        let accept = |s: &mut Service<4>, net: &mut Net, m: &mut Memory, at| s.call(A, SYS_NET_ACCEPT, [h, at, 0], net, m);
        assert_eq!(accept(&mut s, &mut net, &mut m, 100), no(Error::Again));
        for (n, args) in [(SYS_NET_SEND, [h, 0, 4]), (SYS_NET_RECEIVE, [h, 0, 4]), (SYS_NET_SEND_TO, [h, 0, 40]), (SYS_NET_RECEIVE_FROM, [h, 0, 1256])] {
            assert_eq!(s.call(A, n, args, &mut net, &mut m), no(Error::Invalid));
        }
        let who = Address::V6([7; 16], 4000);
        net.callers = vec![who; 9];
        m.broken = true;
        assert_eq!(accept(&mut s, &mut net, &mut m, 100), no(Error::Fault));
        assert_eq!(net.callers.len(), 9, "nobody was lost to the fault");
        m.broken = false;
        let caller = accept(&mut s, &mut net, &mut m, 100);
        assert_eq!(Address::read(m.bytes[100..124].try_into().unwrap()), Some(who));
        assert_eq!(s.call(A, SYS_NET_SEND, [caller, 0, 4], &mut net, &mut m), 4);
        assert_eq!(s.call(A, SYS_NET_ACCEPT, [caller, 0, 0], &mut net, &mut m), no(Error::Invalid));
        for _ in 2..CONNECTIONS_PER_APP { assert!(accept(&mut s, &mut net, &mut m, 0) < 20); }
        assert_eq!(accept(&mut s, &mut net, &mut m, 0), no(Error::Busy));
        // Taken back, everything ends, and it is no longer called.
        s.allow(A, false, &mut net).unwrap();
        assert_eq!(net.resets, CONNECTIONS_PER_APP);
        s.allow(A, true, &mut net).unwrap();
        assert_eq!(s.call(A, SYS_NET_LISTEN, [0, 80, 0], &mut net, &mut m), no(Error::Denied));
        s.serve(A, true).unwrap();
        s.call(A, SYS_NET_LISTEN, [1, 81, 0], &mut net, &mut m);
        assert_eq!(net.listening, [(Kind::Stream, 80, false), (Kind::Datagram, 81, true)]);
        assert_eq!(s.enroll(9, "ask", ELF, None).and_then(|()| s.serve(9, false)), Err(PermissionError::UnverifiedImage));
    }

    #[test]
    fn datagrams_stay_whole_and_name_their_sender() {
        let (mut s, mut net, mut m) = setup();
        let h = s.call(A, SYS_NET_DATAGRAM, [0, 11, 53], &mut net, &mut m);
        assert_eq!(s.call(A, SYS_NET_SEND, [h, 0, 1232], &mut net, &mut m), 1232);
        assert_eq!(s.call(A, SYS_NET_SEND, [h, 0, 1233], &mut net, &mut m), no(Error::Invalid));
        net.received = vec![5; 100];
        assert_eq!(s.call(A, SYS_NET_RECEIVE, [h, 100, 1231], &mut net, &mut m), no(Error::Invalid), "none is cut");
        assert_eq!(s.call(A, SYS_NET_RECEIVE, [h, 100, 4000], &mut net, &mut m), 100);
        s.serve(A, false).unwrap();
        let h = s.call(A, SYS_NET_LISTEN, [1, 53, 0], &mut net, &mut m);
        let to = Address::V4([10, 0, 2, 9], 53);
        m.bytes[200..224].copy_from_slice(&to.bytes());
        m.bytes[224..226].copy_from_slice(b"hi");
        assert_eq!(s.call(A, SYS_NET_SEND_TO, [h, 200, 26], &mut net, &mut m), 2);
        assert_eq!(net.letters, [(to, b"hi".to_vec())]);
        assert_eq!(s.call(A, SYS_NET_RECEIVE_FROM, [h, 300, 1255], &mut net, &mut m), no(Error::Invalid));
        m.broken = true;
        assert_eq!(s.call(A, SYS_NET_RECEIVE_FROM, [h, 300, 1256], &mut net, &mut m), no(Error::Fault));
        m.broken = false;
        assert_eq!(s.call(A, SYS_NET_RECEIVE_FROM, [h, 300, 1256], &mut net, &mut m), 2);
        assert_eq!(m.bytes[300..326], m.bytes[200..226]);
        assert_eq!(s.call(A, SYS_NET_RECEIVE_FROM, [h, 300, 1256], &mut net, &mut m), no(Error::Again));
        assert_eq!(s.call(A, SYS_NET_SEND_TO, [h, 200, 24], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(A, SYS_NET_SEND_TO, [h, 200, 1257], &mut net, &mut m), no(Error::Invalid));
        for (at, byte) in [(200, 5), (201, 1), (204, 1), (223, 1)] {
            let was = core::mem::replace(&mut m.bytes[at], byte);
            assert_eq!(s.call(A, SYS_NET_SEND_TO, [h, 200, 26], &mut net, &mut m), no(Error::Invalid));
            m.bytes[at] = was;
        }
    }

    #[test]
    fn a_connection_says_who_is_at_both_ends() {
        let (mut s, mut net, mut m) = setup();
        let h = s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m);
        net.open[0] = Some(Ok(Phase::Connecting));
        assert_eq!(s.call(A, SYS_NET_STATUS, [3, h, 100], &mut net, &mut m), no(Error::Again), "its name is not found yet");
        let two = [Address::V6([1; 16], 80), Address::V4([10, 0, 2, 9], 80)];
        (net.callers, net.open[0]) = (two.to_vec(), Some(Ok(Phase::Open)));
        for (n, who) in two.iter().enumerate() {
            assert_eq!(s.call(A, SYS_NET_STATUS, [3 | (n as u64) << 8, h, 100], &mut net, &mut m), 0);
            assert_eq!(m.bytes[100..124], who.bytes());
        }
        assert_eq!(s.call(A, SYS_NET_STATUS, [3 | 2 << 8, h, 100], &mut net, &mut m), no(Error::NoName));
        assert_eq!(s.call(A, SYS_NET_STATUS, [4, h, 100], &mut net, &mut m), 0);
        assert_eq!(m.bytes[100..124], Address::V4(net.online.address.unwrap(), 49152).bytes());
        assert_eq!(s.call(A, SYS_NET_STATUS, [4 | 1 << 8, h, 100], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(A, SYS_NET_STATUS, [3 | 1 << 16, h, 100], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(B, SYS_NET_STATUS, [3, h, 100], &mut net, &mut m), no(Error::BadHandle));
        m.broken = true;
        assert_eq!(s.call(A, SYS_NET_STATUS, [3, h, 100], &mut net, &mut m), no(Error::Fault));
        m.broken = false;
        assert_eq!(s.call(A, SYS_NET_CLOSE, [h, 1, 0], &mut net, &mut m), 0);
        assert_eq!(net.sent, b"FIN");
        assert_eq!(s.call(A, SYS_NET_STATUS, [1, h, 0], &mut net, &mut m), 1, "it is still there");
        net.open[0] = Some(Err(Error::NoName));
        assert_eq!(s.call(A, SYS_NET_STATUS, [3, h, 100], &mut net, &mut m), no(Error::NoName), "why it failed");
        s.serve(A, false).unwrap();
        let l = s.call(A, SYS_NET_LISTEN, [0, 53, 0], &mut net, &mut m);
        assert_eq!(s.call(A, SYS_NET_STATUS, [3, l, 100], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(A, SYS_NET_CLOSE, [l, 1, 0], &mut net, &mut m), no(Error::Invalid));
    }

    #[test]
    fn without_a_network_every_call_answers_at_once() {
        let (mut s, _, mut m) = setup();
        assert_eq!(s.call(A, SYS_NET_STATUS, [0; 3], &mut NoDevice, &mut m), ALLOWED);
        assert_eq!(s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut NoDevice, &mut m), no(Error::NoDevice));
        let mut net = up();
        net.online.address = None;
        assert_eq!(s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m), no(Error::Offline));
    }
}
