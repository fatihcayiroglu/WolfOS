//! WS2_32 (ADR-0519): sockets on WolfOS's streams and datagrams. The person
//! has to allow a program the network, as every program of WolfOS; whoever is
//! refused gets WSAEACCES.

use alloc::{boxed::Box, collections::VecDeque, ffi::CString, rc::{Rc, Weak}, string::{String, ToString}, vec::Vec};
use core::cell::{Cell, RefCell};
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use core::ptr::null_mut;

use crate::{Word, either};
use crate::global::Global;
use crate::object::{self, Kind, Object, Overlapped, PENDING};
use crate::raw::{bytes, get, give, maybe, put, room};
use crate::text::{maybe_narrow, maybe_wide, narrow, wide};
use crate::thread::{self, set_error};
use wolfos::{check, sys};

/// Winsock's errors.
pub mod error {
    pub const ACCESS: u32 = 10013;
    pub const FAULT: u32 = 10014;
    pub const INVALID: u32 = 10022;
    pub const WOULD_BLOCK: u32 = 10035;
    pub const UNDER_WAY: u32 = 10037;
    pub const NO_SOCKET: u32 = 10038;
    pub const TOO_LONG: u32 = 10040;
    pub const WRONG_TYPE: u32 = 10041;
    pub const NO_OPTION: u32 = 10042;
    pub const NO_PROTOCOL: u32 = 10043;
    pub const NO_TYPE: u32 = 10044;
    pub const NOT_DONE: u32 = 10045;
    pub const NO_FAMILY: u32 = 10047;
    pub const TAKEN: u32 = 10048;
    pub const NO_ADDRESS: u32 = 10049;
    pub const NET_DOWN: u32 = 10050;
    pub const RESET: u32 = 10054;
    pub const NO_ROOM: u32 = 10055;
    pub const CONNECTED: u32 = 10056;
    pub const NOT_CONNECTED: u32 = 10057;
    pub const SHUT: u32 = 10058;
    pub const TIMED_OUT: u32 = 10060;
    pub const REFUSED: u32 = 10061;
    pub const UNREACHABLE: u32 = 10065;
    pub const NOT_STARTED: u32 = 10093;
    pub const NO_HOST: u32 = 11001;
    pub const TRY_AGAIN: u32 = 11002;
    pub const NO_SERVICE: u32 = 10109;
}
use error::*;

const FAILED: i32 = -1;
const NONE: Word = Word::MAX;
const EAGAIN: u64 = 11;
const V4: i32 = 2;
const V6: i32 = 23;

/// What WolfOS says, in Winsock's numbers.
fn wsa(why: u64) -> u32 {
    match why {
        2 => NO_HOST,
        9 => NO_SOCKET,
        11 => WOULD_BLOCK,
        13 => ACCESS,
        14 => FAULT,
        16 => NO_ROOM,
        19 | 100 => NET_DOWN,
        101 => UNREACHABLE,
        104 => RESET,
        110 => TIMED_OUT,
        _ => INVALID,
    }
}
fn fail(why: u32) -> i32 {
    set_error(why);
    FAILED
}
fn done(answer: Result<i32, u32>) -> i32 {
    answer.unwrap_or_else(fail)
}

/// Another host's address as the system calls take it (24 bytes, aligned).
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct Place([u8; 24]);
impl Place {
    fn new(address: SocketAddr) -> Self {
        let mut out = [0; 24];
        out[2..4].copy_from_slice(&address.port().to_le_bytes());
        match address.ip().to_canonical() {
            IpAddr::V4(ip) => {
                out[0] = 4;
                out[8..12].copy_from_slice(&ip.octets());
            }
            IpAddr::V6(ip) => {
                out[0] = 6;
                out[8..].copy_from_slice(&ip.octets());
            }
        }
        Self(out)
    }
    fn read(from: &[u8]) -> SocketAddr {
        let part = |n: usize| from.get(n).copied().unwrap_or(0);
        let ip = if part(0) == 4 { IpAddr::from([part(8), part(9), part(10), part(11)]) } else { IpAddr::from(core::array::from_fn::<u8, 16, _>(|n| part(8 + n))) };
        SocketAddr::new(ip, u16::from_le_bytes([part(2), part(3)]))
    }
}

/// One of WolfOS's handles; closed when it is let go.
pub struct Line(u64);
impl Drop for Line {
    fn drop(&mut self) {
        wolfos::call(sys::NET_CLOSE, self.0, 0, 0);
    }
}
impl Line {
    fn open(number: u64, to: SocketAddr) -> Result<Self, u32> {
        let host = to.ip().to_canonical().to_string();
        Self::name(number, &host, to.port())
    }
    pub fn name(number: u64, host: &str, port: u16) -> Result<Self, u32> {
        check(wolfos::call(number, host.as_ptr() as u64, host.len() as u64, port.into())).map(Self).map_err(wsa)
    }
    fn listen(kind: u64, port: u16) -> Result<Self, u32> {
        check(wolfos::call(sys::NET_LISTEN, kind, port.into(), 0)).map(Self).map_err(|why| if why == 16 { TAKEN } else { wsa(why) })
    }
    /// 0 on the way, 1 open, 2 the other side has sent everything.
    pub fn state(&self) -> Result<u64, u64> {
        check(wolfos::call(sys::NET_STATUS, 1, self.0, 0))
    }
    fn end(&self, what: u64) -> Result<SocketAddr, u64> {
        let mut who = Place([0; 24]);
        check(wolfos::call(sys::NET_STATUS, what, self.0, who.0.as_mut_ptr() as u64)).map(|_| Place::read(&who.0))
    }
    pub fn receive(&self, to: &mut [u8]) -> Result<usize, u64> {
        check(wolfos::call(sys::NET_RECEIVE, self.0, to.as_mut_ptr() as u64, to.len() as u64)).map(|n| n as usize)
    }
    pub fn send(&self, from: &[u8]) -> Result<usize, u64> {
        check(wolfos::call(sys::NET_SEND, self.0, from.as_ptr() as u64, from.len() as u64)).map(|n| n as usize)
    }
}

enum State {
    New,
    Listening(Line),
    Stream(Line),
    /// Datagrams with one host: `connect` was called.
    One(Line, SocketAddr),
    /// Datagrams to whom the program wrote first, each on a line of its own:
    /// being written to by anybody is another permission.
    Some(Vec<(Line, SocketAddr)>),
    /// Datagrams with everybody, on a port.
    All(Line),
}

/// `WSAEventSelect`: whom to tell of what.
struct Told {
    event: Weak<Object>,
    wants: u32,
    /// What it was told and has not asked about, and what it was told since
    /// it last did something about it.
    news: u32,
    silent: u32,
}
/// An operation with an OVERLAPPED that is under way.
struct Later {
    overlapped: *mut Overlapped,
    pieces: Vec<(Word, u32)>,
    sends: bool,
    /// How much of it has gone.
    gone: usize,
}

pub struct Socket {
    six: bool,
    letters: bool,
    port: Cell<u16>,
    bound: Cell<bool>,
    state: RefCell<State>,
    /// Bytes of the stream that came, and whether they were the last.
    held: RefCell<VecDeque<u8>>,
    over: Cell<bool>,
    mail: RefCell<VecDeque<(SocketAddr, Vec<u8>)>>,
    callers: RefCell<VecDeque<(Line, SocketAddr)>>,
    /// Why it ended, or could not begin.
    broken: Cell<u32>,
    waits: Cell<bool>,
    /// The other side answered once.
    begun: Cell<bool>,
    deaf: Cell<bool>,
    dumb: Cell<bool>,
    /// SO_RCVTIMEO and SO_SNDTIMEO.
    patience: [Cell<u32>; 2],
    /// Options that were set and only told back: number and value.
    options: RefCell<Vec<((i32, i32), u64)>>,
    told: RefCell<Option<Told>>,
    later: RefCell<VecDeque<Later>>,
}
/// How many there are.
static OPEN: Count = Count(Cell::new(0));
struct Count(Cell<usize>);
// SAFETY: one thread at a time runs this library.
unsafe impl Sync for Count {}
impl core::ops::Deref for Count {
    type Target = Cell<usize>;
    fn deref(&self) -> &Cell<usize> {
        &self.0
    }
}
/// Whether something may come over the network: the kernel wakes nobody for it.
pub fn any() -> bool {
    OPEN.get() != 0
}
/// Those that `look` has to look at.
static WATCHED: Global<Vec<Weak<Object>>> = Global::new(Vec::new());

