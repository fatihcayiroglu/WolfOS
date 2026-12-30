//! `net.exe`: what Windows programs that use the network rely on (ADR-0519).
//! `net HOST TCP UDP` talks to servers of the smoke and is then called;
//! `net NAME NOBODY` looks names up. It says every check and ends with how
//! many failed.
#![no_std]
#![no_main]

use core::ffi::c_void;
use core::fmt::Write;
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::SeqCst};

type Socket = usize;
const NONE: Socket = usize::MAX;

#[repr(C)]
#[derive(Default)]
struct Overlapped {
    status: usize,
    bytes: usize,
    offset: u64,
    event: usize,
}
#[repr(C)]
struct Buffer {
    length: u32,
    at: *mut u8,
}
#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq)]
struct Address {
    family: u16,
    port: [u8; 2],
    ip: [u8; 4],
    zero: [u8; 8],
}
#[repr(C)]
#[derive(Default)]
struct Info {
    flags: i32,
    family: i32,
    kind: i32,
    protocol: i32,
    length: usize,
    name: usize,
    address: usize,
    next: usize,
}
#[repr(C)]
struct Host {
    name: *const u8,
    aliases: *const *const u8,
    family: i16,
    length: i16,
    list: *const *const [u8; 4],
}
#[repr(C)]
struct Set {
    count: u32,
    those: [Socket; 64],
}
impl Set {
    fn of(one: Socket) -> Self {
        let mut those = [0; 64];
        those[0] = one;
        Self { count: 1, those }
    }
}
#[repr(C)]
struct Asked {
    socket: Socket,
    wants: u16,
    is: u16,
}

#[cfg_attr(target_arch = "x86", link(name = "kernel32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "kernel32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn ExitProcess(status: u32) -> !;
    fn GetCommandLineA() -> *const u8;
    fn GetStdHandle(which: u32) -> *mut c_void;
    fn WriteFile(file: *mut c_void, from: *const u8, count: u32, written: *mut u32, overlapped: *mut Overlapped) -> i32;
}
#[cfg_attr(target_arch = "x86", link(name = "ws2_32", kind = "raw-dylib", import_name_type = "undecorated"))]
#[cfg_attr(not(target_arch = "x86"), link(name = "ws2_32", kind = "raw-dylib"))]
unsafe extern "system" {
    fn WSAStartup(version: u16, to: *mut u8) -> i32;
    fn WSACleanup() -> i32;
    fn WSAGetLastError() -> i32;
    fn WSASocketW(family: i32, kind: i32, protocol: i32, info: usize, group: u32, flags: u32) -> Socket;
    fn WSASend(s: Socket, buffers: *const Buffer, count: u32, sent: *mut u32, flags: u32, overlapped: *mut Overlapped, call: usize) -> i32;
    fn WSARecv(s: Socket, buffers: *const Buffer, count: u32, came: *mut u32, flags: *mut u32, overlapped: *mut Overlapped, call: usize) -> i32;
    fn WSAGetOverlappedResult(s: Socket, overlapped: *mut Overlapped, count: *mut u32, waits: i32, flags: *mut u32) -> i32;
    fn WSACreateEvent() -> usize;
    fn WSACloseEvent(event: usize) -> i32;
    fn WSAEventSelect(s: Socket, event: usize, wants: i32) -> i32;
    fn WSAEnumNetworkEvents(s: Socket, event: usize, to: *mut [i32; 11]) -> i32;
    fn WSAWaitForMultipleEvents(count: u32, events: *const usize, all: i32, patience: u32, alertable: i32) -> u32;
    fn WSAPoll(all: *mut Asked, count: u32, patience: i32) -> i32;
    fn accept(s: Socket, address: *mut Address, length: *mut i32) -> Socket;
    fn bind(s: Socket, address: *const Address, length: i32) -> i32;
    fn closesocket(s: Socket) -> i32;
    fn connect(s: Socket, address: *const Address, length: i32) -> i32;
    fn freeaddrinfo(first: *mut Info);
    fn getaddrinfo(node: *const u8, service: *const u8, hints: *const Info, to: *mut *mut Info) -> i32;
    fn gethostbyname(name: *const u8) -> *const Host;
    fn getnameinfo(address: *const Address, length: i32, host: *mut u8, room: u32, port: *mut u8, port_room: u32, flags: i32) -> i32;
    fn getpeername(s: Socket, address: *mut Address, length: *mut i32) -> i32;
    fn getsockname(s: Socket, address: *mut Address, length: *mut i32) -> i32;
    fn getsockopt(s: Socket, level: i32, what: i32, to: *mut i32, size: *mut i32) -> i32;
    fn htons(value: u16) -> u16;
    fn inet_addr(text: *const u8) -> u32;
    fn inet_ntop(family: i32, from: *const u8, to: *mut u8, room: usize) -> *const u8;
    fn inet_pton(family: i32, text: *const u8, to: *mut u8) -> i32;
    fn ioctlsocket(s: Socket, what: u32, value: *mut u32) -> i32;
    fn listen(s: Socket, most: i32) -> i32;
    fn recv(s: Socket, to: *mut u8, count: i32, flags: i32) -> i32;
    fn recvfrom(s: Socket, to: *mut u8, count: i32, flags: i32, address: *mut Address, length: *mut i32) -> i32;
    fn select(most: i32, read: *mut Set, write: *mut Set, except: *mut Set, patience: *const [i32; 2]) -> i32;
    fn send(s: Socket, from: *const u8, count: i32, flags: i32) -> i32;
    fn sendto(s: Socket, from: *const u8, count: i32, flags: i32, address: *const Address, length: i32) -> i32;
    fn setsockopt(s: Socket, level: i32, what: i32, from: *const u32, size: i32) -> i32;
    fn shutdown(s: Socket, how: i32) -> i32;
    fn socket(family: i32, kind: i32, protocol: i32) -> Socket;
}
#[link(name = "vcruntime140", kind = "raw-dylib")]
unsafe extern "C" {
    #[allow(dead_code, reason = "the core library calls it")]
    fn memcmp(one: *const c_void, other: *const c_void, count: usize) -> i32;
    fn memcpy(to: *mut c_void, from: *const c_void, count: usize) -> *mut c_void;
    #[allow(dead_code, reason = "the core library calls it")]
    fn memset(to: *mut c_void, value: i32, count: usize) -> *mut c_void;
}

