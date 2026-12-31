//! user32's messages (ADR-0518): queues, sending across threads, what the
//! person does with keys and the pointer, which window has them, and timers.

use alloc::{collections::VecDeque, rc::Rc, string::String, vec, vec::Vec};
use core::cell::Cell;
use core::mem;

use crate::{Long, Word};
use crate::files::error::*;
use crate::gdi;
use crate::global::Global;
use crate::raw::{get, maybe, put};
use crate::thread::{self, FOREVER, set_error};
use crate::window::{self, Call, Create, Proc, pair, wm, ws};
use crate::{text, user};
use wolfos::Event;
use wolfos_winpe::draw::{Place, Point};

/// MSG
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Message {
    pub window: Word,
    pub what: u32,
    pub w: Word,
    pub l: Long,
    pub time: u32,
    pub at: Point,
}
as_large!(Message: 28, 48);

struct Sent {
    message: Message,
    wide: bool,
    /// The one who waits for it; 0 for nobody.
    from: u32,
    answer: Cell<Option<Long>>,
}
#[derive(Default)]
struct Queue {
    thread: u32,
    posted: VecDeque<Message>,
    quit: Option<u32>,
    sent: VecDeque<Rc<Sent>>,
    /// Those being answered now, the last one last.
    answering: Vec<Rc<Sent>>,
    /// What the last key that was taken out writes.
    writes: Vec<u16>,
    /// That key, and all of it, for `ToUnicode`.
    wrote: (u16, Vec<u16>),
    timers: Vec<Timer>,
    last: (Point, u32),
}
struct Timer {
    window: Word,
    id: Word,
    every: Word,
    due: u64,
    call: Word,
}
struct Hook {
    handle: Word,
    kind: i32,
    call: Word,
    /// 0 for all.
    thread: u32,
}
struct Input {
    queues: Vec<Queue>,
    /// What the desktop told and no thread has looked at yet.
    waiting: VecDeque<(Word, u32, Event)>,
    active: Word,
    focus: Word,
    capture: Word,
    pointer: Point,
    /// As of the last message, and as of now.
    keys: [u8; 256],
    keys_now: [u8; 256],
    click: (Word, u32, u64, Point),
    /// The window that wants to know when the pointer leaves it.
    leaves: Word,
    menu_key: bool,
    hooks: Vec<Hook>,
    last: Word,
    /// The procedures that take the other kind of text, by their handles.
    procs: Vec<Proc>,
    /// The bytes of a character that is not whole yet.
    bytes: Vec<u8>,
}
static INPUT: Global<Input> = Global::new(Input {
    queues: Vec::new(),
    waiting: VecDeque::new(),
    active: 0,
    focus: 0,
    capture: 0,
    pointer: (0, 0),
    keys: [0; 256],
    keys_now: [0; 256],
    click: (0, 0, 0, (0, 0)),
    leaves: 0,
    menu_key: false,
    hooks: Vec::new(),
    last: 0x3000_0000,
    procs: Vec::new(),
    bytes: Vec::new(),
});

pub mod vk {
    #![allow(dead_code)]
    pub const LBUTTON: u16 = 1;
    pub const RBUTTON: u16 = 2;
    pub const MBUTTON: u16 = 4;
    pub const BACK: u16 = 8;
    pub const TAB: u16 = 9;
    pub const RETURN: u16 = 13;
    pub const SHIFT: u16 = 16;
    pub const CONTROL: u16 = 17;
    pub const MENU: u16 = 18;
    pub const CAPITAL: u16 = 20;
    pub const ESCAPE: u16 = 27;
    pub const SPACE: u16 = 32;
    pub const PRIOR: u16 = 33;
    pub const NEXT: u16 = 34;
    pub const END: u16 = 35;
    pub const HOME: u16 = 36;
    pub const LEFT: u16 = 37;
    pub const UP: u16 = 38;
    pub const RIGHT: u16 = 39;
    pub const DOWN: u16 = 40;
    pub const INSERT: u16 = 45;
    pub const DELETE: u16 = 46;
    pub const F4: u16 = 0x73;
    pub const PACKET: u16 = 0xe7;
}

fn queue<R>(thread: u32, f: impl FnOnce(&mut Queue) -> R) -> R {
    let mut input = INPUT.get();
    let at = match input.queues.iter().position(|q| q.thread == thread) {
        Some(at) => at,
        None => {
            input.queues.push(Queue { thread, ..Queue::default() });
            input.queues.len() - 1
        }
    };
    f(&mut input.queues[at])
}
fn time() -> u32 {
    (wolfos::ticks() * 10) as u32
}

// Calling procedures.

const HANDLES: Word = 0xffff_0000;
/// What a program gives as a procedure: its address, or a handle it got.
pub fn proc_of(at: Word, wide: bool) -> Proc {
    match at.checked_sub(HANDLES).and_then(|n| INPUT.get().procs.get(n as usize).copied()) {
        Some(proc) => proc,
        None => Proc { at, wide },
    }
}
/// How a program sees a procedure: the other kind only by a handle.
pub fn proc_for(proc: Proc, wide: bool) -> Word {
    if proc.wide == wide {
        return proc.at;
    }
    let mut input = INPUT.get();
    let n = input.procs.iter().position(|p| *p == proc).unwrap_or_else(|| {
        input.procs.push(proc);
        input.procs.len() - 1
    });
    HANDLES + n as Word
}

