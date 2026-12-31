//! What Objective-C stands on (ADR-0560): classes, messages, who still needs an
//! object, and what is thrown. Layouts and names are those Apple publishes for
//! its runtime; the code is ours.
//!
//! An object is its class and then its variables. In front of one made here are
//! two words: how many need it, and what else is known of it.

use alloc::{borrow::ToOwned, boxed::Box, collections::BTreeMap, format, string::String, vec::Vec};
use core::{
    arch::naked_asm,
    cell::Cell,
    ptr::{null, null_mut},
    sync::atomic::{
        AtomicPtr, AtomicU32, AtomicUsize,
        Ordering::{AcqRel, Acquire, Relaxed, Release},
    },
};

use crate::{
    cxx,
    lock::{Again, Shared},
    memory,
    raw::{self, get, maybe, put},
    say, thread,
};

pub type Id = *mut u8;
/// A name for a message: the same address for the same name.
pub type Sel = *const u8;
pub type Imp = *const ();

/// A class as the compiler lays it out.
#[repr(C)]
pub struct Class {
    pub meta: *mut Class,
    pub parent: *mut Class,
    /// Apple's own cache was here; here is what is known of the class.
    known: *const Known,
    unused: usize,
    /// Where the file describes it, with flags in its lowest bits.
    data: usize,
}
impl Clone for Class {
    fn clone(&self) -> Self {
        *self
    }
}
impl Copy for Class {}

/// What the file says of a class.
#[repr(C)]
#[derive(Clone, Copy)]
struct Told {
    flags: u32,
    start: u32,
    size: u32,
    more: u32,
    strong: *const u8,
    name: *const u8,
    methods: *const u32,
    protocols: *const usize,
    variables: *const u32,
    weak: *const u8,
    properties: *const u32,
}
const IS_META: u32 = 1;

/// A method, as a program may hold it.
#[repr(C)]
pub struct Method {
    name: Sel,
    types: *const u8,
    does: AtomicPtr<()>,
    /// The same as `types` for one of ours, piece by piece.
    own: Shape,
}

/// What is known of a class. `RUNTIME` is locked whenever it is changed.
pub struct Known {
    name: *const u8,
    is_meta: bool,
    /// How large its objects are.
    size: Cell<usize>,
    methods: Cell<Option<&'static BTreeMap<usize, &'static Method>>>,
    protocols: Cell<Option<&'static [*const Protocol]>>,
    variables: *const u32,
    properties: Cell<Option<&'static BTreeMap<String, &'static Property>>>,
    /// 0 not asked yet, 1 its `initialize` runs, 2 done; and in which thread.
    state: AtomicU32,
    begun_by: AtomicU32,
    /// What ends the part of an object that is of this class of ours.
    end: Option<fn(Id)>,
    /// How many classes of ours, this one and those above it, keep something with an object.
    rooms: Cell<usize>,
    /// One of our own classes, not one the program brought or made.
    ours: Cell<bool>,
    /// Swift makes its objects, and what is in front of them is not known.
    swift: bool,
}

#[repr(C)]
pub struct Property {
    name: *const u8,
    attributes: *const u8,
}

/// A protocol as the compiler lays it out.
#[repr(C)]
pub struct Protocol {
    isa: *mut Class,
    pub name: *const u8,
    protocols: *const usize,
    methods: *const u32,
    class_methods: *const u32,
    optional: *const u32,
    optional_class: *const u32,
}

/// Those for one kind of object. A number is in front of its variables.
struct Before {
    count: AtomicUsize,
    marks: AtomicUsize,
}
const BEFORE: usize = size_of::<Before>();
/// In front of that is a word for each class of ours that keeps something with it: within the
/// object a program would find it where the published headers have nothing. `marks` says how many.
fn room(rooms: usize) -> usize {
    BEFORE + (rooms * 8).next_multiple_of(16)
}
const ROOMS: u32 = 8;
/// Somebody holds it weakly, or has something bound to it.
const NOTED: usize = 1;
/// It is on its way out.
const ENDING: usize = 2;

