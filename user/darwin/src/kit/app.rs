//! `NSApplication`: what comes from outside and goes to windows, one after the
//! other; actions, and windows one has to answer.

use alloc::{collections::VecDeque, vec::Vec};
use core::{
    ptr::null_mut,
    sync::atomic::{AtomicPtr, Ordering::Relaxed},
};

use super::{
    Main,
    event::{self, flag, flags, kind},
    view, window,
};
use crate::{
    found::{Held, dates, list, note, perform, run, text},
    objc::{self, Id, Own, Sel, does, sel, send},
    way::{Desk, Happens},
};
use wolfos_cocoa::{keys, shape::Point};

/// How long two clicks may be apart to be one.
pub const DOUBLE: f64 = 0.5;

pub struct State {
    events: VecDeque<usize>,
    /// The one in front first.
    windows: Vec<Id>,
    pub key: Id,
    pub under: Id,
    pub at: Point,
    pub held: u32,
    pub buttons: usize,
    last_click: (f64, Point, usize, usize),
    /// A key that is held, and when it writes again.
    repeats: Option<(u32, u32, f64)>,
    running: bool,
    stopped: bool,
    launched: bool,
    quits: bool,
    modal: Vec<(Id, Option<i64>)>,
    numbers: i64,
    /// Views that move by themselves, and when they last did.
    moving: (Vec<usize>, f64),
}
static STATE: Main<State> = Main::new(State {
    events: VecDeque::new(),
    windows: Vec::new(),
    key: null_mut(),
    under: null_mut(),
    at: Point { x: 0., y: 0. },
    held: 0,
    buttons: 0,
    last_click: (0., Point { x: 0., y: 0. }, 0, 0),
    repeats: None,
    running: false,
    stopped: false,
    launched: false,
    quits: false,
    modal: Vec::new(),
    numbers: 0,
    moving: (Vec::new(), 0.),
});
pub fn state() -> core::cell::RefMut<'static, State> {
    STATE.get()
}
static DESK: Main<Option<Desk>> = Main::new(None);
/// Tell the window server something. Without one there are no windows.
pub fn desk<T>(what: impl FnOnce(&mut Desk) -> T) -> Option<T> {
    let mut desk = DESK.get();
    if desk.is_none() {
        let new = Desk::connect();
        if let Some(new) = &new {
            run::listen(run::Source { file: new.socket, take });
        } else {
            crate::stop("there is no window server here");
        }
        *desk = new;
    }
    desk.as_mut().map(what)
}
/// What came from the server; it is understood when the program asks for it.
fn take() -> bool {
    DESK.get().as_mut().is_some_and(Desk::listen)
}

static APP: AtomicPtr<u8> = AtomicPtr::new(null_mut());
static MENU: Main<Option<Held>> = Main::new(None);
static DELEGATE: Main<Id> = Main::new(null_mut());

/// The address of the program's `NSApp`.
pub fn place() -> *const () {
    (&raw const APP).cast()
}
pub fn shared() -> Id {
    APP.load(Relaxed)
}

