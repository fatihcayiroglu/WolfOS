//! `NSString`: texts of UTF-16, as they are asked about; and `CFString`.

use alloc::{borrow::ToOwned, format, string::String, vec, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{NOT_FOUND, Range, list, out_of_bounds, put_error, raise};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::{self, get, maybe, put, room},
    stdio::Rest,
};
use wolfos_winpe::format::{self, Style};

#[derive(Default)]
struct Text(RefCell<Vec<u16>>);
keeps!(Text);

/// One the compiler made, whose class says so.
#[repr(C)]
#[derive(Clone, Copy)]
struct Constant {
    class: Id,
    flags: usize,
    at: *const u8,
    count: usize,
}
/// Its characters have two bytes.
const WIDE: usize = 0x10;

/// A function with as many words as are given: `$inside` gets them as
/// `va_list`s have them, in `$next`, behind the `$count` words that are always
/// there.
macro_rules! with_words {
    ($($name:ident $inside:ident $count:literal $next:literal;)*) => {$(
        #[unsafe(naked)]
        pub extern "C" fn $name() {
            core::arch::naked_asm!(
                ".cfi_startproc", "sub rsp, 216", ".cfi_def_cfa_offset 224", "mov [rsp + 32], rdi", "mov [rsp + 40], rsi", "mov [rsp + 48], rdx", "mov [rsp + 56], rcx",
                "mov [rsp + 64], r8", "mov [rsp + 72], r9", "test al, al", "je 2f",
                "movaps [rsp + 80], xmm0", "movaps [rsp + 96], xmm1", "movaps [rsp + 112], xmm2", "movaps [rsp + 128], xmm3",
                "movaps [rsp + 144], xmm4", "movaps [rsp + 160], xmm5", "movaps [rsp + 176], xmm6", "movaps [rsp + 192], xmm7",
                "2:", "mov dword ptr [rsp], 8 * {count}", "mov dword ptr [rsp + 4], 48", "lea rax, [rsp + 224]", "mov [rsp + 8], rax",
                "lea rax, [rsp + 32]", "mov [rsp + 16], rax", concat!("mov ", $next, ", rsp"), "call {inside}", "add rsp, 216", ".cfi_def_cfa_offset 8", "ret", ".cfi_endproc",
                count = const $count, inside = sym $inside
            )
        }
    )*};
}
pub(crate) use with_words;

pub const CLASSES: &[Own] = &[
    Own { name: "NSString", parent: "NSObject", keeps: None, does: does! {
        "length" length; "characterAtIndex:" character; "getCharacters:range:" characters_in; "getCharacters:" characters; "UTF8String" utf8; "cStringUsingEncoding:" c_text;
        "description" block::same; "hash" hash; "isEqual:" is_equal; "isEqualToString:" is_equal; "compare:" compare; "caseInsensitiveCompare:" compare_loosely;
        "localizedCaseInsensitiveCompare:" compare_loosely; "localizedCompare:" compare; "localizedStandardCompare:" compare_loosely; "compare:options:" compare_as;
        "init" init; "initWithString:" init_text; "initWithUTF8String:" init_utf8; "initWithCString:encoding:" init_utf8; "initWithBytes:length:encoding:" init_bytes;
        "initWithData:encoding:" init_data; "initWithCharacters:length:" init_characters; "initWithFormat:" init_format; "initWithFormat:arguments:" init_format_words;
        "initWithBytesNoCopy:length:encoding:freeWhenDone:" init_bytes_taken; "copyWithZone:" copy; "mutableCopyWithZone:" mutable_copy;
        "stringByAppendingString:" append; "stringByAppendingFormat:" append_format; "substringFromIndex:" from; "substringToIndex:" to; "substringWithRange:" within;
        "rangeOfString:" find; "rangeOfString:options:" find; "rangeOfString:options:range:" find_in; "rangeOfCharacterFromSet:" find_of; "rangeOfCharacterFromSet:options:" find_of_as; "rangeOfCharacterFromSet:options:range:" find_of_in;
        "componentsSeparatedByCharactersInSet:" split_at; "getBytes:maxLength:usedLength:encoding:options:range:remainingRange:" give_bytes;
        "precomposedStringWithCanonicalMapping" composed_whole; "decomposedStringWithCanonicalMapping" taken_apart;
        "precomposedStringWithCompatibilityMapping" plain_whole; "decomposedStringWithCompatibilityMapping" plain_apart; "containsString:" contains; "localizedCaseInsensitiveContainsString:" contains_loosely;
        "hasPrefix:" has_prefix; "hasSuffix:" has_suffix; "componentsSeparatedByString:" split; "uppercaseString" upper; "lowercaseString" lower; "capitalizedString" capitalized;
        "stringByAddingPercentEncodingWithAllowedCharacters:" super::address::with_signs; "stringByRemovingPercentEncoding" super::address::without_signs;
        "localizedUppercaseString" upper; "localizedLowercaseString" lower;
        "intValue" int_value; "integerValue" long_value; "longLongValue" long_value; "doubleValue" double_value; "floatValue" float_value; "boolValue" bool_value;
        "stringByReplacingOccurrencesOfString:withString:" replaced; "stringByReplacingCharactersInRange:withString:" replaced_in; "stringByTrimmingCharactersInSet:" trimmed;
        "lastPathComponent" last_part; "pathExtension" extension; "stringByDeletingLastPathComponent" folder; "stringByDeletingPathExtension" without_extension;
        "stringByAppendingPathComponent:" with_part; "stringByAppendingPathExtension:" with_extension; "stringByExpandingTildeInPath" block_home; "stringByStandardizingPath" standard;
        "isAbsolutePath" is_absolute; "fileSystemRepresentation" utf8; "pathComponents" parts; "dataUsingEncoding:" data; "dataUsingEncoding:allowLossyConversion:" data;
        "lengthOfBytesUsingEncoding:" bytes_length; "maximumLengthOfBytesUsingEncoding:" most_bytes; "getCString:maxLength:encoding:" give;
        "rangeOfComposedCharacterSequenceAtIndex:" composed; "stringByPaddingToLength:withString:startingAtIndex:" padded;
        "writeToFile:atomically:encoding:error:" write; "propertyList" super::none;
    }, class_does: does! {
        "alloc" alloc; "allocWithZone:" alloc; "string" new_empty; "stringWithString:" new_text; "stringWithUTF8String:" new_utf8; "stringWithCString:encoding:" new_utf8;
        "stringWithFormat:" new_format; "localizedStringWithFormat:" new_format; "stringWithCharacters:length:" new_characters; "stringWithContentsOfFile:encoding:error:" read;
        "stringWithContentsOfURL:encoding:error:" super::reading::new_url; "stringWithContentsOfURL:usedEncoding:error:" super::reading::new_url_as; "stringWithContentsOfFile:usedEncoding:error:" super::reading::new_file_as;
        "pathWithComponents:" joined_path; "defaultCStringEncoding" encoding; "localizedNameOfStringEncoding:" super::more::encoding_name; "availableStringEncodings" encodings;
    } },
    Own { name: "NSMutableString", parent: "NSString", keeps: None, does: does! {
        "appendString:" add; "appendFormat:" add_format; "setString:" set; "insertString:atIndex:" insert; "deleteCharactersInRange:" delete;
        "replaceCharactersInRange:withString:" replace; "replaceOccurrencesOfString:withString:options:range:" replace_all; "initWithCapacity:" init;
    }, class_does: does! { "stringWithCapacity:" new_empty; } },
    Own { name: "__NSCFString", parent: "NSMutableString", keeps: keeping::<Text>(), does: &[], class_does: &[] },
    Own { name: "__NSCFConstantString", parent: "NSString", keeps: None, does: does! {
        "retain" block::same; "release" block::nothing; "autorelease" block::same; "retainCount" block::many; "copyWithZone:" block::same; "copy" block::same;
    }, class_does: &[] },
    Own { name: "NSCharacterSet", parent: "NSObject", keeps: keeping::<Set>(), does: does! { 
        "characterIsMember:" is_member; "longCharacterIsMember:" is_long_member; "invertedSet" inverted; "copyWithZone:" set_copy; "mutableCopyWithZone:" set_mutable_copy; "isSupersetOfSet:" has_all_of; "bitmapRepresentation" set_bits;
    }, class_does: does! {
        "whitespaceCharacterSet" set_white; "whitespaceAndNewlineCharacterSet" set_white_lines; "newlineCharacterSet" set_lines; "decimalDigitCharacterSet" set_digits;
        "letterCharacterSet" set_letters; "alphanumericCharacterSet" set_both; "punctuationCharacterSet" set_marks; "characterSetWithCharactersInString:" set_of;
        "uppercaseLetterCharacterSet" set_upper; "lowercaseLetterCharacterSet" set_lower; "characterSetWithRange:" set_of_range; "controlCharacterSet" set_controls; "symbolCharacterSet" set_symbols; "illegalCharacterSet" set_illegal;
        "characterSet" set_empty; "nonBaseCharacterSet" set_joining; "decomposableCharacterSet" set_in_parts; "capitalizedLetterCharacterSet" set_titles; "characterSetWithBitmapRepresentation:" super::sets::set_of_bits;
        "URLUserAllowedCharacterSet" super::sets::allowed::<0>; "URLPasswordAllowedCharacterSet" super::sets::allowed::<1>; "URLHostAllowedCharacterSet" super::sets::allowed::<2>;
        "URLPathAllowedCharacterSet" super::sets::allowed::<3>; "URLQueryAllowedCharacterSet" super::sets::allowed::<4>; "URLFragmentAllowedCharacterSet" super::sets::allowed::<5>;
    } },
    Own { name: "NSMutableCharacterSet", parent: "NSCharacterSet", keeps: None, does: does! {
        "addCharactersInRange:" set_add_range; "removeCharactersInRange:" set_remove_range; "addCharactersInString:" set_add_text; "removeCharactersInString:" set_remove_text;
        "formUnionWithCharacterSet:" set_unite; "formIntersectionWithCharacterSet:" set_meet; "invert" set_invert;
    }, class_does: does! {
        "whitespaceCharacterSet" set_to_change; "whitespaceAndNewlineCharacterSet" set_to_change; "newlineCharacterSet" set_to_change; "decimalDigitCharacterSet" set_to_change; "letterCharacterSet" set_to_change;
        "alphanumericCharacterSet" set_to_change; "punctuationCharacterSet" set_to_change; "uppercaseLetterCharacterSet" set_to_change; "lowercaseLetterCharacterSet" set_to_change; "controlCharacterSet" set_to_change;
        "symbolCharacterSet" set_to_change; "illegalCharacterSet" set_to_change; "characterSet" set_to_change;
        "characterSetWithCharactersInString:" set_to_change_of; "characterSetWithRange:" set_to_change_of_range;
    } },
];

