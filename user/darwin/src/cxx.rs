//! What a C++ compiler calls without being asked: throwing and taking what was
//! thrown, what a thing's class is, and things that are made once. Names and
//! layouts are those of the C++ ABI for Itanium, which macOS follows.

use alloc::{format, string::String, vec::Vec};
use core::{
    ptr::{null, null_mut},
    sync::atomic::{
        AtomicU8, AtomicUsize,
        Ordering::{AcqRel, Acquire, Relaxed, Release},
    },
};

use crate::{
    memory, objc, process,
    raw::{self, get, put, text},
    say, thread,
    unwind::{self, Caller, Context, Thrown, from_caller},
};
use wolfos_macho::unwind::Ask;

/// "CLNGC++", and whether it is one thrown again from another thread.
const CLASS: u64 = u64::from_be_bytes(*b"CLNGC++\0");
type End = extern "C" fn(*mut u8);

/// What stands before a thing that is thrown.
#[repr(C)]
pub struct Header {
    /// How many know the thing.
    refs: AtomicUsize,
    kind: *const Type,
    end: Option<End>,
    /// The one taken before it and not yet given back.
    next: *mut Header,
    /// The thing as who takes it wants it.
    adjusted: *mut u8,
    /// How many hold it; below 0 while it is thrown again.
    holders: i32,
    /// The thing itself, which is another's if this was thrown again.
    thing: *mut u8,
    way: Thrown,
}
const BEFORE: usize = core::mem::offset_of!(Header, way);

/// The description of a type, as the compiler writes it: which of the kinds in
/// [`KINDS`] it is, its name, and what depends on the kind.
#[repr(C)]
pub struct Type {
    kind: *const usize,
    name: *const u8,
    more: *const Type,
    pointee: *const Type,
}
// SAFETY: nothing changes one.
unsafe impl Sync for Type {}

/// For each kind the table of its functions, which only this library would call:
/// all that counts is where it is.
static KINDS: [[usize; 12]; 9] = [[0; 12]; 9];
const KIND_NAMES: [&str; 9] = [
    "__ZTVN10__cxxabiv117__class_type_infoE", "__ZTVN10__cxxabiv120__si_class_type_infoE", "__ZTVN10__cxxabiv121__vmi_class_type_infoE",
    "__ZTVN10__cxxabiv119__pointer_type_infoE", "__ZTVN10__cxxabiv123__fundamental_type_infoE", "__ZTVN10__cxxabiv116__enum_type_infoE",
    "__ZTVN10__cxxabiv120__function_type_infoE", "__ZTVN10__cxxabiv117__array_type_infoE", "__ZTVN10__cxxabiv129__pointer_to_member_type_infoE",
];
const PLAIN: usize = 0;
const ONE_BASE: usize = 1;
const BASES: usize = 2;
const POINTER: usize = 3;
const OWN: usize = 4;
const fn kind(n: usize) -> *const usize {
    &raw const KINDS[n][2]
}
fn kind_of(t: *const Type) -> usize {
    let by = (get(t).kind as usize).wrapping_sub(kind(0) as usize);
    if by.is_multiple_of(size_of_val(&KINDS[0])) { by / size_of_val(&KINDS[0]) } else { usize::MAX }
}
impl Type {
    /// A class that nothing is said of but its name.
    pub const fn class(name: &'static core::ffi::CStr) -> Self {
        Self { kind: kind(PLAIN), name: name.as_ptr().cast(), more: null(), pointee: null() }
    }
}
impl Clone for Type {
    fn clone(&self) -> Self {
        *self
    }
}
impl Copy for Type {}

/// The types of the language itself: each, a pointer to it, and one to a
/// constant of it.
macro_rules! own_types {
    ($($letter:literal)*) => {
        const OWN_NAMES: &[&str] = &[$($letter),*];
        static OWN_TYPES: [[Type; 3]; OWN_NAMES.len()] = {
            let mut all = [[Type { kind: null(), name: null(), more: null(), pointee: null() }; 3]; OWN_NAMES.len()];
            let mut n = 0;
            $(
                let own = &raw const OWN_TYPES[n][0];
                all[n] = [
                    Type { kind: kind(OWN), name: concat!($letter, "\0").as_ptr(), more: null(), pointee: null() },
                    Type { kind: kind(POINTER), name: concat!("P", $letter, "\0").as_ptr(), more: null(), pointee: own },
                    // The first word is flags: 1 is const.
                    Type { kind: kind(POINTER), name: concat!("PK", $letter, "\0").as_ptr(), more: core::ptr::without_provenance(1), pointee: own },
                ];
                n += 1;
            )*
            let _ = n;
            all
        };
    };
}
own_types! { "v" "b" "w" "c" "a" "h" "s" "t" "i" "j" "l" "m" "x" "y" "n" "o" "f" "d" "e" "g" "Dn" "Du" "Ds" "Di" }

