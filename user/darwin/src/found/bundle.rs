//! An application's folder (`NSBundle`), the property lists in it, and what the person
//! chose, which is kept in one (ADR-0569).

use alloc::{borrow::ToOwned, format, string::String, vec::Vec};
use core::{ptr::null_mut, sync::atomic::{AtomicBool, Ordering::Relaxed}};

use super::{Held, dates, files, list, number, one_for_all, put_error, table, text};
use crate::{
    load,
    lock::Shared,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    parts::{self, Part},
    raw::maybe,
};
use wolfos_macho::{
    places,
    plist::{self, Value},
};

#[derive(Default)]
struct Bundle {
    /// Its folder, and what `Info.plist` in it says.
    folder: Held,
    info: Held,
}
keeps!(Bundle);

pub const CLASSES: &[Own] = &[
    Own { name: "NSBundle", parent: "NSObject", keeps: keeping::<Bundle>(), does: does! {
        "initWithPath:" init; "initWithURL:" init_url; "bundlePath" folder; "bundleURL" folder_url; "executablePath" program; "executableURL" program_url; "bundleIdentifier" identifier;
        "infoDictionary" info; "localizedInfoDictionary" info; "objectForInfoDictionaryKey:" said; "resourcePath" resources; "resourceURL" resources_url; "isLoaded" is_loaded; "load" load; "loadAndReturnError:" load_or_why; "preflightAndReturnError:" can_load; "unload" no;
        "principalClass" principal; "classNamed:" class_named; "privateFrameworksPath" frameworks; "builtInPlugInsPath" plugs; "sharedSupportPath" support;
        "pathForResource:ofType:" resource; "pathForResource:ofType:inDirectory:" resource_in; "URLForResource:withExtension:" resource_url; "URLForResource:withExtension:subdirectory:" resource_url_in;
        "localizedStringForKey:value:table:" localized; "localizations" languages; "preferredLocalizations" languages; "developmentLocalization" development;
    }, class_does: does! {
        "mainBundle" main; "bundleForClass:" of_class; "allBundles" applications; "allFrameworks" all_frameworks; "bundleWithPath:" new; "bundleWithURL:" new_url; "bundleWithIdentifier:" named;
    } },
    Own { name: "NSPropertyListSerialization", parent: "NSObject", keeps: None, does: &[], class_does: does! {
        "propertyListWithData:options:format:error:" from_data; "dataWithPropertyList:format:options:error:" to_data; "propertyList:isValidForFormat:" is_fit;
    } },
];

extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}

// Property lists as objects.

pub fn object(value: &Value) -> Id {
    match value {
        Value::Text(value) => text::make(value),
        Value::Whole(value) => number::whole(*value),
        Value::Real(value) => number::real(*value),
        Value::Is(value) => number::truth(*value),
        Value::Nth(value) => number::unsigned(*value),
        Value::Date(value) => dates::make(*value),
        Value::Data(value) => list::data(value.clone()),
        Value::List(all) => list::make(&all.iter().map(object).collect::<Vec<_>>()),
        Value::Table(all) => table::make(&all.iter().map(|(key, value)| (text::make(key), object(value))).collect::<Vec<_>>()),
    }
}
/// None if it is, or has in it, what no property list can have.
pub fn value(object: Id, depth: usize) -> Option<Value> {
    let is = |class: &str| objc::is_kind(object, objc::class(class));
    if object.is_null() || depth == 64 {
        return None;
    }
    Some(if is("NSString") {
        Value::Text(text::shown(object))
    } else if is("NSNumber") {
        match number::number(object) {
            number::Number::Truth(value) => Value::Is(value),
            number::Number::Whole(value, _) => Value::Whole(value),
            number::Number::Unsigned(value) => Value::Whole(value as i64),
            number::Number::Real(value, _) => Value::Real(value),
            number::Number::Decimal(_) => Value::Real(send!(object, "doubleValue"; f64)),
        }
    } else if is("NSDate") {
        Value::Date(dates::seconds(object))
    } else if is("NSData") {
        Value::Data(list::bytes_of(object))
    } else if is("NSArray") {
        Value::List(list::items(object).into_iter().map(|one| value(one, depth + 1)).collect::<Option<_>>()?)
    } else if is("NSDictionary") {
        let mut all = Vec::new();
        for (key, one) in table::pairs(object) {
            let Some(Value::Text(key)) = value(key, depth + 1) else { return None };
            all.push((key, value(one, depth + 1)?));
        }
        // Whoever compares two files finds the same in the same order.
        all.sort_by(|a, b| a.0.cmp(&b.0));
        Value::Table(all)
    } else {
        return None;
    })
}