/// FD_READ, FD_WRITE, FD_ACCEPT, FD_CONNECT, FD_CLOSE
const READ: u32 = 1;
const WRITE: u32 = 2;
const ACCEPT: u32 = 8;
const CONNECT: u32 = 16;
const CLOSE: u32 = 32;

impl Socket {
    fn new(six: bool, letters: bool) -> Self {
        OPEN.set(OPEN.get() + 1);
        Self {
            six,
            letters,
            port: 0.into(),
            bound: false.into(),
            state: RefCell::new(State::New),
            held: RefCell::default(),
            over: false.into(),
            mail: RefCell::default(),
            callers: RefCell::default(),
            broken: 0.into(),
            waits: true.into(),
            begun: false.into(),
            deaf: false.into(),
            dumb: false.into(),
            patience: [const { Cell::new(0) }; 2],
            options: RefCell::default(),
            told: RefCell::new(None),
            later: RefCell::default(),
        }
    }

    /// Bring in what is there: a piece of the stream, letters, a caller.
    fn fetch(&self) {
        match &*self.state.borrow() {
            State::Stream(line) => {
                if self.over.get() || self.broken.get() != 0 || !self.held.borrow().is_empty() {
                    return;
                }
                let mut piece = [0; 1024];
                match line.receive(&mut piece) {
                    Ok(0) => self.over.set(true),
                    Ok(count) => self.held.borrow_mut().extend(&piece[..count]),
                    Err(EAGAIN) => {}
                    Err(why) => self.broken.set(wsa(why)),
                }
            }
            State::Listening(line) => {
                let mut who = Place([0; 24]);
                if self.callers.borrow().is_empty()
                    && let Ok(caller) = check(wolfos::call(sys::NET_ACCEPT, line.0, who.0.as_mut_ptr() as u64, 0))
                {
                    self.callers.borrow_mut().push_back((Line(caller), Place::read(&who.0)));
                }
            }
            State::One(line, who) => self.collect(line, *who),
            State::Some(lines) => lines.iter().for_each(|(line, who)| self.collect(line, *who)),
            State::All(line) => {
                let mut letter = [0u8; 24 + wolfos::net::DATAGRAM];
                if self.mail.borrow().is_empty()
                    && let Ok(count) = check(wolfos::call(sys::NET_RECEIVE_FROM, line.0, letter.as_mut_ptr() as u64, letter.len() as u64))
                {
                    self.mail.borrow_mut().push_back((Place::read(&letter), letter[24..24 + count as usize].to_vec()));
                }
            }
            State::New => {}
        }
    }
    fn collect(&self, line: &Line, who: SocketAddr) {
        let mut letter = [0u8; wolfos::net::DATAGRAM];
        if self.mail.borrow().len() < 4
            && let Ok(count) = line.receive(&mut letter)
        {
            self.mail.borrow_mut().push_back((who, letter[..count].to_vec()));
        }
    }

    /// Whether something can be taken without waiting, an end or error too.
    fn readable(&self) -> bool {
        self.fetch();
        let begun = matches!(*self.state.borrow(), State::Stream(_)) && self.reached() == Some(true);
        begun && (self.over.get() || self.broken.get() != 0)
            || !self.held.borrow().is_empty()
            || !self.mail.borrow().is_empty()
            || !self.callers.borrow().is_empty()
    }
    /// Whether the other side has answered: None while it has not.
    fn reached(&self) -> Option<bool> {
        let State::Stream(line) = &*self.state.borrow() else { return Some(self.letters) };
        match line.state() {
            Ok(0) => None,
            Ok(_) => {
                self.begun.set(true);
                Some(true)
            }
            // What came before it failed can still be read.
            Err(_) if self.begun.get() => Some(true),
            Err(why) => {
                self.broken.set(wsa(why));
                Some(false)
            }
        }
    }
    fn writable(&self) -> bool {
        match &*self.state.borrow() {
            State::Stream(line) => self.reached() == Some(true) && check(wolfos::call(sys::NET_STATUS, 2, line.0, 0)).is_ok_and(|n| n < 16 << 10),
            State::Listening(_) => false,
            State::New => self.letters,
            _ => true,
        }
    }
    fn failed_to_connect(&self) -> bool {
        matches!(*self.state.borrow(), State::Stream(_)) && self.reached() == Some(false)
    }

    /// Wait until `test` answers, as long as this socket does.
    fn wait<R>(&self, flags: u32, sends: bool, mut test: impl FnMut() -> Option<Result<R, u32>>) -> Result<R, u32> {
        // MSG_DONTWAIT is not Winsock's; only the socket says it.
        let _ = flags;
        if let Some(answer) = test() {
            return answer;
        }
        if !self.waits.get() {
            return Err(WOULD_BLOCK);
        }
        let patience = self.patience[usize::from(sends)].get();
        let until = if patience == 0 { thread::FOREVER } else { thread::after(patience) };
        thread::wait(until, test).unwrap_or(Err(TIMED_OUT))
    }

    /// Take bytes of the stream, or None if there are none yet.
    fn take(&self, to: &mut [u8], peek: bool) -> Option<Result<usize, u32>> {
        if self.deaf.get() {
            return Some(Err(SHUT));
        }
        let mut count = 0;
        while count < to.len() {
            self.fetch();
            let mut held = self.held.borrow_mut();
            if held.is_empty() {
                break;
            }
            let part = held.len().min(to.len() - count);
            if peek {
                to.iter_mut().zip(held.iter()).for_each(|(to, from)| *to = *from);
                return Some(Ok(part));
            }
            to[count..].iter_mut().zip(held.drain(..part)).for_each(|(to, from)| *to = from);
            count += part;
        }
        self.done_about(READ);
        if count != 0 || to.is_empty() {
            Some(Ok(count))
        } else if self.over.get() {
            Some(Ok(0))
        } else if self.broken.get() != 0 {
            Some(Err(self.broken.get()))
        } else {
            None
        }
    }
    /// Send what there is room for, or None if there is none.
    fn give(&self, from: &[u8]) -> Option<Result<usize, u32>> {
        if self.dumb.get() {
            return Some(Err(SHUT));
        }
        let state = self.state.borrow();
        let State::Stream(line) = &*state else { return Some(Err(NOT_CONNECTED)) };
        let mut count = 0;
        for piece in from.chunks(1024) {
            match line.send(piece) {
                Ok(n) => {
                    count += n;
                    if n < piece.len() {
                        break;
                    }
                }
                Err(EAGAIN) => break,
                Err(_) if count != 0 => break,
                Err(why) => return Some(Err(wsa(why))),
            }
        }
        self.done_about(WRITE);
        (count != 0 || from.is_empty()).then_some(Ok(count))
    }
    /// One whole letter to `who`.
    fn post(&self, who: SocketAddr, letter: &[u8]) -> Option<Result<usize, u32>> {
        if letter.len() > wolfos::net::DATAGRAM {
            return Some(Err(TOO_LONG));
        }
        if letter.is_empty() {
            return Some(Err(NOT_DONE));
        }
        let mut state = self.state.borrow_mut();
        if matches!(*state, State::New) {
            *state = State::Some(Vec::new());
        }
        let sent = match &mut *state {
            State::One(line, _) => line.send(letter),
            State::Some(lines) => {
                let at = match lines.iter().position(|(_, known)| *known == who) {
                    Some(at) => at,
                    None => {
                        if lines.len() == 4 {
                            // The one it wrote to first has had its time.
                            lines.remove(0);
                        }
                        match Line::open(sys::NET_DATAGRAM, who) {
                            Ok(line) => lines.push((line, who)),
                            Err(why) => return Some(Err(why)),
                        }
                        lines.len() - 1
                    }
                };
                lines[at].0.send(letter)
            }
            State::All(line) => {
                let whole: Vec<u8> = Place::new(who).0.iter().chain(letter).copied().collect();
                check(wolfos::call(sys::NET_SEND_TO, line.0, whole.as_ptr() as u64, whole.len() as u64)).map(|n| n as usize)
            }
            _ => return Some(Err(WRONG_TYPE)),
        };
        match sent {
            Ok(count) => Some(Ok(count)),
            Err(EAGAIN) => None,
            Err(why) => Some(Err(wsa(why))),
        }
    }

