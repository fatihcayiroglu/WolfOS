//! `NSTask`, `NSPipe` and `NSFileHandle`: other programs and what is told to and
//! by them; and `NSURLRequest`, what is to be asked of somewhere (ADR-0583).

use alloc::{format, string::String, vec::Vec};
use core::{
    cell::Cell,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicU32, Ordering::*},
};

use super::{Held, constant, dates, list, number, on_main, put_error, raise, run, text};
use crate::{
    block,
    lock::{Shared, wait, wake},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw, spawn,
    sys::{self, sys},
    thread,
};
use wolfos_macho::abi::errno;

/// `NSFileHandle`
struct Handle {
    file: AtomicI32,
    /// It ends with this object.
    own: Cell<bool>,
    hears: Shared<Held>,
    /// One more with each block that is to hear, which ends those before.
    turn: AtomicU32,
}
impl Default for Handle {
    fn default() -> Self {
        Self { file: AtomicI32::new(-1), own: Cell::new(false), hears: Shared::new(Held::default()), turn: AtomicU32::new(0) }
    }
}
impl Handle {
    fn close(&self) -> bool {
        self.turn.fetch_add(1, AcqRel);
        let file = self.file.swap(-1, AcqRel);
        file >= 0 && sys!(3, file).is_ok()
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        if self.own.get() {
            self.close();
        }
    }
}
keeps!(Handle);
#[derive(Default)]
struct Pipe {
    from: Held,
    to: Held,
}
keeps!(Pipe);
#[derive(Default)]
struct Task {
    path: Held,
    words: Held,
    around: Held,
    folder: Held,
    /// In, out and what went wrong: a pipe, a handle, or nothing for this program's own.
    files: [Held; 3],
    then: Held,
    process: AtomicI32,
    /// 0 not begun, 1 runs, 2 is over.
    state: AtomicU32,
    status: AtomicI32,
    /// Those who had to know were told.
    told: AtomicBool,
}
keeps!(Task);
#[derive(Default)]
struct Request {
    at: Held,
    method: Held,
    heads: Held,
    body: Held,
    policy: Cell<usize>,
    time: Cell<f64>,
}
keeps!(Request);

