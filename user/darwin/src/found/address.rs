//! `NSURL`: where something is, mostly a file. And what one asks of files.

use alloc::{format, string::String, vec::Vec};
use core::ptr::null_mut;

use super::{Held, copy_is_itself, list, put_error, text};
use crate::{
    file, folder,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept},
};
use wolfos_macho::abi::STAT;

#[derive(Default)]
struct Address(Held);
keeps!(Address);

pub const CLASSES: &[Own] = &[
    Own { name: "NSURL", parent: "NSObject", keeps: keeping::<Address>(), does: does! {
        "initWithString:" init; "initFileURLWithPath:" init_file; "initFileURLWithPath:isDirectory:" init_file; "absoluteString" whole; "relativeString" whole; "description" whole; "absoluteURL" crate::block::same;
        "path" path; "relativePath" path; "scheme" scheme; "host" host; "isFileURL" is_file; "lastPathComponent" last; "pathExtension" extension; "isEqual:" same; "hash" hash;
        "copyWithZone:" copy_is_itself; "URLByAppendingPathComponent:" with; "URLByAppendingPathComponent:isDirectory:" with; "URLByDeletingLastPathComponent" without;
        "fileSystemRepresentation" for_files; "checkResourceIsReachableAndReturnError:" reachable;
    }, class_does: does! {
        "URLWithString:" new; "fileURLWithPath:" new_file; "fileURLWithPath:isDirectory:" new_file;
    } },
    Own { name: "NSFileManager", parent: "NSObject", keeps: None, does: does! {
        "fileExistsAtPath:" exists; "fileExistsAtPath:isDirectory:" exists_as; "contentsOfDirectoryAtPath:error:" names; "currentDirectoryPath" here; "removeItemAtPath:error:" remove;
        "createDirectoryAtPath:withIntermediateDirectories:attributes:error:" create_folder; "contentsAtPath:" contents; "createFileAtPath:contents:attributes:" create;
        "moveItemAtPath:toPath:error:" go; "isReadableFileAtPath:" exists; "isWritableFileAtPath:" exists; "homeDirectoryForCurrentUser" home; "temporaryDirectory" temporary;
    }, class_does: does! { "defaultManager" manager; } },
];