// Making and reading them.

pub fn from_units(units: Vec<u16>) -> Id {
    objc::autorelease(owned(units))
}
/// One that whoever asked lets go of.
pub fn owned(units: Vec<u16>) -> Id {
    let new = objc::create(objc::class("__NSCFString"), 0);
    *kept::<Text>(new).0.borrow_mut() = units;
    new
}
pub fn make(text: &str) -> Id {
    from_units(text.encode_utf16().collect())
}
fn is_own(object: Id) -> bool {
    objc::class_of(object) == objc::class("__NSCFString")
}
pub fn units(object: Id) -> Vec<u16> {
    if object.is_null() {
        return Vec::new();
    }
    if is_own(object) {
        return kept::<Text>(object).0.borrow().clone();
    }
    if objc::class_of(object) == objc::class("__NSCFConstantString") {
        let it: Constant = get(object.cast());
        return if it.flags & WIDE != 0 { (0..it.count).map(|n| get(it.at.cast::<u16>().wrapping_add(n))).collect() } else { raw::bytes(it.at, it.count).iter().map(|&b| b.into()).collect() };
    }
    // The program's own kind of text.
    (0..send!(object, "length"; usize)).map(|n| send!(object, "characterAtIndex:", n; u16)).collect()
}
pub fn shown(object: Id) -> String {
    String::from_utf16_lossy(&units(object))
}
pub fn checked(object: Id, what: Sel, range: Range) -> Vec<u16> {
    let all = units(object);
    if range.end() > all.len() {
        out_of_bounds(object, what, range.end(), all.len());
    }
    all
}
extern "C" fn alloc(class: Id, _: Sel) -> Id {
    // These two are only what all texts have in common.
    let class = class.cast();
    let is_common = class == objc::class("NSString") || class == objc::class("NSMutableString");
    objc::create(if is_common { objc::class("__NSCFString") } else { class }, 0)
}
pub fn fill(object: Id, units: Vec<u16>) -> Id {
    if is_own(object) {
        *kept::<Text>(object).0.borrow_mut() = units;
        return object;
    }
    object
}
pub extern "C" fn init(object: Id, _: Sel) -> Id {
    object
}
extern "C" fn init_text(object: Id, _: Sel, from: Id) -> Id {
    fill(object, units(from))
}
extern "C" fn init_utf8(object: Id, _: Sel, from: *const u8) -> Id {
    match core::str::from_utf8(raw::text(from)) {
        Ok(text) => fill(object, text.encode_utf16().collect()),
        Err(_) => failed(object),
    }
}
fn failed(object: Id) -> Id {
    objc::release(object);
    null_mut()
}