pub const CLASSES: &[Own] = &[
    Own { name: "NSFileHandle", parent: "NSObject", keeps: keeping::<Handle>(), does: does! {
        "initWithFileDescriptor:" init; "initWithFileDescriptor:closeOnDealloc:" init_own; "fileDescriptor" file; "availableData" some; "readDataToEndOfFile" rest; "readDataOfLength:" read;
        "readDataToEndOfFileAndReturnError:" rest_or; "readDataUpToLength:error:" read_or; "writeData:" write; "writeData:error:" write_or; "offsetInFile" place; "getOffset:error:" place_or;
        "seekToEndOfFile" to_end; "seekToEndReturningOffset:error:" to_end_or; "seekToFileOffset:" to; "seekToOffset:error:" to_or; "truncateFileAtOffset:" cut; "truncateAtOffset:error:" cut_or;
        "synchronizeFile" keep; "synchronizeAndReturnError:" keep_or; "closeFile" close; "closeAndReturnError:" close_or; "readInBackgroundAndNotify" read_behind; "readInBackgroundAndNotifyForModes:" read_behind;
        "readToEndOfFileInBackgroundAndNotify" rest_behind; "readToEndOfFileInBackgroundAndNotifyForModes:" rest_behind; "waitForDataInBackgroundAndNotify" wait_behind; "waitForDataInBackgroundAndNotifyForModes:" wait_behind;
        "readabilityHandler" hearer; "setReadabilityHandler:" set_hearer;
    }, class_does: does! {
        "fileHandleForReadingAtPath:" open::<0>; "fileHandleForWritingAtPath:" open::<1>; "fileHandleForUpdatingAtPath:" open::<2>; "fileHandleForReadingFromURL:error:" open_url::<0>;
        "fileHandleForWritingToURL:error:" open_url::<1>; "fileHandleForUpdatingURL:error:" open_url::<2>; "fileHandleWithStandardInput" standard::<0>; "fileHandleWithStandardOutput" standard::<1>;
        "fileHandleWithStandardError" standard::<2>; "fileHandleWithNullDevice" nowhere;
    } },
    Own { name: "NSPipe", parent: "NSObject", keeps: keeping::<Pipe>(), does: does! { "init" pipe_init; "fileHandleForReading" pipe_from; "fileHandleForWriting" pipe_to; }, class_does: does! { "pipe" pipe; } },
    Own { name: "NSTask", parent: "NSObject", keeps: keeping::<Task>(), does: does! {
        "launchPath" path; "setLaunchPath:" set_path; "executableURL" path_url; "setExecutableURL:" set_path_url; "arguments" words; "setArguments:" set_words; "environment" around; "setEnvironment:" set_around;
        "currentDirectoryPath" folder; "setCurrentDirectoryPath:" set_folder; "currentDirectoryURL" folder_url; "setCurrentDirectoryURL:" set_folder_url;
        "standardInput" given::<0>; "setStandardInput:" give::<0>; "standardOutput" given::<1>; "setStandardOutput:" give::<1>; "standardError" given::<2>; "setStandardError:" give::<2>;
        "launch" launch; "launchAndReturnError:" launch_or; "waitUntilExit" wait_end; "isRunning" runs; "processIdentifier" process; "terminationStatus" status; "terminationReason" reason;
        "terminate" send_it::<15>; "interrupt" send_it::<2>; "suspend" stop_it::<17>; "resume" stop_it::<19>; "terminationHandler" then; "setTerminationHandler:" set_then;
    }, class_does: does! { "launchedTaskWithLaunchPath:arguments:" launched; "launchedTaskWithExecutableURL:arguments:error:terminationHandler:" launched_or; } },
    Own { name: "NSURLRequest", parent: "NSObject", keeps: keeping::<Request>(), does: does! {
        "initWithURL:" ask_init; "initWithURL:cachePolicy:timeoutInterval:" ask_init_as; "URL" ask_url; "mainDocumentURL" ask_url; "HTTPMethod" ask_method; "HTTPBody" ask_body; "allHTTPHeaderFields" ask_heads;
        "valueForHTTPHeaderField:" ask_head; "cachePolicy" ask_policy; "timeoutInterval" ask_time; "copyWithZone:" ask_copy; "mutableCopyWithZone:" ask_mutable;
    }, class_does: does! { "requestWithURL:" ask_new; "requestWithURL:cachePolicy:timeoutInterval:" ask_new_as; } },
    Own { name: "NSMutableURLRequest", parent: "NSURLRequest", keeps: None, does: does! {
        "setURL:" ask_set_url; "setMainDocumentURL:" block::nothing; "setHTTPMethod:" ask_set_method; "setHTTPBody:" ask_set_body; "setAllHTTPHeaderFields:" ask_set_heads; "setValue:forHTTPHeaderField:" ask_set_head;
        "addValue:forHTTPHeaderField:" ask_add_head; "setCachePolicy:" ask_set_policy; "setTimeoutInterval:" ask_set_time;
    }, class_does: &[] },
];

// Files that are open.