/// `core` names it in functions a panic would unwind; here a panic ends all.
#[unsafe(no_mangle)]
extern "system" fn __CxxFrameHandler3() -> ! {
    // SAFETY: ends the process.
    unsafe { ExitProcess(102) }
}
#[unsafe(no_mangle)]
static _fltused: i32 = 0;
#[panic_handler]
fn panicked(info: &core::panic::PanicInfo) -> ! {
    let _ = writeln!(Out, "net: {info}");
    // SAFETY: ends the process.
    unsafe { ExitProcess(101) }
}
struct Out;
impl Write for Out {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        let mut written = 0;
        // SAFETY: the bytes of the text, to standard output.
        unsafe { WriteFile(GetStdHandle(-11i32 as u32), text.as_ptr(), text.len() as u32, &mut written, null_mut()) };
        Ok(())
    }
}
static FAILED: AtomicU32 = AtomicU32::new(0);
fn check(what: &str, fine: bool) {
    if !fine {
        FAILED.fetch_add(1, SeqCst);
        // SAFETY: asks for this thread's last error.
        let error = unsafe { WSAGetLastError() };
        let _ = writeln!(Out, "net: WRONG: {what} (error {error})");
    }
}
fn say(what: &str) {
    let _ = writeln!(Out, "net: {what}");
}

const V4: i32 = 2;
const STREAM: i32 = 1;
const LETTERS: i32 = 2;
const SIZE: i32 = size_of::<Address>() as i32;
fn place(ip: [u8; 4], port: u16) -> Address {
    Address { family: V4 as u16, port: port.to_be_bytes(), ip, zero: [0; 8] }
}
/// Everything until the other side has no more.
unsafe fn rest(s: Socket, to: &mut [u8]) -> usize {
    let mut sum = 0;
    loop {
        // SAFETY: into what is left.
        let count = unsafe { recv(s, to.as_mut_ptr().add(sum), (to.len() - sum) as i32, 0) };
        if count <= 0 {
            return if count == 0 { sum } else { usize::MAX };
        }
        sum += count as usize;
    }
}
fn error_is(answer: i32, error: i32) -> bool {
    // SAFETY: asks for this thread's last error.
    answer == -1 && unsafe { WSAGetLastError() } == error
}

