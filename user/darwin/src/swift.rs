//! What Swift's own library asks of a Mac's besides (ADR-0584): whole numbers of 16
//! bytes, `long double`, where a letter ends (`ubrk_*`), `uuid_*`, and the memory's
//! zones. The published programs have that library in them or beside them.

use alloc::boxed::Box;
use core::{arch::naked_asm, cell::Cell, ptr::null_mut};

use crate::{
    cxxlib::Name,
    math, memory,
    raw::{self, get, put},
    stdio, string,
};

// Whole numbers of 16 bytes.

extern "C" fn divided(a: i128, b: i128) -> i128 {
    a.wrapping_div(b)
}
extern "C" fn left(a: i128, b: i128) -> i128 {
    a.wrapping_rem(b)
}
extern "C" fn divided_plain(a: u128, b: u128) -> u128 {
    a / b
}
extern "C" fn left_plain(a: u128, b: u128) -> u128 {
    a % b
}

// Numbers with a point.

/// Darwin's numbers for what they are: none, endless, zero, usual, very small.
fn kind(what: core::num::FpCategory) -> i32 {
    match what {
        core::num::FpCategory::Nan => 1,
        core::num::FpCategory::Infinite => 2,
        core::num::FpCategory::Zero => 3,
        core::num::FpCategory::Normal => 4,
        core::num::FpCategory::Subnormal => 5,
    }
}
extern "C" fn kind_of(a: f64) -> i32 {
    kind(a.classify())
}
extern "C" fn kind_of_small(a: f32) -> i32 {
    kind(a.classify())
}
extern "C" fn power_small(a: f32, power: *mut i32) -> f32 {
    let (part, by) = libm::frexpf(a);
    put(power, by);
    part
}
extern "C" fn log_whole_small(a: f32) -> i32 {
    libm::ilogbf(a)
}
extern "C" fn log_small(a: f32) -> f32 {
    math::logb(a.into()) as f32
}
extern "C" fn none(_: *const u8) -> f64 {
    f64::NAN
}
extern "C" fn none_small(_: *const u8) -> f32 {
    f32::NAN
}
extern "C" fn near_small(a: f32) -> f32 {
    libm::rintf(a)
}
extern "C" fn rest(a: f64, b: f64, times: *mut i32) -> f64 {
    let (rest, by) = libm::remquo(a, b);
    put(times, by);
    rest
}
extern "C" fn rest_small(a: f32, b: f32, times: *mut i32) -> f32 {
    let (rest, by) = libm::remquof(a, b);
    put(times, by);
    rest
}
extern "C" fn gamma_small(a: f32, sign: *mut i32) -> f32 {
    let (value, is) = libm::lgammaf_r(a);
    put(sign, is);
    value
}
/// `$name` of numbers of ten bytes, in the processor's own words.
macro_rules! long {
    ($($name:ident $($line:literal)*;)*) => { $(
        #[unsafe(naked)]
        extern "C" fn $name() {
            naked_asm!($($line),*)
        }
    )* };
}
long! {
    long_rest "fld tbyte ptr [rsp + 24]" "fld tbyte ptr [rsp + 8]" "2: fprem" "fnstsw ax" "test ah, 4" "jnz 2b" "fstp st(1)" "ret";
    long_rest_near "fld tbyte ptr [rsp + 24]" "fld tbyte ptr [rsp + 8]" "2: fprem1" "fnstsw ax" "test ah, 4" "jnz 2b" "fstp st(1)" "ret";
    // Halves go away from zero: the half is added with the number's own sign, and the rest cut off.
    long_round "fld tbyte ptr [rsp + 8]" "fxam" "fnstsw ax" "fabs" "fld st(0)" "fnstcw [rsp - 2]" "movzx ecx, word ptr [rsp - 2]" "or ecx, 0xc00" "mov [rsp - 4], cx" "fldcw [rsp - 4]" "frndint" "fldcw [rsp - 2]"
        "fsub st(1), st" "fxch" "mov dword ptr [rsp - 8], 0x3f000000" "fld dword ptr [rsp - 8]" "fxch" "fcomip st, st(1)" "fstp st(0)" "jb 2f" "fld1" "faddp" "2: test ah, 2" "jz 3f" "fchs" "3: ret";
    // Only as near as sixteen digits have it: the product is made whole, the sum is not.
    long_add "fld tbyte ptr [rsp + 8]" "fld tbyte ptr [rsp + 24]" "fmulp" "fld tbyte ptr [rsp + 40]" "faddp" "ret";
}
/// As near as it is known for eight bytes.
#[unsafe(naked)]
extern "C" fn long_gamma() {
    naked_asm!("sub rsp, 24", "mov rsi, rdi", "lea rdi, [rsp + 32]", "call {}", "movsd [rsp], xmm0", "fld qword ptr [rsp]", "add rsp, 24", "ret", sym long_gamma_of)
}
extern "C" fn long_gamma_of(at: *const u8, sign: *mut i32) -> f64 {
    math::lgamma_r(math::from_long(at), sign)
}

