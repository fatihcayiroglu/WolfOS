//! Message ports between desktop programs (ADR-0351).
//!
//! - A program creates a port and is its only receiver. A port may have a
//!   name, unique while it lives, that any program can look up: the
//!   desktop's service discovery. A port without a name is reached only
//!   by programs it was told about.
//! - Anyone may send a message of up to `MESSAGE_BYTES` to a port; the
//!   kernel stamps each with the sender's pid, so the receiver decides who
//!   it serves. A full queue refuses the send (-EAGAIN) rather than block
//!   the sender.
//! - A receive takes the oldest message; with a timeout the receiver waits
//!   with no slice used until one comes or the timeout passes.
//! - A port id carries its slot and a generation, so a closed port's id
//!   never reaches a later port. When a process ends, its ports close and
//!   their waiting messages are dropped.
//!
//! Pure: the caller copies names and messages in and out.

#[cfg(test)]
#[path = "app_files.rs"]
mod app_files;

#[cfg(not(test))]
use crate::app_files;
use app_files::{EBADF, EFAULT, EINVAL, EMFILE, ENOENT, UserMemory};

/// `PORT_CREATE(name, length)`: a port id; an empty name is unlisted.
pub const SYS_PORT_CREATE: u64 = 50;
/// `PORT_LOOKUP(name, length)`: the id of the port with that name.
pub const SYS_PORT_LOOKUP: u64 = 51;
/// `PORT_SEND(port, message, length)`: 0.
pub const SYS_PORT_SEND: u64 = 52;
/// `PORT_RECEIVE(port, record, timeout)`: 1 with a record written, 0 if
/// none came within `timeout` ticks (0 polls).
pub const SYS_PORT_RECEIVE: u64 = 53;
/// `PORT_CLOSE(port)`: 0.
pub const SYS_PORT_CLOSE: u64 = 54;

/// The longest wait one receive may ask for, in ticks.
pub const MAX_WAIT: u64 = 1000;
/// -EEXIST: the name is taken. -EAGAIN: the queue is full. (-ENOENT: no
/// port has the name.)
pub const EEXIST: u64 = (-17i64) as u64;
pub const EAGAIN: u64 = (-11i64) as u64;

/// Whether `number` is one of these calls.
pub const fn is_port_call(number: u64) -> bool {
    matches!(number, SYS_PORT_CREATE..=SYS_PORT_CLOSE)
}

/// What to do with a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Return this in RAX now.
    Now(u64),
    /// Leave the program waiting; ask again later.
    Wait,
}

impl Fail {
    pub const fn errno(self) -> u64 {
        match self {
            Self::Full => EMFILE,
            Self::Taken => EEXIST,
            Self::Invalid => EINVAL,
            Self::Port => EBADF,
            Self::Busy => EAGAIN,
        }
    }
}

/// Serve call `number` of process `pid`, made at tick `since`, now at
/// tick `now`.
pub fn call(
    ports: &mut Ports,
    pid: u64,
    number: u64,
    args: [u64; 3],
    (since, now): (u64, u64),
    memory: &mut dyn UserMemory,
) -> Answer {
    let [a, b, c] = args;
    let errno = |fail: Fail| fail.errno();
    let value = match number {
        SYS_PORT_CREATE | SYS_PORT_LOOKUP => {
            if b > NAME_BYTES as u64 || c != 0 {
                return Answer::Now(EINVAL);
            }
            let mut name = [0u8; NAME_BYTES];
            let name = &mut name[..b as usize];
            // An empty name is no name: nothing to read, wherever it points.
            if !name.is_empty() && !memory.read(a, name) {
                return Answer::Now(EFAULT);
            }
            if number == SYS_PORT_CREATE {
                ports.create(pid, name).unwrap_or_else(errno)
            } else {
                ports.lookup(name).unwrap_or(ENOENT)
            }
        }
        SYS_PORT_SEND => {
            if c > MESSAGE_BYTES as u64 {
                return Answer::Now(EINVAL);
            }
            let mut message = [0u8; MESSAGE_BYTES];
            let message = &mut message[..c as usize];
            if !message.is_empty() && !memory.read(b, message) {
                return Answer::Now(EFAULT);
            }
            ports.send(pid, a, message).map_or_else(errno, |()| 0)
        }
        SYS_PORT_RECEIVE => {
            if c > MAX_WAIT {
                return Answer::Now(EINVAL);
            }
            // The record must fit before a message leaves the queue.
            if !memory.write(b, &[0; RECORD_BYTES]) {
                return Answer::Now(EFAULT);
            }
            match ports.receive(pid, a) {
                Err(fail) => fail.errno(),
                Ok(Some(record)) => {
                    if memory.write(b, &record) { 1 } else { EFAULT }
                }
                Ok(None) if c == 0 || now >= since.saturating_add(c) => 0,
                Ok(None) => return Answer::Wait,
            }
        }
        SYS_PORT_CLOSE if b == 0 && c == 0 => ports.close(pid, a).map_or_else(errno, |()| 0),
        _ => EINVAL,
    };
    Answer::Now(value)
}