pub const CLASSES: &[Own] = &[
    Own { name: "NSApplication", parent: "NSResponder", keeps: None, does: does! {
        "init" init; "run" run_all; "stop:" stop; "terminate:" terminate; "finishLaunching" launch; "isRunning" is_running; "nextEventMatchingMask:untilDate:inMode:dequeue:" next_event;
        "postEvent:atStart:" post; "sendEvent:" send_event; "sendAction:to:from:" action; "targetForAction:to:from:" target; "targetForAction:" target_plain; "updateWindows" update;
        "currentEvent" super::nil; "discardEventsMatchingMask:beforeEvent:" discard;
        "delegate" delegate; "setDelegate:" set_delegate; "mainMenu" menu; "setMainMenu:" set_menu; "servicesMenu" super::nil; "setServicesMenu:" super::ignored; "windowsMenu" super::nil;
        "setWindowsMenu:" super::ignored; "helpMenu" super::nil; "setHelpMenu:" super::ignored; "setAppleMenu:" super::ignored;
        "windows" windows; "orderedWindows" windows; "keyWindow" key; "mainWindow" key; "windowWithWindowNumber:" with_number; "modalWindow" modal;
        "runModalForWindow:" run_modal; "stopModal" stop_modal; "stopModalWithCode:" stop_modal_with; "abortModal" abort_modal;
        "beginSheet:modalForWindow:modalDelegate:didEndSelector:contextInfo:" no_sheet;
        "setActivationPolicy:" set_policy; "activationPolicy" policy; "activateIgnoringOtherApps:" super::ignored; "activate" crate::block::nothing; "isActive" is_active; "isHidden" super::no;
        "hide:" super::ignored; "unhide:" super::ignored; "hideOtherApplications:" super::ignored; "unhideAllApplications:" super::ignored; "nextResponder" super::nil;
        "arrangeInFront:" super::ignored; "applicationIconImage" super::nil; "setApplicationIconImage:" super::ignored; "presentationOptions" policy; "tryToPerform:with:" attempt;
        "orderFrontStandardAboutPanel:" super::panels::about; "orderFrontColorPanel:" super::panels::show_colours;
    }, class_does: does! { "sharedApplication" shared_app; } },
];

extern "C" fn init(object: Id, _: Sel) -> Id {
    if APP.load(Relaxed).is_null() {
        APP.store(object, Relaxed);
    }
    object
}
extern "C" fn shared_app(class: Id, _: Sel) -> Id {
    if shared().is_null() {
        let new = send!(send!(class, "alloc"), "init");
        APP.store(new, Relaxed);
    }
    shared()
}
pub fn uptime() -> f64 {
    let mut at = [0i64; 2];
    let _ = crate::sys::sys!(228, 1, at.as_mut_ptr());
    at[0] as f64 + at[1] as f64 / 1e9
}

// Windows.

pub fn add_window(window: Id) -> i64 {
    let mut state = state();
    state.windows.push(window);
    state.numbers += 1;
    state.numbers
}
pub fn remove_window(window: Id) {
    lost_window(window);
    state().windows.retain(|&one| one != window);
}
pub fn all_windows() -> Vec<Id> {
    state().windows.clone()
}
fn shown() -> Vec<Id> {
    all_windows().into_iter().filter(|&one| window::of(one).shown.get() != 0).collect()
}
pub fn window_by(number: i64) -> Id {
    all_windows().into_iter().find(|&one| send!(one, "windowNumber"; i64) == number).unwrap_or(null_mut())
}
fn of_server(id: u32) -> Id {
    if id == 0 { null_mut() } else { all_windows().into_iter().find(|&one| window::of(one).shown.get() == id).unwrap_or(null_mut()) }
}
pub fn in_front(window: Id) {
    let mut state = state();
    state.windows.retain(|&one| one != window);
    state.windows.insert(0, window);
}
/// It is seen no more.
pub fn lost_window(window: Id) {
    let mut state = state();
    if state.under == window {
        state.under = null_mut();
        state.buttons = 0;
    }
    let was = state.key == window;
    if was {
        state.key = null_mut();
        state.repeats = None;
    }
    drop(state);
    if was {
        send!(window, "resignKeyWindow"; ());
    }
}
pub fn set_key(window: Id) {
    let before = core::mem::replace(&mut state().key, window);
    if before == window {
        return;
    }
    if !before.is_null() {
        send!(before, "resignKeyWindow"; ());
    }
    if !window.is_null() {
        in_front(window);
        send!(window, "becomeKeyWindow"; ());
    }
}
pub fn closed_one() {
    let delegate = *DELEGATE.get();
    if shown().is_empty() && objc::responds(delegate, sel!("applicationShouldTerminateAfterLastWindowClosed:")) && send!(delegate, "applicationShouldTerminateAfterLastWindowClosed:", shared(); bool) {
        state().quits = true;
    }
}
/// A view is drawn again and again, or no more.
pub fn moves(view: Id, on: bool) {
    let mut state = state();
    state.moving.0.retain(|&one| one != view as usize);
    if on {
        state.moving.0.push(view as usize);
    }
}
fn move_on() -> f64 {
    let mut state = state();
    if state.moving.0.is_empty() {
        return f64::INFINITY;
    }
    let now = dates::right_now();
    let next = state.moving.1 + 0.05;
    // The clock may have been set back.
    if now < next && now > next - 1. {
        return next;
    }
    state.moving.1 = now;
    let all = state.moving.0.clone();
    drop(state);
    for one in all {
        view::redraw(one as Id);
    }
    now + 0.05
}
/// A view is gone: nothing here has it but by its window.
pub fn forget_view(view: Id) {
    moves(view, false);
    let window = view::of(view).window.get();
    if !window.is_null() {
        window::forget(window, view);
    }
}
extern "C" fn windows(_: Id, _: Sel) -> Id {
    list::make(&all_windows())
}
extern "C" fn key(_: Id, _: Sel) -> Id {
    state().key
}
extern "C" fn with_number(_: Id, _: Sel, number: i64) -> Id {
    window_by(number)
}
extern "C" fn update(_: Id, _: Sel) {
    for one in shown() {
        window::show(one);
    }
}
extern "C" fn is_active(_: Id, _: Sel) -> bool {
    !state().key.is_null()
}
extern "C" fn set_policy(_: Id, _: Sel, _: i64) -> bool {
    true
}
extern "C" fn policy(_: Id, _: Sel) -> i64 {
    0
}

