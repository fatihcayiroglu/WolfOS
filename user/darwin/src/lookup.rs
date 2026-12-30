//! Machines by their names: `getaddrinfo` and those around it. The question goes to
//! 127.0.0.1, where `mac` answers it as WolfOS does for every program.

use alloc::{
    ffi::CString,
    format,
    string::{String, ToString},
    vec::Vec,
};
use core::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    ptr::{null, null_mut},
};

use crate::{
    memory,
    raw::{self, get, put, text},
    sys::{fail, sys},
};
use wolfos_macho::net::{self, Answer, Kind, V4, V6};

const AGAIN: i32 = 2;
const BAD_FLAGS: i32 = 3;
const FAILED: i32 = 4;
const FAMILY: i32 = 5;
const MEMORY: i32 = 6;
const NO_NAME: i32 = 8;
const SERVICE: i32 = 9;
const KIND: i32 = 10;
const SYSTEM: i32 = 11;
const TOO_LONG: i32 = 14;

pub extern "C" fn gai_strerror(why: i32) -> *const u8 {
    let text = match why {
        0 => c"Unknown error",
        1 => c"Address family for hostname not supported",
        AGAIN => c"Temporary failure in name resolution",
        BAD_FLAGS => c"Invalid value for ai_flags",
        FAILED => c"Non-recoverable failure in name resolution",
        FAMILY => c"ai_family not supported",
        MEMORY => c"Memory allocation failure",
        7 => c"No address associated with hostname",
        NO_NAME => c"nodename nor servname provided, or not known",
        SERVICE => c"servname not supported for ai_socktype",
        KIND => c"ai_socktype not supported",
        SYSTEM => c"System error",
        TOO_LONG => c"argument buffer overflow",
        _ => c"Unknown error",
    };
    text.as_ptr().cast()
}

/// Ask for one kind of a name's addresses.
fn ask(name: &str, kind: Kind) -> Result<(Vec<IpAddr>, String), i32> {
    let mut id = 0u16;
    crate::string::arc4random_buf((&raw mut id).cast(), 2);
    let question = net::question(id, name, kind).ok_or(NO_NAME)?;
    let file = sys!(41, 2, 2, 0).map_err(told)?;
    let done = || {
        let server = [2u8, 0, 0, 53, 127, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        sys!(42, file, server.as_ptr(), server.len()).map_err(told)?;
        for _ in 0..3 {
            sys!(44, file, question.as_ptr(), question.len(), 0x4000, 0, 0).map_err(told)?;
            let mut poll = [file as u32, 1];
            // What is not the answer does not begin the time anew more than once.
            for _ in 0..2 {
                if sys!(7, poll.as_mut_ptr(), 1, 5000).map_err(told)? == 0 {
                    break;
                }
                let mut letter = [0u8; 1500];
                let count = sys!(45, file, letter.as_mut_ptr(), letter.len(), 0, 0, 0).map_err(told)?;
                match net::answer(&question, &letter[..count as usize]) {
                    Some(Answer::Found(all, name)) => return Ok((all, name)),
                    Some(Answer::Nobody) => return Err(NO_NAME),
                    Some(Answer::Failed) => return Err(AGAIN),
                    None => {}
                }
            }
        }
        Err(AGAIN)
    };
    let found = done();
    let _ = sys!(3, file);
    found
}
fn told(errno: i32) -> i32 {
    fail(errno);
    SYSTEM
}

/// All addresses of a name of one family, or of both with 0.
fn addresses(name: &str, family: u8) -> Result<(Vec<IpAddr>, String), i32> {
    if name.eq_ignore_ascii_case("localhost") {
        let all = [IpAddr::from(Ipv6Addr::LOCALHOST), Ipv4Addr::LOCALHOST.into()];
        return Ok((all.into_iter().filter(|ip| family == 0 || (family == V6) == ip.is_ipv6()).collect(), name.into()));
    }
    let (mut all, mut real, mut why) = (Vec::new(), String::from(name), None);
    for (kind, of) in [(Kind::V6, V6), (Kind::V4, V4)] {
        if family != 0 && family != of {
            continue;
        }
        match ask(name, kind) {
            Ok((found, name)) => {
                if !found.is_empty() {
                    real = name;
                }
                all.extend(found);
            }
            Err(NO_NAME) => return Err(NO_NAME),
            Err(error) => why = Some(error),
        }
    }
    match (all.is_empty(), why) {
        (false, _) => Ok((all, real)),
        (_, Some(error)) => Err(error),
        _ => Err(NO_NAME),
    }
}
/// Whether this machine has an address of its own to reach that one from; no
/// letter is sent to find out.
fn is_reached(to: &IpAddr) -> bool {
    let own = net::address(SocketAddr::new(*to, 9));
    let Some(linux) = net::address_to_linux(&own) else { return false };
    let Ok(file) = sys!(41, if to.is_ipv6() { 10 } else { 2 }, 2, 0) else { return false };
    let is = sys!(42, file, linux.as_ptr(), linux.len()).is_ok();
    let _ = sys!(3, file);
    is
}

/// `struct addrinfo`, with the address and the name right behind it.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Found {
    flags: i32,
    family: i32,
    kind: i32,
    protocol: i32,
    length: u32,
    name: *mut u8,
    address: *mut u8,
    next: *mut Found,
}
const PASSIVE: i32 = 1;
const REAL_NAME: i32 = 2;
const ONLY_NUMBERS: i32 = 4;
const ONLY_PORTS: i32 = 0x1000;
/// Those for addresses of the new kind that are really of the old one, and for
/// what this machine can reach, which is done always.
const KNOWN: i32 = PASSIVE | REAL_NAME | ONLY_NUMBERS | ONLY_PORTS | 0x100 | 0x200 | 0x400 | 0x800;

