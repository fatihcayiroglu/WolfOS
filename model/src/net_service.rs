//! The bounded, PID-scoped connection service (ADR-0431). A program
//! names a host and a port and gets a handle to a byte stream; it never sees
//! a packet, an interface or another program's connection.
//!
//! Default deny: the user allows one verified program at a time, and taking
//! the permission back ends its connections. Without a device, or without a
//! network, every call answers at once and the rest of the system goes on.
use crate::app_permissions::{AppPermissions, Permission, PermissionError};
pub use crate::audio_service::UserMemory;

pub const SYS_NET_STATUS: u64 = 68;
pub const SYS_NET_CONNECT: u64 = 69;
pub const SYS_NET_SEND: u64 = 70;
pub const SYS_NET_RECEIVE: u64 = 71;
pub const SYS_NET_CLOSE: u64 = 72;
/// The most bytes one call moves.
pub const MAX_BYTES: usize = 1024;
/// A host name's or address's longest text (RFC 1035: 253 characters).
pub const MAX_NAME: usize = 253;
/// Connections of all programs together, and of one.
pub const CONNECTIONS: usize = 6;
pub const CONNECTIONS_PER_APP: usize = 2;
/// What `SYS_NET_STATUS` reports, in its first argument: the network; or,
/// for the handle in the second, the connection's `Phase`, or the bytes sent
/// but not yet acknowledged by the other side.
pub const STATUS_NETWORK: u64 = 0;
pub const STATUS_CONNECTION: u64 = 1;
pub const STATUS_UNSENT: u64 = 2;
/// Bits of `STATUS_NETWORK`: a device was admitted, its link is up, it has an
/// address, and the caller may use it.
pub const DEVICE: u64 = 1;
pub const LINK: u64 = 2;
pub const ONLINE: u64 = 4;
pub const ALLOWED: u64 = 8;

pub const fn is_net_call(number: u64) -> bool {
    number >= SYS_NET_STATUS && number <= SYS_NET_CLOSE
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
}

/// Only an admitted, kernel-owned interface implements this. A connection is
/// a number the backend chose, valid until `close`; after a failure every
/// call on it gives the reason. All operations are bounded and nonblocking.
/// `peek` must not consume until `consume` is called.
pub trait Backend {
    fn network(&self) -> Network;
    /// Follow the hardware and the clock.
    fn poll(&mut self) {}
    /// Start to look `host` up, unless it is an address, and to connect.
    fn connect(&mut self, host: &str, port: u16) -> Result<usize, Error>;
    fn phase(&self, connection: usize) -> Result<Phase, Error>;
    fn unsent(&self, connection: usize) -> usize;
    /// Take as much as there is room for; how much that was.
    fn send(&mut self, connection: usize, data: &[u8]) -> Result<usize, Error>;
    fn peek(&self, connection: usize, data: &mut [u8]) -> Result<usize, Error>;
    fn consume(&mut self, connection: usize, bytes: usize);
    /// Forget the connection. What was accepted is still sent.
    fn close(&mut self, connection: usize);
    /// Forget the connection and send nothing more of it.
    fn reset(&mut self, connection: usize);
    /// End everything, as before the machine stops.
    fn stop(&mut self) {}
}

/// Normal boot has no admitted network device yet.
pub struct NoDevice;
impl Backend for NoDevice {
    fn network(&self) -> Network { Network::default() }
    fn connect(&mut self, _: &str, _: u16) -> Result<usize, Error> { Err(Error::NoDevice) }
    fn phase(&self, _: usize) -> Result<Phase, Error> { Err(Error::NoDevice) }
    fn unsent(&self, _: usize) -> usize { 0 }
    fn send(&mut self, _: usize, _: &[u8]) -> Result<usize, Error> { Err(Error::NoDevice) }
    fn peek(&self, _: usize, _: &mut [u8]) -> Result<usize, Error> { Err(Error::NoDevice) }
    fn consume(&mut self, _: usize, _: usize) {}
    fn close(&mut self, _: usize) {}
    fn reset(&mut self, _: usize) {}
}

#[derive(Clone, Copy)]
struct Connection { pid: u64, handle: u64, at: usize }

pub struct Service<const SLOTS: usize> {
    permissions: AppPermissions<SLOTS>,
    connections: [Option<Connection>; CONNECTIONS],
    next: u64,
}

impl<const SLOTS: usize> Service<SLOTS> {
    pub const fn new() -> Self {
        Self { permissions: AppPermissions::new(), connections: [None; CONNECTIONS], next: 1 }
    }

    /// The process was admitted, not merely named by an untrusted caller. Only
    /// one that runs an image the kernel approves can be allowed later.
    pub fn enroll(&mut self, pid: u64, admitted: &[u8], approved: Option<&'static [u8]>) -> Result<(), PermissionError> {
        self.permissions.enroll(pid)?;
        if let Some(approved) = approved
            && let Err(error) = self.permissions.bind_verified_image(pid, admitted, approved)
        {
            let _ = self.permissions.retire(pid);
            return Err(error);
        }
        Ok(())
    }