// The delegate, who is told by notes if it has a method for them.

pub fn listens(object: Id, old: Id, new: Id, notes: &[(&str, &str)]) {
    let center = note::center(null_mut(), core::ptr::null());
    for &(_, note) in notes {
        if !old.is_null() {
            send!(center, "removeObserver:name:object:", old, text::make(note), object; ());
        }
    }
    for &(does, note) in notes {
        let name = objc::name(does.as_bytes());
        if objc::responds(new, name) {
            send!(center, "addObserver:selector:name:object:", new, name, text::make(note), object; ());
        }
    }
}
const NOTES: &[(&str, &str)] = &[
    ("applicationWillFinishLaunching:", "NSApplicationWillFinishLaunchingNotification"), ("applicationDidFinishLaunching:", "NSApplicationDidFinishLaunchingNotification"),
    ("applicationDidBecomeActive:", "NSApplicationDidBecomeActiveNotification"), ("applicationDidResignActive:", "NSApplicationDidResignActiveNotification"),
    ("applicationWillTerminate:", "NSApplicationWillTerminateNotification"),
];
extern "C" fn delegate(_: Id, _: Sel) -> Id {
    *DELEGATE.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, new: Id) {
    let old = core::mem::replace(&mut *DELEGATE.get(), new);
    listens(object, old, new, NOTES);
}

// The menus.

pub fn main_menu() -> Id {
    MENU.get().as_ref().map_or(null_mut(), Held::get)
}
pub fn has_menus() -> bool {
    !main_menu().is_null()
}
extern "C" fn menu(_: Id, _: Sel) -> Id {
    main_menu()
}
extern "C" fn set_menu(_: Id, _: Sel, new: Id) {
    let old = main_menu();
    objc::autorelease(objc::retain(old));
    MENU.get().get_or_insert_default().set(new);
    for one in all_windows() {
        window::bar_changed(one);
    }
}

// Running.

