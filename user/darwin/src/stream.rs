//! `std::cout`, `std::cerr` and `std::clog`. What a program writes to them goes
//! through its own code, from the library's headers, which wants to find a stream, its
//! buffer, a locale and a table of letters as libc++ is published to lay them
//! out. Only what goes out is here, and only the locale of C.

use core::{cell::UnsafeCell, ptr::null};

use crate::{
    cxx, raw,
    raw::{get, put},
    stdio,
    unwind::{Caller, from_caller},
};

const BAD: u32 = 1;
const FAILED: u32 = 4;

/// A class's functions, behind how far it is to its base, to the whole, and its type.
#[repr(C)]
struct Table<const N: usize> {
    before: [isize; 3],
    does: [*const (); N],
}
// SAFETY: nothing changes one.
unsafe impl<const N: usize> Sync for Table<N> {}

/// `std::ios`, which each stream has once.
#[repr(C)]
struct Ios {
    table: *const *const (),
    flags: u32,
    precision: i64,
    width: i64,
    state: u32,
    throws: u32,
    buffer: *const Buffer,
    locale: *const Locale,
    /// What it is told to call, and what it is told to keep: neither here.
    more: [usize; 10],
    tied: *mut Stream,
    fill: i32,
}
#[repr(C)]
struct Stream {
    table: *const *const (),
    ios: Ios,
}
#[repr(C)]
struct Buffer {
    table: *const *const (),
    locale: *const Locale,
    /// Nothing is ever kept here, so that each byte goes to `file`.
    room: [usize; 6],
    file: usize,
}
#[repr(C)]
struct Locale {
    letters: *const Letters,
}
#[repr(C)]
struct Letters {
    table: *const *const (),
    count: i64,
    kinds: *const u32,
    del: bool,
}
struct Kept<T>(UnsafeCell<T>);
// SAFETY: as in C++, a program that writes from several threads sees to it.
unsafe impl<T> Sync for Kept<T> {}

static BUFFER: Table<14> = Table {
    before: [0; 3],
    does: [
        nothing as *const (),
        nothing as *const (),
        nothing as *const (),
        same as *const (),
        no_place as *const (),
        no_place as *const (),
        sync as *const (),
        zero as *const (),
        zero as *const (),
        end as *const (),
        end as *const (),
        end as *const (),
        write as *const (),
        overflow as *const (),
    ],
};
static LETTERS: Table<11> = Table {
    before: [0; 3],
    does: [
        nothing as *const (),
        nothing as *const (),
        nothing as *const (),
        upper as *const (),
        upper_all as *const (),
        lower as *const (),
        lower_all as *const (),
        widen as *const (),
        widen_all as *const (),
        narrow as *const (),
        narrow_all as *const (),
    ],
};
/// How far it is from a stream to its `Ios`, then its two ends.
static STREAM: Table<2> = Table { before: [size_of::<usize>() as isize, 0, 0], does: [nothing as *const (); 2] };
static IOS: Table<2> = Table { before: [0; 3], does: [nothing as *const (); 2] };

static C_LETTERS: Kept<Letters> = Kept(UnsafeCell::new(Letters { table: LETTERS.does.as_ptr(), count: 1 << 32, kinds: null(), del: false }));
static C_LOCALE: Kept<Locale> = Kept(UnsafeCell::new(Locale { letters: C_LETTERS.0.get() }));
static BUFFERS: Kept<[Buffer; 2]> = Kept(UnsafeCell::new([buffer(1), buffer(2)]));
static STREAMS: Kept<[Stream; 3]> = Kept(UnsafeCell::new([
    stream(0, 0x1002),
    // `cerr` writes at once.
    stream(1, 0x1002 | 0x2000),
    stream(1, 0x1002),
]));
const fn buffer(file: usize) -> Buffer {
    Buffer { table: BUFFER.does.as_ptr(), locale: C_LOCALE.0.get(), room: [0; 6], file }
}
const fn stream(buffer: usize, flags: u32) -> Stream {
    let buffer = BUFFERS.0.get().cast::<Buffer>().wrapping_add(buffer);
    let ios = Ios {
        table: IOS.does.as_ptr(),
        flags,
        precision: 6,
        width: 0,
        state: 0,
        throws: 0,
        buffer,
        locale: C_LOCALE.0.get(),
        more: [0; 10],
        tied: core::ptr::null_mut(),
        fill: ' ' as i32,
    };
    Stream { table: STREAM.does.as_ptr(), ios }
}