#[derive(PartialEq)]
enum Texts {
    None,
    /// The parameter is a text.
    In,
    /// Room for one, as large as the other parameter says; or as what is there needs.
    Out,
    OutWhole,
    Line,
    Length,
    WholeLength,
    Create,
    Character,
}
fn texts(window: Word, what: u32, w: Word) -> Texts {
    let strings = |sort: u32, own: u32, has: u32| {
        let style = window::style(window);
        let _ = sort;
        style & own == 0 || style & has != 0
    };
    let list = || strings(0, 0x30, 0x40);
    let combo = || strings(0, 0x30, 0x200);
    match what {
        wm::SETTEXT | 0xc2 => Texts::In,
        wm::GETTEXT => Texts::Out,
        wm::GETTEXTLENGTH => Texts::Length,
        wm::CREATE | wm::NCCREATE => Texts::Create,
        wm::CHAR | wm::SYSCHAR if w >= 0x80 => Texts::Character,
        0xc4 => Texts::Line,
        0x180 | 0x181 | 0x18c | 0x18f | 0x1a2 if list() => Texts::In,
        0x189 if list() => Texts::OutWhole,
        0x18a if list() => Texts::WholeLength,
        0x143 | 0x14a | 0x14c | 0x14d | 0x158 if combo() => Texts::In,
        0x148 if combo() => Texts::OutWhole,
        0x149 if combo() => Texts::WholeLength,
        _ => Texts::None,
    }
}
fn raw(proc: Proc, window: Word, what: u32, w: Word, l: Long) -> Long {
    // SAFETY: the program said that this is a function of this kind, or it is
    // one of ours.
    let call: Call = unsafe { mem::transmute(proc.at) };
    call(window, what, w, l)
}
/// Call a procedure with a message whose texts are UTF-16 (`wide`) or bytes;
/// they are turned into what the procedure takes, and back.
pub fn call_as(proc: Proc, wide: bool, window: Word, what: u32, w: Word, l: Long) -> Long {
    if proc.at == 0 {
        return 0;
    }
    if proc.wide == wide {
        return raw(proc, window, what, w, l);
    }
    let kind = texts(window, what, w);
    if kind == Texts::Character {
        return character(proc, wide, window, what, w, l);
    }
    if l == 0 && !matches!(kind, Texts::Length | Texts::WholeLength) {
        return raw(proc, window, what, w, l);
    }
    // More than any text of a control's: units of three bytes.
    let ask = |length: u32, text: u32, w: Word| -> Vec<u8> {
        let units = raw(proc, window, length, w, 0).max(0) as usize + 1;
        if wide {
            let mut bytes = vec![0u8; units];
            let given = if text == wm::GETTEXT { units as Word } else { w };
            let count = raw(proc, window, text, given, bytes.as_mut_ptr() as Long);
            bytes.truncate(count.max(0) as usize);
            bytes
        } else {
            let mut all = vec![0u16; units];
            let given = if text == wm::GETTEXT { units as Word } else { w };
            let count = raw(proc, window, text, given, all.as_mut_ptr() as Long);
            all.truncate(count.max(0) as usize);
            String::from_utf16_lossy(&all).into_bytes()
        }
    };
    let units = |bytes: &[u8]| String::from_utf8_lossy(bytes).encode_utf16().collect::<Vec<u16>>();
    match kind {
        Texts::In => {
            if wide {
                let text: Vec<u8> = text::wide(l as *const u16).bytes().chain([0]).collect();
                raw(proc, window, what, w, text.as_ptr() as Long)
            } else {
                let text: Vec<u16> = units(&text::bytes(l as *const u8)).into_iter().chain([0]).collect();
                raw(proc, window, what, w, text.as_ptr() as Long)
            }
        }
        Texts::Create => {
            let mut create = get(l as *const Create);
            let (name, class) = (create.name, create.class);
            let (mut wides, mut bytes) = ([Vec::new(), Vec::new()], [Vec::new(), Vec::new()]);
            for (n, (from, to)) in [(name, &mut create.name), (class, &mut create.class)].into_iter().enumerate() {
                if from >> 16 == 0 {
                    continue;
                }
                if wide {
                    bytes[n] = text::wide(from as *const u16).bytes().chain([0]).collect();
                    *to = bytes[n].as_ptr() as Word;
                } else {
                    wides[n] = units(&text::bytes(from as *const u8)).into_iter().chain([0]).collect();
                    *to = wides[n].as_ptr() as Word;
                }
            }
            raw(proc, window, what, w, &raw const create as Long)
        }
        Texts::Out | Texts::OutWhole => {
            let all = if what == wm::GETTEXT {
                ask(wm::GETTEXTLENGTH, what, 0)
            } else {
                if raw(proc, window, what + if what == 0x189 { 1 } else { 1 }, w, 0) < 0 {
                    return -1;
                }
                ask(what + 1, what, w)
            };
            let room = if kind == Texts::Out { w as usize } else { usize::MAX };
            if wide { give_text(&units(&all), l as *mut u16, room) as Long } else { give_text(&all, l as *mut u8, room) as Long }
        }
        Texts::Length => {
            let all = ask(what, wm::GETTEXT, 0);
            if wide { units(&all).len() as Long } else { all.len() as Long }
        }
        Texts::WholeLength => {
            let length = raw(proc, window, what, w, 0);
            if length < 0 {
                return length;
            }
            let all = ask(what, what - 1, w);
            if wide { units(&all).len() as Long } else { all.len() as Long }
        }
        Texts::Line => {
            // The room is in its first number.
            let room = usize::from(get(l as *const u16));
            let mut own = vec![0u16; room * 2 + 2];
            own[0] = (room * if wide { 3 } else { 1 }).min(own.len() * 2 / if wide { 1 } else { 2 }) as u16;
            let count = raw(proc, window, what, w, own.as_mut_ptr() as Long).max(0) as usize;
            if wide {
                let all = units(&crate::raw::bytes(own.as_ptr().cast(), count));
                let count = all.len().min(room);
                all[..count].iter().enumerate().for_each(|(n, &u)| put((l as *mut u16).wrapping_add(n), u));
                count as Long
            } else {
                let all = String::from_utf16_lossy(&own[..count]).into_bytes();
                let count = all.len().min(room);
                all[..count].iter().enumerate().for_each(|(n, &b)| put((l as *mut u8).wrapping_add(n), b));
                count as Long
            }
        }
        Texts::None | Texts::Character => raw(proc, window, what, w, l),
    }
}
/// A character beyond ASCII: one unit is several bytes.
fn character(proc: Proc, wide: bool, window: Word, what: u32, w: Word, l: Long) -> Long {
    if wide {
        let bytes = String::from_utf16_lossy(&[w as u16]).into_bytes();
        return bytes.into_iter().fold(0, |_, byte| raw(proc, window, what, byte.into(), l));
    }
    let whole = {
        let bytes = &mut INPUT.get().bytes;
        bytes.push(w as u8);
        let whole = core::str::from_utf8(bytes).ok().map(String::from);
        if whole.is_some() || bytes.len() >= 4 {
            bytes.clear();
        }
        whole
    };
    whole.unwrap_or_default().encode_utf16().fold(0, |_, unit| raw(proc, window, what, unit.into(), l))
}
/// Give as much of a text as there is room for, and a zero; how many it was.
pub fn give_text<T: Copy + Default>(from: &[T], to: *mut T, room: usize) -> usize {
    if room == 0 || to.is_null() {
        return 0;
    }
    let count = from.len().min(room - 1);
    crate::raw::give(to, &from[..count]);
    count
}
pub extern "win64" fn call_proc_a(proc: Word, window: Word, what: u32, w: Word, l: Long) -> Long {
    call_as(proc_of(proc, false), false, window, what, w, l)
}
pub extern "win64" fn call_proc_w(proc: Word, window: Word, what: u32, w: Word, l: Long) -> Long {
    call_as(proc_of(proc, true), true, window, what, w, l)
}

// Sending and posting.