/// The list in a file, if it is of that class.
pub fn from_file(path: &str, class: &str) -> Id {
    let found = list::read_file(path).and_then(|bytes| plist::read(&bytes)).map_or(null_mut(), |value| object(&value));
    if !found.is_null() && objc::is_kind(found, objc::class(class)) { found } else { null_mut() }
}
pub fn to_file(object: Id, path: &str) -> bool {
    value(object, 0).is_some_and(|value| {
        // Whole or not at all.
        let new = format!("{path}.new");
        list::write_file(&new, plist::write(&value).as_bytes()) && files::put_in_place(&new, path)
    })
}

const WRONG: i64 = 3840;
/// NSPropertyListBinaryFormat_v1_0; the other is NSPropertyListXMLFormat_v1_0, 100.
const BINARY: usize = 200;
extern "C" fn from_data(_: Id, _: Sel, data: Id, _: usize, format: *mut usize, error: *mut Id) -> Id {
    let bytes = if data.is_null() { Vec::new() } else { list::bytes_of(data) };
    let Some(value) = plist::read(&bytes) else {
        put_error(error, "NSCocoaErrorDomain", WRONG);
        return null_mut();
    };
    maybe(format, if bytes.starts_with(b"bplist0") { BINARY } else { 100 });
    object(&value)
}
extern "C" fn to_data(_: Id, _: Sel, object: Id, format: usize, _: usize, error: *mut Id) -> Id {
    match value(object, 0) {
        Some(value) => list::data(if format == BINARY { plist::write_binary(&value) } else { plist::write(&value).into_bytes() }),
        None => {
            put_error(error, "NSCocoaErrorDomain", 3851);
            null_mut()
        }
    }
}
extern "C" fn is_fit(_: Id, _: Sel, object: Id, _: usize) -> bool {
    value(object, 0).is_some()
}

// The folder.

