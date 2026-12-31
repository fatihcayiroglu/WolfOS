//! `dispatch_data`, which is an `NSData` as Apple's is, and reading and writing files while
//! others go on: `dispatch_read`, `dispatch_write` and `dispatch_io` (ADR-0584).

use alloc::vec::Vec;
use core::{
    cell::Cell,
    ptr::null_mut,
    sync::atomic::{AtomicPtr, AtomicU32, AtomicUsize, Ordering::*},
};

use super::{Job, global_queue, push};
use crate::{
    block,
    found::list,
    objc::{self, Id, keeps, kept, send},
    raw::{self, maybe},
    sys::sys,
};
use wolfos_macho::abi::errno;

// Bytes.

fn make(bytes: &[u8]) -> Id {
    if bytes.is_empty() {
        return empty();
    }
    let new = objc::create(objc::class("OS_dispatch_data"), 0);
    send!(new, "initWithBytes:length:", bytes.as_ptr(), bytes.len())
}
fn empty() -> Id {
    static EMPTY: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    crate::found::only("OS_dispatch_data_empty", &EMPTY)
}
/// What a program says instead of a block: how its memory is given back.
static ENDS: [u64; 2] = [0; 2];
extern "C" fn create(at: *mut u8, count: usize, queue: Id, end: Id) -> Id {
    let new = make(raw::bytes(at, count));
    // It has a copy, so the program's own can go at once.
    if end.is_null() {
        return new;
    }
    match end_of(end) {
        Some(0) => crate::memory::free(at),
        Some(_) => {
            let _ = sys!(11, at, count);
        }
        None => push(if queue.is_null() { global_queue(0, 0) } else { queue }, Job::of_block(end)),
    }
    new
}
/// The two are variables that hold a block; theirs is one that is never called.
fn end_of(end: Id) -> Option<usize> {
    (0..2).find(|&n| end as usize == (&raw const ENDS[n]) as usize)
}
extern "C" fn size(data: Id) -> usize {
    send!(data, "length"; usize)
}
extern "C" fn map(data: Id, at: *mut *const u8, count: *mut usize) -> Id {
    maybe(at, list::pointer(data));
    maybe(count, size(data));
    objc::retain(data)
}
extern "C" fn concat(a: Id, b: Id) -> Id {
    make(&[list::bytes_of(a), list::bytes_of(b)].concat())
}
extern "C" fn within(data: Id, from: usize, count: usize) -> Id {
    let all = list::bytes_of(data);
    let from = from.min(all.len());
    make(&all[from..from.saturating_add(count).min(all.len())])
}
extern "C" fn region(data: Id, _: usize, from: *mut usize) -> Id {
    maybe(from, 0);
    objc::retain(data)
}
extern "C" fn apply(data: Id, what: Id) -> bool {
    let count = size(data);
    if count == 0 {
        return true;
    }
    // SAFETY: the program gave it as one that takes these.
    let what_: extern "C" fn(Id, Id, usize, *const u8, usize) -> bool = unsafe { core::mem::transmute(block::does(what)) };
    what_(what, data, 0, list::pointer(data), count)
}

// Files.

