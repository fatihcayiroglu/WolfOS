//! Blocks: functions with the variables they were made with, as clang lays them
//! out. One is on the stack until somebody copies it.

use alloc::boxed::Box;
use core::{
    sync::atomic::{AtomicI32, Ordering::AcqRel, Ordering::Relaxed},
};

use crate::{
    memory,
    objc::{self, Id, Own, Sel, does},
    raw::{self, get, put},
};

#[repr(C)]
#[derive(Clone, Copy)]
struct Block {
    class: Id,
    flags: i32,
    more: i32,
    does: usize,
    about: *const About,
}
/// How large it is, and what is done with what it holds.
#[repr(C)]
#[derive(Clone, Copy)]
struct About {
    more: usize,
    size: usize,
    copy: extern "C" fn(Id, Id),
    end: extern "C" fn(Id),
}
const HOLDS: i32 = 1 << 25;
const IS_GLOBAL: i32 = 1 << 28;
/// Of a variable that several blocks share: it is not on the stack.
const MOVED: i32 = 1 << 24;

pub const CLASSES: &[Own] = &[
    Own { name: "NSBlock", parent: "NSObject", keeps: None, does: does! { "copyWithZone:" copy_it; "copy" copy_it; }, class_does: &[] },
    Own {
        name: "__NSStackBlock__", parent: "NSBlock", keeps: None,
        does: does! { "retain" same; "release" nothing; "autorelease" same; "retainCount" one; }, class_does: &[],
    },
    Own {
        name: "__NSGlobalBlock__", parent: "NSBlock", keeps: None,
        does: does! { "retain" same; "release" nothing; "autorelease" same; "retainCount" many; }, class_does: &[],
    },
    Own { name: "__NSMallocBlock__", parent: "NSBlock", keeps: None, does: does! { "dealloc" end; }, class_does: &[] },
];

pub extern "C" fn same(object: Id, _: Sel) -> Id {
    object
}
pub extern "C" fn same_with(object: Id, _: Sel, _: Id) -> Id {
    object
}
pub extern "C" fn nothing(_: Id, _: Sel) {}
extern "C" fn one(_: Id, _: Sel) -> usize {
    1
}
pub extern "C" fn many(_: Id, _: Sel) -> usize {
    usize::MAX
}
extern "C" fn copy_it(block: Id, _: Sel, _: usize) -> Id {
    copy(block)
}
extern "C" fn end(block: Id, name: Sel) {
    let it: Block = get(block.cast());
    if it.flags & HOLDS != 0 {
        (get(it.about).end)(block);
    }
    objc::plain_dealloc(block, name);
}

/// One that stays: a copy, or itself once more.
pub fn copy(block: Id) -> Id {
    if block.is_null() {
        return block;
    }
    let it: Block = get(block.cast());
    if it.flags & IS_GLOBAL != 0 {
        return block;
    }
    let heap = objc::class("__NSMallocBlock__");
    if objc::class_of(block) == heap {
        return objc::retain(block);
    }
    let size = get(it.about.cast::<[usize; 2]>())[1];
    let new = objc::create(heap, size.saturating_sub(8));
    if new.is_null() {
        return new;
    }
    raw::room(new, size).copy_from_slice(raw::bytes(block, size));
    put(new.cast(), heap);
    if it.flags & HOLDS != 0 {
        (get(it.about).copy)(new, block);
    }
    new
}
extern "C" fn copy_c(block: Id) -> Id {
    copy(block)
}
extern "C" fn release(block: Id) {
    objc::release(block);
}

/// A variable that several blocks share.
#[repr(C)]
#[derive(Clone, Copy)]
struct Common {
    class: Id,
    /// Where it is now.
    now: *mut Common,
    flags: i32,
    size: u32,
    copy: extern "C" fn(*mut Common, *mut Common),
    end: extern "C" fn(*mut Common),
}
/// How many have it is in front of one that is not on the stack.
const COUNT: usize = 16;
fn holders<'a>(at: *mut Common) -> &'a AtomicI32 {
    // SAFETY: `share` put it there.
    unsafe { &*at.cast::<u8>().wrapping_sub(COUNT).cast() }
}
fn flags_of(at: *mut Common) -> (i32, usize) {
    let words: [u32; 2] = get(at.cast::<u8>().wrapping_add(16).cast());
    (words[0] as i32, words[1] as usize)
}
fn now_of(at: *mut Common) -> *mut Common {
    get(at.cast::<*mut Common>().wrapping_add(1))
}
fn share(from: *mut Common) -> *mut Common {
    let at = now_of(from);
    let (flags, size) = flags_of(at);
    if flags & MOVED != 0 {
        holders(at).fetch_add(1, Relaxed);
        return at;
    }
    let room = memory::malloc(COUNT + size);
    if room.is_null() {
        crate::process::abort();
    }
    let new: *mut Common = room.wrapping_add(COUNT).cast();
    raw::room(new.cast(), size).copy_from_slice(raw::bytes(at.cast(), size));
    // The one on the stack, and the block.
    put(room.cast(), AtomicI32::new(2));
    for one in [new, at] {
        put(one.cast::<*mut Common>().wrapping_add(1), new);
    }
    put(new.cast::<u8>().wrapping_add(16).cast(), flags | MOVED);
    if flags & HOLDS != 0 {
        (get(at).copy)(new, at);
    }
    new
}
fn part(at: *mut Common) {
    let at = now_of(at);
    let (flags, _) = flags_of(at);
    if flags & MOVED != 0 && holders(at).fetch_sub(1, AcqRel) == 1 {
        if flags & HOLDS != 0 {
            (get(at).end)(at);
        }
        memory::free(at.cast::<u8>().wrapping_sub(COUNT));
    }
}