/// Which bytes stand for which characters: Foundation's numbers, and Core
/// Foundation's in the second place.
pub fn read_bytes(bytes: &[u8], encoding: u32) -> Option<Vec<u16>> {
    let wide = |bytes: &[u8], big: bool| bytes.chunks_exact(2).map(|two| if big { u16::from_be_bytes([two[0], two[1]]) } else { u16::from_le_bytes([two[0], two[1]]) }).collect();
    Some(match encoding {
        1 | 4 | 0x0800_0100 | 0x600 => core::str::from_utf8(bytes).ok()?.encode_utf16().collect(),
        5 | 12 | 0x201 | 0x500 | 0 => bytes.iter().map(|&b| b.into()).collect(),
        10 | 0x100 => match bytes {
            [0xfe, 0xff, rest @ ..] => wide(rest, true),
            [0xff, 0xfe, rest @ ..] => wide(rest, false),
            _ => wide(bytes, false),
        },
        0x9400_0100 | 0x1400_0100 => wide(bytes, false),
        0x9000_0100 | 0x1000_0100 => wide(bytes, true),
        _ => return None,
    })
}
pub fn write_bytes(units: &[u16], encoding: u32) -> Option<Vec<u8>> {
    let narrow = |most: u16| units.iter().map(|&u| (u <= most).then_some(u as u8)).collect();
    Some(match encoding {
        4 | 0x0800_0100 => String::from_utf16_lossy(units).into_bytes(),
        1 | 0x600 => return narrow(0x7f),
        5 | 12 | 0x201 | 0x500 | 0 => return narrow(0xff),
        10 | 0x100 | 0x9400_0100 | 0x1400_0100 => units.iter().flat_map(|u| u.to_le_bytes()).collect(),
        0x9000_0100 | 0x1000_0100 => units.iter().flat_map(|u| u.to_be_bytes()).collect(),
        _ => return None,
    })
}
extern "C" fn init_bytes(object: Id, _: Sel, at: *const u8, count: usize, encoding: usize) -> Id {
    match read_bytes(raw::bytes(at, count), encoding as u32) {
        Some(units) => fill(object, units),
        None => failed(object),
    }
}
extern "C" fn init_bytes_taken(object: Id, name: Sel, at: *mut u8, count: usize, encoding: usize, free: bool) -> Id {
    let new = init_bytes(object, name, at, count, encoding);
    if free {
        crate::memory::free(at);
    }
    new
}
extern "C" fn init_data(object: Id, name: Sel, data: Id, encoding: usize) -> Id {
    let bytes = list::bytes_of(data);
    init_bytes(object, name, bytes.as_ptr(), bytes.len(), encoding)
}
extern "C" fn init_characters(object: Id, _: Sel, at: *const u16, count: usize) -> Id {
    fill(object, (0..count).map(|n| get(at.wrapping_add(n))).collect())
}
with_words! {
    init_format init_format_words 3 "rcx";
    new_format new_format_words 3 "rcx";
    append_format append_format_words 3 "rcx";
    add_format add_format_words 3 "rcx";
    cf_format cf_format_words 3 "rcx";
    cf_add_format cf_add_format_words 3 "rcx";
}
extern "C" fn init_format_words(object: Id, _: Sel, form: Id, words: *mut Rest) -> Id {
    fill(object, made(form, words))
}
extern "C" fn new_format_words(_: Id, _: Sel, form: Id, words: *mut Rest) -> Id {
    format(form, words)
}
extern "C" fn append_format_words(object: Id, _: Sel, form: Id, words: *mut Rest) -> Id {
    from_units([units(object), made(form, words)].concat())
}
extern "C" fn add_format_words(object: Id, _: Sel, form: Id, words: *mut Rest) {
    change(object, Range { at: many(object), count: 0 }, made(form, words));
}

/// As `printf`, and `%@` for any object, `%C` and `%S` for UTF-16.
pub fn format(form: Id, words: *mut Rest) -> Id {
    from_units(made(form, words))
}
fn made(form: Id, words: *mut Rest) -> Vec<u16> {
    use format::Arguments;
    let form = shown(form).into_bytes();
    let mut words_left = get(words);
    let mut out = Vec::new();
    let (mut from, mut at) = (0, 0);
    let plain = |part: &[u8], rest: &mut Rest, out: &mut Vec<u16>| {
        if !part.is_empty() {
            let done = format::format(part, Style { wide: false, old: false, unix: true }, rest).unwrap_or_else(|| part.to_owned());
            out.extend(String::from_utf8_lossy(&done).encode_utf16());
        }
    };
    while at < form.len() {
        if form[at] != b'%' {
            at += 1;
            continue;
        }
        let begin = at;
        at += 1;
        while at < form.len() && (form[at].is_ascii_digit() || b"-+ #.*lhqjztL'".contains(&form[at])) {
            at += 1;
        }
        let kind = form.get(at).copied().unwrap_or(0);
        at += 1;
        if !matches!(kind, b'@' | b'C' | b'S') {
            continue;
        }
        plain(&form[from..begin], &mut words_left, &mut out);
        from = at;
        let word = words_left.next();
        match kind {
            b'@' => {
                let said = super::described(word as Id);
                let width: isize = core::str::from_utf8(&form[begin + 1..at - 1]).ok().and_then(|w| w.parse().ok()).unwrap_or(0);
                let fill = width.unsigned_abs().saturating_sub(said.encode_utf16().count());
                if width > 0 {
                    out.extend(core::iter::repeat_n(u16::from(b' '), fill));
                }
                out.extend(said.encode_utf16());
                if width < 0 {
                    out.extend(core::iter::repeat_n(u16::from(b' '), fill));
                }
            }
            b'C' => out.push(word as u16),
            _ => out.extend((0..).map(|n| get((word as *const u16).wrapping_add(n))).take_while(|&u| u != 0)),
        }
    }
    let end = form.len();
    plain(&form[from.min(end)..], &mut words_left, &mut out);
    put(words, words_left);
    out
}

extern "C" fn new_empty(_: Id, _: Sel) -> Id {
    from_units(Vec::new())
}
extern "C" fn new_text(_: Id, _: Sel, from: Id) -> Id {
    from_units(units(from))
}
extern "C" fn new_utf8(_: Id, _: Sel, from: *const u8) -> Id {
    if from.is_null() {
        return null_mut();
    }
    core::str::from_utf8(raw::text(from)).map_or(null_mut(), make)
}
extern "C" fn new_characters(_: Id, _: Sel, at: *const u16, count: usize) -> Id {
    from_units((0..count).map(|n| get(at.wrapping_add(n))).collect())
}
extern "C" fn encoding(_: Id, _: Sel) -> usize {
    4
}

// What is asked.

