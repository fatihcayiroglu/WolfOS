//! Messages as objects: `NSMethodSignature`, `NSInvocation` and `NSProxy`, and what
//! an object does with one that it does not know (ADR-0582). Where the words are is
//! worked out by `wolfos_macho::calls`.

use alloc::{format, rc::Rc, vec::Vec};
use core::{
    arch::naked_asm,
    cell::{Cell, OnceCell, RefCell},
    ptr::null_mut,
};

use super::{Held, raise};
use crate::{
    block,
    objc::{self, Class, Id, Imp, Own, Sel, does, keeping, keeps, kept, sel, send},
    raw::{self, get, put},
};
use wolfos_macho::calls::{Call, Place, size_of};

#[derive(Default)]
struct Signature(OnceCell<Rc<Call>>);
keeps!(Signature);
#[derive(Default)]
struct Invocation {
    signature: Held,
    call: OnceCell<Rc<Call>>,
    /// The bytes of each word, and of what came back.
    words: RefCell<Vec<Vec<u8>>>,
    back: RefCell<Vec<u8>>,
    /// What it holds, once it was told to.
    holds: Cell<bool>,
    held: RefCell<Vec<Held>>,
}
keeps!(Invocation);

pub const CLASSES: &[Own] = &[
    Own { name: "NSMethodSignature", parent: "NSObject", keeps: keeping::<Signature>(), does: does! {
        "numberOfArguments" count; "getArgumentTypeAtIndex:" word_kind; "methodReturnType" back_kind; "methodReturnLength" back_size; "frameLength" frame_size; "isOneway" is_oneway;
        "isEqual:" same; "hash" count;
    }, class_does: does! { "signatureWithObjCTypes:" read; } },
    Own { name: "NSInvocation", parent: "NSObject", keeps: keeping::<Invocation>(), does: does! {
        "methodSignature" signature; "target" target; "setTarget:" set_target; "selector" name; "setSelector:" set_name; "setArgument:atIndex:" set_word; "getArgument:atIndex:" give_word;
        "setReturnValue:" set_back; "getReturnValue:" give_back; "invoke" invoke; "invokeWithTarget:" invoke_at; "retainArguments" hold; "argumentsRetained" is_holding;
    }, class_does: does! { "invocationWithMethodSignature:" new; } },
    // One that has only what no other could answer for it.
    Own { name: "NSProxy", parent: "", keeps: None, does: does! {
        "dealloc" objc::plain_dealloc; "retain" objc::plain_retain; "release" objc::plain_release; "autorelease" objc::plain_autorelease; "retainCount" objc::plain_count;
        "self" block::same; "class" class; "isProxy" yes; "hash" own_hash; "isEqual:" is_same; "description" description; "debugDescription" description;
        "methodSignatureForSelector:" nobody_says; "forwardInvocation:" nobody_takes;
    }, class_does: does! { "alloc" alloc; "allocWithZone:" alloc; "class" block::same; "initialize" block::nothing; "respondsToSelector:" class_responds; "retain" block::same; "release" block::nothing; } },
];
/// What every object can do besides.
pub const ADDED: &[(&str, &[objc::Does])] = &[
    ("NSObject", does! { "methodSignatureForSelector:" signature_for; "forwardInvocation:" nobody_takes; "forwardingTargetForSelector:" no_other; }),
    ("+NSObject", does! { "instanceMethodSignatureForSelector:" signature_of_class; "methodSignatureForSelector:" signature_for; }),
];