fn bundle(object: Id) -> &'static Bundle {
    kept::<Bundle>(object)
}
/// How a folder is laid out: where the code, `Info.plist` and the files are in it.
struct Layout {
    code: &'static str,
    info: &'static str,
    files: &'static str,
}
fn layout(folder: &str) -> Layout {
    let has = |name: &str| files::kind(&format!("{folder}/{name}")) == Some(true);
    if has("Contents") {
        Layout { code: "/Contents/MacOS", info: "/Contents/Info.plist", files: "/Contents/Resources" }
    } else if folder.ends_with(".framework") && has("Resources") {
        Layout { code: "", info: "/Resources/Info.plist", files: "/Resources" }
    } else if folder.ends_with(".framework") && has("Versions/A/Resources") {
        // One whose links were lost on the way.
        Layout { code: "/Versions/A", info: "/Versions/A/Resources/Info.plist", files: "/Versions/A/Resources" }
    } else {
        Layout { code: "", info: "/Info.plist", files: "" }
    }
}
fn place(object: Id) -> String {
    let folder = text::shown(folder(object, core::ptr::null()));
    String::from(folder.trim_end_matches('/'))
}
extern "C" fn main(_: Id, _: Sel) -> Id {
    one_for_all!("NSBundle")
}
/// Those besides the program's, one for each folder. They stay.
static KNOWN: Shared<Vec<(String, usize)>> = Shared::new(Vec::new());
/// Of the folder that has a part's code; None if that is no bundle.
fn of_part(part: &Part) -> Option<Id> {
    if core::ptr::eq(part, parts::program()) {
        return Some(main(null_mut(), core::ptr::null()));
    }
    let path = part.path();
    // As the libraries are asked for, there may be steps back in it.
    let path = places::plain(&path);
    let found = new(null_mut(), core::ptr::null(), text::make(places::whole(&path)?));
    (!found.is_null()).then_some(found)
}
extern "C" fn of_class(_: Id, name: Sel, class: Id) -> Id {
    parts::at(class as usize).and_then(of_part).unwrap_or_else(|| main(null_mut(), name))
}
fn those(wanted: impl Fn(&str) -> bool) -> Id {
    let mut all: Vec<Id> = Vec::new();
    for one in parts::all().filter_map(of_part) {
        if !all.contains(&one) && wanted(&place(one)) {
            all.push(one);
        }
    }
    list::make(&all)
}
extern "C" fn applications(_: Id, _: Sel) -> Id {
    those(|folder| !folder.ends_with(".framework"))
}
extern "C" fn all_frameworks(_: Id, _: Sel) -> Id {
    those(|folder| folder.ends_with(".framework"))
}

// The code in it.

fn part(object: Id) -> Option<&'static Part> {
    let path = program(object, core::ptr::null());
    if path.is_null() { None } else { load::loaded(&text::shown(path)) }
}
extern "C" fn is_loaded(object: Id, _: Sel) -> bool {
    part(object).is_some()
}
extern "C" fn load(object: Id, name: Sel) -> bool {
    load_or_why(object, name, null_mut())
}
extern "C" fn load_or_why(object: Id, name: Sel, error: *mut Id) -> bool {
    let path = program(object, name);
    // NSFileNoSuchFileError, NSExecutableLoadError
    let done = if path.is_null() { Err(4) } else { load::open(&text::shown(path)).map(|_| ()).map_err(|_| 3587) };
    if let Err(code) = done {
        put_error(error, "NSCocoaErrorDomain", code);
    }
    done.is_ok()
}
extern "C" fn can_load(object: Id, name: Sel, error: *mut Id) -> bool {
    let path = program(object, name);
    let can = !path.is_null() && files::kind(&text::shown(path)) == Some(false);
    if !can {
        put_error(error, "NSCocoaErrorDomain", 4);
    }
    can
}
/// The class `Info.plist` names, or the first there is in the code.
extern "C" fn principal(object: Id, name: Sel) -> Id {
    if !load(object, name) {
        return null_mut();
    }
    let said = says(object, "NSPrincipalClass");
    let found: Id = if said.is_null() { null_mut() } else { objc::class(&text::shown(said)).cast() };
    if found.is_null() { part(object).and_then(|part| part.first_class()).unwrap_or(null_mut()) } else { found }
}
extern "C" fn class_named(object: Id, name: Sel, wanted: Id) -> Id {
    if load(object, name) { objc::class(&text::shown(wanted)).cast() } else { null_mut() }
}
fn below(object: Id, name: &str) -> Id {
    text::make(&format!("{}/Contents/{name}", place(object)))
}
extern "C" fn frameworks(object: Id, _: Sel) -> Id {
    below(object, "Frameworks")
}
extern "C" fn plugs(object: Id, _: Sel) -> Id {
    below(object, "PlugIns")
}
extern "C" fn support(object: Id, _: Sel) -> Id {
    below(object, "SharedSupport")
}