extern "C" fn length(object: Id, _: Sel) -> usize {
    if is_own(object) { kept::<Text>(object).0.borrow().len() } else { units(object).len() }
}
extern "C" fn character(object: Id, name: Sel, at: usize) -> u16 {
    let found = if is_own(object) { kept::<Text>(object).0.borrow().get(at).copied() } else { units(object).get(at).copied() };
    found.unwrap_or_else(|| out_of_bounds(object, name, at, length(object, name)))
}
extern "C" fn characters_in(object: Id, name: Sel, to: *mut u16, range: Range) {
    for (n, &unit) in checked(object, name, range)[range.all()].iter().enumerate() {
        put(to.wrapping_add(n), unit);
    }
}
extern "C" fn characters(object: Id, name: Sel, to: *mut u16) {
    characters_in(object, name, to, Range { at: 0, count: length(object, name) });
}
/// Bytes that are there as long as the pool.
fn passing(mut bytes: Vec<u8>) -> *const u8 {
    bytes.push(0);
    list::pointer(list::data(bytes))
}
extern "C" fn utf8(object: Id, _: Sel) -> *const u8 {
    passing(shown(object).into_bytes())
}
extern "C" fn c_text(object: Id, _: Sel, encoding: usize) -> *const u8 {
    write_bytes(&units(object), encoding as u32).map_or(core::ptr::null(), passing)
}
extern "C" fn hash(object: Id, _: Sel) -> usize {
    hash_of(units(object).into_iter())
}
pub fn hash_of(units: impl Iterator<Item = u16>) -> usize {
    units.fold(0x811c_9dc5, |sum: usize, unit| (sum ^ usize::from(unit)).wrapping_mul(0x0100_0000_01b3))
}
extern "C" fn is_equal(object: Id, _: Sel, other: Id) -> bool {
    object == other || objc::is_kind(other, objc::class("NSString")) && units(object) == units(other)
}
fn loosely(units: &[u16]) -> Vec<u16> {
    String::from_utf16_lossy(units).chars().flat_map(char::to_lowercase).collect::<String>().encode_utf16().collect()
}
fn order(a: &[u16], b: &[u16]) -> isize {
    a.cmp(b) as isize
}
extern "C" fn compare(object: Id, _: Sel, other: Id) -> isize {
    order(&units(object), &units(other))
}
extern "C" fn compare_loosely(object: Id, _: Sel, other: Id) -> isize {
    order(&loosely(&units(object)), &loosely(&units(other)))
}
/// Numbers in a text by how large they are.
fn in_numbers(units: &[u16]) -> Vec<(u16, u64)> {
    let mut out: Vec<(u16, u64)> = Vec::new();
    for &unit in units {
        let digit = u64::from(unit.wrapping_sub(b'0'.into()));
        match out.last_mut() {
            Some((0x30, sum)) if digit < 10 => *sum = sum.saturating_mul(10).saturating_add(digit),
            _ if digit < 10 => out.push((0x30, digit)),
            _ => out.push((unit, 0)),
        }
    }
    out
}
extern "C" fn compare_as(object: Id, _: Sel, other: Id, how: usize) -> isize {
    let (mut a, mut b) = (units(object), units(other));
    if how & LOOSELY != 0 {
        (a, b) = (loosely(&a), loosely(&b));
    }
    if how & 64 != 0 { in_numbers(&a).cmp(&in_numbers(&b)) as isize } else { order(&a, &b) }
}

// Parts.

extern "C" fn copy(object: Id, _: Sel, _: usize) -> Id {
    owned(units(object))
}
extern "C" fn mutable_copy(object: Id, _: Sel, _: usize) -> Id {
    owned(units(object))
}
extern "C" fn append(object: Id, _: Sel, other: Id) -> Id {
    from_units([units(object), units(other)].concat())
}
extern "C" fn from(object: Id, name: Sel, at: usize) -> Id {
    from_units(checked(object, name, Range { at, count: 0 }).split_off(at))
}
extern "C" fn to(object: Id, name: Sel, at: usize) -> Id {
    let mut all = checked(object, name, Range { at, count: 0 });
    all.truncate(at);
    from_units(all)
}
extern "C" fn within(object: Id, name: Sel, range: Range) -> Id {
    from_units(checked(object, name, range)[range.all()].to_vec())
}

const LOOSELY: usize = 1;
const BACKWARDS: usize = 4;
const ANCHORED: usize = 8;
const PATTERN: usize = 1024;
fn what_as_text(what: &[u16]) -> String {
    String::from_utf16_lossy(what)
}
/// Whether two units are the same, or with 1 in `how` as good as.
pub fn alike_units(a: u16, b: u16, how: usize) -> bool {
    a == b || how & LOOSELY != 0 && low(a) == low(b)
}
/// Where `what` is in `all`, within `range`.
fn position(all: &[u16], what: &[u16], how: usize, range: Range) -> Option<Range> {
    let (all_low, what_low);
    let (all, what) = if how & LOOSELY != 0 && how & PATTERN == 0 {
        // Only letters that stay as long as they were can be found so.
        all_low = all.iter().map(|&unit| low(unit)).collect::<Vec<_>>();
        what_low = what.iter().map(|&unit| low(unit)).collect::<Vec<_>>();
        (&all_low[..], &what_low[..])
    } else {
        (all, what)
    };
    if how & PATTERN != 0 {
        return super::pattern::first(&what_as_text(what), all, how, range);
    }
    let part = all.get(range.all())?;
    if what.is_empty() || what.len() > part.len() {
        return None;
    }
    let last = part.len() - what.len();
    let is = |&at: &usize| part[at..].starts_with(what);
    let found = match (how & ANCHORED != 0, how & BACKWARDS != 0) {
        (true, true) => Some(last).filter(is),
        (true, false) => Some(0).filter(is),
        (false, true) => (0..=last).rev().find(is),
        (false, false) => (0..=last).find(is),
    };
    found.map(|at| Range { at: at + range.at, count: what.len() })
}
fn low(unit: u16) -> u16 {
    let Some(letter) = char::from_u32(unit.into()) else { return unit };
    let mut low = letter.to_lowercase();
    match (low.next(), low.next()) {
        (Some(one), None) => u16::try_from(u32::from(one)).unwrap_or(unit),
        _ => unit,
    }
}
const NOWHERE: Range = Range { at: NOT_FOUND, count: 0 };
extern "C" fn find_in(object: Id, _: Sel, what: Id, how: usize, range: Range) -> Range {
    position(&units(object), &units(what), how, range).unwrap_or(NOWHERE)
}
pub fn place(object: Id, what: Id, how: usize, range: Range) -> Option<Range> {
    position(&units(object), &units(what), how, range)
}
/// Without options the last word is whatever was there, so the name tells.
extern "C" fn find(object: Id, name: Sel, what: Id, how: usize) -> Range {
    let how = if raw::text(name).ends_with(b"options:") { how } else { 0 };
    let all = units(object);
    position(&all, &units(what), how, Range { at: 0, count: all.len() }).unwrap_or(NOWHERE)
}
extern "C" fn contains(object: Id, _: Sel, what: Id) -> bool {
    let all = units(object);
    position(&all, &units(what), 0, Range { at: 0, count: all.len() }).is_some()
}
extern "C" fn contains_loosely(object: Id, _: Sel, what: Id) -> bool {
    let all = units(object);
    position(&all, &units(what), LOOSELY, Range { at: 0, count: all.len() }).is_some()
}
extern "C" fn has_prefix(object: Id, _: Sel, what: Id) -> bool {
    units(object).starts_with(&units(what))
}
extern "C" fn has_suffix(object: Id, _: Sel, what: Id) -> bool {
    units(object).ends_with(&units(what))
}
extern "C" fn split(object: Id, _: Sel, by: Id) -> Id {
    let parts: Vec<Id> = shown(object).split(&*shown(by)).map(make).collect();
    list::make(&parts)
}
extern "C" fn upper(object: Id, _: Sel) -> Id {
    make(&shown(object).to_uppercase())
}
extern "C" fn lower(object: Id, _: Sel) -> Id {
    make(&shown(object).to_lowercase())
}
extern "C" fn capitalized(object: Id, _: Sel) -> Id {
    let mut inside = false;
    let mut out = String::new();
    for letter in shown(object).chars() {
        if inside { out.extend(letter.to_lowercase()) } else { out.extend(letter.to_uppercase()) }
        inside = letter.is_alphanumeric() || letter == '\'';
    }
    make(&out)
}
extern "C" fn padded(object: Id, _: Sel, count: usize, with: Id, from: usize) -> Id {
    let (mut all, with) = (units(object), units(with));
    let had = all.len();
    all.truncate(count);
    if count > had && !with.is_empty() {
        all.extend(with.iter().cycle().skip(from).take(count - had));
    }
    from_units(all)
}
extern "C" fn composed(object: Id, name: Sel, at: usize) -> Range {
    let all = checked(object, name, Range { at, count: 1 });
    let end = wolfos_cocoa::letters::letter_after(&all, at).unwrap_or(all.len());
    let from = wolfos_cocoa::letters::letter_before(&all, end).unwrap_or(0);
    Range { at: from, count: end - from }
}