fn handle(object: Id) -> &'static Handle {
    kept::<Handle>(object)
}
/// With an object of the class for a file that ends with it.
fn of_file(file: i32) -> Id {
    objc::autorelease(init_own(objc::create(objc::class("NSFileHandle"), 0), null(), file, true))
}
extern "C" fn init(object: Id, name: Sel, file: i32) -> Id {
    init_own(object, name, file, false)
}
extern "C" fn init_own(object: Id, _: Sel, file: i32, own: bool) -> Id {
    let it = handle(object);
    it.file.store(file, Release);
    it.own.set(own);
    object
}
extern "C" fn file(object: Id, _: Sel) -> i32 {
    match handle(object).file.load(Acquire) {
        -1 => raise("NSFileHandleOperationException", "*** -[NSFileHandle fileDescriptor]: it was closed"),
        file => file,
    }
}
/// To read, to write, and both, as Linux says it.
fn open_file<const HOW: u32>(path: &str) -> Result<Id, i32> {
    let name = [path.as_bytes(), b"\0"].concat();
    sys!(2, name.as_ptr(), 0x8_0000 | HOW).map(|file| of_file(file as i32))
}
extern "C" fn open<const HOW: u32>(_: Id, _: Sel, path: Id) -> Id {
    if path.is_null() { path } else { open_file::<HOW>(&text::shown(path)).unwrap_or(null_mut()) }
}
extern "C" fn open_url<const HOW: u32>(_: Id, _: Sel, at: Id, wrong: *mut Id) -> Id {
    open_file::<HOW>(&super::files::path_of(at)).unwrap_or_else(|errno| {
        put_error(wrong, "NSPOSIXErrorDomain", errno.into());
        null_mut()
    })
}
extern "C" fn standard<const FILE: i32>(_: Id, _: Sel) -> Id {
    static ALL: [AtomicPtr<u8>; 3] = [const { AtomicPtr::new(null_mut()) }; 3];
    let object = super::only("NSFileHandle", &ALL[FILE as usize]);
    handle(object).file.store(FILE, Release);
    object
}
extern "C" fn nowhere(_: Id, _: Sel) -> Id {
    open_file::<2>("/dev/null").unwrap_or(null_mut())
}
/// What there is, at most so much; nothing at the end.
fn take(file: i32, most: usize) -> Result<Vec<u8>, i32> {
    let mut part = alloc::vec![0u8; most];
    loop {
        match sys!(0, file, part.as_mut_ptr(), most) {
            Err(errno::EINTR) => {}
            Err(errno) => return Err(errno),
            Ok(count) => {
                part.truncate(count as usize);
                return Ok(part);
            }
        }
    }
}
/// Until there is no more, or there is that much.
fn take_all(file: i32, most: usize) -> Result<Vec<u8>, i32> {
    let mut all = Vec::new();
    while all.len() < most {
        let part = take(file, (most - all.len()).min(65536))?;
        if part.is_empty() {
            break;
        }
        all.extend(part);
    }
    Ok(all)
}
fn must<T>(object: Id, name: Sel, done: Result<T, i32>) -> T {
    done.unwrap_or_else(|errno| {
        let why = raw::text(crate::string::strerror(errno));
        raise("NSFileHandleOperationException", &format!("*** -[{} {}]: {}", objc::class_name(objc::class_of(object)), objc::shown(name), String::from_utf8_lossy(why)))
    })
}
/// The same for those that tell of it instead of throwing.
fn may<T>(done: Result<T, i32>, wrong: *mut Id) -> Option<T> {
    done.map_err(|errno| put_error(wrong, "NSPOSIXErrorDomain", errno.into())).ok()
}
extern "C" fn some(object: Id, name: Sel) -> Id {
    list::data(must(object, name, take(file(object, name), 65536)))
}
extern "C" fn rest(object: Id, name: Sel) -> Id {
    read(object, name, usize::MAX)
}
extern "C" fn read(object: Id, name: Sel, count: usize) -> Id {
    list::data(must(object, name, take_all(file(object, name), count)))
}
extern "C" fn rest_or(object: Id, name: Sel, wrong: *mut Id) -> Id {
    read_or(object, name, usize::MAX, wrong)
}
extern "C" fn read_or(object: Id, _: Sel, count: usize, wrong: *mut Id) -> Id {
    may(take_all(handle(object).file.load(Acquire), count), wrong).map_or(null_mut(), list::data)
}
extern "C" fn write(object: Id, name: Sel, data: Id) {
    must(object, name, sys::write_all(file(object, name), &list::bytes_of(data)));
}
extern "C" fn write_or(object: Id, _: Sel, data: Id, wrong: *mut Id) -> bool {
    may(sys::write_all(handle(object).file.load(Acquire), &list::bytes_of(data)), wrong).is_some()
}
fn seek(object: Id, to: i64, from: i32) -> Result<u64, i32> {
    sys!(8, handle(object).file.load(Acquire), to, from)
}
extern "C" fn place(object: Id, name: Sel) -> u64 {
    must(object, name, seek(object, 0, 1))
}
extern "C" fn to_end(object: Id, name: Sel) -> u64 {
    must(object, name, seek(object, 0, 2))
}
extern "C" fn to(object: Id, name: Sel, place: i64) {
    must(object, name, seek(object, place, 0));
}
fn tell(done: Result<u64, i32>, to: *mut u64, wrong: *mut Id) -> bool {
    may(done, wrong).map(|place| if !to.is_null() { raw::put(to, place) }).is_some()
}
extern "C" fn place_or(object: Id, _: Sel, to: *mut u64, wrong: *mut Id) -> bool {
    tell(seek(object, 0, 1), to, wrong)
}
extern "C" fn to_end_or(object: Id, _: Sel, to: *mut u64, wrong: *mut Id) -> bool {
    tell(seek(object, 0, 2), to, wrong)
}
extern "C" fn to_or(object: Id, _: Sel, place: i64, wrong: *mut Id) -> bool {
    tell(seek(object, place, 0), null_mut(), wrong)
}
/// It goes on at the new end.
fn cut_at(object: Id, place: i64) -> Result<u64, i32> {
    sys!(77, handle(object).file.load(Acquire), place).and_then(|_| seek(object, place, 0))
}
extern "C" fn cut(object: Id, name: Sel, place: i64) {
    must(object, name, cut_at(object, place));
}
extern "C" fn cut_or(object: Id, _: Sel, place: i64, wrong: *mut Id) -> bool {
    tell(cut_at(object, place), null_mut(), wrong)
}
extern "C" fn keep(object: Id, name: Sel) {
    must(object, name, sys!(74, file(object, name)));
}
extern "C" fn keep_or(object: Id, _: Sel, wrong: *mut Id) -> bool {
    tell(sys!(74, handle(object).file.load(Acquire)), null_mut(), wrong)
}
extern "C" fn close(object: Id, _: Sel) {
    handle(object).close();
}
extern "C" fn close_or(object: Id, _: Sel, _: *mut Id) -> bool {
    handle(object).close();
    true
}