    /// The program did what `what` told it that it could: it may be told again.
    fn done_about(&self, what: u32) {
        if let Some(told) = &mut *self.told.borrow_mut() {
            told.silent &= !what;
        }
    }
    /// What there is to tell now.
    fn news(&self) -> u32 {
        let mut news = 0;
        let streams = matches!(*self.state.borrow(), State::Stream(_));
        let reached = if streams { self.reached() } else { None };
        if reached.is_some() {
            news |= CONNECT;
        }
        if self.writable() {
            news |= WRITE;
        }
        if self.readable() {
            news |= if !self.callers.borrow().is_empty() {
                ACCEPT
            } else if self.held.borrow().is_empty() && streams {
                CLOSE
            } else {
                READ
            };
        }
        news
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        OPEN.set(OPEN.get() - 1);
        for later in self.later.take() {
            // ERROR_OPERATION_ABORTED
            object::finish(later.overlapped, later.gone as u32, 995, None);
        }
    }
}

/// Tell those who want to know what happened, and go on with what is under
/// way. Called whenever the program waits.
pub fn look() {
    if WATCHED.get().is_empty() {
        return;
    }
    let all: Vec<Rc<Object>> = {
        let mut watched = WATCHED.get();
        watched.retain(|w| w.strong_count() != 0);
        watched.iter().filter_map(Weak::upgrade).collect()
    };
    for object in &all {
        let Kind::Socket(socket) = &object.kind else { continue };
        go_on(object, socket);
        let news = if socket.told.borrow().is_some() { socket.news() } else { 0 };
        let mut told = socket.told.borrow_mut();
        let Some(told) = &mut *told else { continue };
        let fresh = news & told.wants & !told.silent;
        if fresh != 0 {
            told.silent |= fresh;
            told.news |= fresh;
            if let Some(Kind::Event { set, .. }) = told.event.upgrade().as_deref().map(|o| &o.kind) {
                set.set(true);
            }
            thread::changed();
        }
    }
}
/// The operations of one socket that are under way, in their order.
fn go_on(object: &Rc<Object>, socket: &Socket) {
    for sends in [false, true] {
        loop {
            let Some(at) = socket.later.borrow().iter().position(|l| l.sends == sends) else { break };
            let Some(mut later) = socket.later.borrow_mut().remove(at) else { break };
            match step(socket, &mut later) {
                Some(answer) => {
                    let (count, status) = answer.map_or_else(|why| (0, why), |count| (count, 0));
                    object::finish(later.overlapped, count as u32, status, object.told_at());
                }
                None => {
                    socket.later.borrow_mut().insert(at, later);
                    break;
                }
            }
        }
    }
}
fn step(socket: &Socket, later: &mut Later) -> Option<Result<usize, u32>> {
    if !later.sends {
        return receive_pieces(socket, &later.pieces, false);
    }
    let all: Vec<u8> = gathered(&later.pieces);
    while later.gone < all.len() {
        match socket.give(&all[later.gone..])? {
            Ok(count) => later.gone += count,
            Err(why) => return Some(Err(why)),
        }
    }
    Some(Ok(all.len()))
}
fn gathered(pieces: &[(Word, u32)]) -> Vec<u8> {
    pieces.iter().flat_map(|&(at, count)| bytes(at as *const u8, count as usize)).copied().collect()
}
/// Fill the pieces one after the other, as far as there is something.
fn receive_pieces(socket: &Socket, pieces: &[(Word, u32)], peek: bool) -> Option<Result<usize, u32>> {
    let mut sum = 0;
    for (n, &(at, count)) in pieces.iter().enumerate() {
        match socket.take(room(at as *mut u8, count as usize), peek) {
            Some(Ok(some)) => {
                sum += some;
                if some < count as usize || peek {
                    break;
                }
            }
            other if n == 0 => return other,
            _ => break,
        }
    }
    Some(Ok(sum))
}

fn with<R>(handle: Word, use_: impl FnOnce(&Rc<Object>, &Socket) -> Result<R, u32>) -> Result<R, u32> {
    if STARTED.get().users == 0 {
        return Err(NOT_STARTED);
    }
    let object = object::get(handle).ok_or(NO_SOCKET)?;
    let Kind::Socket(socket) = &object.kind else { return Err(NO_SOCKET) };
    use_(&object, socket)
}
fn watch(object: &Rc<Object>) {
    let mut watched = WATCHED.get();
    let this = Rc::downgrade(object);
    if !watched.iter().any(|w| w.ptr_eq(&this)) {
        watched.push(this);
    }
}

struct Started {
    users: u32,
    /// The person was asked for the network, or for being called.
    asked: [bool; 2],
    /// Pages of answers that belong to Winsock, for `gethostbyname` and such.
    host: Option<Box<Host>>,
    text: [u8; 64],
}
static STARTED: Global<Started> = Global::new(Started { users: 0, asked: [false; 2], host: None, text: [0; 64] });

/// Ask the person once, in the terminal the program was started from, and
/// give them a minute. What they decided before holds without a question.
pub fn permitted(serve: bool) -> Result<(), u32> {
    let bit = if serve { wolfos::net::SERVE | wolfos::net::ALLOWED } else { wolfos::net::ALLOWED };
    let may = || (wolfos::net::status() & bit == bit).then_some(());
    if may().is_some() {
        return Ok(());
    }
    if core::mem::replace(&mut STARTED.get().asked[usize::from(serve)], true) {
        return Err(ACCESS);
    }
    let name = crate::load::program_name();
    if serve {
        wolfos::println!("{name} wants to be called over the network: answer the question, or type net serve {}", wolfos::pid());
    } else {
        wolfos::println!("{name} wants the network: answer the question, or type net allow {}", wolfos::pid());
    }
    let kind = if serve { wolfos::ask::SERVE } else { wolfos::ask::NETWORK };
    thread::answer(kind, 60_000).then_some(()).ok_or(ACCESS)
}

// Beginning and errors.

pub extern "win64" fn startup(version: u32, to: *mut u8) -> i32 {
    let version = version as u16;
    if version as u8 == 0 {
        // WSAVERNOTSUPPORTED
        return 10092;
    }
    let ours = if version as u8 > 2 || version == 0x0002 { 0x0202 } else { version };
    room(to, either(408, 400)).fill(0);
    put(to.cast(), ours);
    put(to.wrapping_add(2).cast(), 0x0202u16);
    give(to.wrapping_add(either(16, 4)), b"WolfBridge");
    give(to.wrapping_add(either(16, 4) + 257), b"Running");
    STARTED.get().users += 1;
    0
}
pub extern "win64" fn cleanup() -> i32 {
    let mut started = STARTED.get();
    if started.users == 0 {
        drop(started);
        return fail(NOT_STARTED);
    }
    started.users -= 1;
    0
}

// Addresses.

/// sockaddr_in or sockaddr_in6.
fn read_address(at: *const u8, length: i32) -> Result<SocketAddr, u32> {
    if at.is_null() || length < 16 {
        return Err(FAULT);
    }
    let port = u16::from_be(get(at.wrapping_add(2).cast()));
    match i32::from(get(at.cast::<u16>())) {
        V4 => Ok(SocketAddr::new(IpAddr::from(get(at.wrapping_add(4).cast::<[u8; 4]>())), port)),
        V6 if length >= 28 => Ok(SocketAddr::new(IpAddr::from(get(at.wrapping_add(8).cast::<[u8; 16]>())), port)),
        V6 => Err(FAULT),
        _ => Err(NO_FAMILY),
    }
}
/// The bytes of it, and how many; `six` wants IPv4 addresses mapped.
fn address_bytes(address: SocketAddr, six: bool) -> ([u8; 28], usize) {
    let mut out = [0; 28];
    out[2..4].copy_from_slice(&address.port().to_be_bytes());
    match (address.ip(), six) {
        (IpAddr::V4(ip), false) => {
            out[0] = V4 as u8;
            out[4..8].copy_from_slice(&ip.octets());
            (out, 16)
        }
        (ip, _) => {
            out[0] = V6 as u8;
            let ip = match ip {
                IpAddr::V4(ip) => ip.to_ipv6_mapped(),
                IpAddr::V6(ip) => ip,
            };
            out[8..24].copy_from_slice(&ip.octets());
            (out, 28)
        }
    }
}
fn give_address(address: SocketAddr, six: bool, to: *mut u8, length: *mut i32) -> Result<(), u32> {
    if to.is_null() || length.is_null() {
        return Ok(());
    }
    let (out, count) = address_bytes(address, six);
    if (get(length) as usize) < count {
        return Err(FAULT);
    }
    room(to, count).copy_from_slice(&out[..count]);
    put(length, count as i32);
    Ok(())
}
fn nowhere(six: bool, port: u16) -> SocketAddr {
    SocketAddr::new(if six { Ipv6Addr::UNSPECIFIED.into() } else { Ipv4Addr::UNSPECIFIED.into() }, port)
}

