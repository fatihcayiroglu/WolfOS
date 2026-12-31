//! Files as programs name them: `NSURL`, `NSFileManager`; and `NSSortDescriptor`.

use alloc::{format, string::String, vec::Vec};
use core::{cell::Cell, ptr::null_mut};

use super::{Held, dates, list, number, one_for_all, put_error, table, text};
use crate::{
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    raw::{get, put},
    sys::sys,
};

#[derive(Default)]
struct Url {
    /// All of it as it is written.
    written: Held,
}
keeps!(Url);
#[derive(Default)]
struct Order {
    key: Held,
    up: Cell<bool>,
    by: Cell<usize>,
}
keeps!(Order);

pub const CLASSES: &[Own] = &[
    Own { name: "NSURL", parent: "NSObject", keeps: keeping::<Url>(), does: does! {
        "initWithString:" init; "initFileURLWithPath:" init_file; "absoluteString" written; "relativeString" written; "description" written; "path" path; "filePathURL" crate::block::same; "relativePath" path; "scheme" scheme; "host" host; "query" query;
        "lastPathComponent" last; "pathExtension" ending; "isFileURL" is_file; "fileSystemRepresentation" bytes; "URLByAppendingPathComponent:" with; "URLByAppendingPathComponent:isDirectory:" with_kind;
        "URLByDeletingLastPathComponent" without; "standardizedURL" crate::block::same; "absoluteURL" crate::block::same; "isEqual:" is_equal; "hash" hash; "copyWithZone:" super::copy_is_itself;
        "startAccessingSecurityScopedResource" there; "stopAccessingSecurityScopedResource" crate::block::nothing; "getResourceValue:forKey:error:" resource; "resourceValuesForKeys:error:" resources;
    }, class_does: does! { "URLWithString:" new; "fileURLWithPath:" new_file; "fileURLWithPath:isDirectory:" new_file_kind; } },
    Own { name: "NSFileManager", parent: "NSObject", keeps: None, does: does! {
        "fileExistsAtPath:" exists; "fileExistsAtPath:isDirectory:" exists_as; "isReadableFileAtPath:" can::<4>; "isWritableFileAtPath:" can::<2>; "isExecutableFileAtPath:" can::<1>; "contentsOfDirectoryAtPath:error:" inside;
        "contentsAtPath:" contents; "createFileAtPath:contents:attributes:" create; "createDirectoryAtPath:withIntermediateDirectories:attributes:error:" create_folder; "removeItemAtPath:error:" remove;
        "moveItemAtPath:toPath:error:" rename; "copyItemAtPath:toPath:error:" copy; "createSymbolicLinkAtPath:withDestinationPath:error:" make_link; "destinationOfSymbolicLinkAtPath:error:" where_to; "currentDirectoryPath" here; "attributesOfItemAtPath:error:" facts; "setAttributes:ofItemAtPath:error:" set_facts; "attributesOfFileSystemForPath:error:" volume_facts; "homeDirectoryForCurrentUser" home; "displayNameAtPath:" shown;
        "stringWithFileSystemRepresentation:length:" from_bytes; "URLsForDirectory:inDomains:" places;
        "URLForDirectory:inDomain:appropriateForURL:create:error:" one_place; "createDirectoryAtURL:withIntermediateDirectories:attributes:error:" create_folder_at; "removeItemAtURL:error:" remove_at;
        "moveItemAtURL:toURL:error:" rename_at; "copyItemAtURL:toURL:error:" copy_at; "contentsOfDirectoryAtURL:includingPropertiesForKeys:options:error:" inside_at; "subpathsAtPath:" all_inside; "subpathsOfDirectoryAtPath:error:" all_inside;
        "enumeratorAtPath:" walk; "changeCurrentDirectoryPath:" go_to; "contentsEqualAtPath:andPath:" are_same; "temporaryDirectory" short_url; "isDeletableFileAtPath:" can_go; "fileSystemRepresentationWithPath:" path_bytes;
    }, class_does: does! { "defaultManager" manager; } },
    Own { name: "NSSortDescriptor", parent: "NSObject", keeps: keeping::<Order>(), does: does! {
        "initWithKey:ascending:" order_init; "initWithKey:ascending:selector:" order_init_by; "key" order_key; "ascending" order_up; "selector" order_by; "compareObject:toObject:" order_compare;
        "reversedSortDescriptor" order_back; "copyWithZone:" super::copy_is_itself;
    }, class_does: does! { "sortDescriptorWithKey:ascending:" order_new; "sortDescriptorWithKey:ascending:selector:" order_new_by; } },
];