fn send_as(window: Word, what: u32, w: Word, l: Long, wide: bool) -> Long {
    let Some((proc, owner)) = window::with(window, |w| (w.proc, w.thread)) else {
        set_error(1400);
        return 0;
    };
    let me = thread::id();
    if owner == me {
        return call_sent(proc, wide, window, what, w, l);
    }
    send_over(owner, Message { window, what, w, l, ..Message::default() }, wide, me, FOREVER).unwrap_or(0)
}
/// To a window of another thread, which answers when it asks for messages.
fn send_over(to: u32, message: Message, wide: bool, from: u32, until: u64) -> Option<Long> {
    let sent = Rc::new(Sent { message, wide, from, answer: Cell::new(None) });
    queue(to, |q| q.sent.push_back(sent.clone()));
    thread::changed();
    if from == 0 {
        return Some(1);
    }
    thread::wait(until, || {
        // The other may send something back before it answers.
        answer_sent();
        sent.answer.get().or_else(|| thread::ended(to).then_some(0))
    })
}
/// Answer what other threads sent this one.
fn answer_sent() {
    let me = thread::id();
    while let Some(sent) = queue(me, |q| {
        let sent = q.sent.pop_front()?;
        q.answering.push(sent.clone());
        Some(sent)
    }) {
        let m = sent.message;
        let proc = window::with(m.window, |w| w.proc);
        let answer = proc.map_or(0, |proc| call_sent(proc, sent.wide, m.window, m.what, m.w, m.l));
        queue(me, |q| q.answering.pop());
        if sent.answer.get().is_none() {
            sent.answer.set(Some(answer));
        }
        thread::changed();
    }
}
pub fn send(window: Word, what: u32, w: Word, l: Long) -> Long {
    send_as(window, what, w, l, true)
}
pub fn send_a(window: Word, what: u32, w: Word, l: Long) -> Long {
    send_as(window, what, w, l, false)
}
const EVERYBODY: Word = 0xffff;
fn everybody() -> Vec<Word> {
    window::all().top.clone()
}
pub extern "win64" fn send_message_a(window: Word, what: u32, w: Word, l: Long) -> Long {
    if window == EVERYBODY {
        return everybody().into_iter().fold(1, |_, window| send_a(window, what, w, l).max(1).min(1));
    }
    send_a(window, what, w, l)
}
pub extern "win64" fn send_message_w(window: Word, what: u32, w: Word, l: Long) -> Long {
    if window == EVERYBODY {
        return everybody().into_iter().fold(1, |_, window| send(window, what, w, l).max(1).min(1));
    }
    send(window, what, w, l)
}
fn send_timeout(window: Word, what: u32, w: Word, l: Long, wide: bool, milliseconds: u32, to: *mut Long) -> Long {
    let me = thread::id();
    let Some(owner) = window::with(window, |w| w.thread) else {
        set_error(1400);
        return 0;
    };
    if owner == me {
        let answer = send_as(window, what, w, l, wide);
        maybe(to, answer);
        return 1;
    }
    match send_over(owner, Message { window, what, w, l, ..Message::default() }, wide, me, thread::after(milliseconds)) {
        Some(answer) => {
            maybe(to, answer);
            1
        }
        None => {
            // ERROR_TIMEOUT
            set_error(1460);
            0
        }
    }
}
pub extern "win64" fn send_timeout_a(window: Word, what: u32, w: Word, l: Long, _flags: u32, milliseconds: u32, to: *mut Long) -> Long {
    send_timeout(window, what, w, l, false, milliseconds, to)
}
pub extern "win64" fn send_timeout_w(window: Word, what: u32, w: Word, l: Long, _flags: u32, milliseconds: u32, to: *mut Long) -> Long {
    send_timeout(window, what, w, l, true, milliseconds, to)
}
pub extern "win64" fn send_notify_w(window: Word, what: u32, w: Word, l: Long) -> u32 {
    let Some(owner) = window::with(window, |w| w.thread) else {
        set_error(1400);
        return 0;
    };
    if owner == thread::id() {
        send(window, what, w, l);
    } else {
        send_over(owner, Message { window, what, w, l, ..Message::default() }, true, 0, 0);
    }
    1
}
pub extern "win64" fn reply(answer: Long) -> u32 {
    let sent = queue(thread::id(), |q| q.answering.last().cloned());
    let Some(sent) = sent else { return 0 };
    sent.answer.set(Some(answer));
    thread::changed();
    1
}
pub extern "win64" fn in_send() -> u32 {
    queue(thread::id(), |q| q.answering.last().is_some_and(|s| s.from != 0)).into()
}
pub fn post(window: Word, what: u32, w: Word, l: Long) -> bool {
    let thread = if window == 0 { Some(thread::id()) } else { window::with(window, |w| w.thread) };
    let Some(thread) = thread else {
        set_error(1400);
        return false;
    };
    let at = INPUT.get().pointer;
    queue(thread, |q| q.posted.push_back(Message { window, what, w, l, time: time(), at }));
    thread::changed();
    true
}
pub extern "win64" fn post_message(window: Word, what: u32, w: Word, l: Long) -> u32 {
    if window == EVERYBODY {
        return everybody().into_iter().all(|window| post(window, what, w, l)).into();
    }
    post(window, what, w, l).into()
}
pub extern "win64" fn post_thread(thread: u32, what: u32, w: Word, l: Long) -> u32 {
    if thread::ended(thread) {
        // ERROR_INVALID_THREAD_ID
        set_error(1444);
        return 0;
    }
    queue(thread, |q| q.posted.push_back(Message { what, w, l, time: time(), ..Message::default() }));
    thread::changed();
    1
}
pub extern "win64" fn post_quit(code: u32) {
    queue(thread::id(), |q| q.quit = Some(code));
}

// Hooks.

/// Tell the newest hook of a kind; what it says, if there is one.
pub fn hook(kind: i32, code: i32, w: Word, l: Long) -> Option<Long> {
    let me = thread::id();
    let call = INPUT.get().hooks.iter().rev().find(|h| h.kind == kind && (h.thread == 0 || h.thread == me)).map(|h| h.call)?;
    Some(call_hook(call, code, w, l))
}
fn call_hook(call: Word, code: i32, w: Word, l: Long) -> Long {
    // SAFETY: the program said that this is a function of this kind.
    let call: extern "win64" fn(i32, Word, Long) -> Long = unsafe { mem::transmute(call) };
    call(code, w, l)
}
/// A message that is sent goes past two kinds of hooks: before the window has it
/// (CWPSTRUCT), and with its answer after (CWPRETSTRUCT).
fn call_sent(proc: Proc, wide: bool, window: Word, what: u32, w: Word, l: Long) -> Long {
    #[repr(C)]
    struct Told {
        l: Long,
        w: Word,
        what: u32,
        window: Word,
    }
    #[repr(C)]
    struct Answered {
        answer: Long,
        told: Told,
    }
    hook(4, 0, 0, &raw const *&Told { l, w, what, window } as Long);
    let answer = call_as(proc, wide, window, what, w, l);
    hook(12, 0, 0, &raw const *&Answered { answer, told: Told { l, w, what, window } } as Long);
    answer
}
/// Only the kinds that are told here: dialogs and menus, keys, messages taken
/// out, windows, the pointer, messages sent; and only for this program.
pub extern "win64" fn set_hook(kind: i32, call: Word, _module: Word, thread: u32) -> Word {
    if !matches!(kind, -1 | 2 | 3 | 4 | 5 | 7 | 12) {
        set_error(INVALID_PARAMETER);
        return 0;
    }
    let mut input = INPUT.get();
    input.last += 4;
    let handle = input.last;
    input.hooks.push(Hook { handle, kind, call, thread });
    handle
}
pub extern "win64" fn end_hook(handle: Word) -> u32 {
    let mut input = INPUT.get();
    let before = input.hooks.len();
    input.hooks.retain(|h| h.handle != handle);
    (input.hooks.len() != before).into()
}
pub extern "win64" fn next_hook(handle: Word, code: i32, w: Word, l: Long) -> Long {
    let me = thread::id();
    let call = {
        let input = INPUT.get();
        let Some(at) = input.hooks.iter().position(|h| h.handle == handle) else { return 0 };
        let kind = input.hooks[at].kind;
        input.hooks[..at].iter().rev().find(|h| h.kind == kind && (h.thread == 0 || h.thread == me)).map(|h| h.call)
    };
    call.map_or(0, |call| call_hook(call, code, w, l))
}

// Who has the keys and the pointer.