// Sockets.

pub extern "win64" fn socket(family: i32, kind: i32, protocol: i32) -> Word {
    let why = match (family, kind, protocol) {
        _ if STARTED.get().users == 0 => NOT_STARTED,
        (V4 | V6, 1, 0 | 6) | (V4 | V6, 2, 0 | 17) => {
            let socket = Socket::new(family == V6, kind == 2);
            return object::add(Object::new(Kind::Socket(Box::new(socket))), false);
        }
        (V4 | V6, 1 | 2, _) => NO_PROTOCOL,
        (V4 | V6, ..) => NO_TYPE,
        _ => NO_FAMILY,
    };
    set_error(why);
    NONE
}
pub extern "win64" fn socket_ex(family: i32, kind: i32, protocol: i32, _info: Word, _group: u32, _flags: u32) -> Word {
    socket(family, kind, protocol)
}
pub extern "win64" fn close(handle: Word) -> i32 {
    done(with(handle, |_, _| Ok(0)).inspect(|_| {
        object::close(handle);
    }))
}
pub extern "win64" fn bind(handle: Word, address: *const u8, length: i32) -> i32 {
    done(with(handle, |_, s| {
        let at = read_address(address, length)?;
        if s.bound.get() || !matches!(*s.state.borrow(), State::New) {
            return Err(INVALID);
        }
        // One of this machine's addresses alone cannot be chosen.
        if !at.ip().is_unspecified() {
            return Err(NO_ADDRESS);
        }
        if s.letters && at.port() != 0 {
            permitted(true)?;
            *s.state.borrow_mut() = State::All(Line::listen(1, at.port())?);
        }
        s.port.set(at.port());
        s.bound.set(true);
        Ok(0)
    }))
}
pub extern "win64" fn listen(handle: Word, _most: i32) -> i32 {
    done(with(handle, |_, s| {
        if s.letters {
            return Err(NOT_DONE);
        }
        if matches!(*s.state.borrow(), State::Listening(_)) {
            return Ok(0);
        }
        if !matches!(*s.state.borrow(), State::New) {
            return Err(CONNECTED);
        }
        if !s.bound.get() {
            return Err(INVALID);
        }
        permitted(true)?;
        let line = if s.port.get() != 0 {
            Line::listen(0, s.port.get())?
        } else {
            // Any that is free.
            let begin = wolfos::ticks() as u16 % 16000;
            let mut found = Err(TAKEN);
            for n in 0..16 {
                let port = 49152 + (begin + n * 997) % 16000;
                found = Line::listen(0, port);
                if found.is_ok() {
                    s.port.set(port);
                }
                if !matches!(found, Err(TAKEN)) {
                    break;
                }
            }
            found?
        };
        *s.state.borrow_mut() = State::Listening(line);
        Ok(0)
    }))
}
pub extern "win64" fn accept(handle: Word, address: *mut u8, length: *mut i32) -> Word {
    let taken = with(handle, |_, s| {
        if !matches!(*s.state.borrow(), State::Listening(_)) {
            return Err(INVALID);
        }
        let (line, who) = s.wait(0, false, || {
            s.fetch();
            s.callers.borrow_mut().pop_front().map(Ok)
        })?;
        s.done_about(ACCEPT);
        give_address(who, s.six, address, length)?;
        let new = Socket::new(s.six, false);
        *new.state.borrow_mut() = State::Stream(line);
        new.begun.set(true);
        new.waits.set(s.waits.get());
        Ok(object::add(Object::new(Kind::Socket(Box::new(new))), false))
    });
    taken.unwrap_or_else(|why| {
        set_error(why);
        NONE
    })
}
pub extern "win64" fn accept_ex(handle: Word, address: *mut u8, length: *mut i32, call: Word, _with: Word) -> Word {
    if call != 0 {
        set_error(NOT_DONE);
        return NONE;
    }
    accept(handle, address, length)
}
pub extern "win64" fn connect(handle: Word, address: *const u8, length: i32) -> i32 {
    done(with(handle, |_, s| {
        let to = read_address(address, length)?;
        if s.letters {
            if matches!(*s.state.borrow(), State::All(_)) {
                return Err(NOT_DONE);
            }
            if to.port() == 0 || to.ip().is_unspecified() {
                *s.state.borrow_mut() = State::New;
                return Ok(0);
            }
            permitted(false)?;
            *s.state.borrow_mut() = State::One(Line::open(sys::NET_DATAGRAM, to)?, to);
            return Ok(0);
        }
        match &*s.state.borrow() {
            State::New => {}
            State::Stream(_) => return Err(if s.reached().is_none() { UNDER_WAY } else { CONNECTED }),
            _ => return Err(INVALID),
        }
        if to.port() == 0 || to.ip().is_unspecified() || s.bound.get() && s.port.get() != 0 {
            return Err(NO_ADDRESS);
        }
        permitted(false)?;
        *s.state.borrow_mut() = State::Stream(Line::open(sys::NET_CONNECT, to)?);
        // Windows says so even if the answer is there at once.
        if !s.waits.get() {
            return Err(WOULD_BLOCK);
        }
        // The other side has as long as WolfOS gives it.
        match thread::wait(thread::FOREVER, || s.reached()) {
            Some(true) => Ok(0),
            _ => Err(connect_error(s)),
        }
    }))
}
/// Whoever ends a connection before it was one refused it.
fn connect_error(s: &Socket) -> u32 {
    match s.broken.get() {
        RESET => REFUSED,
        why => why,
    }
}
pub extern "win64" fn connect_ex(handle: Word, address: *const u8, length: i32, _data: Word, _answer: Word, _want: Word, _group: Word) -> i32 {
    connect(handle, address, length)
}
/// SD_RECEIVE 0, SD_SEND 1, SD_BOTH 2
pub extern "win64" fn shutdown(handle: Word, how: i32) -> i32 {
    done(with(handle, |_, s| {
        if !(0..=2).contains(&how) {
            return Err(INVALID);
        }
        match &*s.state.borrow() {
            State::Stream(line) if s.reached() == Some(true) => {
                if how != 0 && !s.dumb.replace(true) {
                    check(wolfos::call(sys::NET_CLOSE, line.0, 1, 0)).map_err(wsa)?;
                }
            }
            State::One(..) => s.dumb.set(how != 0 || s.dumb.get()),
            _ => return Err(NOT_CONNECTED),
        }
        if how != 1 {
            s.deaf.set(true);
        }
        Ok(0)
    }))
}

// Sending and receiving.

const PEEK: u32 = 2;
/// MSG_PEEK, MSG_WAITALL
const RECEIVE_FLAGS: u32 = PEEK | 8;