// Numbers at the begin of a text.

fn number(object: Id) -> f64 {
    let text = [shown(object).trim_start().as_bytes(), b"\0"].concat();
    crate::string::strtod(text.as_ptr(), null_mut())
}
fn whole(object: Id) -> i64 {
    let text = shown(object);
    let text = text.trim_start();
    let (minus, digits) = text.strip_prefix('-').map_or((false, text.strip_prefix('+').unwrap_or(text)), |rest| (true, rest));
    let sum = digits.bytes().take_while(u8::is_ascii_digit).fold(0i64, |sum, digit| sum.saturating_mul(10).saturating_add((digit - b'0').into()));
    if minus { -sum } else { sum }
}
extern "C" fn int_value(object: Id, _: Sel) -> i32 {
    whole(object).clamp(i32::MIN.into(), i32::MAX.into()) as i32
}
extern "C" fn long_value(object: Id, _: Sel) -> i64 {
    whole(object)
}
extern "C" fn double_value(object: Id, _: Sel) -> f64 {
    number(object)
}
extern "C" fn float_value(object: Id, _: Sel) -> f32 {
    number(object) as f32
}
extern "C" fn bool_value(object: Id, _: Sel) -> bool {
    let text = shown(object);
    let rest = text.trim_start().trim_start_matches(['+', '-']).trim_start_matches('0');
    rest.starts_with(['Y', 'y', 'T', 't', '1', '2', '3', '4', '5', '6', '7', '8', '9'])
}

// Changing.

extern "C" fn replaced(object: Id, _: Sel, what: Id, by: Id) -> Id {
    let what = shown(what);
    if what.is_empty() { from_units(units(object)) } else { make(&shown(object).replace(&*what, &shown(by))) }
}
extern "C" fn replaced_in(object: Id, name: Sel, range: Range, by: Id) -> Id {
    let mut all = checked(object, name, range);
    all.splice(range.all(), units(by));
    from_units(all)
}
/// How many letters it has, whoever keeps them.
fn many(object: Id) -> usize {
    if is_own(object) { kept::<Text>(object).0.borrow().len() } else { send!(object, "length"; usize) }
}
/// Every change comes here. A text of the program's own kind has the one message for
/// it that every such class has.
fn change(object: Id, range: Range, by: Vec<u16>) {
    if is_own(object) {
        kept::<Text>(object).0.borrow_mut().splice(range.all(), by);
    } else {
        send!(object, "replaceCharactersInRange:withString:", range, from_units(by); ());
    }
}
extern "C" fn add(object: Id, _: Sel, other: Id) {
    change(object, Range { at: many(object), count: 0 }, units(other));
}
extern "C" fn set(object: Id, _: Sel, other: Id) {
    change(object, Range { at: 0, count: many(object) }, units(other));
}
extern "C" fn insert(object: Id, name: Sel, other: Id, at: usize) {
    replace(object, name, Range { at, count: 0 }, other);
}
extern "C" fn delete(object: Id, name: Sel, range: Range) {
    replace(object, name, range, null_mut());
}
extern "C" fn replace(object: Id, name: Sel, range: Range, by: Id) {
    checked(object, name, range);
    if !is_own(object) && name == sel!("replaceCharactersInRange:withString:") {
        raise("NSInvalidArgumentException", &format!("*** -{} only defined for abstract class.  Define -[{} {0}]!", objc::shown(name), objc::class_name(objc::class_of(object))));
    }
    change(object, range, units(by));
}
extern "C" fn replace_all(object: Id, name: Sel, what: Id, by: Id, how: usize, range: Range) -> usize {
    let mut all = checked(object, name, range);
    let (what, by) = (units(what), units(by));
    let (mut left, mut count) = (Range { at: range.at, count: range.count }, 0);
    while let Some(found) = position(&all, &what, how & !BACKWARDS, left) {
        all.splice(found.all(), by.iter().copied());
        let next = found.at + by.len();
        left = Range { at: next, count: left.end() + by.len() - what.len() - next };
        count += 1;
    }
    if count > 0 {
        change(object, Range { at: 0, count: many(object) }, all);
    }
    count
}

// Paths.

fn cut(path: &str) -> &str {
    let short = path.trim_end_matches('/');
    if short.is_empty() && !path.is_empty() { "/" } else { short }
}
fn last(path: &str) -> &str {
    let path = cut(path);
    if path == "/" { path } else { path.rsplit('/').next().unwrap_or(path) }
}
/// Where a name's extension begins: its point.
fn point(path: &str) -> Option<usize> {
    let name = last(path);
    let at = name.rfind('.').filter(|&at| at != 0 && at + 1 < name.len())?;
    Some(cut(path).len() - name.len() + at)
}
extern "C" fn last_part(object: Id, _: Sel) -> Id {
    make(last(&shown(object)))
}
extern "C" fn extension(object: Id, _: Sel) -> Id {
    let path = shown(object);
    make(point(&path).map_or("", |at| &cut(&path)[at + 1..]))
}
extern "C" fn without_extension(object: Id, _: Sel) -> Id {
    let path = shown(object);
    make(point(&path).map_or(cut(&path), |at| &path[..at]))
}
extern "C" fn folder(object: Id, _: Sel) -> Id {
    let path = shown(object);
    let path = cut(&path);
    make(path.rsplit_once('/').map_or(if path == "/" { "/" } else { "" }, |(folder, _)| if folder.is_empty() { "/" } else { folder }))
}
extern "C" fn with_part(object: Id, _: Sel, part: Id) -> Id {
    let (path, part) = (shown(object), shown(part));
    let path = cut(&path);
    make(&if path.is_empty() { part } else { format!("{}/{}", path.trim_end_matches('/'), cut(&part).trim_start_matches('/')) })
}
extern "C" fn with_extension(object: Id, _: Sel, end: Id) -> Id {
    make(&format!("{}.{}", cut(&shown(object)), shown(end)))
}
pub fn home() -> String {
    let at = crate::process::getenv(c"HOME".as_ptr().cast());
    if at.is_null() { "/".into() } else { String::from_utf8_lossy(raw::text(at)).into_owned() }
}
extern "C" fn block_home(object: Id, _: Sel) -> Id {
    let path = shown(object);
    match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => make(&format!("{}{rest}", home().trim_end_matches('/'))),
        _ => make(cut(&path)),
    }
}
extern "C" fn standard(object: Id, name: Sel) -> Id {
    make(&wolfos_macho::places::plain(&shown(block_home(object, name))))
}
extern "C" fn is_absolute(object: Id, _: Sel) -> bool {
    shown(object).starts_with(['/', '~'])
}
extern "C" fn parts(object: Id, _: Sel) -> Id {
    let path = shown(object);
    let mut all = Vec::new();
    if path.starts_with('/') {
        all.push(make("/"));
    }
    all.extend(path.split('/').filter(|part| !part.is_empty()).map(make));
    list::make(&all)
}
extern "C" fn joined_path(_: Id, _: Sel, parts: Id) -> Id {
    let all: Vec<String> = list::items(parts).into_iter().map(shown).collect();
    make(&all.join("/").replace("//", "/"))
}