fn string(at: *const u8) -> Option<String> {
    (!at.is_null()).then(|| String::from_utf8_lossy(text(at)).into())
}
pub extern "C" fn getaddrinfo(name: *const u8, service: *const u8, hints: *const Found, to: *mut *mut Found) -> i32 {
    find(string(name), string(service), (!hints.is_null()).then(|| get(hints)), to).err().unwrap_or(0)
}
fn find(name: Option<String>, service: Option<String>, hints: Option<Found>, to: *mut *mut Found) -> Result<(), i32> {
    let (flags, family, kind, protocol) = hints.map_or((0, 0, 0, 0), |h| (h.flags, h.family, h.kind, h.protocol));
    if flags & !KNOWN != 0 {
        return Err(BAD_FLAGS);
    }
    let family = match family {
        0 => 0,
        2 => V4,
        30 => V6,
        _ => return Err(FAMILY),
    };
    // A stream by TCP, letters by UDP, and with nothing said both.
    let kinds: Vec<(i32, i32)> = [(1, 6), (2, 17), (3, protocol)]
        .into_iter()
        .filter(|&(k, p)| (kind == 0 && k != 3 || kind == k) && (protocol == 0 || protocol == p))
        .collect();
    if kinds.is_empty() {
        return Err(KIND);
    }
    let port = match &service {
        None => 0,
        Some(text) => match text.parse::<u16>() {
            Ok(port) => port,
            Err(_) if flags & ONLY_PORTS != 0 => return Err(NO_NAME),
            Err(_) => net::service(text).ok_or(SERVICE)?,
        },
    };
    let is_wanted = |ip: &IpAddr| family == 0 || (family == V6) == ip.is_ipv6();
    let (all, real) = match &name {
        None if service.is_none() => return Err(NO_NAME),
        None => {
            let all = if flags & PASSIVE != 0 { [IpAddr::from(Ipv6Addr::UNSPECIFIED), Ipv4Addr::UNSPECIFIED.into()] } else { [Ipv6Addr::LOCALHOST.into(), Ipv4Addr::LOCALHOST.into()] };
            (all.into_iter().filter(is_wanted).collect(), String::new())
        }
        Some(name) => match name.parse::<IpAddr>() {
            Ok(ip) if is_wanted(&ip) => (Vec::from([ip]), name.clone()),
            Ok(_) => return Err(NO_NAME),
            Err(_) if flags & ONLY_NUMBERS != 0 => return Err(NO_NAME),
            Err(_) => {
                let (mut all, real) = addresses(name, family)?;
                // First what can be reached from here.
                if all.iter().any(IpAddr::is_ipv6) && all.iter().any(IpAddr::is_ipv4) {
                    let reached: Vec<_> = all.iter().map(is_reached).collect();
                    let mut order: Vec<usize> = (0..all.len()).collect();
                    order.sort_by_key(|&n| !reached[n]);
                    all = order.into_iter().map(|n| all[n]).collect();
                }
                (all, real)
            }
        },
    };
    let mut last = to;
    put(to, null_mut());
    for ip in all {
        for &(kind, protocol) in &kinds {
            let address = net::address(SocketAddr::new(ip, port));
            let size = size_of::<Found>();
            let first = get(to).is_null() && flags & REAL_NAME != 0 && name.is_some();
            let at = memory::calloc(1, size + 32 + if first { real.len() + 1 } else { 0 });
            if at.is_null() {
                freeaddrinfo(get(to));
                put(to, null_mut());
                return Err(MEMORY);
            }
            let (place, own_name) = (at.wrapping_add(size), at.wrapping_add(size + 32));
            raw::room(place, address.len()).copy_from_slice(&address);
            if first {
                raw::give(own_name, real.len() + 1, real.as_bytes());
            }
            put(at.cast(), Found {
                flags: 0,
                family: address[1].into(),
                kind,
                protocol,
                length: address.len() as u32,
                name: if first { own_name } else { null_mut() },
                address: place,
                next: null_mut(),
            });
            put(last, at.cast());
            last = at.wrapping_add(core::mem::offset_of!(Found, next)).cast();
        }
    }
    Ok(())
}
pub extern "C" fn freeaddrinfo(mut at: *mut Found) {
    while !at.is_null() {
        let next = get(at).next;
        memory::free(at.cast());
        at = next;
    }
}