extern "C" fn nothing(_: *const u8) {}
extern "C" fn same(at: *const u8) -> *const u8 {
    at
}
extern "C" fn zero(_: *const u8) -> i64 {
    0
}
extern "C" fn end(_: *const u8) -> i32 {
    -1
}
/// A place in a file is 17 words, whose first is -1 if there is none.
extern "C" fn no_place(to: *mut [i64; 17]) -> *mut [i64; 17] {
    let mut none = [0; 17];
    none[16] = -1;
    put(to, none);
    to
}
fn file(at: *const Buffer) -> *mut stdio::Stream {
    let named = stdio::named(buffer_at(at).file).cast::<*mut stdio::Stream>();
    get(named)
}
fn buffer_at<'a>(at: *const Buffer) -> &'a Buffer {
    // SAFETY: the program has it from here.
    unsafe { &*at }
}
extern "C" fn sync(at: *const Buffer) -> i32 {
    stdio::fflush(file(at))
}
extern "C" fn write(at: *const Buffer, from: *const u8, count: i64) -> i64 {
    stdio::fwrite(from, 1, count.max(0) as usize, file(at)) as i64
}
extern "C" fn overflow(at: *const Buffer, byte: i32) -> i32 {
    if byte == -1 { 0 } else { stdio::fputc(byte, file(at)) }
}

extern "C" fn upper(_: *const u8, byte: u8) -> u8 {
    byte.to_ascii_uppercase()
}
extern "C" fn lower(_: *const u8, byte: u8) -> u8 {
    byte.to_ascii_lowercase()
}
fn between<'a>(from: *mut u8, to: *const u8) -> &'a mut [u8] {
    raw::room(from, to as usize - from as usize)
}
extern "C" fn upper_all(_: *const u8, from: *mut u8, to: *const u8) -> *const u8 {
    between(from, to).make_ascii_uppercase();
    to
}
extern "C" fn lower_all(_: *const u8, from: *mut u8, to: *const u8) -> *const u8 {
    between(from, to).make_ascii_lowercase();
    to
}
extern "C" fn widen(_: *const u8, byte: u8) -> u8 {
    byte
}
extern "C" fn widen_all(_: *const u8, from: *mut u8, to: *const u8, into: *mut u8) -> *const u8 {
    let from = between(from, to);
    raw::room(into, from.len()).copy_from_slice(from);
    to
}
extern "C" fn narrow(_: *const u8, byte: u8, _: u8) -> u8 {
    byte
}
extern "C" fn narrow_all(at: *const u8, from: *mut u8, to: *const u8, _: u8, into: *mut u8) -> *const u8 {
    widen_all(at, from, to, into)
}

/// The locale is given by its address, and copied where the program wants it.
extern "C" fn getloc(to: *mut *const Locale, at: *const Ios) -> *mut *const Locale {
    // SAFETY: the program has it from here.
    put(to, unsafe { (*at).locale });
    to
}
extern "C" fn facet_from(at: *const *const Locale, which: *const u8, caller: *const Caller) -> *const Letters {
    if which == (&raw const ID).cast() {
        let letters = get(get(at)).letters;
        // Which kind each is: where the C library has it, behind 60 bytes.
        let kinds = crate::string::runes().cast::<u32>().wrapping_byte_add(60);
        put(C_LETTERS.0.get().wrapping_byte_add(core::mem::offset_of!(Letters, kinds)).cast(), kinds);
        return letters;
    }
    cxx::throw_own(cxx::BAD_CAST, "", caller)
}
impl Clone for Locale {
    fn clone(&self) -> Self {
        *self
    }
}
impl Copy for Locale {}
/// `std::ctype<char>::id`: only its address counts.
static ID: [u64; 2] = [0; 2];