pub fn active() -> Word {
    INPUT.get().active
}
pub fn focused() -> Word {
    INPUT.get().focus
}
pub fn captured() -> Word {
    INPUT.get().capture
}
/// How: 1, or 2 for a click; 0 as `window` 0 when the program loses it.
pub fn activate(window: Word, how: Word) {
    let old = active();
    if old == window || window != 0 && window::style(window) & (ws::DISABLED | ws::CHILD) != 0 {
        return;
    }
    // WS_EX_NOACTIVATE
    if window::with(window, |w| w.ex & 0x800_0000 != 0) == Some(true) {
        return;
    }
    // HCBT_ACTIVATE
    if window != 0 && hook(5, 5, window, 0).unwrap_or(0) != 0 {
        return;
    }
    INPUT.get().active = window;
    if window::is_window(old) != 0 {
        send(old, wm::NCACTIVATE, 0, 0);
        send(old, wm::ACTIVATE, 0, window as Long);
    }
    if (old == 0) != (window == 0) {
        send(if window == 0 { old } else { window }, wm::ACTIVATEAPP, Word::from(window != 0), 0);
    }
    if window == 0 {
        set_focus_to(0);
        return;
    }
    if active() != window {
        return;
    }
    window::set_place(window, 0, 0, 0, 0, 0, window::NOMOVE | window::NOSIZE | window::NOACTIVATE);
    send(window, wm::NCACTIVATE, 1, 0);
    send(window, wm::ACTIVATE, how, old as Long);
    // One that does nothing of its own on it still gets the keys.
    let inside = focused();
    if active() == window && window::all().outermost(inside) != window {
        focus(window);
    }
}
fn set_focus_to(window: Word) -> Word {
    let old = mem::replace(&mut INPUT.get().focus, window);
    if old == window {
        return old;
    }
    if window::is_window(old) != 0 {
        send(old, wm::KILLFOCUS, window, 0);
    }
    if window != 0 && focused() == window {
        send(window, wm::SETFOCUS, old, 0);
    }
    old
}
pub fn focus(window: Word) -> Word {
    if window != 0 {
        if window::is_enabled(window) == 0 {
            return 0;
        }
        // HCBT_SETFOCUS
        if hook(5, 9, window, focused() as Long).unwrap_or(0) != 0 {
            return 0;
        }
        let top = window::all().outermost(window);
        if active() != top {
            activate(top, 1);
            if active() != top {
                return 0;
            }
        }
    }
    set_focus_to(window)
}
pub extern "win64" fn set_focus(window: Word) -> Word {
    if window != 0 && window::is_window(window) == 0 {
        set_error(1400);
        return 0;
    }
    focus(window)
}
pub extern "win64" fn get_focus() -> Word {
    focused()
}
pub extern "win64" fn get_active() -> Word {
    active()
}
pub extern "win64" fn set_active(window: Word) -> Word {
    let old = active();
    let outer = window::all().outermost(window);
    activate(outer, 1);
    old
}
pub extern "win64" fn set_foreground(window: Word) -> u32 {
    set_active(window);
    (active() == window).into()
}
pub extern "win64" fn bring_to_top(window: Word) -> u32 {
    if window::style(window) & ws::CHILD == 0 {
        activate(window, 1);
    }
    window::set_place(window, 0, 0, 0, 0, 0, window::NOMOVE | window::NOSIZE | window::NOACTIVATE).into()
}
pub extern "win64" fn get_capture() -> Word {
    captured()
}
pub extern "win64" fn set_capture(window: Word) -> Word {
    let old = mem::replace(&mut INPUT.get().capture, window);
    if old != 0 && old != window {
        send(old, wm::CAPTURECHANGED, 0, window as Long);
    }
    old
}
pub extern "win64" fn release_capture() -> u32 {
    set_capture(0);
    1
}
/// A window that is not seen or not enabled any more has neither.
pub fn hidden(window: Word) {
    let inside = |w: Word| w != 0 && (w == window || window::is_child(window, w) != 0);
    if inside(captured()) {
        release_capture();
    }
    let (focus_in, was_active) = (inside(focused()), active() == window);
    if was_active {
        // Its owner is next, or else what is on top.
        let next = {
            let windows = window::all();
            let fine = |w: &Word| *w != window && windows.all.get(w).is_some_and(|w| w.seen() && w.style & ws::DISABLED == 0);
            let owner = windows.all.get(&window).map_or(0, |w| w.owner);
            Some(owner).filter(fine).or_else(|| windows.top.iter().copied().find(fine)).unwrap_or(0)
        };
        if next != 0 {
            activate(next, 1);
        } else {
            let mut input = INPUT.get();
            (input.active, input.focus) = (0, 0);
        }
    } else if focus_in {
        let parent = window::get_ancestor(window, 1);
        set_focus_to(if window::is_window(parent) != 0 { parent } else { 0 });
    }
}
pub fn disabled(window: Word) {
    send(window, wm::CANCELMODE, 0, 0);
    if captured() == window {
        release_capture();
    }
    if focused() == window {
        set_focus_to(0);
    }
}
/// A window is being destroyed.
pub fn leave(window: Word) {
    if captured() == window {
        INPUT.get().capture = 0;
    }
    if focused() == window {
        INPUT.get().focus = 0;
    }
}
pub fn forget(window: Word) {
    leave(window);
    let mut input = INPUT.get();
    if input.active == window {
        input.active = 0;
    }
    if input.leaves == window {
        input.leaves = 0;
    }
    for queue in &mut input.queues {
        queue.posted.retain(|m| m.window != window);
        queue.timers.retain(|t| t.window != window);
    }
    input.waiting.retain(|(top, ..)| *top != window);
}

/// Alt or F10 went down, and nothing after it: when it goes up the menu gets
/// the keys.
pub fn menu_key(on: bool) {
    INPUT.get().menu_key = on;
}
pub fn take_menu_key() -> bool {
    mem::take(&mut INPUT.get().menu_key)
}

// What the person does.