fn url(object: Id) -> String {
    text::shown(kept::<Url>(object).written.get())
}
fn is_plain(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"/-_.~!$&'()*+,;=:@".contains(&byte)
}
fn of_path(path: &str) -> String {
    let whole = if path.starts_with('/') { String::from(path) } else { format!("{}/{path}", current()) };
    let mut out = String::from("file://");
    for byte in whole.bytes() {
        if is_plain(byte) { out.push(byte.into()) } else { out.push_str(&format!("%{byte:02X}")) }
    }
    out
}
fn current() -> String {
    let mut room = [0u8; 4096];
    let count = sys!(79, room.as_mut_ptr(), room.len()).unwrap_or(1) as usize;
    String::from_utf8_lossy(&room[..count.saturating_sub(1)]).into_owned()
}
/// What a URL's path is, without its signs for letters.
fn path_in(written: &str) -> String {
    let rest = written.split_once("://").map_or(written, |two| two.1.find('/').map_or("", |at| &two.1[at..]));
    let rest = rest.split(['?', '#']).next().unwrap_or_default().as_bytes();
    let mut out = Vec::new();
    let mut n = 0;
    while n < rest.len() {
        let code = (rest[n] == b'%').then(|| rest.get(n + 1..n + 3)).flatten().and_then(|two| u8::from_str_radix(core::str::from_utf8(two).ok()?, 16).ok());
        out.push(code.unwrap_or(rest[n]));
        n += if code.is_some() { 3 } else { 1 };
    }
    let mut path = String::from_utf8_lossy(&out).into_owned();
    while path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    path
}
pub fn path_of(object: Id) -> String {
    if object.is_null() { String::new() } else { path_in(&url(object)) }
}
extern "C" fn init(object: Id, _: Sel, from: Id) -> Id {
    if from.is_null() || text::shown(from).contains([' ', '\n']) {
        objc::release(object);
        return null_mut();
    }
    kept::<Url>(object).written.set_copy(from);
    object
}
extern "C" fn init_file(object: Id, _: Sel, path: Id) -> Id {
    kept::<Url>(object).written.set(text::make(&of_path(&text::shown(path))));
    object
}
extern "C" fn new(_: Id, name: Sel, from: Id) -> Id {
    objc::autorelease(init(objc::create(objc::class("NSURL"), 0), name, from))
}
extern "C" fn new_file(_: Id, name: Sel, path: Id) -> Id {
    objc::autorelease(init_file(objc::create(objc::class("NSURL"), 0), name, path))
}
extern "C" fn new_file_kind(class: Id, name: Sel, path: Id, _: bool) -> Id {
    new_file(class, name, path)
}
pub fn make(path: &str) -> Id {
    new_file(null_mut(), core::ptr::null(), text::make(path))
}
extern "C" fn written(object: Id, _: Sel) -> Id {
    kept::<Url>(object).written.get()
}
extern "C" fn path(object: Id, _: Sel) -> Id {
    text::make(&path_of(object))
}
extern "C" fn scheme(object: Id, _: Sel) -> Id {
    url(object).split_once(':').map_or(null_mut(), |two| text::make(two.0))
}
extern "C" fn host(object: Id, _: Sel) -> Id {
    let all = url(object);
    let host = all.split_once("://").map_or("", |two| two.1.split(['/', '?', '#', ':']).next().unwrap_or_default());
    if host.is_empty() { null_mut() } else { text::make(host) }
}
extern "C" fn query(object: Id, _: Sel) -> Id {
    url(object).split_once('?').map_or(null_mut(), |two| text::make(two.1.split('#').next().unwrap_or_default()))
}
extern "C" fn last(object: Id, _: Sel) -> Id {
    text::make(path_of(object).rsplit('/').next().unwrap_or_default())
}
extern "C" fn ending(object: Id, _: Sel) -> Id {
    let path = path_of(object);
    let name = path.rsplit('/').next().unwrap_or_default();
    text::make(name.rsplit_once('.').map_or("", |two| two.1))
}
extern "C" fn is_file(object: Id, _: Sel) -> bool {
    url(object).starts_with("file:")
}
extern "C" fn there(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn bytes(object: Id, _: Sel) -> *const u8 {
    send!(path(object, core::ptr::null()), "UTF8String"; *const u8)
}
extern "C" fn with(object: Id, _: Sel, name: Id) -> Id {
    let all = path_of(object);
    make(&format!("{}/{}", all.trim_end_matches('/'), text::shown(name)))
}
extern "C" fn with_kind(object: Id, name: Sel, part: Id, _: bool) -> Id {
    with(object, name, part)
}
extern "C" fn without(object: Id, _: Sel) -> Id {
    let all = path_of(object);
    make(all.rsplit_once('/').map_or("/", |two| if two.0.is_empty() { "/" } else { two.0 }))
}
extern "C" fn is_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSURL")) && url(object) == url(other)
}
extern "C" fn hash(object: Id, _: Sel) -> usize {
    send!(kept::<Url>(object).written.get(), "hash"; usize)
}
extern "C" fn resource(object: Id, _: Sel, to: *mut Id, key: Id, wrong: *mut Id) -> bool {
    let path = path_of(object);
    // What it is itself, and not what a link goes to.
    let Some((mode, size, time)) = told(&path, true) else {
        failed(wrong, 260);
        return false;
    };
    let what = mode & 0xf000;
    let value = match text::shown(key).as_str() {
        "NSURLIsDirectoryKey" => number::truth(what == 0x4000),
        "NSURLIsRegularFileKey" => number::truth(what == 0x8000),
        "NSURLIsSymbolicLinkKey" | "NSURLIsAliasFileKey" => number::truth(what == 0xa000),
        "NSURLIsHiddenKey" => number::truth(is_hidden(&path)),
        "NSURLIsPackageKey" => number::truth(what == 0x4000 && path.trim_end_matches('/').ends_with(".app")),
        "NSURLIsReadableKey" => number::truth(ask(21, &path, 4, 0).is_ok()),
        "NSURLIsWritableKey" => number::truth(ask(21, &path, 2, 0).is_ok()),
        "NSURLIsExecutableKey" => number::truth(ask(21, &path, 1, 0).is_ok()),
        "NSURLFileSizeKey" if what == 0x8000 => number::unsigned(size),
        "NSURLContentModificationDateKey" => super::dates::make(time as f64 - super::dates::FROM),
        "NSURLNameKey" | "NSURLLocalizedNameKey" => last(object, core::ptr::null()),
        // It has no such thing, or none that is known.
        _ => null_mut(),
    };
    if !to.is_null() {
        put(to, value);
    }
    true
}
extern "C" fn resources(object: Id, name: Sel, keys: Id, wrong: *mut Id) -> Id {
    let mut all = Vec::new();
    for key in list::items(keys) {
        let mut value = null_mut();
        if !resource(object, name, &mut value, key, wrong) {
            return null_mut();
        }
        if !value.is_null() {
            all.push((key, value));
        }
    }
    table::make(&all)
}

