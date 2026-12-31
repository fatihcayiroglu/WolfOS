//! `CFCharacterSet` and `CFError`, and what Swift asks of Core Foundation's texts besides
//! (ADR-0584). They are the same objects as Foundation's.

use alloc::vec::Vec;
use core::ptr::null_mut;

use super::{Range, list, text};
use crate::{
    objc::{self, Id, send},
    raw,
};

type Units = *const u16;

fn mutable(class: &str, set: Id) -> Id {
    let new = objc::new(class);
    if !set.is_null() {
        send!(new, "formUnionWithCharacterSet:", set; ());
    }
    new
}
/// By Core Foundation's numbers.
extern "C" fn predefined(which: isize) -> Id {
    let class = objc::class("NSCharacterSet").cast();
    let name = match which {
        1 => "controlCharacterSet",
        2 => "whitespaceCharacterSet",
        3 => "whitespaceAndNewlineCharacterSet",
        4 => "decimalDigitCharacterSet",
        5 => "letterCharacterSet",
        6 => "lowercaseLetterCharacterSet",
        7 => "uppercaseLetterCharacterSet",
        8 => "nonBaseCharacterSet",
        9 => "decomposableCharacterSet",
        10 => "alphanumericCharacterSet",
        11 => "punctuationCharacterSet",
        12 => "illegalCharacterSet",
        13 => "capitalizedLetterCharacterSet",
        14 => "symbolCharacterSet",
        15 => "newlineCharacterSet",
        _ => return null_mut(),
    };
    objc::ask(class, objc::name(name.as_bytes()))
}
extern "C" fn of_range(_: Id, range: Range) -> Id {
    objc::retain(send!(objc::class("NSCharacterSet").cast(), "characterSetWithRange:", range))
}
extern "C" fn of_text(_: Id, text: Id) -> Id {
    objc::retain(send!(objc::class("NSCharacterSet").cast(), "characterSetWithCharactersInString:", text))
}
extern "C" fn of_bits(_: Id, bits: Id) -> Id {
    objc::retain(send!(objc::class("NSCharacterSet").cast(), "characterSetWithBitmapRepresentation:", bits))
}
extern "C" fn new(_: Id) -> Id {
    mutable("NSMutableCharacterSet", null_mut())
}
extern "C" fn copy(_: Id, set: Id) -> Id {
    send!(set, "copy")
}
extern "C" fn copy_to_change(_: Id, set: Id) -> Id {
    mutable("NSMutableCharacterSet", set)
}
extern "C" fn others(_: Id, set: Id) -> Id {
    objc::retain(send!(set, "invertedSet"))
}
extern "C" fn bits(_: Id, set: Id) -> Id {
    objc::retain(send!(set, "bitmapRepresentation"))
}
extern "C" fn has(set: Id, letter: u16) -> bool {
    send!(set, "characterIsMember:", letter; bool)
}
extern "C" fn has_long(set: Id, letter: u32) -> bool {
    send!(set, "longCharacterIsMember:", letter; bool)
}
/// Whether any of the 65 536 characters from there on is in it.
extern "C" fn has_any_in(set: Id, plane: isize) -> bool {
    let plane = plane as u32;
    plane <= 16 && (plane << 16..(plane + 1) << 16).any(|letter| has_long(set, letter))
}
extern "C" fn has_all(set: Id, other: Id) -> bool {
    send!(set, "isSupersetOfSet:", other; bool)
}
extern "C" fn add_range(set: Id, range: Range) {
    send!(set, "addCharactersInRange:", range; ());
}
extern "C" fn remove_range(set: Id, range: Range) {
    send!(set, "removeCharactersInRange:", range; ());
}
extern "C" fn add_text(set: Id, text: Id) {
    send!(set, "addCharactersInString:", text; ());
}
extern "C" fn remove_text(set: Id, text: Id) {
    send!(set, "removeCharactersInString:", text; ());
}
extern "C" fn unite(set: Id, other: Id) {
    send!(set, "formUnionWithCharacterSet:", other; ());
}
extern "C" fn meet(set: Id, other: Id) {
    send!(set, "formIntersectionWithCharacterSet:", other; ());
}
extern "C" fn invert(set: Id) {
    send!(set, "invert"; ());
}

// Texts.

/// Theirs are not all kept as units in one place: who asks has to be ready for this answer.
extern "C" fn units(_: Id) -> Units {
    core::ptr::null()
}
extern "C" fn part(_: Id, whole: Id, range: Range) -> Id {
    objc::retain(send!(whole, "substringWithRange:", range))
}
/// The same as `hash` says of a text with these letters.
extern "C" fn hash_of(at: *const u8, count: isize) -> usize {
    text::hash_of(raw::bytes(at, count.max(0) as usize).iter().map(|&byte| byte.into()))
}