/// Fetch what the desktop has to tell.
pub fn pull() {
    let mut came = Vec::new();
    window::events(|window, thread, event| came.push((window, thread, event)));
    if came.is_empty() {
        return;
    }
    let mut input = INPUT.get();
    for (window, thread, event) in came {
        match event.kind {
            wolfos::EV_KEY => {
                let (key, _) = virtual_key(&event);
                set_key(&mut input.keys_now, key, event.down);
            }
            wolfos::EV_BUTTON => {
                let key = [vk::LBUTTON, vk::RBUTTON, vk::MBUTTON][usize::from(event.code).min(2)];
                set_key(&mut input.keys_now, key, event.down);
            }
            // Only the last of several moves is of interest.
            wolfos::EV_POINTER | wolfos::EV_DRAG => {
                if let Some((_, _, last)) = input.waiting.back_mut().filter(|(w, _, e)| *w == window && (e.kind, e.code) == (event.kind, event.code)) {
                    *last = event;
                    continue;
                }
            }
            _ => {}
        }
        input.waiting.push_back((window, thread, event));
    }
    drop(input);
    thread::changed();
}
fn set_key(keys: &mut [u8; 256], key: u16, down: bool) {
    let at = &mut keys[usize::from(key) & 0xff];
    // The lowest bit turns over each time it goes down.
    if down && *at & 0x80 == 0 {
        *at ^= 1;
    }
    *at = *at & 0x7f | if down { 0x80 } else { 0 };
    let either = match key {
        0xa0 | 0xa1 => vk::SHIFT,
        0xa2 | 0xa3 => vk::CONTROL,
        0xa4 | 0xa5 => vk::MENU,
        _ => return,
    };
    let any = (0xa0..=0xa5).filter(|k| (k - 0xa0) / 2 == (key - 0xa0) / 2).any(|k| keys[usize::from(k)] & 0x80 != 0);
    keys[usize::from(either)] = if any { 0x80 } else { 0 };
}
/// Windows' number for a key, and its scan code with 0x100 for a second one.
fn virtual_key(event: &Event) -> (u16, u16) {
    static KEYS: [(u16, u16); 0x65] = [
        (0, 0), (0, 0), (0, 0), (0, 0), (0x41, 0x1e), (0x42, 0x30), (0x43, 0x2e), (0x44, 0x20), (0x45, 0x12), (0x46, 0x21), (0x47, 0x22),
        (0x48, 0x23), (0x49, 0x17), (0x4a, 0x24), (0x4b, 0x25), (0x4c, 0x26), (0x4d, 0x32), (0x4e, 0x31), (0x4f, 0x18), (0x50, 0x19),
        (0x51, 0x10), (0x52, 0x13), (0x53, 0x1f), (0x54, 0x14), (0x55, 0x16), (0x56, 0x2f), (0x57, 0x11), (0x58, 0x2d), (0x59, 0x15),
        (0x5a, 0x2c), (0x31, 2), (0x32, 3), (0x33, 4), (0x34, 5), (0x35, 6), (0x36, 7), (0x37, 8), (0x38, 9), (0x39, 10), (0x30, 11),
        (0x0d, 0x1c), (0x1b, 1), (8, 0x0e), (9, 0x0f), (0x20, 0x39), (0xbd, 0x0c), (0xbb, 0x0d), (0xdb, 0x1a), (0xdd, 0x1b), (0xdc, 0x2b),
        (0xdc, 0x2b), (0xba, 0x27), (0xde, 0x28), (0xc0, 0x29), (0xbc, 0x33), (0xbe, 0x34), (0xbf, 0x35), (0x14, 0x3a), (0x70, 0x3b),
        (0x71, 0x3c), (0x72, 0x3d), (0x73, 0x3e), (0x74, 0x3f), (0x75, 0x40), (0x76, 0x41), (0x77, 0x42), (0x78, 0x43), (0x79, 0x44),
        (0x7a, 0x57), (0x7b, 0x58), (0x2c, 0x137), (0x91, 0x46), (0x13, 0x45), (0x2d, 0x152), (0x24, 0x147), (0x21, 0x149), (0x2e, 0x153),
        (0x23, 0x14f), (0x22, 0x151), (0x27, 0x14d), (0x25, 0x14b), (0x28, 0x150), (0x26, 0x148), (0x90, 0x145), (0x6f, 0x135),
        (0x6a, 0x37), (0x6d, 0x4a), (0x6b, 0x4e), (0x0d, 0x11c), (0x61, 0x4f), (0x62, 0x50), (0x63, 0x51), (0x64, 0x4b), (0x65, 0x4c),
        (0x66, 0x4d), (0x67, 0x47), (0x68, 0x48), (0x69, 0x49), (0x60, 0x52), (0x6e, 0x53), (0xe2, 0x56),
    ];
    match event.code {
        0 => (vk::PACKET, 0),
        0x65 => (0x5d, 0x15d),
        code @ 0xe0..=0xe7 => [(0xa2, 0x1d), (0xa0, 0x2a), (0xa4, 0x38), (0x5b, 0x15b), (0xa3, 0x11d), (0xa1, 0x136), (0xa5, 0x138), (0x5c, 0x15c)][usize::from(code) - 0xe0],
        code => {
            let (key, scan) = KEYS.get(usize::from(code)).copied().unwrap_or((0, 0));
            // Where the letters are is the keyboard's to say.
            let letter = if event.text_len == 1 { event.text[0].to_ascii_uppercase() } else { 0 };
            (if letter.is_ascii_uppercase() && (0x41..=0x5a).contains(&key) { letter.into() } else { key }, scan)
        }
    }
}
/// The key's place and name by its number.
pub fn scan_of(key: u32) -> u32 {
    let find = |event: Event| virtual_key(&event);
    (1..0xe8u16).map(|code| find(Event { code, ..Event::default() })).find(|(k, _)| u32::from(*k) == key).map_or(0, |(_, scan)| u32::from(scan))
}
pub fn key_of(scan: u32) -> u32 {
    let find = |event: Event| virtual_key(&event);
    (4..0xe8u16).map(|code| find(Event { code, ..Event::default() })).find(|(_, s)| u32::from(*s) & 0xff == scan & 0xff && *s != 0).map_or(0, |(k, _)| u32::from(k))
}
fn down(key: u16) -> bool {
    INPUT.get().keys[usize::from(key)] & 0x80 != 0
}
/// MK_*
fn held() -> Word {
    let keys = INPUT.get().keys;
    [(vk::LBUTTON, 1), (vk::RBUTTON, 2), (vk::SHIFT, 4), (vk::CONTROL, 8), (vk::MBUTTON, 0x10)].iter().filter(|(k, _)| keys[usize::from(*k)] & 0x80 != 0).map(|(_, b)| b).sum()
}