struct Runtime {
    names: BTreeMap<Vec<u8>, usize>,
    classes: BTreeMap<Vec<u8>, usize>,
    protocols: BTreeMap<Vec<u8>, usize>,
    entries: BTreeMap<(usize, usize), &'static Entry>,
    /// Who holds an object weakly, by the object.
    weak: BTreeMap<usize, Vec<usize>>,
    /// What is bound to an object: key, value, how.
    bound: BTreeMap<usize, Vec<(usize, usize, usize)>>,
    /// Locks for `@synchronized`, and how many use each.
    locks: BTreeMap<usize, (&'static Again, usize)>,
}
static RUNTIME: Shared<Runtime> = Shared::new(Runtime {
    names: BTreeMap::new(),
    classes: BTreeMap::new(),
    protocols: BTreeMap::new(),
    entries: BTreeMap::new(),
    weak: BTreeMap::new(),
    bound: BTreeMap::new(),
    locks: BTreeMap::new(),
});

// Our own classes.

/// A message one of our classes knows, what it does, and what that takes and gives.
pub struct Does(pub &'static str, pub Imp, pub Shape);
/// How the runtime writes what a method gives, `@`, `:`, and what else it takes.
pub type Shape = &'static [&'static str];
/// What a method can take or give.
pub trait Kind {
    const SAID: &'static str;
}
macro_rules! kinds {
    ($($kind:ty: $said:literal;)*) => { $(impl Kind for $kind { const SAID: &'static str = $said; })* };
}
kinds! {
    (): "v"; bool: "B"; i8: "c"; u8: "C"; i16: "s"; u16: "S"; i32: "i"; u32: "I"; i64: "q"; u64: "Q"; isize: "q"; usize: "Q"; f32: "f"; f64: "d"; char: "I";
    wolfos_cocoa::shape::Point: "{CGPoint=dd}"; wolfos_cocoa::shape::Size: "{CGSize=dd}"; wolfos_cocoa::shape::Rect: "{CGRect={CGPoint=dd}{CGSize=dd}}";
    wolfos_cocoa::shape::Matrix: "{CGAffineTransform=dddddd}"; crate::found::Range: "{_NSRange=QQ}"; wolfos_macho::decimal::Raw: "{?=b8b4b1b1b18[8S]}";
}
// A name is written so; what else is only looked at is taken for one, which does no harm.
impl<T> Kind for *const T {
    const SAID: &'static str = ":";
}
impl<T> Kind for *mut T {
    const SAID: &'static str = "@";
}
impl<T> Kind for &T {
    const SAID: &'static str = "@";
}
impl<T> Kind for Option<T> {
    const SAID: &'static str = "@?";
}
/// `M` only tells one count of words from another.
pub trait Method_<M> {
    const SHAPE: Shape;
}
macro_rules! shapes {
    ($(($($more:ident)*))*) => { $(impl<F, O, N, R: Kind, $($more: Kind),*> Method_<(O, N, R, $($more),*)> for F where F: Fn(O, N, $($more),*) -> R {
        const SHAPE: Shape = &[R::SAID, "@", ":", $($more::SAID),*];
    })* };
}
shapes! { () (A) (A B) (A B C) (A B C D) (A B C D E) (A B C D E G) (A B C D E G H) (A B C D E G H I) (A B C D E G H I J) (A B C D E G H I J K) (A B C D E G H I J K L) }
// Those that take as many words as they are given.
impl<F: Fn()> Method_<()> for F {
    const SHAPE: Shape = &["@", "@", ":", "@"];
}
impl<A, B, C, R> Kind for extern "C" fn(A, B, C) -> R {
    const SAID: &'static str = "^?";
}
pub const fn shape<M, F: Method_<M>>(_: &F) -> Shape {
    F::SHAPE
}
// SAFETY: it is only an address.
unsafe impl Sync for Does {}

/// One of our classes.
pub struct Own {
    pub name: &'static str,
    pub parent: &'static str,
    /// Where the address of what it keeps is in its objects, and what ends that.
    pub keeps: Keeping,
    pub does: &'static [Does],
    pub class_does: &'static [Does],
}

/// What objects of one of our classes keep.
pub trait Keeps: Default + 'static {
    fn place() -> &'static AtomicUsize;
}
/// `$kind` is what an object of a class keeps.
macro_rules! keeps {
    ($kind:ty) => {
        impl $crate::objc::Keeps for $kind {
            fn place() -> &'static core::sync::atomic::AtomicUsize {
                static PLACE: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
                &PLACE
            }
        }
    };
}
pub(crate) use keeps;

/// The messages of a class: `"name:" what_it_does`.
macro_rules! does {
    ($($name:literal $what:path;)*) => {
        &[$($crate::objc::Does($name, $what as *const (), $crate::objc::shape(&$what))),*]
    };
}
pub(crate) use does;

/// What an object keeps for one of our classes it is of.
pub fn kept<'a, T: Keeps>(object: Id) -> &'a T {
    let at = kept_at::<T>(object);
    if get(at).is_null() {
        put(at, Box::into_raw(Box::new(T::default())));
    }
    // SAFETY: it is there as long as the object, which who asks has.
    unsafe { &*get(at) }
}
fn kept_at<T: Keeps>(object: Id) -> *mut *mut T {
    let place = T::place().load(Relaxed);
    if known(class_of(object)).swift {
        return *ASIDE.take().entry((object as usize, place)).or_insert_with(|| Box::into_raw(Box::new(null_mut::<T>())) as usize) as *mut *mut T;
    }
    object.wrapping_sub(place).cast()
}
/// What our classes keep for objects that Swift made, by whose it is and which.
static ASIDE: Shared<BTreeMap<(usize, usize), usize>> = Shared::new(BTreeMap::new());
/// Ends it with the object.
pub fn end_kept<T: Keeps>(object: Id) {
    if known(class_of(object)).swift {
        let Some(at) = ASIDE.take().remove(&(object as usize, T::place().load(Relaxed))) else { return };
        // SAFETY: `kept_at` made the word, and what is in it was made by `kept`.
        let kept = *unsafe { Box::from_raw(at as *mut *mut T) };
        if !kept.is_null() {
            // SAFETY: as above.
            drop(unsafe { Box::from_raw(kept) });
        }
        return;
    }
    let at = kept_at::<T>(object);
    let kept = get(at);
    if !kept.is_null() {
        put(at, null_mut());
        // SAFETY: `kept` made it, and nobody has the object any more.
        drop(unsafe { Box::from_raw(kept) });
    }
}
type Keeping = Option<(fn() -> &'static AtomicUsize, fn(Id))>;
pub const fn keeping<T: Keeps>() -> Keeping {
    Some((T::place, end_kept::<T>))
}

// Sending.

/// What a class does for a name.
#[repr(C)]
struct Entry {
    class: usize,
    name: usize,
    does: usize,
}
static NOBODY: Entry = Entry { class: 0, name: 0, does: 0 };
const PLACES: usize = 4096;
static FOUND: [AtomicPtr<Entry>; PLACES] = [const { AtomicPtr::new((&raw const NOBODY).cast_mut()) }; PLACES];

/// `$object` is where the object is found, `$name` the message, and `$none` is
/// what is done if there is no object. Every register that may have a word of
/// the message is as it was when it gets there.
macro_rules! sends {
    ($fn:ident, $object:literal, $name:literal, [$($first:literal),*], [$($none:literal),*]) => {
        #[unsafe(naked)]
        pub extern "C" fn $fn() {
            naked_asm!(
                ".cfi_startproc", $($first,)*
                concat!("test ", $object, ", ", $object), "jz 3f",
                "mov [rsp - 8], rax",
                concat!("mov r10, [", $object, "]"),
                "mov r11, r10", "shr r11, 3", concat!("xor r11, ", $name), "and r11d, {last}",
                "lea rax, [rip + {found}]", "mov r11, [rax + r11 * 8]", "mov rax, [rsp - 8]",
                "cmp [r11], r10", "jne 2f", concat!("cmp [r11 + 8], ", $name), "jne 2f",
                "jmp [r11 + 16]",
                "2:",
                "push rbp", ".cfi_def_cfa_offset 16", ".cfi_offset rbp, -16", "mov rbp, rsp", ".cfi_def_cfa_register rbp", "sub rsp, 192",
                "mov [rsp], rdi", "mov [rsp + 8], rsi", "mov [rsp + 16], rdx", "mov [rsp + 24], rcx", "mov [rsp + 32], r8", "mov [rsp + 40], r9", "mov [rsp + 48], rax",
                "movups [rsp + 64], xmm0", "movups [rsp + 80], xmm1", "movups [rsp + 96], xmm2", "movups [rsp + 112], xmm3",
                "movups [rsp + 128], xmm4", "movups [rsp + 144], xmm5", "movups [rsp + 160], xmm6", "movups [rsp + 176], xmm7",
                concat!("mov rax, ", $object), concat!("mov rsi, ", $name), "mov rdi, rax", "mov rdx, r10",
                "call {look}", "mov r11, rax",
                "mov rdi, [rsp]", "mov rsi, [rsp + 8]", "mov rdx, [rsp + 16]", "mov rcx, [rsp + 24]", "mov r8, [rsp + 32]", "mov r9, [rsp + 40]", "mov rax, [rsp + 48]",
                "movups xmm0, [rsp + 64]", "movups xmm1, [rsp + 80]", "movups xmm2, [rsp + 96]", "movups xmm3, [rsp + 112]",
                "movups xmm4, [rsp + 128]", "movups xmm5, [rsp + 144]", "movups xmm6, [rsp + 160]", "movups xmm7, [rsp + 176]",
                "leave", ".cfi_def_cfa rsp, 8", ".cfi_restore rbp", "jmp r11",
                "3:", $($none,)* "ret", ".cfi_endproc",
                last = const PLACES - 1, found = sym FOUND, look = sym look_up,
            )
        }
    };
}
sends! { msg_send, "rdi", "rsi", [], ["xor eax, eax", "xor edx, edx", "xorps xmm0, xmm0", "xorps xmm1, xmm1"] }
sends! { msg_send_struct, "rsi", "rdx", [], ["mov rax, rdi"] }
sends! { msg_send_float, "rdi", "rsi", [], ["fldz"] }
sends! { msg_send_floats, "rdi", "rsi", [], ["fldz", "fldz"] }

/// The same, but what the parent of the class does.
macro_rules! sends_parent {
    ($fn:ident, $pair:literal, $name:literal, $class:literal) => {
        #[unsafe(naked)]
        pub extern "C" fn $fn() {
            naked_asm!(
                ".cfi_startproc", concat!("mov r10, [", $pair, " + 8]"), $class, concat!("mov ", $pair, ", [", $pair, "]"),
                "mov [rsp - 8], rax",
                "mov r11, r10", "shr r11, 3", concat!("xor r11, ", $name), "and r11d, {last}",
                "lea rax, [rip + {found}]", "mov r11, [rax + r11 * 8]", "mov rax, [rsp - 8]",
                "cmp [r11], r10", "jne 2f", concat!("cmp [r11 + 8], ", $name), "jne 2f",
                "jmp [r11 + 16]",
                "2:",
                "push rbp", ".cfi_def_cfa_offset 16", ".cfi_offset rbp, -16", "mov rbp, rsp", ".cfi_def_cfa_register rbp", "sub rsp, 192",
                "mov [rsp], rdi", "mov [rsp + 8], rsi", "mov [rsp + 16], rdx", "mov [rsp + 24], rcx", "mov [rsp + 32], r8", "mov [rsp + 40], r9", "mov [rsp + 48], rax",
                "movups [rsp + 64], xmm0", "movups [rsp + 80], xmm1", "movups [rsp + 96], xmm2", "movups [rsp + 112], xmm3",
                "movups [rsp + 128], xmm4", "movups [rsp + 144], xmm5", "movups [rsp + 160], xmm6", "movups [rsp + 176], xmm7",
                concat!("mov rax, ", $pair), concat!("mov rsi, ", $name), "mov rdi, rax", "mov rdx, r10",
                "call {look}", "mov r11, rax",
                "mov rdi, [rsp]", "mov rsi, [rsp + 8]", "mov rdx, [rsp + 16]", "mov rcx, [rsp + 24]", "mov r8, [rsp + 32]", "mov r9, [rsp + 40]", "mov rax, [rsp + 48]",
                "movups xmm0, [rsp + 64]", "movups xmm1, [rsp + 80]", "movups xmm2, [rsp + 96]", "movups xmm3, [rsp + 112]",
                "movups xmm4, [rsp + 128]", "movups xmm5, [rsp + 144]", "movups xmm6, [rsp + 160]", "movups xmm7, [rsp + 176]",
                "leave", ".cfi_def_cfa rsp, 8", ".cfi_restore rbp", "jmp r11", ".cfi_endproc",
                last = const PLACES - 1, found = sym FOUND, look = sym look_up,
            )
        }
    };
}
sends_parent! { msg_send_super, "rdi", "rsi", "nop" }
sends_parent! { msg_send_super_struct, "rsi", "rdx", "nop" }
sends_parent! { msg_send_super2, "rdi", "rsi", "mov r10, [r10 + 8]" }
sends_parent! { msg_send_super2_struct, "rsi", "rdx", "mov r10, [r10 + 8]" }

macro_rules! any {
    ($arg:expr) => {
        _
    };
}
pub(crate) use any;
/// Send a message: `send!(object, "name:", word; what comes back)`.
macro_rules! send {
    ($object:expr, $name:literal $(, $arg:expr)*; $back:ty) => {{
        let does: extern "C" fn($crate::objc::Id, $crate::objc::Sel $(, $crate::objc::any!($arg))*) -> $back =
            // SAFETY: that is how what it does is called: the words given are the
            // message's, as its documentation has them.
            unsafe { core::mem::transmute($crate::objc::msg_send as *const ()) };
        does($object, $crate::objc::sel!($name) $(, $arg)*)
    }};
    ($object:expr, $name:literal $(, $arg:expr)*) => { $crate::objc::send!($object, $name $(, $arg)*; $crate::objc::Id) };
}
pub(crate) use send;
/// Give an object something by the name of what sets it.
pub fn set<T>(object: Id, name: Sel, value: T) {
    // SAFETY: what sets one thing takes that one, and gives nothing.
    let does: extern "C" fn(Id, Sel, T) = unsafe { core::mem::transmute(msg_send as *const ()) };
    does(object, name, value);
}
/// Ask an object for another by the name of what gives it.
pub fn ask(object: Id, name: Sel) -> Id {
    // SAFETY: what gives an object takes nothing.
    let does: extern "C" fn(Id, Sel) -> Id = unsafe { core::mem::transmute(msg_send as *const ()) };
    does(object, name)
}
/// Begin a view as a class of ours does, whatever the program's own says to that.
pub fn begin_as(class: *mut Class, object: Id, area: wolfos_cocoa::shape::Rect) -> Id {
    let name = sel!("initWithFrame:");
    let Some(does) = find(class, name) else { return object };
    // SAFETY: all of them take an area, and give the object.
    let does: extern "C" fn(Id, Sel, wolfos_cocoa::shape::Rect) -> Id = unsafe { core::mem::transmute(does) };
    does(object, name, area)
}
/// A name as messages have it.
macro_rules! sel {
    ($name:literal) => {{
        static NAME: core::sync::atomic::AtomicPtr<u8> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
        let known = NAME.load(core::sync::atomic::Ordering::Relaxed);
        if known.is_null() {
            let known = $crate::objc::name($name.as_bytes());
            NAME.store(known.cast_mut(), core::sync::atomic::Ordering::Relaxed);
            known
        } else {
            known.cast_const()
        }
    }};
}
pub(crate) use sel;

/// What an object's class does for a name, found the long way.
extern "C" fn look_up(object: Id, name: Sel, class: *mut Class) -> Imp {
    initialize(object, class);
    if let Some(does) = find(class, name) {
        return does;
    }
    // The class may yet make one.
    let is_meta = known(class).is_meta;
    let (asked, made): (Id, Sel) = if is_meta { (object, sel!("resolveClassMethod:")) } else { (class.cast(), sel!("resolveInstanceMethod:")) };
    if find(get(asked.cast::<*mut Class>()), made).is_some() {
        // SAFETY: that is how these two are called.
        let ask: extern "C" fn(Id, Sel, Sel) -> bool = unsafe { core::mem::transmute(msg_send as *const ()) };
        if ask(asked, made, name)
            && let Some(does) = find(class, name)
        {
            return does;
        }
    }
    LAST_UNKNOWN.store(name.cast_mut(), Relaxed);
    unknown as *const ()
}
static LAST_UNKNOWN: AtomicPtr<u8> = AtomicPtr::new(null_mut());

/// Nobody knows the message: another may take it, else it is thrown.
#[unsafe(naked)]
extern "C" fn unknown() {
    naked_asm!(
        ".cfi_startproc", "push rbp", ".cfi_def_cfa_offset 16", ".cfi_offset rbp, -16", "mov rbp, rsp", ".cfi_def_cfa_register rbp", "sub rsp, 192",
        "mov [rsp], rdi", "mov [rsp + 8], rsi", "mov [rsp + 16], rdx", "mov [rsp + 24], rcx", "mov [rsp + 32], r8", "mov [rsp + 40], r9", "mov [rsp + 48], rax",
        "movups [rsp + 64], xmm0", "movups [rsp + 80], xmm1", "movups [rsp + 96], xmm2", "movups [rsp + 112], xmm3",
        "movups [rsp + 128], xmm4", "movups [rsp + 144], xmm5", "movups [rsp + 160], xmm6", "movups [rsp + 176], xmm7",
        "mov rdi, rsp", "call {other}",
        "test eax, eax", "jz 2f", "cmp eax, 3", "jae 4f",
        // Another object is in the place of the first now.
        "mov rdi, [rsp]", "mov rsi, [rsp + 8]", "mov rdx, [rsp + 16]", "mov rcx, [rsp + 24]", "mov r8, [rsp + 32]", "mov r9, [rsp + 40]", "mov r11, rax", "mov rax, [rsp + 48]",
        "movups xmm0, [rsp + 64]", "movups xmm1, [rsp + 80]", "movups xmm2, [rsp + 96]", "movups xmm3, [rsp + 112]",
        "movups xmm4, [rsp + 128]", "movups xmm5, [rsp + 144]", "movups xmm6, [rsp + 160]", "movups xmm7, [rsp + 176]",
        ".cfi_remember_state", "leave", ".cfi_def_cfa rsp, 8", ".cfi_restore rbp", "cmp r11d, 2", "je 3f", "jmp {send}", "3: jmp {send_struct}",
        // It was taken: what it gave is there.
        "4:", ".cfi_restore_state", ".cfi_remember_state", "mov rdx, [rsp + 8]", "movups xmm0, [rsp + 64]", "movups xmm1, [rsp + 80]", "mov rax, [rsp]", "je 5f", "fld tbyte ptr [rsp + 64]",
        "5:", "leave", ".cfi_def_cfa rsp, 8", ".cfi_restore rbp", "ret",
        "2:", ".cfi_restore_state", "mov rdi, [rsp]", "mov rsi, [rsp + 8]", "mov rdx, [rsp + 16]", "leave", ".cfi_def_cfa rsp, 8", ".cfi_restore rbp", "jmp {throw}", ".cfi_endproc",
        other = sym other_target, send = sym msg_send, send_struct = sym msg_send_struct, throw = sym throw_unknown,
    )
}
/// Which of the first words are the object and the name.
fn told(words: *const usize) -> (usize, Id, Sel) {
    let last = LAST_UNKNOWN.load(Relaxed) as usize;
    if get(words.wrapping_add(1)) == last { (0, get(words) as Id, last as Sel) } else { (1, get(words.wrapping_add(1)) as Id, get(words.wrapping_add(2)) as Sel) }
}
/// 0 nobody takes it, 1 another object does, 2 the same for one that comes back in
/// memory, 3 and 4 it was taken (`found::invoke`).
extern "C" fn other_target(words: *mut usize) -> i32 {
    let (at, object, name) = told(words);
    if let Some(class) = class_name(class_of(object)).strip_prefix(GONE).filter(|_| stays()) {
        crate::found::raise("NSInternalInconsistencyException", &format!("*** -[{class} {}]: message sent to deallocated instance {object:p}", shown(name)));
    }
    if name == sel!("forwardingTargetForSelector:") {
        return 0;
    }
    let other = if find(class_of(object), sel!("forwardingTargetForSelector:")).is_some() { send!(object, "forwardingTargetForSelector:", name) } else { null_mut() };
    if other.is_null() || other == object {
        return crate::found::invoke::pass_on(words.cast(), object, name);
    }
    put(words.wrapping_add(at), other as usize);
    at as i32 + 1
}
crate::unwind::from_caller! {
    throw_unknown rcx throw_unknown_from;
}
extern "C" fn throw_unknown_from(a: usize, b: usize, c: usize, caller: *const crate::unwind::Caller) -> ! {
    let (_, object, name) = told([a, b, c].as_ptr());
    let is_class = is_class(object);
    let class = if is_class { class_name(object.cast()) } else { class_name(get(object.cast())) };
    let reason = format!("{}[{class} {}]: unrecognized selector sent to {} {object:p}", if is_class { '+' } else { '-' }, shown(name), if is_class { "class" } else { "instance" });
    throw_from(crate::found::exception("NSInvalidArgumentException", &reason), caller)
}

fn slot(class: usize, name: usize) -> &'static AtomicPtr<Entry> {
    &FOUND[((class >> 3) ^ name) & (PLACES - 1)]
}
/// What is known may be so no more.
fn forget_found() {
    RUNTIME.take().entries.clear();
    for place in &FOUND {
        place.store((&raw const NOBODY).cast_mut(), Release);
    }
}

/// What objects of a class do for a name.
pub fn find(class: *mut Class, name: Sel) -> Option<Imp> {
    let key = (class as usize, name as usize);
    let known = RUNTIME.take().entries.get(&key).copied();
    let entry = match known {
        Some(entry) => entry,
        None => {
            let method = method_of(class, name)?;
            let mut runtime = RUNTIME.take();
            *runtime.entries.entry(key).or_insert_with(|| Box::leak(Box::new(Entry { class: key.0, name: key.1, does: method.does.load(Relaxed) as usize })))
        }
    };
    slot(key.0, key.1).store((&raw const *entry).cast_mut(), Release);
    Some(entry.does as Imp)
}
pub fn method_of(mut class: *mut Class, name: Sel) -> Option<&'static Method> {
    while !class.is_null() {
        if let Some(method) = known(class).methods.get().and_then(|all| all.get(&(name as usize))) {
            return Some(method);
        }
        class = get(class).parent;
    }
    None
}

/// Before the first message to it a class is told once.
fn initialize(object: Id, class: *mut Class) {
    let about = known(class);
    // It is the class that is told, whoever is asked first.
    let class = if about.is_meta { object.cast::<Class>() } else { class };
    if about.is_meta && !is_class(object) || known(class).state.load(Acquire) == 2 {
        return;
    }
    let parent = get(class).parent;
    if !parent.is_null() {
        initialize(parent.cast(), get(parent).meta);
    }
    let about = known(class);
    let me = thread::me().number();
    if about.state.compare_exchange(0, 1, AcqRel, Acquire).is_ok() {
        about.begun_by.store(me, Relaxed);
        if let Some(does) = find(get(class).meta, sel!("initialize")) {
            // SAFETY: that is how it is called.
            let does: extern "C" fn(Id, Sel) = unsafe { core::mem::transmute(does) };
            does(class.cast(), sel!("initialize"));
        }
        about.state.store(2, Release);
        crate::lock::wake(&about.state, u32::MAX >> 1);
    } else if about.begun_by.load(Relaxed) != me {
        while about.state.load(Acquire) != 2 {
            crate::lock::wait(&about.state, 1, None);
        }
    }
}

// Names.

/// The one address of a name.
pub fn name(text: &[u8]) -> Sel {
    let mut runtime = RUNTIME.take();
    if let Some(&at) = runtime.names.get(text) {
        return at as Sel;
    }
    let mut own = text.to_owned();
    own.push(0);
    let at: &'static [u8] = own.leak();
    runtime.names.insert(text.to_owned(), at.as_ptr() as usize);
    at.as_ptr()
}
pub fn shown(name: Sel) -> String {
    if name.is_null() { "(null)".into() } else { String::from_utf8_lossy(raw::text(name)).into_owned() }
}
extern "C" fn sel_register(text: *const u8) -> Sel {
    name(raw::text(text))
}
extern "C" fn sel_name(name: Sel) -> *const u8 {
    name
}
extern "C" fn sel_equal(a: Sel, b: Sel) -> bool {
    a == b
}

// Classes.

/// What is known of a class; one the program brought is looked at first.
pub fn known(class: *mut Class) -> &'static Known {
    if get(class).known.is_null() || get(class).known == EMPTY.as_ptr().cast() {
        realize(class);
    }
    // SAFETY: `realize` and `make` leave them, and they stay.
    unsafe { &*get(class).known }
}
/// `_objc_empty_cache`: what a class of a program has in that place.
static EMPTY: [usize; 2] = [0; 2];