// Bytes and files.

extern "C" fn data(object: Id, _: Sel, encoding: usize) -> Id {
    write_bytes(&units(object), encoding as u32).map_or(null_mut(), list::data)
}
extern "C" fn bytes_length(object: Id, _: Sel, encoding: usize) -> usize {
    write_bytes(&units(object), encoding as u32).map_or(0, |bytes| bytes.len())
}
extern "C" fn most_bytes(object: Id, _: Sel, _: usize) -> usize {
    units(object).len() * 3
}
extern "C" fn give(object: Id, _: Sel, to: *mut u8, most: usize, encoding: usize) -> bool {
    write_bytes(&units(object), encoding as u32).is_some_and(|bytes| bytes.len() < most && raw::give(to, most, &bytes))
}
extern "C" fn write(object: Id, _: Sel, path: Id, _: bool, encoding: usize, error: *mut Id) -> bool {
    let done = write_bytes(&units(object), encoding as u32).is_some_and(|bytes| list::write_file(&shown(path), &bytes));
    if !done {
        put_error(error, "NSCocoaErrorDomain", 512);
    }
    done
}
extern "C" fn read(_: Id, _: Sel, path: Id, encoding: usize, error: *mut Id) -> Id {
    match list::read_file(&shown(path)).and_then(|bytes| read_bytes(&bytes, encoding as u32)) {
        Some(units) => from_units(units),
        None => {
            put_error(error, "NSCocoaErrorDomain", 260);
            null_mut()
        }
    }
}

// Sets of characters.