/// Turn one thing the person did into messages for the running thread. False
/// if there is none.
fn translate() -> bool {
    let me = thread::id();
    let next = {
        let mut input = INPUT.get();
        let at = input.waiting.iter().position(|(_, thread, _)| *thread == me);
        at.and_then(|at| input.waiting.remove(at))
    };
    let Some((top, _, event)) = next else { return false };
    let at = window::from_picture(top, (event.x.into(), event.y.into()));
    match event.kind {
        wolfos::EV_KEY => key(top, event),
        wolfos::EV_POINTER => {
            INPUT.get().pointer = at;
            pointer(top, at, wm::MOUSEMOVE, held());
        }
        wolfos::EV_BUTTON => {
            {
                let mut input = INPUT.get();
                input.pointer = at;
                set_key(&mut input.keys, [vk::LBUTTON, vk::RBUTTON, vk::MBUTTON][usize::from(event.code).min(2)], event.down);
            }
            button(top, at, event);
        }
        wolfos::EV_WHEEL => {
            INPUT.get().pointer = at;
            let over = window::at_point(top, at, true);
            let turned = (-i32::from(event.wheel()) * 120).clamp(-32760, 32760);
            if over != 0 {
                put_message(over, wm::MOUSEWHEEL, held() | Word::from(turned as u16) << 16, pair(at.0, at.1));
            }
        }
        wolfos::EV_DRAG => {
            INPUT.get().pointer = at;
            if let Some(how) = event.dragged() {
                crate::ole::dragged(top, how, at);
            }
        }
        wolfos::EV_CLOSE => {
            // As over its title: not while another window is before it.
            if window::is_enabled(top) != 0 {
                put_message(top, wm::SYSCOMMAND, 0xf060, 0);
            }
        }
        wolfos::EV_RESIZE => {
            send(top, 0x231, 0, 0);
            window::resized(top, event.x.into(), event.y.into());
            send(top, 0x232, 0, 0);
        }
        wolfos::EV_FOCUS => {
            let inside = active() != 0 && (active() == top || window::with(active(), |w| w.owner) == Some(top) || window::is_enabled(top) == 0);
            if event.down {
                if !inside {
                    activate(top, 1);
                }
            } else if active() == top || !event.down && window::shown_in(active()) == top {
                activate(0, 0);
                let mut input = INPUT.get();
                (input.keys, input.keys_now) = ([0; 256], [0; 256]);
            }
        }
        _ => {}
    }
    true
}
pub fn put_message(window: Word, what: u32, w: Word, l: Long) {
    let at = INPUT.get().pointer;
    queue(thread::id(), |q| q.posted.push_back(Message { window, what, w, l, time: time(), at }));
}
fn key(top: Word, event: Event) {
    let (key, scan) = virtual_key(&event);
    if key == 0 {
        return;
    }
    let pastes;
    let (before, alt) = {
        let mut input = INPUT.get();
        let before = input.keys[usize::from(key)] & 0x80 != 0;
        // Alt is down in its own message, too.
        let alt = input.keys[usize::from(vk::MENU)] & 0x80 != 0 || matches!(key, 0xa4 | 0xa5);
        if key != vk::PACKET {
            set_key(&mut input.keys, key, event.down);
        }
        let control = input.keys[usize::from(vk::CONTROL)] & 0x80 != 0;
        let shift = input.keys[usize::from(vk::SHIFT)] & 0x80 != 0;
        pastes = event.down && (control && key == u16::from(b'V') || shift && key == vk::INSERT);
        (before, alt && (!control || matches!(key, 0xa4 | 0xa5)))
    };
    if pastes {
        crate::user::ask_desktop(top);
    }
    let target = focused();
    // Without a window for the keys they are the active one's, as commands.
    let (target, system) = if target != 0 { (target, alt) } else { (active(), true) };
    let target = if target != 0 { target } else { top };
    if window::is_enabled(target) == 0 {
        return;
    }
    let l = 1 | Long::from(scan & 0xff) << 16 | Long::from(scan >> 8) << 24 | Long::from(alt) << 29 | Long::from(before) << 30 | Long::from(!event.down) << 31;
    let l = Long::from(l as i32);
    let shown = match key {
        0xa0 | 0xa1 => vk::SHIFT,
        0xa2 | 0xa3 => vk::CONTROL,
        0xa4 | 0xa5 => vk::MENU,
        _ => key,
    };
    if hook(2, 0, shown.into(), l).unwrap_or(0) != 0 {
        return;
    }
    let what = match (system, event.down) {
        (false, true) => wm::KEYDOWN,
        (false, false) => wm::KEYUP,
        (true, true) => wm::SYSKEYDOWN,
        (true, false) => wm::SYSKEYUP,
    };
    if event.down {
        let text = writes(key, &event);
        queue(thread::id(), |q| {
            q.wrote = (key, text.clone());
            q.writes = text;
        });
    }
    put_message(target, what, shown.into(), l);
}
/// The characters a key writes.
fn writes(key: u16, event: &Event) -> Vec<u16> {
    let (control, alt) = (down(vk::CONTROL), down(vk::MENU));
    let text = core::str::from_utf8(&event.text[..usize::from(event.text_len).min(4)]).unwrap_or("");
    // It comes as terminals want it: a letter with Alt after an escape, and
    // the keys that write nothing, such as Shift+Home, as a sequence.
    let text = text.strip_prefix('\u{1b}').filter(|rest| rest.chars().count() == 1).unwrap_or(text);
    match key {
        vk::BACK => return vec![if control { 0x7f } else { 8 }],
        vk::TAB if !control => return vec![9],
        vk::RETURN => return vec![if control { 10 } else { 13 }],
        vk::ESCAPE => return vec![27],
        vk::SPACE if !control => return vec![32],
        0x41..=0x5a if control && !alt => return vec![key - 0x40],
        _ => {}
    }
    if text.chars().any(char::is_control) { Vec::new() } else { text.encode_utf16().collect() }
}
/// The window a point of the screen is given to, and what of it is there.
fn target(top: Word, at: Point) -> (Word, Long) {
    let mut window = window::at_point(top, at, true);
    loop {
        if window == 0 || window::style(window) & ws::DISABLED != 0 {
            return (0, 0);
        }
        let hit = send(window, wm::NCHITTEST, 0, pair(at.0, at.1));
        // HTTRANSPARENT: what is behind it.
        if hit != -1 {
            return (window, hit);
        }
        window = window::with(window, |w| w.parent).unwrap_or(0);
    }
}
fn pointer(top: Word, at: Point, what: u32, w: Word) {
    let captured = captured();
    if captured != 0 {
        let inside = window::screen_to_client(captured, at);
        put_message(captured, what, w, pair(inside.0, inside.1));
        return;
    }
    let (window, hit) = target(top, at);
    let leaves = INPUT.get().leaves;
    if leaves != 0 && (leaves != window || hit != 1) {
        INPUT.get().leaves = 0;
        put_message(leaves, wm::MOUSELEAVE, 0, 0);
    }
    if window == 0 {
        return;
    }
    // MOUSEHOOKSTRUCT
    #[repr(C)]
    struct Told(Point, Word, u32, Word);
    let told = Told(at, window, hit as u32, 0);
    if hook(7, 0, what.into(), &raw const told as Long).unwrap_or(0) != 0 {
        return;
    }
    send(window, wm::SETCURSOR, window, hit & 0xffff | (what as Long) << 16);
    if hit == 1 {
        let inside = window::screen_to_client(window, at);
        put_message(window, what, w, pair(inside.0, inside.1));
    } else {
        put_message(window, what - wm::MOUSEMOVE + wm::NCMOUSEMOVE, hit as Word, pair(at.0, at.1));
    }
}
fn button(top: Word, at: Point, event: Event) {
    let n = u32::from(event.code).min(2);
    let mut what = wm::LBUTTONDOWN + n * 3 + u32::from(!event.down);
    if event.down && captured() == 0 {
        let (window, hit) = target(top, at);
        if window == 0 {
            return;
        }
        let outer = window::all().outermost(window);
        // MA_NOACTIVATE 3, and those that also keep the click: 2 and 4.
        let wants = send(window, wm::MOUSEACTIVATE, outer, hit & 0xffff | (what as Long) << 16);
        if wants == 1 || wants == 2 {
            activate(outer, 2);
        }
        if wants == 2 || wants == 4 {
            return;
        }
        let mut child = window;
        while let Some(parent) = window::with(child, |w| if w.style & ws::CHILD != 0 && w.ex & ws::EX_NOPARENTNOTIFY == 0 { w.parent } else { 0 }).filter(|&p| p != 0) {
            let inside = window::screen_to_client(parent, at);
            send(parent, wm::PARENTNOTIFY, what.into(), pair(inside.0, inside.1));
            child = parent;
        }
        let now = wolfos::ticks();
        let mut input = INPUT.get();
        let (last, kind, when, place) = input.click;
        let again = last == window && kind == what && now <= when + 50 && (at.0 - place.0).abs() <= 2 && (at.1 - place.1).abs() <= 2;
        input.click = if again { (0, 0, 0, (0, 0)) } else { (window, what, now, at) };
        drop(input);
        let doubles = {
            let class = window::with(window, |w| w.class).unwrap_or(0);
            window::all().classes[class].style & 8 != 0
        };
        if again && (doubles || hit != 1) {
            what += 2;
        }
    }
    pointer(top, at, what, held());
}

// Taking messages out.