/// Ports that can exist at once.
pub const PORTS: usize = 8;
/// Messages waiting per port.
pub const DEPTH: usize = 8;
/// The longest message, in bytes.
pub const MESSAGE_BYTES: usize = 64;
/// The longest name.
pub const NAME_BYTES: usize = 16;
/// A received record: sender pid (u64), length (u64), the message.
pub const RECORD_BYTES: usize = 16 + MESSAGE_BYTES;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// Every port is taken.
    Full,
    /// The name is taken.
    Taken,
    /// A name or message the port can't take.
    Invalid,
    /// No such port, or not this process's to receive on or close.
    Port,
    /// The port's queue is full.
    Busy,
}

#[derive(Clone, Copy)]
struct Message {
    from: u64,
    len: usize,
    bytes: [u8; MESSAGE_BYTES],
}

#[derive(Clone, Copy)]
struct Port {
    owner: u64,
    generation: u64,
    name: [u8; NAME_BYTES],
    name_len: usize,
    queue: [Message; DEPTH],
    head: usize,
    len: usize,
    /// The number of the last message.
    news: u64,
}

/// Every port.
pub struct Ports {
    slots: [Option<Port>; PORTS],
    generation: u64,
    /// How many messages were sent.
    news: u64,
}

const EMPTY: Message = Message { from: 0, len: 0, bytes: [0; MESSAGE_BYTES] };

impl Ports {
    pub const fn new() -> Self {
        Self { slots: [None; PORTS], generation: 0, news: 0 }
    }

    /// A port for `owner`, named `name` if it isn't empty: its id.
    pub fn create(&mut self, owner: u64, name: &[u8]) -> Result<u64, Fail> {
        if name.len() > NAME_BYTES || core::str::from_utf8(name).is_err() || name.contains(&0) {
            return Err(Fail::Invalid);
        }
        if !name.is_empty() && self.lookup(name).is_some() {
            return Err(Fail::Taken);
        }
        let slot = self.slots.iter().position(Option::is_none).ok_or(Fail::Full)?;
        self.generation += 1;
        let mut port = Port {
            owner,
            generation: self.generation,
            name: [0; NAME_BYTES],
            name_len: name.len(),
            queue: [EMPTY; DEPTH],
            head: 0,
            len: 0,
            news: 0,
        };
        port.name[..name.len()].copy_from_slice(name);
        self.slots[slot] = Some(port);
        Ok(id(slot, self.generation))
    }

    /// The port named `name`, if one lives.
    pub fn lookup(&self, name: &[u8]) -> Option<u64> {
        if name.is_empty() {
            return None;
        }
        self.slots.iter().enumerate().find_map(|(slot, port)| {
            let port = port.as_ref()?;
            (&port.name[..port.name_len] == name).then(|| id(slot, port.generation))
        })
    }

    /// It changes when a message came for `owner` (`rest.rs` of the model).
    pub fn news(&self, owner: u64) -> u64 {
        self.slots.iter().flatten().filter(|p| p.owner == owner).map(|p| p.news).max().unwrap_or(0)
    }

