//! `NSURL`, `NSURLComponents` and `NSURLQueryItem`: addresses, of files too (ADR-0584).

use alloc::{format, string::String, vec::Vec};
use core::{cell::RefCell, ptr::null_mut};

use wolfos_macho::address::{Address, Part, plain, signed, unsigned};

use super::{Held, NOT_FOUND, Range, alike, files, list, number, sets, text};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};

#[derive(Default)]
struct Url {
    /// As it is written, and from where on that is meant, if it is not all of it.
    written: Held,
    base: Held,
}
keeps!(Url);
#[derive(Default)]
struct Parts(RefCell<Address>);
keeps!(Parts);
#[derive(Default)]
struct Item {
    name: Held,
    value: Held,
}
keeps!(Item);

pub const CLASSES: &[Own] = &[
    Own { name: "NSURL", parent: "NSObject", keeps: keeping::<Url>(), does: does! {
        "initWithString:" init; "initWithString:relativeToURL:" init_from; "initFileURLWithPath:" init_file; "initFileURLWithPath:isDirectory:" init_file_as; "initFileURLWithPath:relativeToURL:" init_file_from;
        "initFileURLWithPath:isDirectory:relativeToURL:" init_file_as_from; "initFileURLWithFileSystemRepresentation:isDirectory:relativeToURL:" init_bytes; "initWithDataRepresentation:relativeToURL:" init_data; "initAbsoluteURLWithDataRepresentation:relativeToURL:" init_data;
        "absoluteString" whole; "relativeString" written; "baseURL" base; "absoluteURL" absolute; "description" description; "dataRepresentation" data;
        "path" path; "relativePath" own_path; "scheme" part::<0>; "user" part::<1>; "password" part::<2>; "host" part::<3>; "port" port; "query" part::<4>; "fragment" part::<5>; "parameterString" super::none; "resourceSpecifier" rest;
        "lastPathComponent" last; "pathExtension" ending; "pathComponents" components; "isFileURL" is_file; "hasDirectoryPath" is_folder; "fileSystemRepresentation" bytes; "getFileSystemRepresentation:maxLength:" give_bytes;
        "URLByAppendingPathComponent:" with; "URLByAppendingPathComponent:isDirectory:" with_kind; "URLByDeletingLastPathComponent" without; "URLByAppendingPathExtension:" with_ending; "URLByDeletingPathExtension" without_ending;
        "standardizedURL" standard; "URLByStandardizingPath" standard_file; "URLByResolvingSymlinksInPath" real; "isEqual:" is_equal; "hash" hash; "copyWithZone:" super::copy_is_itself;
        // A file is only known by its path here.
        "isFileReferenceURL" no; "filePathURL" file_path; "fileReferenceURL" super::none; "checkResourceIsReachableAndReturnError:" reachable;
        "startAccessingSecurityScopedResource" yes; "stopAccessingSecurityScopedResource" block::nothing; "getResourceValue:forKey:error:" files::resource; "resourceValuesForKeys:error:" files::resources;
        "removeAllCachedResourceValues" block::nothing; "removeCachedResourceValueForKey:" block::nothing;
    }, class_does: does! {
        "URLWithString:" new; "URLWithString:relativeToURL:" new_from; "fileURLWithPath:" new_file; "fileURLWithPath:isDirectory:" new_file_as; "fileURLWithPath:relativeToURL:" new_file_from; "fileURLWithPath:isDirectory:relativeToURL:" new_file_as_from;
    } },
    Own { name: "NSURLComponents", parent: "NSObject", keeps: keeping::<Parts>(), does: does! {
        "initWithString:" parts_init; "initWithURL:resolvingAgainstBaseURL:" parts_init_url; "URL" parts_url; "string" parts_text; "URLRelativeToURL:" parts_url_from; "copyWithZone:" parts_copy; "isEqual:" parts_equal; "description" parts_text;
        "scheme" said::<0>; "user" said::<1>; "password" said::<2>; "host" said::<3>; "path" said::<4>; "query" said::<5>; "fragment" said::<6>; "port" parts_port;
        "percentEncodedUser" signs::<1>; "percentEncodedPassword" signs::<2>; "percentEncodedHost" signs::<3>; "percentEncodedPath" signs::<4>; "percentEncodedQuery" signs::<5>; "percentEncodedFragment" signs::<6>;
        "setScheme:" say::<0>; "setUser:" say::<1>; "setPassword:" say::<2>; "setHost:" say::<3>; "setPath:" say::<4>; "setQuery:" say::<5>; "setFragment:" say::<6>; "setPort:" parts_set_port;
        "setPercentEncodedUser:" say_signs::<1>; "setPercentEncodedPassword:" say_signs::<2>; "setPercentEncodedHost:" say_signs::<3>; "setPercentEncodedPath:" say_signs::<4>; "setPercentEncodedQuery:" say_signs::<5>; "setPercentEncodedFragment:" say_signs::<6>;
        "rangeOfScheme" place::<0>; "rangeOfUser" place::<1>; "rangeOfPassword" place::<2>; "rangeOfHost" place::<3>; "rangeOfPath" place::<4>; "rangeOfQuery" place::<5>; "rangeOfFragment" place::<6>; "rangeOfPort" place::<7>;
        "queryItems" items; "setQueryItems:" set_items;
    }, class_does: does! { "componentsWithString:" parts_new; "componentsWithURL:resolvingAgainstBaseURL:" parts_new_url; } },
    Own { name: "NSURLQueryItem", parent: "NSObject", keeps: keeping::<Item>(), does: does! {
        "initWithName:value:" item_init; "name" item_name; "value" item_value; "isEqual:" item_equal; "hash" item_hash; "copyWithZone:" super::copy_is_itself; "description" item_text;
    }, class_does: does! { "queryItemWithName:value:" item_new; } },
];

extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
fn maybe(text: Option<&str>) -> Id {
    text.map_or(null_mut(), text::make)
}
fn plain_text(signs: &str) -> Id {
    maybe(unsigned(signs).as_deref())
}

// What an address is made of.

fn own(object: Id) -> Address {
    Address::read(&text::shown(kept::<Url>(object).written.get())).unwrap_or_default()
}
fn all(object: Id) -> Address {
    let base = kept::<Url>(object).base.get();
    if base.is_null() { own(object) } else { own(object).from(&all(base)) }
}
fn is_letter(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || "-._~!$&'()*+,;=:@/".contains(ch)
}
/// Of a file; `is_folder` is None if the disk is to say it.
fn of_path(path: &str, is_folder: Option<bool>) -> String {
    let whole = if path.starts_with('/') { String::from(path) } else { format!("{}/{path}", files::current().trim_end_matches('/')) };
    let whole = whole.strip_suffix('/').filter(|rest| !rest.is_empty()).unwrap_or(&whole);
    let is_folder = is_folder.unwrap_or_else(|| path.ends_with('/') || files::kind(whole) == Some(true));
    format!("file://{}{}", signed(whole, is_letter), if is_folder && whole != "/" { "/" } else { "" })
}
/// Without its signs, and without a `/` at the end.
fn shown_path(address: &Address) -> String {
    let path = unsigned(&address.path).unwrap_or_default();
    match path.trim_end_matches('/') {
        "" if path.starts_with('/') => "/".into(),
        rest => rest.into(),
    }
}
pub fn path_of(object: Id) -> String {
    if object.is_null() { String::new() } else { shown_path(&all(object)) }
}
fn made(written: &str) -> Id {
    let new = objc::create(objc::class("NSURL"), 0);
    kept::<Url>(new).written.set(text::make(written));
    objc::autorelease(new)
}
pub fn make(path: &str) -> Id {
    made(&of_path(path, None))
}

// How one is made.