// Files.

fn cut(path: &str) -> Vec<u8> {
    [path.as_bytes(), b"\0"].concat()
}
/// Ask Linux something of the file that has this path.
fn ask(number: u64, path: &str, with: usize, more: usize) -> crate::sys::Answer {
    let path = cut(path);
    sys!(number, path.as_ptr(), with, more)
}
/// What Linux tells of a file: its kind, size, and when it was changed. `itself` is of a
/// link and not of what it goes to.
fn told(path: &str, itself: bool) -> Option<(u32, u64, i64)> {
    let mut room = [0u64; 18];
    ask(if itself { 6 } else { 4 }, path, room.as_mut_ptr() as usize, 0).ok()?;
    Some((room[3] as u32, room[6], room[11] as i64))
}
/// Whether something is a folder, if it is there.
pub fn kind(path: &str) -> Option<bool> {
    told(path, false).map(|told| told.0 & 0xf000 == 0x4000)
}
/// Where a link goes.
fn link(path: &str) -> Option<String> {
    let mut room = alloc::vec![0u8; 4096];
    let count = ask(89, path, room.as_mut_ptr() as usize, room.len()).ok()?;
    String::from_utf8(room[..count as usize].to_vec()).ok()
}
fn link_to(to: &str, path: &str) -> bool {
    let to = cut(to);
    let path = cut(path);
    sys!(88, to.as_ptr(), path.as_ptr()).is_ok()
}
pub fn remove_file(path: &str) {
    let _ = ask(87, path, 0, 0);
}
/// The second may be read and written by whom the first may.
pub fn same_rights(from: &str, to: &str) {
    if let Some((mode, ..)) = told(from, false) {
        let _ = ask(90, to, (mode & 0o7777) as usize, 0);
    }
}
/// The new file is there instead of the old one.
pub fn put_in_place(new: &str, path: &str) -> bool {
    let [new, path] = [new, path].map(|path| [path.as_bytes(), b"\0"].concat());
    sys!(82, new.as_ptr(), path.as_ptr()).is_ok()
}
/// The names in a folder, in the order of the alphabet.
pub fn names(path: &str) -> Option<Vec<String>> {
    let file = ask(2, path, 0x9_0000, 0).ok()?;
    let (mut all, mut room) = (Vec::new(), alloc::vec![0u8; 16384]);
    while let Ok(count) = sys!(217, file, room.as_mut_ptr(), room.len()) {
        if count <= 0 {
            break;
        }
        let mut at = 0;
        while at + 19 < count as usize {
            let long = usize::from(u16::from_le_bytes([room[at + 16], room[at + 17]]));
            let name = room[at + 19..(at + long).min(room.len())].split(|&byte| byte == 0).next().unwrap_or_default();
            if !matches!(name, b"." | b"..") {
                all.push(String::from_utf8_lossy(name).into_owned());
            }
            at += long.max(20);
        }
    }
    let _ = sys!(3, file);
    all.sort_by_key(|name| name.to_lowercase());
    Some(all)
}
extern "C" fn manager(_: Id, _: Sel) -> Id {
    one_for_all!("NSFileManager")
}
extern "C" fn exists(_: Id, _: Sel, path: Id) -> bool {
    kind(&text::shown(path)).is_some()
}
extern "C" fn exists_as(_: Id, _: Sel, path: Id, folder: *mut bool) -> bool {
    let kind = kind(&text::shown(path));
    if !folder.is_null() {
        put(folder, kind == Some(true));
    }
    kind.is_some()
}
extern "C" fn can<const N: usize>(_: Id, _: Sel, path: Id) -> bool {
    ask(21, &text::shown(path), N, 0).is_ok()
}
/// 260: there is no such file; 512: it can't be written.
fn failed(error: *mut Id, code: i64) {
    put_error(error, "NSCocoaErrorDomain", code);
}
extern "C" fn inside(_: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    let Some(all) = names(&text::shown(path)) else {
        failed(error, 260);
        return null_mut();
    };
    let all: Vec<Id> = all.iter().map(|name| text::make(name)).collect();
    list::make(&all)
}
extern "C" fn contents(_: Id, _: Sel, path: Id) -> Id {
    list::read_file(&text::shown(path)).map_or(null_mut(), list::data)
}
extern "C" fn create(_: Id, _: Sel, path: Id, data: Id, _: Id) -> bool {
    let bytes = if data.is_null() { Vec::new() } else { list::bytes_of(data) };
    list::write_file(&text::shown(path), &bytes)
}
extern "C" fn create_folder(_: Id, _: Sel, path: Id, whole: bool, _: Id, error: *mut Id) -> bool {
    let path = text::shown(path);
    if whole {
        for (at, _) in path.match_indices('/').skip(1) {
            let _ = ask(83, &path[..at], 0o777, 0);
        }
    }
    let done = ask(83, &path, 0o777, 0).is_ok() || whole && kind(&path) == Some(true);
    if !done {
        failed(error, 512);
    }
    done
}
/// Remove a file, or a folder and all in it.
fn drop_all(path: &str) -> bool {
    // A link is only itself.
    let mut room = [0u64; 18];
    if ask(6, path, room.as_mut_ptr() as usize, 0).is_err() {
        return false;
    }
    if room[3] as u32 & 0xf000 != 0x4000 {
        return ask(87, path, 0, 0).is_ok();
    }
    names(path).unwrap_or_default().iter().all(|name| drop_all(&format!("{path}/{name}"))) && ask(84, path, 0, 0).is_ok()
}
extern "C" fn remove(_: Id, _: Sel, path: Id, error: *mut Id) -> bool {
    let done = drop_all(&text::shown(path));
    if !done {
        failed(error, 4);
    }
    done
}
extern "C" fn rename(_: Id, _: Sel, from: Id, to: Id, error: *mut Id) -> bool {
    let (from, to) = (text::shown(from), text::shown(to));
    let done = kind(&to).is_none() && {
        let to = cut(&to);
        ask(82, &from, to.as_ptr() as usize, 0).is_ok()
    };
    if !done {
        failed(error, 512);
    }
    done
}
fn copy_all(from: &str, to: &str) -> bool {
    if let Some(goes) = link(from) {
        return link_to(&goes, to);
    }
    if kind(from) == Some(true) {
        return ask(83, to, 0o777, 0).is_ok() && names(from).unwrap_or_default().iter().all(|name| copy_all(&format!("{from}/{name}"), &format!("{to}/{name}")));
    }
    list::read_file(from).is_some_and(|bytes| list::write_file(to, &bytes))
}
extern "C" fn copy(_: Id, _: Sel, from: Id, to: Id, error: *mut Id) -> bool {
    let (from, to) = (text::shown(from), text::shown(to));
    // Not into itself, which would never end.
    let done = kind(&to).is_none() && !to.starts_with(&format!("{from}/")) && copy_all(&from, &to);
    if !done {
        failed(error, 512);
    }
    done
}
extern "C" fn make_link(_: Id, _: Sel, path: Id, to: Id, error: *mut Id) -> bool {
    let done = link_to(&text::shown(to), &text::shown(path));
    if !done {
        failed(error, 512);
    }
    done
}
extern "C" fn where_to(_: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    match link(&text::shown(path)) {
        Some(to) => text::make(&to),
        None => {
            failed(error, 260);
            null_mut()
        }
    }
}
extern "C" fn here(_: Id, _: Sel) -> Id {
    text::make(&current())
}
extern "C" fn facts(_: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    let Some((mode, size, time)) = told(&text::shown(path), true) else {
        failed(error, 260);
        return null_mut();
    };
    let kind = match mode & 0xf000 {
        0x4000 => "NSFileTypeDirectory",
        0xa000 => "NSFileTypeSymbolicLink",
        _ => "NSFileTypeRegular",
    };
    table::make(&[
        (text::make("NSFileSize"), number::unsigned(size)),
        (text::make("NSFileType"), text::make(kind)),
        (text::make("NSFilePosixPermissions"), number::whole((mode & 0o7777).into())),
        (text::make("NSFileModificationDate"), dates::make(time as f64 - dates::FROM)),
    ])
}
/// Who may do what with it, and when it was changed; the rest is not kept here.
extern "C" fn set_facts(_: Id, _: Sel, all: Id, path: Id, error: *mut Id) -> bool {
    let path = text::shown(path);
    let said = |key: &str| if all.is_null() { all } else { send!(all, "objectForKey:", text::make(key)) };
    let (mode, time) = (said("NSFilePosixPermissions"), said("NSFileModificationDate"));
    let mut good = told(&path, true).is_some();
    if !mode.is_null() {
        good &= ask(90, &path, send!(mode, "unsignedIntegerValue"; usize) & 0o7777, 0).is_ok();
    }
    if !time.is_null() {
        let at = dates::seconds(time) + dates::FROM;
        let whole = libm::floor(at);
        let time = [whole as i64, ((at - whole) * 1e6) as i64];
        good &= crate::file::utimes(cut(&path).as_ptr(), &[time, time]) == 0;
    }
    if !good {
        failed(error, 512);
    }
    good
}
extern "C" fn volume_facts(_: Id, _: Sel, path: Id, error: *mut Id) -> Id {
    let mut path = text::shown(path).into_bytes();
    path.push(0);
    match crate::file::volume_room(path.as_ptr()) {
        Ok((all, free)) => table::make(&[(text::make("NSFileSystemSize"), number::unsigned(all)), (text::make("NSFileSystemFreeSize"), number::unsigned(free))]),
        Err(_) => {
            failed(error, 260);
            null_mut()
        }
    }
}
extern "C" fn home(_: Id, _: Sel) -> Id {
    make(&text::home())
}
extern "C" fn one_place(_: Id, _: Sel, which: usize, _: usize, _: Id, makes: bool, error: *mut Id) -> Id {
    let path = text::make(&if which == 99 { String::from(short_place()) } else { place(which) });
    if makes && !create_folder(null_mut(), core::ptr::null(), path, true, null_mut(), error) {
        return null_mut();
    }
    make(&text::shown(path))
}
/// For what is not kept long.
fn short_place() -> String {
    let mut path = crate::process::variable(b"TMPDIR").map_or_else(|| String::from("/tmp"), |path| String::from_utf8_lossy(path).into_owned());
    if !path.ends_with('/') {
        path.push('/');
    }
    path
}
extern "C" fn short() -> Id {
    text::make(&short_place())
}
extern "C" fn short_url(_: Id, _: Sel) -> Id {
    make(&short_place())
}
/// Only the person's own have anything: those of all on this machine and of the network not.
extern "C" fn place_texts(which: usize, domains: usize, whole: bool) -> Id {
    if domains & 1 == 0 {
        return list::make(&[]);
    }
    let path = place(which);
    list::make(&[text::make(&if whole { path } else { path.replacen(&text::home(), "~", 1) })])
}
fn url_text(url: Id) -> Id {
    text::make(&path_of(url))
}
extern "C" fn create_folder_at(object: Id, name: Sel, url: Id, whole: bool, facts: Id, error: *mut Id) -> bool {
    create_folder(object, name, url_text(url), whole, facts, error)
}
extern "C" fn remove_at(object: Id, name: Sel, url: Id, error: *mut Id) -> bool {
    remove(object, name, url_text(url), error)
}
extern "C" fn rename_at(object: Id, name: Sel, from: Id, to: Id, error: *mut Id) -> bool {
    rename(object, name, url_text(from), url_text(to), error)
}
extern "C" fn copy_at(object: Id, name: Sel, from: Id, to: Id, error: *mut Id) -> bool {
    copy(object, name, url_text(from), url_text(to), error)
}
/// What a person is not shown: names that begin with a dot, and the folder where programs keep their own things.
pub fn is_hidden(path: &str) -> bool {
    let path = path.trim_end_matches('/');
    path.rsplit('/').next().is_some_and(|name| name.starts_with('.')) || path.strip_suffix("/Library") == Some(super::text::home().trim_end_matches('/'))
}
/// With 4 those that are hidden are left out.
extern "C" fn inside_at(_: Id, _: Sel, url: Id, _: Id, how: usize, error: *mut Id) -> Id {
    let path = path_of(url);
    let Some(all) = names(&path) else {
        failed(error, 260);
        return null_mut();
    };
    let all: Vec<Id> = all.iter().map(|name| format!("{}/{name}", path.trim_end_matches('/'))).filter(|one| how & 4 == 0 || !is_hidden(one)).map(|one| make(&one)).collect();
    list::make(&all)
}
/// All in a folder and in those in it, as seen from it.
fn gather(folder: &str, before: &str, all: &mut Vec<Id>) {
    for name in names(folder).unwrap_or_default() {
        let (path, name) = (format!("{folder}/{name}"), format!("{before}{name}"));
        all.push(text::make(&name));
        if link(&path).is_none() && kind(&path) == Some(true) {
            gather(&path, &format!("{name}/"), all);
        }
    }
}
extern "C" fn all_inside(_: Id, _: Sel, path: Id) -> Id {
    let path = text::shown(path);
    if kind(&path) != Some(true) {
        return null_mut();
    }
    let mut all = Vec::new();
    gather(&path, "", &mut all);
    list::make(&all)
}
extern "C" fn walk(object: Id, name: Sel, path: Id) -> Id {
    let all = all_inside(object, name, path);
    if all.is_null() { all } else { send!(all, "objectEnumerator") }
}
extern "C" fn go_to(_: Id, _: Sel, path: Id) -> bool {
    ask(80, &text::shown(path), 0, 0).is_ok()
}
extern "C" fn are_same(_: Id, _: Sel, a: Id, b: Id) -> bool {
    fn same(a: &str, b: &str) -> bool {
        match (kind(a), kind(b)) {
            (Some(true), Some(true)) => names(a) == names(b) && names(a).unwrap_or_default().iter().all(|name| same(&format!("{a}/{name}"), &format!("{b}/{name}"))),
            (Some(false), Some(false)) => list::read_file(a).is_some_and(|bytes| Some(bytes) == list::read_file(b)),
            _ => false,
        }
    }
    same(&text::shown(a), &text::shown(b))
}
extern "C" fn can_go(_: Id, _: Sel, path: Id) -> bool {
    let path = text::shown(path);
    let folder = path.trim_end_matches('/').rsplit_once('/').map_or(".", |two| if two.0.is_empty() { "/" } else { two.0 });
    (kind(&path).is_some() || link(&path).is_some()) && ask(21, folder, 2, 0).is_ok()
}
extern "C" fn path_bytes(_: Id, _: Sel, path: Id) -> *const u8 {
    send!(path, "UTF8String"; *const u8)
}
pub fn find_name(name: &str) -> Option<*const ()> {
    const NAMED: [&str; 12] = [
        "NSFileOwnerAccountID", "NSFileGroupOwnerAccountID", "NSFileOwnerAccountName", "NSFileGroupOwnerAccountName", "NSFileCreationDate", "NSFileReferenceCount", "NSFileImmutable",
        "NSFileTypeSocket", "NSFileTypeUnknown", "NSURLErrorFailingURLErrorKey", "NSURLErrorDomain", "NSURLErrorFailingURLStringErrorKey",
    ];
    Some(match name {
        "_NSTemporaryDirectory" => short as *const (),
        "_NSSearchPathForDirectoriesInDomains" => place_texts as *const (),
        _ => {
            let own = name.strip_prefix('_')?;
            let is_of_url = own.starts_with("NSURL") && own.ends_with("Key");
            return (is_of_url || NAMED.contains(&own)).then(|| super::constant(own));
        }
    })
}
extern "C" fn shown(_: Id, _: Sel, path: Id) -> Id {
    text::make(text::shown(path).trim_end_matches('/').rsplit('/').next().unwrap_or_default())
}
extern "C" fn from_bytes(_: Id, _: Sel, at: *const u8, count: usize) -> Id {
    let bytes: Vec<u8> = (0..count).map(|n| get(at.wrapping_add(n))).collect();
    text::make(&String::from_utf8_lossy(&bytes))
}
/// `NSSearchPathDirectory`: all are in the person's own folder.
extern "C" fn places(_: Id, _: Sel, which: usize, _: usize) -> Id {
    list::make(&[make(&place(which))])
}
pub fn place(which: usize) -> String {
    let name = match which {
        5 => "/Library",
        9 => "/Documents",
        12 => "/Desktop",
        13 => "/Library/Caches",
        14 => "/Library/Application Support",
        15 => "/Downloads",
        _ => "",
    };
    text::home() + name
}