/// Something another thread does, for as long as it takes.
fn behind(what: impl FnOnce() + 'static) {
    type What = alloc::boxed::Box<dyn FnOnce()>;
    extern "C" fn go(what: *mut u8) -> *mut u8 {
        // SAFETY: it was given only to this thread.
        let what = unsafe { alloc::boxed::Box::from_raw(what.cast::<What>()) };
        objc::pooled(*what);
        null_mut()
    }
    let what: What = alloc::boxed::Box::new(what);
    let (with, mut new) = (alloc::boxed::Box::into_raw(alloc::boxed::Box::new(what)), null());
    if thread::pthread_create(&mut new, null(), go, with.cast()) == 0 {
        thread::pthread_detach(new);
    } else {
        // Then it is done here; it only takes longer.
        go(with.cast());
    }
}
/// `take` something from its file behind the program, and then tell of it here.
fn tell_later(object: Id, name: &'static str, take: impl FnOnce(i32) -> Result<Vec<u8>, i32> + 'static) {
    let from = file(object, sel!("fileDescriptor"));
    let object = objc::retain(object) as usize;
    behind(move || {
        let done = take(from);
        let info = objc::new("NSMutableDictionary");
        match done {
            Ok(bytes) => send!(info, "setObject:forKey:", list::data(bytes), text::make("NSFileHandleNotificationDataItem"); ()),
            Err(errno) => send!(info, "setObject:forKey:", number::whole(errno.into()), text::make("NSFileHandleError"); ()),
        }
        let told = send!(objc::class("NSNotification").cast(), "notificationWithName:object:userInfo:", text::make(name), object as Id, info);
        let center = send!(objc::class("NSNotificationCenter").cast(), "defaultCenter");
        run::perform_on_main(center, sel!("performSelectorOnMainThread:withObject:waitUntilDone:"), sel!("postNotification:"), told, false);
        objc::release(info);
        objc::release(object as Id);
    });
}
extern "C" fn read_behind(object: Id, _: Sel) {
    tell_later(object, "NSFileHandleReadCompletionNotification", |file| take(file, 65536));
}
extern "C" fn rest_behind(object: Id, _: Sel) {
    tell_later(object, "NSFileHandleReadToEndOfFileCompletionNotification", |file| take_all(file, usize::MAX));
}
extern "C" fn wait_behind(object: Id, _: Sel) {
    tell_later(object, "NSFileHandleDataAvailableNotification", |file| {
        has_some(file, -1);
        Ok(Vec::new())
    });
}
/// Whether it has something, or its end, within so many milliseconds.
fn has_some(file: i32, most: i32) -> bool {
    let mut one = [file, 1];
    sys!(7, one.as_mut_ptr(), 1, most).is_ok_and(|n| n != 0)
}
extern "C" fn hearer(object: Id, _: Sel) -> Id {
    let hears = handle(object).hears.take();
    objc::autorelease(objc::retain(hears.get()))
}
extern "C" fn set_hearer(object: Id, _: Sel, hears: Id) {
    let it = handle(object);
    it.hears.take().set_copy(hears);
    let turn = it.turn.fetch_add(1, AcqRel) + 1;
    if hears.is_null() {
        return;
    }
    let object = objc::retain(object) as usize;
    behind(move || {
        let it = handle(object as Id);
        while it.turn.load(Acquire) == turn {
            // It looks now and then whether somebody else hears, or nobody.
            if has_some(it.file.load(Acquire), 250) && it.turn.load(Acquire) == turn {
                let hears = objc::retain(it.hears.take().get());
                if !hears.is_null() {
                    objc::pooled(|| block::call_with(hears, object));
                    objc::release(hears);
                }
            }
        }
        objc::release(object as Id);
    });
}

