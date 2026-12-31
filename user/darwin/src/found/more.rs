//! Smaller classes of Foundation: failed checks, streams of bytes, files that
//! several programs use, `NSUUID`; and `CFURL` and `CFUUID` (ADR-0582).

use alloc::{format, vec::Vec};
use core::{
    cell::{Cell, RefCell},
    ptr::null_mut,
};

use super::{Held, exception, files, list, one_for_all, put_error, text};
use crate::{
    block,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
    raw::{self, put},
    stdio::Rest,
    sys::sys,
};
use wolfos_winpe::format::Arguments;

/// Bytes that come or go one after the other: a file's, or some that are there.
#[derive(Default)]
struct Stream {
    path: Held,
    bytes: RefCell<Vec<u8>>,
    at: Cell<usize>,
    /// Behind what the file has.
    adds: Cell<bool>,
    file: Cell<Option<i32>>,
    /// 0 not open, 2 open, 5 at the end, 6 closed, 7 wrong.
    state: Cell<usize>,
    wrong: Held,
}
keeps!(Stream);
impl Drop for Stream {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = sys!(3, file);
        }
    }
}
#[derive(Default)]
struct Unique(Cell<[u8; 16]>);
keeps!(Unique);

pub const CLASSES: &[Own] = &[
    Own { name: "NSAssertionHandler", parent: "NSObject", keeps: None, does: does! {
        "handleFailureInMethod:object:file:lineNumber:description:" failed_in_method; "handleFailureInFunction:file:lineNumber:description:" failed_in_function;
    }, class_does: does! { "currentHandler" handler; } },
    Own { name: "NSStream", parent: "NSObject", keeps: keeping::<Stream>(), does: does! {
        "open" open; "close" close; "streamStatus" state; "streamError" wrong; "propertyForKey:" property; "setDelegate:" ignored; "delegate" super::none;
        "scheduleInRunLoop:forMode:" ignored; "removeFromRunLoop:forMode:" ignored;
    }, class_does: &[] },
    Own { name: "NSInputStream", parent: "NSStream", keeps: None, does: does! {
        "initWithFileAtPath:" init_file; "initWithURL:" init_url; "initWithData:" init_data; "read:maxLength:" read; "hasBytesAvailable" has_more;
    }, class_does: does! { "inputStreamWithFileAtPath:" new_file; "inputStreamWithURL:" new_url; "inputStreamWithData:" new_data; } },
    Own { name: "NSOutputStream", parent: "NSStream", keeps: None, does: does! {
        "initToFileAtPath:append:" init_to_file; "initToMemory" block::same; "write:maxLength:" write; "hasSpaceAvailable" has_room;
    }, class_does: does! { "outputStreamToFileAtPath:append:" new_to_file; "outputStreamToMemory" new_to_memory; } },
    // Nobody else here is told of a file: each may have it at once.
    Own { name: "NSFileCoordinator", parent: "NSObject", keeps: None, does: does! {
        "initWithFilePresenter:" block::same_with; "coordinateReadingItemAtURL:options:error:byAccessor:" with_one; "coordinateWritingItemAtURL:options:error:byAccessor:" with_one;
        "coordinateReadingItemAtURL:options:writingItemAtURL:options:error:byAccessor:" with_two; "coordinateWritingItemAtURL:options:writingItemAtURL:options:error:byAccessor:" with_two;
        "itemAtURL:didMoveToURL:" ignored; "itemAtURL:willMoveToURL:" ignored; "cancel" block::nothing;
    }, class_does: does! { "addFilePresenter:" ignored; "removeFilePresenter:" ignored; } },
    Own { name: "NSUUID", parent: "NSObject", keeps: keeping::<Unique>(), does: does! {
        "init" unique_init; "initWithUUIDString:" unique_read; "UUIDString" unique_text; "description" unique_text; "getUUIDBytes:" unique_give; "isEqual:" unique_equal; "hash" unique_hash;
        "copyWithZone:" super::copy_is_itself;
    }, class_does: does! { "UUID" unique_new; } },
    // Mach's names and ports: there are none here, and nobody is found under one.
    Own { name: "NSPort", parent: "NSObject", keeps: None, does: does! { "invalidate" block::nothing; "isValid" no; "machPort" no_port; "scheduleInRunLoop:forMode:" ignored; }, class_does: does! { "port" super::none; } },
    Own { name: "NSMachPort", parent: "NSPort", keeps: None, does: does! { "initWithMachPort:options:" no_machine; "initWithMachPort:" no_machine; }, class_does: does! { "portWithMachPort:" super::none; } },
    Own { name: "NSMachBootstrapServer", parent: "NSObject", keeps: None, does: does! { "portForName:" nobody; "registerPort:name:" no_name; }, class_does: does! { "sharedInstance" names; } },
];