// Texts. The languages' own ways with numbers are not known here: all are C's.

extern "C" fn formed(to: *mut u8, size: usize, _: *const u8, form: *const u8, with: *mut stdio::Rest) -> i32 {
    stdio::vsnprintf(to, size, form, with)
}
crate::stdio::open!(form formed 4 "r8");
extern "C" fn is_of(letter: i32, kinds: usize) -> i32 {
    (string::maskrune(letter, kinds as u64) != 0).into()
}

/// Where letters end in a text of UTF-16, as people see letters.
#[derive(Default)]
struct Walk {
    units: Cell<(usize, usize)>,
}
const LETTERS: i32 = 0;
const WRONG: i32 = 1;
const NOWHERE: i32 = -1;
fn walk<'a>(at: *const Walk) -> &'a Walk {
    // SAFETY: `walk_new` made it, and who asks has not closed it.
    unsafe { &*at }
}
extern "C" fn walk_new(what: i32, _: *const u8, units: *const u16, count: i32, error: *mut i32) -> *mut Walk {
    if get(error) > 0 {
        return null_mut();
    }
    if what != LETTERS {
        // Words and lines are found by others here.
        put(error, WRONG);
        return null_mut();
    }
    let new = Box::into_raw(Box::new(Walk::default()));
    walk_over(new, units, count, error);
    new
}
extern "C" fn walk_over(at: *const Walk, units: *const u16, count: i32, _: *mut i32) {
    let count = usize::try_from(count).unwrap_or_else(|_| (0..).find(|&n| units.is_null() || get(units.wrapping_add(n)) == 0).unwrap_or(0));
    walk(at).units.set((units as usize, count));
}
extern "C" fn walk_end(at: *mut Walk) {
    if !at.is_null() {
        // SAFETY: as above, and it is closed once.
        drop(unsafe { Box::from_raw(at) });
    }
}
fn units<'a>(at: *const Walk) -> &'a [u16] {
    let (units, count) = walk(at).units.get();
    if count == 0 {
        return &[];
    }
    // SAFETY: the program says that so many are there while it asks.
    unsafe { core::slice::from_raw_parts(units as *const u16, count) }
}
extern "C" fn after(at: *const Walk, from: i32) -> i32 {
    let all = units(at);
    let Some(found) = usize::try_from(from).ok().and_then(|from| wolfos_cocoa::letters::letter_after(all, from)) else { return NOWHERE };
    found as i32
}
extern "C" fn ahead(at: *const Walk, from: i32) -> i32 {
    let all = units(at);
    let Some(found) = usize::try_from(from).ok().and_then(|from| wolfos_cocoa::letters::letter_before(all, from)) else { return NOWHERE };
    found as i32
}

// Names of 16 bytes that nobody else has.