fn set(object: Id, path: &str) -> Id {
    if files::kind(path) != Some(true) {
        objc::release(object);
        return null_mut();
    }
    bundle(object).folder.set(text::make(if path.len() > 1 { path.trim_end_matches('/') } else { path }));
    object
}
extern "C" fn init(object: Id, _: Sel, path: Id) -> Id {
    set(object, &text::shown(path))
}
extern "C" fn init_url(object: Id, _: Sel, url: Id) -> Id {
    set(object, &files::path_of(url))
}
extern "C" fn new(_: Id, name: Sel, path: Id) -> Id {
    let wanted = places::plain(&text::shown(path));
    if wanted == place(main(null_mut(), name)) {
        return main(null_mut(), name);
    }
    let known = |all: &[(String, usize)]| all.iter().find(|(folder, _)| *folder == wanted).map(|(_, known)| *known as Id);
    if let Some(known) = known(&KNOWN.take()) {
        return known;
    }
    let new = init(objc::create(objc::class("NSBundle"), 0), name, text::make(&wanted));
    if new.is_null() {
        return new;
    }
    let mut all = KNOWN.take();
    // Another thread may have been quicker.
    let first = known(&all);
    if first.is_none() {
        all.push((wanted, new as usize));
    }
    drop(all);
    if first.is_some() {
        objc::release(new);
    }
    first.unwrap_or(new)
}
extern "C" fn new_url(class: Id, name: Sel, url: Id) -> Id {
    new(class, name, text::make(&files::path_of(url)))
}
extern "C" fn named(_: Id, name: Sel, wanted: Id) -> Id {
    if wanted.is_null() {
        return wanted;
    }
    let wanted = text::shown(wanted);
    let known: Vec<Id> = KNOWN.take().iter().map(|(_, known)| *known as Id).collect();
    core::iter::once(main(null_mut(), name)).chain(parts::all().filter_map(of_part)).chain(known).find(|one| {
        let own = identifier(*one, name);
        !own.is_null() && text::shown(own) == wanted
    }).unwrap_or(null_mut())
}
extern "C" fn folder(object: Id, _: Sel) -> Id {
    let known = bundle(object).folder.get();
    if known.is_null() {
        bundle(object).folder.set(text::make(&{
            let path = super::path();
            places::whole(&path).unwrap_or(places::folder(&path)).to_owned()
        }));
    }
    bundle(object).folder.get()
}
extern "C" fn folder_url(object: Id, name: Sel) -> Id {
    files::make(&text::shown(folder(object, name)))
}
extern "C" fn info(object: Id, _: Sel) -> Id {
    if bundle(object).info.get().is_null() {
        let found = from_file(&format!("{0}{1}", place(object), layout(&place(object)).info), "NSDictionary");
        bundle(object).info.set(if found.is_null() { table::make(&[]) } else { found });
    }
    bundle(object).info.get()
}
fn says(object: Id, key: &str) -> Id {
    table::get_value(info(object, core::ptr::null()), key)
}
/// Whether the program's own bundle says yes to it.
pub fn says_yes(key: &str) -> bool {
    let said = says(main(null_mut(), core::ptr::null()), key);
    !said.is_null() && send!(said, "boolValue"; bool)
}
extern "C" fn said(object: Id, _: Sel, key: Id) -> Id {
    says(object, &text::shown(key))
}
extern "C" fn identifier(object: Id, _: Sel) -> Id {
    says(object, "CFBundleIdentifier")
}
extern "C" fn program(object: Id, name: Sel) -> Id {
    if object == main(null_mut(), name) {
        return text::make(&super::path());
    }
    let program = says(object, "CFBundleExecutable");
    if program.is_null() { program } else { text::make(&format!("{0}{1}/{2}", place(object), layout(&place(object)).code, text::shown(program))) }
}
extern "C" fn program_url(object: Id, name: Sel) -> Id {
    let path = program(object, name);
    if path.is_null() { path } else { files::make(&text::shown(path)) }
}
extern "C" fn resources(object: Id, name: Sel) -> Id {
    let folder = folder(object, name);
    match layout(&place(object)).files {
        "" => folder,
        files => text::make(&format!("{}{files}", place(object))),
    }
}
extern "C" fn resources_url(object: Id, name: Sel) -> Id {
    files::make(&text::shown(resources(object, name)))
}