fn told_of(class: *mut Class) -> Told {
    get((get(class).data & !7) as *const Told)
}
fn realize(class: *mut Class) {
    let (told, parent) = (told_of(class), get(class).parent);
    let is_meta = told.flags & IS_META != 0;
    let mut size = told.size as usize;
    if !parent.is_null() {
        let before = known(parent).size.get();
        // Ours have more in them than a program's header says: what follows moves.
        if !is_meta && before > told.start as usize {
            let by = (before - told.start as usize).next_multiple_of(16);
            for (at, _) in variables(told.variables) {
                put(at.cast::<i32>(), get(at.cast::<i32>()) + by as i32);
            }
            size += by;
        }
    }
    let mut methods = BTreeMap::new();
    read_methods(told.methods, &mut methods);
    let mut properties = BTreeMap::new();
    read_properties(told.properties, &mut properties);
    let about = Known {
        name: told.name,
        is_meta,
        size: Cell::new(size),
        methods: Cell::new(Some(Box::leak(Box::new(methods)))),
        protocols: Cell::new(Some(protocols(told.protocols).leak())),
        variables: told.variables,
        properties: Cell::new(Some(Box::leak(Box::new(properties)))),
        state: AtomicU32::new(0),
        begun_by: AtomicU32::new(0),
        end: None,
        rooms: Cell::new(if parent.is_null() { 0 } else { known(parent).rooms.get() }),
        ours: Cell::new(false),
        swift: !is_meta && counted_by_swift(class),
    };
    put((&raw mut at_class(class).known).cast(), Box::into_raw(Box::new(about)).cast_const());
}
/// Swift's classes have more words after ours: the first says who counts who needs an object.
fn counted_by_swift(class: *mut Class) -> bool {
    get(class).data & 3 != 0 && get(class.wrapping_add(1).cast::<u32>()) & 2 != 0
}
fn at_class<'a>(class: *mut Class) -> &'a mut Class {
    // SAFETY: a class stays; its words are only changed here.
    unsafe { &mut *class }
}

/// The variables a class lists: where the place of each is said, and its name,
/// type and size.
fn variables(list: *const u32) -> impl Iterator<Item = (*mut u8, *const Variable)> {
    let (each, count) = if list.is_null() { (0, 0) } else { (get(list) as usize, get(list.wrapping_add(1)) as usize) };
    (0..count).map(move |n| {
        let at = list.wrapping_add(2).cast::<u8>().wrapping_add(n * each).cast::<Variable>();
        (get(at).place, at)
    }).filter(|(place, _)| !place.is_null())
}
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Variable {
    place: *mut u8,
    name: *const u8,
    types: *const u8,
    /// How it lies, as a power of two, and how large it is.
    lies: u32,
    size: u32,
}