/// The classes of what the library itself throws, each of one before it.
struct Class {
    name: &'static str,
    /// What it says, if it is not told.
    says: &'static str,
}
macro_rules! classes {
    ($($n:literal $name:literal $of:literal $says:literal;)*) => {
        static CLASSES: &[Class] = &[$(Class { name: $name, says: concat!($says, "\0") }),*];
        static TYPES: [Type; CLASSES.len()] = [$(Type {
            kind: kind(if $n == 0 { PLAIN } else { ONE_BASE }),
            name: concat!($name, "\0").as_ptr(),
            more: if $n == 0 { null() } else { &raw const TYPES[$of] },
            pointee: null(),
        }),*];
        static TABLES: [Table; CLASSES.len()] = [$(Table {
            top: 0, kind: &raw const TYPES[$n], end: finish, delete: finish_and_free, what: said::<$n>,
        }),*];
    };
}
/// A class's functions, as the compiler looks for them.
#[repr(C)]
struct Table {
    top: isize,
    kind: *const Type,
    end: extern "C" fn(*mut Said),
    delete: extern "C" fn(*mut Said),
    what: extern "C" fn(*const Said) -> *const u8,
}
// SAFETY: nothing changes one.
unsafe impl Sync for Table {}
classes! {
    0 "St9exception" 0 "std::exception";
    1 "St9bad_alloc" 0 "std::bad_alloc";
    2 "St8bad_cast" 0 "std::bad_cast";
    3 "St10bad_typeid" 0 "std::bad_typeid";
    4 "St13bad_exception" 0 "std::bad_exception";
    5 "St20bad_array_new_length" 1 "bad_array_new_length";
    6 "St11logic_error" 0 "";
    7 "St13runtime_error" 0 "";
    8 "St12length_error" 6 "";
    9 "St12out_of_range" 6 "";
    10 "St16invalid_argument" 6 "";
    11 "St12domain_error" 6 "";
    12 "St11range_error" 7 "";
    13 "St14overflow_error" 7 "";
    14 "St15underflow_error" 7 "";
    15 "NSt3__117bad_function_callE" 0 "std::bad_function_call";
    16 "NSt3__112system_errorE" 7 "";
}

// Those that are thrown here, by their numbers.
const EXCEPTION: usize = 0;
pub const BAD_ALLOC: usize = 1;
pub const BAD_CAST: usize = 2;
const BAD_TYPEID: usize = 3;
const BAD_LENGTH: usize = 5;
const LOGIC: usize = 6;
pub const RUNTIME: usize = 7;
pub const LENGTH: usize = 8;
pub const OUT_OF_RANGE: usize = 9;
pub const INVALID: usize = 10;
const UNDERFLOW: usize = 14;
pub const BAD_FUNCTION: usize = 15;
const SYSTEM: usize = 16;

/// One of them. `text` is there only for those `has_text` knows; before it is how
/// many share it.
#[repr(C)]
pub struct Said {
    table: *const *const (),
    text: *const u8,
}
fn has_text(class: usize) -> bool {
    (LOGIC..=UNDERFLOW).contains(&class) || class == SYSTEM
}
fn table(class: usize) -> *const *const () {
    (&raw const TABLES[class]).cast::<*const ()>().wrapping_add(2)
}
fn shared<'a>(text: *const u8) -> &'a AtomicUsize {
    // SAFETY: `keep` put it there, and it stays as long as the text.
    unsafe { &*text.wrapping_sub(8).cast() }
}
fn keep(text: &[u8]) -> *const u8 {
    let at = memory::malloc(text.len() + 9);
    if at.is_null() {
        // One that is never given back.
        static NONE: [usize; 2] = [usize::MAX / 2, 0];
        return (&raw const NONE[1]).cast();
    }
    put(at.cast(), 1usize);
    raw::give(at.wrapping_add(8), text.len() + 1, text);
    at.wrapping_add(8)
}
extern "C" fn finish_text(at: *mut Said) {
    let text = get(at).text;
    if shared(text).fetch_sub(1, AcqRel) == 1 {
        memory::free(text.wrapping_sub(8).cast_mut());
    }
}
/// The whole of one that is of a class here, and not of the program's.
extern "C" fn finish(at: *mut Said) {
    if (0..CLASSES.len()).any(|n| has_text(n) && get(at).table == table(n)) {
        finish_text(at);
    }
}
extern "C" fn finish_and_free(at: *mut Said) {
    finish(at);
    memory::free(at.cast());
}
extern "C" fn said<const CLASS: usize>(at: *const Said) -> *const u8 {
    if has_text(CLASS) { get(at).text } else { CLASSES[CLASS].says.as_ptr() }
}
impl Clone for Said {
    fn clone(&self) -> Self {
        *self
    }
}
impl Copy for Said {}