extern "C" fn launch(object: Id, _: Sel) {
    if core::mem::replace(&mut state().launched, true) {
        return;
    }
    // Before anything else, so that programs without windows hear of it too.
    note::say("NSApplicationWillFinishLaunchingNotification", object);
    note::say("NSApplicationDidFinishLaunchingNotification", object);
    note::say("NSApplicationDidBecomeActiveNotification", object);
}
extern "C" fn is_running(_: Id, _: Sel) -> bool {
    state().running
}
extern "C" fn run_all(object: Id, _: Sel) {
    {
        let mut state = state();
        state.running = true;
        state.stopped = false;
    }
    objc::pooled(|| send!(object, "finishLaunching"; ()));
    while !state().stopped {
        objc::pooled(|| {
            let event = next(usize::MAX, f64::INFINITY, true);
            if !event.is_null() {
                send!(object, "sendEvent:", event; ());
            }
            send!(object, "updateWindows"; ());
        });
    }
    state().running = false;
}
extern "C" fn stop(_: Id, _: Sel, _: Id) {
    let mut state = state();
    if let Some(last) = state.modal.last_mut() {
        last.1.get_or_insert(-1000);
    } else {
        state.stopped = true;
    }
}
extern "C" fn terminate(object: Id, _: Sel, _: Id) {
    let delegate = *DELEGATE.get();
    // 0 not now, 2 it will say so later.
    if objc::responds(delegate, sel!("applicationShouldTerminate:")) && send!(delegate, "applicationShouldTerminate:", object; usize) != 1 {
        return;
    }
    note::say("NSApplicationWillTerminateNotification", object);
    crate::process::exit(0);
}
extern "C" fn post(_: Id, _: Sel, event: Id, first: bool) {
    let event = objc::retain(event) as usize;
    let mut state = state();
    if first {
        state.events.push_front(event);
    } else {
        state.events.push_back(event);
    }
}
fn push(event: Id) {
    post(null_mut(), core::ptr::null(), event, false);
}
extern "C" fn next_event(_: Id, _: Sel, mask: usize, until: Id, _: Id, takes: bool) -> Id {
    next(mask, if until.is_null() { 0. } else { dates::seconds(until) }, takes)
}
extern "C" fn discard(_: Id, _: Sel, mask: usize, _: Id) {
    let events = core::mem::take(&mut state().events);
    let (gone, stay): (Vec<_>, Vec<_>) = events.into_iter().partition(|&one| mask >> event::of(one as Id).kind.get() & 1 != 0);
    state().events.extend(stay);
    for one in gone {
        objc::release(one as Id);
    }
}
/// The next event of some kinds; what else has to be done is done meanwhile.
pub fn next(mask: usize, until: f64, takes: bool) -> Id {
    loop {
        loop {
            let happened = DESK.get().as_mut().and_then(|desk| desk.happened.pop_front());
            match happened {
                Some(one) => understand(one),
                None => break,
            }
        }
        if core::mem::take(&mut state().quits) {
            send!(shared(), "terminate:", shared(); ());
        }
        write_again();
        let found = {
            let mut state = state();
            let at = state.events.iter().position(|&one| mask >> event::of(one as Id).kind.get() & 1 != 0);
            at.and_then(|at| if takes { state.events.remove(at).map(|one| (one, true)) } else { state.events.get(at).map(|&one| (one, false)) })
        };
        if let Some((event, taken)) = found {
            return if taken { objc::autorelease(event as Id) } else { event as Id };
        }
        let when = move_on().min(state().repeats.map_or(f64::INFINITY, |one| one.2));
        for one in shown() {
            window::show(one);
        }
        let until_now = until.min(when);
        if !run::turn(until_now) && dates::right_now() >= until {
            return null_mut();
        }
    }
}
fn write_again() {
    let due = {
        let mut state = state();
        let now = dates::right_now();
        let window = state.key;
        match &mut state.repeats {
            Some(one) if one.2 <= now => {
                one.2 = now + 0.04;
                Some((window, one.0, one.1))
            }
            _ => None,
        }
    };
    if let Some((window, key, held)) = due {
        push_key(window, key, true, held, true);
    }
}
fn push_key(window: Id, key: u32, down: bool, held: u32, again: bool) {
    let new = event::new(if down { kind::KEY_DOWN } else { kind::KEY_UP });
    let event = event::of(new);
    event.window.set(window);
    event.flags.set(flags(held));
    event.again.set(again);
    event.key.set(keys::mac(key).unwrap_or(0xff));
    let writes = |held: u32| keys::named(key).or_else(|| desk(|desk| desk.map.writes(key, held)).flatten());
    // With Command a key writes what it does without.
    let plain = writes(held & (keys::held::SHIFT | keys::held::LOCK));
    let all = if held & keys::held::CONTROL != 0 { plain } else { writes(held & !(keys::held::LOGO | keys::held::ALT)) };
    let text = |ch: Option<char>| ch.map_or_else(|| text::make(""), |ch| text::make(ch.encode_utf8(&mut [0; 4])));
    event.writes.set(text(all));
    event.plain.set(text(plain));
    push(new);
}
/// The key that is held or not, for macOS' numbers.
fn held_key(before: u32, now: u32) -> u16 {
    match before ^ now {
        keys::held::SHIFT => 56,
        keys::held::LOCK => 57,
        keys::held::CONTROL => 55,
        keys::held::ALT => 58,
        keys::held::LOGO => 59,
        _ => 0,
    }
}
fn understand(one: Happens) {
    match one {
        Happens::Key { window, key, down, held } => {
            let window = of_server(window);
            if window.is_null() {
                return;
            }
            state().repeats = down.then(|| (key, held, dates::right_now() + 0.5));
            push_key(window, key, down, held, false);
        }
        Happens::Held(held) => {
            let (before, window) = {
                let mut state = state();
                state.repeats = None;
                (core::mem::replace(&mut state.held, held), state.key)
            };
            if before != held && !window.is_null() {
                let new = event::new(kind::HELD);
                event::of(new).window.set(window);
                event::of(new).flags.set(flags(held));
                event::of(new).key.set(held_key(before, held));
                push(new);
            }
        }
        Happens::Pointer { window, x, y } => {
            let window = of_server(window);
            if window.is_null() {
                return;
            }
            let at = window::from_server(window, x, y);
            let buttons = {
                let mut state = state();
                state.under = window;
                state.at = at;
                state.buttons
            };
            let kind = if buttons & 1 != 0 { kind::LEFT_DRAGGED } else if buttons & 2 != 0 { kind::RIGHT_DRAGGED } else if buttons != 0 { kind::OTHER_DRAGGED } else { kind::MOVED };
            push_mouse(kind, window, at, 0);
        }
        Happens::Leave(window) => {
            let window = of_server(window);
            if !window.is_null() && state().buttons == 0 {
                let new = event::new(kind::MOVED);
                event::of(new).window.set(window);
                window::track(window, new, None, false);
                state().under = null_mut();
            }
        }
        Happens::Button { window, button, down } => {
            let window = of_server(window);
            if window.is_null() || button > 31 {
                return;
            }
            let (at, clicks) = {
                let mut state = state();
                let bit = 1usize << button;
                state.buttons = if down { state.buttons | bit } else { state.buttons & !bit };
                let (now, at, last) = (uptime(), state.at, state.last_click);
                if down {
                    let near = libm::fabs(at.x - last.1.x) < 5. && libm::fabs(at.y - last.1.y) < 5.;
                    let count = if last.3 == button as usize && near && now - last.0 < DOUBLE { last.2 + 1 } else { 1 };
                    state.last_click = (now, at, count, button as usize);
                }
                (at, state.last_click.2)
            };
            let kind = match (button, down) {
                (0, true) => kind::LEFT_DOWN,
                (0, false) => kind::LEFT_UP,
                (1, true) => kind::RIGHT_DOWN,
                (1, false) => kind::RIGHT_UP,
                (_, true) => kind::OTHER_DOWN,
                (_, false) => kind::OTHER_UP,
            };
            push_mouse(kind, window, at, clicks);
        }
        Happens::Scroll { window, down, right } => {
            let window = of_server(window);
            if !window.is_null() {
                let at = state().at;
                let new = push_mouse(kind::SCROLL, window, at, 0);
                event::of(new).scroll.set(Point { x: -right, y: -down });
            }
        }
        Happens::Focus { window, on } => {
            let window = of_server(window);
            state().repeats = None;
            if on {
                set_key(window);
            } else if state().key == window {
                set_key(null_mut());
            }
        }
        Happens::Size { window, width, height } => {
            let window = of_server(window);
            if !window.is_null() {
                window::resize(window, wolfos_cocoa::shape::Size { width: width.into(), height: height.into() });
            }
        }
        Happens::Close(window) => {
            let window = of_server(window);
            let modal = state().modal.last().map(|one| one.0);
            if !window.is_null() && modal.is_none_or(|one| one == window) {
                objc::pooled(|| send!(window, "performClose:", window; ()));
                // On a Mac a click did it: an event after which `run` looks whether to stop.
                push(event::new(kind::SYSTEM));
            }
        }
        // What waited is still to be drawn, and `next` shows it.
        Happens::Free(_) => {}
    }
}
fn push_mouse(kind: usize, window: Id, at: Point, clicks: usize) -> Id {
    let new = event::new(kind);
    let event = event::of(new);
    event.window.set(window);
    event.at.set(at);
    event.clicks.set(clicks);
    event.flags.set(flags(state().held));
    event.button.set(match kind {
        kind::RIGHT_DOWN | kind::RIGHT_UP | kind::RIGHT_DRAGGED => 1,
        kind::OTHER_DOWN | kind::OTHER_UP | kind::OTHER_DRAGGED => 2,
        _ => 0,
    });
    // Only where it went to last matters.
    let state = state();
    if matches!(kind, kind::MOVED | kind::LEFT_DRAGGED)
        && let Some(&last) = state.events.back()
        && event::of(last as Id).kind.get() == kind
        && event::of(last as Id).window.get() == window
    {
        event::of(last as Id).at.set(at);
        return last as Id;
    }
    drop(state);
    push(new);
    new
}
/// Follow the pointer until the button is let go. Without an event it says only
/// that some time went by.
pub fn follow(mut what: impl FnMut(Id, bool)) {
    loop {
        let done = objc::pooled(|| {
            let event = next(1 << kind::LEFT_DRAGGED | 1 << kind::LEFT_UP, dates::right_now() + 0.05, true);
            if event.is_null() {
                what(event, false);
                // The window may be gone, and no letting go ever comes.
                return state().buttons & 1 == 0;
            }
            let done = event::of(event).kind.get() == kind::LEFT_UP;
            what(event, done);
            done
        });
        if done {
            return;
        }
    }
}