/// The folders of a language, the one the person reads first. WolfDarwin says to
/// programs that this is English.
const LANGUAGES: [&str; 5] = ["en.lproj/", "en_US.lproj/", "en-US.lproj/", "English.lproj/", "Base.lproj/"];
extern "C" fn languages(_: Id, _: Sel) -> Id {
    list::make(&[text::make("en")])
}
extern "C" fn development(object: Id, _: Sel) -> Id {
    let said = says(object, "CFBundleDevelopmentRegion");
    if said.is_null() { text::make("en") } else { said }
}
/// A file among an application's own, in no language or in the person's.
fn find(object: Id, wanted: Id, kind: Id, within: Id) -> Option<String> {
    let shown = |text: Id| if text.is_null() { String::new() } else { text::shown(text) };
    let (name, kind, within) = (shown(wanted), shown(kind), shown(within));
    if name.is_empty() {
        return None;
    }
    let kind = kind.trim_start_matches('.');
    let point = if kind.is_empty() { "" } else { "." };
    let mut start = shown(resources(object, core::ptr::null()));
    start.truncate(start.trim_end_matches('/').len());
    if !within.is_empty() {
        start += &format!("/{}", within.trim_matches('/'));
    }
    [""].iter().chain(&LANGUAGES).map(|language| format!("{start}/{language}{name}{point}{kind}")).find(|path| files::kind(path).is_some())
}
extern "C" fn resource_in(object: Id, _: Sel, wanted: Id, kind: Id, within: Id) -> Id {
    find(object, wanted, kind, within).map_or(null_mut(), |path| text::make(&path))
}
extern "C" fn resource(object: Id, name: Sel, wanted: Id, kind: Id) -> Id {
    resource_in(object, name, wanted, kind, null_mut())
}
extern "C" fn resource_url_in(object: Id, _: Sel, wanted: Id, kind: Id, within: Id) -> Id {
    find(object, wanted, kind, within).map_or(null_mut(), |path| files::make(&path))
}
extern "C" fn resource_url(object: Id, name: Sel, wanted: Id, kind: Id) -> Id {
    resource_url_in(object, name, wanted, kind, null_mut())
}
extern "C" fn localized(object: Id, _: Sel, key: Id, value: Id, within: Id) -> Id {
    let named = if within.is_null() || text::units(within).is_empty() { text::make("Localizable") } else { within };
    let path = find(object, named, text::make("strings"), null_mut());
    let wanted = if key.is_null() { String::new() } else { text::shown(key) };
    let all = path.and_then(|path| list::read_file(&path)).and_then(|bytes| plist::strings(&bytes));
    if let Some((_, found)) = all.and_then(|all| all.into_iter().find(|(key, _)| *key == wanted)) {
        return text::make(&found);
    }
    if value.is_null() || text::units(value).is_empty() { key } else { value }
}

// What the person chose: `NSUserDefaults` is in `table.rs`.

static CHANGED: AtomicBool = AtomicBool::new(false);
pub fn changed() {
    CHANGED.store(true, Relaxed);
    crate::kit::bind::chosen_changed();
}
/// The file an application's choices are in: by its identifier, or a plain program's name.
fn chosen_file() -> String {
    let name = identifier(main(null_mut(), core::ptr::null()), core::ptr::null());
    let name = if name.is_null() { super::program_name() } else { text::shown(name).replace('/', "_") };
    format!("{}/Library/Preferences/{name}.plist", text::home())
}
pub fn chosen() -> Id {
    from_file(&chosen_file(), "NSDictionary")
}
/// Whether all is on the disk now.
pub fn keep(all: Id) -> bool {
    if !CHANGED.swap(false, Relaxed) {
        return true;
    }
    let file = chosen_file();
    let folder = file.rsplit_once('/').map_or("/", |two| two.0);
    let manager = send!(objc::class("NSFileManager").cast(), "defaultManager");
    let there = send!(manager, "createDirectoryAtPath:withIntermediateDirectories:attributes:error:", text::make(folder), true, null_mut::<u8>(), null_mut::<Id>(); bool);
    let done = there && to_file(all, &file);
    if !done {
        changed();
    }
    done
}