/// `std::logic_error(char const*)` and the others: the program's own class puts
/// its table over this one.
extern "C" fn new_logic(at: *mut Said, says: *const u8) {
    put(at, Said { table: table(LOGIC), text: keep(text(says)) });
}
extern "C" fn new_runtime(at: *mut Said, says: *const u8) {
    put(at, Said { table: table(RUNTIME), text: keep(text(says)) });
}
extern "C" fn new_logic_of(at: *mut Said, says: *const crate::cxxlib::Text) {
    put(at, Said { table: table(LOGIC), text: keep(crate::cxxlib::bytes(says)) });
}
extern "C" fn new_runtime_of(at: *mut Said, says: *const crate::cxxlib::Text) {
    put(at, Said { table: table(RUNTIME), text: keep(crate::cxxlib::bytes(says)) });
}
extern "C" fn copy_logic(at: *mut Said, from: *const Said) {
    let text = get(from).text;
    shared(text).fetch_add(1, Relaxed);
    put(at, Said { table: table(LOGIC), text });
}
extern "C" fn copy_runtime(at: *mut Said, from: *const Said) {
    copy_logic(at, from);
    put(at.cast(), table(RUNTIME));
}
extern "C" fn new_plain<const CLASS: usize>(at: *mut *const *const ()) {
    put(at, table(CLASS));
}
extern "C" fn nothing(_: *mut u8) {}

/// Throw one of them from where the program called.
pub fn throw_own(class: usize, says: &str, caller: *const Caller) -> ! {
    throw_said(allocate(size_of::<Said>()).cast(), class, says, caller)
}
/// `std::system_error`, which has its number behind.
pub fn throw_code(code: crate::cxxthread::Code, says: &str, caller: *const Caller) -> ! {
    let at: *mut Said = allocate(size_of::<Said>() + size_of_val(&code)).cast();
    put(at.wrapping_add(1).cast(), code);
    throw_said(at, SYSTEM, says, caller)
}
fn throw_said(at: *mut Said, class: usize, says: &str, caller: *const Caller) -> ! {
    put(at, Said { table: table(class), text: if has_text(class) { keep(says.as_bytes()) } else { null() } });
    extern "C" fn end(at: *mut u8) {
        finish(at.cast());
    }
    throw_from(at.cast(), &TYPES[class], Some(end), caller)
}

// Throwing.

fn header(thing: *mut u8) -> *mut Header {
    thing.cast::<Header>().wrapping_sub(1)
}
fn at<'a>(header: *mut Header) -> &'a mut Header {
    // SAFETY: `allocate` made it, and only one thread throws or holds it.
    unsafe { &mut *header }
}
fn of(thrown: *mut Thrown) -> *mut Header {
    thrown.cast::<u8>().wrapping_sub(BEFORE).cast()
}
fn is_ours(thrown: *mut Thrown) -> bool {
    get(thrown.cast::<u64>()) & !0xff == CLASS
}
extern "C" fn ended(_: i32, thrown: *mut Thrown) {
    drop_one(at(of(thrown)).thing);
}

pub extern "C" fn allocate(size: usize) -> *mut u8 {
    let Some(place) = memory::aligned(16, size_of::<Header>() + size) else { stop_program(null_mut()) };
    raw::room(place, size_of::<Header>() + size).fill(0);
    let thing = place.wrapping_add(size_of::<Header>());
    put(&raw mut at(place.cast()).thing, thing);
    thing
}
extern "C" fn free(thing: *mut u8) {
    memory::free(header(thing).cast());
}
/// One less knows it.
extern "C" fn drop_one(thing: *mut u8) {
    if thing.is_null() {
        return;
    }
    let one = at(header(thing));
    if one.refs.fetch_sub(1, AcqRel) == 1 {
        if let Some(end) = one.end {
            end(thing);
        }
        free(thing);
    }
}
extern "C" fn one_more(thing: *mut u8) {
    if !thing.is_null() {
        at(header(thing)).refs.fetch_add(1, Relaxed);
    }
}