fn wanted(m: &Message, window: Word, first: u32, last: u32) -> bool {
    let window_fits = match window {
        0 => true,
        // Only those for no window.
        Word::MAX => m.window == 0,
        w => m.window == w || window::is_child(w, m.window) != 0,
    };
    window_fits && (first == 0 && last == 0 || (first..=last).contains(&m.what))
}
fn take(window: Word, first: u32, last: u32, remove: bool) -> Option<Message> {
    let me = thread::id();
    answer_sent();
    let fits = |what: u32| first == 0 && last == 0 || (first..=last).contains(&what);
    loop {
        let list: Vec<Message> = queue(me, |q| q.posted.iter().copied().collect());
        if let Some(at) = list.iter().position(|m| wanted(m, window, first, last)) {
            if remove {
                queue(me, |q| q.posted.remove(at));
            }
            return Some(list[at]);
        }
        if let Some(code) = queue(me, |q| if remove { q.quit.take() } else { q.quit }) {
            return Some(Message { what: wm::QUIT, w: code.into(), time: time(), ..Message::default() });
        }
        pull();
        if !translate() {
            break;
        }
        answer_sent();
    }
    if fits(wm::PAINT) {
        while let Some(window) = window::to_paint(me, if window == Word::MAX { 0 } else { window }) {
            if window::paint_frame(window) {
                return Some(Message { window, what: wm::PAINT, time: time(), ..Message::default() });
            }
        }
    }
    if fits(wm::TIMER) {
        let now = wolfos::ticks();
        return queue(me, |q| {
            let timer = q.timers.iter_mut().filter(|t| t.due <= now && (window == 0 || t.window == window)).min_by_key(|t| t.due)?;
            if remove {
                timer.due = now + u64::from(timer.every);
            }
            Some(Message { window: timer.window, what: wm::TIMER, w: timer.id, l: timer.call as Long, time: time(), ..Message::default() })
        });
    }
    None
}
fn taken(m: &mut Message, remove: bool) {
    if m.at == (0, 0) {
        m.at = INPUT.get().pointer;
    }
    hook(3, 0, Word::from(remove), &raw mut *m as Long);
    queue(thread::id(), |q| q.last = (m.at, m.time));
}
/// The next message, however long that takes.
pub fn next_message(window: Word, first: u32, last: u32) -> Message {
    let me = thread::id();
    loop {
        let due = queue(me, |q| q.timers.iter().map(|t| t.due).min()).unwrap_or(FOREVER);
        if let Some(m) = thread::wait(due, || take(window, first, last, true)) {
            return m;
        }
    }
}
fn get_message(to: *mut Message, window: Word, first: u32, last: u32, wide: bool) -> i32 {
    if window != 0 && window != Word::MAX && window::is_window(window) == 0 {
        set_error(1400);
        return -1;
    }
    let mut m = next_message(window, first, last);
    as_bytes(&mut m, wide);
    taken(&mut m, true);
    put(to, m);
    (m.what != wm::QUIT).into()
}
/// Someone who takes bytes gets a character beyond ASCII one by one.
fn as_bytes(m: &mut Message, wide: bool) {
    const BYTE: Word = 1 << 31;
    if m.w & BYTE != 0 && matches!(m.what, wm::CHAR | wm::SYSCHAR) {
        m.w &= 0xff;
        return;
    }
    if wide || !matches!(m.what, wm::CHAR | wm::SYSCHAR) || m.w < 0x80 {
        return;
    }
    let bytes = String::from_utf16_lossy(&[m.w as u16]).into_bytes();
    m.w = bytes[0].into();
    let rest = *m;
    queue(thread::id(), |q| {
        for &byte in bytes[1..].iter().rev() {
            q.posted.push_front(Message { w: Word::from(byte) | BYTE, ..rest });
        }
    });
}
pub extern "win64" fn get_message_a(to: *mut Message, window: Word, first: u32, last: u32) -> i32 {
    get_message(to, window, first, last, false)
}
pub extern "win64" fn get_message_w(to: *mut Message, window: Word, first: u32, last: u32) -> i32 {
    get_message(to, window, first, last, true)
}
fn peek(to: *mut Message, window: Word, first: u32, last: u32, flags: u32, wide: bool) -> u32 {
    let remove = flags & 1 != 0;
    crate::process::pump();
    let Some(mut m) = take(window, first, last, remove) else {
        // Who only looks still lets the others run.
        thread::give_turn();
        return 0;
    };
    if remove {
        as_bytes(&mut m, wide);
    }
    taken(&mut m, remove);
    put(to, m);
    1
}
pub extern "win64" fn peek_message_a(to: *mut Message, window: Word, first: u32, last: u32, flags: u32) -> u32 {
    peek(to, window, first, last, flags, false)
}
pub extern "win64" fn peek_message_w(to: *mut Message, window: Word, first: u32, last: u32, flags: u32) -> u32 {
    peek(to, window, first, last, flags, true)
}
pub extern "win64" fn wait_message() -> u32 {
    let me = thread::id();
    let due = queue(me, |q| q.timers.iter().map(|t| t.due).min()).unwrap_or(FOREVER);
    thread::wait(due, || take(0, 0, 0, false).map(|_| ()));
    1
}
/// QS_*: whether something waits.
pub fn something() -> bool {
    let me = thread::id();
    pull();
    let now = wolfos::ticks();
    let queued = queue(me, |q| !q.posted.is_empty() || !q.sent.is_empty() || q.quit.is_some() || q.timers.iter().any(|t| t.due <= now));
    queued || INPUT.get().waiting.iter().any(|(_, thread, _)| *thread == me) || window::to_paint(me, 0).is_some()
}
pub extern "win64" fn queue_status(_flags: u32) -> u32 {
    if something() { 0x4ff_04ff & 0xff_00ff } else { 0 }
}
pub extern "win64" fn input_state() -> u32 {
    pull();
    let me = thread::id();
    INPUT.get().waiting.iter().any(|(_, thread, e)| *thread == me && matches!(e.kind, wolfos::EV_KEY | wolfos::EV_BUTTON)).into()
}
/// Wait for one of the handles, or for a message.
pub extern "win64" fn wait_with_messages(count: u32, handles: *const Word, all: u32, milliseconds: u32, _wake: u32) -> u32 {
    let list: Vec<_> = (0..count as usize).filter_map(|n| crate::object::get(get(handles.wrapping_add(n)))).collect();
    if list.len() != count as usize {
        set_error(INVALID_HANDLE);
        return u32::MAX;
    }
    let me = thread::id();
    let until = thread::after(milliseconds);
    loop {
        let due = queue(me, |q| q.timers.iter().map(|t| t.due).min()).unwrap_or(FOREVER).min(until);
        let found = thread::wait(due, || {
            if all != 0 {
                if count != 0 && list.iter().all(|o| o.ready(false).is_some()) {
                    list.iter().for_each(|o| {
                        o.ready(true);
                    });
                    return Some(0);
                }
            } else if let Some(n) = list.iter().position(|o| o.ready(true).is_some()) {
                return Some(n as u32);
            }
            something().then_some(count)
        });
        match found {
            Some(n) => return n,
            // WAIT_TIMEOUT
            None if wolfos::ticks() >= until => return 258,
            None => {}
        }
    }
}
pub extern "win64" fn wait_with_messages_ex(count: u32, handles: *const Word, milliseconds: u32, wake: u32, flags: u32) -> u32 {
    wait_with_messages(count, handles, flags & 1, milliseconds, wake)
}
/// What a key wrote, if it was the last one.
pub fn written(key: u16) -> Option<Vec<u16>> {
    queue(thread::id(), |q| (q.wrote.0 == key && key != 0).then(|| q.wrote.1.clone()))
}
pub extern "win64" fn translate_message(m: *const Message) -> u32 {
    let m = get(m);
    let what = match m.what {
        wm::KEYDOWN => wm::CHAR,
        wm::SYSKEYDOWN => wm::SYSCHAR,
        wm::KEYUP | wm::SYSKEYUP => return 1,
        _ => return 0,
    };
    queue(thread::id(), |q| {
        let text = mem::take(&mut q.writes);
        for unit in text.into_iter().rev() {
            q.posted.push_front(Message { what, w: unit.into(), ..m });
        }
    });
    1
}
fn dispatch(m: &Message, wide: bool) -> Long {
    if m.what == wm::TIMER && m.l != 0 {
        // SAFETY: the program said that this is a function of this kind.
        let call: extern "win64" fn(Word, u32, Word, u32) = unsafe { mem::transmute(m.l) };
        call(m.window, m.what, m.w, time());
        return 0;
    }
    if m.window == 0 {
        return 0;
    }
    if matches!(m.what, wm::MOUSEMOVE..=0x209 | wm::MOUSELEAVE) {
        crate::common::pointer_moved(m.window, m.what, m.l);
    }
    let answer = send_as(m.window, m.what, m.w, m.l, wide);
    if m.what == wm::PAINT {
        // One that does not paint would be asked forever, as on Windows; what
        // was drawn until now is still shown.
        window::show_soon();
    }
    answer
}
pub extern "win64" fn dispatch_a(m: *const Message) -> Long {
    dispatch(&get(m), false)
}
pub extern "win64" fn dispatch_w(m: *const Message) -> Long {
    dispatch(&get(m), true)
}
pub fn dispatch_own(m: &Message) {
    translate_message(m);
    dispatch(m, true);
}
/// Give every message of the person's to `each` until it says that it is over;
/// the others go their way. What quits the program stays for its own loop.
pub fn modal(mut each: impl FnMut(&Message) -> bool) {
    loop {
        let m = next_message(0, 0, 0);
        match m.what {
            wm::QUIT => {
                post_quit(m.w as u32);
                return;
            }
            wm::KEYDOWN..=wm::SYSCHAR | wm::MOUSEMOVE..=0x20e | wm::NCMOUSEMOVE..=0xa9 => {
                if m.what == wm::KEYDOWN || m.what == wm::SYSKEYDOWN {
                    translate_message(&m);
                }
                if !each(&m) {
                    // The letter of the key that ended it is for nobody else.
                    if m.what == wm::KEYDOWN || m.what == wm::SYSKEYDOWN {
                        queue(thread::id(), |q| while q.posted.pop_front_if(|m| matches!(m.what, wm::CHAR | wm::SYSCHAR)).is_some() {});
                    }
                    return;
                }
            }
            _ => {
                dispatch(&m, true);
            }
        }
    }
}
/// The person moves a window that is drawn in another by its title.
pub fn drag(window: Word, from: Point) {
    let place = window::place_of(window);
    set_capture(window);
    modal(|m| {
        if captured() != window || matches!(m.what, wm::LBUTTONUP | wm::RBUTTONDOWN) {
            return false;
        }
        if m.what == wm::MOUSEMOVE {
            let by = (m.at.0 - from.0, m.at.1 - from.1);
            window::set_place(window, 0, place.left + by.0, place.top + by.1, 0, 0, window::NOSIZE | window::NOZORDER | window::NOACTIVATE);
        }
        true
    });
    release_capture();
}
/// Pull a window's edge (HTLEFT 10 to HTBOTTOMRIGHT 17) until the button is let go.
pub fn stretch(window: Word, from: Point, edge: Word) {
    let place = window::place_of(window);
    let (left, right) = (matches!(edge, 10 | 13 | 16), matches!(edge, 11 | 14 | 17));
    let (top, bottom) = (matches!(edge, 12..=14), matches!(edge, 15..=17));
    let corner = window::with(window, |w| (w.place.left - place.left, w.place.top - place.top)).unwrap_or((0, 0));
    set_capture(window);
    modal(|m| {
        if captured() != window || matches!(m.what, wm::LBUTTONUP | wm::RBUTTONDOWN) {
            return false;
        }
        if m.what == wm::MOUSEMOVE {
            const LEAST: i32 = 60;
            let by = (m.at.0 - from.0, m.at.1 - from.1);
            let mut p = place;
            if left { p.left = (p.left + by.0).min(p.right - LEAST) }
            if right { p.right = (p.right + by.0).max(p.left + LEAST) }
            if top { p.top = (p.top + by.1).min(p.bottom - LEAST) }
            if bottom { p.bottom = (p.bottom + by.1).max(p.top + LEAST) }
            window::set_place(window, 0, p.left + corner.0, p.top + corner.1, p.width(), p.height(), window::NOZORDER | window::NOACTIVATE);
        }
        true
    });
    release_capture();
}
pub extern "win64" fn message_time() -> i32 {
    queue(thread::id(), |q| q.last.1) as i32
}
pub extern "win64" fn message_pos() -> u32 {
    let at = queue(thread::id(), |q| q.last.0);
    pair(at.0, at.1) as u32
}
pub extern "win64" fn cursor_pos(to: *mut Point) -> u32 {
    put(to, INPUT.get().pointer);
    1
}
pub extern "win64" fn key_state(key: u32) -> i16 {
    let state = INPUT.get().keys[key as usize & 0xff];
    i16::from(state & 1) | if state & 0x80 != 0 { -128 } else { 0 }
}
pub extern "win64" fn async_key_state(key: u32) -> i16 {
    pull();
    if INPUT.get().keys_now[key as usize & 0xff] & 0x80 != 0 { i16::MIN } else { 0 }
}
pub extern "win64" fn keyboard_state(to: *mut u8) -> u32 {
    crate::raw::room(to, 256).copy_from_slice(&INPUT.get().keys);
    1
}
pub extern "win64" fn set_keyboard_state(from: *const u8) -> u32 {
    INPUT.get().keys.copy_from_slice(crate::raw::bytes(from, 256));
    1
}
/// TRACKMOUSEEVENT: 2 leave, 0x80000000 not any more, 0x40000000 ask.
/// TRACKMOUSEEVENT
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Track {
    pub size: u32,
    pub flags: u32,
    pub window: Word,
    pub time: u32,
}
as_large!(Track: 16, 24);
pub extern "win64" fn track_mouse(at: *mut Track) -> u32 {
    let track = get(at);
    let (flags, window) = (track.flags, track.window);
    let mut input = INPUT.get();
    if flags & 0x4000_0000 != 0 {
        put(at, Track { flags: if input.leaves != 0 { 2 } else { 0 }, window: input.leaves, ..track });
        return 1;
    }
    // Hovering is not watched here.
    if flags & 1 != 0 {
        drop(input);
        set_error(INVALID_PARAMETER);
        return 0;
    }
    if flags & 0x8000_0000 != 0 {
        if input.leaves == window {
            input.leaves = 0;
        }
    } else if flags & 2 != 0 {
        input.leaves = window;
    }
    1
}