extern "C" fn ignored(_: Id, _: Sel, _: usize) {}
extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
extern "C" fn no_port(_: Id, _: Sel) -> u32 {
    0
}
extern "C" fn no_machine(object: Id, _: Sel, _: u32, _: usize) -> Id {
    objc::release(object);
    null_mut()
}
extern "C" fn names(_: Id, _: Sel) -> Id {
    one_for_all!("NSMachBootstrapServer")
}
extern "C" fn nobody(_: Id, _: Sel, _: Id) -> Id {
    null_mut()
}
extern "C" fn no_name(_: Id, _: Sel, _: Id, _: Id) -> bool {
    false
}

// Checks of the program's that failed.

extern "C" fn handler(_: Id, _: Sel) -> Id {
    one_for_all!("NSAssertionHandler")
}
text::with_words! {
    failed_in_method failed_in_method_words 0 "rdi";
    failed_in_function failed_in_function_words 0 "rdi";
}
fn failed(words: &mut Rest, place: &str) -> ! {
    let (file, line, form) = (words.next() as Id, words.next(), words.next() as Id);
    let said = if form.is_null() { alloc::string::String::new() } else { text::shown(text::format(form, words)) };
    crate::say(&format!("*** Assertion failure in {place}, {}:{line}", text::shown(file)));
    objc::throw(exception("NSInternalInconsistencyException", &said))
}
/// All its words, from the object itself on: there are more than registers.
extern "C" fn failed_in_method_words(words: &mut Rest) {
    let _ = (words.next(), words.next());
    let (name, object) = (words.next() as Sel, words.next() as Id);
    let (sign, class) = if objc::is_class(object) { ('+', objc::class_name(object.cast())) } else { ('-', objc::class_name(objc::class_of(object))) };
    failed(words, &format!("{sign}[{class} {}]", objc::shown(name)));
}
extern "C" fn failed_in_function_words(words: &mut Rest) {
    let _ = (words.next(), words.next());
    let place = text::shown(words.next() as Id);
    failed(words, &place);
}

// Streams.