extern "C" fn unique_new(to: *mut u8) {
    string::arc4random_buf(to, 16);
    put(to.wrapping_add(6), get(to.wrapping_add(6)) & 0xf | 0x40);
    put(to.wrapping_add(8), get(to.wrapping_add(8)) & 0x3f | 0x80);
}
extern "C" fn unique_read(from: *const u8, to: *mut u8) -> i32 {
    let text = raw::text(from);
    let is_form = text.len() == 36 && text.iter().enumerate().all(|(n, &b)| if matches!(n, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() });
    if !is_form {
        return -1;
    }
    let digits = text.iter().filter_map(|&b| (b as char).to_digit(16));
    let mut high = 0;
    for (n, digit) in digits.enumerate() {
        if n % 2 == 0 {
            high = digit;
        } else {
            put(to.wrapping_add(n / 2), (high << 4 | digit) as u8);
        }
    }
    0
}
fn unique_say(from: *const u8, to: *mut u8, digits: &[u8; 16]) {
    let mut at = to;
    for n in 0..16 {
        if matches!(n, 4 | 6 | 8 | 10) {
            put(at, b'-');
            at = at.wrapping_add(1);
        }
        let byte = usize::from(get(from.wrapping_add(n)));
        put(at.cast::<[u8; 2]>(), [digits[byte >> 4], digits[byte & 15]]);
        at = at.wrapping_add(2);
    }
    put(at, 0);
}
extern "C" fn unique_text(from: *const u8, to: *mut u8) {
    unique_say(from, to, b"0123456789ABCDEF");
}
extern "C" fn unique_small_text(from: *const u8, to: *mut u8) {
    unique_say(from, to, b"0123456789abcdef");
}

// Where memory is from: there is one place, and it has its functions listed.

#[repr(C)]
struct Zone {
    unused: [usize; 2],
    size: extern "C" fn(*const Zone, *const u8) -> usize,
    new: extern "C" fn(*const Zone, usize) -> *mut u8,
    clear: extern "C" fn(*const Zone, usize, usize) -> *mut u8,
    pages: extern "C" fn(*const Zone, usize) -> *mut u8,
    free: extern "C" fn(*const Zone, *mut u8),
    larger: extern "C" fn(*const Zone, *mut u8, usize) -> *mut u8,
    end: extern "C" fn(*const Zone),
    name: *const u8,
    more: [usize; 8],
}
// SAFETY: nobody changes it.
unsafe impl Sync for Zone {}
extern "C" fn zone_size(_: *const Zone, at: *const u8) -> usize {
    memory::malloc_size(at.cast_mut())
}
extern "C" fn zone_new(_: *const Zone, size: usize) -> *mut u8 {
    memory::malloc(size)
}
extern "C" fn zone_clear(_: *const Zone, count: usize, size: usize) -> *mut u8 {
    memory::calloc(count, size)
}
extern "C" fn zone_pages(_: *const Zone, size: usize) -> *mut u8 {
    memory::valloc(size)
}
extern "C" fn zone_free(_: *const Zone, at: *mut u8) {
    memory::free(at);
}
extern "C" fn zone_larger(_: *const Zone, at: *mut u8, size: usize) -> *mut u8 {
    memory::realloc(at, size)
}
extern "C" fn zone_lies(_: *const Zone, by: usize, size: usize) -> *mut u8 {
    memory::aligned_alloc(by, size)
}
/// The one that is there always stays.
extern "C" fn zone_end(_: *const Zone) {}
static ZONE: Zone = Zone {
    unused: [0; 2], size: zone_size, new: zone_new, clear: zone_clear, pages: zone_pages, free: zone_free, larger: zone_larger, end: zone_end, name: c"DefaultMallocZone".as_ptr().cast(), more: [0; 8],
};
extern "C" fn zone() -> *const Zone {
    &raw const ZONE
}
extern "C" fn zone_of(at: *const u8) -> *const Zone {
    if at.is_null() { core::ptr::null() } else { zone() }
}

// C++'s source of numbers that nobody knows before.

extern "C" fn chance_new(at: *mut u32, _: *const u8) {
    put(at, 0);
}
extern "C" fn chance_end(_: *mut u32) {}
extern "C" fn chance(_: *mut u32) -> u32 {
    string::arc4random()
}