// Core Foundation.

extern "C" fn cf_main() -> Id {
    main(null_mut(), core::ptr::null())
}
extern "C" fn cf_named(name: Id) -> Id {
    named(null_mut(), core::ptr::null(), name)
}
extern "C" fn cf_said(object: Id, key: Id) -> Id {
    said(object, core::ptr::null(), key)
}
extern "C" fn cf_info(object: Id) -> Id {
    info(object, core::ptr::null())
}
extern "C" fn cf_identifier(object: Id) -> Id {
    identifier(object, core::ptr::null())
}
// Those with Copy in their name give one that the program lets go.
extern "C" fn cf_folder(object: Id) -> Id {
    objc::retain(folder_url(object, core::ptr::null()))
}
extern "C" fn cf_program(object: Id) -> Id {
    objc::retain(program_url(object, core::ptr::null()))
}
extern "C" fn cf_resources(object: Id) -> Id {
    objc::retain(resources_url(object, core::ptr::null()))
}
extern "C" fn cf_resource(object: Id, wanted: Id, kind: Id, within: Id) -> Id {
    objc::retain(resource_url_in(object, core::ptr::null(), wanted, kind, within))
}
extern "C" fn cf_localized(object: Id, key: Id, value: Id, within: Id) -> Id {
    objc::retain(localized(object, core::ptr::null(), key, value, within))
}

// `CFPreferences`: the same choices, and those of other programs in their files.