unsafe fn beginning() {
    unsafe {
        check("a socket before the beginning", socket(V4, STREAM, 0) == NONE && WSAGetLastError() == 10093);
        let mut about = [0u8; 408];
        check("startup", WSAStartup(0x0202, about.as_mut_ptr()) == 0 && about[..4] == [2, 2, 2, 2]);
        check("kinds", socket(V4, 3, 0) == NONE && WSAGetLastError() == 10044 && socket(V4, STREAM, 17) == NONE && WSAGetLastError() == 10043);
        check("families", socket(99, STREAM, 0) == NONE && WSAGetLastError() == 10047);
        check("no socket", error_is(closesocket(4), 10038));
        let mut ip = [0u8; 16];
        check("htons", htons(0x1234) == 0x3412);
        check("inet_addr", inet_addr(c"10.0.2.2".as_ptr().cast()) == u32::from_ne_bytes([10, 0, 2, 2]) && inet_addr(c"10.0.2.256".as_ptr().cast()) == u32::MAX);
        check("inet_pton", inet_pton(23, c"2001:db8::7".as_ptr().cast(), ip.as_mut_ptr()) == 1 && ip == [0x20, 1, 0xd, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 7]);
        let mut text = [0u8; 46];
        check("inet_ntop", !inet_ntop(23, ip.as_ptr(), text.as_mut_ptr(), 46).is_null() && text.starts_with(b"2001:db8::7\0"));
        check("no number", inet_pton(V4, c"10.0.2".as_ptr().cast(), ip.as_mut_ptr()) == 0);
    }
}

unsafe fn streams(at: Address, all: &mut [u8]) {
    unsafe {
        let s = socket(V4, STREAM, 6);
        check("not connected", error_is(send(s, b"x".as_ptr(), 1, 0), 10057));
        let one = 1;
        check("options", setsockopt(s, 6, 1, &one, 4) == 0 && error_is(setsockopt(s, 6, 99, &one, 4), 10042));
        check("connect", connect(s, &at, SIZE) == 0);
        let (mut who, mut own, mut length) = (Address::default(), Address::default(), SIZE);
        check("getpeername", getpeername(s, &mut who, &mut length) == 0 && who == at && length == SIZE);
        check("getsockname", getsockname(s, &mut own, &mut length) == 0 && own.ip == [10, 0, 2, 15] && own.port != [0; 2]);
        // More than any buffer on the way; its answer comes when all was sent.
        for (n, byte) in all.iter_mut().enumerate() {
            *byte = (n % 251) as u8;
        }
        check("send", send(s, all.as_ptr(), all.len() as i32, 0) == all.len() as i32);
        check("shutdown", shutdown(s, 1) == 0 && error_is(send(s, b"x".as_ptr(), 1, 0), 10058));
        let mut two = [0u8; 2];
        check("peek", recv(s, two.as_mut_ptr(), 2, 2) == 2 && two == [((all.len() - 1) % 251) as u8, ((all.len() - 2) % 251) as u8]);
        let mut waiting = 0;
        check("ioctlsocket", ioctlsocket(s, 0x4004_667f, &mut waiting) == 0 && waiting >= 2);
        let length = all.len();
        let count = rest(s, all);
        check("the answer after the end", count == length && all.iter().rev().enumerate().all(|(n, &b)| b == (n % 251) as u8));
        check("closesocket", closesocket(s) == 0 && error_is(closesocket(s), 10038));
    }
}

unsafe fn without_waiting(at: Address, nobody: Address) {
    unsafe {
        let (now, five) = ([0, 0], [5, 0]);
        let mut yes = 1;
        let mut piece = [0u8; 64];
        let s = socket(V4, STREAM, 0);
        ioctlsocket(s, 0x8004_667e, &mut yes);
        check("connect without waiting", error_is(connect(s, &at, SIZE), 10035));
        let mut write = Set::of(s);
        check("select for writing", select(0, null_mut(), &mut write, null_mut(), &five) == 1 && write.count == 1 && write.those[0] == s);
        check("nothing yet", error_is(recv(s, piece.as_mut_ptr(), 64, 0), 10035));
        let mut read = Set::of(s);
        check("select says so", select(0, &mut read, null_mut(), null_mut(), &now) == 0 && read.count == 0);
        check("send", send(s, b"abc".as_ptr(), 3, 0) == 3 && shutdown(s, 1) == 0);
        let mut read = Set::of(s);
        check("select for reading", select(0, &mut read, null_mut(), null_mut(), &five) == 1 && recv(s, piece.as_mut_ptr(), 64, 0) == 3 && piece.starts_with(b"cba"));
        let mut asked = Asked { socket: s, wants: 0x100, is: 0 };
        check("poll", WSAPoll(&mut asked, 1, 5000) == 1 && asked.is & 2 != 0 && recv(s, piece.as_mut_ptr(), 64, 0) == 0);
        closesocket(s);
        // Nobody is there.
        let s = socket(V4, STREAM, 0);
        check("refused", error_is(connect(s, &nobody, SIZE), 10061));
        closesocket(s);
        let s = socket(V4, STREAM, 0);
        ioctlsocket(s, 0x8004_667e, &mut yes);
        let mut except = Set::of(s);
        connect(s, &nobody, SIZE);
        let (mut why, mut size) = (0, 4);
        check("refused later", select(0, null_mut(), null_mut(), &mut except, &five) == 1 && getsockopt(s, 0xffff, 0x1007, &mut why, &mut size) == 0 && why == 10061);
        closesocket(s);
        // Patience.
        let s = socket(V4, STREAM, 0);
        let patience = 300;
        check("SO_RCVTIMEO", setsockopt(s, 0xffff, 0x1006, &patience, 4) == 0 && connect(s, &at, SIZE) == 0 && error_is(recv(s, piece.as_mut_ptr(), 64, 0), 10060));
        closesocket(s);
    }
}

