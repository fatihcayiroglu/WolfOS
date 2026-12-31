//! Who someone is, as Windows writes it (ADR-0573): SIDs and the descriptors
//! that say who may do what. WolfOS decides that by itself for every program;
//! these are only the records programs make and compare.

use alloc::{string::String, vec::Vec};

use crate::Word;
use crate::files::error::{INSUFFICIENT_BUFFER, INVALID_PARAMETER};
use crate::io::answer;
use crate::raw::{bytes, get, maybe, put, room};
use crate::text::wide;
use crate::{WORD, either, memory};

/// The person: S-1-5-21-1464814662-1395605589-1-1000.
pub const PERSON: [u8; 28] = {
    let mut sid = [0; 28];
    let numbers: [u32; 5] = [21, 0x574f_4c46, 0x532f_4f55, 1, 1000];
    (sid[0], sid[1], sid[7]) = (1, 5, 5);
    let mut n = 0;
    while n < 20 {
        sid[8 + n] = numbers[n / 4].to_le_bytes()[n % 4];
        n += 1;
    }
    sid
};
const MOST: u8 = 15;

fn size(sid: Word) -> usize {
    8 + 4 * usize::from(get((sid as *const u8).wrapping_add(1)))
}
fn is_one(sid: Word) -> bool {
    sid != 0 && get(sid as *const u8) == 1 && get((sid as *const u8).wrapping_add(1)) <= MOST
}
pub extern "win64" fn is_valid(sid: Word) -> u32 {
    is_one(sid).into()
}
pub extern "win64" fn length(sid: Word) -> u32 {
    size(sid) as u32
}
pub extern "win64" fn length_of(count: u8) -> u32 {
    8 + 4 * u32::from(count)
}
#[allow(clippy::too_many_arguments)]
pub extern "win64" fn new(who: *const [u8; 6], count: u8, a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, h: u32, to: *mut Word) -> u32 {
    if count == 0 || count > 8 {
        return answer(Err(INVALID_PARAMETER));
    }
    let sid = memory::take(8 + 4 * usize::from(count), 0);
    begin(sid, who, count);
    for (n, part) in [a, b, c, d, e, f, g, h].into_iter().take(count.into()).enumerate() {
        put(part_at(sid, n as u32), part);
    }
    put(to, sid);
    1
}
pub extern "win64" fn begin(sid: Word, who: *const [u8; 6], count: u8) -> u32 {
    put(sid as *mut [u8; 2], [1, count]);
    put((sid as *mut u8).wrapping_add(2).cast(), get(who));
    1
}
pub extern "win64" fn part_at(sid: Word, n: u32) -> *mut u32 {
    (sid as *mut u8).wrapping_add(8 + 4 * n as usize).cast()
}
pub extern "win64" fn count_at(sid: Word) -> *mut u8 {
    (sid as *mut u8).wrapping_add(1)
}
pub extern "win64" fn who_at(sid: Word) -> *mut u8 {
    (sid as *mut u8).wrapping_add(2)
}
pub extern "win64" fn free(sid: Word) -> Word {
    memory::give(sid);
    0
}
pub extern "win64" fn copy(most: u32, to: *mut u8, from: Word) -> u32 {
    let bytes = bytes(from as *const u8, size(from));
    if bytes.len() > most as usize {
        return answer(Err(INSUFFICIENT_BUFFER));
    }
    room(to, bytes.len()).copy_from_slice(bytes);
    1
}
pub extern "win64" fn equal(a: Word, b: Word) -> u32 {
    let of = |sid| bytes(sid as *const u8, size(sid));
    (of(a) == of(b)).into()
}
/// `CheckTokenMembership`: the person is in no group.
pub extern "win64" fn is_member(_token: Word, sid: Word, to: *mut u32) -> u32 {
    put(to, u32::from(is_one(sid) && bytes(sid as *const u8, size(sid)) == PERSON));
    1
}
/// TOKEN_USER: where the SID is, which follows, and nothing more of it.
pub fn person(to: *mut u8, most: u32, needed: *mut u32) -> u32 {
    let head = 2 * WORD;
    let whole = head + PERSON.len();
    maybe(needed, whole as u32);
    if (most as usize) < whole {
        return answer(Err(INSUFFICIENT_BUFFER));
    }
    put(to.cast(), [to as Word + head as Word, 0]);
    room(to.wrapping_add(head), PERSON.len()).copy_from_slice(&PERSON);
    1
}

/// SECURITY_DESCRIPTOR: revision, what is in it, then four addresses: owner,
/// group, who is watched, who may.
pub extern "win64" fn describe(to: *mut u8, revision: u32) -> u32 {
    room(to, either(40, 20)).fill(0);
    put(to, revision as u8);
    1
}
fn field(at: *mut u8, n: usize) -> *mut Word {
    at.wrapping_add(either(8, 4) + n * WORD).cast()
}
fn mark(at: *mut u8, bit: u16, on: bool) {
    let flags = at.wrapping_add(2).cast::<u16>();
    put(flags, get(flags) & !bit | if on { bit } else { 0 });
}
pub extern "win64" fn set_access(to: *mut u8, there: u32, list: Word, default: u32) -> u32 {
    mark(to, 4, there != 0);
    mark(to, 8, default != 0);
    put(field(to, 3), if there != 0 { list } else { 0 });
    1
}
pub extern "win64" fn set_owner(to: *mut u8, sid: Word, default: u32) -> u32 {
    mark(to, 1, default != 0);
    put(field(to, 0), sid);
    1
}
pub extern "win64" fn set_group(to: *mut u8, sid: Word, default: u32) -> u32 {
    mark(to, 2, default != 0);
    put(field(to, 1), sid);
    1
}
/// From its text, `D:P(...)`: a descriptor in one piece. Nothing here goes by
/// what is in it, so its list is empty, which on Windows lets nobody do more.
pub extern "win64" fn from_text(text: *const u16, revision: u32, to: *mut Word, bytes: *mut u32) -> u32 {
    const LIST: [u8; 8] = [2, 0, 8, 0, 0, 0, 0, 0];
    let text: String = wide(text);
    let parts: Vec<&str> = text.split_inclusive(':').collect();
    if revision != 1 || parts.len() < 2 || !matches!(parts[0], "O:" | "G:" | "D:" | "S:") {
        // ERROR_INVALID_SECURITY_DESCR
        return answer(Err(1338));
    }
    let at = memory::take(28, 0);
    let whole = room(at as *mut u8, 28);
    whole.fill(0);
    // Self-relative, a list, which is not passed on to.
    (whole[0], whole[2], whole[3], whole[16]) = (1, 4, 0x90, 20);
    whole[20..].copy_from_slice(&LIST);
    put(to, at);
    maybe(bytes, 28);
    1
}