extern "C" fn init(object: Id, name: Sel, from: Id) -> Id {
    init_from(object, name, from, null_mut())
}
extern "C" fn init_from(object: Id, _: Sel, from: Id, base: Id) -> Id {
    if from.is_null() || Address::read(&text::shown(from)).is_none() {
        objc::release(object);
        return null_mut();
    }
    let it = kept::<Url>(object);
    it.written.set_copy(from);
    if own(object).scheme.is_none() {
        it.base.set(base);
    }
    object
}
fn begin_file(object: Id, path: &str, base: Id, is_folder: Option<bool>) -> Id {
    let from = if base.is_null() || path.starts_with('/') { String::from(path) } else { format!("{}/{path}", path_of(base).trim_end_matches('/')) };
    kept::<Url>(object).written.set(text::make(&of_path(&from, is_folder)));
    object
}
extern "C" fn init_file(object: Id, _: Sel, path: Id) -> Id {
    begin_file(object, &text::shown(path), null_mut(), None)
}
extern "C" fn init_file_as(object: Id, _: Sel, path: Id, is_folder: bool) -> Id {
    begin_file(object, &text::shown(path), null_mut(), Some(is_folder))
}
extern "C" fn init_file_from(object: Id, _: Sel, path: Id, base: Id) -> Id {
    begin_file(object, &text::shown(path), base, None)
}
extern "C" fn init_file_as_from(object: Id, _: Sel, path: Id, is_folder: bool, base: Id) -> Id {
    begin_file(object, &text::shown(path), base, Some(is_folder))
}
extern "C" fn init_bytes(object: Id, _: Sel, path: *const u8, is_folder: bool, base: Id) -> Id {
    begin_file(object, &String::from_utf8_lossy(crate::raw::text(path)), base, Some(is_folder))
}
extern "C" fn init_data(object: Id, name: Sel, data: Id, base: Id) -> Id {
    init_from(object, name, text::make(&String::from_utf8_lossy(&list::bytes_of(data))), base)
}
fn begun(class: Id) -> Id {
    send!(class, "alloc")
}
extern "C" fn new(class: Id, name: Sel, from: Id) -> Id {
    objc::autorelease(init(begun(class), name, from))
}
extern "C" fn new_from(class: Id, name: Sel, from: Id, base: Id) -> Id {
    objc::autorelease(init_from(begun(class), name, from, base))
}
extern "C" fn new_file(class: Id, name: Sel, path: Id) -> Id {
    objc::autorelease(init_file(begun(class), name, path))
}
extern "C" fn new_file_as(class: Id, name: Sel, path: Id, is_folder: bool) -> Id {
    objc::autorelease(init_file_as(begun(class), name, path, is_folder))
}
extern "C" fn new_file_from(class: Id, name: Sel, path: Id, base: Id) -> Id {
    objc::autorelease(init_file_from(begun(class), name, path, base))
}
extern "C" fn new_file_as_from(class: Id, name: Sel, path: Id, is_folder: bool, base: Id) -> Id {
    objc::autorelease(init_file_as_from(begun(class), name, path, is_folder, base))
}

// What it says.

extern "C" fn written(object: Id, _: Sel) -> Id {
    kept::<Url>(object).written.get()
}
extern "C" fn base(object: Id, _: Sel) -> Id {
    kept::<Url>(object).base.get()
}
extern "C" fn whole(object: Id, name: Sel) -> Id {
    if base(object, name).is_null() { written(object, name) } else { text::make(&all(object).written()) }
}
extern "C" fn absolute(object: Id, name: Sel) -> Id {
    if base(object, name).is_null() { object } else { made(&all(object).written()) }
}
extern "C" fn description(object: Id, name: Sel) -> Id {
    let base = base(object, name);
    if base.is_null() { written(object, name) } else { text::make(&format!("{} -- {}", text::shown(written(object, name)), super::described(base))) }
}
extern "C" fn data(object: Id, name: Sel) -> Id {
    list::data(text::shown(written(object, name)).into_bytes())
}
extern "C" fn path(object: Id, _: Sel) -> Id {
    text::make(&path_of(object))
}
extern "C" fn own_path(object: Id, _: Sel) -> Id {
    text::make(&shown_path(&own(object)))
}
extern "C" fn part<const N: usize>(object: Id, _: Sel) -> Id {
    let all = all(object);
    match N {
        0 => maybe(all.scheme.as_deref()),
        1 => all.user.map_or(null_mut(), |text| plain_text(&text)),
        2 => all.password.map_or(null_mut(), |text| plain_text(&text)),
        3 => all.host.filter(|host| !host.is_empty()).map_or(null_mut(), |text| plain_text(text.trim_matches(['[', ']']))),
        4 => maybe(all.query.as_deref()),
        _ => maybe(all.fragment.as_deref()),
    }
}
fn port_of(all: &Address) -> Id {
    all.port.as_ref().and_then(|port| port.parse::<u64>().ok()).map_or(null_mut(), number::unsigned)
}
extern "C" fn port(object: Id, _: Sel) -> Id {
    port_of(&all(object))
}
extern "C" fn rest(object: Id, name: Sel) -> Id {
    let all = text::shown(whole(object, name));
    text::make(all.split_once(':').map_or(all.as_str(), |two| two.1))
}
extern "C" fn last(object: Id, _: Sel) -> Id {
    let path = path_of(object);
    text::make(if path == "/" { "/" } else { path.rsplit('/').next().unwrap_or_default() })
}
extern "C" fn ending(object: Id, _: Sel) -> Id {
    let path = path_of(object);
    let name = path.rsplit('/').next().unwrap_or_default();
    text::make(name.rsplit_once('.').map_or("", |two| if two.0.is_empty() { "" } else { two.1 }))
}
extern "C" fn components(object: Id, name: Sel) -> Id {
    send!(path(object, name), "pathComponents")
}
extern "C" fn is_file(object: Id, _: Sel) -> bool {
    all(object).scheme.is_some_and(|scheme| scheme.eq_ignore_ascii_case("file"))
}
extern "C" fn is_folder(object: Id, _: Sel) -> bool {
    all(object).path.ends_with('/')
}
extern "C" fn bytes(object: Id, name: Sel) -> *const u8 {
    send!(path(object, name), "UTF8String"; *const u8)
}
extern "C" fn give_bytes(object: Id, _: Sel, to: *mut u8, most: usize) -> bool {
    let path = path_of(object);
    path.len() < most && crate::raw::give(to, most, path.as_bytes())
}
extern "C" fn file_path(object: Id, name: Sel) -> Id {
    if is_file(object, name) { object } else { null_mut() }
}
extern "C" fn reachable(object: Id, _: Sel, wrong: *mut Id) -> bool {
    let is = files::kind(&path_of(object)).is_some();
    if !is {
        super::put_error(wrong, "NSCocoaErrorDomain", 260);
    }
    is
}
extern "C" fn is_equal(object: Id, name: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSURL")) && alike(written(object, name), written(other, name)) && alike(base(object, name), base(other, name))
}
extern "C" fn hash(object: Id, _: Sel) -> usize {
    send!(kept::<Url>(object).written.get(), "hash"; usize)
}