/// Only as numbers: no one is asked whose an address is.
pub extern "C" fn getnameinfo(at: *const u8, length: u32, host: *mut u8, host_size: u32, service: *mut u8, service_size: u32, flags: i32) -> i32 {
    const MUST_HAVE_NAME: i32 = 4;
    let Some(of) = net::machine(raw::bytes(at, length as usize)) else { return FAMILY };
    if flags & MUST_HAVE_NAME != 0 && !host.is_null() {
        return NO_NAME;
    }
    for (to, size, text) in [(host, host_size, of.ip().to_string()), (service, service_size, of.port().to_string())] {
        if !to.is_null() && size != 0 && !raw::give(to, size as usize, text.as_bytes()) {
            return TOO_LONG;
        }
    }
    0
}

/// `struct hostent`, and all it names, in one piece that is the thread's.
#[repr(C)]
struct Host {
    name: *const u8,
    others: *const *const u8,
    family: i32,
    length: i32,
    addresses: *const *const u8,
}
pub extern "C" fn gethostbyname(name: *const u8) -> *const u8 {
    let name = String::from_utf8_lossy(text(name)).into_owned();
    let found = match name.parse::<Ipv4Addr>() {
        Ok(ip) => Ok((Vec::from([IpAddr::from(ip)]), name)),
        Err(_) => addresses(&name, V4),
    };
    let Ok((all, name)) = found else {
        // `h_errno`: nobody has the name.
        put(H_ERRNO.0.get(), 1);
        return null();
    };
    let all: Vec<[u8; 4]> = all.iter().filter_map(|ip| if let IpAddr::V4(ip) = ip { Some(ip.octets()) } else { None }).collect();
    // These stay: the program may look at the last one for as long as it likes.
    let bytes = Vec::leak(all);
    let mut list: Vec<*const u8> = bytes.iter().map(|ip| ip.as_ptr()).collect();
    list.push(null());
    let list = Vec::leak(list);
    let own = CString::new(name).unwrap_or_default().into_raw();
    let host = Host { name: own.cast(), others: &raw const list[bytes.len()], family: 2, length: 4, addresses: list.as_ptr() };
    let at = memory::malloc(size_of::<Host>());
    if !at.is_null() {
        put(at.cast(), host);
    }
    at
}
pub struct Told(core::cell::UnsafeCell<i32>);
// SAFETY: as in C, one thread asks and looks.
unsafe impl Sync for Told {}
pub static H_ERRNO: Told = Told(core::cell::UnsafeCell::new(0));
impl Told {
    pub const fn at(&self) -> *const () {
        self.0.get().cast_const().cast()
    }
}