// How lists are ordered.

fn order(object: Id) -> &'static Order {
    kept::<Order>(object)
}
extern "C" fn order_init(object: Id, name: Sel, key: Id, up: bool) -> Id {
    order_init_by(object, name, key, up, objc::name(b"compare:"))
}
extern "C" fn order_init_by(object: Id, _: Sel, key: Id, up: bool, by: Sel) -> Id {
    let it = order(object);
    it.key.set_copy(key);
    it.up.set(up);
    it.by.set(by as usize);
    object
}
extern "C" fn order_new(class: Id, _: Sel, key: Id, up: bool) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "initWithKey:ascending:", key, up))
}
extern "C" fn order_new_by(class: Id, _: Sel, key: Id, up: bool, by: Sel) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "initWithKey:ascending:selector:", key, up, by))
}
extern "C" fn order_key(object: Id, _: Sel) -> Id {
    order(object).key.get()
}
extern "C" fn order_up(object: Id, _: Sel) -> bool {
    order(object).up.get()
}
extern "C" fn order_by(object: Id, _: Sel) -> Sel {
    order(object).by.get() as Sel
}
/// What an object says of itself for a key: the message of that name, or what a
/// table has.
fn value_of(object: Id, key: Id) -> Id {
    if key.is_null() || matches!(text::shown(key).as_str(), "" | "self") {
        return object;
    }
    send!(object, "valueForKey:", key)
}
extern "C" fn order_compare(object: Id, _: Sel, a: Id, b: Id) -> isize {
    let it = order(object);
    let (a, b) = (value_of(a, it.key.get()), value_of(b, it.key.get()));
    let by = it.by.get() as Sel;
    let order = if a.is_null() || b.is_null() { isize::from(!a.is_null()) - isize::from(!b.is_null()) } else { super::perform(a, by, by, b, null_mut()) as isize };
    if it.up.get() { order } else { -order }
}
extern "C" fn order_back(object: Id, name: Sel) -> Id {
    let it = order(object);
    objc::autorelease(order_init_by(objc::new("NSSortDescriptor"), name, it.key.get(), !it.up.get(), it.by.get() as Sel))
}
/// Order a list by one descriptor after the other.
pub fn sort(all: &mut [Id], by: Id) {
    let by = list::items(by);
    all.sort_by(|&a, &b| {
        by.iter().map(|&one| send!(one, "compareObject:toObject:", a, b; isize)).find(|&order| order != 0).unwrap_or(0).cmp(&0)
    });
}