extern "C" fn send_event(_: Id, _: Sel, event: Id) {
    let what = event::of(event);
    let window = what.window.get();
    if window.is_null() || what.kind.get() == kind::APPLICATION {
        return;
    }
    if what.kind.get() == kind::KEY_DOWN && what.flags.get() & flag::COMMAND != 0 {
        let menu = main_menu();
        if send!(window, "performKeyEquivalent:", event; bool) || (!menu.is_null() && send!(menu, "performKeyEquivalent:", event; bool)) {
            return;
        }
    }
    send!(window, "sendEvent:", event; ());
}

// Actions: whoever knows one, the first that has the keys first.

fn who(name: Sel) -> Id {
    let key = state().key;
    let key = if key.is_null() { shown().first().copied().unwrap_or(null_mut()) } else { key };
    if !key.is_null() {
        let mut one = window::first_of(key);
        while !one.is_null() && one != shared() {
            if objc::responds(one, name) {
                return one;
            }
            one = send!(one, "nextResponder");
        }
        for one in [key, send!(key, "delegate")] {
            if objc::responds(one, name) {
                return one;
            }
        }
    }
    [shared(), *DELEGATE.get()].into_iter().find(|&one| objc::responds(one, name)).unwrap_or(null_mut())
}
extern "C" fn target(_: Id, _: Sel, name: Sel, to: Id, _: Id) -> Id {
    if to.is_null() { who(name) } else if objc::responds(to, name) { to } else { null_mut() }
}
extern "C" fn target_plain(object: Id, _: Sel, name: Sel) -> Id {
    send!(object, "targetForAction:to:from:", name, null_mut::<u8>(), null_mut::<u8>())
}
extern "C" fn action(object: Id, _: Sel, name: Sel, to: Id, from: Id) -> bool {
    if name.is_null() {
        return false;
    }
    let to = send!(object, "targetForAction:to:from:", name, to, from);
    if to.is_null() {
        return false;
    }
    objc::pooled(|| perform(to, name, name, from, null_mut()));
    true
}
extern "C" fn attempt(object: Id, _: Sel, name: Sel, with: Id) -> bool {
    let to = [object, *DELEGATE.get()].into_iter().find(|&one| objc::responds(one, name));
    if let Some(to) = to {
        perform(to, name, name, with, null_mut());
    }
    to.is_some()
}