pub extern "C" fn inet_pton(family: i32, from: *const u8, to: *mut u8) -> i32 {
    let text = String::from_utf8_lossy(text(from));
    match family {
        2 => text.parse::<Ipv4Addr>().map_or(0, |ip| {
            put(to.cast(), ip.octets());
            1
        }),
        30 => text.parse::<Ipv6Addr>().map_or(0, |ip| {
            put(to.cast(), ip.octets());
            1
        }),
        _ => fail(47) as i32,
    }
}
pub extern "C" fn inet_ntop(family: i32, from: *const u8, to: *mut u8, size: u32) -> *const u8 {
    let text = match family {
        2 => Ipv4Addr::from(get(from.cast::<[u8; 4]>())).to_string(),
        30 => Ipv6Addr::from(get(from.cast::<[u8; 16]>())).to_string(),
        _ => {
            fail(47);
            return null();
        }
    };
    if text.len() >= size as usize {
        fail(28);
        return null();
    }
    raw::give(to, size as usize, text.as_bytes());
    to
}
/// The old way to write one: one to four numbers, each also in eights or
/// sixteens, whose last has all that is left.
fn old(text: &[u8]) -> Option<u32> {
    let text = core::str::from_utf8(text).ok()?.split_ascii_whitespace().next()?;
    let numbers = text.split('.').map(|part| match part.as_bytes() {
        [b'0', b'x' | b'X', _, ..] => u32::from_str_radix(&part[2..], 16).ok(),
        [b'0', _, ..] => u32::from_str_radix(part, 8).ok(),
        [b'+', ..] => None,
        _ => part.parse().ok(),
    });
    let numbers: Vec<u32> = numbers.collect::<Option<_>>()?;
    let (&last, first) = numbers.split_last()?;
    if first.len() > 3 || first.iter().any(|&n| n > 255) || first.iter().zip([24, 16, 8]).count() != first.len() {
        return None;
    }
    let left = 32 - 8 * first.len() as u32;
    if left < 32 && last >> left != 0 {
        return None;
    }
    Some(first.iter().zip([24, 16, 8]).fold(last, |all, (n, by)| all | n << by))
}
pub extern "C" fn inet_aton(from: *const u8, to: *mut u32) -> i32 {
    old(text(from)).map_or(0, |ip| {
        put(to, ip.to_be());
        1
    })
}
pub extern "C" fn inet_addr(from: *const u8) -> u32 {
    old(text(from)).map_or(u32::MAX, u32::to_be)
}
pub extern "C" fn inet_ntoa(ip: u32) -> *const u8 {
    static ROOM: crate::lock::Shared<[u8; 16]> = crate::lock::Shared::new([0; 16]);
    let mut room = ROOM.take();
    raw::give(room.as_mut_ptr(), 16, format!("{}", Ipv4Addr::from(ip.to_ne_bytes())).as_bytes());
    room.as_ptr()
}