fn send_all(s: &Socket, from: &[u8], flags: u32) -> Result<i32, u32> {
    if flags & !4 != 0 {
        return Err(NOT_DONE);
    }
    let who = if let State::One(_, who) = &*s.state.borrow() { Some(*who) } else { None };
    if s.letters {
        let who = who.ok_or(NOT_CONNECTED)?;
        if s.dumb.get() {
            return Err(SHUT);
        }
        return s.wait(flags, true, || s.post(who, from)).map(|n| n as i32);
    }
    let mut count = 0;
    loop {
        match s.wait(flags, true, || s.give(&from[count..])) {
            Ok(n) => count += n,
            Err(_) if count != 0 => break,
            Err(why) => return Err(why),
        }
        if count >= from.len() || !s.waits.get() {
            break;
        }
    }
    Ok(count as i32)
}
pub extern "win64" fn send(handle: Word, from: *const u8, count: i32, flags: u32) -> i32 {
    done(with(handle, |_, s| send_all(s, bytes(from, count.max(0) as usize), flags)))
}
pub extern "win64" fn send_to(handle: Word, from: *const u8, count: i32, flags: u32, address: *const u8, length: i32) -> i32 {
    done(with(handle, |_, s| {
        let from = bytes(from, count.max(0) as usize);
        if !s.letters || address.is_null() {
            return send_all(s, from, flags);
        }
        let who = read_address(address, length)?;
        if matches!(*s.state.borrow(), State::One(..)) {
            return Err(CONNECTED);
        }
        if who.port() == 0 || who.ip().is_unspecified() {
            return Err(NO_ADDRESS);
        }
        permitted(false)?;
        s.wait(flags, true, || s.post(who, from)).map(|n| n as i32)
    }))
}
/// The next letter: how much of it there was room for, and all its length.
fn letter(s: &Socket, to: &mut [u8], flags: u32) -> Result<(usize, usize, SocketAddr), u32> {
    if matches!(*s.state.borrow(), State::New) {
        return Err(INVALID);
    }
    s.wait(flags, false, || {
        if s.deaf.get() {
            return Some(Err(SHUT));
        }
        s.fetch();
        let mut mail = s.mail.borrow_mut();
        let (who, letter) = mail.front()?;
        let count = letter.len().min(to.len());
        to[..count].copy_from_slice(&letter[..count]);
        let answer = (count, letter.len(), *who);
        if flags & PEEK == 0 {
            mail.pop_front();
            s.done_about(READ);
        }
        Some(Ok(answer))
    })
}
fn receive_all(s: &Socket, to: &mut [u8], flags: u32) -> Result<(i32, Option<SocketAddr>), u32> {
    if flags & !RECEIVE_FLAGS != 0 {
        return Err(NOT_DONE);
    }
    if s.letters {
        let (count, length, who) = letter(s, to, flags)?;
        return if length > count { Err(TOO_LONG) } else { Ok((count as i32, Some(who))) };
    }
    if !matches!(*s.state.borrow(), State::Stream(_)) || s.reached() != Some(true) {
        return Err(NOT_CONNECTED);
    }
    let mut count = 0;
    loop {
        let some = s.wait(flags, false, || s.take(&mut to[count..], flags & PEEK != 0));
        match some {
            Ok(some) => count += some,
            Err(_) if count != 0 => break,
            Err(why) => return Err(why),
        }
        if flags & 8 == 0 || flags & PEEK != 0 || count == to.len() || s.over.get() || !s.waits.get() {
            break;
        }
    }
    Ok((count as i32, None))
}
pub extern "win64" fn receive(handle: Word, to: *mut u8, count: i32, flags: u32) -> i32 {
    done(with(handle, |_, s| receive_all(s, room(to, count.max(0) as usize), flags).map(|r| r.0)))
}
pub extern "win64" fn receive_from(handle: Word, to: *mut u8, count: i32, flags: u32, address: *mut u8, length: *mut i32) -> i32 {
    done(with(handle, |_, s| {
        let (count, who) = receive_all(s, room(to, count.max(0) as usize), flags)?;
        if let Some(who) = who {
            give_address(who, s.six, address, length)?;
        }
        Ok(count)
    }))
}

/// WSABUF: a length and where.
fn pieces(at: *const [Word; 2], count: u32) -> Vec<(Word, u32)> {
    (0..count as usize).map(|n| get(at.wrapping_add(n))).map(|[length, at]| (at, length as u32)).collect()
}
#[allow(clippy::too_many_arguments)]
fn under_way(handle: Word, buffers: *const [Word; 2], count: u32, sent: *mut u32, overlapped: *mut Overlapped, call: Word, sends: bool) -> i32 {
    done(with(handle, |object, s| {
        if call != 0 || s.letters {
            return Err(NOT_DONE);
        }
        if s.reached() != Some(true) {
            return Err(NOT_CONNECTED);
        }
        // SAFETY: the program says that it stays its until this is over.
        unsafe { (*overlapped).status = PENDING };
        s.later.borrow_mut().push_back(Later { overlapped, pieces: pieces(buffers, count), sends, gone: 0 });
        watch(object);
        go_on(object, s);
        // SAFETY: as above.
        let (status, bytes) = unsafe { ((*overlapped).status, (*overlapped).bytes) };
        match status {
            0 => {
                maybe(sent, bytes as u32);
                Ok(0)
            }
            // WSA_IO_PENDING
            PENDING => Err(997),
            why => Err(why as u32),
        }
    }))
}
pub extern "win64" fn send_pieces(handle: Word, buffers: *const [Word; 2], count: u32, sent: *mut u32, flags: u32, overlapped: *mut Overlapped, call: Word) -> i32 {
    if !overlapped.is_null() {
        return under_way(handle, buffers, count, sent, overlapped, call, true);
    }
    let all = gathered(&pieces(buffers, count));
    let answer = send(handle, all.as_ptr(), all.len() as i32, flags);
    if answer >= 0 {
        maybe(sent, answer as u32);
        return 0;
    }
    FAILED
}
pub extern "win64" fn receive_pieces_ex(handle: Word, buffers: *const [Word; 2], count: u32, came: *mut u32, flags: *mut u32, overlapped: *mut Overlapped, call: Word) -> i32 {
    if !overlapped.is_null() {
        return under_way(handle, buffers, count, came, overlapped, call, false);
    }
    done(with(handle, |_, s| {
        let flags = if flags.is_null() { 0 } else { get(flags) };
        let pieces = pieces(buffers, count);
        if s.letters {
            let mut whole = [0; wolfos::net::DATAGRAM];
            let room_for: usize = pieces.iter().map(|p| p.1 as usize).sum();
            let (_, length, _) = letter(s, &mut whole, flags)?;
            let mut left = &whole[..length.min(room_for)];
            for &(at, count) in &pieces {
                let part;
                (part, left) = left.split_at(left.len().min(count as usize));
                room(at as *mut u8, part.len()).copy_from_slice(part);
            }
            maybe(came, length.min(room_for) as u32);
            return if length > room_for { Err(TOO_LONG) } else { Ok(0) };
        }
        if s.reached() != Some(true) {
            return Err(NOT_CONNECTED);
        }
        let count = s.wait(flags, false, || receive_pieces(s, &pieces, flags & PEEK != 0))?;
        maybe(came, count as u32);
        Ok(0)
    }))
}
pub extern "win64" fn overlapped_result(handle: Word, overlapped: *const Overlapped, count: *mut u32, waits: u32, flags: *mut u32) -> u32 {
    let answer = with(handle, |_, _| {
        // SAFETY: the program's, as it was when the operation began.
        let look = || unsafe { ((&raw const (*overlapped).status).read_volatile(), (&raw const (*overlapped).bytes).read_volatile()) };
        let over = || (look().0 != PENDING).then_some(());
        if waits != 0 { thread::wait(thread::FOREVER, over) } else { over() }.ok_or(996u32)?;
        maybe(flags, 0);
        maybe(count, look().1 as u32);
        match look().0 as u32 {
            0 => Ok(1),
            why => Err(why),
        }
    });
    answer.unwrap_or_else(|why| {
        set_error(why);
        0
    })
}

// Waiting for several.