unsafe fn events(at: Address) {
    unsafe {
        let (s, event) = (socket(V4, STREAM, 0), WSACreateEvent());
        let mut piece = [0u8; 64];
        check("WSAEventSelect", WSAEventSelect(s, event, 1 | 2 | 16 | 32) == 0 && error_is(connect(s, &at, SIZE), 10035));
        let (mut seen, mut told) = (0, [0; 11]);
        let mut got = 0;
        while seen & 32 == 0 {
            if WSAWaitForMultipleEvents(1, &event, 0, 5000, 0) != 0 {
                break;
            }
            check("WSAEnumNetworkEvents", WSAEnumNetworkEvents(s, event, &mut told) == 0 && told[5] == 0);
            if told[0] & 16 != 0 {
                check("send", send(s, b"events".as_ptr(), 6, 0) == 6 && shutdown(s, 1) == 0);
            }
            if told[0] & 1 != 0 {
                got += recv(s, piece.as_mut_ptr(), 64, 0);
            }
            seen |= told[0];
        }
        check("connect, write, read and close", seen == 1 | 2 | 16 | 32 && got == 6 && piece.starts_with(b"stneve"));
        closesocket(s);
        WSACloseEvent(event);
        // Overlapped: it says that it is under way, and ends by its event.
        let s = WSASocketW(V4, STREAM, 6, 0, 0, 1);
        check("connect", connect(s, &at, SIZE) == 0);
        let mut later = Overlapped { event: WSACreateEvent(), ..Default::default() };
        let (first, second) = piece.split_at_mut(4);
        let buffers = [Buffer { length: 4, at: first.as_mut_ptr() }, Buffer { length: 32, at: second.as_mut_ptr() }];
        let mut flags = 0;
        check("WSARecv under way", error_is(WSARecv(s, buffers.as_ptr(), 2, null_mut(), &mut flags, &mut later, 0), 997));
        let words = [Buffer { length: 5, at: b"over ".as_ptr().cast_mut() }, Buffer { length: 6, at: b"lapped".as_ptr().cast_mut() }];
        let mut sent = 0;
        check("WSASend", WSASend(s, words.as_ptr(), 2, &mut sent, 0, null_mut(), 0) == 0 && sent == 11 && shutdown(s, 1) == 0);
        let mut count = 0;
        check("its event", WSAWaitForMultipleEvents(1, &later.event, 0, 5000, 0) == 0);
        check("its result", WSAGetOverlappedResult(s, &mut later, &mut count, 1, &mut flags) != 0 && count == 11 && piece.starts_with(b"deppal revo"));
        WSACloseEvent(later.event);
        closesocket(s);
    }
}

unsafe fn letters(at: Address) {
    unsafe {
        let s = socket(V4, LETTERS, 17);
        let (mut who, mut length) = (Address::default(), SIZE);
        let mut piece = [0u8; 64];
        check("sendto", sendto(s, b"a letter".as_ptr(), 8, 0, &at, SIZE) == 8);
        check("recvfrom", recvfrom(s, piece.as_mut_ptr(), 64, 0, &mut who, &mut length) == 8 && piece.starts_with(b"rettel a") && who == at);
        check("connect", connect(s, &at, SIZE) == 0 && send(s, b"longer".as_ptr(), 6, 0) == 6);
        check("too long for its room", error_is(recv(s, piece.as_mut_ptr(), 3, 0), 10040) && piece.starts_with(b"reg"));
        closesocket(s);
    }
}