extern "C" fn error_code(error: Id) -> isize {
    send!(error, "code"; isize)
}
extern "C" fn error_domain(error: Id) -> Id {
    send!(error, "domain")
}
extern "C" fn error_more(error: Id) -> Id {
    let more = send!(error, "userInfo");
    if more.is_null() { objc::new("NSDictionary") } else { objc::retain(more) }
}
extern "C" fn error_new(_: Id, domain: Id, code: isize, more: Id) -> Id {
    objc::retain(send!(objc::class("NSError").cast(), "errorWithDomain:code:userInfo:", domain, code, more))
}

/// The characters whose bits are set, as `bitmapRepresentation` gives them: 8 KiB for the
/// first 65 536, and for each further such part that has any its number and as much again.
pub fn ranges(bits: &[u8]) -> Vec<Range> {
    let mut all: Vec<Range> = Vec::new();
    let (first, more) = bits.split_at(bits.len().min(8192));
    let parts = core::iter::once((0, first)).chain(more.chunks(8193).map(|part| (usize::from(part[0]) << 16, &part[1..])));
    for (from, bits) in parts {
        for at in (0..bits.len() * 8).filter(|at| bits[at / 8] >> (at % 8) & 1 != 0) {
            match all.last_mut() {
                Some(last) if last.at + last.count == from + at => last.count += 1,
                _ => all.push(Range { at: from + at, count: 1 }),
            }
        }
    }
    all
}
pub extern "C" fn set_of_bits(_: Id, _: objc::Sel, bits: Id) -> Id {
    text::set_of_ranges(&ranges(&list::bytes_of(bits)))
}

pub fn find_name(name: &str) -> Option<*const ()> {
    if let Some(set) = name.strip_prefix("__CFURLComponentsGetURL").and_then(|rest| rest.strip_suffix("AllowedCharacterSet")) {
        return Some(match set {
            "User" => allowed::<0> as *const (),
            "Password" => allowed::<1> as *const (),
            "Host" => allowed::<2> as *const (),
            "Path" => allowed::<3> as *const (),
            "Query" => allowed::<4> as *const (),
            "Fragment" => allowed::<5> as *const (),
            _ => return None,
        });
    }
    if let Some(what) = name.strip_prefix("_CFCharacterSet") {
        return Some(match what {
            "GetPredefined" => predefined as *const (),
            "CreateWithCharactersInRange" => of_range as *const (),
            "CreateWithCharactersInString" => of_text as *const (),
            "CreateWithBitmapRepresentation" => of_bits as *const (),
            "CreateMutable" => new as *const (),
            "CreateCopy" => copy as *const (),
            "CreateMutableCopy" => copy_to_change as *const (),
            "CreateInvertedSet" => others as *const (),
            "CreateBitmapRepresentation" => bits as *const (),
            "IsCharacterMember" => has as *const (),
            "IsLongCharacterMember" => has_long as *const (),
            "HasMemberInPlane" => has_any_in as *const (),
            "IsSupersetOfSet" => has_all as *const (),
            "AddCharactersInRange" => add_range as *const (),
            "RemoveCharactersInRange" => remove_range as *const (),
            "AddCharactersInString" => add_text as *const (),
            "RemoveCharactersInString" => remove_text as *const (),
            "Union" => unite as *const (),
            "Intersect" => meet as *const (),
            "Invert" => invert as *const (),
            _ => return None,
        });
    }
    Some(match name {
        "_CFStringGetCharactersPtr" => units as *const (),
        "_CFStringCreateWithSubstring" => part as *const (),
        "_CFStringHashCString" | "_CFHashBytes" => hash_of as *const (),
        "_CFErrorGetCode" => error_code as *const (),
        "_CFErrorGetDomain" => error_domain as *const (),
        "_CFErrorCopyUserInfo" => error_more as *const (),
        "_CFErrorCreate" => error_new as *const (),
        _ => return None,
    })
}
/// What may stand in each part of an address as it is (RFC 3986).
const ALLOWED: [&str; 6] = ["!$&'()*+,;=", "!$&'()*+,;=", "!$&'()*+,;=:[]", "!$&'()*+,;=:@/", "!$&'()*+,;=:@/?", "!$&'()*+,;=:@/?"];
const ALWAYS: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~";
/// By the same numbers: user, password, host, path, query, and what comes after `#`.
pub fn may_stand(part: usize, ch: char) -> bool {
    ALWAYS.contains(ch) || ALLOWED[part].contains(ch)
}
pub extern "C" fn allowed<const N: usize>(_: Id, _: objc::Sel) -> Id {
    send!(objc::class("NSCharacterSet").cast(), "characterSetWithCharactersInString:", text::make(&[ALWAYS, ALLOWED[N]].concat()))
}