    /// Called exclusively by the trusted desktop consent action. Denial ends
    /// the program's connections before returning; what it had queued is not
    /// sent any more.
    pub fn allow(&mut self, pid: u64, allow: bool, backend: &mut (impl Backend + ?Sized)) -> Result<(), PermissionError> {
        if allow {
            return self.permissions.grant(pid, Permission::Network);
        }
        self.permissions.revoke(pid, Permission::Network)?;
        for slot in &mut self.connections {
            if let Some(c) = slot.take_if(|c| c.pid == pid) { backend.reset(c.at); }
        }
        Ok(())
    }

    pub fn allowed(&self, pid: u64) -> bool {
        self.permissions.allows(pid, Permission::Network)
    }

    pub fn retire(&mut self, pid: u64, backend: &mut (impl Backend + ?Sized)) {
        self.end(backend, |c| c.pid == pid);
        let _ = self.permissions.retire(pid);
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

    fn connection(&self, pid: u64, handle: u64) -> Result<usize, Error> {
        self.connections.iter().flatten().find(|c| c.pid == pid && c.handle == handle).map(|c| c.at).ok_or(Error::BadHandle)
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
                | if now.address.is_some() { ONLINE } else { 0 } | if allowed { ALLOWED } else { 0 });
        }
        if !is_net_call(number) { return Err(Error::NotImplemented); }
        // Before any other check: a program without the permission learns
        // nothing about handles or the network.
        if !allowed { return Err(Error::Denied); }
        match number {
            SYS_NET_STATUS if a == STATUS_CONNECTION && c == 0 => Ok(backend.phase(self.connection(pid, b)?)? as u64),
            SYS_NET_STATUS if a == STATUS_UNSENT && c == 0 => Ok(backend.unsent(self.connection(pid, b)?) as u64),
            SYS_NET_CONNECT => {
                let port = u16::try_from(c).ok().filter(|port| *port != 0).ok_or(Error::Invalid)?;
                if b == 0 || b > MAX_NAME as u64 || a.checked_add(b).is_none() { return Err(Error::Invalid); }
                let mut name = [0; MAX_NAME];
                let name = &mut name[..b as usize];
                if !memory.read(a, name) { return Err(Error::Fault); }
                let host = core::str::from_utf8(name).ok()
                    .filter(|host| host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-')))
                    .ok_or(Error::Invalid)?;
                // One program cannot take every connection the others share.
                let mine = self.connections.iter().flatten().filter(|c| c.pid == pid).count();
                let slot = self.connections.iter().position(Option::is_none).filter(|_| mine < CONNECTIONS_PER_APP)
                    .ok_or(Error::Busy)?;
                let next = self.next.checked_add(1).filter(|n| *n <= i64::MAX as u64).ok_or(Error::Io)?;
                let at = backend.connect(host, port)?;
                let handle = core::mem::replace(&mut self.next, next);
                self.connections[slot] = Some(Connection { pid, handle, at });
                Ok(handle)
            }
            SYS_NET_SEND | SYS_NET_RECEIVE => {
                let at = self.connection(pid, a)?;
                if c == 0 || c > MAX_BYTES as u64 || b.checked_add(c).is_none() { return Err(Error::Invalid); }
                let mut data = [0; MAX_BYTES];
                let data = &mut data[..c as usize];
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

    #[derive(Default)]
    struct Net {
        online: Network,
        open: [Option<Result<Phase, Error>>; 8],
        sent: Vec<u8>,
        room: usize,
        received: Vec<u8>,
        asked: Vec<(String, u16)>,
        resets: usize,
    }
    impl Backend for Net {
        fn network(&self) -> Network { self.online }
        fn connect(&mut self, host: &str, port: u16) -> Result<usize, Error> {
            if self.online.address.is_none() { return Err(Error::Offline); }
            self.asked.push((host.into(), port));
            let at = self.open.iter().position(Option::is_none).ok_or(Error::Busy)?;
            self.open[at] = Some(Ok(Phase::Open));
            Ok(at)
        }
        fn phase(&self, at: usize) -> Result<Phase, Error> { self.open[at].unwrap() }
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
        fn consume(&mut self, _: usize, n: usize) { self.received.drain(..n); }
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
            service.enroll(pid, ELF, Some(ELF)).unwrap();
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
        s.enroll(9, ELF, None).unwrap();
        assert_eq!(s.allow(9, true, &mut net), Err(PermissionError::UnverifiedImage));
        assert_eq!(s.enroll(10, b"other", Some(ELF)), Err(PermissionError::ImageMismatch));
        assert_eq!(s.call(0, SYS_NET_STATUS, [0; 3], &mut net, &mut m), no(Error::Denied));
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
    fn connections_are_bounded_and_end_with_their_program() {
        let (mut s, mut net, mut m) = setup();
        for _ in 0..CONNECTIONS_PER_APP { assert!(s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m) < 10); }
        assert_eq!(s.call(A, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m), no(Error::Busy));
        assert!(s.call(B, SYS_NET_CONNECT, [0, 11, 80], &mut net, &mut m) < 10);
        let mut seen = vec![];
        s.each(&net, |pid, phase, _| seen.push((pid, phase)));
        assert_eq!(seen, [(A, Ok(Phase::Open)), (A, Ok(Phase::Open)), (B, Ok(Phase::Open))]);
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
        assert_eq!(s.call(A, SYS_NET_CLOSE, [h, 1, 0], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(A, SYS_NET_STATUS, [3, h, 0], &mut net, &mut m), no(Error::Invalid));
        assert_eq!(s.call(A, 73, [0; 3], &mut net, &mut m), no(Error::NotImplemented));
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