// Timers.

pub extern "win64" fn set_timer(window: Word, id: Word, milliseconds: u32, call: Word) -> Word {
    let owner = if window == 0 { thread::id() } else { window::with(window, |w| w.thread).unwrap_or(0) };
    if owner == 0 {
        set_error(1400);
        return 0;
    }
    let every = Word::from(milliseconds.clamp(10, i32::MAX as u32)).div_ceil(10);
    let id = queue(owner, |q| {
        let known = q.timers.iter().position(|t| t.window == window && t.id == id);
        // Without a window it gets a number of its own.
        let id = if window == 0 && known.is_none() { q.timers.iter().map(|t| t.id).max().unwrap_or(0).max(0x7f00) + 1 } else { id };
        if let Some(n) = known {
            q.timers.remove(n);
        }
        q.timers.push(Timer { window, id, every, due: wolfos::ticks() + u64::from(every), call });
        id
    });
    thread::changed();
    if window == 0 { id } else { id.max(1) }
}
pub extern "win64" fn kill_timer(window: Word, id: Word) -> u32 {
    let owner = if window == 0 { thread::id() } else { window::with(window, |w| w.thread).unwrap_or(0) };
    queue(owner, |q| {
        let before = q.timers.len();
        q.timers.retain(|t| t.window != window || t.id != id);
        q.posted.retain(|m| m.what != wm::TIMER || m.window != window || m.w != id);
        q.timers.len() != before
    }).into()
}
/// Where the double click is counted, in the program's own terms.
pub extern "win64" fn double_click_time() -> u32 {
    500
}
pub fn thread_ended(id: u32) {
    let mut input = INPUT.get();
    input.queues.retain(|q| q.thread != id);
    input.hooks.retain(|h| h.thread != id || h.thread == 0);
}
/// Where the pointer is on the screen.
pub fn next_place() -> Point {
    INPUT.get().pointer
}
pub fn beep() {
    user::message_beep(0);
}
pub fn screen() -> Place {
    Place::new(0, 0, gdi::screen().0, gdi::screen().1)
}