/// Lists of methods in either form: whole, and as distances from where they are.
fn read_methods(list: *const u32, to: &mut BTreeMap<usize, &'static Method>) {
    if list.is_null() {
        return;
    }
    let (each, count) = (get(list), get(list.wrapping_add(1)) as usize);
    let first = list.wrapping_add(2);
    for n in 0..count {
        let method = if each & 0x8000_0000 != 0 {
            let near = |word: usize| {
                let at = first.wrapping_add(n * 3 + word);
                at.cast::<u8>().wrapping_offset(get(at.cast::<i32>()) as isize)
            };
            let named = if each & 0x4000_0000 != 0 { near(0) } else { get(near(0).cast::<*const u8>()) };
            Method { name: name(raw::text(named)), types: near(1), does: AtomicPtr::new(near(2).cast_mut().cast()), own: &[] }
        } else {
            let words: [usize; 3] = get(first.wrapping_add(n * 6).cast());
            Method { name: name(raw::text(words[0] as *const u8)), types: words[1] as *const u8, does: AtomicPtr::new(words[2] as *mut ()), own: &[] }
        };
        // The first of a name counts.
        to.entry(method.name as usize).or_insert_with(|| Box::leak(Box::new(method)));
    }
}
fn read_properties(list: *const u32, to: &mut BTreeMap<String, &'static Property>) {
    if list.is_null() {
        return;
    }
    let first = list.wrapping_add(2).cast::<Property>();
    for n in 0..get(list.wrapping_add(1)) as usize {
        // SAFETY: the list has so many, and they stay.
        let one = unsafe { &*first.wrapping_add(n) };
        to.entry(String::from_utf8_lossy(raw::text(one.name)).into_owned()).or_insert(one);
    }
}
fn protocols(list: *const usize) -> Vec<*const Protocol> {
    if list.is_null() { Vec::new() } else { (0..get(list)).map(|n| get(list.wrapping_add(1 + n)) as *const Protocol).collect() }
}
fn conforms(protocol: *const Protocol, to: &[u8]) -> bool {
    // SAFETY: the program's, which stay.
    let one = unsafe { &*protocol };
    raw::text(one.name) == to || protocols(one.protocols).into_iter().any(|p| conforms(p, to))
}
pub fn class_conforms(mut class: *mut Class, protocol: *const Protocol) -> bool {
    if protocol.is_null() {
        return false;
    }
    // SAFETY: as above.
    let name = raw::text(unsafe { &*protocol }.name);
    while !class.is_null() {
        if known(class).protocols.get().is_some_and(|all| all.iter().any(|p| conforms(*p, name))) {
            return true;
        }
        class = get(class).parent;
    }
    false
}

/// A class that is made while the program runs, and the class of it.
fn make(parent: *mut Class, name: &[u8], end: Option<fn(Id)>) -> *mut Class {
    let mut text = name.to_owned();
    text.push(0);
    let name = text.leak().as_ptr();
    let both: &'static mut [Class; 2] = Box::leak(Box::new([Class { meta: null_mut(), parent: null_mut(), known: null(), unused: 0, data: 0 }; 2]));
    let (class, meta): (*mut Class, *mut Class) = (&raw mut both[0], &raw mut both[1]);
    let rooms = if parent.is_null() { 0 } else { known(parent).rooms.get() };
    let about = |is_meta, size, end| {
        let known = Known {
            name, is_meta, size: Cell::new(size), methods: Cell::new(Some(Box::leak(Box::default()))), protocols: Cell::new(Some(&[])), variables: null(),
            properties: Cell::new(Some(Box::leak(Box::default()))), state: AtomicU32::new(0), begun_by: AtomicU32::new(0), end,
            rooms: Cell::new(if is_meta { 0 } else { rooms }), ours: Cell::new(false), swift: false,
        };
        Box::into_raw(Box::new(known)).cast_const()
    };
    let (size, of_parent) = if parent.is_null() { (8, null_mut()) } else { (known(parent).size.get(), get(parent).meta) };
    // At the root the class of a class is an object of that root's own class.
    let root = if parent.is_null() { meta } else { get(of_parent).meta };
    put(class, Class { meta, parent, known: about(false, size, end), unused: 0, data: 0 });
    put(meta, Class { meta: root, parent: if parent.is_null() { class } else { of_parent }, known: about(true, size_of::<Class>(), None), unused: 0, data: 0 });
    class
}
/// Put methods in, in the place of those that are there if `over`.
fn put_methods(class: *mut Class, new: BTreeMap<usize, &'static Method>, over: bool) {
    let about = known(class);
    let mut all = about.methods.get().cloned().unwrap_or_default();
    for (name, method) in new {
        if over || !all.contains_key(&name) {
            all.insert(name, method);
        }
    }
    // Who reads the old ones may go on with them.
    about.methods.set(Some(Box::leak(Box::new(all))));
}