/// All that is done with one is done one after the other, by a queue of its own.
#[derive(Default)]
pub struct Channel {
    file: Cell<i32>,
    /// It was opened here, and is shut here.
    is_own: Cell<bool>,
    /// 1 for one where each reads and writes at its own place.
    is_random: Cell<bool>,
    begin: Cell<i64>,
    /// 1 no more is taken, 2 what is there is given up too.
    shut: AtomicU32,
    /// How much is told at once, at the most and at the least.
    most: AtomicUsize,
    least: AtomicUsize,
    work: Cell<Id>,
    cleanup: Cell<Id>,
    queue: Cell<Id>,
    wrong: Cell<i32>,
}
keeps!(Channel);
impl Drop for Channel {
    fn drop(&mut self) {
        finish(self);
        objc::release(self.work.get());
        objc::release(self.queue.get());
    }
}
/// When all is done: the file is the program's again.
fn finish(channel: &Channel) {
    if channel.is_own.replace(false) {
        let _ = sys!(3, channel.file.get());
    }
    let cleanup = channel.cleanup.replace(null_mut());
    if !cleanup.is_null() {
        let wrong = channel.wrong.get();
        push(channel.queue.get(), Job::doing(move || {
            block::call_with(cleanup, wrong as usize);
            objc::release(cleanup);
        }));
    }
}
extern "C" fn open(kind: usize, file: i32, queue: Id, cleanup: Id) -> Id {
    if sys!(72, file, 1, 0).is_err() {
        return null_mut();
    }
    let new = objc::create(objc::class("OS_dispatch_io"), 0);
    let it = kept::<Channel>(new);
    it.file.set(file);
    it.is_random.set(kind == 1);
    // Where it is when it begins is its place 0.
    it.begin.set(sys!(8, file, 0, 1).unwrap_or(0) as i64);
    it.most.store(1 << 17, Relaxed);
    it.least.store(1, Relaxed);
    it.work.set(super::queue_new(c"com.apple.libdispatch-io.channelq".as_ptr().cast(), null_mut()));
    it.queue.set(objc::retain(if queue.is_null() { global_queue(0, 0) } else { queue }));
    it.cleanup.set(block::copy(cleanup));
    new
}
extern "C" fn open_path(kind: usize, path: *const u8, how: i32, mode: u32, queue: Id, cleanup: Id) -> Id {
    let file = crate::file::open(path, how as u32, mode);
    if file < 0 {
        return null_mut();
    }
    let new = open(kind, file, queue, cleanup);
    kept::<Channel>(new).is_own.set(true);
    new
}
extern "C" fn open_other(kind: usize, other: Id, queue: Id, cleanup: Id) -> Id {
    let file = sys!(32, kept::<Channel>(other).file.get()).map_or(-1, |file| file as i32);
    let new = open(kind, file, queue, cleanup);
    if !new.is_null() {
        kept::<Channel>(new).is_own.set(true);
    }
    new
}
/// Tell how far it came: whether that was all, the bytes, and what is wrong.
fn tell(queue: Id, what: Id, is_over: bool, bytes: Id, wrong: i32) {
    objc::retain(what);
    push(queue, Job::doing(move || {
        // SAFETY: the program gave it as one that takes these.
        let does: extern "C" fn(Id, bool, Id, i32) = unsafe { core::mem::transmute(block::does(what)) };
        does(what, is_over, bytes, wrong);
        objc::release(bytes);
        objc::release(what);
    }));
}
/// One that would not wait is waited for here.
fn wait_for(file: i32, events: i32) {
    let mut one = [file, events];
    let _ = sys!(7, one.as_mut_ptr(), 1, -1i64);
}
/// Some of a file: from `place`, or from where it is. None at its end.
fn read_some(file: i32, place: Option<i64>, most: usize) -> Result<Vec<u8>, i32> {
    let mut room = alloc::vec![0u8; most];
    loop {
        let count = match place {
            Some(at) => sys!(17, file, room.as_mut_ptr(), most, at),
            None => sys!(0, file, room.as_mut_ptr(), most),
        };
        match count {
            Ok(count) => {
                room.truncate(count as usize);
                return Ok(room);
            }
            Err(errno::EINTR) => {}
            Err(errno::EAGAIN) => wait_for(file, 1),
            Err(wrong) => return Err(wrong),
        }
    }
}
fn write_some(file: i32, place: Option<i64>, bytes: &[u8]) -> Result<usize, i32> {
    loop {
        let count = match place {
            Some(at) => sys!(18, file, bytes.as_ptr(), bytes.len(), at),
            None => sys!(1, file, bytes.as_ptr(), bytes.len()),
        };
        match count {
            Ok(count) => return Ok(count as usize),
            Err(errno::EINTR) => {}
            Err(errno::EAGAIN) => wait_for(file, 4),
            Err(wrong) => return Err(wrong),
        }
    }
}
const PART: usize = 1 << 16;