from_caller! {
    throw rcx throw_from;
    rethrow rdi rethrow_from;
    rethrow_primary rsi rethrow_primary_from;
    rethrow_kept rsi rethrow_kept_from;
    new rsi new_from;
    new_aligned rdx new_aligned_from;
    bad_cast rdi bad_cast_from;
    bad_typeid_ rdi bad_typeid_from;
    bad_length rdi bad_length_from;
}
pub extern "C" fn throw_from(thing: *mut u8, kind: *const Type, end: Option<End>, caller: *const Caller) -> ! {
    let one = at(header(thing));
    one.refs.store(1, Relaxed);
    (one.kind, one.end) = (kind, end);
    begin(&mut one.way, CLASS, caller)
}
fn begin(way: *mut Thrown, class: u64, caller: *const Caller) -> ! {
    put(way.cast(), class);
    put(way.cast::<u64>().wrapping_add(1), ended as *const () as u64);
    let waiting = &thread::me().thrown;
    waiting.set(waiting.get() + 1);
    unwind::raise_from(way, caller);
    // Nobody takes it.
    begin_catch(way);
    stop_program(way)
}
pub extern "C" fn rethrow_from(caller: *const Caller) -> ! {
    let top: *mut Header = thread::me().caught.get().cast();
    if top.is_null() {
        stop_program(null_mut());
    }
    let way = &raw mut at(top).way;
    if is_ours(way) {
        at(top).holders = -at(top).holders;
        let waiting = &thread::me().thrown;
        waiting.set(waiting.get() + 1);
    } else {
        thread::me().caught.set(null_mut());
    }
    unwind::raise_from(way, caller);
    begin_catch(way);
    stop_program(way)
}

pub extern "C" fn begin_catch(way: *mut Thrown) -> *mut u8 {
    let caught = &thread::me().caught;
    let one = of(way);
    if !is_ours(way) {
        // Another language's: it is not known what comes before it.
        if !caught.get().is_null() {
            stop_program(way);
        }
        caught.set(one.cast());
        return way.wrapping_add(1).cast();
    }
    let h = at(one);
    h.holders = h.holders.abs() + 1;
    if caught.get() != one.cast() {
        h.next = caught.get().cast();
        caught.set(one.cast());
    }
    let waiting = &thread::me().thrown;
    waiting.set(waiting.get().saturating_sub(1));
    h.adjusted
}
pub extern "C" fn end_catch() {
    let caught = &thread::me().caught;
    let one: *mut Header = caught.get().cast();
    if one.is_null() {
        return;
    }
    let way = &raw mut at(one).way;
    if !is_ours(way) {
        caught.set(null_mut());
        unwind::delete(way);
        return;
    }
    let h = at(one);
    if h.holders < 0 {
        // Thrown again: whoever takes it next has it.
        h.holders += 1;
        if h.holders == 0 {
            caught.set(h.next.cast());
        }
        return;
    }
    h.holders -= 1;
    if h.holders == 0 {
        caught.set(h.next.cast());
        let thing = h.thing;
        if thing != one.wrapping_add(1).cast() {
            memory::free(one.cast());
        }
        drop_one(thing);
    }
}
extern "C" fn thing_of(way: *mut Thrown) -> *mut u8 {
    at(of(way)).adjusted
}
extern "C" fn kind_held() -> *const Type {
    let one: *mut Header = thread::me().caught.get().cast();
    if one.is_null() || !is_ours(&raw mut at(one).way) { null() } else { at(one).kind }
}
extern "C" fn primary() -> *mut u8 {
    let one: *mut Header = thread::me().caught.get().cast();
    if one.is_null() || !is_ours(&raw mut at(one).way) {
        return null_mut();
    }
    one_more(at(one).thing);
    at(one).thing
}
/// Throw what another may hold too, with a header of its own.
extern "C" fn rethrow_primary_from(thing: *mut u8, caller: *const Caller) {
    if thing.is_null() {
        return;
    }
    let one = header(allocate(0));
    one_more(thing);
    (at(one).thing, at(one).kind) = (thing, at(header(thing)).kind);
    begin(&mut at(one).way, CLASS | 1, caller)
}
/// `std::rethrow_exception`: the pointer is given by its address.
extern "C" fn rethrow_kept_from(kept: *const *mut u8, caller: *const Caller) -> ! {
    rethrow_primary_from(get(kept), caller);
    stop_program(null_mut())
}
extern "C" fn current(to: *mut *mut u8) -> *mut *mut u8 {
    put(to, primary());
    to
}
extern "C" fn kept_copy(to: *mut *mut u8, from: *const *mut u8) {
    one_more(get(from));
    put(to, get(from));
}
extern "C" fn kept_set(to: *mut *mut u8, from: *const *mut u8) -> *mut *mut u8 {
    let old = get(to);
    kept_copy(to, from);
    drop_one(old);
    to
}
extern "C" fn kept_end(at: *const *mut u8) {
    drop_one(get(at));
}
extern "C" fn waiting() -> i32 {
    thread::me().thrown.get() as i32
}
extern "C" fn is_waiting() -> bool {
    waiting() != 0
}