// Others beside it. What is before the path and after it stays.

fn changed(object: Id, change: impl FnOnce(&str) -> String) -> Id {
    let mut address = own(object);
    address.path = change(&address.path);
    let new = made(&address.written());
    kept::<Url>(new).base.set(kept::<Url>(object).base.get());
    new
}
fn add(object: Id, name: Id, is_folder: Option<bool>) -> Id {
    let name = text::shown(name);
    let is_folder = is_folder.unwrap_or_else(|| name.ends_with('/') || is_file(object, core::ptr::null()) && files::kind(&format!("{}/{name}", path_of(object))) == Some(true));
    let part = signed(name.trim_matches('/'), is_letter);
    changed(object, |path| format!("{}{}{part}{}", path.trim_end_matches('/'), if path.is_empty() { "" } else { "/" }, if is_folder { "/" } else { "" }))
}
extern "C" fn with(object: Id, _: Sel, name: Id) -> Id {
    add(object, name, None)
}
extern "C" fn with_kind(object: Id, _: Sel, name: Id, is_folder: bool) -> Id {
    add(object, name, Some(is_folder))
}
extern "C" fn without(object: Id, _: Sel) -> Id {
    changed(object, |path| match path.trim_end_matches('/') {
        "" => format!("{}../", if path.is_empty() { "./" } else { path }),
        rest => rest.rfind('/').map_or_else(|| "./".into(), |n| rest[..=n].into()),
    })
}
extern "C" fn with_ending(object: Id, _: Sel, ending: Id) -> Id {
    let ending = signed(&text::shown(ending), is_letter);
    changed(object, |path| {
        let rest = path.trim_end_matches('/');
        if rest.is_empty() { path.into() } else { format!("{rest}.{ending}{}", &path[rest.len()..]) }
    })
}
extern "C" fn without_ending(object: Id, _: Sel) -> Id {
    changed(object, |path| {
        let rest = path.trim_end_matches('/');
        let from = rest.rfind('/').map_or(0, |n| n + 1);
        match rest[from..].rfind('.') {
            Some(at) if at != 0 => format!("{}{}", &rest[..from + at], &path[rest.len()..]),
            _ => path.into(),
        }
    })
}
extern "C" fn standard(object: Id, _: Sel) -> Id {
    changed(object, plain)
}
extern "C" fn standard_file(object: Id, name: Sel) -> Id {
    if is_file(object, name) { made(&of_path(&wolfos_macho::places::plain(&path_of(object)), None)) } else { object }
}
extern "C" fn real(object: Id, name: Sel) -> Id {
    if !is_file(object, name) {
        return object;
    }
    make(&text::shown(send!(path(object, name), "stringByResolvingSymlinksInPath")))
}