struct Set {
    has: Cell<fn(char) -> bool>,
    or: RefCell<Vec<char>>,
    not: Cell<bool>,
    /// What was done to it since, one after the other.
    steps: RefCell<Vec<Step>>,
}
#[derive(Clone)]
enum Step {
    /// These are in it now, or no more.
    Letters(Vec<core::ops::Range<u32>>, bool),
    With(Id),
    Within(Id),
    Not,
}
impl Drop for Set {
    fn drop(&mut self) {
        for step in self.steps.get_mut() {
            if let Step::With(set) | Step::Within(set) = step {
                objc::release(*set);
            }
        }
    }
}
impl Default for Set {
    fn default() -> Self {
        Self { has: Cell::new(|_| false), or: RefCell::default(), not: Cell::new(false), steps: RefCell::default() }
    }
}
keeps!(Set);
pub fn in_set(set: Id, letter: char) -> bool {
    let set = kept::<Set>(set);
    let first = (set.has.get()(letter) || set.or.borrow().contains(&letter)) != set.not.get();
    set.steps.borrow().iter().fold(first, |is, step| match step {
        Step::Letters(all, now) => if all.iter().any(|range| range.contains(&(letter as u32))) { *now } else { is },
        Step::With(other) => is || in_set(*other, letter),
        Step::Within(other) => is && in_set(*other, letter),
        Step::Not => !is,
    })
}
fn new_set(has: fn(char) -> bool, or: Vec<char>, not: bool) -> Id {
    let new = objc::create(objc::class("NSCharacterSet"), 0);
    let kept = kept::<Set>(new);
    kept.has.set(has);
    *kept.or.borrow_mut() = or;
    kept.not.set(not);
    objc::autorelease(new)
}
/// One with all of these.
pub fn set_of_ranges(ranges: &[Range]) -> Id {
    let new = new_set(|_| false, Vec::new(), false);
    kept::<Set>(new).steps.borrow_mut().push(Step::Letters(ranges.iter().map(|range| range.at as u32..(range.at + range.count) as u32).collect(), true));
    new
}
extern "C" fn is_member(set: Id, _: Sel, unit: u16) -> bool {
    char::from_u32(unit.into()).is_some_and(|letter| in_set(set, letter))
}
extern "C" fn inverted(set: Id, _: Sel) -> Id {
    let new = set_copy(set, core::ptr::null(), 0);
    kept::<Set>(new).steps.borrow_mut().push(Step::Not);
    objc::autorelease(new)
}
fn copy_set(set: Id, class: &str) -> Id {
    let (new, from) = (objc::create(objc::class(class), 0), kept::<Set>(set));
    let to = kept::<Set>(new);
    to.has.set(from.has.get());
    to.or.borrow_mut().clone_from(&from.or.borrow());
    to.not.set(from.not.get());
    for step in &*from.steps.borrow() {
        if let Step::With(set) | Step::Within(set) = step {
            objc::retain(*set);
        }
        to.steps.borrow_mut().push(step.clone());
    }
    new
}
// The same by the class of those that can be changed.
extern "C" fn set_to_change(_: Id, name: Sel) -> Id {
    objc::autorelease(copy_set(objc::ask(objc::class("NSCharacterSet").cast(), name), "NSMutableCharacterSet"))
}
extern "C" fn set_to_change_of(_: Id, _: Sel, text: Id) -> Id {
    objc::autorelease(copy_set(send!(objc::class("NSCharacterSet").cast(), "characterSetWithCharactersInString:", text), "NSMutableCharacterSet"))
}
extern "C" fn set_to_change_of_range(_: Id, _: Sel, range: Range) -> Id {
    objc::autorelease(copy_set(send!(objc::class("NSCharacterSet").cast(), "characterSetWithRange:", range), "NSMutableCharacterSet"))
}
extern "C" fn set_copy(set: Id, _: Sel, _: usize) -> Id {
    copy_set(set, "NSCharacterSet")
}
extern "C" fn set_mutable_copy(set: Id, _: Sel, _: usize) -> Id {
    copy_set(set, "NSMutableCharacterSet")
}
extern "C" fn is_long_member(set: Id, _: Sel, letter: u32) -> bool {
    char::from_u32(letter).is_some_and(|letter| in_set(set, letter))
}
extern "C" fn has_all_of(set: Id, _: Sel, other: Id) -> bool {
    ('\0'..=char::MAX).all(|letter| !in_set(other, letter) || in_set(set, letter))
}
/// A bit for each of the first plane.
extern "C" fn set_bits(set: Id, _: Sel) -> Id {
    let mut bits = alloc::vec![0u8; 8192];
    for letter in ('\0'..='\u{ffff}').filter(|&letter| in_set(set, letter)) {
        bits[letter as usize / 8] |= 1 << (letter as u32 % 8);
    }
    list::data(bits)
}
fn step(set: Id, step: Step) {
    kept::<Set>(set).steps.borrow_mut().push(step);
}
fn letters_in(range: Range) -> Step {
    let at = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    Step::Letters([at(range.at)..at(range.end())].into(), true)
}
fn letters_of(text: Id, now: bool) -> Step {
    Step::Letters(shown(text).chars().map(|letter| letter as u32..letter as u32 + 1).collect(), now)
}
extern "C" fn set_of_range(_: Id, _: Sel, range: Range) -> Id {
    let new = new_set(|_| false, Vec::new(), false);
    step(new, letters_in(range));
    new
}
extern "C" fn set_add_range(set: Id, _: Sel, range: Range) {
    step(set, letters_in(range));
}
extern "C" fn set_remove_range(set: Id, _: Sel, range: Range) {
    if let Step::Letters(all, _) = letters_in(range) {
        step(set, Step::Letters(all, false));
    }
}
extern "C" fn set_add_text(set: Id, _: Sel, text: Id) {
    step(set, letters_of(text, true));
}
extern "C" fn set_remove_text(set: Id, _: Sel, text: Id) {
    step(set, letters_of(text, false));
}
// The other as it is now: it may change later.
extern "C" fn set_unite(set: Id, name: Sel, other: Id) {
    step(set, Step::With(set_copy(other, name, 0)));
}
extern "C" fn set_meet(set: Id, name: Sel, other: Id) {
    step(set, Step::Within(set_copy(other, name, 0)));
}
extern "C" fn set_invert(set: Id, _: Sel) {
    step(set, Step::Not);
}
extern "C" fn set_empty(class: Id, _: Sel) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "init"))
}
macro_rules! sets {
    ($($name:ident $has:expr;)*) => {$(
        extern "C" fn $name(_: Id, _: Sel) -> Id {
            new_set($has, Vec::new(), false)
        }
    )*};
}
sets! {
    set_white |c| c == '\t' || c.is_whitespace() && !matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
    set_white_lines char::is_whitespace;
    set_lines |c| matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
    set_digits |c| c.is_numeric() && c.to_digit(10).is_some();
    set_letters char::is_alphabetic;
    set_both char::is_alphanumeric;
    set_marks |c| c.is_ascii_punctuation() && !"$+<=>^`|~".contains(c) || matches!(c, '\u{2010}'..='\u{2027}');
    set_upper char::is_uppercase;
    set_lower char::is_lowercase;
    set_controls |c| c.is_control() || matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2064}' | '\u{feff}');
    set_symbols |c| "$+<=>^`|~¢£¤¥¦¨©¬®¯°±´¸×÷".contains(c) || matches!(c, '\u{20a0}'..='\u{20bf}' | '\u{2100}'..='\u{214f}' | '\u{2190}'..='\u{23ff}' | '\u{2500}'..='\u{27bf}');
    set_illegal |c| matches!(c as u32 & 0xffff, 0xfffe | 0xffff) || matches!(c, '\u{fdd0}'..='\u{fdef}');
    set_joining |c| wolfos_cocoa::letters::joins(c);
    set_in_parts |c| wolfos_cocoa::letters::has_parts(c);
    set_titles |c| matches!(c, 'ǅ' | 'ǈ' | 'ǋ' | 'ǲ' | '\u{1f88}'..='\u{1f8f}' | '\u{1f98}'..='\u{1f9f}' | '\u{1fa8}'..='\u{1faf}' | '\u{1fbc}' | '\u{1fcc}' | '\u{1ffc}');
}
extern "C" fn set_of(_: Id, _: Sel, text: Id) -> Id {
    new_set(|_| false, shown(text).chars().collect(), false)
}
fn letters_with(units: &[u16], from: usize) -> Vec<(usize, char)> {
    let mut at = from;
    char::decode_utf16(units.iter().copied()).map(|letter| {
        let letter = letter.unwrap_or('\u{fffd}');
        let here = at;
        at += letter.len_utf16();
        (here, letter)
    }).collect()
}
extern "C" fn find_of(object: Id, name: Sel, set: Id) -> Range {
    find_of_as(object, name, set, 0)
}
extern "C" fn find_of_as(object: Id, name: Sel, set: Id, how: usize) -> Range {
    find_of_in(object, name, set, how, Range { at: 0, count: units(object).len() })
}
extern "C" fn find_of_in(object: Id, name: Sel, set: Id, how: usize, range: Range) -> Range {
    let all = letters_with(&checked(object, name, range)[range.all()], range.at);
    let is = |one: &&(usize, char)| in_set(set, one.1);
    // 4: from the end.
    let found = if how & 4 != 0 { all.iter().rev().find(is) } else { all.iter().find(is) };
    found.map_or(Range { at: super::NOT_FOUND, count: 0 }, |one| Range { at: one.0, count: one.1.len_utf16() })
}
extern "C" fn split_at(object: Id, _: Sel, set: Id) -> Id {
    let all: Vec<Id> = shown(object).split(|letter| in_set(set, letter)).map(make).collect();
    list::make(&all)
}
/// As many whole letters as fit.
#[allow(clippy::too_many_arguments)] // Apple's method has as many.
extern "C" fn give_bytes(object: Id, name: Sel, to: *mut u8, most: usize, used: *mut usize, encoding: usize, _: usize, range: Range, left: *mut Range) -> bool {
    let all = checked(object, name, range);
    let (mut count, mut end) = (0, range.at);
    for (at, letter) in letters_with(&all[range.all()], range.at) {
        let next = at + letter.len_utf16();
        let Some(bytes) = write_bytes(&all[at..next], encoding as u32).filter(|bytes| count + bytes.len() <= most) else { break };
        if !to.is_null() {
            raw::room(to.wrapping_add(count), bytes.len()).copy_from_slice(&bytes);
        }
        count += bytes.len();
        end = next;
    }
    raw::maybe(used, count);
    raw::maybe(left, Range { at: end, count: range.end() - end });
    end > range.at || range.count == 0
}
extern "C" fn composed_whole(object: Id, _: Sel) -> Id {
    make(&wolfos_cocoa::letters::normal(&shown(object), true))
}
extern "C" fn plain_whole(object: Id, _: Sel) -> Id {
    make(&wolfos_cocoa::letters::normal(&wolfos_cocoa::letters::plain(&shown(object)), true))
}
extern "C" fn plain_apart(object: Id, _: Sel) -> Id {
    make(&wolfos_cocoa::letters::normal(&wolfos_cocoa::letters::plain(&shown(object)), false))
}
extern "C" fn taken_apart(object: Id, _: Sel) -> Id {
    make(&wolfos_cocoa::letters::normal(&shown(object), false))
}
/// Those that `read_bytes` knows, and a zero.
extern "C" fn encodings(_: Id, _: Sel) -> *const usize {
    static ALL: [usize; 8] = [1, 4, 5, 12, 10, 0x9400_0100, 0x9000_0100, 0];
    ALL.as_ptr()
}
extern "C" fn trimmed(object: Id, _: Sel, set: Id) -> Id {
    make(shown(object).trim_matches(|letter| in_set(set, letter)))
}

