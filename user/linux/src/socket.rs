//! Sockets (ADR-0543): streams and datagrams over WolfOS's network, which the
//! person has to allow a program as every other, and between the sockets of one
//! program, by 127.0.0.1 or a Unix name, which needs nobody's leave. Questions
//! for names, which C libraries send to port 53 of this machine, are answered
//! here by what WolfOS finds.

use alloc::{
    collections::VecDeque,
    rc::{Rc, Weak},
    string::ToString,
    vec,
    vec::Vec,
};
use core::cell::{Cell, RefCell};
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use crate::{
    desk, files,
    global::Global,
    linux::{Answer, Linux, Stop},
    open::{ERR, HUP, IN, Kind, OUT, Open, PART, RDHUP, flag},
    pipe::{Pipe, Reader, WHOLE, Writer},
    print,
    thread::{FOREVER, Wait, soon},
    time,
};
use wolfos::{check, net::DATAGRAM, println, sys};
use wolfos_linuxabi::{
    errno::*,
    family::{Board, Moved},
    net::{self, Address, Found, Question},
    signal::{self, Why},
};

/// Flags of a message.
mod message {
    pub const OUT_OF_BAND: u64 = 1;
    pub const PEEK: u64 = 2;
    pub const TRUNCATED: u64 = 0x20;
    pub const DONT_WAIT: u64 = 0x40;
    pub const WAIT_ALL: u64 = 0x100;
    pub const NO_SIGNAL: u64 = 0x4000;
    pub const CLOSES: u64 = 0x4000_0000;
    /// What there was no room for.
    pub const LESS: u32 = 8;
}

/// How much of a stream is kept here before the program asks for it.
const HELD: usize = 16 * 1024;
/// How many datagrams wait here, and how many callers.
const MAIL: usize = 16;
const CALLERS: usize = 64;
/// With how many hosts one socket exchanges datagrams at a time.
const PARTNERS: usize = 3;
/// How long the person has to answer.
const ANSWER: u64 = 60 * time::SECOND;

/// One of WolfOS's handles; closed when it is let go.
pub struct Line(u64);
impl Drop for Line {
    fn drop(&mut self) {
        wolfos::call(sys::NET_CLOSE, self.0, 0, 0);
    }
}
impl Line {
    /// The connection is on its way.
    pub fn connect(host: &str, port: u16) -> Result<Self, u64> {
        Self::to(sys::NET_CONNECT, host, port)
    }
    fn to(number: u64, host: &str, port: u16) -> Result<Self, u64> {
        // EBUSY: WolfOS has no more for this program.
        check(wolfos::call(number, host.as_ptr() as u64, host.len() as u64, port.into())).map(Self).map_err(|errno| if errno == EBUSY { ENOBUFS } else { errno })
    }
    fn listen(letters: bool, port: u16) -> Result<Self, u64> {
        check(wolfos::call(sys::NET_LISTEN, letters.into(), port.into(), 0)).map(Self).map_err(|errno| if errno == EBUSY { EADDRINUSE } else { errno })
    }
    /// 0 on the way, 1 open, 2 the other side has sent everything.
    pub fn state(&self) -> Result<u64, u64> {
        check(wolfos::call(sys::NET_STATUS, 1, self.0, 0))
    }
    /// 3 the other side, 4 this one.
    fn end(&self, what: u64) -> Result<SocketAddr, u64> {
        let mut who = wolfos::net::Address::new(NOWHERE);
        check(wolfos::call(sys::NET_STATUS, what, self.0, (&raw mut who) as u64)).map(|_| who.get())
    }
    pub fn receive(&self, to: &mut [u8]) -> Result<usize, u64> {
        check(wolfos::call(sys::NET_RECEIVE, self.0, to.as_mut_ptr() as u64, to.len() as u64)).map(|n| n as usize)
    }
    pub fn send(&self, from: &[u8]) -> Result<usize, u64> {
        check(wolfos::call(sys::NET_SEND, self.0, from.as_ptr() as u64, from.len() as u64)).map(|n| n as usize)
    }
    fn room(&self) -> bool {
        check(wolfos::call(sys::NET_STATUS, 2, self.0, 0)).is_ok_and(|n| n < 16 << 10)
    }
}
const NOWHERE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);

/// A letter with whom it is from, as the calls for everybody's take it.
#[repr(C, align(8))]
struct Letter {
    who: wolfos::net::Address,
    bytes: [u8; DATAGRAM],
}

/// A name that is looked for.
struct Asked {
    letter: Vec<u8>,
    question: Question,
    line: Result<Rc<Line>, u64>,
}

#[derive(Default)]
struct Letters {
    /// For each host the program wrote to first, a line of its own: being
    /// written to by anybody is another permission.
    lines: Vec<(Line, SocketAddr)>,
    all: Option<Line>,
    names: Vec<Asked>,
}

enum State {
    New,
    /// The line is there if others than this program may call.
    Listening(Option<Line>),
    Stream(Line),
    /// The other end is in this program, or in one of its family.
    Near(Option<Reader>, Option<Writer>),
    Letters(Letters),
    /// It is its parent's: WolfOS gives a connection to one process.
    Lost,
}

struct Caller {
    state: State,
    own: Address,
    other: Address,
}

pub struct Socket {
    kind: u16,
    state: RefCell<State>,
    own: RefCell<Address>,
    other: RefCell<Address>,
    /// Bytes of the stream that came, and whether they were the last.
    bytes: RefCell<VecDeque<u8>>,
    over: Cell<bool>,
    mail: RefCell<VecDeque<(SocketAddr, Vec<u8>)>>,
    callers: RefCell<VecDeque<Caller>>,
    /// Why it ended, until the program asked.
    broken: Cell<u64>,
    /// The other side answered once.
    begun: Cell<bool>,
    deaf: Cell<bool>,
    dumb: Cell<bool>,
    /// `SO_RCVTIMEO` and `SO_SNDTIMEO`, in nanoseconds.
    patience: [Cell<u64>; 2],
    /// Options that were set and are only told back.
    options: RefCell<Vec<((u32, u32), u32)>>,
    came: Cell<u64>,
}

/// Those with an address, for the others of this program.
static BOUND: Global<Vec<Weak<Socket>>> = Global::new(Vec::new());