/// Give something to a channel's queue, which keeps it until it is done.
fn work(channel: Id, what: Id, does: impl FnOnce(&Channel) + 'static) {
    objc::retain(channel);
    push(kept::<Channel>(channel).work.get(), Job::doing(move || {
        does(kept::<Channel>(channel));
        objc::release(what);
        objc::release(channel);
    }));
}
fn place(channel: &Channel, from: i64, done: usize) -> Option<i64> {
    channel.is_random.get().then(|| channel.begin.get() + from + done as i64)
}
extern "C" fn read(channel: Id, from: i64, count: usize, queue: Id, what: Id) {
    let what = block::copy(what);
    let taken = kept::<Channel>(channel).shut.load(Acquire) == 0;
    work(channel, what, move |it| {
        if !taken {
            return tell(queue, what, true, null_mut(), errno::ECANCELED);
        }
        let (mut done, mut held) = (0, Vec::new());
        loop {
            if it.shut.load(Acquire) == 2 {
                return tell(queue, what, true, make(&held), errno::ECANCELED);
            }
            let most = it.most.load(Relaxed).min(PART).min(count - done);
            match if most == 0 { Ok(Vec::new()) } else { read_some(it.file.get(), place(it, from, done), most) } {
                // The last is told with what was read before, or with nothing.
                Ok(bytes) if bytes.is_empty() => return tell(queue, what, true, make(&held), 0),
                Ok(bytes) => {
                    done += bytes.len();
                    held.extend(bytes);
                    if held.len() >= it.least.load(Relaxed) {
                        tell(queue, what, false, make(&held), 0);
                        held.clear();
                    }
                }
                Err(wrong) => {
                    it.wrong.set(wrong);
                    return tell(queue, what, true, make(&held), wrong);
                }
            }
        }
    });
}
extern "C" fn write(channel: Id, from: i64, data: Id, queue: Id, what: Id) {
    let (what, bytes) = (block::copy(what), list::bytes_of(data));
    let taken = kept::<Channel>(channel).shut.load(Acquire) == 0;
    work(channel, what, move |it| {
        let mut done = 0;
        while done < bytes.len() {
            if !taken || it.shut.load(Acquire) == 2 {
                return tell(queue, what, true, make(&bytes[done..]), errno::ECANCELED);
            }
            match write_some(it.file.get(), place(it, from, done), &bytes[done..]) {
                Ok(count) => done += count,
                Err(wrong) => {
                    it.wrong.set(wrong);
                    return tell(queue, what, true, make(&bytes[done..]), wrong);
                }
            }
        }
        tell(queue, what, true, null_mut(), 0);
    });
}
extern "C" fn shut(channel: Id, how: usize) {
    let it = kept::<Channel>(channel);
    if it.shut.swap(if how & 1 != 0 { 2 } else { 1 }, AcqRel) == 0 {
        // After what was asked for before.
        work(channel, null_mut(), finish);
    }
}
extern "C" fn alone(channel: Id, what: Id) {
    let what = block::copy(what);
    work(channel, what, move |_| block::call(what));
}
extern "C" fn file(channel: Id) -> i32 {
    kept::<Channel>(channel).file.get()
}
extern "C" fn set_most(channel: Id, count: usize) {
    kept::<Channel>(channel).most.store(count.max(1), Relaxed);
}
extern "C" fn set_least(channel: Id, count: usize) {
    kept::<Channel>(channel).least.store(count.max(1), Relaxed);
}
/// What there is, is told as soon as it is there, which is as often as any time would ask.
extern "C" fn set_time(_: Id, _: u64, _: usize) {}

/// Once: as much as there is, up to `count`; all there is until the end if that is as big as can be.
extern "C" fn read_once(file: i32, count: usize, queue: Id, what: Id) {
    let what = block::copy(what);
    push(global_queue(0, 0), Job::doing(move || {
        let (mut all, mut wrong) = (Vec::new(), 0);
        while all.len() < count {
            match read_some(file, None, PART.min(count - all.len())) {
                Ok(bytes) if bytes.is_empty() => break,
                Ok(bytes) => {
                    all.extend(bytes);
                    if count != usize::MAX {
                        break;
                    }
                }
                Err(why) => {
                    wrong = why;
                    break;
                }
            }
        }
        tell_two(queue, what, make(&all), wrong);
    }));
}
extern "C" fn write_once(file: i32, data: Id, queue: Id, what: Id) {
    let (what, bytes) = (block::copy(what), list::bytes_of(data));
    push(global_queue(0, 0), Job::doing(move || {
        let (mut done, mut wrong) = (0, 0);
        while done < bytes.len() && wrong == 0 {
            match write_some(file, None, &bytes[done..]) {
                Ok(count) => done += count,
                Err(why) => wrong = why,
            }
        }
        tell_two(queue, what, if wrong == 0 { null_mut() } else { make(&bytes[done..]) }, wrong);
    }));
}
fn tell_two(queue: Id, what: Id, bytes: Id, wrong: i32) {
    push(queue, Job::doing(move || {
        block::call_two(what, bytes as usize, wrong as usize);
        objc::release(bytes);
        objc::release(what);
    }));
}

/// Those that have two lines in front of their name.
pub fn find_own(name: &str) -> Option<*const ()> {
    static FREE: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    static UNMAP: AtomicPtr<u8> = AtomicPtr::new(null_mut());
    let end = |place: &'static AtomicPtr<u8>, n: usize| {
        place.store((&raw const ENDS[n]).cast_mut().cast(), Relaxed);
        place.as_ptr().cast_const().cast()
    };
    Some(match name {
        "data_empty" => empty().cast_const().cast(),
        "data_destructor_free" => end(&FREE, 0),
        "data_destructor_munmap" => end(&UNMAP, 1),
        _ => return None,
    })
}
pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "data_create" => create as *const (),
        "data_get_size" => size as *const (),
        "data_create_map" => map as *const (),
        "data_create_concat" => concat as *const (),
        "data_create_subrange" => within as *const (),
        "data_copy_region" => region as *const (),
        "data_apply" => apply as *const (),
        "read" => read_once as *const (),
        "write" => write_once as *const (),
        "io_create" => open as *const (),
        "io_create_with_path" => open_path as *const (),
        "io_create_with_io" => open_other as *const (),
        "io_read" => read as *const (),
        "io_write" => write as *const (),
        "io_close" => shut as *const (),
        "io_barrier" => alone as *const (),
        "io_get_descriptor" => file as *const (),
        "io_set_high_water" => set_most as *const (),
        "io_set_low_water" => set_least as *const (),
        "io_set_interval" => set_time as *const (),
        _ => return None,
    })
}