    /// Queue `message` from `from` on port `port`.
    pub fn send(&mut self, from: u64, port: u64, message: &[u8]) -> Result<(), Fail> {
        if message.len() > MESSAGE_BYTES {
            return Err(Fail::Invalid);
        }
        let news = self.news + 1;
        let port = self.port_mut(port)?;
        if port.len == DEPTH {
            return Err(Fail::Busy);
        }
        let at = (port.head + port.len) % DEPTH;
        port.queue[at] = Message { from, len: message.len(), bytes: [0; MESSAGE_BYTES] };
        port.queue[at].bytes[..message.len()].copy_from_slice(message);
        port.len += 1;
        port.news = news;
        self.news = news;
        Ok(())
    }

    /// The oldest message on `owner`'s port `port`, as a record.
    pub fn receive(&mut self, owner: u64, port: u64) -> Result<Option<[u8; RECORD_BYTES]>, Fail> {
        let port = self.port_mut(port).ok().filter(|p| p.owner == owner).ok_or(Fail::Port)?;
        if port.len == 0 {
            return Ok(None);
        }
        let message = port.queue[port.head];
        port.head = (port.head + 1) % DEPTH;
        port.len -= 1;
        let mut record = [0u8; RECORD_BYTES];
        record[..8].copy_from_slice(&message.from.to_le_bytes());
        record[8..16].copy_from_slice(&(message.len as u64).to_le_bytes());
        record[16..16 + message.len].copy_from_slice(&message.bytes[..message.len]);
        Ok(Some(record))
    }

    /// Close `owner`'s port `port`; its waiting messages are dropped.
    pub fn close(&mut self, owner: u64, port: u64) -> Result<(), Fail> {
        let slot = self.slot(port)?;
        match &self.slots[slot] {
            Some(p) if p.owner == owner => {
                self.slots[slot] = None;
                Ok(())
            }
            _ => Err(Fail::Port),
        }
    }

    /// `owner` ended: every port it had closes. How many.
    pub fn ended(&mut self, owner: u64) -> usize {
        let mut closed = 0;
        for slot in &mut self.slots {
            if slot.is_some_and(|p| p.owner == owner) {
                *slot = None;
                closed += 1;
            }
        }
        closed
    }

    fn slot(&self, port: u64) -> Result<usize, Fail> {
        let slot = ((port & 0xff) as usize).checked_sub(1).ok_or(Fail::Port)?;
        match self.slots.get(slot) {
            Some(Some(p)) if id(slot, p.generation) == port => Ok(slot),
            _ => Err(Fail::Port),
        }
    }

    fn port_mut(&mut self, port: u64) -> Result<&mut Port, Fail> {
        let slot = self.slot(port)?;
        self.slots[slot].as_mut().ok_or(Fail::Port)
    }
}