// Pipes.

extern "C" fn pipe_init(object: Id, _: Sel) -> Id {
    let mut both = [0i32; 2];
    // What is started meanwhile is not to hold an end of it.
    if sys!(293, both.as_mut_ptr(), 0x8_0000).is_err() {
        objc::release(object);
        return null_mut();
    }
    let it = kept::<Pipe>(object);
    it.from.set(of_file(both[0]));
    it.to.set(of_file(both[1]));
    object
}
extern "C" fn pipe(_: Id, _: Sel) -> Id {
    objc::autorelease(objc::new("NSPipe"))
}
extern "C" fn pipe_from(object: Id, _: Sel) -> Id {
    kept::<Pipe>(object).from.get()
}
extern "C" fn pipe_to(object: Id, _: Sel) -> Id {
    kept::<Pipe>(object).to.get()
}

// Other programs.

fn task(object: Id) -> &'static Task {
    kept::<Task>(object)
}
/// What is said before it begins.
fn task_before(object: Id) -> &'static Task {
    let it = task(object);
    if it.state.load(Acquire) != 0 {
        raise("NSInvalidArgumentException", "*** -[NSTask]: task already launched");
    }
    it
}
extern "C" fn path(object: Id, _: Sel) -> Id {
    task(object).path.get()
}
extern "C" fn set_path(object: Id, _: Sel, path: Id) {
    task_before(object).path.set_copy(path);
}
fn as_url(path: Id) -> Id {
    if path.is_null() { path } else { super::files::make(&text::shown(path)) }
}
fn as_path(url: Id) -> Id {
    if url.is_null() { url } else { text::make(&super::files::path_of(url)) }
}
extern "C" fn path_url(object: Id, _: Sel) -> Id {
    as_url(task(object).path.get())
}
extern "C" fn set_path_url(object: Id, _: Sel, url: Id) {
    task_before(object).path.set(as_path(url));
}
extern "C" fn words(object: Id, _: Sel) -> Id {
    task(object).words.get()
}
extern "C" fn set_words(object: Id, _: Sel, words: Id) {
    task_before(object).words.set_copy(words);
}
extern "C" fn around(object: Id, _: Sel) -> Id {
    task(object).around.get()
}
extern "C" fn set_around(object: Id, _: Sel, around: Id) {
    task_before(object).around.set_copy(around);
}
extern "C" fn folder(object: Id, _: Sel) -> Id {
    let folder = task(object).folder.get();
    if folder.is_null() { send!(send!(objc::class("NSFileManager").cast(), "defaultManager"), "currentDirectoryPath") } else { folder }
}
extern "C" fn set_folder(object: Id, _: Sel, folder: Id) {
    task_before(object).folder.set_copy(folder);
}
extern "C" fn folder_url(object: Id, name: Sel) -> Id {
    as_url(folder(object, name))
}
extern "C" fn set_folder_url(object: Id, _: Sel, url: Id) {
    task_before(object).folder.set(as_path(url));
}
extern "C" fn given<const FILE: usize>(object: Id, name: Sel) -> Id {
    let given = task(object).files[FILE].get();
    match FILE {
        _ if !given.is_null() => given,
        0 => standard::<0>(null_mut(), name),
        1 => standard::<1>(null_mut(), name),
        _ => standard::<2>(null_mut(), name),
    }
}
extern "C" fn give<const FILE: usize>(object: Id, _: Sel, given: Id) {
    let it = task_before(object);
    if !given.is_null() && !["NSPipe", "NSFileHandle"].iter().any(|class| objc::is_kind(given, objc::class(class))) {
        raise("NSInvalidArgumentException", "*** -[NSTask]: a pipe or a file handle is needed");
    }
    it.files[FILE].set(given);
}
extern "C" fn then(object: Id, _: Sel) -> Id {
    task(object).then.get()
}
extern "C" fn set_then(object: Id, _: Sel, then: Id) {
    task(object).then.set_copy(then);
}