/// Where a part of a program's file is in memory, and how large it is.
extern "C" fn part_of(image: *const u8, whole: *const u8, name: *const u8, size: *mut usize) -> *const u8 {
    let (whole, name) = (raw::text(whole), raw::text(name));
    let same = |at: *const u8, wanted: &[u8]| {
        let own: [u8; 16] = get(at.cast());
        own.split(|&b| b == 0).next() == Some(wanted)
    };
    let mut at = image.wrapping_add(32);
    // How far it is from where the file says that it is.
    let mut by = None;
    for _ in 0..get(image.wrapping_add(16).cast::<u32>()) {
        let [command, length]: [u32; 2] = get(at.cast());
        if command == 0x19 {
            if same(at.wrapping_add(8), b"__TEXT") {
                by = Some((image as usize).wrapping_sub(get(at.wrapping_add(24).cast::<usize>())));
            }
            let count = get(at.wrapping_add(64).cast::<u32>()) as usize;
            for part in (0..count).map(|n| at.wrapping_add(72 + n * 80)).filter(|&part| same(part.wrapping_add(16), whole) && same(part, name)) {
                let [place, there]: [usize; 2] = get(part.wrapping_add(32).cast());
                put(size, there);
                return by.map_or(core::ptr::null(), |by| place.wrapping_add(by) as *const u8);
            }
        }
        at = at.wrapping_add(length as usize);
    }
    put(size, 0);
    core::ptr::null()
}

/// The bits of an object's first word that say its class: all that an address has.
static CLASS_BITS: usize = 0x7fff_ffff_fff8;

static NAMES: &[Name] = crate::cxxlib::table! {
    "___divti3" divided;
    "___modti3" left;
    "___udivti3" divided_plain;
    "___umodti3" left_plain;
    "___fpclassifyd" kind_of;
    "___fpclassifyf" kind_of_small;
    "_frexpf" power_small;
    "_ilogbf" log_whole_small;
    "_logbf" log_small;
    "_nan" none;
    "_nanf" none_small;
    "_nearbyintf" near_small;
    "_remquo" rest;
    "_remquof" rest_small;
    "_lgammaf_r" gamma_small;
    "_fmodl" long_rest;
    "_remainderl" long_rest_near;
    "_roundl" long_round;
    "_fmal" long_add;
    "_lgammal_r" long_gamma;
    "_snprintf_l" form;
    "_strtod_l" string::strtod;
    "_strtof_l" string::strtof;
    "___isctype" is_of;
    "___swbuf" stdio::fputc;
    "_ubrk_open" walk_new;
    "_ubrk_setText" walk_over;
    "_ubrk_close" walk_end;
    "_ubrk_following" after;
    "_ubrk_preceding" ahead;
    "_uuid_generate" unique_new;
    "_uuid_generate_random" unique_new;
    "_uuid_parse" unique_read;
    "_uuid_unparse" unique_text;
    "_uuid_unparse_upper" unique_text;
    "_uuid_unparse_lower" unique_small_text;
    "_malloc_default_zone" zone;
    "_malloc_zone_from_ptr" zone_of;
    "_malloc_zone_malloc" zone_new;
    "_malloc_zone_calloc" zone_clear;
    "_malloc_zone_realloc" zone_larger;
    "_malloc_zone_free" zone_free;
    "_malloc_zone_memalign" zone_lies;
    "__ZNSt3__113random_deviceC1ERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEE" chance_new;
    "__ZNSt3__113random_deviceD1Ev" chance_end;
    "__ZNSt3__113random_deviceclEv" chance;
    "_getsectiondata" part_of;
};
pub fn find(name: &str) -> Option<*const ()> {
    if name == "_objc_debug_isa_class_mask" {
        return Some((&raw const CLASS_BITS).cast());
    }
    NAMES.iter().find(|one| one.0 == name).map(|one| one.1)
}