// The end, when nobody takes it.

static STOP: AtomicUsize = AtomicUsize::new(0);
extern "C" fn set_terminate(what: usize) -> usize {
    STOP.swap(what, AcqRel)
}
extern "C" fn get_terminate() -> usize {
    STOP.load(Acquire)
}
pub extern "C" fn terminate() -> ! {
    let held: *mut Header = thread::me().caught.get().cast();
    stop_program(if held.is_null() { null_mut() } else { &raw mut at(held).way })
}
fn stop_program(way: *mut Thrown) -> ! {
    let what = STOP.swap(0, AcqRel);
    if what != 0 {
        // SAFETY: the program gave it for this.
        let what: extern "C" fn() = unsafe { core::mem::transmute(what) };
        what();
        process::abort()
    }
    if way.is_null() || !is_ours(way) {
        say("the program gave up");
    } else if objc::is_taken(at(of(way)).kind) {
        objc::nobody_takes(get(at(of(way)).thing.cast()));
    } else {
        let one = at(of(way));
        let name = String::from_utf8_lossy(text(get(one.kind).name));
        let more = match takes(&TYPES[EXCEPTION], one.kind, one.thing) {
            Some(it) => {
                // SAFETY: every exception's table has it behind its two ends.
                let what: extern "C" fn(*const u8) -> *const u8 = unsafe { core::mem::transmute(get(get(it.cast::<*const usize>()).wrapping_add(2))) };
                format!(": {}", String::from_utf8_lossy(text(what(it))))
            }
            None => String::new(),
        };
        say(&format!("nobody took what the program threw, of type {name}{more}"));
    }
    process::abort()
}

// Who takes what.

fn same(a: *const Type, b: *const Type) -> bool {
    a == b || get(a).name == get(b).name || text(get(a).name) == text(get(b).name)
}
type Visit<'a> = dyn FnMut(*const Type, *const u8, bool) + 'a;
/// Every part of the thing at `at`, itself first: its type, where it is, and
/// whether anybody may know of it. With no thing, where they would be, but
/// for those only the thing itself could tell.
fn parts(t: *const Type, at: *const u8, public: bool, deep: u32, visit: &mut Visit) {
    visit(t, at, public);
    if deep == 64 {
        return;
    }
    match kind_of(t) {
        ONE_BASE => parts(get(t).more, at, public, deep + 1, visit),
        BASES => {
            let count = get(t.cast::<u32>().wrapping_add(5)) as usize;
            let first = t.cast::<(*const Type, i64)>().wrapping_byte_add(24);
            for n in 0..count {
                let (base, how) = get(first.wrapping_add(n));
                let mut by = (how >> 8) as isize;
                if at.is_null() {
                    by = 0;
                } else if how & 1 != 0 {
                    by = get(get(at.cast::<*const u8>()).wrapping_offset(by).cast::<isize>());
                }
                parts(base, at.wrapping_offset(by), public && how & 2 != 0, deep + 1, visit);
            }
        }
        _ => {}
    }
}
/// The one part of a type there is, if anybody may know of it.
fn part(from: *const Type, at: *const u8, to: *const Type) -> Option<*const u8> {
    let mut found: Vec<(*const u8, bool)> = Vec::new();
    parts(from, at, true, 0, &mut |t, at, public| {
        if same(t, to) {
            match found.iter_mut().find(|f| f.0 == at) {
                Some(known) => known.1 |= public,
                None => found.push((at, public)),
            }
        }
    });
    match found[..] {
        [(at, true)] => Some(at),
        _ => None,
    }
}
fn is_class(t: *const Type) -> bool {
    kind_of(t) <= BASES
}