extern "C" fn class(object: Id, _: Sel) -> *mut Class {
    objc::class_of(object)
}
extern "C" fn yes(_: Id, _: Sel) -> bool {
    true
}
extern "C" fn own_hash(object: Id, _: Sel) -> usize {
    object as usize >> 4
}
extern "C" fn is_same(object: Id, _: Sel, other: Id) -> bool {
    object == other
}
extern "C" fn description(object: Id, _: Sel) -> Id {
    super::text_id(&format!("<{}: {object:p}>", objc::class_name(objc::class_of(object))))
}
extern "C" fn alloc(class: *mut Class, _: Sel) -> Id {
    objc::create(class, 0)
}
extern "C" fn class_responds(class: Id, _: Sel, name: Sel) -> bool {
    objc::responds(class, name)
}
extern "C" fn no_other(_: Id, _: Sel, _: Sel) -> Id {
    null_mut()
}
fn unknown(object: Id, name: Sel) -> ! {
    raise("NSInvalidArgumentException", &format!("-[{} {}]: unrecognized selector sent to instance {object:p}", objc::class_name(objc::class_of(object)), objc::shown(name)))
}
extern "C" fn nobody_takes(object: Id, _: Sel, one: Id) {
    unknown(object, name(one, core::ptr::null()))
}
extern "C" fn nobody_says(object: Id, _: Sel, name: Sel) -> Id {
    unknown(object, name)
}

// What is known of a message.

fn made(types: &[u8]) -> Id {
    let Some(call) = Call::read(types).filter(|call| call.words.len() >= 2) else { return null_mut() };
    let new = objc::new("NSMethodSignature");
    let _ = kept::<Signature>(new).0.set(Rc::new(call));
    objc::autorelease(new)
}
fn call_of(signature: Id) -> Rc<Call> {
    if signature.is_null() {
        raise("NSInvalidArgumentException", "a message needs a method signature");
    }
    kept::<Signature>(signature).0.get().cloned().unwrap_or_default()
}
extern "C" fn read(_: Id, _: Sel, types: *const u8) -> Id {
    if types.is_null() { null_mut() } else { made(raw::text(types)) }
}
fn of_method(class: *mut Class, name: Sel) -> Id {
    objc::method_of(class, name).map_or(null_mut(), |method| {
        let types = method.written();
        if !types.is_null() && !raw::text(types).is_empty() {
            return made(raw::text(types));
        }
        // Nothing is said of it: objects for each colon.
        let mut types = b"@@:".to_vec();
        types.extend(objc::shown(name).bytes().filter(|&b| b == b':').map(|_| b'@'));
        made(&types)
    })
}
extern "C" fn signature_for(object: Id, _: Sel, name: Sel) -> Id {
    of_method(objc::class_of(object), name)
}
extern "C" fn signature_of_class(class: *mut Class, _: Sel, name: Sel) -> Id {
    of_method(class, name)
}
extern "C" fn count(object: Id, _: Sel) -> usize {
    call_of(object).words.len()
}
/// A text that stays as long as the program.
fn kept_text(said: &str) -> *const u8 {
    objc::name(said.as_bytes())
}
extern "C" fn word_kind(object: Id, name: Sel, at: usize) -> *const u8 {
    let call = call_of(object);
    let Some(word) = call.words.get(at) else { super::out_of_bounds(object, name, at, call.words.len()) };
    kept_text(&word.said)
}
extern "C" fn back_kind(object: Id, _: Sel) -> *const u8 {
    kept_text(&call_of(object).gives.said)
}
extern "C" fn back_size(object: Id, _: Sel) -> usize {
    call_of(object).gives.size
}
extern "C" fn frame_size(object: Id, _: Sel) -> usize {
    224 + call_of(object).stack
}
extern "C" fn is_oneway(object: Id, _: Sel) -> bool {
    call_of(object).gives.said.contains('V')
}
extern "C" fn same(object: Id, _: Sel, other: Id) -> bool {
    objc::is_kind(other, objc::class("NSMethodSignature")) && {
        let (a, b) = (call_of(object), call_of(other));
        a.gives.said == b.gives.said && a.words.iter().map(|word| &word.said).eq(b.words.iter().map(|word| &word.said))
    }
}

// One message.