/// Texts as C has them, with the list of where they are.
struct Texts(Vec<Vec<u8>>);
impl Texts {
    fn places(&self) -> Vec<*const u8> {
        self.0.iter().map(Vec::as_ptr).chain([null()]).collect()
    }
}
fn c_text(object: Id) -> Vec<u8> {
    [text::shown(send!(object, "description")).as_bytes(), b"\0"].concat()
}

/// It begins: the error is one of Darwin's numbers.
fn begin(object: Id) -> Result<(), i32> {
    let it = task_before(object);
    let path = it.path.get();
    if path.is_null() {
        return Err(errno::ENOENT);
    }
    let mut words = alloc::vec![c_text(path)];
    if !it.words.get().is_null() {
        words.extend(list::items(it.words.get()).into_iter().map(c_text));
    }
    let words = Texts(words);
    let around = (!it.around.get().is_null()).then(|| {
        let around = it.around.get();
        Texts(list::items(send!(around, "allKeys")).into_iter().map(|key| [text::shown(key).as_bytes(), b"=", &c_text(send!(around, "objectForKey:", key))].concat()).collect())
    });
    let mut actions = null_mut();
    spawn::actions_init(&mut actions);
    if !it.folder.get().is_null() {
        spawn::add_chdir(&mut actions, c_text(it.folder.get()).as_ptr());
    }
    // Copies that are none of the first three: one of them may be meant for another's place.
    let mut copies = Vec::new();
    for (n, given) in it.files.iter().enumerate() {
        let mut from = given.get();
        if from.is_null() {
            continue;
        }
        if objc::is_kind(from, objc::class("NSPipe")) {
            let pipe = kept::<Pipe>(from);
            from = if n == 0 { pipe.from.get() } else { pipe.to.get() };
        }
        let copy = sys!(72, handle(from).file.load(Acquire), 1030, 64).map(|copy| copy as i32);
        copies.extend(copy);
        spawn::add_dup2(&mut actions, copy.unwrap_or(-1), n as i32);
    }
    let mut process = 0;
    let places = around.as_ref().map(Texts::places);
    let wrong = spawn::posix_spawn(&mut process, words.0[0].as_ptr(), (&raw const actions).cast(), null(), words.places().as_ptr().cast(), places.as_ref().map_or(null(), |all| all.as_ptr()).cast());
    spawn::actions_destroy(&mut actions);
    for copy in copies {
        let _ = sys!(3, copy);
    }
    if wrong != 0 {
        return Err(wrong);
    }
    it.process.store(process, Release);
    it.state.store(1, Release);
    // Those ends are the other program's only, so that a pipe ends with it.
    for (n, given) in it.files.iter().enumerate() {
        if objc::is_kind(given.get(), objc::class("NSPipe")) {
            let pipe = kept::<Pipe>(given.get());
            handle(if n == 0 { pipe.from.get() } else { pipe.to.get() }).close();
        }
    }
    let object = objc::retain(object) as usize;
    behind(move || {
        let mut status = 0i32;
        while sys!(61, process, &raw mut status, 0, 0) == Err(errno::EINTR) {}
        over(object as Id, status);
        objc::release(object as Id);
    });
    Ok(())
}
fn over(object: Id, status: i32) {
    let it = task(object);
    it.status.store(status, Release);
    it.state.store(2, Release);
    let then = objc::retain(it.then.get());
    if then.is_null() {
        let center = send!(objc::class("NSNotificationCenter").cast(), "defaultCenter");
        let told = send!(objc::class("NSNotification").cast(), "notificationWithName:object:", text::make("NSTaskDidTerminateNotification"), object);
        run::perform_on_main(center, sel!("performSelectorOnMainThread:withObject:waitUntilDone:"), sel!("postNotification:"), told, false);
    } else {
        block::call_with(then, object as usize);
        objc::release(then);
    }
    it.told.store(true, Release);
    wake(&it.state, u32::MAX >> 1);
    run::wake_main();
}
extern "C" fn launch(object: Id, _: Sel) {
    if begin(object).is_err() {
        raise("NSInvalidArgumentException", "launch path not accessible");
    }
}
extern "C" fn launch_or(object: Id, _: Sel, wrong: *mut Id) -> bool {
    begin(object).map_err(|errno| put_error(wrong, "NSPOSIXErrorDomain", errno.into())).is_ok()
}
extern "C" fn launched(_: Id, name: Sel, path: Id, words: Id) -> Id {
    let new = objc::autorelease(objc::new("NSTask"));
    set_path(new, name, path);
    set_words(new, name, words);
    launch(new, name);
    new
}
extern "C" fn launched_or(_: Id, name: Sel, url: Id, words: Id, wrong: *mut Id, then: Id) -> Id {
    let new = objc::autorelease(objc::new("NSTask"));
    set_path_url(new, name, url);
    set_words(new, name, words);
    set_then(new, name, then);
    if launch_or(new, name, wrong) { new } else { null_mut() }
}
extern "C" fn wait_end(object: Id, _: Sel) {
    let it = task(object);
    while it.state.load(Acquire) == 1 {
        if on_main() {
            run::turn(dates::right_now() + 1.);
        } else {
            wait(&it.state, 1, Some(1_000_000_000));
        }
    }
}
extern "C" fn runs(object: Id, _: Sel) -> bool {
    task(object).state.load(Acquire) == 1
}
extern "C" fn process(object: Id, _: Sel) -> i32 {
    task(object).process.load(Acquire)
}
fn ended(object: Id) -> i32 {
    let it = task(object);
    if it.state.load(Acquire) != 2 {
        raise("NSInvalidArgumentException", if it.state.load(Acquire) == 0 { "*** -[NSTask]: task not launched" } else { "*** -[NSTask]: task still running" });
    }
    it.status.load(Acquire)
}
/// What it said at its end, or the signal that ended it.
extern "C" fn status(object: Id, _: Sel) -> i32 {
    let status = ended(object);
    match status & 0x7f {
        0 => status >> 8 & 0xff,
        signal => wolfos_macho::abi::signal_from_linux(signal as u32) as i32,
    }
}
extern "C" fn reason(object: Id, _: Sel) -> isize {
    if ended(object) & 0x7f == 0 { 1 } else { 2 }
}
extern "C" fn send_it<const SIGNAL: i32>(object: Id, _: Sel) {
    let it = task(object);
    match it.state.load(Acquire) {
        0 => raise("NSInvalidArgumentException", "*** -[NSTask]: task not launched"),
        1 => {
            crate::signal::kill(it.process.load(Acquire), SIGNAL);
        }
        _ => {}
    }
}
extern "C" fn stop_it<const SIGNAL: i32>(object: Id, name: Sel) -> bool {
    send_it::<SIGNAL>(object, name);
    runs(object, name)
}