// The parts one by one.

fn parts(object: Id) -> &'static RefCell<Address> {
    &kept::<Parts>(object).0
}
fn read_in(object: Id, text: Option<&str>) -> Id {
    match text.and_then(Address::read) {
        Some(address) => {
            *parts(object).borrow_mut() = address;
            object
        }
        None => {
            objc::release(object);
            null_mut()
        }
    }
}
extern "C" fn parts_init(object: Id, _: Sel, from: Id) -> Id {
    read_in(object, (!from.is_null()).then(|| text::shown(from)).as_deref())
}
extern "C" fn parts_init_url(object: Id, _: Sel, url: Id, whole: bool) -> Id {
    let address = (!url.is_null()).then(|| if whole { all(url) } else { own(url) }.written());
    read_in(object, address.as_deref())
}
extern "C" fn parts_new(class: Id, name: Sel, from: Id) -> Id {
    objc::autorelease(parts_init(begun(class), name, from))
}
extern "C" fn parts_new_url(class: Id, name: Sel, url: Id, whole: bool) -> Id {
    objc::autorelease(parts_init_url(begun(class), name, url, whole))
}
/// None where the parts would be read as others: a path that begins with `//` or not with `/`.
fn parts_written(object: Id) -> Option<String> {
    let all = parts(object).borrow();
    let has_place = all.host.is_some() || all.user.is_some() || all.port.is_some();
    let is_right = if has_place { all.path.is_empty() || all.path.starts_with('/') } else { !all.path.starts_with("//") };
    is_right.then(|| all.written())
}
extern "C" fn parts_text(object: Id, _: Sel) -> Id {
    maybe(parts_written(object).as_deref())
}
extern "C" fn parts_url(object: Id, _: Sel) -> Id {
    parts_written(object).map_or(null_mut(), |text| made(&text))
}
extern "C" fn parts_url_from(object: Id, _: Sel, base: Id) -> Id {
    let class = objc::class("NSURL").cast();
    parts_written(object).map_or(null_mut(), |text| send!(class, "URLWithString:relativeToURL:", text::make(&text), base))
}
extern "C" fn parts_copy(object: Id, _: Sel, _: usize) -> Id {
    let new = objc::new("NSURLComponents");
    parts(new).borrow_mut().clone_from(&parts(object).borrow());
    new
}
extern "C" fn parts_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSURLComponents")) && *parts(object).borrow() == *parts(other).borrow()
}
fn one<const N: usize>(all: &mut Address) -> &mut Option<String> {
    match N {
        0 => &mut all.scheme,
        1 => &mut all.user,
        2 => &mut all.password,
        3 => &mut all.host,
        5 => &mut all.query,
        _ => &mut all.fragment,
    }
}
fn signs_of<const N: usize>(object: Id) -> Option<String> {
    let mut all = parts(object).borrow_mut();
    if N == 4 { Some(all.path.clone()) } else { one::<N>(&mut all).clone() }
}
extern "C" fn signs<const N: usize>(object: Id, _: Sel) -> Id {
    maybe(signs_of::<N>(object).as_deref())
}
extern "C" fn said<const N: usize>(object: Id, _: Sel) -> Id {
    signs_of::<N>(object).map_or(null_mut(), |text| plain_text(&text))
}
fn put_signs<const N: usize>(object: Id, text: Option<String>) {
    let mut all = parts(object).borrow_mut();
    if N == 4 {
        all.path = text.unwrap_or_default();
    } else {
        *one::<N>(&mut all) = text;
    }
}
extern "C" fn say<const N: usize>(object: Id, name: Sel, text: Id) {
    let text = (!text.is_null()).then(|| text::shown(text));
    if N == 0 && text.as_ref().is_some_and(|scheme| !scheme.starts_with(|c: char| c.is_ascii_alphabetic())) {
        super::raise("NSInvalidArgumentException", &format!("*** -[NSURLComponents {}]: invalid characters in scheme", objc::shown(name)));
    }
    put_signs::<N>(object, text.map(|text| if N == 0 { text } else { signed(&text, |ch| sets::may_stand(N - 1, ch)) }));
}
extern "C" fn say_signs<const N: usize>(object: Id, name: Sel, text: Id) {
    let text = (!text.is_null()).then(|| text::shown(text));
    if text.as_ref().is_some_and(|text| text.chars().any(|ch| ch != '%' && !sets::may_stand(N - 1, ch))) {
        super::raise("NSInvalidArgumentException", &format!("*** -[NSURLComponents {}]: invalid characters", objc::shown(name)));
    }
    put_signs::<N>(object, text);
}
extern "C" fn parts_port(object: Id, _: Sel) -> Id {
    port_of(&parts(object).borrow())
}
extern "C" fn parts_set_port(object: Id, _: Sel, port: Id) {
    parts(object).borrow_mut().port = (!port.is_null()).then(|| format!("{}", send!(port, "unsignedLongLongValue"; u64)));
}
extern "C" fn place<const N: usize>(object: Id, _: Sel) -> Range {
    const PARTS: [Part; 8] = [Part::Scheme, Part::User, Part::Password, Part::Host, Part::Path, Part::Query, Part::Fragment, Part::Port];
    parts(object).borrow().place(PARTS[N]).map_or(Range { at: NOT_FOUND, count: 0 }, |range| Range { at: range.start, count: range.len() })
}
extern "C" fn items(object: Id, _: Sel) -> Id {
    let Some(query) = signs_of::<5>(object) else { return null_mut() };
    let all: Vec<Id> = query.split('&').filter(|one| !one.is_empty()).map(|one| {
        let (name, value) = one.split_once('=').map_or((one, None), |two| (two.0, Some(two.1)));
        item(plain_text(name), value.map_or(null_mut(), plain_text))
    }).collect();
    list::make(&all)
}
extern "C" fn set_items(object: Id, _: Sel, all: Id) {
    if all.is_null() {
        return put_signs::<5>(object, None);
    }
    // What is between two of them or between a name and its value is written with a sign in one.
    let signs = |text: Id| signed(&text::shown(text), |ch| !"&=".contains(ch) && sets::may_stand(4, ch));
    let all: Vec<String> = list::items(all).into_iter().map(|one| {
        let it = kept::<Item>(one);
        if it.value.get().is_null() { signs(it.name.get()) } else { format!("{}={}", signs(it.name.get()), signs(it.value.get())) }
    }).collect();
    put_signs::<5>(object, Some(all.join("&")));
}
fn item(name: Id, value: Id) -> Id {
    objc::autorelease(item_init(objc::create(objc::class("NSURLQueryItem"), 0), core::ptr::null(), name, value))
}
extern "C" fn item_init(object: Id, _: Sel, name: Id, value: Id) -> Id {
    let it = kept::<Item>(object);
    it.name.set_copy(name);
    it.value.set_copy(value);
    object
}
extern "C" fn item_new(_: Id, _: Sel, name: Id, value: Id) -> Id {
    item(name, value)
}
extern "C" fn item_name(object: Id, _: Sel) -> Id {
    kept::<Item>(object).name.get()
}
extern "C" fn item_value(object: Id, _: Sel) -> Id {
    kept::<Item>(object).value.get()
}
extern "C" fn item_hash(object: Id, name: Sel) -> usize {
    send!(item_name(object, name), "hash"; usize)
}
extern "C" fn item_equal(object: Id, name: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSURLQueryItem")) && alike(item_name(object, name), item_name(other, name)) && alike(item_value(object, name), item_value(other, name))
}
extern "C" fn item_text(object: Id, name: Sel) -> Id {
    text::make(&format!("{}={}", text::shown(item_name(object, name)), text::shown(item_value(object, name))))
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_CFURLCopyPath" => cf_path as *const (),
        "_CFURLGetPortNumber" => cf_port as *const (),
        _ => return None,
    })
}
extern "C" fn cf_path(url: Id) -> Id {
    objc::retain(text::make(&own(url).path))
}
extern "C" fn cf_port(url: Id) -> i32 {
    let port = port(url, core::ptr::null());
    if port.is_null() { -1 } else { send!(port, "intValue"; i32) }
}
/// Part of a text's own functions: with signs, and without.
pub extern "C" fn with_signs(text: Id, _: Sel, set: Id) -> Id {
    text::make(&signed(&text::shown(text), |ch| text::in_set(set, ch)))
}
pub extern "C" fn without_signs(text: Id, _: Sel) -> Id {
    plain_text(&text::shown(text))
}