/// What the registers have when a method is called, and after it.
#[repr(C, align(16))]
#[derive(Default)]
struct Registers {
    whole: [u64; 6],
    /// How many of the others there are, for who takes as many words as it is given.
    reals: u64,
    /// The answer is a `long double`, and goes where the first real one is.
    long: u64,
    real: [[u64; 2]; 8],
}
/// Call `does` with these, and what is on the stack: `count` words, an even number.
#[unsafe(naked)]
extern "C" fn call(registers: *mut Registers, does: Imp, stack: *const u64, count: usize) {
    naked_asm!(
        ".cfi_startproc", "push rbp", ".cfi_def_cfa_offset 16", ".cfi_offset rbp, -16", "mov rbp, rsp", ".cfi_def_cfa_register rbp", "push rbx", "push r12", ".cfi_offset rbx, -24", ".cfi_offset r12, -32",
        "mov rbx, rdi", "mov r11, rsi",
        "2: test rcx, rcx", "jz 3f", "dec rcx", "push qword ptr [rdx + rcx * 8]", "jmp 2b", "3:",
        "mov rdi, [rbx]", "mov rsi, [rbx + 8]", "mov rdx, [rbx + 16]", "mov rcx, [rbx + 24]", "mov r8, [rbx + 32]", "mov r9, [rbx + 40]", "mov rax, [rbx + 48]",
        "movups xmm0, [rbx + 64]", "movups xmm1, [rbx + 80]", "movups xmm2, [rbx + 96]", "movups xmm3, [rbx + 112]",
        "movups xmm4, [rbx + 128]", "movups xmm5, [rbx + 144]", "movups xmm6, [rbx + 160]", "movups xmm7, [rbx + 176]",
        "call r11",
        "mov [rbx], rax", "mov [rbx + 8], rdx", "movups [rbx + 64], xmm0", "movups [rbx + 80], xmm1",
        "cmp qword ptr [rbx + 56], 0", "je 4f", "fstp tbyte ptr [rbx + 64]", "4:",
        "lea rsp, [rbp - 16]", "pop r12", "pop rbx", "pop rbp", ".cfi_def_cfa rsp, 8", "ret", ".cfi_endproc",
    )
}
/// Eight bytes of one of some length, whose end may be among them.
fn eight(from: &[u8], n: usize) -> u64 {
    let mut bytes = [0; 8];
    let part = &from[(n * 8).min(from.len())..((n + 1) * 8).min(from.len())];
    bytes[..part.len()].copy_from_slice(part);
    u64::from_le_bytes(bytes)
}