fn it(object: Id) -> &'static Stream {
    kept::<Stream>(object)
}
fn new_of(class: Id) -> Id {
    objc::autorelease(send!(send!(class, "alloc"), "init"))
}
extern "C" fn init_file(object: Id, _: Sel, path: Id) -> Id {
    it(object).path.set_copy(path);
    object
}
extern "C" fn init_url(object: Id, name: Sel, url: Id) -> Id {
    init_file(object, name, send!(url, "path"))
}
extern "C" fn init_data(object: Id, _: Sel, data: Id) -> Id {
    *it(object).bytes.borrow_mut() = list::bytes_of(data);
    object
}
extern "C" fn new_file(class: Id, name: Sel, path: Id) -> Id {
    init_file(new_of(class), name, path)
}
extern "C" fn new_url(class: Id, name: Sel, url: Id) -> Id {
    init_url(new_of(class), name, url)
}
extern "C" fn new_data(class: Id, name: Sel, data: Id) -> Id {
    init_data(new_of(class), name, data)
}
extern "C" fn init_to_file(object: Id, name: Sel, path: Id, adds: bool) -> Id {
    it(object).adds.set(adds);
    init_file(object, name, path)
}
extern "C" fn new_to_file(class: Id, name: Sel, path: Id, adds: bool) -> Id {
    init_to_file(new_of(class), name, path, adds)
}
extern "C" fn new_to_memory(class: Id, _: Sel) -> Id {
    new_of(class)
}
fn went_wrong(object: Id, code: i32) {
    let mut error = null_mut();
    put_error(&raw mut error, "NSPOSIXErrorDomain", code.into());
    it(object).wrong.set(error);
    it(object).state.set(7);
}
extern "C" fn open(object: Id, _: Sel) {
    let it = it(object);
    if it.state.get() != 0 {
        return;
    }
    if !it.path.get().is_null() {
        let mut path = text::shown(it.path.get()).into_bytes();
        path.push(0);
        // To be read; or written, made if it is not there, from its begin or its end.
        let how = if objc::is_kind(object, objc::class("NSOutputStream")) { 0o1101 & if it.adds.get() { !0o1000 } else { !0 } | if it.adds.get() { 0o2000 } else { 0 } } else { 0 };
        match sys!(2, path.as_ptr(), how | 0o2_000_000, 0o666) {
            Ok(file) => it.file.set(Some(file as i32)),
            Err(code) => return went_wrong(object, code),
        }
    }
    it.state.set(2);
}
extern "C" fn close(object: Id, _: Sel) {
    if let Some(file) = it(object).file.take() {
        let _ = sys!(3, file);
    }
    it(object).state.set(6);
}
extern "C" fn state(object: Id, _: Sel) -> usize {
    it(object).state.get()
}
extern "C" fn wrong(object: Id, _: Sel) -> Id {
    it(object).wrong.get()
}
extern "C" fn read(object: Id, _: Sel, to: *mut u8, most: usize) -> isize {
    let it = it(object);
    match it.state.get() {
        2 => {}
        5 => return 0,
        _ => return -1,
    }
    let count = if let Some(file) = it.file.get() {
        match sys!(0, file, to, most) {
            Ok(count) => count as usize,
            Err(code) => {
                went_wrong(object, code);
                return -1;
            }
        }
    } else {
        let (bytes, at) = (it.bytes.borrow(), it.at.get());
        let count = most.min(bytes.len() - at);
        raw::room(to, count).copy_from_slice(&bytes[at..at + count]);
        it.at.set(at + count);
        count
    };
    if count == 0 && most != 0 {
        it.state.set(5);
    }
    count as isize
}
extern "C" fn has_more(object: Id, _: Sel) -> bool {
    it(object).state.get() == 2 && (it(object).file.get().is_some() || it(object).at.get() < it(object).bytes.borrow().len())
}
extern "C" fn write(object: Id, _: Sel, from: *const u8, count: usize) -> isize {
    let it = it(object);
    if it.state.get() != 2 {
        return -1;
    }
    match it.file.get() {
        Some(file) => match sys!(1, file, from, count) {
            Ok(count) => count as isize,
            Err(code) => {
                went_wrong(object, code);
                -1
            }
        },
        None => {
            let new = raw::bytes(from, count).to_vec();
            it.bytes.borrow_mut().extend(new);
            count as isize
        }
    }
}
extern "C" fn has_room(object: Id, _: Sel) -> bool {
    it(object).state.get() == 2
}
extern "C" fn property(object: Id, _: Sel, key: Id) -> Id {
    let it = it(object);
    if text::shown(key) == "NSStreamDataWrittenToMemoryStreamKey" && it.path.get().is_null() { list::data(it.bytes.borrow().clone()) } else { null_mut() }
}

// Files that others may have too.

extern "C" fn with_one(_: Id, _: Sel, url: Id, _: usize, error: *mut Id, does: Id) {
    raw::maybe(error, null_mut());
    block::call_with(does, url as usize);
}
extern "C" fn with_two(_: Id, _: Sel, a: Id, _: usize, b: Id, _: usize, error: *mut Id, does: Id) {
    raw::maybe(error, null_mut());
    block::call_two(does, a as usize, b as usize);
}

// Names that nobody else has.