fn bound(to: &Address, letters: bool) -> Option<Rc<Socket>> {
    BOUND.get().iter().filter_map(Weak::upgrade).find(|socket| {
        let state = socket.state.borrow();
        let kind = if letters { matches!(*state, State::Letters(_)) } else { matches!(*state, State::Listening(_)) };
        kind && match (&*socket.own.borrow(), to) {
            (Address::Net(own), Address::Net(to)) => own.port() == to.port() && (own.ip().is_unspecified() || to.ip().is_unspecified() || own.ip() == to.ip()),
            (own, to) => own == to,
        }
    })
}
fn is_taken(port: u16) -> bool {
    BOUND.get().iter().filter_map(Weak::upgrade).any(|socket| matches!(&*socket.own.borrow(), Address::Net(at) if at.port() == port))
}
/// A port nobody here has.
fn free_port() -> Result<u16, u64> {
    static LAST: Global<u16> = Global::new(0);
    let mut last = LAST.get();
    for _ in 0..16384 {
        *last = (*last + 1) % 16384;
        if !is_taken(49152 + *last) {
            return Ok(49152 + *last);
        }
    }
    Err(EADDRINUSE)
}
/// This machine itself.
fn is_here(ip: IpAddr) -> bool {
    ip.is_loopback() || ip.is_unspecified()
}

impl Socket {
    fn new(kind: u16, state: State) -> Self {
        Self {
            kind,
            state: RefCell::new(state),
            own: RefCell::new(if kind == net::UNIX { Address::Unix(Vec::new()) } else { Address::Net(NOWHERE) }),
            other: RefCell::new(Address::Nobody),
            bytes: RefCell::default(),
            over: Cell::new(false),
            mail: RefCell::default(),
            callers: RefCell::default(),
            broken: Cell::new(0),
            begun: Cell::new(false),
            deaf: Cell::new(false),
            dumb: Cell::new(false),
            patience: [const { Cell::new(0) }; 2],
            options: RefCell::default(),
            came: Cell::new(0),
        }
    }
    fn is_letters(&self) -> bool {
        matches!(*self.state.borrow(), State::Letters(_))
    }

    // For a process that is a copy.

    pub fn share(&self, board: &Board<'_>) -> Result<(), u64> {
        if let State::Near(reads, writes) = &*self.state.borrow() {
            if let Some(pipe) = reads {
                pipe.share(board)?;
            }
            if let Some(pipe) = writes {
                pipe.share(board)?;
            }
        }
        Ok(())
    }
    /// The family's pipes it reads and writes.
    pub fn pipes(&self) -> (Option<usize>, Option<usize>) {
        match &*self.state.borrow() {
            State::Near(reads, writes) => (reads.as_ref().and_then(|p| p.shared()), writes.as_ref().and_then(|p| p.shared())),
            _ => (None, None),
        }
    }
    /// What it is, in a number for `copied`.
    pub fn what(&self) -> u64 {
        u64::from(self.kind) << 1 | u64::from(matches!(*self.state.borrow(), State::Near(..)))
    }
    pub fn copied(what: u64, reads: Option<Reader>, writes: Option<Writer>) -> Self {
        let state = if what & 1 != 0 { State::Near(reads, writes) } else { State::Lost };
        Self::new((what >> 1) as u16, state)
    }

    // What there is.

    /// When it is looked at again (`Wait`).
    pub fn looks(&self) -> u64 {
        let outside = match &*self.state.borrow() {
            State::Near(..) => self.pipes() != (None, None),
            State::Listening(line) => line.is_some(),
            State::Letters(letters) => letters.all.is_some() || !letters.lines.is_empty() || !letters.names.is_empty(),
            State::Stream(_) => true,
            State::New | State::Lost => false,
        };
        if outside { soon() } else { FOREVER }
    }
    pub fn came(&self) -> u64 {
        self.came.get() + if let State::Near(Some(pipe), _) = &*self.state.borrow() { pipe.came() } else { 0 }
    }
    pub fn held(&self) -> usize {
        self.fetch();
        match &*self.state.borrow() {
            State::Near(Some(pipe), _) => pipe.state().0,
            State::Letters(_) => self.mail.borrow().front().map_or(0, |(_, letter)| letter.len()),
            _ => self.bytes.borrow().len(),
        }
    }
    fn news(&self) {
        self.came.set(self.came.get() + 1);
    }