extern "C" fn new(class: Id, _: Sel, signature: Id) -> Id {
    let call = call_of(signature);
    let new = send!(send!(class, "alloc"), "init");
    let it = kept::<Invocation>(new);
    it.signature.set(signature);
    *it.words.borrow_mut() = call.words.iter().map(|word| alloc::vec![0; word.size]).collect();
    *it.back.borrow_mut() = alloc::vec![0; call.gives.size];
    let _ = it.call.set(call);
    objc::autorelease(new)
}
extern "C" fn signature(object: Id, _: Sel) -> Id {
    kept::<Invocation>(object).signature.get()
}
/// The word at `at`, which has to be there.
fn checked(object: Id, name: Sel, at: isize) -> usize {
    let count = kept::<Invocation>(object).words.borrow().len();
    usize::try_from(at).ok().filter(|&at| at < count).unwrap_or_else(|| super::out_of_bounds(object, name, at as usize, count))
}
extern "C" fn set_word(object: Id, name: Sel, from: *const u8, at: isize) {
    let at = checked(object, name, at);
    let it = kept::<Invocation>(object);
    {
        let word = &mut it.words.borrow_mut()[at];
        let count = word.len();
        word.copy_from_slice(raw::bytes(from, count));
    }
    if it.holds.get() {
        hold_word(it, at);
    }
}
extern "C" fn give_word(object: Id, name: Sel, to: *mut u8, at: isize) {
    let at = checked(object, name, at);
    let words = kept::<Invocation>(object).words.borrow();
    raw::room(to, words[at].len()).copy_from_slice(&words[at]);
}
fn word(object: Id, at: usize) -> usize {
    kept::<Invocation>(object).words.borrow().get(at).map_or(0, |word| eight(word, 0) as usize)
}
extern "C" fn target(object: Id, _: Sel) -> Id {
    word(object, 0) as Id
}
extern "C" fn set_target(object: Id, name: Sel, to: Id) {
    set_word(object, name, (&raw const to).cast(), 0);
}
extern "C" fn name(object: Id, _: Sel) -> Sel {
    word(object, 1) as Sel
}
extern "C" fn set_name(object: Id, name: Sel, to: Sel) {
    set_word(object, name, (&raw const to).cast(), 1);
}
extern "C" fn set_back(object: Id, _: Sel, from: *const u8) {
    let mut back = kept::<Invocation>(object).back.borrow_mut();
    let count = back.len();
    back.copy_from_slice(raw::bytes(from, count));
}
extern "C" fn give_back(object: Id, _: Sel, to: *mut u8) {
    let back = kept::<Invocation>(object).back.borrow();
    raw::room(to, back.len()).copy_from_slice(&back);
}
/// Objects are held, blocks copied, and texts too.
fn hold_word(it: &Invocation, at: usize) {
    let Some(said) = it.call.get().and_then(|call| call.words.get(at)).map(|word| word.said.trim_start_matches(|c| "rnNoORV".contains(c))) else { return };
    let value = eight(&it.words.borrow()[at], 0) as Id;
    if value.is_null() {
        return;
    }
    let keep = |object: Id| {
        let one = Held::default();
        one.set(object);
        let place = object as u64;
        it.held.borrow_mut().push(one);
        it.words.borrow_mut()[at].copy_from_slice(&place.to_le_bytes());
    };
    if said.starts_with("@?") {
        let copy = block::copy(value);
        keep(copy);
        objc::release(copy);
    } else if said.starts_with('@') {
        keep(value);
    } else if said == "*" {
        let mut text = raw::text(value).to_vec();
        text.push(0);
        let data = super::list::data(text);
        it.held.borrow_mut().push(Held::with(data));
        it.words.borrow_mut()[at].copy_from_slice(&(super::list::pointer(data) as u64).to_le_bytes());
    }
}
extern "C" fn hold(object: Id, _: Sel) {
    let it = kept::<Invocation>(object);
    if !it.holds.replace(true) {
        let count = it.words.borrow().len();
        for at in 0..count {
            hold_word(it, at);
        }
    }
}
extern "C" fn is_holding(object: Id, _: Sel) -> bool {
    kept::<Invocation>(object).holds.get()
}
extern "C" fn invoke(object: Id, name: Sel) {
    invoke_at(object, name, target(object, name));
}
extern "C" fn invoke_at(object: Id, _: Sel, to: Id) {
    let it = kept::<Invocation>(object);
    let Some(shape) = it.call.get().cloned() else { return };
    set_target(object, sel!("setTarget:"), to);
    if to.is_null() {
        it.back.borrow_mut().fill(0);
        return;
    }
    let said = name(object, core::ptr::null());
    if said.is_null() {
        raise("NSInvalidArgumentException", "an invocation without a selector was invoked");
    }
    let mut registers = Registers { long: (shape.gives.at.is_empty() && shape.gives.size == 16 && !shape.gives_there).into(), reals: 8, ..Registers::default() };
    let mut stack = alloc::vec![0u64; (shape.stack / 8).next_multiple_of(2)];
    // Kept while it is called, which may change this one.
    let mut back = alloc::vec![0u8; shape.gives.size.max(16)];
    if shape.gives_there {
        registers.whole[0] = back.as_mut_ptr() as u64;
    }
    for (word, value) in shape.words.iter().zip(&*it.words.borrow()) {
        // A short one is as wide as its register, with its sign.
        let short = |n| if value.len() < 8 { widened(&word.said, eight(value, 0)) } else { eight(value, n) };
        for (n, place) in word.at.iter().enumerate() {
            match *place {
                Place::Whole(at) => registers.whole[at] = short(n),
                Place::Real(at) => registers.real[at][0] = eight(value, n),
                Place::Stack(at) => stack[at / 8] = short(n),
            }
        }
    }
    let does = if shape.gives_there { objc::msg_send_struct as Imp } else { objc::msg_send as Imp };
    objc::retain(object);
    call(&raw mut registers, does, stack.as_ptr(), stack.len());
    if !shape.gives_there {
        if registers.long != 0 {
            back[..16].copy_from_slice(&[registers.real[0][0].to_le_bytes(), registers.real[0][1].to_le_bytes()].concat());
        }
        for (n, place) in shape.gives.at.iter().enumerate() {
            let value = match *place {
                Place::Whole(at) => registers.whole[at],
                Place::Real(at) => registers.real[at][0],
                Place::Stack(_) => 0,
            };
            back[n * 8..][..8].copy_from_slice(&value.to_le_bytes());
        }
    }
    back.truncate(shape.gives.size);
    *it.back.borrow_mut() = back;
    objc::release(object);
}
fn widened(said: &str, value: u64) -> u64 {
    match said.trim_start_matches(|c| "rnNoORV".contains(c)) {
        "c" => value as i8 as u64,
        "s" => value as i16 as u64,
        "i" => value as i32 as u64,
        _ => value,
    }
}