// Windows that want an answer first.

extern "C" fn modal(_: Id, _: Sel) -> Id {
    state().modal.last().map_or(null_mut(), |one| one.0)
}
extern "C" fn run_modal(object: Id, _: Sel, window: Id) -> i64 {
    send!(window, "makeKeyAndOrderFront:", object; ());
    state().modal.push((window, None));
    let depth = state().modal.len();
    loop {
        let answer = state().modal.get(depth - 1).and_then(|one| one.1);
        if let Some(answer) = answer {
            state().modal.truncate(depth - 1);
            return answer;
        }
        if window::of(window).shown.get() == 0 {
            // Closed without one.
            state().modal.truncate(depth - 1);
            return -1000;
        }
        objc::pooled(|| {
            let event = next(usize::MAX, f64::INFINITY, true);
            let to = event::of(event).window.get();
            let kind = event::of(event).kind.get();
            // Others may be left or moved over, but not pressed.
            if to == window || to.is_null() || matches!(kind, kind::MOVED | kind::LEFT_UP | kind::RIGHT_UP | kind::OTHER_UP | kind::KEY_UP | kind::HELD) || is_panel(to) {
                send!(object, "sendEvent:", event; ());
            }
        });
    }
}
fn is_panel(window: Id) -> bool {
    objc::is_kind(window, objc::class("NSPanel"))
}
extern "C" fn stop_modal_with(_: Id, _: Sel, answer: i64) {
    if let Some(last) = state().modal.last_mut() {
        last.1 = Some(answer);
    }
    run::wake_main();
    // `next` waits for an event, so there has to be one.
    push(event::new(kind::APPLICATION));
}
extern "C" fn stop_modal(object: Id, name: Sel) {
    stop_modal_with(object, name, -1000);
}
extern "C" fn abort_modal(object: Id, name: Sel) {
    stop_modal_with(object, name, -1001);
}
extern "C" fn no_sheet(_: Id, _: Sel, _: Id, _: Id, _: Id, _: Sel, _: usize) {
    crate::found::raise("NSInternalInconsistencyException", "Sheets of the program's own are not there.");
}

extern "C" fn beep() {
    // There is no bell for programs of other systems.
}
extern "C" fn updates_off() {}
pub fn find_name(name: &str) -> Option<*const ()> {
    Some(match name {
        "_NSBeep" => beep as *const (),
        // Each window is shown at once when it is whole.
        "_NSDisableScreenUpdates" | "_NSEnableScreenUpdates" => updates_off as *const (),
        _ => return None,
    })
}
/// For what waits in a menu.
pub fn put_back(events: Vec<Id>) {
    for one in events {
        push(one);
    }
}
/// Enter, for a button that stands for it.
pub fn enter_event(window: Id) -> Id {
    let new = event::new(kind::KEY_DOWN);
    event::of(new).window.set(window);
    event::of(new).writes.set(text::make("\r"));
    event::of(new).plain.set(text::make("\r"));
    new
}