    /// Bring in what is there: bytes, letters, callers.
    fn fetch(&self) {
        match &mut *self.state.borrow_mut() {
            State::Stream(line) => {
                let mut bytes = self.bytes.borrow_mut();
                let mut piece = [0; 1024];
                while bytes.len() < HELD && !self.over.get() && self.broken.get() == 0 {
                    match line.receive(&mut piece) {
                        Ok(0) => self.over.set(true),
                        Ok(count) => bytes.extend(&piece[..count]),
                        // Nothing yet, or it is not open yet: `reached` tells why.
                        Err(EAGAIN) => return,
                        Err(errno) if self.begun.get() => self.broken.set(errno),
                        Err(_) => return,
                    }
                    self.news();
                }
            }
            State::Listening(Some(line)) => {
                let mut callers = self.callers.borrow_mut();
                while callers.len() < CALLERS {
                    let mut who = wolfos::net::Address::new(NOWHERE);
                    let Ok(caller) = check(wolfos::call(sys::NET_ACCEPT, line.0, (&raw mut who) as u64, 0)).map(Line) else { return };
                    let own = caller.end(4).map_or(Address::Net(NOWHERE), Address::Net);
                    callers.push_back(Caller { state: State::Stream(caller), own, other: Address::Net(who.get()) });
                    self.news();
                }
            }
            State::Letters(letters) => self.collect(letters),
            _ => {}
        }
    }
    fn collect(&self, letters: &mut Letters) {
        let mut mail = self.mail.borrow_mut();
        for (line, who) in &letters.lines {
            let mut bytes = [0; DATAGRAM];
            while mail.len() < MAIL
                && let Ok(count) = line.receive(&mut bytes)
            {
                mail.push_back((*who, bytes[..count].into()));
                self.news();
            }
        }
        while let Some(line) = letters.all.as_ref().filter(|_| mail.len() < MAIL) {
            let mut letter = Letter { who: wolfos::net::Address::new(NOWHERE), bytes: [0; DATAGRAM] };
            let Ok(count) = check(wolfos::call(sys::NET_RECEIVE_FROM, line.0, (&raw mut letter) as u64, size_of::<Letter>() as u64)) else { break };
            mail.push_back((letter.who.get(), letter.bytes[..count as usize].into()));
            self.news();
        }
        letters.names.retain(|asked| {
            let Some(answer) = asked.answer() else { return true };
            mail.push_back((SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 53), answer));
            self.news();
            false
        });
    }

    /// Whether the other side has answered: None while it has not.
    fn reached(&self) -> Option<bool> {
        let State::Stream(line) = &*self.state.borrow() else { return Some(true) };
        match line.state() {
            Ok(0) => None,
            Ok(_) => {
                self.begun.set(true);
                Some(true)
            }
            // What came before it failed can still be read.
            Err(_) if self.begun.get() => Some(true),
            Err(errno) => {
                // Whoever ends a connection before it was one refused it.
                self.broken.set(if errno == ECONNRESET { ECONNREFUSED } else { errno });
                Some(false)
            }
        }
    }

    pub fn ready(&self) -> u16 {
        let reached = self.reached();
        self.fetch();
        let broken = if self.broken.get() != 0 { ERR } else { 0 };
        match &*self.state.borrow() {
            State::New => OUT | HUP,
            State::Lost => ERR | HUP,
            State::Listening(_) => if self.callers.borrow().is_empty() { 0 } else { IN },
            State::Letters(_) => broken | OUT | if self.mail.borrow().is_empty() && broken == 0 { 0 } else { IN },
            State::Stream(line) => match reached {
                None => 0,
                Some(false) => IN | OUT | ERR | HUP,
                Some(true) => {
                    let over = self.over.get() || broken != 0;
                    broken
                        | (if over || self.deaf.get() || !self.bytes.borrow().is_empty() { IN } else { 0 })
                        | (if over { RDHUP } else { 0 })
                        | (if broken != 0 || over && self.dumb.get() { HUP } else { 0 })
                        | (if broken != 0 || self.dumb.get() || line.room() { OUT } else { 0 })
                }
            },
            State::Near(reads, writes) => {
                let (held, over) = reads.as_ref().map_or((0, true), |pipe| {
                    let (held, _, writes) = pipe.state();
                    (held, !writes)
                });
                let (room, shut) = writes.as_ref().map_or((true, true), |pipe| {
                    let (held, reads, _) = pipe.state();
                    (!reads || held + WHOLE <= pipe.room(), !reads)
                });
                (if held != 0 || over { IN } else { 0 }) | (if over { RDHUP } else { 0 }) | (if over && shut { HUP } else { 0 }) | if room { OUT } else { 0 }
            }
        }
    }

    /// Bytes of a stream; `peek` leaves them there.
    fn take(&self, to: &mut [u8], peek: bool, all: bool) -> Result<Moved, u64> {
        match &*self.state.borrow() {
            State::Near(reads, _) => {
                let Some(pipe) = reads else { return Ok(Moved::Alone) };
                let (held, _, writes) = pipe.state();
                if all && writes && held < to.len().min(pipe.room()) {
                    return Ok(Moved::Later);
                }
                return if peek { Ok(pipe.peek(to)) } else { Ok(pipe.read(to)) };
            }
            State::Stream(_) => {}
            State::Lost => return Err(EIO),
            _ => return Err(ENOTCONN),
        }
        if self.reached().is_none() {
            return Ok(Moved::Later);
        }
        self.fetch();
        let mut bytes = self.bytes.borrow_mut();
        let over = self.over.get() || self.broken.get() != 0 || self.deaf.get();
        if bytes.is_empty() || all && !over && bytes.len() < to.len().min(HELD) {
            return match self.broken.replace(0) {
                0 if over => Ok(Moved::Alone),
                0 => Ok(Moved::Later),
                errno => {
                    self.over.set(true);
                    Err(errno)
                }
            };
        }
        let count = bytes.len().min(to.len());
        to.iter_mut().zip(bytes.iter()).for_each(|(to, b)| *to = *b);
        if !peek {
            bytes.drain(..count);
        }
        Ok(Moved::Bytes(count))
    }

    /// Bytes for a stream.
    fn put(&self, from: &[u8]) -> Result<Moved, u64> {
        let state = self.state.borrow();
        let line = match &*state {
            State::Near(_, writes) => return Ok(writes.as_ref().map_or(Moved::Alone, |pipe| pipe.write(from))),
            State::Stream(line) => line,
            State::Lost => return Err(EIO),
            // As on Linux: it can't be sent any more, or not yet.
            _ => return Ok(Moved::Alone),
        };
        match self.reached() {
            None => return Ok(Moved::Later),
            Some(false) => return Err(self.broken.replace(0)),
            Some(true) if self.dumb.get() => return Ok(Moved::Alone),
            Some(true) => {}
        }
        let mut done = 0;
        for piece in from.chunks(1024) {
            match line.send(piece) {
                Ok(count) => {
                    done += count;
                    if count < piece.len() {
                        break;
                    }
                }
                Err(_) if done != 0 => break,
                Err(EAGAIN) => return Ok(Moved::Later),
                Err(ECONNRESET | EPIPE) => return Ok(Moved::Alone),
                Err(errno) => return Err(errno),
            }
        }
        Ok(Moved::Bytes(done))
    }

    /// A letter to somebody; false if there is no room for it now.
    fn post(self: &Rc<Self>, to: SocketAddr, letter: &[u8]) -> Result<bool, u64> {
        if letter.len() > DATAGRAM {
            return Err(EMSGSIZE);
        }
        if is_here(to.ip()) {
            let from = SocketAddr::new(Ipv4Addr::LOCALHOST.into(), self.port()?);
            if let Some(there) = bound(&Address::Net(to), true) {
                let mut mail = there.mail.borrow_mut();
                // Full: it is lost, as letters may be.
                if mail.len() < MAIL {
                    mail.push_back((from, letter.into()));
                    there.news();
                }
            } else if to.port() == 53 {
                self.ask(letter);
            } else if *self.other.borrow() != Address::Nobody {
                self.broken.set(ECONNREFUSED);
            }
            return Ok(true);
        }
        // WolfOS has none without bytes.
        if letter.is_empty() {
            return Err(EOPNOTSUPP);
        }
        let mut state = self.state.borrow_mut();
        let State::Letters(letters) = &mut *state else { return Err(ENOTCONN) };
        let sent = if let Some(line) = &letters.all {
            let mut whole = Letter { who: wolfos::net::Address::new(to), bytes: [0; DATAGRAM] };
            whole.bytes[..letter.len()].copy_from_slice(letter);
            check(wolfos::call(sys::NET_SEND_TO, line.0, (&raw const whole) as u64, 24 + letter.len() as u64)).map(|_| ())
        } else {
            let at = match letters.lines.iter().position(|(_, who)| *who == to) {
                Some(at) => at,
                None => {
                    if letters.lines.len() == PARTNERS {
                        // Whom it wrote to first is heard no more.
                        self.collect(letters);
                        letters.lines.remove(0);
                    }
                    letters.lines.push((Line::to(sys::NET_DATAGRAM, &to.ip().to_string(), to.port())?, to));
                    letters.lines.len() - 1
                }
            };
            letters.lines[at].0.send(letter).map(|_| ())
        };
        match sent {
            Ok(()) => Ok(true),
            Err(EAGAIN) => Ok(false),
            Err(errno) => Err(errno),
        }
    }
    /// Others of this program find it by its address from now on.
    fn is_bound(self: &Rc<Self>) {
        let mut all = BOUND.get();
        all.retain(|other| other.strong_count() != 0);
        all.push(Rc::downgrade(self));
    }
    /// The port it has, or now gets.
    fn port(self: &Rc<Self>) -> Result<u16, u64> {
        let mut own = self.own.borrow_mut();
        let Address::Net(at) = &mut *own else { return Err(EINVAL) };
        if at.port() == 0 {
            // `free_port` looks at those of the others only.
            let mut new = *at;
            drop(own);
            new.set_port(free_port()?);
            *self.own.borrow_mut() = Address::Net(new);
            self.is_bound();
            return Ok(new.port());
        }
        Ok(at.port())
    }

    /// Somebody asks for a name.
    fn ask(&self, letter: &[u8]) {
        let State::Letters(letters) = &mut *self.state.borrow_mut() else { return };
        // What is no question gets no answer, and neither do too many.
        let Some(question) = net::question(letter).filter(|_| letters.names.len() < MAIL) else { return };
        let line = match letters.names.iter().find(|asked| asked.question.name == question.name) {
            // For both kinds of addresses it is one search.
            Some(Asked { line: Ok(line), .. }) => Ok(line.clone()),
            _ if !question.is_for_wolfos() => Err(ENOENT),
            // Letters to it that are never sent: what is wanted is where it is.
            _ => Line::to(sys::NET_DATAGRAM, &question.name, 9).map(Rc::new),
        };
        letters.names.push(Asked { letter: letter.into(), question, line });
    }
}