fn ios<'a>(at: *mut Stream) -> &'a mut Ios {
    // SAFETY: the program has it from here, and the place is said before its table.
    unsafe {
        let by = get(get(at.cast::<*const isize>()).wrapping_sub(3));
        &mut *at.wrapping_byte_offset(by).cast()
    }
}
extern "C" fn clear_from(at: &mut Ios, state: u32, caller: *const Caller) {
    at.state = if at.buffer.is_null() { state | BAD } else { state };
    if at.state & at.throws != 0 {
        cxx::throw_own(cxx::RUNTIME, "ios_base::clear", caller);
    }
}
/// Something was thrown while it wrote: it is bad now, and that goes on if the
/// program wants to know.
extern "C" fn bad_from(at: &mut Ios, caller: *const Caller) {
    at.state |= BAD;
    if at.throws & BAD != 0 {
        cxx::rethrow_from(caller);
    }
}

#[repr(C)]
struct Sentry {
    good: bool,
    of: *mut Stream,
}
extern "C" fn sentry(at: *mut Sentry, of: *mut Stream) {
    let ios = ios(of);
    let good = ios.state == 0;
    if good && !ios.tied.is_null() {
        flush(ios.tied);
    }
    put(at, Sentry { good, of });
}
extern "C" fn sentry_end(at: *const Sentry) {
    // SAFETY: `sentry` made it.
    let ios = ios(unsafe { (*at).of });
    // For those that write at once.
    if ios.flags & 0x2000 != 0 && ios.state == 0 && sync(ios.buffer) != 0 {
        ios.state |= BAD;
    }
}
extern "C" fn flush(at: *mut Stream) -> *mut Stream {
    let ios = ios(at);
    if ios.state == 0 && sync(ios.buffer) != 0 {
        ios.state |= BAD;
    }
    at
}
extern "C" fn put_byte(at: *mut Stream, byte: u8) -> *mut Stream {
    write_bytes(at, &raw const byte, 1)
}
extern "C" fn write_bytes(at: *mut Stream, from: *const u8, count: i64) -> *mut Stream {
    let ios = ios(at);
    if ios.state == 0 && write(ios.buffer, from, count) != count {
        ios.state |= BAD | FAILED;
    }
    if ios.flags & 0x2000 != 0 {
        flush(at);
    }
    at
}

