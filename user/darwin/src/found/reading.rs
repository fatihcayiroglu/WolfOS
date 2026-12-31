//! Reading texts and bytes: `NSScanner`, `NSJSONSerialization`, and what `NSString` and
//! `NSData` do besides, as Swift's own library asks it of them (ADR-0584).

use alloc::{string::String, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use wolfos_cocoa::{letters, reading};
use wolfos_macho::{
    base64,
    json::{self, Value},
};

use super::{Held, NOT_FOUND, Range, files, list, number, pattern, put_error, table, text};
use crate::{
    block,
    objc::{self, Does, Id, Own, Sel, does, keeping, keeps, kept, send},
    raw::{get, maybe},
    stdio::Rest,
};

#[derive(Default)]
struct Scanner {
    text: Held,
    units: RefCell<Vec<u16>>,
    at: Cell<usize>,
    /// What it goes over before what it looks for.
    skips: Held,
    exactly: Cell<bool>,
}
keeps!(Scanner);

pub const CLASSES: &[Own] = &[
    Own { name: "NSScanner", parent: "NSObject", keeps: keeping::<Scanner>(), does: does! {
        "initWithString:" scan_init; "string" scan_text; "scanLocation" scan_at; "setScanLocation:" scan_set_at; "isAtEnd" scan_is_over; "charactersToBeSkipped" scan_skips; "setCharactersToBeSkipped:" scan_set_skips;
        "caseSensitive" scan_exactly; "setCaseSensitive:" scan_set_exactly; "setLocale:" super::ignore; "scanString:intoString:" scan_words; "scanUpToString:intoString:" scan_up_to;
        "scanCharactersFromSet:intoString:" scan_of; "scanUpToCharactersFromSet:intoString:" scan_not_of; "scanInt:" scan_int; "scanInteger:" scan_long; "scanLongLong:" scan_long; "scanUnsignedLongLong:" scan_unsigned;
        "scanDouble:" scan_double; "scanFloat:" scan_float; "scanHexInt:" scan_hex_int; "scanHexLongLong:" scan_hex_long; "copyWithZone:" scan_copy;
    }, class_does: does! { "scannerWithString:" scan_new; "localizedScannerWithString:" scan_new; } },
    Own { name: "NSJSONSerialization", parent: "NSObject", keeps: None, does: &[], class_does: does! {
        "JSONObjectWithData:options:error:" json_read; "dataWithJSONObject:options:error:" json_write; "isValidJSONObject:" json_is_right;
    } },
];
pub const ADDED: &[(&str, &[Does])] = &[
    ("NSString", does! {
        "initWithFormat:locale:arguments:" init_format; "initWithCharactersNoCopy:length:freeWhenDone:" init_taken; "initWithContentsOfFile:encoding:error:" init_file; "initWithContentsOfFile:usedEncoding:error:" init_file_as;
        "initWithContentsOfURL:encoding:error:" init_url; "initWithContentsOfURL:usedEncoding:error:" init_url_as; "writeToURL:atomically:encoding:error:" write_to;
        "canBeConvertedToEncoding:" can_be; "fastestEncoding" best; "smallestEncoding" best; "compare:options:range:" compare_part; "compare:options:range:locale:" compare_in; "rangeOfString:options:range:locale:" find_in;
        "commonPrefixWithString:options:" common; "stringByReplacingOccurrencesOfString:withString:options:range:" replaced; "stringByFoldingWithOptions:locale:" folded;
        "uppercaseStringWithLocale:" upper; "lowercaseStringWithLocale:" lower; "capitalizedStringWithLocale:" capital; "localizedCapitalizedString" capital_here;
        "localizedStandardContainsString:" has_standard; "localizedStandardRangeOfString:" find_standard; "rangeOfComposedCharacterSequencesForRange:" composed; "propertyListFromStringsFileFormat" as_table;
        "lineRangeForRange:" line_range; "paragraphRangeForRange:" paragraph_range; "getLineStart:end:contentsEnd:forRange:" line_ends; "getParagraphStart:end:contentsEnd:forRange:" paragraph_ends;
        "enumerateLinesUsingBlock:" each_line; "enumerateSubstringsInRange:options:usingBlock:" each_part; "stringByAddingPercentEscapesUsingEncoding:" escaped; "stringByReplacingPercentEscapesUsingEncoding:" unescaped;
        "stringByResolvingSymlinksInPath" real; "stringByAbbreviatingWithTildeInPath" short;
    }),
    ("NSMutableString", does! { "replaceOccurrencesOfString:withString:options:range:" replace; }),
    ("NSData", does! {
        "initWithBase64EncodedString:options:" init_letters; "initWithBase64EncodedData:options:" init_letter_bytes; "base64EncodedStringWithOptions:" as_letters; "base64EncodedDataWithOptions:" as_letter_bytes;
        "initWithContentsOfURL:" init_bytes; "initWithContentsOfURL:options:error:" init_bytes_as; "initWithContentsOfFile:options:error:" init_bytes_file; "writeToURL:options:error:" write_bytes; "writeToFile:options:error:" write_bytes_file;
        "writeToURL:atomically:" write_bytes_now; "rangeOfData:options:range:" find_bytes; "enumerateByteRangesUsingBlock:" each_bytes;
    }),
];

// Texts.

fn units(object: Id) -> Vec<u16> {
    text::units(object)
}
fn all_of(object: Id) -> Range {
    Range { at: 0, count: units(object).len() }
}
extern "C" fn init_format(object: Id, _: Sel, form: Id, _: Id, words: *mut Rest) -> Id {
    text::fill(object, units(text::format(form, words)))
}
extern "C" fn init_taken(object: Id, _: Sel, at: *mut u16, count: usize, free: bool) -> Id {
    let new = text::fill(object, (0..count).map(|n| get(at.wrapping_add(n))).collect());
    if free {
        crate::memory::free(at.cast());
    }
    new
}
/// The marks at its begin tell how it is written, and else it is UTF-8.
fn encoding_of(bytes: &[u8]) -> (usize, usize) {
    match bytes {
        [0xef, 0xbb, 0xbf, ..] => (4, 3),
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => (10, 0),
        _ => (4, 0),
    }
}
fn begin(object: Id, path: &str, encoding: Option<usize>, used: *mut usize, wrong: *mut Id) -> Id {
    let Some(bytes) = list::read_file(path) else {
        put_error(wrong, "NSCocoaErrorDomain", 260);
        objc::release(object);
        return null_mut();
    };
    let (found, marks) = encoding_of(&bytes);
    let encoding = encoding.unwrap_or(found);
    match text::read_bytes(&bytes[if encoding == 4 { marks } else { 0 }..], encoding as u32) {
        Some(units) => {
            maybe(used, encoding);
            text::fill(object, units)
        }
        None => {
            put_error(wrong, "NSCocoaErrorDomain", 261);
            objc::release(object);
            null_mut()
        }
    }
}
extern "C" fn init_file(object: Id, _: Sel, path: Id, encoding: usize, wrong: *mut Id) -> Id {
    begin(object, &text::shown(path), Some(encoding), null_mut(), wrong)
}
extern "C" fn init_file_as(object: Id, _: Sel, path: Id, used: *mut usize, wrong: *mut Id) -> Id {
    begin(object, &text::shown(path), None, used, wrong)
}
extern "C" fn init_url(object: Id, _: Sel, url: Id, encoding: usize, wrong: *mut Id) -> Id {
    begin(object, &files::path_of(url), Some(encoding), null_mut(), wrong)
}
extern "C" fn init_url_as(object: Id, _: Sel, url: Id, used: *mut usize, wrong: *mut Id) -> Id {
    begin(object, &files::path_of(url), None, used, wrong)
}
fn made(what: impl FnOnce(Id) -> Id) -> Id {
    let new = what(send!(objc::class("NSString").cast(), "alloc"));
    if new.is_null() { new } else { objc::autorelease(new) }
}
pub extern "C" fn new_url(_: Id, _: Sel, url: Id, encoding: usize, wrong: *mut Id) -> Id {
    made(|new| begin(new, &files::path_of(url), Some(encoding), null_mut(), wrong))
}
pub extern "C" fn new_url_as(_: Id, _: Sel, url: Id, used: *mut usize, wrong: *mut Id) -> Id {
    made(|new| begin(new, &files::path_of(url), None, used, wrong))
}
pub extern "C" fn new_file_as(_: Id, _: Sel, path: Id, used: *mut usize, wrong: *mut Id) -> Id {
    made(|new| begin(new, &text::shown(path), None, used, wrong))
}
extern "C" fn write_to(object: Id, _: Sel, url: Id, whole: bool, encoding: usize, wrong: *mut Id) -> bool {
    send!(object, "writeToFile:atomically:encoding:error:", send!(url, "path"), whole, encoding, wrong; bool)
}
extern "C" fn can_be(object: Id, _: Sel, encoding: usize) -> bool {
    text::write_bytes(&units(object), encoding as u32).is_some()
}
extern "C" fn best(object: Id, _: Sel) -> usize {
    if units(object).iter().all(|&unit| unit < 0x80) { 1 } else { 10 }
}
extern "C" fn compare_part(object: Id, name: Sel, other: Id, how: usize, range: Range) -> isize {
    compare_in(object, name, other, how, range, null_mut())
}
extern "C" fn compare_in(object: Id, _: Sel, other: Id, how: usize, range: Range, _: Id) -> isize {
    send!(send!(object, "substringWithRange:", range), "compare:options:", other, how; isize)
}
extern "C" fn find_in(object: Id, _: Sel, what: Id, how: usize, range: Range, _: Id) -> Range {
    text::place(object, what, how, range).unwrap_or(Range { at: NOT_FOUND, count: 0 })
}
extern "C" fn common(object: Id, _: Sel, other: Id, how: usize) -> Id {
    let (a, b) = (units(object), units(other));
    let same = |n: &usize| text::alike_units(a[*n], b[*n], how);
    let mut count = (0..a.len().min(b.len())).take_while(same).count();
    // Not between the two halves of one character.
    if count > 0 && (0xd800..0xdc00).contains(&a[count - 1]) {
        count -= 1;
    }
    text::from_units(a[..count].to_vec())
}
fn replace_in(object: Id, what: Id, by: Id, how: usize, range: Range) -> (Vec<u16>, usize) {
    let (all, by) = (units(object), units(by));
    let (mut out, mut at, mut count) = (all[..range.at].to_vec(), range.at, 0);
    let end = range.at + range.count;
    // Forwards, whatever is asked: it only tells which of two that overlap goes.
    while let Some(found) = text::place(object, what, how & !4, Range { at, count: end - at }) {
        out.extend(&all[at..found.at]);
        out.extend(&by);
        at = found.at + found.count;
        count += 1;
        if how & 8 != 0 {
            break;
        }
    }
    out.extend(&all[at..]);
    (out, count)
}
extern "C" fn replaced(object: Id, name: Sel, what: Id, by: Id, how: usize, range: Range) -> Id {
    text::checked(object, name, range);
    if how & 1024 != 0 {
        return pattern::replaced(what, how, object, range, by).map_or(object, |new| text::from_units(new.0));
    }
    text::from_units(replace_in(object, what, by, how, range).0)
}
extern "C" fn replace(object: Id, name: Sel, what: Id, by: Id, how: usize, range: Range) -> usize {
    text::checked(object, name, range);
    let (new, count) = if how & 1024 != 0 {
        pattern::replaced(what, how, object, range, by).unwrap_or_default()
    } else {
        replace_in(object, what, by, how, range)
    };
    if count != 0 {
        send!(object, "setString:", text::from_units(new); ());
    }
    count
}
/// 1: small and big letters are the same, 128: without marks, 256: wide ones are as others.
extern "C" fn folded(object: Id, _: Sel, how: usize, _: Id) -> Id {
    let mut all = text::shown(object);
    if how & 256 != 0 {
        all = all.chars().map(|ch| if ('\u{ff01}'..='\u{ff5e}').contains(&ch) { char::from_u32(ch as u32 - 0xfee0).unwrap_or(ch) } else if ch == '\u{3000}' { ' ' } else { ch }).collect();
    }
    if how & 128 != 0 {
        all = letters::normal(&letters::normal(&all, false).chars().filter(|&ch| !letters::joins(ch)).collect::<String>(), true);
    }
    if how & 1 != 0 {
        all = all.to_lowercase();
    }
    text::make(&all)
}
extern "C" fn upper(object: Id, _: Sel, _: Id) -> Id {
    send!(object, "uppercaseString")
}
extern "C" fn lower(object: Id, _: Sel, _: Id) -> Id {
    send!(object, "lowercaseString")
}
extern "C" fn capital(object: Id, _: Sel, _: Id) -> Id {
    send!(object, "capitalizedString")
}
extern "C" fn capital_here(object: Id, _: Sel) -> Id {
    send!(object, "capitalizedString")
}
extern "C" fn find_standard(object: Id, name: Sel, what: Id) -> Range {
    let what = folded(what, name, 129, null_mut());
    let exact = text::place(object, what, 1, all_of(object));
    if let Some(found) = exact {
        return found;
    }
    // Marks aside: letter by letter, so that the place is that in the text itself.
    let (all, what) = (units(object), text::shown(what));
    let plain: Vec<(usize, usize, String)> = {
        let (mut at, mut out) = (0, Vec::new());
        while let Some(end) = letters::letter_after(&all, at) {
            out.push((at, end, text::shown(folded(text::from_units(all[at..end].to_vec()), name, 129, null_mut()))));
            at = end;
        }
        out
    };
    for from in 0..plain.len() {
        let mut rest = what.as_str();
        for (_, end, letter) in &plain[from..] {
            let Some(more) = rest.strip_prefix(letter.as_str()) else { break };
            rest = more;
            if rest.is_empty() {
                return Range { at: plain[from].0, count: end - plain[from].0 };
            }
        }
    }
    Range { at: NOT_FOUND, count: 0 }
}
extern "C" fn has_standard(object: Id, name: Sel, what: Id) -> bool {
    find_standard(object, name, what).at != NOT_FOUND
}
extern "C" fn composed(object: Id, name: Sel, range: Range) -> Range {
    let all = text::checked(object, name, range);
    let first = |at: usize| letters::letter_after(&all, at).and_then(|end| letters::letter_before(&all, end)).unwrap_or(at);
    let from = first(range.at);
    let end = if range.count == 0 { from } else { letters::letter_after(&all, range.at + range.count - 1).unwrap_or(all.len()) };
    Range { at: from, count: end - from }
}
extern "C" fn as_table(object: Id, _: Sel) -> Id {
    send!(object, "propertyList")
}
fn lines(object: Id, name: Sel, range: Range, whole: bool) -> (usize, usize, usize) {
    reading::lines_of(&text::checked(object, name, range), range.at..range.at + range.count, whole)
}
extern "C" fn line_range(object: Id, name: Sel, range: Range) -> Range {
    let (at, end, _) = lines(object, name, range, false);
    Range { at, count: end - at }
}
extern "C" fn paragraph_range(object: Id, name: Sel, range: Range) -> Range {
    let (at, end, _) = lines(object, name, range, true);
    Range { at, count: end - at }
}
extern "C" fn line_ends(object: Id, name: Sel, from: *mut usize, end: *mut usize, says: *mut usize, range: Range) {
    let all = lines(object, name, range, false);
    maybe(from, all.0);
    maybe(end, all.1);
    maybe(says, all.2);
}
extern "C" fn paragraph_ends(object: Id, name: Sel, from: *mut usize, end: *mut usize, says: *mut usize, range: Range) {
    let all = lines(object, name, range, true);
    maybe(from, all.0);
    maybe(end, all.1);
    maybe(says, all.2);
}
extern "C" fn each_line(object: Id, _: Sel, what: Id) {
    let all = units(object);
    let (mut at, mut stop) = (0, false);
    while at < all.len() && !stop {
        let (_, end, says) = reading::lines_of(&all, at..at, false);
        block::call_two(what, text::from_units(all[at..says].to_vec()) as usize, &raw mut stop as usize);
        at = end;
    }
}
extern "C" fn each_part(object: Id, name: Sel, range: Range, how: usize, what: Id) {
    let all = text::checked(object, name, range);
    let part = &all[range.at..range.at + range.count];
    // What it is, and with what is around it up to the next.
    let mut found: Vec<(Range, Range)> = match how & 0xff {
        kind @ (0 | 1) => {
            let (mut at, mut out) = (0, Vec::new());
            while at < part.len() {
                let (_, end, says) = reading::lines_of(part, at..at, kind == 1);
                out.push((Range { at, count: says - at }, Range { at, count: end - at }));
                at = end;
            }
            out
        }
        2 => {
            let (mut at, mut out) = (0, Vec::new());
            while let Some(end) = letters::letter_after(part, at) {
                out.push((Range { at, count: end - at }, Range { at, count: end - at }));
                at = end;
            }
            out
        }
        kind => {
            let all = if kind == 3 { reading::words(part) } else { reading::sentences(part) };
            let ends: Vec<usize> = all.iter().skip(1).map(|next| next.start).chain([part.len()]).collect();
            all.iter().zip(ends).enumerate().map(|(n, (one, end))| {
                let from = if n == 0 { 0 } else { one.start };
                (Range { at: one.start, count: one.len() }, Range { at: from, count: end - from })
            }).collect()
        }
    };
    if how & 256 != 0 {
        found.reverse();
    }
    let mut stop = false;
    for (one, around) in found {
        if stop {
            break;
        }
        let says = if how & 512 != 0 { null_mut() } else { text::from_units(part[one.at..one.at + one.count].to_vec()) };
        // SAFETY: the program gave it as one that takes these.
        let call: extern "C" fn(Id, Id, Range, Range, *mut bool) = unsafe { core::mem::transmute(block::does(what)) };
        call(what, says, Range { at: one.at + range.at, count: one.count }, Range { at: around.at + range.at, count: around.count }, &raw mut stop);
    }
}
extern "C" fn escaped(object: Id, _: Sel, _: usize) -> Id {
    text::make(&wolfos_macho::address::signed(&text::shown(object), |ch| ch.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/?".contains(ch)))
}
extern "C" fn unescaped(object: Id, _: Sel, _: usize) -> Id {
    wolfos_macho::address::unsigned(&text::shown(object)).map_or(null_mut(), |all| text::make(&all))
}
extern "C" fn real(object: Id, _: Sel) -> Id {
    let path = text::shown(object);
    let mut room = [0u8; 4096];
    let is_there = !crate::file::realpath([path.as_bytes(), b"\0"].concat().as_ptr(), room.as_mut_ptr()).is_null();
    text::make(&if is_there { String::from_utf8_lossy(crate::raw::text(room.as_ptr())).into_owned() } else { wolfos_macho::places::plain(&path) })
}
extern "C" fn short(object: Id, _: Sel) -> Id {
    let (path, home) = (text::shown(object), text::home());
    match path.strip_prefix(home.trim_end_matches('/')).filter(|rest| rest.is_empty() || rest.starts_with('/')) {
        Some(rest) => text::make(&["~", rest].concat()),
        None => object,
    }
}

// Bytes.

fn fill_bytes(object: Id, bytes: Option<Vec<u8>>) -> Id {
    match bytes {
        Some(bytes) => send!(object, "initWithBytes:length:", bytes.as_ptr(), bytes.len()),
        None => {
            objc::release(object);
            null_mut()
        }
    }
}
extern "C" fn init_letters(object: Id, _: Sel, from: Id, how: usize) -> Id {
    fill_bytes(object, (!from.is_null()).then(|| text::shown(from)).and_then(|text| base64::read(text.as_bytes(), how & 1 != 0)))
}
extern "C" fn init_letter_bytes(object: Id, _: Sel, from: Id, how: usize) -> Id {
    fill_bytes(object, base64::read(&list::bytes_of(from), how & 1 != 0))
}
fn letters_of(object: Id, how: usize) -> String {
    let width = if how & 1 != 0 { 64 } else if how & 2 != 0 { 76 } else { 0 };
    let end = match how & 48 { 16 => "\r", 32 => "\n", _ => "\r\n" };
    base64::write(&list::bytes_of(object), width, end)
}
extern "C" fn as_letters(object: Id, _: Sel, how: usize) -> Id {
    text::make(&letters_of(object, how))
}
extern "C" fn as_letter_bytes(object: Id, _: Sel, how: usize) -> Id {
    list::data(letters_of(object, how).into_bytes())
}
fn begin_bytes(object: Id, path: &str, wrong: *mut Id) -> Id {
    let bytes = list::read_file(path);
    if bytes.is_none() {
        put_error(wrong, "NSCocoaErrorDomain", 260);
    }
    fill_bytes(object, bytes)
}
extern "C" fn init_bytes(object: Id, _: Sel, url: Id) -> Id {
    begin_bytes(object, &files::path_of(url), null_mut())
}
extern "C" fn init_bytes_as(object: Id, _: Sel, url: Id, _: usize, wrong: *mut Id) -> Id {
    begin_bytes(object, &files::path_of(url), wrong)
}
extern "C" fn init_bytes_file(object: Id, _: Sel, path: Id, _: usize, wrong: *mut Id) -> Id {
    begin_bytes(object, &text::shown(path), wrong)
}
fn bytes_made(what: impl FnOnce(Id) -> Id) -> Id {
    let new = what(send!(objc::class("NSData").cast(), "alloc"));
    if new.is_null() { new } else { objc::autorelease(new) }
}
pub extern "C" fn new_bytes(_: Id, name: Sel, url: Id) -> Id {
    bytes_made(|new| init_bytes(new, name, url))
}
pub extern "C" fn new_bytes_as(_: Id, name: Sel, url: Id, how: usize, wrong: *mut Id) -> Id {
    bytes_made(|new| init_bytes_as(new, name, url, how, wrong))
}
pub extern "C" fn new_bytes_file(_: Id, name: Sel, path: Id, how: usize, wrong: *mut Id) -> Id {
    bytes_made(|new| init_bytes_file(new, name, path, how, wrong))
}
/// 2: only where nothing is yet.
fn put_bytes(object: Id, path: &str, how: usize, wrong: *mut Id) -> bool {
    let code = if how & 2 != 0 && files::kind(path).is_some() { 516 } else if list::write_file(path, &list::bytes_of(object)) { 0 } else { 512 };
    if code != 0 {
        put_error(wrong, "NSCocoaErrorDomain", code);
    }
    code == 0
}
extern "C" fn write_bytes(object: Id, _: Sel, url: Id, how: usize, wrong: *mut Id) -> bool {
    put_bytes(object, &files::path_of(url), how, wrong)
}
extern "C" fn write_bytes_file(object: Id, _: Sel, path: Id, how: usize, wrong: *mut Id) -> bool {
    put_bytes(object, &text::shown(path), how, wrong)
}
extern "C" fn write_bytes_now(object: Id, _: Sel, url: Id, _: bool) -> bool {
    put_bytes(object, &files::path_of(url), 0, null_mut())
}
/// 1: from the end, 2: only at its begin, or its end.
extern "C" fn find_bytes(object: Id, _: Sel, what: Id, how: usize, range: Range) -> Range {
    let (all, what) = (list::bytes_of(object), list::bytes_of(what));
    let nowhere = Range { at: NOT_FOUND, count: 0 };
    let Some(part) = all.get(range.at..range.at.saturating_add(range.count)) else {
        super::raise("NSRangeException", "*** -[NSData rangeOfData:options:range:]: range out of bounds");
    };
    if what.is_empty() || what.len() > part.len() {
        return nowhere;
    }
    let last = part.len() - what.len();
    let is = |at: &usize| part[*at..].starts_with(&what);
    let found = match how & 3 {
        0 => (0..=last).find(is),
        1 => (0..=last).rev().find(is),
        2 => Some(0).filter(is),
        _ => Some(last).filter(is),
    };
    found.map_or(nowhere, |at| Range { at: range.at + at, count: what.len() })
}
/// They are all in one place.
extern "C" fn each_bytes(object: Id, _: Sel, what: Id) {
    let mut stop = false;
    let range = Range { at: 0, count: send!(object, "length"; usize) };
    // SAFETY: the program gave it as one that takes these.
    let call: extern "C" fn(Id, *const u8, Range, *mut bool) = unsafe { core::mem::transmute(block::does(what)) };
    call(what, list::pointer(object), range, &raw mut stop);
}

// Reading part by part.

fn scanner(object: Id) -> &'static Scanner {
    kept::<Scanner>(object)
}
extern "C" fn scan_init(object: Id, _: Sel, from: Id) -> Id {
    let it = scanner(object);
    it.text.set_copy(from);
    *it.units.borrow_mut() = units(from);
    it.skips.set(send!(objc::class("NSCharacterSet").cast(), "whitespaceAndNewlineCharacterSet"));
    object
}
extern "C" fn scan_new(class: Id, name: Sel, from: Id) -> Id {
    objc::autorelease(scan_init(send!(class, "alloc"), name, from))
}
extern "C" fn scan_copy(object: Id, name: Sel, _: usize) -> Id {
    let (new, from) = (scan_init(objc::create(objc::class("NSScanner"), 0), name, scanner(object).text.get()), scanner(object));
    let to = scanner(new);
    to.at.set(from.at.get());
    to.skips.set(from.skips.get());
    to.exactly.set(from.exactly.get());
    new
}
extern "C" fn scan_text(object: Id, _: Sel) -> Id {
    scanner(object).text.get()
}
extern "C" fn scan_at(object: Id, _: Sel) -> usize {
    scanner(object).at.get()
}
extern "C" fn scan_set_at(object: Id, _: Sel, at: usize) {
    if at > scanner(object).units.borrow().len() {
        super::raise("NSRangeException", "*** -[NSConcreteScanner setScanLocation:]: Range or index out of bounds");
    }
    scanner(object).at.set(at);
}
extern "C" fn scan_skips(object: Id, _: Sel) -> Id {
    scanner(object).skips.get()
}
extern "C" fn scan_set_skips(object: Id, _: Sel, set: Id) {
    scanner(object).skips.set_copy(set);
}
extern "C" fn scan_exactly(object: Id, _: Sel) -> bool {
    scanner(object).exactly.get()
}
extern "C" fn scan_set_exactly(object: Id, _: Sel, is: bool) {
    scanner(object).exactly.set(is);
}
/// How far letters go on that are in the set, or are not.
fn run(units: &[u16], from: usize, set: Id, are: bool) -> usize {
    letters::characters(&units[from..]).into_iter().find(|one| text::in_set(set, one.2) != are).map_or(units.len(), |one| from + one.0)
}
fn over(it: &Scanner) -> usize {
    let (skips, at) = (it.skips.get(), it.at.get());
    if skips.is_null() { at } else { run(&it.units.borrow(), at, skips, true) }
}
extern "C" fn scan_is_over(object: Id, _: Sel) -> bool {
    let it = scanner(object);
    over(it) == it.units.borrow().len()
}
fn found(it: &Scanner, from: usize, end: usize, to: *mut Id) -> bool {
    if end == from {
        return false;
    }
    it.at.set(end);
    maybe(to, text::from_units(it.units.borrow()[from..end].to_vec()));
    true
}
extern "C" fn scan_words(object: Id, _: Sel, what: Id, to: *mut Id) -> bool {
    let it = scanner(object);
    let from = over(it);
    let how = 8 | usize::from(!it.exactly.get());
    let rest = Range { at: from, count: it.units.borrow().len() - from };
    text::place(it.text.get(), what, how, rest).is_some_and(|range| found(it, from, range.at + range.count, to))
}
extern "C" fn scan_up_to(object: Id, _: Sel, what: Id, to: *mut Id) -> bool {
    let it = scanner(object);
    let from = over(it);
    let all = it.units.borrow().len();
    let end = text::place(it.text.get(), what, usize::from(!it.exactly.get()), Range { at: from, count: all - from }).map_or(all, |range| range.at);
    found(it, from, end, to)
}
extern "C" fn scan_of(object: Id, _: Sel, set: Id, to: *mut Id) -> bool {
    let it = scanner(object);
    let from = over(it);
    let end = run(&it.units.borrow(), from, set, true);
    found(it, from, end, to)
}
extern "C" fn scan_not_of(object: Id, _: Sel, set: Id, to: *mut Id) -> bool {
    let it = scanner(object);
    let from = over(it);
    let end = run(&it.units.borrow(), from, set, false);
    found(it, from, end, to)
}
/// The plain letters from here on, as far as they may belong to a number.
fn plain(it: &Scanner) -> (usize, Vec<u8>) {
    let from = over(it);
    (from, it.units.borrow()[from..].iter().map_while(|&unit| u8::try_from(unit).ok().filter(u8::is_ascii_graphic)).collect())
}
fn scan_whole(object: Id) -> Option<(bool, u128)> {
    let it = scanner(object);
    let (from, text) = plain(it);
    let sign = usize::from(matches!(text.first(), Some(b'+' | b'-')));
    let count = text[sign..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    if count == 0 {
        return None;
    }
    let value = text[sign..sign + count].iter().fold(0u128, |sum, &byte| sum.saturating_mul(10).saturating_add(u128::from(byte - b'0')));
    it.at.set(from + sign + count);
    Some((text[0] == b'-', value))
}
/// One that is too big is as big as there can be.
fn within(value: (bool, u128), low: i64, high: i64) -> i64 {
    let most = i128::try_from(value.1).unwrap_or(i128::MAX);
    (if value.0 { -most } else { most }).clamp(low.into(), high.into()) as i64
}
extern "C" fn scan_int(object: Id, _: Sel, to: *mut i32) -> bool {
    scan_whole(object).map(|value| maybe(to, within(value, i32::MIN.into(), i32::MAX.into()) as i32)).is_some()
}
extern "C" fn scan_long(object: Id, _: Sel, to: *mut i64) -> bool {
    scan_whole(object).map(|value| maybe(to, within(value, i64::MIN, i64::MAX))).is_some()
}
extern "C" fn scan_unsigned(object: Id, _: Sel, to: *mut u64) -> bool {
    scan_whole(object).map(|(minus, value)| {
        let value = u64::try_from(value).unwrap_or(u64::MAX);
        maybe(to, if minus { value.wrapping_neg() } else { value });
    }).is_some()
}
fn scan_real(object: Id) -> Option<f64> {
    let it = scanner(object);
    let (from, mut text) = plain(it);
    // Only as people write them: no hexadecimal ones, no names of infinity.
    let count = text.iter().take_while(|byte| byte.is_ascii_digit() || b"+-.eE".contains(byte)).count();
    text.truncate(count);
    text.push(0);
    let mut end = core::ptr::null();
    let value = crate::string::strtod(text.as_ptr(), &raw mut end);
    let used = end as usize - text.as_ptr() as usize;
    if used == 0 {
        return None;
    }
    it.at.set(from + used);
    Some(value)
}
extern "C" fn scan_double(object: Id, _: Sel, to: *mut f64) -> bool {
    scan_real(object).map(|value| maybe(to, value)).is_some()
}
extern "C" fn scan_float(object: Id, _: Sel, to: *mut f32) -> bool {
    scan_real(object).map(|value| maybe(to, value as f32)).is_some()
}
fn scan_hex(object: Id) -> Option<u64> {
    let it = scanner(object);
    let (from, text) = plain(it);
    let sign = if text.starts_with(b"0x") || text.starts_with(b"0X") { 2 } else { 0 };
    let count = text[sign..].iter().take_while(|byte| byte.is_ascii_hexdigit()).count();
    if count == 0 {
        return None;
    }
    it.at.set(from + sign + count);
    core::str::from_utf8(&text[sign..sign + count]).ok().map(|text| u64::from_str_radix(text, 16).unwrap_or(u64::MAX))
}
extern "C" fn scan_hex_int(object: Id, _: Sel, to: *mut u32) -> bool {
    scan_hex(object).map(|value| maybe(to, u32::try_from(value).unwrap_or(u32::MAX))).is_some()
}
extern "C" fn scan_hex_long(object: Id, _: Sel, to: *mut u64) -> bool {
    scan_hex(object).map(|value| maybe(to, value)).is_some()
}

// JSON.

/// `change` is 1 for lists and tables that can be changed, 2 for such texts.
fn object_of(value: Value, change: usize) -> Id {
    let open = |object: Id, is: bool| if is { objc::autorelease(send!(object, "mutableCopy")) } else { object };
    match value {
        Value::Null => number::nothing(),
        Value::Truth(is) => number::truth(is),
        Value::Number(text) => match (text.parse::<i64>(), text.parse::<u64>()) {
            (Ok(whole), _) => number::whole(whole),
            (_, Ok(whole)) => number::unsigned(whole),
            _ => number::real(text.parse().unwrap_or(0.0)),
        },
        Value::Text(text) => open(text::make(&text), change & 2 != 0),
        Value::List(all) => open(list::make(&all.into_iter().map(|one| object_of(one, change)).collect::<Vec<_>>()), change & 1 != 0),
        Value::Table(all) => open(table::make(&all.into_iter().map(|(name, one)| (text::make(&name), object_of(one, change))).collect::<Vec<_>>()), change & 1 != 0),
    }
}
fn is(object: Id, class: &str) -> bool {
    objc::is_kind(object, objc::class(class))
}
/// None if it, or something in it, is nothing that JSON has.
fn value_of(object: Id, sorted: bool, depth: usize) -> Option<Value> {
    if object.is_null() || depth > 512 {
        return None;
    }
    if is(object, "NSString") {
        return Some(Value::Text(text::shown(object)));
    }
    if is(object, "NSNumber") {
        return Some(match number::number(object) {
            number::Number::Truth(is) => Value::Truth(is),
            number::Number::Real(value, _) if !value.is_finite() => return None,
            number::Number::Decimal(None) => return None,
            _ => Value::Number(text::shown(send!(object, "stringValue"))),
        });
    }
    if object == number::nothing() {
        return Some(Value::Null);
    }
    if is(object, "NSArray") {
        return list::items(object).into_iter().map(|one| value_of(one, sorted, depth + 1)).collect::<Option<_>>().map(Value::List);
    }
    if is(object, "NSDictionary") {
        let mut all = table::pairs(object).into_iter().map(|(name, one)| Some((is(name, "NSString").then(|| text::shown(name))?, value_of(one, sorted, depth + 1)?))).collect::<Option<Vec<_>>>()?;
        if sorted {
            all.sort_by(|a, b| a.0.cmp(&b.0));
        }
        return Some(Value::Table(all));
    }
    None
}
extern "C" fn json_read(_: Id, _: Sel, data: Id, how: usize, wrong: *mut Id) -> Id {
    if data.is_null() {
        super::raise("NSInvalidArgumentException", "data parameter is nil");
    }
    let bytes = list::bytes_of(data);
    // It may be in any of the three Unicode forms: the first two bytes tell which.
    let read = match bytes.as_slice() {
        [0xef, 0xbb, 0xbf, rest @ ..] => text::read_bytes(rest, 4),
        [0xff, 0xfe, ..] | [0xfe, 0xff, ..] => text::read_bytes(&bytes, 10),
        [_, 0, ..] => text::read_bytes(&bytes, 0x9400_0100),
        [0, _, ..] => text::read_bytes(&bytes, 0x9000_0100),
        _ => text::read_bytes(&bytes, 4),
    };
    match read.and_then(|units| json::read(&String::from_utf16_lossy(&units), how & 4 != 0).ok()) {
        Some(value) => object_of(value, how),
        None => {
            put_error(wrong, "NSCocoaErrorDomain", 3840);
            null_mut()
        }
    }
}
extern "C" fn json_write(_: Id, _: Sel, object: Id, how: usize, _: *mut Id) -> Id {
    let value = value_of(object, how & 2 != 0, 0).filter(|value| how & 4 != 0 || matches!(value, Value::List(_) | Value::Table(_)));
    let Some(value) = value else {
        super::raise("NSInvalidArgumentException", "Invalid type in JSON write");
    };
    list::data(json::write(&value, how & 1 != 0, how & 8 == 0).into_bytes())
}
extern "C" fn json_is_right(_: Id, _: Sel, object: Id) -> bool {
    matches!(value_of(object, false, 0), Some(Value::List(_) | Value::Table(_)))
}