/// A message that `object` does not know, as its registers were: whether somebody
/// took it. 3 if so, and what it gives is in the registers then; 4 if that is a
/// `long double`.
pub fn pass_on(registers: *mut u64, object: Id, name: Sel) -> i32 {
    if [sel!("methodSignatureForSelector:"), sel!("forwardInvocation:"), sel!("respondsToSelector:")].contains(&name) {
        return 0;
    }
    let class = objc::class_of(object);
    // Nobody who only throws is asked.
    let takes = objc::find(class, sel!("forwardInvocation:"));
    if takes.is_none() || takes == Some(nobody_takes as Imp) {
        return 0;
    }
    let signature = send!(object, "methodSignatureForSelector:", name);
    if signature.is_null() {
        return 0;
    }
    let shape = call_of(signature);
    let one = new(objc::class("NSInvocation").cast(), core::ptr::null(), signature);
    let it = kept::<Invocation>(one);
    for (word, value) in shape.words.iter().zip(&mut *it.words.borrow_mut()) {
        for (n, place) in word.at.iter().enumerate() {
            let eight = get(registers.wrapping_add(match *place {
                Place::Whole(at) => at,
                Place::Real(at) => 8 + at * 2,
                // What was saved, the frame before, and where it goes back to.
                Place::Stack(at) => 26 + at / 8,
            }));
            let part = &mut value[n * 8..];
            let count = part.len().min(8);
            part[..count].copy_from_slice(&eight.to_le_bytes()[..count]);
        }
    }
    let there = get(registers);
    send!(object, "forwardInvocation:", one; ());
    let back = it.back.borrow();
    if shape.gives_there {
        raw::room(there as *mut u8, back.len()).copy_from_slice(&back);
        put(registers, there);
        return 3;
    }
    if shape.gives.at.is_empty() && back.len() == 16 {
        put(registers.wrapping_add(8), eight(&back, 0));
        put(registers.wrapping_add(9), eight(&back, 1));
        return 4;
    }
    for (n, place) in shape.gives.at.iter().enumerate() {
        match *place {
            Place::Whole(at) => put(registers.wrapping_add(at), eight(&back, n)),
            Place::Real(at) => put(registers.wrapping_add(8 + at * 2), eight(&back, n)),
            Place::Stack(_) => {}
        }
    }
    3
}

/// `NSGetSizeAndAlignment`: what is behind the first one.
extern "C" fn size_and_lies(said: *const u8, size: *mut usize, lies: *mut usize) -> *const u8 {
    let text = raw::text(said);
    // The shortest beginning that is one.
    let end = (1..=text.len()).find(|&end| size_of(&text[..end]).is_some()).unwrap_or(text.len());
    let (is, lying) = size_of(&text[..end]).unwrap_or((0, 1));
    raw::maybe(size, is);
    raw::maybe(lies, lying);
    said.wrapping_add(end)
}
pub fn find_name(name: &str) -> Option<*const ()> {
    (name == "_NSGetSizeAndAlignment").then_some(size_and_lies as *const ())
}