// `CFString`.

extern "C" fn cf_from_c(_: Id, from: *const u8, encoding: u32) -> Id {
    read_bytes(raw::text(from), encoding).map_or(null_mut(), owned)
}
extern "C" fn cf_from_characters(_: Id, at: *const u16, count: isize) -> Id {
    owned((0..count.max(0) as usize).map(|n| get(at.wrapping_add(n))).collect())
}
/// It is copied all the same; the program's own memory is given back if it says how.
extern "C" fn cf_from_characters_taken(all: Id, at: *mut u16, count: isize, end: Id) -> Id {
    let new = cf_from_characters(all, at, count);
    if end.is_null() {
        crate::memory::free(at.cast());
    }
    new
}
extern "C" fn cf_from_bytes(_: Id, at: *const u8, count: isize, encoding: u32, _: bool) -> Id {
    read_bytes(raw::bytes(at, count.max(0) as usize), encoding).map_or(null_mut(), owned)
}
extern "C" fn cf_format_words(_: Id, _: Id, form: Id, words: *mut Rest) -> Id {
    owned(made(form, words))
}
extern "C" fn cf_add_format_words(to: Id, _: Id, form: Id, words: *mut Rest) {
    let new = made(form, words);
    kept::<Text>(to).0.borrow_mut().extend(new);
}
extern "C" fn cf_copy(_: Id, text: Id) -> Id {
    owned(units(text))
}
extern "C" fn cf_new(_: Id, _: isize) -> Id {
    owned(Vec::new())
}
extern "C" fn cf_mutable_copy(_: Id, _: isize, text: Id) -> Id {
    owned(units(text))
}
extern "C" fn cf_add(to: Id, text: Id) {
    add(to, core::ptr::null(), text);
}
extern "C" fn cf_length(text: Id) -> isize {
    units(text).len() as isize
}
extern "C" fn cf_character(text: Id, at: isize) -> u16 {
    send!(text, "characterAtIndex:", at as usize; u16)
}
extern "C" fn cf_characters(text: Id, range: Range, to: *mut u16) {
    send!(text, "getCharacters:range:", to, range; ());
}
/// Only what lies there as it is wanted has an address: such as the compiler made.
extern "C" fn cf_pointer(text: Id, encoding: u32) -> *const u8 {
    if objc::class_of(text) != objc::class("__NSCFConstantString") || !matches!(encoding, 0 | 0x600 | 0x201 | 0x800_0100) {
        return core::ptr::null();
    }
    let it: Constant = get(text.cast());
    if it.flags & WIDE == 0 { it.at } else { core::ptr::null() }
}
extern "C" fn cf_give(text: Id, to: *mut u8, size: isize, encoding: u32) -> bool {
    write_bytes(&units(text), encoding).is_some_and(|bytes| (bytes.len() as isize) < size && raw::give(to, size as usize, &bytes))
}
/// The bytes of a part: how many characters there was room for.
#[allow(clippy::too_many_arguments)] // Apple's function has as many.
extern "C" fn cf_bytes(text: Id, range: Range, encoding: u32, lost: u8, _: bool, to: *mut u8, most: isize, used: *mut isize) -> isize {
    let all = units(text);
    let Some(part) = all.get(range.all()) else { return 0 };
    let (mut done, mut count) = (Vec::new(), 0);
    while count < part.len() {
        let many = if (0xd800..0xdc00).contains(&part[count]) && count + 1 < part.len() { 2 } else { 1 };
        let Some(bytes) = write_bytes(&part[count..count + many], encoding).or_else(|| (lost != 0).then(|| vec![lost])) else { break };
        if !to.is_null() && done.len() + bytes.len() > most.max(0) as usize {
            break;
        }
        done.extend(bytes);
        count += many;
    }
    if !to.is_null() {
        room(to, done.len()).copy_from_slice(&done);
    }
    maybe(used, done.len() as isize);
    count as isize
}
extern "C" fn cf_find(text: Id, what: Id, how: usize) -> Range {
    let all = units(text);
    // Nothing is found at -1.
    position(&all, &units(what), how, Range { at: 0, count: all.len() }).unwrap_or(Range { at: usize::MAX, count: 0 })
}
extern "C" fn cf_find_in(text: Id, what: Id, range: Range, how: usize, to: *mut Range) -> bool {
    let found = position(&units(text), &units(what), how, range);
    if let Some(found) = found {
        maybe(to, found);
    }
    found.is_some()
}
extern "C" fn cf_compare(a: Id, b: Id, how: usize) -> isize {
    compare_as(a, core::ptr::null(), b, how)
}
extern "C" fn cf_composed(text: Id, at: isize) -> Range {
    send!(text, "rangeOfComposedCharacterSequenceAtIndex:", at as usize; Range)
}
extern "C" fn cf_most(count: isize, encoding: u32) -> isize {
    count * if matches!(encoding, 0x600 | 0x201 | 0x500 | 0) { 1 } else { 3 }
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "___CFConstantStringClassReference" => objc::class("__NSCFConstantString").cast_const().cast(),
        "_CFStringCreateWithCString" => cf_from_c as *const (),
        "_CFStringCreateWithCharacters" => cf_from_characters as *const (),
        "_CFStringCreateWithCharactersNoCopy" => cf_from_characters_taken as *const (),
        "_CFStringCreateWithBytes" => cf_from_bytes as *const (),
        "_CFStringCreateWithFormat" => cf_format as *const (),
        "_CFStringAppendFormat" => cf_add_format as *const (),
        "_CFStringCreateCopy" => cf_copy as *const (),
        "_CFStringCreateMutable" => cf_new as *const (),
        "_CFStringCreateMutableCopy" => cf_mutable_copy as *const (),
        "_CFStringAppend" => cf_add as *const (),
        "_CFStringGetLength" => cf_length as *const (),
        "_CFStringGetCharacterAtIndex" => cf_character as *const (),
        "_CFStringGetCharacters" => cf_characters as *const (),
        "_CFStringGetCStringPtr" => cf_pointer as *const (),
        "_CFStringGetCString" => cf_give as *const (),
        "_CFStringGetBytes" => cf_bytes as *const (),
        "_CFStringGetMaximumSizeForEncoding" => cf_most as *const (),
        "_CFStringFind" => cf_find as *const (),
        "_CFStringFindWithOptions" => cf_find_in as *const (),
        "_CFStringCompare" => cf_compare as *const (),
        "_CFStringGetRangeOfComposedCharactersAtIndex" => cf_composed as *const (),
        _ => return super::sets::find_name(name),
    })
}