fn own_methods(does: &'static [Does]) -> BTreeMap<usize, &'static Method> {
    does.iter().map(|one| {
        let method: &'static Method = Box::leak(Box::new(Method { name: name(one.0.as_bytes()), types: null(), does: AtomicPtr::new(one.1.cast_mut()), own: one.2 }));
        (method.name as usize, method)
    }).collect()
}
fn c_text(text: &str) -> *const u8 {
    let mut own = text.as_bytes().to_vec();
    own.push(0);
    own.leak().as_ptr()
}

static BEGUN: AtomicU32 = AtomicU32::new(0);
/// Our own classes, once somebody asks for one.
fn begin() {
    if BEGUN.compare_exchange(0, 1, AcqRel, Acquire).is_err() {
        return;
    }
    for own in crate::classes::all() {
        let parent = if own.parent.is_empty() { null_mut() } else { listed(own.parent.as_bytes()) };
        let class = make(parent, own.name.as_bytes(), own.keeps.map(|(_, end)| end));
        if let Some((place, _)) = own.keeps {
            let rooms = &known(class).rooms;
            rooms.set(rooms.get() + 1);
            place().store(BEFORE + rooms.get() * 8, Relaxed);
        }
        known(class).ours.set(true);
        put_methods(class, own_methods(own.does), true);
        put_methods(get(class).meta, own_methods(own.class_does), true);
        RUNTIME.take().classes.insert(own.name.as_bytes().to_vec(), class as usize);
    }
    for (name, does) in crate::classes::added() {
        // With a plus before the name it is what the class itself can do.
        let class = listed(name.trim_start_matches('+').as_bytes());
        put_methods(if name.starts_with('+') { get(class).meta } else { class }, own_methods(does), true);
    }
}
fn listed(name: &[u8]) -> *mut Class {
    RUNTIME.take().classes.get(name).map_or(null_mut(), |&at| at as *mut Class)
}
/// A class by its name; null if there is none.
pub fn class(name: &str) -> *mut Class {
    begin();
    listed(name.as_bytes())
}
pub fn class_name(class: *mut Class) -> String {
    if class.is_null() { "nil".into() } else { String::from_utf8_lossy(raw::text(known(class).name)).into_owned() }
}
pub fn is_class(object: Id) -> bool {
    !object.is_null() && known(get(object.cast())).is_meta
}

/// Where the lists of a program's classes are, each with its size.
#[derive(Clone, Copy, Default)]
pub struct Lists {
    pub classes: (usize, usize),
    pub categories: (usize, usize),
    pub names: (usize, usize),
    pub protocols: (usize, usize),
}
/// A category as the compiler lays it out.
#[repr(C)]
#[derive(Clone, Copy)]
struct Category {
    name: *const u8,
    class: *mut Class,
    methods: *const u32,
    class_methods: *const u32,
    protocols: *const usize,
    properties: *const u32,
}

/// Take in the classes of a program, before any of it runs.
pub fn take_in(lists: Lists) {
    let each = |(at, size): (usize, usize)| (0..size / 8).map(move |n| (at as *mut usize).wrapping_add(n));
    if [lists.classes, lists.categories, lists.names, lists.protocols].iter().all(|list| list.1 == 0) {
        return;
    }
    begin();
    for at in each(lists.names) {
        put(at, name(raw::text(get(at) as *const u8)) as usize);
    }
    for at in each(lists.protocols) {
        let protocol = get(at) as *const Protocol;
        // SAFETY: the program's list has it.
        let name = raw::text(unsafe { &*protocol }.name).to_vec();
        put(protocol.cast_mut().cast(), class("Protocol"));
        RUNTIME.take().protocols.entry(name).or_insert(protocol as usize);
    }
    let classes: Vec<*mut Class> = each(lists.classes).map(|at| get(at) as *mut Class).collect();
    for &class in &classes {
        let name = raw::text(told_of(class).name).to_vec();
        RUNTIME.take().classes.entry(name).or_insert(class as usize);
    }
    for &class in &classes {
        known(class);
        known(get(class).meta);
    }
    let mut told: Vec<(*mut Class, Imp)> = Vec::new();
    let load = sel!("load");
    let mut seen: Vec<*mut Class> = Vec::new();
    for &class in &classes {
        // Parents first, each once.
        let mut line = Vec::new();
        let mut at = class;
        while !at.is_null() && classes.contains(&at) && !seen.contains(&at) {
            line.push(at);
            at = get(at).parent;
        }
        for &one in line.iter().rev() {
            seen.push(one);
            if let Some(method) = known(get(one).meta).methods.get().and_then(|all| all.get(&(load as usize))) {
                told.push((one, method.does.load(Relaxed)));
            }
        }
    }
    for at in each(lists.categories) {
        let category = get(get(at) as *const Category);
        if category.class.is_null() {
            continue;
        }
        for (class, list) in [(category.class, category.methods), (get(category.class).meta, category.class_methods)] {
            let mut methods = BTreeMap::new();
            read_methods(list, &mut methods);
            if class != category.class && let Some(method) = methods.remove(&(load as usize)) {
                told.push((category.class, method.does.load(Relaxed)));
            }
            put_methods(class, methods, true);
        }
        let about = known(category.class);
        let mut all = about.protocols.get().unwrap_or(&[]).to_vec();
        all.extend(protocols(category.protocols));
        about.protocols.set(Some(all.leak()));
        let mut properties = about.properties.get().cloned().unwrap_or_default();
        read_properties(category.properties, &mut properties);
        about.properties.set(Some(Box::leak(Box::new(properties))));
    }
    forget_found();
    for (class, does) in told {
        // SAFETY: that is how `load` is called.
        let does: extern "C" fn(Id, Sel) = unsafe { core::mem::transmute(does) };
        does(class.cast(), load);
    }
}

// Objects.

fn before<'a>(object: Id) -> &'a Before {
    // SAFETY: `create` put it there, and only what it made comes here.
    unsafe { &*object.wrapping_sub(BEFORE).cast() }
}
/// An object of a class with all its variables zero.
pub fn create(class: *mut Class, more: usize) -> Id {
    if class.is_null() {
        return null_mut();
    }
    let (size, rooms) = (known(class).size.get() + more, known(class).rooms.get());
    let at = memory::calloc(1, room(rooms) + size);
    if at.is_null() {
        return at;
    }
    let object = at.wrapping_add(room(rooms));
    put(object.wrapping_sub(BEFORE).cast(), Before { count: AtomicUsize::new(1), marks: AtomicUsize::new(rooms << ROOMS) });
    put(object.cast(), class);
    object
}
pub fn new(name: &str) -> Id {
    send!(send!(class(name).cast(), "alloc"), "init")
}
pub fn class_of(object: Id) -> *mut Class {
    if object.is_null() { null_mut() } else { get(object.cast()) }
}
pub fn is_kind(object: Id, wanted: *mut Class) -> bool {
    is_below(class_of(object), wanted)
}
/// Whether a class is this one, or one made from it.
pub fn is_below(mut class: *mut Class, wanted: *mut Class) -> bool {
    while !class.is_null() {
        if class == wanted {
            return true;
        }
        class = get(class).parent;
    }
    false
}
/// Whether an object of the program's answers `name` in its own way, and not as `ours` does.
pub fn answers_itself(object: Id, name: Sel, ours: *const ()) -> bool {
    let class = class_of(object);
    !class.is_null() && !known(class).ours.get() && method_of(class, name).is_some_and(|method| !core::ptr::eq(method.does.load(Relaxed), ours))
}
pub fn responds(object: Id, name: Sel) -> bool {
    !object.is_null() && method_of(class_of(object), name).is_some()
}

/// One more needs it.
pub fn retain(object: Id) -> Id {
    if object.is_null() { object } else { send!(object, "retain") }
}
pub fn release(object: Id) {
    if !object.is_null() {
        send!(object, "release"; ());
    }
}
pub fn autorelease(object: Id) -> Id {
    if object.is_null() { object } else { send!(object, "autorelease") }
}
/// What `NSObject` does for these.
pub extern "C" fn plain_retain(object: Id, _: Sel) -> Id {
    if !is_class(object) {
        before(object).count.fetch_add(1, Relaxed);
    }
    object
}
pub extern "C" fn plain_release(object: Id, _: Sel) {
    if !is_class(object) && before(object).count.fetch_sub(1, AcqRel) == 1 {
        before(object).marks.fetch_or(ENDING, Relaxed);
        send!(object, "dealloc"; ());
    }
}
pub extern "C" fn plain_count(object: Id, _: Sel) -> usize {
    if is_class(object) { usize::MAX } else { before(object).count.load(Relaxed) }
}
pub extern "C" fn plain_autorelease(object: Id, _: Sel) -> Id {
    if !is_class(object) {
        thread::me().pool.borrow_mut().push(object);
    }
    object
}
/// `[NSObject dealloc]`
pub extern "C" fn plain_dealloc(object: Id, _: Sel) {
    let class = class_of(object);
    destruct(object);
    if !stays() {
        return memory::free(object.wrapping_sub(room(before(object).marks.load(Relaxed) >> ROOMS)));
    }
    let name = format!("{GONE}{}", class_name(class));
    let gone = ABSENT.take().get(&name).copied();
    let gone = gone.unwrap_or_else(|| {
        let new = make(null_mut(), name.as_bytes(), None) as usize;
        ABSENT.take().insert(name, new);
        new
    });
    put(object.cast(), gone);
}
/// `NSZombieEnabled`: who looks for an error in a program has what is let go of stay, so
/// that a message to it says what it was.
fn stays() -> bool {
    static ASKED: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
    match ASKED.load(Relaxed) {
        0 => {
            let is = matches!(crate::process::variable(b"NSZombieEnabled").map(|it| it.first()), Some(Some(b'Y' | b'y' | b'1')));
            ASKED.store(1 + u8::from(is), Relaxed);
            is
        }
        known => known == 2,
    }
}
const GONE: &str = "_NSZombie_";
extern "C" fn destruct(object: Id) -> Id {
    let mut class = class_of(object);
    while !class.is_null() {
        let about = known(class);
        // What the program's own variables need, each class for itself.
        if let Some(method) = about.methods.get().and_then(|all| all.get(&(sel!(".cxx_destruct") as usize))) {
            // SAFETY: that is how it is called.
            let does: extern "C" fn(Id, Sel) = unsafe { core::mem::transmute(method.does.load(Relaxed)) };
            does(object, sel!(".cxx_destruct"));
        }
        if let Some(end) = about.end {
            end(object);
        }
        class = get(class).parent;
    }
    if known(class_of(object)).swift || before(object).marks.load(Relaxed) & NOTED != 0 {
        remove_bound(object);
        let holders = RUNTIME.take().weak.remove(&(object as usize)).unwrap_or_default();
        for at in holders {
            put(at as *mut usize, 0);
        }
    }
    object
}
extern "C" fn dispose(object: Id) -> Id {
    if !object.is_null() {
        plain_dealloc(object, null());
    }
    null_mut()
}

// Pools: what is needed until later.

/// How many wait: what is behind goes with the pool that begins here.
pub extern "C" fn push_pool() -> usize {
    // 0 is no pool.
    thread::me().pool.borrow().len() + 1
}
pub extern "C" fn pop_pool(from: usize) {
    let pool = &thread::me().pool;
    while let Some(object) = { let mut all = pool.borrow_mut(); if all.len() >= from.max(1) { all.pop() } else { None } } {
        release(object);
    }
}
/// Do something with a pool of its own.
pub fn pooled<T>(what: impl FnOnce() -> T) -> T {
    let pool = push_pool();
    let done = what();
    pop_pool(pool);
    done
}

// What a compiler calls by itself.

extern "C" fn retain_autorelease(object: Id) -> Id {
    autorelease(retain(object))
}
extern "C" fn release_c(object: Id) {
    release(object);
}
extern "C" fn retain_c(object: Id) -> Id {
    retain(object)
}
extern "C" fn autorelease_c(object: Id) -> Id {
    autorelease(object)
}
pub extern "C" fn store_strong(at: *mut Id, new: Id) {
    let old = get(at);
    if old != new {
        retain(new);
        put(at, new);
        release(old);
    }
}
extern "C" fn retain_block(block: Id) -> Id {
    crate::block::copy(block)
}
extern "C" fn alloc(class: Id) -> Id {
    if class.is_null() { class } else { send!(class, "alloc") }
}
extern "C" fn alloc_in(class: Id) -> Id {
    if class.is_null() { class } else { send!(class, "allocWithZone:", null_mut::<u8>()) }
}
extern "C" fn alloc_init(class: Id) -> Id {
    send!(alloc(class), "init")
}
extern "C" fn opt_new(class: Id) -> Id {
    send!(class, "new")
}
extern "C" fn opt_self(object: Id) -> Id {
    object
}
extern "C" fn opt_class(object: Id) -> Id {
    if object.is_null() { object } else { send!(object, "class") }
}
extern "C" fn opt_is_kind(object: Id, class: Id) -> bool {
    !object.is_null() && send!(object, "isKindOfClass:", class; bool)
}
extern "C" fn opt_responds(object: Id, name: Sel) -> bool {
    !object.is_null() && send!(object, "respondsToSelector:", name; bool)
}
extern "C" fn enumeration_mutated(object: Id) {
    crate::found::raise("NSGenericException", &format!("*** Collection <{}: {object:p}> was mutated while being enumerated.", class_name(class_of(object))));
}

/// Properties: how it is held is said by which of these is called, or in words.
extern "C" fn get_property(object: Id, _: Sel, place: isize, atomic: bool) -> Id {
    if object.is_null() {
        return object;
    }
    if place == 0 {
        return class_of(object).cast();
    }
    let at = object.wrapping_offset(place).cast::<Id>();
    if !atomic {
        return get(at);
    }
    let value = {
        let _one = PROPERTIES.take();
        retain(get(at))
    };
    autorelease(value)
}
static PROPERTIES: Shared<()> = Shared::new(());
fn change_property(object: Id, place: isize, new: Id, atomic: bool, copies: bool, mutable: bool) {
    let at = object.wrapping_offset(place).cast::<Id>();
    let new = if new.is_null() || !copies && get(at) == new { new } else if mutable { send!(new, "mutableCopyWithZone:", null_mut::<u8>()) } else if copies { send!(new, "copyWithZone:", null_mut::<u8>()) } else { retain(new) };
    if !copies && get(at) == new {
        return;
    }
    let old = if atomic {
        let _one = PROPERTIES.take();
        let old = get(at);
        put(at, new);
        old
    } else {
        let old = get(at);
        put(at, new);
        old
    };
    release(old);
}
extern "C" fn set_property(object: Id, _: Sel, place: isize, new: Id, atomic: bool, copies: i8) {
    change_property(object, place, new, atomic, copies != 0, copies == 2);
}
extern "C" fn set_atomic(object: Id, _: Sel, new: Id, place: isize) {
    change_property(object, place, new, true, false, false);
}
extern "C" fn set_nonatomic(object: Id, _: Sel, new: Id, place: isize) {
    change_property(object, place, new, false, false, false);
}
extern "C" fn set_atomic_copy(object: Id, _: Sel, new: Id, place: isize) {
    change_property(object, place, new, true, true, false);
}
extern "C" fn set_nonatomic_copy(object: Id, _: Sel, new: Id, place: isize) {
    change_property(object, place, new, false, true, false);
}
extern "C" fn copy_struct(to: *mut u8, from: *const u8, size: isize, _: bool, _: bool) {
    let _one = PROPERTIES.take();
    raw::room(to, size as usize).copy_from_slice(raw::bytes(from, size as usize));
}

// Held weakly: gone when the object is.

fn can_be_noted(object: Id) -> bool {
    // Those that are always there have nothing in front of them.
    !object.is_null() && !is_class(object) && send!(object, "retainCount"; usize) < usize::MAX / 2
}
extern "C" fn store_weak(at: *mut Id, new: Id) -> Id {
    let old = get(at);
    let noted = can_be_noted(new);
    // Swift says it itself, and all that were bound to one of its objects are looked for at its end.
    let is_swift = noted && known(class_of(new)).swift;
    let ends = noted && if is_swift { !send!(new, "allowsWeakReference"; bool) } else { before(new).marks.load(Relaxed) & ENDING != 0 };
    let new = if ends { null_mut() } else { new };
    let mut runtime = RUNTIME.take();
    if !old.is_null() && let Some(all) = runtime.weak.get_mut(&(old as usize)) {
        all.retain(|&one| one != at as usize);
    }
    if noted && !new.is_null() {
        if !is_swift {
            before(new).marks.fetch_or(NOTED, Relaxed);
        }
        runtime.weak.entry(new as usize).or_default().push(at as usize);
    }
    put(at, new);
    new
}
extern "C" fn init_weak(at: *mut Id, new: Id) -> Id {
    put(at, null_mut());
    store_weak(at, new)
}
extern "C" fn load_weak_retained(at: *mut Id) -> Id {
    // While it is looked at nobody can end it.
    let runtime = RUNTIME.take();
    let object = get(at);
    if object.is_null() || !runtime.weak.contains_key(&(object as usize)) {
        drop(runtime);
        return retain(object);
    }
    if known(class_of(object)).swift {
        return if send!(object, "retainWeakReference"; bool) { object } else { null_mut() };
    }
    let count = &before(object).count;
    let more = count.try_update(AcqRel, Acquire, |n| (n != 0).then_some(n + 1));
    if more.is_ok() { object } else { null_mut() }
}
extern "C" fn load_weak(at: *mut Id) -> Id {
    autorelease(load_weak_retained(at))
}
extern "C" fn destroy_weak(at: *mut Id) {
    store_weak(at, null_mut());
}
extern "C" fn copy_weak(to: *mut Id, from: *mut Id) {
    let object = load_weak_retained(from);
    init_weak(to, object);
    release(object);
}
extern "C" fn move_weak(to: *mut Id, from: *mut Id) {
    copy_weak(to, from);
    destroy_weak(from);
}

/// A place that holds an object weakly, until `weak_end`.
pub fn weak_new(object: Id) -> *mut Id {
    let place = alloc::boxed::Box::into_raw(alloc::boxed::Box::new(null_mut()));
    init_weak(place, object);
    place
}
/// None if it is gone.
pub fn weak_get(place: *mut Id) -> Id {
    load_weak(place)
}
pub fn weak_end(place: *mut Id) {
    destroy_weak(place);
    // SAFETY: `weak_new` made it.
    drop(unsafe { alloc::boxed::Box::from_raw(place) });
}

// Bound to an object from outside.

fn hold_bound(value: Id, how: usize) -> Id {
    match how & 0xff {
        1 => retain(value),
        3 if !value.is_null() => send!(value, "copy"),
        _ => value,
    }
}
pub extern "C" fn set_bound(object: Id, key: usize, value: Id, how: usize) {
    if object.is_null() {
        return;
    }
    let value = hold_bound(value, how);
    if can_be_noted(object) && !known(class_of(object)).swift {
        before(object).marks.fetch_or(NOTED, Relaxed);
    }
    let old = {
        let mut runtime = RUNTIME.take();
        let all = runtime.bound.entry(object as usize).or_default();
        let old = all.iter().position(|one| one.0 == key).map(|at| all.swap_remove(at));
        if !value.is_null() {
            all.push((key, value as usize, how));
        }
        old
    };
    if let Some((_, value, how)) = old && how & 0xff != 0 {
        release(value as Id);
    }
}
pub extern "C" fn get_bound(object: Id, key: usize) -> Id {
    RUNTIME.take().bound.get(&(object as usize)).and_then(|all| all.iter().find(|one| one.0 == key)).map_or(null_mut(), |one| one.1 as Id)
}
extern "C" fn remove_bound(object: Id) {
    let all = RUNTIME.take().bound.remove(&(object as usize)).unwrap_or_default();
    for (_, value, how) in all {
        if how & 0xff != 0 {
            release(value as Id);
        }
    }
}

// `@synchronized`

extern "C" fn sync_enter(object: Id) -> i32 {
    if !object.is_null() {
        let lock = {
            let mut runtime = RUNTIME.take();
            let one = runtime.locks.entry(object as usize).or_insert_with(|| (Box::leak(Box::new(Again::new())), 0));
            one.1 += 1;
            one.0
        };
        lock.shut();
    }
    0
}
extern "C" fn sync_exit(object: Id) -> i32 {
    let mut runtime = RUNTIME.take();
    let Some(one) = runtime.locks.get_mut(&(object as usize)) else { return if object.is_null() { 0 } else { -1 } };
    one.0.open();
    one.1 -= 1;
    if one.1 == 0 {
        let lock = one.0;
        runtime.locks.remove(&(object as usize));
        // SAFETY: `sync_enter` made it, and it was the last who knew it.
        drop(unsafe { Box::from_raw((&raw const *lock).cast_mut()) });
    }
    0
}

// Throwing.

/// What a function that takes objects of a class is known by.
#[repr(C)]
pub struct Taken {
    table: *const usize,
    name: *const u8,
    class: *mut Class,
}
// SAFETY: nothing changes one once it is made.
unsafe impl Sync for Taken {}
/// `objc_ehtype_vtable`: only where it is counts.
static TAKEN_TABLE: [usize; 4] = [0; 4];
const fn taken_table() -> *const usize {
    &raw const TAKEN_TABLE[2]
}
static TAKEN_ID: Taken = Taken { table: taken_table(), name: c"id".as_ptr().cast(), class: null_mut() };

/// Whether a type is one of these at all.
pub fn is_taken(kind: *const cxx::Type) -> bool {
    get(kind.cast::<*const usize>()) == taken_table()
}
/// Whether who asks for `wanted` takes the object thrown.
pub fn takes(wanted: *const cxx::Type, object: Id) -> bool {
    // SAFETY: `is_taken` said what it is.
    let wanted = unsafe { &*wanted.cast::<Taken>() };
    wanted.class.is_null() || is_kind(object, wanted.class)
}
extern "C" fn end_thrown(thing: *mut u8) {
    release(get(thing.cast()));
}
extern "C" fn throw_from(object: Id, caller: *const crate::unwind::Caller) -> ! {
    let thing = cxx::allocate(8);
    put(thing.cast(), retain(object));
    cxx::throw_from(thing, (&raw const TAKEN_ID).cast(), Some(end_thrown), caller)
}
crate::unwind::from_caller! {
    throw_object rsi throw_from;
    rethrow_object rdi cxx::rethrow_from;
}
/// Throw it from here, through whatever of ours is on the way.
pub fn throw(object: Id) -> ! {
    // SAFETY: that is how it is called.
    let throw: extern "C" fn(Id) -> ! = unsafe { core::mem::transmute(throw_object as *const ()) };
    throw(object)
}
extern "C" fn begin_catch(way: *mut crate::unwind::Thrown) -> Id {
    get(cxx::begin_catch(way).cast())
}
static UNCAUGHT: AtomicUsize = AtomicUsize::new(0);
pub extern "C" fn set_uncaught(what: usize) -> usize {
    UNCAUGHT.swap(what, AcqRel)
}
extern "C" fn get_uncaught() -> usize {
    UNCAUGHT.load(Acquire)
}
/// Nobody takes the object that was thrown.
pub fn nobody_takes(object: Id) {
    let what = UNCAUGHT.swap(0, AcqRel);
    if what != 0 {
        // SAFETY: the program gave it for this.
        let what: extern "C" fn(Id) = unsafe { core::mem::transmute(what) };
        what(object);
    }
    say(&format!("nobody took what the program threw: {}", crate::found::described(object)));
    crate::unwind::who_threw().into_iter().for_each(crate::signal::say_from);
}

// What a program asks the runtime.

extern "C" fn get_class(name: *const u8) -> *mut Class {
    begin();
    if name.is_null() { null_mut() } else { listed(raw::text(name)) }
}
extern "C" fn get_protocol(name: *const u8) -> *const Protocol {
    RUNTIME.take().protocols.get(raw::text(name)).map_or(null(), |&at| at as *const Protocol)
}
extern "C" fn protocol_name(protocol: *const Protocol) -> *const u8 {
    // SAFETY: the program has it.
    unsafe { &*protocol }.name
}
extern "C" fn object_class(object: Id) -> *mut Class {
    class_of(object)
}
extern "C" fn object_set_class(object: Id, class: *mut Class) -> *mut Class {
    let old = class_of(object);
    if !object.is_null() {
        put(object.cast(), class);
    }
    old
}
extern "C" fn object_class_name(object: Id) -> *const u8 {
    if object.is_null() { c"nil".as_ptr().cast() } else { known(class_of(object)).name }
}
extern "C" fn name_of_class(class: *mut Class) -> *const u8 {
    if class.is_null() { c"nil".as_ptr().cast() } else { known(class).name }
}
extern "C" fn class_parent(class: *mut Class) -> *mut Class {
    if class.is_null() { class } else { get(class).parent }
}
extern "C" fn class_is_meta(class: *mut Class) -> bool {
    !class.is_null() && known(class).is_meta
}
extern "C" fn class_size(class: *mut Class) -> usize {
    if class.is_null() { 0 } else { known(class).size.get() }
}
extern "C" fn class_responds(class: *mut Class, name: Sel) -> bool {
    !class.is_null() && method_of(class, name).is_some()
}
extern "C" fn class_create(class: *mut Class, more: usize) -> Id {
    create(class, more)
}
extern "C" fn class_method(class: *mut Class, name: Sel) -> *const Method {
    if class.is_null() { return null() }
    method_of(class, name).map_or(null(), |method| method)
}
extern "C" fn class_class_method(class: *mut Class, name: Sel) -> *const Method {
    if class.is_null() { null() } else { class_method(get(class).meta, name) }
}
extern "C" fn class_does(class: *mut Class, name: Sel) -> Imp {
    if class.is_null() { null() } else { find(class, name).unwrap_or(unknown as *const ()) }
}
extern "C" fn class_conforms_c(class: *mut Class, protocol: *const Protocol) -> bool {
    class_conforms(class, protocol)
}
fn new_method(name: Sel, does: Imp, types: *const u8) -> BTreeMap<usize, &'static Method> {
    let types = if types.is_null() { types } else { c_text(&String::from_utf8_lossy(raw::text(types))) };
    let one: &'static Method = Box::leak(Box::new(Method { name, types, does: AtomicPtr::new(does.cast_mut()), own: &[] }));
    [(name as usize, one)].into()
}
extern "C" fn add_method(class: *mut Class, name: Sel, does: Imp, types: *const u8) -> bool {
    if class.is_null() || known(class).methods.get().is_some_and(|all| all.contains_key(&(name as usize))) {
        return false;
    }
    put_methods(class, new_method(name, does, types), false);
    forget_found();
    true
}
extern "C" fn replace_method(class: *mut Class, name: Sel, does: Imp, types: *const u8) -> Imp {
    let had = known(class).methods.get().and_then(|all| all.get(&(name as usize)));
    let old = match had {
        Some(method) => method.does.swap(does.cast_mut(), AcqRel).cast_const(),
        None => {
            put_methods(class, new_method(name, does, types), true);
            null()
        }
    };
    forget_found();
    old
}
extern "C" fn method_does(method: &Method) -> Imp {
    method.does.load(Relaxed)
}
extern "C" fn method_name(method: &Method) -> Sel {
    method.name
}
extern "C" fn method_types(method: &Method) -> *const u8 {
    if method.own.is_empty() {
        return method.types;
    }
    // Written out when somebody asks, once for each way of writing.
    static KNOWN: Shared<BTreeMap<String, usize>> = Shared::new(BTreeMap::new());
    let whole = method.own.concat();
    let mut known = KNOWN.take();
    if let Some(&at) = known.get(&whole) {
        return at as *const u8;
    }
    let at = c_text(&whole);
    known.insert(whole, at as usize);
    at
}
extern "C" fn method_set(method: &Method, does: Imp) -> Imp {
    let old = method.does.swap(does.cast_mut(), AcqRel);
    forget_found();
    old
}
extern "C" fn method_exchange(a: &Method, b: &Method) {
    let does = a.does.load(Relaxed);
    a.does.store(b.does.swap(does, AcqRel), Release);
    forget_found();
}
/// A list the program frees, with a zero at its end.
fn given_list(all: &[usize], count: *mut u32) -> *mut usize {
    maybe(count, all.len() as u32);
    if all.is_empty() {
        return null_mut();
    }
    let at = memory::malloc((all.len() + 1) * 8).cast::<usize>();
    if !at.is_null() {
        for (n, &one) in all.iter().chain(&[0]).enumerate() {
            put(at.wrapping_add(n), one);
        }
    }
    at
}
/// The names of the classes that a file of the program has.
extern "C" fn copy_class_names(path: *const u8, count: *mut u32) -> *mut usize {
    let path = raw::text(path);
    let all: Vec<usize> = RUNTIME.take().classes.values().copied()
        .filter(|&class| crate::parts::at(class).is_some_and(|part| part.path.strip_suffix(&[0]).unwrap_or(&part.path) == path)).map(|class| known(class as *mut Class).name as usize).collect();
    given_list(&all, count)
}
extern "C" fn copy_methods(class: *mut Class, count: *mut u32) -> *mut usize {
    let all: Vec<usize> = known(class).methods.get().into_iter().flatten().map(|(_, method)| &raw const **method as usize).collect();
    given_list(&all, count)
}
extern "C" fn copy_variables(class: *mut Class, count: *mut u32) -> *mut usize {
    let all: Vec<usize> = variables(known(class).variables).map(|(_, at)| at as usize).collect();
    given_list(&all, count)
}
extern "C" fn copy_properties(class: *mut Class, count: *mut u32) -> *mut usize {
    let all: Vec<usize> = known(class).properties.get().into_iter().flatten().map(|(_, one)| &raw const **one as usize).collect();
    given_list(&all, count)
}
extern "C" fn copy_protocols(class: *mut Class, count: *mut u32) -> *mut usize {
    let all: Vec<usize> = known(class).protocols.get().unwrap_or(&[]).iter().map(|one| *one as usize).collect();
    given_list(&all, count)
}
/// A variable of a class or of those before it.
pub fn variable(mut class: *mut Class, name: &[u8]) -> Option<Variable> {
    while !class.is_null() {
        if let Some((_, at)) = variables(known(class).variables).find(|(_, at)| raw::text(get(*at).name) == name) {
            return Some(get(at));
        }
        class = get(class).parent;
    }
    None
}
impl Method {
    fn kind(&self, skip: usize) -> u8 {
        if let Some(one) = self.own.get(skip) {
            return one.as_bytes()[0];
        }
        // One letter each, between them where it lies; not for what is made of parts.
        let mut kinds = if self.types.is_null() { &[][..] } else { raw::text(self.types) }.iter().filter(|b| !b.is_ascii_digit() && !b"rnNoORV".contains(b));
        kinds.nth(skip).copied().unwrap_or(0)
    }
    /// What it gives back, and what the word behind the name is.
    pub fn gives(&self) -> u8 {
        self.kind(0)
    }
    pub fn takes(&self) -> u8 {
        self.kind(3)
    }
    /// The same in full, for what is made of parts.
    pub fn said(&self) -> String {
        self.own.first().map_or_else(|| String::from_utf8_lossy(raw::text(self.types)).trim_start_matches(|c| "rnNoORV".contains(c)).into(), |own| (*own).into())
    }
    pub fn said_taken(&self) -> String {
        self.own.get(3).map_or_else(|| {
            let all = String::from_utf8_lossy(raw::text(self.types));
            all.split_once(':').and_then(|(_, rest)| rest.find('{').map(|at| rest[at..].into())).unwrap_or_default()
        }, |own| (*own).into())
    }
    /// All of it as the runtime writes it, or null.
    pub fn written(&self) -> *const u8 {
        method_types(self)
    }
    pub fn what(&self) -> Imp {
        self.does.load(Relaxed)
    }
}
impl Variable {
    pub fn place(&self) -> usize {
        get(self.place.cast::<i32>()) as usize
    }
    pub fn types(&self) -> &'static [u8] {
        raw::text(self.types)
    }
}
extern "C" fn class_variable(mut class: *mut Class, name: *const u8) -> *const Variable {
    while !class.is_null() {
        if let Some((_, at)) = variables(known(class).variables).find(|(_, at)| raw::text(get(*at).name) == raw::text(name)) {
            return at;
        }
        class = get(class).parent;
    }
    null()
}
extern "C" fn variable_name(at: *const Variable) -> *const u8 {
    get(at).name
}
extern "C" fn variable_types(at: *const Variable) -> *const u8 {
    get(at).types
}
extern "C" fn variable_place(at: *const Variable) -> isize {
    get(at).place() as isize
}
extern "C" fn object_variable(object: Id, at: *const Variable) -> Id {
    if object.is_null() || at.is_null() { null_mut() } else { get(object.wrapping_add(get(at).place()).cast()) }
}
extern "C" fn object_set_variable(object: Id, at: *const Variable, value: Id) {
    if !object.is_null() && !at.is_null() {
        put(object.wrapping_add(get(at).place()).cast(), value);
    }
}
extern "C" fn class_property(mut class: *mut Class, name: *const u8) -> *const Property {
    let name = String::from_utf8_lossy(raw::text(name));
    while !class.is_null() {
        if let Some(one) = known(class).properties.get().and_then(|all| all.get(&*name)) {
            return *one;
        }
        class = get(class).parent;
    }
    null()
}
extern "C" fn property_name(one: &Property) -> *const u8 {
    one.name
}
extern "C" fn property_attributes(one: &Property) -> *const u8 {
    one.attributes
}
/// One attribute of a property: a letter or a name, and what it is.
#[repr(C)]
#[derive(Clone, Copy)]
struct Attribute {
    name: *const u8,
    value: *const u8,
}
/// `T@"NSString",&,N,V_name` piece by piece, in one part of memory that the
/// program frees.
extern "C" fn property_attributes_list(one: &Property, count: *mut u32) -> *mut Attribute {
    let text = raw::text(one.attributes);
    let (mut pieces, mut from, mut quoted) = (Vec::new(), 0, false);
    for (at, &byte) in text.iter().chain(b",").enumerate() {
        if byte == b'"' {
            quoted = !quoted;
        } else if byte == b',' && !quoted {
            let piece = &text[from..at];
            from = at + 1;
            if let Some((&first, rest)) = piece.split_first() {
                // A longer name stands between quotes.
                let (name, value) = if first == b'"' { rest.split_at(rest.iter().position(|&b| b == b'"').unwrap_or(rest.len())) } else { (&piece[..1], rest) };
                pieces.push((name, value.strip_prefix(b"\"").unwrap_or(value)));
            }
        }
    }
    maybe(count, pieces.len() as u32);
    if pieces.is_empty() {
        return null_mut();
    }
    let head = (pieces.len() + 1) * size_of::<Attribute>();
    let whole = head + pieces.iter().map(|(name, value)| name.len() + value.len() + 2).sum::<usize>();
    let start = memory::malloc(whole);
    if start.is_null() {
        return null_mut();
    }
    raw::room(start, whole).fill(0);
    let mut at = start.wrapping_add(head);
    let mut write = |text: &[u8]| {
        raw::room(at, text.len()).copy_from_slice(text);
        let here = at.cast_const();
        at = at.wrapping_add(text.len() + 1);
        here
    };
    for (n, (name, value)) in pieces.into_iter().enumerate() {
        let one = Attribute { name: write(name), value: write(value) };
        put(start.cast::<Attribute>().wrapping_add(n), one);
    }
    start.cast()
}
extern "C" fn add_property(class: *mut Class, name: *const u8, all: *const Attribute, count: u32) -> bool {
    let name = String::from_utf8_lossy(raw::text(name)).into_owned();
    if class.is_null() || known(class).properties.get().is_some_and(|all| all.contains_key(&name)) {
        return false;
    }
    let mut said = String::new();
    for n in 0..count as usize {
        let one = get(all.wrapping_add(n));
        if one.name.is_null() {
            continue;
        }
        let of = String::from_utf8_lossy(raw::text(one.name));
        let value = if one.value.is_null() { String::new() } else { String::from_utf8_lossy(raw::text(one.value)).into_owned() };
        if !said.is_empty() {
            said.push(',');
        }
        said += &if of.len() > 1 { format!("\"{of}\"{value}") } else { format!("{of}{value}") };
    }
    let new: &'static Property = Box::leak(Box::new(Property { name: c_text(&name), attributes: c_text(&said) }));
    let mut all = known(class).properties.get().cloned().unwrap_or_default();
    all.insert(name, new);
    known(class).properties.set(Some(Box::leak(Box::new(all))));
    true
}
extern "C" fn add_protocol(class: *mut Class, protocol: *const Protocol) -> bool {
    if class.is_null() || protocol.is_null() || class_conforms(class, protocol) {
        return false;
    }
    let mut all = known(class).protocols.get().unwrap_or(&[]).to_vec();
    all.push(protocol);
    known(class).protocols.set(Some(all.leak()));
    true
}
/// What a protocol asks for under a name: the name and how it is written, or
/// nothing.
#[repr(C)]
struct Asked(Sel, *const u8);
extern "C" fn protocol_method(protocol: *const Protocol, name: Sel, required: bool, of_objects: bool) -> Asked {
    if protocol.is_null() || name.is_null() {
        return Asked(null(), null());
    }
    // SAFETY: the program's, which stay.
    let one = unsafe { &*protocol };
    let mut all = BTreeMap::new();
    read_methods(match (required, of_objects) {
        (true, true) => one.methods,
        (true, false) => one.class_methods,
        (false, true) => one.optional,
        (false, false) => one.optional_class,
    }, &mut all);
    if let Some(method) = all.get(&(name as usize)) {
        return Asked(name, method.types);
    }
    protocols(one.protocols).into_iter().map(|before| protocol_method(before, name, required, of_objects)).find(|found| !found.0.is_null()).unwrap_or(Asked(null(), null()))
}
extern "C" fn get_meta(name: *const u8) -> *mut Class {
    let class = listed(raw::text(name));
    if class.is_null() { class } else { get(class).meta }
}
/// What is behind the variables of an object that was made with more room.
extern "C" fn behind_variables(object: Id) -> Id {
    if object.is_null() { object } else { object.wrapping_add(known(class_of(object)).size.get().next_multiple_of(8)) }
}
/// How the collector was to look at the variables: there is none any more.
extern "C" fn variables_drawn(_: *mut Class) -> *const u8 {
    null()
}
extern "C" fn allocate_pair(parent: *mut Class, name: *const u8, _: usize) -> *mut Class {
    begin();
    if listed(raw::text(name)).is_null() { make(parent, raw::text(name), None) } else { null_mut() }
}
/// A class that a program made by itself, as Swift does for each kind of a general one.
extern "C" fn read_pair(class: *mut Class, _: *const u8) -> *mut Class {
    register_pair(class);
    class
}
extern "C" fn register_pair(class: *mut Class) {
    let name = raw::text(known(class).name).to_vec();
    RUNTIME.take().classes.insert(name, class as usize);
}
/// A class made for one of this library's needs, and a method for it.
pub fn new_class(parent: *mut Class, name: &str) -> *mut Class {
    let class = make(parent, name.as_bytes(), None);
    register_pair(class);
    class
}
/// Classes that programs name but which are not here, each with its name.
static ABSENT: Shared<BTreeMap<String, usize>> = Shared::new(BTreeMap::new());
/// Something in the place of such a class, so that a program that names it runs until it
/// needs it: none can be made. Nobody finds it by its name.
pub fn absent(name: &str) -> *mut Class {
    if let Some(&there) = ABSENT.take().get(name) {
        return there as *mut Class;
    }
    extern "C" fn none(class: *mut Class, _: Sel) -> Id {
        let mut at = class;
        while !at.is_null() && !ABSENT.take().values().any(|&there| there == at as usize) {
            at = get(at).parent;
        }
        let name = if at.is_null() { class } else { at };
        crate::found::raise("NSObjectInaccessibleException", &format!("the class {} is not there", class_name(name)))
    }
    let new = make(class("NSObject"), name.as_bytes(), None);
    for way in ["alloc", "allocWithZone:", "new"] {
        put_methods(get(new).meta, new_method(self::name(way.as_bytes()), none as *const (), c_text("@@:")), true);
    }
    ABSENT.take().insert(name.into(), new as usize);
    new
}
pub fn add(class: *mut Class, name: Sel, does: Imp, types: &'static str) {
    put_methods(class, new_method(name, does, c_text(types)), true);
    forget_found();
}
extern "C" fn method_types_of_nothing() {}