impl Asked {
    /// The answer, if it is known.
    fn answer(&self) -> Option<Vec<u8>> {
        let mut all = Vec::new();
        let found = if self.question.name.eq_ignore_ascii_case("localhost") {
            all.extend([IpAddr::from(Ipv4Addr::LOCALHOST), Ipv6Addr::LOCALHOST.into()]);
            Found::There(&all)
        } else {
            match self.line.as_ref().map_err(|&errno| errno).and_then(|line| line.end(3).map(|first| (line, first))) {
                Ok((line, first)) => {
                    all.push(first.ip());
                    all.extend((1..16).map_while(|n| line.end(3 | n << 8).ok()).map(|who| who.ip()));
                    Found::There(&all)
                }
                Err(EAGAIN) => return None,
                Err(ENOENT) => Found::Nothing,
                Err(_) => Found::Failed,
            }
        };
        Some(net::answer(&self.letter, &self.question, found))
    }
}

/// What came: how much, and of a letter how long it was and whose.
type Came = (u64, Option<(usize, SocketAddr)>);

impl Linux {
    fn socket_at(&mut self, number: u64) -> Result<(Rc<Open>, Rc<Socket>), u64> {
        let open = self.table.get(number)?;
        let Kind::Socket(socket) = &open.kind else { return Err(ENOTSOCK) };
        let socket = socket.clone();
        Ok((open, socket))
    }
    fn add_socket(&mut self, socket: Rc<Socket>, flags: u64) -> Result<u64, u64> {
        self.table.add(Open::new(Kind::Socket(socket), "", flags & flag::NONBLOCK | flag::RDWR), flags & flag::CLOEXEC != 0, 0)
    }

    /// Ask the person, in the terminal the program was started from. What they
    /// decided before holds without a question. Only this thread waits.
    fn permitted(&mut self, serve: bool) -> Result<(), Stop> {
        let bit = if serve { wolfos::net::SERVE | wolfos::net::ALLOWED } else { wolfos::net::ALLOWED };
        if wolfos::net::status() & bit == bit {
            return Ok(());
        }
        let kind = if serve { wolfos::ask::SERVE } else { wolfos::ask::NETWORK };
        let waited = self.me().wait;
        match wolfos::ask::now(kind, "") {
            Ok(()) => {
                // What comes next has its own time.
                self.me().wait = None;
                Ok(())
            }
            Err(EAGAIN) if waited.is_none_or(|wait| wolfos::ticks() < wait.until) => {
                if waited.is_none() {
                    let program = files::program();
                    let name = wolfos_linuxabi::path::split(&program).1;
                    let (what, word) = if serve { ("to be called over the network", "serve") } else { ("the network", "allow") };
                    println!("{} wants {}: answer the question, or type net {} {}", name, what, word, wolfos::pid());
                }
                Err(Stop::Wait(Wait { until: self.until(Some(ANSWER)), looks: soon() }))
            }
            Err(_) => Err(EACCES.into()),
        }
    }

    pub fn socket(&mut self, family: u64, kind: u64, protocol: u64) -> Answer {
        let family = u16::try_from(family).map_err(|_| EAFNOSUPPORT)?;
        let state = match (family, kind & 0xf, protocol) {
            (net::V4 | net::V6, 1, 0 | 6) | (net::UNIX, 1, 0) => State::New,
            (net::V4 | net::V6, 2, 0 | 17) => State::Letters(Letters::default()),
            (net::V4 | net::V6 | net::UNIX, ..) => return Err(EPROTONOSUPPORT.into()),
            _ => return Err(EAFNOSUPPORT.into()),
        };
        Ok(self.add_socket(Rc::new(Socket::new(family, state)), kind)?)
    }

    pub fn socket_pair(&mut self, family: u64, kind: u64, protocol: u64, at: u64) -> Answer {
        if family != u64::from(net::UNIX) {
            return Err(EOPNOTSUPP.into());
        }
        if kind & 0xf != 1 || protocol > 1 {
            return Err(EPROTONOSUPPORT.into());
        }
        let [one, other] = ends().map(|state| Rc::new(Socket::new(net::UNIX, state)));
        let first = self.add_socket(one, kind)?;
        let done = self.add_socket(other, kind).and_then(|second| self.put(at, [first as u32, second as u32]));
        if let Err(errno) = done {
            let _ = self.close(first);
            return Err(errno.into());
        }
        Ok(0)
    }