/// fd_set: how many, and which.
struct Set(*mut u32);
impl Set {
    fn read(&self) -> Vec<Word> {
        if self.0.is_null() {
            return Vec::new();
        }
        let first = self.0.wrapping_add(either(2, 1)).cast::<Word>();
        (0..get(self.0).min(4096) as usize).map(|n| get(first.wrapping_add(n))).collect()
    }
    fn write(&self, those: &[Word]) {
        if !self.0.is_null() {
            put(self.0, those.len() as u32);
            let first = self.0.wrapping_add(either(2, 1)).cast::<Word>();
            those.iter().enumerate().for_each(|(n, &s)| put(first.wrapping_add(n), s));
        }
    }
}
pub extern "win64" fn select(_most: i32, read: *mut u32, write: *mut u32, except: *mut u32, patience: *const [i32; 2]) -> i32 {
    let sets = [Set(read), Set(write), Set(except)];
    let asked = sets.each_ref().map(Set::read);
    if asked.iter().all(Vec::is_empty) {
        return fail(INVALID);
    }
    for &handle in asked.iter().flatten() {
        if let Err(why) = with(handle, |_, _| Ok(())) {
            return fail(why);
        }
    }
    let until = if patience.is_null() {
        thread::FOREVER
    } else {
        let [seconds, micros] = get(patience);
        thread::after((seconds.max(0) as u32).saturating_mul(1000).saturating_add(micros.max(0) as u32 / 1000).min(u32::MAX - 1))
    };
    let tests: [fn(&Socket) -> bool; 3] = [Socket::readable, Socket::writable, Socket::failed_to_connect];
    let look = || {
        let ready: [Vec<Word>; 3] = core::array::from_fn(|n| asked[n].iter().copied().filter(|&h| with(h, |_, s| Ok(tests[n](s))).unwrap_or(false)).collect());
        ready.iter().any(|r| !r.is_empty()).then_some(ready)
    };
    let ready = thread::wait(until, look).unwrap_or_default();
    sets.iter().zip(&ready).for_each(|(set, ready)| set.write(ready));
    ready.iter().map(Vec::len).sum::<usize>() as i32
}
pub extern "win64" fn is_in_set(handle: Word, set: *mut u32) -> i32 {
    Set(set).read().contains(&handle).into()
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Asked {
    handle: Word,
    wants: u16,
    is: u16,
}
pub extern "win64" fn poll(all: *mut Asked, count: u32, milliseconds: i32) -> i32 {
    let look = || {
        let mut some = 0;
        for n in 0..count as usize {
            let at = all.wrapping_add(n);
            let mut one = get(at);
            // POLLNVAL
            one.is = with(one.handle, |_, s| {
                let mut is = 0;
                if s.failed_to_connect() {
                    // POLLERR, POLLHUP
                    return Ok(3);
                }
                if s.readable() {
                    // POLLRDNORM; at the end POLLHUP
                    is |= if s.held.borrow().is_empty() && s.over.get() { 2 } else { 0x100 & one.wants };
                }
                if s.writable() {
                    is |= 0x10 & one.wants;
                }
                Ok(is)
            }).unwrap_or(4);
            put(at, one);
            some += i32::from(one.is != 0);
        }
        (some != 0).then_some(some)
    };
    thread::wait(thread::after(milliseconds as u32), look).unwrap_or(0)
}
pub extern "win64" fn new_event() -> Word {
    object::add(Object::new(Kind::Event { manual: true, set: false.into() }), false)
}
pub extern "win64" fn close_event(event: Word) -> u32 {
    object::close(event).into()
}
pub extern "win64" fn select_event(handle: Word, event: Word, wants: u32) -> i32 {
    done(with(handle, |object, s| {
        if wants == 0 {
            *s.told.borrow_mut() = None;
            return Ok(0);
        }
        let event = object::get(event).filter(|o| matches!(o.kind, Kind::Event { .. })).ok_or(INVALID)?;
        s.waits.set(false);
        // What a socket was before it is no news: only its being connected.
        let silent = if s.reached() == Some(true) { CONNECT } else { 0 };
        *s.told.borrow_mut() = Some(Told { event: Rc::downgrade(&event), wants, news: 0, silent });
        watch(object);
        Ok(0)
    }))
}
/// WSANETWORKEVENTS: what, and an error for each of ten kinds.
pub extern "win64" fn what_happened(handle: Word, event: Word, to: *mut [i32; 11]) -> i32 {
    look();
    done(with(handle, |_, s| {
        if let Some(Kind::Event { set, .. }) = object::get(event).as_deref().map(|o| &o.kind) {
            set.set(false);
        }
        let news = s.told.borrow_mut().as_mut().map_or(0, |t| core::mem::take(&mut t.news));
        let mut out = [0; 11];
        out[0] = news as i32;
        if s.failed_to_connect() {
            out[1 + 4] = connect_error(s) as i32;
        } else if news & CLOSE != 0 {
            out[1 + 5] = s.broken.get() as i32;
        }
        put(to, out);
        Ok(0)
    }))
}

// What a socket is like.

const FIONBIO: u32 = 0x8004_667e;
const FIONREAD: u32 = 0x4004_667f;
pub extern "win64" fn control(handle: Word, what: u32, value: *mut u32) -> i32 {
    done(with(handle, |_, s| match what {
        FIONBIO => {
            if get(value) == 0 && s.told.borrow().is_some() {
                return Err(INVALID);
            }
            s.waits.set(get(value) == 0);
            Ok(0)
        }
        FIONREAD => {
            s.fetch();
            let letters: usize = s.mail.borrow().iter().map(|m| m.1.len()).sum();
            put(value, (s.held.borrow().len() + letters) as u32);
            Ok(0)
        }
        _ => Err(NOT_DONE),
    }))
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn control_ex(handle: Word, what: u32, value: *mut u32, _size: u32, to: *mut u32, _room: u32, count: *mut u32, _overlapped: Word, _call: Word) -> i32 {
    match what {
        FIONBIO => control(handle, what, value),
        FIONREAD => {
            maybe(count, 4);
            control(handle, what, to)
        }
        // There are none of Winsock's extensions, and no other controls.
        _ => done(with(handle, |_, _| Err(NOT_DONE))),
    }
}
const SOCKET_LEVEL: i32 = 0xffff;
/// Those that ask how something is to be done that WolfOS does in its own
/// way: kept, and told back. SO_REUSEADDR, SO_KEEPALIVE, SO_LINGER,
/// SO_DONTLINGER, SO_SNDBUF, SO_RCVBUF, SO_EXCLUSIVEADDRUSE; TCP_NODELAY;
/// IPV6_V6ONLY.
const KEPT: [(i32, i32); 9] = [(0xffff, 4), (0xffff, 8), (0xffff, 0x80), (0xffff, !0x80), (0xffff, 0x1001), (0xffff, 0x1002), (0xffff, !4), (6, 1), (41, 27)];
pub extern "win64" fn set_option(handle: Word, level: i32, what: i32, value: *const u8, size: i32) -> i32 {
    done(with(handle, |_, s| {
        let mut word = [0; 8];
        let count = (size.max(0) as usize).min(8);
        word[..count].copy_from_slice(bytes(value, count));
        let value = u64::from_le_bytes(word);
        match (level, what) {
            // SO_SNDTIMEO, SO_RCVTIMEO
            (SOCKET_LEVEL, 0x1005) => s.patience[1].set(value as u32),
            (SOCKET_LEVEL, 0x1006) => s.patience[0].set(value as u32),
            option if KEPT.contains(&option) => {
                let mut options = s.options.borrow_mut();
                options.retain(|o| o.0 != option);
                options.push((option, value));
            }
            _ => return Err(NO_OPTION),
        }
        Ok(0)
    }))
}
pub extern "win64" fn option(handle: Word, level: i32, what: i32, to: *mut u8, size: *mut i32) -> i32 {
    done(with(handle, |_, s| {
        let value: Word = match (level, what) {
            // SO_ERROR: once.
            (SOCKET_LEVEL, 0x1007) => {
                let failed = s.failed_to_connect();
                Word::from(if failed { connect_error(s) } else { s.broken.get() })
            }
            // SO_TYPE, SO_ACCEPTCONN, SO_BROADCAST
            (SOCKET_LEVEL, 0x1008) => 1 + Word::from(s.letters),
            (SOCKET_LEVEL, 2) => matches!(*s.state.borrow(), State::Listening(_)).into(),
            (SOCKET_LEVEL, 0x20) => 0,
            (SOCKET_LEVEL, 0x1005) => s.patience[1].get().into(),
            (SOCKET_LEVEL, 0x1006) => s.patience[0].get().into(),
            // SO_MAX_MSG_SIZE
            (SOCKET_LEVEL, 0x2003) if s.letters => wolfos::net::DATAGRAM as Word,
            option if KEPT.contains(&option) => {
                let usual = if matches!(option, (0xffff, 0x1001 | 0x1002)) { 32 << 10 } else { 0 };
                s.options.borrow().iter().find(|o| o.0 == option).map_or(usual, |o| o.1 as Word)
            }
            _ => return Err(NO_OPTION),
        };
        let count = (get(size).max(0) as usize).min(4);
        if count == 0 {
            return Err(FAULT);
        }
        room(to, count).copy_from_slice(&value.to_le_bytes()[..count]);
        put(size, count as i32);
        Ok(0)
    }))
}
pub extern "win64" fn own_address(handle: Word, to: *mut u8, length: *mut i32) -> i32 {
    done(with(handle, |_, s| {
        let at = match &*s.state.borrow() {
            State::New if !s.bound.get() => return Err(INVALID),
            State::Stream(line) | State::One(line, _) => line.end(4).map_err(wsa)?,
            _ => nowhere(s.six, s.port.get()),
        };
        give_address(at, s.six, to, length).map(|()| 0)
    }))
}
pub extern "win64" fn other_address(handle: Word, to: *mut u8, length: *mut i32) -> i32 {
    done(with(handle, |_, s| {
        let who = match &*s.state.borrow() {
            State::Stream(line) => line.end(3).map_err(|_| NOT_CONNECTED)?,
            State::One(_, who) => *who,
            _ => return Err(NOT_CONNECTED),
        };
        give_address(who, s.six, to, length).map(|()| 0)
    }))
}

// Names.

/// Whether the machine has an address in a network.
pub fn has_network() -> bool {
    wolfos::net::status() & wolfos::net::ONLINE != 0
}
/// Every address of a name, the best first.
fn addresses(name: &str) -> Result<Vec<IpAddr>, u32> {
    if STARTED.get().users == 0 {
        return Err(NOT_STARTED);
    }
    if let Ok(ip) = name.parse() {
        return Ok(alloc::vec![ip]);
    }
    if name.eq_ignore_ascii_case("localhost") {
        return Ok(alloc::vec![Ipv4Addr::LOCALHOST.into()]);
    }
    permitted(false)?;
    // Datagrams to it that are never sent: what is wanted is only where it is.
    let line = Line::name(sys::NET_DATAGRAM, name.trim_end_matches('.'), 9)?;
    let first = thread::wait(thread::FOREVER, || match line.end(3) {
        Err(EAGAIN) => None,
        answer => Some(answer),
    });
    let first = first.ok_or(TRY_AGAIN)?.map_err(|why| if why == 110 { TRY_AGAIN } else { wsa(why) })?;
    let others = (1..16).map_while(|n| line.end(3 | n << 8).ok());
    Ok([first].into_iter().chain(others).map(|who| who.ip()).collect())
}

/// ADDRINFO, the same for both kinds of text but for what the name points to.
#[repr(C)]
struct Info {
    flags: i32,
    family: i32,
    kind: i32,
    protocol: i32,
    length: Word,
    name: Word,
    address: Word,
    next: Word,
}
as_large!(Info: 32, 48);
/// An answer with what it points to, in one piece.
#[repr(C)]
struct Whole {
    info: Info,
    address: [u8; 28],
    name: Vec<u16>,
}
/// The few names of services that programs use instead of numbers.
const SERVICES: [(&str, u16); 14] = [
    ("ftp", 21), ("ssh", 22), ("telnet", 23), ("smtp", 25), ("domain", 53), ("http", 80), ("pop3", 110), ("ntp", 123), ("imap", 143),
    ("https", 443), ("smtps", 465), ("imaps", 993), ("pop3s", 995), ("ircd", 6667),
];
fn service(name: &str) -> Option<u16> {
    name.parse().ok().or_else(|| SERVICES.iter().find(|s| s.0.eq_ignore_ascii_case(name)).map(|s| s.1))
}
/// What `getservbyname` and its like answer with; the library keeps one.
#[repr(C)]
struct Known {
    name: Word,
    aliases: Word,
    // The protocol and the number; 32-bit programs have the number first.
    first: Word,
    second: Word,
    none: Word,
    text: CString,
    protocol: CString,
}
static KNOWN: Global<Option<Box<Known>>> = Global::new(None);
fn known(name: &str, answer: impl FnOnce(&Known) -> [Word; 2], protocol: &str) -> Word {
    let new = |text: &str| CString::new(text).unwrap_or_default();
    let mut one = Box::new(Known { name: 0, aliases: 0, first: 0, second: 0, none: 0, text: new(name), protocol: new(protocol) });
    (one.name, one.aliases) = (one.text.as_ptr() as Word, &raw const one.none as Word);
    [one.first, one.second] = answer(&one);
    let at = &raw const *one as Word;
    *KNOWN.get() = Some(one);
    at
}
fn service_known(found: Option<&(&str, u16)>, protocol: *const u8) -> Word {
    let Some((name, port)) = found else {
        set_error(11004);
        return 0;
    };
    let protocol = maybe_narrow(protocol).unwrap_or_else(|| String::from("tcp"));
    let port = Word::from(port.to_be());
    known(name, |k| either([k.protocol.as_ptr() as Word, port], [port, k.protocol.as_ptr() as Word]), &protocol)
}
pub extern "win64" fn service_by_name(name: *const u8, protocol: *const u8) -> Word {
    let name = maybe_narrow(name).unwrap_or_default();
    service_known(SERVICES.iter().find(|s| s.0.eq_ignore_ascii_case(&name)), protocol)
}
/// The number is as the net has it.
pub extern "win64" fn service_by_port(port: i32, protocol: *const u8) -> Word {
    service_known(SERVICES.iter().find(|s| s.1 == u16::from_be(port as u16)), protocol)
}
const PROTOCOLS: [(&str, i32); 5] = [("ip", 0), ("icmp", 1), ("tcp", 6), ("udp", 17), ("ipv6", 41)];
fn protocol_known(found: Option<&(&str, i32)>) -> Word {
    let Some((name, number)) = found else {
        set_error(11004);
        return 0;
    };
    known(name, |_| [*number as Word, 0], "")
}
pub extern "win64" fn protocol_by_name(name: *const u8) -> Word {
    let name = maybe_narrow(name).unwrap_or_default();
    protocol_known(PROTOCOLS.iter().find(|p| p.0.eq_ignore_ascii_case(&name)))
}
pub extern "win64" fn protocol_by_number(number: i32) -> Word {
    protocol_known(PROTOCOLS.iter().find(|p| p.1 == number))
}
/// `gethostbyaddr`: only this machine is known by its number; nobody asks for
/// the names of others here.
pub extern "win64" fn host_by_address(address: *const [u8; 4], length: i32, family: i32) -> Word {
    if family != V4 || length != 4 || get(address)[0] != 127 {
        set_error(11004);
        return 0;
    }
    host_by_name(c"localhost".as_ptr().cast())
}

fn look_up(node: Option<String>, wanted: Option<String>, hints: *const Info, to: *mut Word, is_wide: bool) -> i32 {
    put(to, 0);
    let hint = |n: usize| if hints.is_null() { 0 } else { get(hints.cast::<i32>().wrapping_add(n)) };
    let (flags, family, kind, protocol) = (hint(0), hint(1), hint(2), hint(3));
    let port = match wanted.as_deref() {
        None | Some("") => 0,
        // AI_NUMERICSERV
        Some(name) => match service(name).filter(|_| flags & 8 == 0 || name.parse::<u16>().is_ok()) {
            Some(port) => port,
            None => return fail_with(NO_SERVICE),
        },
    };
    let found = match node.as_deref().filter(|n| !n.is_empty()) {
        None if wanted.is_none() => return fail_with(NO_HOST),
        // AI_PASSIVE: to be called, else this machine itself.
        None if flags & 1 != 0 => Ok(alloc::vec![Ipv6Addr::UNSPECIFIED.into(), Ipv4Addr::UNSPECIFIED.into()]),
        None => Ok(alloc::vec![Ipv4Addr::LOCALHOST.into()]),
        // AI_NUMERICHOST
        Some(name) if flags & 4 != 0 && name.parse::<IpAddr>().is_err() => Err(NO_HOST),
        Some(name) => addresses(name),
    };
    let found = match found {
        Ok(found) => found,
        Err(why) => return fail_with(why),
    };
    let kinds: &[(i32, i32)] = match (kind, protocol) {
        (0, 0) => &[(1, 6), (2, 17)],
        (0 | 1, 0 | 6) => &[(1, 6)],
        (0 | 2, 0 | 17) => &[(2, 17)],
        _ => return fail_with(NO_TYPE),
    };
    let mut all = Vec::new();
    for ip in found {
        // AI_V4MAPPED asks for more than is offered.
        let own = if ip.is_ipv4() { V4 } else { V6 };
        if family != 0 && family != own {
            continue;
        }
        for &(kind, protocol) in kinds {
            let (address, length) = address_bytes(SocketAddr::new(ip, port), false);
            all.push(Box::new(Whole { info: Info { flags, family: own, kind, protocol, length: length as Word, name: 0, address: 0, next: 0 }, address, name: Vec::new() }));
        }
    }
    let Some(first) = all.first_mut() else { return fail_with(NO_HOST) };
    // AI_CANONNAME
    if flags & 2 != 0
        && let Some(name) = &node
    {
        // Bytes with a zero after them, if that is what is asked for.
        first.name = if is_wide {
            name.encode_utf16().chain([0]).collect()
        } else {
            name.bytes().chain([0, 0]).collect::<Vec<u8>>().chunks_exact(2).map(|two| u16::from_le_bytes([two[0], two[1]])).collect()
        };
        first.info.name = first.name.as_ptr() as Word;
    }
    let mut next = 0;
    for mut one in all.into_iter().rev() {
        (one.info.address, one.info.next) = (one.address.as_ptr() as Word, next);
        next = Box::into_raw(one) as Word;
    }
    put(to, next);
    0
}
/// These answer their error, and set it too.
fn fail_with(why: u32) -> i32 {
    set_error(why);
    why as i32
}
pub extern "win64" fn look_up_a(node: *const u8, service: *const u8, hints: *const u8, to: *mut Word) -> i32 {
    look_up(maybe_narrow(node), maybe_narrow(service), hints.cast(), to, false)
}
pub extern "win64" fn look_up_w(node: *const u16, service: *const u16, hints: *const u8, to: *mut Word) -> i32 {
    look_up(maybe_wide(node), maybe_wide(service), hints.cast(), to, true)
}
pub extern "win64" fn forget(first: Word) {
    let mut next = first as *mut Whole;
    while !next.is_null() {
        // SAFETY: made by `look_up`, which gave the program the first.
        let one = unsafe { Box::from_raw(next) };
        next = one.info.next as *mut Whole;
    }
}
/// Names of numbers are not asked for: the numbers themselves are the answer,
/// unless only a name will do.
fn named(address: *const u8, length: i32, flags: i32) -> Result<(String, String), u32> {
    let at = read_address(address, length)?;
    // NI_NAMEREQD
    if flags & 4 != 0 {
        return Err(NO_HOST);
    }
    let name = SERVICES.iter().find(|s| s.1 == at.port()).filter(|_| flags & 8 == 0).map(|s| s.0.to_string());
    Ok((at.ip().to_string(), name.unwrap_or_else(|| at.port().to_string())))
}
pub extern "win64" fn name_a(address: *const u8, length: i32, host: *mut u8, host_room: u32, port: *mut u8, port_room: u32, flags: i32) -> i32 {
    let texts = match named(address, length, flags) {
        Ok(texts) => texts,
        Err(why) => return fail_with(why),
    };
    for (text, to, room) in [(texts.0, host, host_room), (texts.1, port, port_room)] {
        if !to.is_null() && room != 0 {
            if text.len() >= room as usize {
                return fail_with(122);
            }
            give(to, text.as_bytes());
        }
    }
    0
}
pub extern "win64" fn name_w(address: *const u8, length: i32, host: *mut u16, host_room: u32, port: *mut u16, port_room: u32, flags: i32) -> i32 {
    let texts = match named(address, length, flags) {
        Ok(texts) => texts,
        Err(why) => return fail_with(why),
    };
    for (text, to, room) in [(texts.0, host, host_room), (texts.1, port, port_room)] {
        if !to.is_null() && room != 0 {
            let text: Vec<u16> = text.encode_utf16().collect();
            if text.len() >= room as usize {
                return fail_with(122);
            }
            give(to, &text);
        }
    }
    0
}

/// HOSTENT and what it points to.
#[repr(C)]
struct Host {
    name: Word,
    aliases: Word,
    family: i16,
    length: i16,
    list: Word,
    // Behind it:
    text: CString,
    none: Word,
    list_of: Vec<Word>,
    addresses: Vec<[u8; 4]>,
}
pub extern "win64" fn host_by_name(name: *const u8) -> Word {
    let name = maybe_narrow(name).filter(|n| !n.is_empty()).unwrap_or_else(|| String::from(HOST));
    let found = addresses(&name).and_then(|all| {
        let four: Vec<[u8; 4]> = all.iter().filter_map(|ip| if let IpAddr::V4(ip) = ip { Some(ip.octets()) } else { None }).collect();
        // WSANO_DATA
        if four.is_empty() { Err(11004) } else { Ok(four) }
    });
    match found {
        Ok(four) => {
            let mut host = Box::new(Host {
                name: 0, aliases: 0, family: V4 as i16, length: 4, list: 0, text: CString::new(name).unwrap_or_default(), none: 0, list_of: Vec::new(), addresses: four,
            });
            host.list_of = host.addresses.iter().map(|a| a.as_ptr() as Word).chain([0]).collect();
            (host.name, host.aliases, host.list) = (host.text.as_ptr() as Word, &raw const host.none as Word, host.list_of.as_ptr() as Word);
            let at = &raw const *host as Word;
            STARTED.get().host = Some(host);
            at
        }
        Err(why) => {
            set_error(why);
            0
        }
    }
}
const HOST: &str = "wolfos";
pub extern "win64" fn host_name(to: *mut u8, room: i32) -> i32 {
    if room as usize <= HOST.len() {
        return fail(FAULT);
    }
    give(to, HOST.as_bytes());
    0
}

/// `1.2.3.4`, and the older ways of fewer numbers, hexadecimal and octal.
fn old_number(text: &str) -> Option<[u8; 4]> {
    let part = |t: &str| match t.strip_prefix("0x").or(t.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None if t.len() > 1 && t.starts_with('0') => u32::from_str_radix(&t[1..], 8).ok(),
        None => t.parse().ok(),
    };
    let parts: Vec<u32> = text.split('.').map(part).collect::<Option<_>>()?;
    let (last, first) = parts.split_last()?;
    if first.len() > 3 || first.iter().any(|&p| p > 255) || u64::from(*last) >= 1 << (8 * (4 - first.len())) {
        return None;
    }
    let upper = first.iter().enumerate().fold(0, |sum, (n, p)| sum | p << (24 - 8 * n));
    Some((upper | last).to_be_bytes())
}
pub extern "win64" fn number(text: *const u8) -> u32 {
    let text = narrow(text);
    old_number(text.split(' ').next().unwrap_or("")).map_or(u32::MAX, u32::from_ne_bytes)
}
pub extern "win64" fn number_text(address: u32) -> Word {
    let text = Ipv4Addr::from(address.to_ne_bytes()).to_string();
    let mut started = STARTED.get();
    started.text = [0; 64];
    started.text[..text.len()].copy_from_slice(text.as_bytes());
    started.text.as_ptr() as Word
}
fn parsed(family: i32, text: &str, to: *mut u8) -> i32 {
    let octets: Vec<u8> = match family {
        V4 => match text.parse::<Ipv4Addr>() {
            Ok(ip) => ip.octets().to_vec(),
            Err(_) => return 0,
        },
        V6 => match text.parse::<Ipv6Addr>() {
            Ok(ip) => ip.octets().to_vec(),
            Err(_) => return 0,
        },
        _ => return fail(NO_FAMILY),
    };
    room(to, octets.len()).copy_from_slice(&octets);
    1
}
pub extern "win64" fn from_text_a(family: i32, text: *const u8, to: *mut u8) -> i32 {
    parsed(family, &narrow(text), to)
}
pub extern "win64" fn from_text_w(family: i32, text: *const u16, to: *mut u8) -> i32 {
    parsed(family, &wide(text), to)
}
fn shown(family: i32, from: *const u8) -> Result<String, u32> {
    match family {
        V4 => Ok(Ipv4Addr::from(get(from.cast::<[u8; 4]>())).to_string()),
        V6 => Ok(Ipv6Addr::from(get(from.cast::<[u8; 16]>())).to_string()),
        _ => Err(NO_FAMILY),
    }
}
pub extern "win64" fn to_text_a(family: i32, from: *const u8, to: *mut u8, room: Word) -> *mut u8 {
    match shown(family, from) {
        Ok(text) if (text.len() as Word) < room => {
            give(to, text.as_bytes());
            to
        }
        other => {
            set_error(other.err().unwrap_or(INVALID));
            null_mut()
        }
    }
}
pub extern "win64" fn to_text_w(family: i32, from: *const u8, to: *mut u16, room: Word) -> *mut u16 {
    match shown(family, from) {
        Ok(text) if (text.len() as Word) < room => {
            give(to, &text.encode_utf16().collect::<Vec<u16>>());
            to
        }
        other => {
            set_error(other.err().unwrap_or(INVALID));
            null_mut()
        }
    }
}
pub extern "win64" fn swap_short(value: u16) -> u16 {
    value.swap_bytes()
}
pub extern "win64" fn swap_long(value: u32) -> u32 {
    value.swap_bytes()
}
/// `WSADuplicateSocket`: WSAEOPNOTSUPP, a socket stays with its program.
pub extern "win64" fn not_shared(_socket: Word, _process: u32, _to: Word) -> i32 {
    set_error(10045);
    -1
}