/// Whose they are: None for this program.
fn other(whose: Id) -> Option<String> {
    let name = text::shown(whose);
    let own = identifier(main(null_mut(), core::ptr::null()), core::ptr::null());
    (name != "kCFPreferencesCurrentApplication" && (own.is_null() || text::shown(own) != name)).then_some(name)
}
fn file_of(whose: &str) -> String {
    let name = if whose == "kCFPreferencesAnyApplication" { ".GlobalPreferences" } else { whose };
    format!("{}/Library/Preferences/{}.plist", text::home(), name.replace('/', "_"))
}
fn own_choices() -> Id {
    send!(objc::class("NSUserDefaults").cast(), "standardUserDefaults")
}
/// The program lets it go.
extern "C" fn choice_of(key: Id, whose: Id) -> Id {
    let from = match other(whose) {
        None => own_choices(),
        Some(whose) => from_file(&file_of(&whose), "NSDictionary"),
    };
    if from.is_null() { from } else { objc::retain(send!(from, "objectForKey:", key)) }
}
extern "C" fn choice_as(key: Id, whose: Id, _: Id, _: Id) -> Id {
    choice_of(key, whose)
}
extern "C" fn set_choice_of(key: Id, value: Id, whose: Id) {
    let Some(whose) = other(whose) else {
        return if value.is_null() { send!(own_choices(), "removeObjectForKey:", key; ()) } else { send!(own_choices(), "setObject:forKey:", value, key; ()) };
    };
    let file = file_of(&whose);
    let there = from_file(&file, "NSDictionary");
    let all = objc::autorelease(if there.is_null() { objc::new("NSMutableDictionary") } else { send!(there, "mutableCopy") });
    if value.is_null() {
        send!(all, "removeObjectForKey:", key; ());
    } else {
        send!(all, "setObject:forKey:", value, key; ());
    }
    let folder = file.rsplit_once('/').map_or("/", |two| two.0);
    send!(send!(objc::class("NSFileManager").cast(), "defaultManager"), "createDirectoryAtPath:withIntermediateDirectories:attributes:error:", text::make(folder), true, null_mut::<u8>(), null_mut::<Id>(); bool);
    to_file(all, &file);
}
extern "C" fn set_choice_as(key: Id, value: Id, whose: Id, _: Id, _: Id) {
    set_choice_of(key, value, whose);
}
/// Those of others are written at once.
extern "C" fn keep_choices(whose: Id) -> bool {
    other(whose).is_some() || send!(own_choices(), "synchronize"; bool)
}
extern "C" fn keep_choices_as(whose: Id, _: Id, _: Id) -> bool {
    keep_choices(whose)
}
/// A number or a truth, and whether there was one.
fn choice_with<T>(key: Id, whose: Id, good: *mut bool, take: impl FnOnce(Id) -> T, none: T) -> T {
    let found = objc::autorelease(choice_of(key, whose));
    let is_one = !found.is_null() && objc::is_kind(found, objc::class("NSNumber"));
    crate::raw::maybe(good, is_one);
    if is_one { take(found) } else { none }
}
extern "C" fn choice_truth(key: Id, whose: Id, good: *mut bool) -> bool {
    choice_with(key, whose, good, |found| send!(found, "boolValue"; bool), false)
}
extern "C" fn choice_whole(key: Id, whose: Id, good: *mut bool) -> i64 {
    choice_with(key, whose, good, |found| send!(found, "longLongValue"; i64), 0)
}
/// The program lets them go.
extern "C" fn cf_new(_: Id, url: Id) -> Id {
    objc::retain(send!(objc::class("NSBundle").cast(), "bundleWithPath:", text::make(&super::files::path_of(url))))
}
extern "C" fn cf_info_in(url: Id) -> Id {
    let bundle = objc::autorelease(cf_new(null_mut(), url));
    if bundle.is_null() { bundle } else { objc::retain(info(bundle, core::ptr::null())) }
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_CFBundleGetMainBundle" => cf_main as *const (),
        "_CFBundleGetBundleWithIdentifier" => cf_named as *const (),
        "_CFBundleGetValueForInfoDictionaryKey" => cf_said as *const (),
        "_CFBundleGetInfoDictionary" => cf_info as *const (),
        "_CFBundleGetIdentifier" => cf_identifier as *const (),
        "_CFBundleCopyBundleURL" => cf_folder as *const (),
        "_CFBundleCopyExecutableURL" => cf_program as *const (),
        "_CFBundleCopyResourcesDirectoryURL" => cf_resources as *const (),
        "_CFBundleCopyResourceURL" => cf_resource as *const (),
        "_CFBundleCopyLocalizedString" => cf_localized as *const (),
        "_CFBundleCreate" => cf_new as *const (),
        "_CFBundleCopyInfoDictionaryInDirectory" => cf_info_in as *const (),
        "_CFPreferencesCopyAppValue" => choice_of as *const (),
        "_CFPreferencesCopyValue" => choice_as as *const (),
        "_CFPreferencesSetAppValue" => set_choice_of as *const (),
        "_CFPreferencesSetValue" => set_choice_as as *const (),
        "_CFPreferencesAppSynchronize" => keep_choices as *const (),
        "_CFPreferencesSynchronize" => keep_choices_as as *const (),
        "_CFPreferencesGetAppBooleanValue" => choice_truth as *const (),
        "_CFPreferencesGetAppIntegerValue" => choice_whole as *const (),
        "_kCFBundleIdentifierKey" => super::constant("CFBundleIdentifier"),
        "_kCFBundleNameKey" => super::constant("CFBundleName"),
        "_kCFBundleVersionKey" => super::constant("CFBundleVersion"),
        "_kCFBundleExecutableKey" => super::constant("CFBundleExecutable"),
        _ if name.starts_with("_kCFPreferences") => super::constant(&name[1..]),
        _ => return None,
    })
}