    fn address(&mut self, at: u64, length: u64) -> Result<Address, u64> {
        if length > 128 {
            return Err(EINVAL);
        }
        net::address(self.bytes(at, length)?)
    }
    /// Tell an address, as much of it as there is room for.
    fn tell(&mut self, address: &Address, socket: &Socket, at: u64, length: u64) -> Result<(), u64> {
        if at == 0 || length == 0 {
            return Ok(());
        }
        let bytes = if *address == Address::Nobody && socket.kind != net::UNIX { Vec::new() } else { net::told(address, socket.kind == net::V6) };
        let room = self.get::<u32>(length)? as usize;
        if room > i32::MAX as usize {
            return Err(EINVAL);
        }
        self.give(at, &bytes[..bytes.len().min(room)])?;
        self.put(length, bytes.len() as u32)
    }

    pub fn bind(&mut self, number: u64, at: u64, length: u64) -> Answer {
        let (_, socket) = self.socket_at(number)?;
        let mut address = self.address(at, length)?;
        let is_bound = match &*socket.own.borrow() {
            Address::Net(at) => at.port() != 0,
            Address::Unix(name) => !name.is_empty(),
            Address::Nobody => false,
        };
        if is_bound || !matches!(*socket.state.borrow(), State::New | State::Letters(_)) {
            return Err(EINVAL.into());
        }
        match &mut address {
            Address::Net(at) if socket.kind != net::UNIX => {
                if at.port() == 0 {
                    at.set_port(free_port()?);
                } else if bound(&Address::Net(*at), true).is_some_and(|_| socket.is_letters()) || bound(&Address::Net(*at), false).is_some_and(|_| !socket.is_letters()) {
                    return Err(EADDRINUSE.into());
                } else if socket.is_letters() && !is_here_only(at.ip()) {
                    // To hear everybody on it: the person has to agree.
                    self.permitted(true)?;
                    let line = Line::listen(true, at.port())?;
                    if let State::Letters(letters) = &mut *socket.state.borrow_mut() {
                        letters.all = Some(line);
                    }
                }
            }
            Address::Unix(name) if socket.kind == net::UNIX && !name.is_empty() => {
                if bound(&address, false).is_some() {
                    return Err(EADDRINUSE.into());
                }
            }
            _ => return Err(EINVAL.into()),
        }
        *socket.own.borrow_mut() = address;
        socket.is_bound();
        Ok(0)
    }

    pub fn listen(&mut self, number: u64) -> Answer {
        let (_, socket) = self.socket_at(number)?;
        match &*socket.state.borrow() {
            State::New => {}
            State::Listening(_) => return Ok(0),
            State::Letters(_) => return Err(EOPNOTSUPP.into()),
            _ => return Err(EINVAL.into()),
        }
        let own = socket.own.borrow().clone();
        let line = match own {
            Address::Net(at) => {
                if at.port() == 0 {
                    socket.port()?;
                } else if bound(&Address::Net(at), false).is_some() {
                    return Err(EADDRINUSE.into());
                }
                if is_here_only(at.ip()) {
                    None
                } else {
                    self.permitted(true)?;
                    Some(Line::listen(false, socket.port()?)?)
                }
            }
            Address::Unix(name) if name.is_empty() => return Err(EINVAL.into()),
            _ => None,
        };
        *socket.state.borrow_mut() = State::Listening(line);
        Ok(0)
    }

    pub fn accept(&mut self, number: u64, at: u64, length: u64, flags: u64) -> Answer {
        if flags & !(flag::NONBLOCK | flag::CLOEXEC) != 0 {
            return Err(EINVAL.into());
        }
        let (open, socket) = self.socket_at(number)?;
        if !matches!(*socket.state.borrow(), State::Listening(_)) {
            return Err(if socket.is_letters() { EOPNOTSUPP } else { EINVAL }.into());
        }
        open.used[0].set(open.used[0].get() + 1);
        socket.fetch();
        let caller = socket.callers.borrow_mut().pop_front();
        let Some(Caller { state, own, other }) = caller else { return self.later(&open, &socket, 0, false) };
        let new = Socket::new(socket.kind, state);
        new.begun.set(true);
        *new.own.borrow_mut() = own;
        self.tell(&other, &socket, at, length)?;
        *new.other.borrow_mut() = other;
        Ok(self.add_socket(Rc::new(new), flags)?)
    }

    pub fn connect(&mut self, number: u64, at: u64, length: u64) -> Answer {
        let (open, socket) = self.socket_at(number)?;
        let to = self.address(at, length)?;
        if socket.is_letters() {
            match to {
                Address::Net(at) if at.port() != 0 => {
                    if !is_here(at.ip()) {
                        self.permitted(false)?;
                    }
                    socket.port()?;
                }
                Address::Nobody => {}
                _ => return Err(EINVAL.into()),
            }
            *socket.other.borrow_mut() = to;
            // What others wrote before is not for it.
            socket.mail.borrow_mut().clear();
            return Ok(0);
        }
        let waits = open.flags.get() & flag::NONBLOCK == 0;
        let begun = match &*socket.state.borrow() {
            State::New => false,
            State::Stream(_) => true,
            State::Lost => return Err(EIO.into()),
            State::Listening(_) => return Err(EINVAL.into()),
            _ => return Err(EISCONN.into()),
        };
        if !begun {
            let State::Stream(line) = self.call_up(&socket, &to)? else { return Ok(0) };
            *socket.state.borrow_mut() = State::Stream(line);
            *socket.other.borrow_mut() = to;
        }
        match socket.reached() {
            // Even if it is there already: Linux never says so at once, and
            // there are programs that only know its answer.
            _ if !begun && !waits => Err(EINPROGRESS.into()),
            None if waits => self.later(&open, &socket, 0, true),
            None => Err(EALREADY.into()),
            Some(true) if begun && self.me().wait.is_none() => Err(EISCONN.into()),
            Some(true) => Ok(0),
            Some(false) => {
                // It may be tried again.
                *socket.state.borrow_mut() = State::New;
                *socket.other.borrow_mut() = Address::Nobody;
                Err(socket.broken.replace(0).into())
            }
        }
    }
    /// Begin a connection: over the network it is on its way then; in this
    /// program it is there, and the socket has it.
    fn call_up(&mut self, socket: &Rc<Socket>, to: &Address) -> Result<State, Stop> {
        match to {
            Address::Net(at) if socket.kind != net::UNIX => {
                if !is_here(at.ip()) {
                    self.permitted(false)?;
                    return Ok(State::Stream(Line::to(sys::NET_CONNECT, &at.ip().to_string(), at.port())?));
                }
            }
            Address::Unix(name) if socket.kind == net::UNIX && !name.is_empty() => {}
            _ => return Err(EINVAL.into()),
        }
        let found = bound(to, false);
        if found.is_none() && matches!(to, Address::Unix(name) if name == desk::SOCKET) {
            let [one, State::Near(Some(reads), Some(writes))] = ends() else { return Err(ECONNREFUSED.into()) };
            if !self.called(reads, writes) {
                return Err(ECONNREFUSED.into());
            }
            *socket.other.borrow_mut() = to.clone();
            *socket.state.borrow_mut() = one;
            return Ok(State::New);
        }
        let prints = match to {
            Address::Net(at) => at.port() == print::PORT,
            Address::Unix(name) => print::is_socket(name),
            _ => false,
        };
        let printers = if found.is_none() && prints { print::printers() } else { Vec::new() };
        if !printers.is_empty() {
            // They are reached over the network.
            self.permitted(false)?;
            let [one, State::Near(Some(reads), Some(writes))] = ends() else { return Err(ECONNREFUSED.into()) };
            if !self.asked_to_print(printers, reads, writes) {
                return Err(ECONNREFUSED.into());
            }
            *socket.other.borrow_mut() = to.clone();
            *socket.state.borrow_mut() = one;
            return Ok(State::New);
        }
        let there = found.ok_or(if matches!(to, Address::Unix(name) if name[0] != 0) { ENOENT } else { ECONNREFUSED })?;
        if there.callers.borrow().len() >= CALLERS {
            return Err(ECONNREFUSED.into());
        }
        let own = if let Address::Net(at) = to {
            Address::Net(SocketAddr::new(if at.ip().is_unspecified() { Ipv4Addr::LOCALHOST.into() } else { at.ip() }, socket.port()?))
        } else {
            socket.own.borrow().clone()
        };
        let [one, other] = ends();
        *socket.own.borrow_mut() = own.clone();
        *socket.other.borrow_mut() = to.clone();
        *socket.state.borrow_mut() = one;
        there.callers.borrow_mut().push_back(Caller { state: other, own: to.clone(), other: own });
        there.news();
        self.news();
        Ok(State::New)
    }