unsafe fn called() {
    unsafe {
        let (mut who, mut length) = (Address::default(), SIZE);
        let mut piece = [0u8; 64];
        let s = socket(V4, STREAM, 0);
        check("listen without bind", error_is(listen(s, 5), 10022));
        check("bind", bind(s, &place([0; 4], 8080), SIZE) == 0 && listen(s, 5) == 0);
        say("listens");
        for _ in 0..2 {
            let caller = accept(s, &mut who, &mut length);
            check("accept", caller != NONE && who.family == 2 && who.port != [0; 2]);
            let count = rest(caller, &mut piece);
            check("the caller", count < 64 && send(caller, piece.as_ptr(), count as i32, 0) == count as i32);
            closesocket(caller);
        }
        let other = socket(V4, STREAM, 0);
        check("a port that is taken", bind(other, &place([0; 4], 8080), SIZE) == 0 && error_is(listen(other, 5), 10048));
        closesocket(other);
        closesocket(s);
        let s = socket(V4, LETTERS, 0);
        check("bind for letters", bind(s, &place([0; 4], 9), SIZE) == 0);
        say("reads letters");
        let count = recvfrom(s, piece.as_mut_ptr(), 64, 0, &mut who, &mut length);
        check("a letter", count > 0 && sendto(s, piece.as_ptr(), count, 0, &who, length) == count);
        closesocket(s);
    }
}

unsafe fn names(name: *const u8, nobody: *const u8) {
    unsafe {
        let mut first = null_mut();
        let hints = Info { flags: 2, family: V4, kind: STREAM, ..Default::default() };
        let found = getaddrinfo(name, c"https".as_ptr().cast(), &hints, &mut first) == 0 && !first.is_null();
        check("getaddrinfo", found);
        if found {
            let at = *((*first).address as *const Address);
            check("its address", at.family == 2 && at.port == 443u16.to_be_bytes() && at.ip != [0; 4] && (*first).name != 0);
            let (mut host, mut port) = ([0u8; 64], [0u8; 16]);
            // NI_NUMERICHOST | NI_NUMERICSERV
            check("getnameinfo", getnameinfo(&at, SIZE, host.as_mut_ptr(), 64, port.as_mut_ptr(), 16, 2 | 8) == 0 && port.starts_with(b"443\0"));
            let old = gethostbyname(name);
            check("gethostbyname", !old.is_null() && (*old).length == 4 && **(*old).list == at.ip && (*old).family == 2);
            let host = core::str::from_utf8(&host[..host.iter().position(|&b| b == 0).unwrap_or(0)]).unwrap_or("?");
            let _ = writeln!(Out, "net: name is {host}");
            freeaddrinfo(first);
        }
        check("nobody", getaddrinfo(nobody, null(), &hints, &mut first) == 11001 && first.is_null() && gethostbyname(nobody).is_null());
    }
}

fn number(text: &[u8]) -> u16 {
    text.iter().take_while(|b| b.is_ascii_digit()).fold(0u16, |sum, b| sum.wrapping_mul(10).wrapping_add(u16::from(b - b'0')))
}

#[unsafe(no_mangle)]
pub extern "system" fn mainCRTStartup() -> u32 {
    static mut LINE: [u8; 256] = [0; 256];
    static mut MUCH: [u8; 70_000] = [0; 70_000];
    // SAFETY: as Windows' documentation has every one of these; one thread.
    unsafe {
        let line = &mut *(&raw mut LINE);
        let from = GetCommandLineA();
        let count = (0..255).take_while(|&n| *from.add(n) != 0).count();
        memcpy(line.as_mut_ptr().cast(), from.cast(), count);
        let mut words = [0; 4];
        let mut many = 0;
        for n in 1..count {
            if line[n - 1] == b' ' && line[n] != b' ' && many < 4 {
                words[many] = n;
                many += 1;
            }
        }
        line.iter_mut().filter(|b| **b == b' ').for_each(|b| *b = 0);
        beginning();
        if many == 2 {
            names(line.as_ptr().add(words[0]), line.as_ptr().add(words[1]));
        } else {
            let ip = inet_addr(line.as_ptr().add(words[0])).to_ne_bytes();
            let [tcp, udp, nobody] = [1, 2, 3].map(|n| place(ip, number(&line[words[n]..])));
            streams(tcp, &mut *(&raw mut MUCH));
            say("streams");
            without_waiting(tcp, nobody);
            say("without waiting");
            events(tcp);
            say("events");
            letters(udp);
            say("letters");
            called();
        }
        check("cleanup", WSACleanup() == 0 && WSACleanup() == -1 && WSAGetLastError() == 10093);
        let failed = FAILED.load(SeqCst);
        let _ = writeln!(Out, "net: failed={failed}");
        ExitProcess(failed)
    }
}