// What clang says of what is held.
const OBJECT: i32 = 3;
const BLOCK: i32 = 7;
const COMMON: i32 = 8;
const WEAK: i32 = 16;
/// Called for a common variable: what it holds it does not keep.
const INSIDE: i32 = 128;

extern "C" fn assign(to: *mut Id, from: Id, what: i32) {
    let value = match what & (OBJECT | BLOCK | COMMON | INSIDE) {
        OBJECT => objc::retain(from),
        BLOCK => copy(from),
        COMMON => share(from.cast()).cast(),
        _ => from,
    };
    put(to, value);
}
extern "C" fn dispose(held: Id, what: i32) {
    if held.is_null() {
        return;
    }
    match what & (OBJECT | BLOCK | COMMON | INSIDE) & !WEAK {
        OBJECT | BLOCK => objc::release(held),
        COMMON => part(held.cast()),
        _ => {}
    }
}

/// One of this library's own, for a program that goes on with something: what it is given
/// are up to three words.
#[repr(C)]
#[derive(Clone, Copy)]
struct Mine {
    block: Block,
    what: *mut Box<dyn Fn(usize, usize, usize)>,
}
extern "C" fn mine_does(block: *const Mine, a: usize, b: usize, c: usize) {
    // SAFETY: `new_three` put it there, and `mine_end` takes it when nobody has the block.
    unsafe { (*get(block).what)(a, b, c) }
}
extern "C" fn mine_copy(_: Id, _: Id) {}
extern "C" fn mine_end(block: Id) {
    // SAFETY: as above.
    drop(unsafe { Box::from_raw(get(block.cast::<Mine>()).what) });
}
static MINE: About = About { more: 0, size: size_of::<Mine>(), copy: mine_copy, end: mine_end };
pub fn new_three(what: impl Fn(usize, usize, usize) + 'static) -> Id {
    let class = objc::class("__NSMallocBlock__");
    let new = objc::create(class, size_of::<Mine>());
    let block = Block { class: class.cast(), flags: HOLDS, more: 0, does: mine_does as *const () as usize, about: &raw const MINE };
    put(new.cast(), Mine { block, what: Box::into_raw(Box::new(Box::new(what))) });
    objc::autorelease(new)
}
pub fn new(what: impl Fn(usize) + 'static) -> Id {
    new_three(move |a, _, _| what(a))
}

/// One that holds nothing, and is there as long as the program: `does` is a function
/// that takes the block first.
pub fn plain(does: usize) -> Id {
    static PLAIN: About = About { more: 0, size: size_of::<Block>(), copy: mine_copy, end: nothing_held };
    extern "C" fn nothing_held(_: Id) {}
    Box::into_raw(Box::new(Block { class: objc::class("__NSGlobalBlock__").cast(), flags: IS_GLOBAL, more: 0, does, about: &raw const PLAIN })).cast()
}
/// What a block does, to be called with the block first.
pub fn does(block: Id) -> usize {
    get(block.cast::<Block>()).does
}
pub fn call(block: Id) {
    // SAFETY: the program gave it as one that takes nothing.
    let what: extern "C" fn(Id) = unsafe { core::mem::transmute(does(block)) };
    what(block);
}
pub fn call_with(block: Id, with: usize) {
    // SAFETY: the program gave it as one that takes a word.
    let what: extern "C" fn(Id, usize) = unsafe { core::mem::transmute(does(block)) };
    what(block, with);
}
pub fn call_two(block: Id, a: usize, b: usize) -> usize {
    // SAFETY: the program gave it as one that takes two words.
    let what: extern "C" fn(Id, usize, usize) -> usize = unsafe { core::mem::transmute(does(block)) };
    what(block, a, b)
}
pub fn call_three(block: Id, a: usize, b: usize, c: usize) {
    // SAFETY: the program gave it as one that takes three words.
    let what: extern "C" fn(Id, usize, usize, usize) = unsafe { core::mem::transmute(does(block)) };
    what(block, a, b, c);
}

extern "C" fn once(done: *mut i64, block: Id) {
    if get(done) != -1 {
        extern "C" fn run(block: *mut u8) {
            call(block);
        }
        crate::thread::dispatch_once_f(done.cast(), block, run);
    }
}
extern "C" fn sort(at: *mut u8, count: usize, size: usize, block: Id) {
    extern "C" fn less(block: *mut u8, a: *const u8, b: *const u8) -> i32 {
        call_two(block, a as usize, b as usize) as i32
    }
    crate::string::qsort_r(at, count, size, block, less);
}

pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "__NSConcreteStackBlock" => objc::class("__NSStackBlock__").cast_const().cast(),
        "__NSConcreteGlobalBlock" => objc::class("__NSGlobalBlock__").cast_const().cast(),
        "__NSConcreteMallocBlock" => objc::class("__NSMallocBlock__").cast_const().cast(),
        "__Block_copy" => copy_c as *const (),
        "__Block_release" => release as *const (),
        "__Block_object_assign" => assign as *const (),
        "__Block_object_dispose" => dispose as *const (),
        "_dispatch_once" => once as *const (),
        "_qsort_b" => sort as *const (),
        _ => return None,
    })
}