    /// Nothing can be done with it now.
    fn later(&mut self, open: &Open, socket: &Socket, flags: u64, sends: bool) -> Answer {
        let patience = socket.patience[usize::from(sends)].get();
        let over = self.me().wait.is_some_and(|wait| wait.until != FOREVER && wolfos::ticks() >= wait.until);
        if flags & message::DONT_WAIT != 0 || open.flags.get() & flag::NONBLOCK != 0 || over {
            return Err(EAGAIN.into());
        }
        self.me().woken = false;
        let until = self.until((patience != 0).then_some(patience));
        Err(Stop::Wait(Wait { until, looks: socket.looks() }))
    }

    pub fn receive(&mut self, open: &Open, socket: &Rc<Socket>, to: &mut [u8], flags: u64) -> Result<Came, Stop> {
        if flags & message::OUT_OF_BAND != 0 {
            return Err(EINVAL.into());
        }
        let peek = flags & message::PEEK != 0;
        if socket.is_letters() {
            socket.fetch();
            match socket.broken.replace(0) {
                0 => {}
                errno => return Err(errno.into()),
            }
            let mut mail = socket.mail.borrow_mut();
            // Whoever has a partner hears nobody else.
            if let Address::Net(partner) = &*socket.other.borrow() {
                mail.retain(|(who, _)| who.port() == partner.port() && (who.ip() == partner.ip() || is_here(partner.ip())));
            }
            let Some((who, letter)) = mail.front() else {
                drop(mail);
                if socket.deaf.get() {
                    return Ok((0, None));
                }
                return self.later(open, socket, flags, false).map(|_| (0, None));
            };
            let count = letter.len().min(to.len());
            to[..count].copy_from_slice(&letter[..count]);
            let came = (count as u64, Some((letter.len(), *who)));
            if !peek {
                mail.pop_front();
            }
            return Ok(came);
        }
        if to.is_empty() {
            return Ok((0, None));
        }
        let all = flags & message::WAIT_ALL != 0 && flags & message::DONT_WAIT == 0 && open.flags.get() & flag::NONBLOCK == 0;
        match socket.take(to, peek, all)? {
            Moved::Bytes(count) => {
                if let State::Near(Some(pipe), _) = &*socket.state.borrow() {
                    self.pipe_news(pipe);
                }
                Ok((count as u64, None))
            }
            Moved::Alone => Ok((0, None)),
            Moved::Later => self.later(open, socket, flags, false).map(|_| (0, None)),
        }
    }

    pub fn transmit(&mut self, open: &Open, socket: &Rc<Socket>, from: &[u8], flags: u64) -> Answer {
        if socket.is_letters() {
            let Address::Net(to) = *socket.other.borrow() else { return Err(EDESTADDRREQ.into()) };
            return self.letter(open, socket, to, from, flags);
        }
        if flags & message::OUT_OF_BAND != 0 {
            return Err(EOPNOTSUPP.into());
        }
        let moved = socket.put(from)?;
        self.transmitted(open, socket, moved, flags)
    }
    /// What became of what was to be sent.
    fn transmitted(&mut self, open: &Open, socket: &Rc<Socket>, moved: Moved, flags: u64) -> Answer {
        match moved {
            Moved::Bytes(count) => {
                if let State::Near(_, Some(pipe)) = &*socket.state.borrow() {
                    self.pipe_news(pipe);
                }
                Ok(count as u64)
            }
            Moved::Later => self.later(open, socket, flags, true),
            Moved::Alone => {
                if flags & message::NO_SIGNAL == 0 {
                    let id = self.running;
                    self.send(Some(id), Why { signal: signal::PIPE, ..Why::default() })?;
                }
                Err(EPIPE.into())
            }
        }
    }
    fn letter(&mut self, open: &Open, socket: &Rc<Socket>, to: SocketAddr, letter: &[u8], flags: u64) -> Answer {
        match socket.broken.replace(0) {
            0 => {}
            errno => return Err(errno.into()),
        }
        // A name that WolfOS has to look for goes over the network too.
        let far = !is_here(to.ip()) || to.port() == 53 && bound(&Address::Net(to), true).is_none() && net::question(letter).is_some_and(|q| q.is_for_wolfos());
        if far {
            self.permitted(false)?;
        }
        if socket.post(to, letter)? {
            self.news();
            Ok(letter.len() as u64)
        } else {
            self.later(open, socket, flags, true)
        }
    }