/// The runtime's functions, and things, by the names programs ask for.
pub fn find_name(name: &str) -> Option<*const ()> {
    if let Some(class_name) = name.strip_prefix("_OBJC_CLASS_$_") {
        let class = class(class_name);
        return (!class.is_null()).then_some(class.cast());
    }
    if let Some(class_name) = name.strip_prefix("_OBJC_METACLASS_$_") {
        let class = class(class_name);
        return (!class.is_null()).then(|| get(class).meta.cast_const().cast());
    }
    if let Some(class_name) = name.strip_prefix("_OBJC_EHTYPE_$_") {
        let class = class(class_name);
        return (!class.is_null()).then(|| (&raw const *Box::leak(Box::new(Taken { table: taken_table(), name: known(class).name, class }))).cast());
    }
    Some(match name {
        "_objc_msgSend" => msg_send as *const (),
        "_objc_msgSend_stret" => msg_send_struct as *const (),
        "_objc_msgSend_fpret" => msg_send_float as *const (),
        "_objc_msgSend_fp2ret" => msg_send_floats as *const (),
        "_objc_msgSendSuper" => msg_send_super as *const (),
        "_objc_msgSendSuper_stret" => msg_send_super_struct as *const (),
        "_objc_msgSendSuper2" => msg_send_super2 as *const (),
        "_objc_msgSendSuper2_stret" => msg_send_super2_struct as *const (),
        "__objc_msgForward" | "__objc_msgForward_stret" => unknown as *const (),
        "__objc_empty_cache" => EMPTY.as_ptr().cast(),
        "__objc_empty_vtable" => method_types_of_nothing as *const (),
        "_objc_ehtype_vtable" => TAKEN_TABLE.as_ptr().cast(),
        "_OBJC_EHTYPE_id" => (&raw const TAKEN_ID).cast(),
        "___objc_personality_v0" => cxx::personality as *const (),
        "_objc_retain" | "_objc_retainAutoreleasedReturnValue" | "_objc_unsafeClaimAutoreleasedReturnValue_" => retain_c as *const (),
        "_objc_unsafeClaimAutoreleasedReturnValue" => opt_self as *const (),
        "_objc_release" => release_c as *const (),
        "_objc_autorelease" | "_objc_autoreleaseReturnValue" => autorelease_c as *const (),
        "__objc_rootAutorelease" => plain_autorelease as *const (),
        "_objc_retainAutorelease" | "_objc_retainAutoreleaseReturnValue" => retain_autorelease as *const (),
        "_objc_storeStrong" => store_strong as *const (),
        "_objc_retainBlock" => retain_block as *const (),
        "_objc_alloc" => alloc as *const (),
        "_objc_allocWithZone" => alloc_in as *const (),
        "_objc_alloc_init" => alloc_init as *const (),
        "_objc_opt_new" => opt_new as *const (),
        "_objc_opt_self" => opt_self as *const (),
        "_objc_opt_class" => opt_class as *const (),
        "_objc_opt_isKindOfClass" => opt_is_kind as *const (),
        "_objc_opt_respondsToSelector" => opt_responds as *const (),
        "_objc_enumerationMutation" => enumeration_mutated as *const (),
        "_objc_getProperty" => get_property as *const (),
        "_objc_setProperty" => set_property as *const (),
        "_objc_setProperty_atomic" => set_atomic as *const (),
        "_objc_setProperty_nonatomic" => set_nonatomic as *const (),
        "_objc_setProperty_atomic_copy" => set_atomic_copy as *const (),
        "_objc_setProperty_nonatomic_copy" => set_nonatomic_copy as *const (),
        "_objc_copyStruct" => copy_struct as *const (),
        "_objc_storeWeak" => store_weak as *const (),
        "_objc_initWeak" => init_weak as *const (),
        "_objc_loadWeak" => load_weak as *const (),
        "_objc_loadWeakRetained" => load_weak_retained as *const (),
        "_objc_destroyWeak" => destroy_weak as *const (),
        "_objc_copyWeak" => copy_weak as *const (),
        "_objc_moveWeak" => move_weak as *const (),
        "_objc_setAssociatedObject" => set_bound as *const (),
        "_objc_getAssociatedObject" => get_bound as *const (),
        "_objc_removeAssociatedObjects" => remove_bound as *const (),
        "_objc_sync_enter" => sync_enter as *const (),
        "_objc_sync_exit" => sync_exit as *const (),
        "_objc_autoreleasePoolPush" => push_pool as *const (),
        "_objc_autoreleasePoolPop" => pop_pool as *const (),
        "_objc_exception_throw" => throw_object as *const (),
        "_objc_exception_rethrow" => rethrow_object as *const (),
        "_objc_begin_catch" => begin_catch as *const (),
        "_objc_end_catch" => cxx::end_catch as *const (),
        "_objc_terminate" => cxx::terminate as *const (),
        "_objc_setUncaughtExceptionHandler" => set_uncaught as *const (),
        "_NSSetUncaughtExceptionHandler" => set_uncaught as *const (),
        "_NSGetUncaughtExceptionHandler" => get_uncaught as *const (),
        "_objc_getClass" | "_objc_lookUpClass" | "_objc_getRequiredClass" => get_class as *const (),
        "_objc_getProtocol" => get_protocol as *const (),
        "_protocol_getName" => protocol_name as *const (),
        "_objc_copyClassNamesForImage" => copy_class_names as *const (),
        "_objc_allocateClassPair" => allocate_pair as *const (),
        "_objc_readClassPair" => read_pair as *const (),
        "_objc_registerClassPair" => register_pair as *const (),
        "_objc_constructInstance" | "_class_createInstance" => class_create as *const (),
        "_objc_destructInstance" => destruct as *const (),
        "_object_dispose" => dispose as *const (),
        "_object_getClass" => object_class as *const (),
        "_object_setClass" => object_set_class as *const (),
        "_object_getClassName" => object_class_name as *const (),
        "_object_isClass" => is_class_c as *const (),
        "_object_getIvar" => object_variable as *const (),
        "_object_setIvar" => object_set_variable as *const (),
        "_class_getName" => name_of_class as *const (),
        "_class_getSuperclass" => class_parent as *const (),
        "_class_isMetaClass" => class_is_meta as *const (),
        "_class_getInstanceSize" => class_size as *const (),
        "_class_respondsToSelector" => class_responds as *const (),
        "_class_getInstanceMethod" => class_method as *const (),
        "_class_getClassMethod" => class_class_method as *const (),
        "_class_getMethodImplementation" => class_does as *const (),
        "_class_conformsToProtocol" => class_conforms_c as *const (),
        "_class_addMethod" => add_method as *const (),
        "_class_replaceMethod" => replace_method as *const (),
        "_class_copyMethodList" => copy_methods as *const (),
        "_class_copyIvarList" => copy_variables as *const (),
        "_class_copyPropertyList" => copy_properties as *const (),
        "_class_copyProtocolList" => copy_protocols as *const (),
        "_class_getInstanceVariable" => class_variable as *const (),
        "_class_getProperty" => class_property as *const (),
        "_property_getName" => property_name as *const (),
        "_property_copyAttributeList" => property_attributes_list as *const (),
        "_class_addProperty" => add_property as *const (),
        "_class_addProtocol" => add_protocol as *const (),
        "_class_getIvarLayout" | "_class_getWeakIvarLayout" => variables_drawn as *const (),
        "_protocol_getMethodDescription" => protocol_method as *const (),
        "_objc_getMetaClass" => get_meta as *const (),
        "_object_getIndexedIvars" => behind_variables as *const (),
        "_property_getAttributes" => property_attributes as *const (),
        "_ivar_getName" => variable_name as *const (),
        "_ivar_getTypeEncoding" => variable_types as *const (),
        "_ivar_getOffset" => variable_place as *const (),
        "_method_getImplementation" => method_does as *const (),
        "_method_getName" => method_name as *const (),
        "_method_getTypeEncoding" => method_types as *const (),
        "_method_setImplementation" => method_set as *const (),
        "_method_exchangeImplementations" => method_exchange as *const (),
        "_sel_registerName" | "_sel_getUid" => sel_register as *const (),
        "_sel_getName" => sel_name as *const (),
        "_sel_isEqual" => sel_equal as *const (),
        _ => return None,
    })
}
extern "C" fn is_class_c(object: Id) -> bool {
    is_class(object)
}