/// Slot in the low byte (from 1), the generation above it.
fn id(slot: usize, generation: u64) -> u64 {
    (generation << 8) | (slot as u64 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_named_port_is_found_and_hears_who_sent_each_message() {
        let mut ports = Ports::new();
        let port = ports.create(3, b"ping").unwrap();
        assert_eq!(ports.lookup(b"ping"), Some(port));
        assert_eq!(ports.lookup(b"pong"), None);
        assert_eq!(ports.create(4, b"ping"), Err(Fail::Taken));
        ports.send(4, port, b"hello").unwrap();
        ports.send(5, port, b"").unwrap();
        let first = ports.receive(3, port).unwrap().unwrap();
        assert_eq!(u64::from_le_bytes(first[..8].try_into().unwrap()), 4);
        assert_eq!(u64::from_le_bytes(first[8..16].try_into().unwrap()), 5);
        assert_eq!(&first[16..21], b"hello");
        assert!(first[21..].iter().all(|&b| b == 0));
        let second = ports.receive(3, port).unwrap().unwrap();
        assert_eq!(u64::from_le_bytes(second[..8].try_into().unwrap()), 5);
        assert_eq!(ports.receive(3, port), Ok(None));
    }

    #[test]
    fn a_message_is_news_for_its_owner_only() {
        let mut ports = Ports::new();
        let (mine, _) = (ports.create(3, b"").unwrap(), ports.create(4, b"").unwrap());
        let before = [ports.news(3), ports.news(4)];
        ports.send(4, mine, b"a").unwrap();
        let told = ports.news(3);
        assert!(told != before[0] && ports.news(4) == before[1]);
        // Hearing it is none, the next message is.
        ports.receive(3, mine).unwrap();
        assert_eq!(ports.news(3), told);
        ports.send(4, mine, b"b").unwrap();
        assert_ne!(ports.news(3), told);
    }

    #[test]
    fn only_the_owner_receives_or_closes() {
        let mut ports = Ports::new();
        let port = ports.create(3, b"").unwrap();
        assert_eq!(ports.lookup(b""), None, "an unnamed port is not listed");
        ports.send(4, port, b"x").unwrap();
        assert_eq!(ports.receive(4, port), Err(Fail::Port));
        assert_eq!(ports.close(4, port), Err(Fail::Port));
        assert!(ports.receive(3, port).unwrap().is_some());
        ports.close(3, port).unwrap();
        assert_eq!(ports.send(4, port, b"x"), Err(Fail::Port));
        // A new port in the same slot has a new id.
        let again = ports.create(3, b"").unwrap();
        assert_ne!(again, port);
        assert_eq!(ports.send(4, port, b"x"), Err(Fail::Port));
        for bad in [0, u64::MAX, 0x1ff] {
            assert_eq!(ports.send(4, bad, b"x"), Err(Fail::Port));
        }
    }

    /// Program memory at 0x1000, one page.
    struct Page([u8; 4096]);

    impl UserMemory for Page {
        fn read(&mut self, addr: u64, dst: &mut [u8]) -> bool {
            let at = addr.wrapping_sub(0x1000) as usize;
            match self.0.get(at..at.wrapping_add(dst.len())) {
                Some(src) if at < 4096 => {
                    dst.copy_from_slice(src);
                    true
                }
                _ => false,
            }
        }
        fn write(&mut self, addr: u64, src: &[u8]) -> bool {
            let at = addr.wrapping_sub(0x1000) as usize;
            match self.0.get_mut(at..at.wrapping_add(src.len())) {
                Some(dst) if at < 4096 => {
                    dst.copy_from_slice(src);
                    true
                }
                _ => false,
            }
        }
    }

    #[test]
    fn the_calls_copy_names_and_messages_and_wait_for_a_message() {
        let (mut ports, mut page) = (Ports::new(), Page([0; 4096]));
        page.0[..4].copy_from_slice(b"ping");
        let Answer::Now(port) = call(&mut ports, 3, SYS_PORT_CREATE, [0x1000, 4, 0], (0, 0), &mut page) else {
            panic!("answered now")
        };
        assert_eq!(call(&mut ports, 4, SYS_PORT_LOOKUP, [0x1000, 4, 0], (0, 0), &mut page), Answer::Now(port));
        assert_eq!(call(&mut ports, 4, SYS_PORT_CREATE, [0x1000, 4, 0], (0, 0), &mut page), Answer::Now(EEXIST));
        assert_eq!(call(&mut ports, 4, SYS_PORT_LOOKUP, [0x1000, 3, 0], (0, 0), &mut page), Answer::Now(ENOENT));
        assert_eq!(call(&mut ports, 4, SYS_PORT_LOOKUP, [0x9000, 4, 0], (0, 0), &mut page), Answer::Now(EFAULT));
        // An empty name or message is read from nowhere, so any pointer
        // does (a Rust program's empty string points at address 1).
        let Answer::Now(unlisted) = call(&mut ports, 5, SYS_PORT_CREATE, [1, 0, 0], (0, 0), &mut page) else {
            panic!("an unlisted port")
        };
        assert!(unlisted < EFAULT);
        assert_eq!(call(&mut ports, 4, SYS_PORT_SEND, [unlisted, 1, 0], (0, 0), &mut page), Answer::Now(0));
        assert_eq!(call(&mut ports, 4, SYS_PORT_SEND, [unlisted, 1, 1], (0, 0), &mut page), Answer::Now(EFAULT));
        assert_eq!(call(&mut ports, 5, SYS_PORT_CLOSE, [unlisted, 0, 0], (0, 0), &mut page), Answer::Now(0));
        // Nothing yet: a poll, a wait, its timeout.
        let receive = |c| [port, 0x1000 + 256, c];
        assert_eq!(call(&mut ports, 3, SYS_PORT_RECEIVE, receive(0), (5, 5), &mut page), Answer::Now(0));
        assert_eq!(call(&mut ports, 3, SYS_PORT_RECEIVE, receive(10), (5, 14), &mut page), Answer::Wait);
        assert_eq!(call(&mut ports, 3, SYS_PORT_RECEIVE, receive(10), (5, 15), &mut page), Answer::Now(0));
        page.0[64..69].copy_from_slice(b"hello");
        assert_eq!(call(&mut ports, 4, SYS_PORT_SEND, [port, 0x1000 + 64, 5], (0, 0), &mut page), Answer::Now(0));
        assert_eq!(call(&mut ports, 3, SYS_PORT_RECEIVE, receive(10), (5, 6), &mut page), Answer::Now(1));
        assert_eq!(&page.0[256..264], &4u64.to_le_bytes());
        assert_eq!(&page.0[264..272], &5u64.to_le_bytes());
        assert_eq!(&page.0[272..277], b"hello");
        // Only its owner receives; a record that doesn't fit takes nothing.
        call(&mut ports, 4, SYS_PORT_SEND, [port, 0x1000 + 64, 5], (0, 0), &mut page);
        assert_eq!(call(&mut ports, 4, SYS_PORT_RECEIVE, receive(0), (0, 0), &mut page), Answer::Now(EBADF));
        assert_eq!(call(&mut ports, 3, SYS_PORT_RECEIVE, [port, 0x1000 + 4090, 0], (0, 0), &mut page), Answer::Now(EFAULT));
        assert_eq!(call(&mut ports, 3, SYS_PORT_RECEIVE, receive(0), (0, 0), &mut page), Answer::Now(1));
        assert_eq!(call(&mut ports, 3, SYS_PORT_RECEIVE, receive(MAX_WAIT + 1), (0, 0), &mut page), Answer::Now(EINVAL));
        assert_eq!(call(&mut ports, 4, SYS_PORT_SEND, [port, 0x1000, 65], (0, 0), &mut page), Answer::Now(EINVAL));
        assert_eq!(call(&mut ports, 4, SYS_PORT_CLOSE, [port, 0, 0], (0, 0), &mut page), Answer::Now(EBADF));
        assert_eq!(call(&mut ports, 3, SYS_PORT_CLOSE, [port, 0, 0], (0, 0), &mut page), Answer::Now(0));
        assert_eq!(call(&mut ports, 3, 55, [0; 3], (0, 0), &mut page), Answer::Now(EINVAL));
    }

    #[test]
    fn limits_hold_and_an_end_closes_its_ports() {
        let mut ports = Ports::new();
        assert_eq!(ports.create(3, b"a-name-too-long-x"), Err(Fail::Invalid));
        assert_eq!(ports.create(3, &[0xff]), Err(Fail::Invalid));
        assert_eq!(ports.create(3, b"a\0b"), Err(Fail::Invalid));
        let port = ports.create(3, b"svc").unwrap();
        assert_eq!(ports.send(4, port, &[0; MESSAGE_BYTES + 1]), Err(Fail::Invalid));
        for _ in 0..DEPTH {
            ports.send(4, port, &[1; MESSAGE_BYTES]).unwrap();
        }
        assert_eq!(ports.send(4, port, b"x"), Err(Fail::Busy));
        for n in 1..PORTS {
            ports.create(if n % 2 == 0 { 3 } else { 5 }, b"").unwrap();
        }
        assert_eq!(ports.create(6, b""), Err(Fail::Full));
        assert_eq!(ports.ended(3), 4);
        assert_eq!(ports.lookup(b"svc"), None);
        assert_eq!(ports.send(4, port, b"x"), Err(Fail::Port));
        assert_eq!(ports.ended(5), 4);
        assert_eq!(ports.ended(5), 0);
    }
}