    pub fn send_to(&mut self, [number, at, length, flags, to, size]: [u64; 6]) -> Answer {
        let (open, socket) = self.socket_at(number)?;
        open.used[1].set(open.used[1].get() + 1);
        let from = self.bytes(at, length.min(PART))?;
        self.send_bytes(&open, &socket, from, flags, to, size)
    }
    fn send_bytes(&mut self, open: &Open, socket: &Rc<Socket>, from: &[u8], flags: u64, to: u64, size: u64) -> Answer {
        if to != 0 && size != 0 && socket.is_letters() {
            let Address::Net(to) = self.address(to, size)? else { return Err(EINVAL.into()) };
            if to.port() == 0 {
                return Err(EINVAL.into());
            }
            return self.letter(open, socket, to, from, flags);
        }
        self.transmit(open, socket, from, flags)
    }
    pub fn receive_from(&mut self, [number, at, length, flags, from, size]: [u64; 6]) -> Answer {
        let (open, socket) = self.socket_at(number)?;
        open.used[0].set(open.used[0].get() + 1);
        let to = self.room(at, length.min(PART))?;
        let (count, whose) = self.receive(&open, &socket, to, flags)?;
        self.tell(&whose.map_or(Address::Nobody, |(_, who)| Address::Net(who)), &socket, from, size)?;
        Ok(match whose {
            Some((whole, _)) if flags & message::TRUNCATED != 0 => whole as u64,
            _ => count,
        })
    }

    /// A `struct msghdr`: the address and its size, the pieces and their count,
    /// what goes with them and its size.
    fn header(&mut self, at: u64) -> Result<([u64; 6], Vec<[u64; 2]>), u64> {
        let header = self.get::<[u64; 6]>(at)?;
        if header[3] > 1024 {
            return Err(EMSGSIZE);
        }
        let pieces = (0..header[3]).map(|n| self.get::<[u64; 2]>(header[2] + n * 16)).collect::<Result<Vec<_>, _>>()?;
        Ok((header, pieces))
    }
    pub fn send_message(&mut self, number: u64, at: u64, flags: u64) -> Answer {
        let (open, socket) = self.socket_at(number)?;
        open.used[1].set(open.used[1].get() + 1);
        let ([to, size, _, _, control, more], pieces) = self.header(at)?;
        let files = self.files_sent(control, more)?;
        // They go to who is in this process, as the file is only here.
        if !files.is_empty() && !matches!(&*socket.state.borrow(), State::Near(_, Some(pipe)) if pipe.is_read_here()) {
            return Err(EOPNOTSUPP.into());
        }
        let mut whole = Vec::new();
        for [at, length] in pieces {
            let room = PART - whole.len() as u64;
            whole.extend_from_slice(self.bytes(at, length.min(room))?);
        }
        if files.is_empty() {
            return self.send_bytes(&open, &socket, &whole, flags, to, size & 0xffff_ffff);
        }
        let moved = match &*socket.state.borrow() {
            State::Near(_, Some(pipe)) => pipe.write_with(&whole, files),
            _ => Moved::Alone,
        };
        self.transmitted(&open, &socket, moved, flags)
    }
    /// The open files that go with a message; nothing else does.
    fn files_sent(&mut self, at: u64, length: u64) -> Result<Vec<Rc<Open>>, u64> {
        let mut files = Vec::new();
        let mut from = 0;
        while from + 16 <= length.min(4096) {
            let (size, kind) = (self.get::<u64>(at + from)?, self.get::<[u32; 2]>(at + from + 8)?);
            if size < 16 || size > length - from {
                return Err(EINVAL);
            }
            // SOL_SOCKET, SCM_RIGHTS
            if kind != [1, 1] {
                return Err(EOPNOTSUPP);
            }
            for n in (16..size - size % 4).step_by(4) {
                let number = self.get::<u32>(at + from + n)?;
                files.push(self.table.get(number.into())?);
            }
            from += size.next_multiple_of(8);
        }
        if files.len() > 253 { Err(EINVAL) } else { Ok(files) }
    }
    pub fn receive_message(&mut self, number: u64, at: u64, flags: u64) -> Answer {
        let (open, socket) = self.socket_at(number)?;
        open.used[0].set(open.used[0].get() + 1);
        let ([from, _, _, _, control, control_room], pieces) = self.header(at)?;
        let room = pieces.iter().fold(0u64, |all, piece| all.saturating_add(piece[1])).min(PART);
        let mut whole = vec![0; room as usize];
        // Asked for before anything is taken that could not be told then.
        for &[at, length] in &pieces {
            self.room(at, length.min(PART))?;
        }
        let (count, whose) = self.receive(&open, &socket, &mut whole, flags)?;
        let mut left = &whole[..count as usize];
        for [at, length] in pieces {
            let (now, rest) = left.split_at(left.len().min(length as usize));
            self.give(at, now)?;
            left = rest;
        }
        if from != 0 {
            self.tell(&whose.map_or(Address::Nobody, |(_, who)| Address::Net(who)), &socket, from, at + 8)?;
        }
        let cut = whose.is_some_and(|(all, _)| all as u64 > count);
        let files = match &*socket.state.borrow() {
            State::Near(Some(pipe), _) if flags & message::PEEK == 0 => pipe.rights(),
            _ => Vec::new(),
        };
        let fit = (control_room.saturating_sub(16) / 4).min(files.len() as u64);
        let less = if fit < files.len() as u64 { message::LESS } else { 0 };
        for (n, file) in (0..fit).zip(files) {
            let number = self.table.add(file, flags & message::CLOSES != 0, 0)?;
            self.put(control + 16 + n * 4, number as u32)?;
        }
        if fit != 0 {
            self.put(control, 16 + fit * 4)?;
            self.put(control + 8, [1u32, 1])?;
        }
        self.put(at + 40, if fit == 0 { 0 } else { (16 + fit * 4).next_multiple_of(8).min(control_room) })?;
        self.put(at + 48, less | if cut { message::TRUNCATED as u32 } else { 0 })?;
        Ok(match whose {
            Some((all, _)) if flags & message::TRUNCATED != 0 => all as u64,
            _ => count,
        })
    }
    /// `sendmmsg` and `recvmmsg`: several, as long as they go at once.
    pub fn messages(&mut self, [number, at, count, flags, ..]: [u64; 6], sends: bool) -> Answer {
        let mut done = 0;
        for n in 0..(count as u32 as u64).min(1024) {
            let at = at + n * 64;
            // Only the first is waited for.
            let flags = if n == 0 { flags } else { flags | message::DONT_WAIT };
            let answer = if sends { self.send_message(number, at, flags) } else { self.receive_message(number, at, flags) };
            match answer {
                Ok(length) => self.put(at + 56, length as u32)?,
                Err(_) if done != 0 => break,
                stop => return stop,
            }
            done += 1;
        }
        Ok(done)
    }