// What is to be asked.

fn asked(object: Id) -> &'static Request {
    kept::<Request>(object)
}
extern "C" fn ask_init(object: Id, name: Sel, url: Id) -> Id {
    ask_init_as(object, name, url, 0, 60.)
}
extern "C" fn ask_init_as(object: Id, _: Sel, url: Id, policy: usize, time: f64) -> Id {
    let it = asked(object);
    it.at.set_copy(url);
    it.method.set(text::make("GET"));
    it.policy.set(policy);
    it.time.set(time);
    object
}
extern "C" fn ask_new(class: Id, name: Sel, url: Id) -> Id {
    ask_new_as(class, name, url, 0, 60.)
}
extern "C" fn ask_new_as(class: Id, name: Sel, url: Id, policy: usize, time: f64) -> Id {
    objc::autorelease(ask_init_as(send!(class, "alloc"), name, url, policy, time))
}
extern "C" fn ask_url(object: Id, _: Sel) -> Id {
    asked(object).at.get()
}
extern "C" fn ask_method(object: Id, _: Sel) -> Id {
    asked(object).method.get()
}
extern "C" fn ask_body(object: Id, _: Sel) -> Id {
    asked(object).body.get()
}
extern "C" fn ask_heads(object: Id, _: Sel) -> Id {
    asked(object).heads.get()
}
/// The names of these mean the same in any case.
fn head_name(object: Id, key: Id) -> Id {
    let (heads, wanted) = (asked(object).heads.get(), text::shown(key));
    if heads.is_null() {
        return key;
    }
    list::items(send!(heads, "allKeys")).into_iter().find(|&one| text::shown(one).eq_ignore_ascii_case(&wanted)).unwrap_or(key)
}
extern "C" fn ask_head(object: Id, _: Sel, key: Id) -> Id {
    let heads = asked(object).heads.get();
    if heads.is_null() || key.is_null() { null_mut() } else { send!(heads, "objectForKey:", head_name(object, key)) }
}
extern "C" fn ask_policy(object: Id, _: Sel) -> usize {
    asked(object).policy.get()
}
extern "C" fn ask_time(object: Id, _: Sel) -> f64 {
    asked(object).time.get()
}
fn ask_again(object: Id, class: &str) -> Id {
    let (new, old) = (objc::create(objc::class(class), 0), asked(object));
    let it = asked(new);
    for (to, from) in [(&it.at, &old.at), (&it.method, &old.method), (&it.heads, &old.heads), (&it.body, &old.body)] {
        to.set_copy(from.get());
    }
    it.policy.set(old.policy.get());
    it.time.set(old.time.get());
    new
}
extern "C" fn ask_copy(object: Id, _: Sel, _: usize) -> Id {
    ask_again(object, "NSURLRequest")
}
extern "C" fn ask_mutable(object: Id, _: Sel, _: usize) -> Id {
    ask_again(object, "NSMutableURLRequest")
}
extern "C" fn ask_set_url(object: Id, _: Sel, url: Id) {
    asked(object).at.set_copy(url);
}
extern "C" fn ask_set_method(object: Id, _: Sel, method: Id) {
    asked(object).method.set_copy(method);
}
extern "C" fn ask_set_body(object: Id, _: Sel, body: Id) {
    asked(object).body.set_copy(body);
}
extern "C" fn ask_set_policy(object: Id, _: Sel, policy: usize) {
    asked(object).policy.set(policy);
}
extern "C" fn ask_set_time(object: Id, _: Sel, time: f64) {
    asked(object).time.set(time);
}
extern "C" fn ask_set_heads(object: Id, _: Sel, heads: Id) {
    asked(object).heads.set_copy(heads);
}
extern "C" fn ask_set_head(object: Id, _: Sel, value: Id, key: Id) {
    let it = asked(object);
    let heads = objc::autorelease(if it.heads.get().is_null() { objc::new("NSMutableDictionary") } else { send!(it.heads.get(), "mutableCopy") });
    let key = head_name(object, key);
    if value.is_null() {
        send!(heads, "removeObjectForKey:", key; ());
    } else {
        send!(heads, "setObject:forKey:", value, key; ());
    }
    it.heads.set_copy(heads);
}
extern "C" fn ask_add_head(object: Id, name: Sel, value: Id, key: Id) {
    let before = ask_head(object, name, key);
    let value = if before.is_null() { value } else { text::make(&format!("{},{}", text::shown(before), text::shown(value))) };
    ask_set_head(object, name, value, key);
}

pub fn find_name(name: &str) -> Option<*const ()> {
    const NAMED: [&str; 7] = [
        "NSFileHandleOperationException", "NSFileHandleReadCompletionNotification", "NSFileHandleReadToEndOfFileCompletionNotification", "NSFileHandleDataAvailableNotification",
        "NSFileHandleNotificationDataItem", "NSFileHandleError", "NSTaskDidTerminateNotification",
    ];
    let own = name.strip_prefix('_')?;
    NAMED.contains(&own).then(|| constant(own))
}