fn random() -> [u8; 16] {
    let mut all = [0u8; 16];
    crate::string::arc4random_buf(all.as_mut_ptr(), all.len());
    // The fourth kind: made by chance.
    all[6] = all[6] & 0x0f | 0x40;
    all[8] = all[8] & 0x3f | 0x80;
    all
}
fn unique(object: Id) -> [u8; 16] {
    kept::<Unique>(object).0.get()
}
fn written(all: [u8; 16]) -> alloc::string::String {
    let mut text = alloc::string::String::new();
    for (n, byte) in all.into_iter().enumerate() {
        if matches!(n, 4 | 6 | 8 | 10) {
            text.push('-');
        }
        text += &format!("{byte:02X}");
    }
    text
}
extern "C" fn unique_init(object: Id, _: Sel) -> Id {
    kept::<Unique>(object).0.set(random());
    object
}
extern "C" fn unique_new(class: Id, _: Sel) -> Id {
    new_of(class)
}
extern "C" fn unique_read(object: Id, _: Sel, from: Id) -> Id {
    let from = text::shown(from);
    let digits: Vec<u8> = from.bytes().filter(|&b| b != b'-').collect();
    let mut all = [0; 16];
    let read = digits.len() == 32 && from.len() == 36 && digits.is_ascii()
        && digits.chunks(2).zip(&mut all).all(|(two, to)| core::str::from_utf8(two).ok().and_then(|two| u8::from_str_radix(two, 16).ok()).map(|byte| *to = byte).is_some());
    if !read {
        objc::release(object);
        return null_mut();
    }
    kept::<Unique>(object).0.set(all);
    object
}
extern "C" fn unique_text(object: Id, _: Sel) -> Id {
    text::make(&written(unique(object)))
}
extern "C" fn unique_give(object: Id, _: Sel, to: *mut [u8; 16]) {
    put(to, unique(object));
}
extern "C" fn unique_equal(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSUUID")) && unique(object) == unique(other)
}
extern "C" fn unique_hash(object: Id, _: Sel) -> usize {
    let mut first = [0; 8];
    first.copy_from_slice(&unique(object)[..8]);
    usize::from_le_bytes(first)
}
extern "C" fn cf_unique(_: Id) -> Id {
    objc::new("NSUUID")
}
extern "C" fn cf_unique_text(_: Id, object: Id) -> Id {
    objc::retain(text::make(&written(unique(object))))
}

// `CFURL`.

extern "C" fn cf_url_from_bytes(_: Id, from: *const u8, count: isize, _: bool) -> Id {
    objc::retain(files::make(&alloc::string::String::from_utf8_lossy(raw::bytes(from, count.max(0) as usize))))
}
extern "C" fn cf_url_from_path(_: Id, path: Id, _: isize, _: bool) -> Id {
    objc::retain(files::make(&text::shown(path)))
}
/// `CFURLCreateWithString`: whole, or below another.
extern "C" fn cf_url_from_text(_: Id, from: Id, below: Id) -> Id {
    let from = text::shown(from);
    let whole = if below.is_null() || from.contains("://") {
        from
    } else {
        let below = text::shown(send!(below, "absoluteString"));
        format!("{}/{from}", below.rsplit_once('/').map_or("", |two| two.0))
    };
    objc::retain(send!(objc::class("NSURL").cast(), "URLWithString:", text::make(&whole)))
}
extern "C" fn cf_url_path(url: Id, _: isize) -> Id {
    objc::retain(send!(url, "path"))
}
extern "C" fn cf_url_text(url: Id) -> Id {
    send!(url, "absoluteString")
}
/// A path as bytes with a zero, if there is room.
fn give(path: &[u8], to: *mut u8, room: isize) -> bool {
    let fits = (path.len() as isize) < room;
    if fits {
        raw::room(to, path.len()).copy_from_slice(path);
        put(to.wrapping_add(path.len()), 0);
    }
    fits
}
extern "C" fn cf_url_give(url: Id, _: bool, to: *mut u8, room: isize) -> bool {
    give(text::shown(send!(url, "path")).as_bytes(), to, room)
}
extern "C" fn cf_text_give(path: Id, to: *mut u8, room: isize) -> bool {
    give(text::shown(path).as_bytes(), to, room)
}
extern "C" fn cf_url_last(url: Id) -> Id {
    objc::retain(send!(url, "lastPathComponent"))
}
extern "C" fn cf_url_ending(url: Id) -> Id {
    objc::retain(send!(url, "pathExtension"))
}
extern "C" fn cf_url_with(_: Id, url: Id, part: Id, _: bool) -> Id {
    objc::retain(send!(url, "URLByAppendingPathComponent:", part))
}
extern "C" fn cf_url_without(_: Id, url: Id) -> Id {
    objc::retain(send!(url, "URLByDeletingLastPathComponent"))
}