/// Whether one who asks for `wanted` takes a thing of `thrown`, and what they
/// get: where that part of it is, or the pointer it is.
fn takes(wanted: *const Type, thrown: *const Type, thing: *const u8) -> Option<*const u8> {
    if objc::is_taken(wanted) || objc::is_taken(thrown) {
        return (objc::is_taken(wanted) && objc::is_taken(thrown) && objc::takes(wanted, get(thing.cast()))).then_some(thing);
    }
    if kind_of(wanted) == POINTER {
        let to_none = text(get(thrown).name) == b"Dn";
        if to_none {
            return Some(null());
        }
        if kind_of(thrown) != POINTER {
            return None;
        }
        let pointer = get(thing.cast::<*const u8>());
        if same(wanted, thrown) {
            return Some(pointer);
        }
        let (flags, more) = (get(thrown).more as usize as u32, get(wanted).more as usize as u32);
        // Constant things stay constant.
        if flags & !more & 7 != 0 {
            return None;
        }
        let (from, to) = (get(thrown).pointee, get(wanted).pointee);
        if same(from, to) || text(get(to).name) == b"v" && kind_of(from) != 6 {
            return Some(pointer);
        }
        return if is_class(from) && is_class(to) { part(from, pointer, to) } else { None };
    }
    if same(wanted, thrown) {
        return Some(thing);
    }
    if is_class(wanted) && is_class(thrown) { part(thrown, thing, wanted) } else { None }
}

/// Whom the tables of C++ functions name to be asked.
pub extern "C" fn personality(_: i32, actions: i32, _: u64, way: *mut Thrown, context: &mut Context) -> i32 {
    if context.function().language == 0 {
        return unwind::CONTINUE;
    }
    let landing = match unwind::landing(context) {
        Some(Some(landing)) => landing,
        // Nothing may be thrown here.
        _ => {
            begin_catch(way);
            stop_program(way)
        }
    };
    if landing.at == 0 {
        return unwind::CONTINUE;
    }
    let ours = is_ours(way);
    let taken = |kind: u64| {
        if kind == 0 {
            return Some(if ours { at(of(way)).thing.cast_const() } else { null() });
        }
        let one = ours.then(|| at(of(way)))?;
        takes(kind as *const Type, one.kind, one.thing)
    };
    let mut handler = None;
    for ask in &landing.asks {
        handler = match ask {
            Ask::Clean => None,
            Ask::Catch { number, kind } => taken(*kind).map(|thing| (*number, thing)),
            Ask::Not { number, kinds } => (!kinds.iter().any(|&k| taken(k).is_some())).then_some((*number, null())),
        };
        if handler.is_some() {
            break;
        }
    }
    if actions & unwind::SEARCH != 0 {
        let Some((_, thing)) = handler else { return unwind::CONTINUE };
        if ours {
            at(of(way)).adjusted = thing.cast_mut();
        }
        return unwind::FOUND;
    }
    let which = match handler {
        Some((number, _)) if actions & unwind::HANDLER != 0 => number,
        _ if landing.asks.contains(&Ask::Clean) => 0,
        _ => return unwind::CONTINUE,
    };
    context.land(landing.at, way, which);
    unwind::INSTALL
}
extern "C" fn unexpected(way: *mut Thrown) -> ! {
    begin_catch(way);
    stop_program(way)
}

// What a thing is.

fn type_of(thing: *const u8) -> *const Type {
    get(get(thing.cast::<*const *const Type>()).wrapping_sub(1))
}
/// `dynamic_cast` of `thing`, which is known as a `from`, to a `to`.
extern "C" fn dynamic_cast(thing: *const u8, from: *const Type, to: *const Type, _: isize) -> *const u8 {
    if thing.is_null() {
        return null();
    }
    let whole = thing.wrapping_offset(get(get(thing.cast::<*const isize>()).wrapping_sub(2)));
    let kind = type_of(thing);
    let mut found: Vec<(*const u8, bool)> = Vec::new();
    parts(kind, whole, true, 0, &mut |t, at, public| {
        if same(t, to) && !found.iter().any(|f| f.0 == at) {
            found.push((at, public));
        }
    });
    let holds = |t: *const Type, at: *const u8| {
        let mut yes = false;
        parts(t, at, true, 0, &mut |t, at, public| yes |= public && at == thing && same(t, from));
        yes
    };
    // The one it is a part of, or else another part of the whole.
    let mut around = found.iter().filter(|f| holds(to, f.0));
    match (around.next(), around.next()) {
        (Some(one), None) => one.0,
        (None, _) if holds(kind, whole) => match found[..] {
            [(at, true)] => at,
            _ => null(),
        },
        _ => null(),
    }
}
extern "C" fn bad_cast_from(caller: *const Caller) -> ! {
    throw_own(BAD_CAST, "", caller)
}
extern "C" fn bad_typeid_from(caller: *const Caller) -> ! {
    throw_own(BAD_TYPEID, "", caller)
}
extern "C" fn bad_length_from(caller: *const Caller) -> ! {
    throw_own(BAD_LENGTH, "", caller)
}
extern "C" fn pure() -> ! {
    say("the program called a function that its class only promises");
    process::abort()
}