fn from(object: Id, whole: &str) -> Id {
    kept::<Address>(object).0.set(text::make(whole));
    object
}
fn blank() -> Id {
    objc::autorelease(objc::create(objc::class("NSURL"), 0))
}
fn shown(object: Id) -> String {
    text::shown(kept::<Address>(object).0.get())
}
extern "C" fn init(object: Id, _: Sel, whole: Id) -> Id {
    let whole = text::shown(whole);
    if whole.contains(char::is_whitespace) {
        objc::release(object);
        return null_mut();
    }
    from(object, &whole)
}
/// Bytes that have a meaning in an address are written as numbers.
fn for_file(path: &str) -> String {
    let mut out = String::from("file://");
    for &byte in path.as_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~!$&'()*+,=:@".contains(&byte) {
            out.push(byte.into());
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}
fn full(path: Id) -> String {
    let path = text::shown(path);
    if path.starts_with('/') { path } else { format!("{}/{path}", text::shown(here(null_mut(), core::ptr::null())).trim_end_matches('/')) }
}
extern "C" fn init_file(object: Id, _: Sel, path: Id) -> Id {
    from(object, &for_file(&full(path)))
}
extern "C" fn new(_: Id, name: Sel, whole: Id) -> Id {
    if text::shown(whole).contains(char::is_whitespace) { null_mut() } else { init(blank(), name, whole) }
}
extern "C" fn new_file(_: Id, name: Sel, path: Id) -> Id {
    init_file(blank(), name, path)
}
/// The address of a file.
pub fn of_file(path: &str) -> Id {
    from(blank(), &for_file(path))
}
extern "C" fn whole(object: Id, _: Sel) -> Id {
    kept::<Address>(object).0.get()
}
/// What comes before `:`, who has it, and what of theirs it is.
fn split(whole: &str) -> (&str, &str, &str) {
    let (scheme, rest) = whole.split_once(':').unwrap_or(("", whole));
    let (host, path) = match rest.strip_prefix("//") {
        Some(rest) => rest.split_at(rest.find('/').unwrap_or(rest.len())),
        None => ("", rest),
    };
    (scheme, host, path.split(['?', '#']).next().unwrap_or_default())
}
fn read(path: &str) -> String {
    let (bytes, mut out, mut at) = (path.as_bytes(), Vec::new(), 0);
    while let Some(&byte) = bytes.get(at) {
        let number = (byte == b'%').then(|| path.get(at + 1..at + 3)).flatten().and_then(|two| u8::from_str_radix(two, 16).ok());
        out.push(number.unwrap_or(byte));
        at += if number.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}
pub fn path_in(object: Id) -> String {
    let path = read(split(&shown(object)).2);
    if path.len() > 1 { path.trim_end_matches('/').into() } else { path }
}
extern "C" fn path(object: Id, _: Sel) -> Id {
    text::make(&path_in(object))
}
extern "C" fn scheme(object: Id, _: Sel) -> Id {
    text::make(split(&shown(object)).0)
}
extern "C" fn host(object: Id, _: Sel) -> Id {
    let whole = shown(object);
    let host = split(&whole).1;
    if host.is_empty() { null_mut() } else { text::make(host) }
}
extern "C" fn is_file(object: Id, _: Sel) -> bool {
    split(&shown(object)).0 == "file"
}
extern "C" fn last(object: Id, _: Sel) -> Id {
    text::make(path_in(object).rsplit('/').next().unwrap_or_default())
}
extern "C" fn extension(object: Id, _: Sel) -> Id {
    let path = path_in(object);
    let name = path.rsplit('/').next().unwrap_or_default();
    text::make(name.rsplit_once('.').map_or("", |one| one.1))
}
extern "C" fn same(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSURL")) && shown(object) == shown(other)
}
extern "C" fn hash(object: Id, _: Sel) -> usize {
    shown(object).bytes().fold(7, |sum: usize, byte| sum.wrapping_mul(31).wrapping_add(byte.into()))
}
extern "C" fn with(object: Id, _: Sel, part: Id) -> Id {
    let part = for_file(&text::shown(part));
    from(blank(), &format!("{}/{}", shown(object).trim_end_matches('/'), part["file://".len()..].trim_start_matches('/')))
}
extern "C" fn without(object: Id, _: Sel) -> Id {
    let whole = shown(object);
    from(blank(), whole.trim_end_matches('/').rsplit_once('/').map_or("", |one| one.0).trim_end_matches('/'))
}
extern "C" fn for_files(object: Id, name: Sel) -> *const u8 {
    objc::send!(path(object, name), "UTF8String"; *const u8)
}
extern "C" fn reachable(object: Id, _: Sel, error: *mut Id) -> bool {
    let is = kind(&path_in(object)).is_some();
    if !is {
        put_error(error, "NSCocoaErrorDomain", 260);
    }
    is
}

// Files.

fn ended(path: &str) -> Vec<u8> {
    path.bytes().chain([0]).collect()
}
/// Whether something is there, and whether it is a folder.
pub fn kind(path: &str) -> Option<bool> {
    let mut about = [0u8; STAT];
    // The kind is with who may do what, after the number of the device.
    (file::stat(ended(path).as_ptr(), &mut about) == 0).then(|| u16::from_le_bytes([about[4], about[5]]) & 0o17_0000 == 0o4_0000)
}
extern "C" fn manager(_: Id, _: Sel) -> Id {
    super::one_for_all!("NSFileManager")
}
extern "C" fn exists(_: Id, _: Sel, path: Id) -> bool {
    kind(&text::shown(path)).is_some()
}
extern "C" fn exists_as(_: Id, _: Sel, path: Id, folder: *mut bool) -> bool {
    let kind = kind(&text::shown(path));
    if !folder.is_null() {
        crate::raw::put(folder, kind == Some(true));
    }
    kind.is_some()
}
extern "C" fn names(_: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    match folder::names(&text::shown(path)) {
        Some(all) => list::make(&all.iter().map(|one| text::make(&one.0)).collect::<Vec<_>>()),
        None => {
            put_error(error, "NSCocoaErrorDomain", 260);
            null_mut()
        }
    }
}
extern "C" fn here(_: Id, _: Sel) -> Id {
    let mut room = [0u8; 1024];
    let count = crate::sys::sys!(79, room.as_mut_ptr(), room.len()).unwrap_or(0) as usize;
    text::make(core::str::from_utf8(&room[..count.saturating_sub(1)]).unwrap_or("/"))
}
fn told(good: bool, error: *mut Id, code: i64) -> bool {
    if !good {
        put_error(error, "NSCocoaErrorDomain", code);
    }
    good
}
/// Folders with something in them stay: only what is empty, or a file, goes.
extern "C" fn remove(_: Id, _: Sel, path: Id, error: *mut Id) -> bool {
    let path = text::shown(path);
    let flags = if kind(&path) == Some(true) { 0x80 } else { 0 };
    told(file::unlinkat(-2, ended(&path).as_ptr(), flags) == 0, error, 513)
}
extern "C" fn create_folder(_: Id, _: Sel, path: Id, all: bool, _: Id, error: *mut Id) -> bool {
    let path = text::shown(path);
    if all {
        for (at, _) in path.match_indices('/').skip(1) {
            if kind(&path[..at]).is_none() {
                file::mkdirat(-2, ended(&path[..at]).as_ptr(), 0o755);
            }
        }
        if kind(&path) == Some(true) {
            return true;
        }
    }
    told(file::mkdirat(-2, ended(&path).as_ptr(), 0o755) == 0, error, 513)
}
extern "C" fn contents(_: Id, _: Sel, path: Id) -> Id {
    list::read_file(&text::shown(path)).map_or(null_mut(), list::data)
}
extern "C" fn create(_: Id, _: Sel, path: Id, bytes: Id, _: Id) -> bool {
    let bytes = if bytes.is_null() { Vec::new() } else { list::bytes_of(bytes) };
    list::write_file(&text::shown(path), &bytes)
}
extern "C" fn go(_: Id, _: Sel, from: Id, to: Id, error: *mut Id) -> bool {
    let (from, to) = (text::shown(from), text::shown(to));
    // What is there already is not written over.
    told(kind(&to).is_none() && file::renameat(-2, ended(&from).as_ptr(), -2, ended(&to).as_ptr()) == 0, error, 516)
}
extern "C" fn home(_: Id, _: Sel) -> Id {
    of_file(&text::home())
}
extern "C" fn temporary(_: Id, _: Sel) -> Id {
    of_file("/tmp")
}