/// Foundation's numbers for how letters are written, and Core Foundation's.
const WRITTEN: &[(usize, u32)] = &[
    (1, 0x600), (2, 0xb01), (3, 0x920), (4, 0x0800_0100), (5, 0x201), (6, 33), (7, 0xbff), (8, 0xa01), (9, 0x202), (10, 0x100), (11, 0x502), (12, 0x500), (13, 0x503), (14, 0x504), (15, 0x501),
    (21, 0x820), (30, 0), (0x9000_0100, 0x1000_0100), (0x9400_0100, 0x1400_0100), (0x8c00_0100, 0x0c00_0100), (0x9800_0100, 0x1800_0100), (0x9c00_0100, 0x1c00_0100),
];
extern "C" fn encoding_out(of: u32) -> usize {
    WRITTEN.iter().find(|two| two.1 == of).map_or(0x8000_0000 | of as usize, |two| two.0)
}
extern "C" fn encoding_in(of: usize) -> u32 {
    WRITTEN.iter().find(|two| two.0 == of).map_or(of as u32 & 0x7fff_ffff, |two| two.1)
}
/// What a person calls one of Foundation's.
pub extern "C" fn encoding_name(_: Id, _: Sel, of: usize) -> Id {
    text::make(match of {
        1 => "Western (ASCII)",
        2 => "Western (NextStep)",
        3 => "Japanese (EUC)",
        4 => "Unicode (UTF-8)",
        5 => "Western (ISO Latin 1)",
        6 => "Symbol (Mac OS)",
        7 => "Non-lossy ASCII",
        8 => "Japanese (Windows, DOS)",
        9 => "Central European (ISO Latin 2)",
        10 => "Unicode (UTF-16)",
        11 => "Cyrillic (Windows)",
        12 => "Western (Windows Latin 1)",
        13 => "Greek (Windows)",
        14 => "Turkish (Windows Latin 5)",
        15 => "Central European (Windows Latin 2)",
        21 => "Japanese (ISO 2022-JP)",
        30 => "Western (Mac OS Roman)",
        0x9000_0100 => "Unicode (UTF-16BE)",
        0x9400_0100 => "Unicode (UTF-16LE)",
        0x8c00_0100 => "Unicode (UTF-32)",
        0x9800_0100 => "Unicode (UTF-32BE)",
        0x9c00_0100 => "Unicode (UTF-32LE)",
        _ => "",
    })
}
/// `NSIntersectionRange`: what two have in common, or nothing at 0.
extern "C" fn common(a: super::Range, b: super::Range) -> super::Range {
    let (at, end) = (a.at.max(b.at), a.end().min(b.end()));
    if at < end { super::Range { at, count: end - at } } else { super::Range::default() }
}
extern "C" fn both(a: super::Range, b: super::Range) -> super::Range {
    let at = a.at.min(b.at);
    super::Range { at, count: a.end().max(b.end()) - at }
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_CFUUIDCreate" => cf_unique as *const (),
        "_CFUUIDCreateString" => cf_unique_text as *const (),
        "_CFURLCreateFromFileSystemRepresentation" => cf_url_from_bytes as *const (),
        "_CFURLCreateWithFileSystemPath" => cf_url_from_path as *const (),
        "_CFURLCreateWithString" => cf_url_from_text as *const (),
        "_CFURLCopyFileSystemPath" | "_CFURLCopyPath" => cf_url_path as *const (),
        "_CFURLGetString" => cf_url_text as *const (),
        "_CFURLGetFileSystemRepresentation" => cf_url_give as *const (),
        "_CFURLCopyLastPathComponent" => cf_url_last as *const (),
        "_CFURLCopyPathExtension" => cf_url_ending as *const (),
        "_CFURLCreateCopyAppendingPathComponent" => cf_url_with as *const (),
        "_CFURLCreateCopyDeletingLastPathComponent" => cf_url_without as *const (),
        "_CFStringGetFileSystemRepresentation" => cf_text_give as *const (),
        "_CFStringConvertEncodingToNSStringEncoding" => encoding_out as *const (),
        "_CFStringConvertNSStringEncodingToEncoding" => encoding_in as *const (),
        "_NSIntersectionRange" => common as *const (),
        "_NSUnionRange" => both as *const (),
        "_kCFCoreFoundationVersionNumber" => super::value(1677.104f64),
        "_NSStreamDataWrittenToMemoryStreamKey" => super::constant("NSStreamDataWrittenToMemoryStreamKey"),
        _ => return None,
    })
}