// Things that are made once.

fn flag<'a>(at: *const u8) -> &'a AtomicU8 {
    // SAFETY: the compiler put it there for this.
    unsafe { &*at.cast() }
}
/// 1 if it is to be made now, which `guard_release` ends.
extern "C" fn guard_acquire(at: *const u8) -> i32 {
    let (made, busy) = (flag(at), flag(at.wrapping_add(1)));
    loop {
        if made.load(Acquire) != 0 {
            return 0;
        }
        if busy.swap(1, Acquire) == 0 {
            if made.load(Acquire) == 0 {
                return 1;
            }
            busy.store(0, Release);
            return 0;
        }
        thread::sched_yield();
    }
}
extern "C" fn guard_release(at: *const u8) {
    flag(at).store(1, Release);
    flag(at.wrapping_add(1)).store(0, Release);
}
extern "C" fn guard_abort(at: *const u8) {
    flag(at.wrapping_add(1)).store(0, Release);
}

// Memory: as `malloc`, but that it throws when there is none.

extern "C" fn new_from(size: usize, caller: *const Caller) -> *mut u8 {
    let at = memory::malloc(size.max(1));
    if at.is_null() { throw_own(BAD_ALLOC, "", caller) } else { at }
}
extern "C" fn new_aligned_from(size: usize, align: usize, caller: *const Caller) -> *mut u8 {
    match memory::aligned(align.max(16), size.max(1)) {
        Some(at) if !at.is_null() => at,
        _ => throw_own(BAD_ALLOC, "", caller),
    }
}
extern "C" fn new_quiet(size: usize) -> *mut u8 {
    memory::malloc(size.max(1))
}