/// A number as the stream's flags want it.
fn number(at: *mut Stream, minus: bool, value: u64) -> *mut Stream {
    const LEFT: u32 = 0x20;
    const INNER: u32 = 0x10;
    const SHOW_BASE: u32 = 0x200;
    const SHOW_PLUS: u32 = 0x800;
    const UPPER: u32 = 0x4000;
    let ios = ios(at);
    let (mut digits, base) = match ios.flags & 0x4a {
        0x40 => (alloc::format!("{value:o}"), "0"),
        0x08 => (alloc::format!("{value:x}"), "0x"),
        _ => (alloc::format!("{value}"), ""),
    };
    let sign = match (minus, ios.flags & SHOW_PLUS != 0 && base.is_empty()) {
        (true, _) => "-",
        (_, true) => "+",
        _ if ios.flags & SHOW_BASE != 0 && value != 0 => base,
        _ => "",
    };
    let missing = usize::try_from(ios.width).unwrap_or(0).saturating_sub(sign.len() + digits.len());
    let filled: alloc::string::String = core::iter::repeat_n(char::from(ios.fill as u8), missing).collect();
    digits = match ios.flags & 0xb0 {
        LEFT => alloc::format!("{sign}{digits}{filled}"),
        INNER => alloc::format!("{sign}{filled}{digits}"),
        _ => alloc::format!("{filled}{sign}{digits}"),
    };
    if ios.flags & UPPER != 0 {
        digits.make_ascii_uppercase();
    }
    ios.width = 0;
    write_bytes(at, digits.as_ptr(), digits.len() as i64)
}
fn signed(at: *mut Stream, value: i64, bits: u32) -> *mut Stream {
    // Only in tens is there a sign.
    if ios(at).flags & 0x48 != 0 {
        return number(at, false, value as u64 & (u64::MAX >> (64 - bits)));
    }
    number(at, value < 0, value.unsigned_abs())
}
extern "C" fn put_i16(at: *mut Stream, value: i16) -> *mut Stream {
    signed(at, value.into(), 16)
}
extern "C" fn put_i32(at: *mut Stream, value: i32) -> *mut Stream {
    signed(at, value.into(), 32)
}
extern "C" fn put_i64(at: *mut Stream, value: i64) -> *mut Stream {
    signed(at, value, 64)
}
extern "C" fn put_u16(at: *mut Stream, value: u16) -> *mut Stream {
    number(at, false, value.into())
}
extern "C" fn put_u32(at: *mut Stream, value: u32) -> *mut Stream {
    number(at, false, value.into())
}
extern "C" fn put_u64(at: *mut Stream, value: u64) -> *mut Stream {
    number(at, false, value)
}
extern "C" fn put_bool(at: *mut Stream, value: bool) -> *mut Stream {
    // 1: by name.
    if ios(at).flags & 1 == 0 {
        return number(at, false, value.into());
    }
    let name = if value { "true" } else { "false" };
    write_bytes(at, name.as_ptr(), name.len() as i64)
}

from_caller! {
    use_facet rdx facet_from;
    clear rdx clear_from;
    set_bad rsi bad_from;
}

pub fn find(name: &str) -> Option<*const ()> {
    const OUT: &str = "__ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEE";
    let stream = |n: usize| STREAMS.0.get().cast::<Stream>().wrapping_add(n).cast_const().cast();
    if let Some(own) = name.strip_prefix(OUT) {
        return Some(match own {
            "6sentryC1ERS3_" | "6sentryC2ERS3_" => sentry as *const (),
            "6sentryD1Ev" | "6sentryD2Ev" => sentry_end as *const (),
            "3putEc" => put_byte as *const (),
            "5writeEPKcl" => write_bytes as *const (),
            "5flushEv" => flush as *const (),
            "lsEs" => put_i16 as *const (),
            "lsEt" => put_u16 as *const (),
            "lsEi" => put_i32 as *const (),
            "lsEj" => put_u32 as *const (),
            "lsEl" | "lsEx" => put_i64 as *const (),
            "lsEm" | "lsEy" => put_u64 as *const (),
            "lsEb" => put_bool as *const (),
            _ => return None,
        });
    }
    Some(match name {
        "__ZNSt3__14coutE" => stream(0),
        "__ZNSt3__14cerrE" => stream(1),
        "__ZNSt3__14clogE" => stream(2),
        "__ZNSt3__15ctypeIcE2idE" => (&raw const ID).cast(),
        "__ZNKSt3__18ios_base6getlocEv" => getloc as *const (),
        "__ZNKSt3__16locale9use_facetERNS0_2idE" => use_facet as *const (),
        "__ZNSt3__16localeD1Ev" | "__ZNSt3__16localeD2Ev" => nothing as *const (),
        "__ZNSt3__18ios_base5clearEj" => clear as *const (),
        "__ZNSt3__18ios_base33__set_badbit_and_consider_rethrowEv" => set_bad as *const (),
        _ => return None,
    })
}