    pub fn shut(&mut self, number: u64, how: u64) -> Answer {
        let (_, socket) = self.socket_at(number)?;
        if how > 2 {
            return Err(EINVAL.into());
        }
        let (reads, writes) = (how != 1, how != 0);
        match &mut *socket.state.borrow_mut() {
            State::Near(from, to) => {
                if reads {
                    *from = None;
                }
                if writes {
                    *to = None;
                }
            }
            State::Stream(line) if socket.begun.get() => {
                if writes && !socket.dumb.get() {
                    check(wolfos::call(sys::NET_CLOSE, line.0, 1, 0))?;
                }
            }
            State::Letters(_) if *socket.other.borrow() != Address::Nobody => {}
            _ => return Err(ENOTCONN.into()),
        }
        socket.deaf.set(socket.deaf.get() || reads);
        socket.dumb.set(socket.dumb.get() || writes);
        self.news();
        Ok(0)
    }

    /// `getsockname`, and with `other` `getpeername`
    pub fn socket_name(&mut self, number: u64, at: u64, length: u64, other: bool) -> Answer {
        let (_, socket) = self.socket_at(number)?;
        let name = if other { socket.other.borrow().clone() } else { socket.own.borrow().clone() };
        let is_far = |to: &Address| matches!(to, Address::Net(to) if !is_here(to.ip()));
        let name = match &*socket.state.borrow() {
            State::Stream(line) if !other => line.end(4).map_or(name, Address::Net),
            State::New | State::Listening(_) if other => return Err(ENOTCONN.into()),
            State::Letters(_) if other && name == Address::Nobody => return Err(ENOTCONN.into()),
            State::Lost => return Err(EIO.into()),
            // Which of its addresses it would use: C libraries ask that to find
            // the best of many.
            State::Letters(_) if !other && is_far(&socket.other.borrow()) => {
                let Address::Net(to) = *socket.other.borrow() else { return Err(EINVAL.into()) };
                let port = socket.port()?;
                match Line::to(sys::NET_DATAGRAM, &to.ip().to_string(), to.port()).and_then(|line| line.end(4)) {
                    Ok(own) => Address::Net(SocketAddr::new(own.ip(), port)),
                    Err(_) => name,
                }
            }
            _ => name,
        };
        self.tell(&name, &socket, at, length)?;
        Ok(0)
    }

    /// `setsockopt`. What WolfOS does in its own way is noted only; what would
    /// change what a program relies on and is not there is refused.
    pub fn set_option(&mut self, [number, level, what, at, length, _]: [u64; 6]) -> Answer {
        let (_, socket) = self.socket_at(number)?;
        let which = (level as u32, what as u32);
        match which {
            // RCVTIMEO, SNDTIMEO
            (1, 20 | 21) => {
                let [seconds, rest] = if length >= 16 { self.get::<[u64; 2]>(at)? } else { return Err(EINVAL.into()) };
                if rest >= 1_000_000 {
                    return Err(Stop::Errno(33));
                }
                socket.patience[usize::from(what == 21)].set((seconds as i64).max(0) as u64 * time::SECOND + rest * 1000);
                return Ok(0);
            }
            // LINGER has two numbers: closing never waits.
            (1, 13) if length >= 8 => return Ok(0),
            _ if !is_noted(which) => return Err(ENOPROTOOPT.into()),
            _ => {}
        }
        let value = match length {
            0 => return Err(EINVAL.into()),
            1..4 => self.get::<u8>(at)?.into(),
            _ => self.get::<u32>(at)?,
        };
        let mut options = socket.options.borrow_mut();
        options.retain(|(other, _)| *other != which);
        options.push((which, value));
        Ok(0)
    }
    pub fn option(&mut self, [number, level, what, at, length, _]: [u64; 6]) -> Answer {
        let (_, socket) = self.socket_at(number)?;
        let which = (level as u32, what as u32);
        let room = self.get::<u32>(length)? as usize;
        let value: Vec<u8> = match which {
            (1, 20 | 21) => {
                let span = socket.patience[usize::from(what == 21)].get();
                [span / time::SECOND, span % time::SECOND / 1000].iter().flat_map(|n| n.to_le_bytes()).collect()
            }
            (1, 13) => vec![0; 8],
            _ => {
                let value = match which {
                    // ERROR: told once
                    (1, 4) => {
                        socket.reached();
                        socket.fetch();
                        socket.broken.replace(0) as u32
                    }
                    (1, 3) => if socket.is_letters() { 2 } else { 1 },
                    (1, 39) => socket.kind.into(),
                    (1, 38) => if socket.kind == net::UNIX { 0 } else if socket.is_letters() { 17 } else { 6 },
                    (1, 30) => matches!(*socket.state.borrow(), State::Listening(_)).into(),
                    _ if is_noted(which) => {
                        let set = socket.options.borrow().iter().find(|(other, _)| *other == which).map(|(_, value)| *value);
                        // SNDBUF, RCVBUF
                        set.unwrap_or(if matches!(which, (1, 7 | 8)) { HELD as u32 } else { 0 })
                    }
                    _ => return Err(ENOPROTOOPT.into()),
                };
                value.to_le_bytes().into()
            }
        };
        let count = value.len().min(room);
        self.give(at, &value[..count])?;
        self.put(length, count as u32)?;
        Ok(0)
    }
}

/// Options that change nothing here a program could see but for asking back.
fn is_noted(which: (u32, u32)) -> bool {
    match which {
        // REUSEADDR, DONTROUTE is not, SNDBUF, RCVBUF, KEEPALIVE, REUSEPORT
        (1, 2 | 7 | 8 | 9 | 15) => true,
        // TOS, TTL, MTU_DISCOVER, RECVERR
        (0, 1 | 2 | 10 | 11) => true,
        // MTU_DISCOVER, RECVERR, V6ONLY, TCLASS
        (41, 23 | 25 | 26 | 67) => true,
        // NODELAY, CORK, KEEPIDLE, KEEPINTVL, KEEPCNT, QUICKACK, USER_TIMEOUT
        (6, 1 | 3 | 4 | 5 | 6 | 12 | 18) => true,
        _ => false,
    }
}
/// Only this program itself can call there.
fn is_here_only(ip: IpAddr) -> bool {
    ip.is_loopback()
}
/// Both ends of a connection within the program.
fn ends() -> [State; 2] {
    let (there, back) = (Rc::new(Pipe::default()), Rc::new(Pipe::default()));
    [State::Near(Some(Reader::new(back.clone())), Some(Writer::new(there.clone()))), State::Near(Some(Reader::new(there)), Some(Writer::new(back)))]
}