struct Name(&'static str, *const ());
// SAFETY: it is only an address.
unsafe impl Sync for Name {}
macro_rules! table {
    ($($name:literal $what:expr;)*) => { &[$(Name($name, $what as *const ()),)*] };
}
static NAMES: &[Name] = table! {
    "___cxa_allocate_exception" allocate;
    "___cxa_free_exception" free;
    "___cxa_throw" throw;
    "___cxa_rethrow" rethrow;
    "___cxa_begin_catch" begin_catch;
    "___cxa_end_catch" end_catch;
    "___cxa_get_exception_ptr" thing_of;
    "___cxa_current_exception_type" kind_held;
    "___cxa_current_primary_exception" primary;
    "___cxa_rethrow_primary_exception" rethrow_primary;
    "___cxa_increment_exception_refcount" one_more;
    "___cxa_decrement_exception_refcount" drop_one;
    "___cxa_uncaught_exceptions" waiting;
    "___cxa_uncaught_exception" is_waiting;
    "___cxa_call_unexpected" unexpected;
    "___cxa_bad_cast" bad_cast;
    "___cxa_bad_typeid" bad_typeid_;
    "___cxa_throw_bad_array_new_length" bad_length;
    "___cxa_pure_virtual" pure;
    "___cxa_deleted_virtual" pure;
    "___cxa_guard_acquire" guard_acquire;
    "___cxa_guard_release" guard_release;
    "___cxa_guard_abort" guard_abort;
    "___cxa_thread_atexit" thread::_tlv_atexit;
    "___dynamic_cast" dynamic_cast;
    "___gxx_personality_v0" personality;
    "__ZSt9terminatev" terminate;
    "__ZSt13set_terminatePFvvE" set_terminate;
    "__ZSt13get_terminatev" get_terminate;
    "__ZSt18uncaught_exceptionv" is_waiting;
    "__ZSt19uncaught_exceptionsv" waiting;
    "__ZSt17current_exceptionv" current;
    "__ZSt17rethrow_exceptionSt13exception_ptr" rethrow_kept;
    "__ZNSt13exception_ptrC1ERKS_" kept_copy;
    "__ZNSt13exception_ptrC2ERKS_" kept_copy;
    "__ZNSt13exception_ptraSERKS_" kept_set;
    "__ZNSt13exception_ptrD1Ev" kept_end;
    "__ZNSt13exception_ptrD2Ev" kept_end;
    "__Znwm" new;
    "__Znam" new;
    "__ZnwmSt11align_val_t" new_aligned;
    "__ZnamSt11align_val_t" new_aligned;
    "__ZnwmRKSt9nothrow_t" new_quiet;
    "__ZnamRKSt9nothrow_t" new_quiet;
    "__ZSt7nothrow" &raw const KINDS;
    "__ZdlPv" memory::free;
    "__ZdaPv" memory::free;
    "__ZdlPvm" memory::free;
    "__ZdaPvm" memory::free;
    "__ZdlPvSt11align_val_t" memory::free;
    "__ZdaPvSt11align_val_t" memory::free;
    "__ZdlPvmSt11align_val_t" memory::free;
    "__ZdlPvRKSt9nothrow_t" memory::free;
    "__ZdaPvRKSt9nothrow_t" memory::free;
    "__ZNSt11logic_errorC1EPKc" new_logic;
    "__ZNSt11logic_errorC2EPKc" new_logic;
    "__ZNSt11logic_errorC1ERKS_" copy_logic;
    "__ZNSt11logic_errorC2ERKS_" copy_logic;
    "__ZNSt11logic_errorC1ERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE" new_logic_of;
    "__ZNSt11logic_errorC2ERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE" new_logic_of;
    "__ZNSt13runtime_errorC1EPKc" new_runtime;
    "__ZNSt13runtime_errorC2EPKc" new_runtime;
    "__ZNSt13runtime_errorC1ERKS_" copy_runtime;
    "__ZNSt13runtime_errorC2ERKS_" copy_runtime;
    "__ZNSt13runtime_errorC1ERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE" new_runtime_of;
    "__ZNSt13runtime_errorC2ERKNSt3__112basic_stringIcNS0_11char_traitsIcEENS0_9allocatorIcEEEE" new_runtime_of;
    "__ZNSt9bad_allocC1Ev" new_plain::<BAD_ALLOC>;
    "__ZNSt20bad_array_new_lengthC1Ev" new_plain::<BAD_LENGTH>;
    "__ZNSt8bad_castC1Ev" new_plain::<BAD_CAST>;
};

/// What of all that has this name: a function, a type or a class's table.
pub fn find(name: &str) -> Option<*const ()> {
    if let Some(known) = NAMES.iter().find(|n| n.0 == name) {
        return Some(known.1);
    }
    if let Some(n) = KIND_NAMES.iter().position(|n| *n == name) {
        return Some((&raw const KINDS[n]).cast());
    }
    let class = |name: &str| CLASSES.iter().position(|c| c.name == name);
    if let Some(of) = name.strip_prefix("__ZTI") {
        if let Some(n) = class(of) {
            return Some((&raw const TYPES[n]).cast());
        }
        let (n, of) = match (of.strip_prefix("PK"), of.strip_prefix('P')) {
            (Some(of), _) => (2, of),
            (_, Some(of)) => (1, of),
            _ => (0, of),
        };
        let own = OWN_NAMES.iter().position(|o| *o == of)?;
        return Some((&raw const OWN_TYPES[own][n]).cast());
    }
    if let Some(of) = name.strip_prefix("__ZTS") {
        return class(of).map(|n| TYPES[n].name.cast());
    }
    if let Some(of) = name.strip_prefix("__ZTV") {
        return class(of).map(|n| (&raw const TABLES[n]).cast());
    }
    if let Some(of) = name.strip_prefix("__ZNK").and_then(|n| n.strip_suffix("4whatEv")) {
        return class(of).map(|n| TABLES[n].what as *const ());
    }
    // The ends of the classes: `__ZNSt12length_errorD1Ev`.
    let (of, end) = name.strip_prefix("__ZN")?.split_at_checked(name.len().checked_sub(8)?)?;
    let n = class(of)?;
    let plain = !has_text(n);
    match end {
        "D0Ev" => Some(finish_and_free as *const ()),
        // Also of a class of the program's own that is one of these.
        "D1Ev" | "D2Ev" => Some(if plain { nothing as *const () } else { finish_text as *const () }),
        _ => None,
    }
}
