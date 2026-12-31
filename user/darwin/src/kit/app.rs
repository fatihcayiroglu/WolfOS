//! `NSApplication`: the program, the loop that hands out what happens, and who
//! is told of it.

use alloc::vec::Vec;
use core::{
    cell::Cell,
    ptr::null_mut,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering::*},
};

use wolfos_cocoa::{keys, shape::Point};

use super::{
    Known,
    desk::{self, News},
    drag,
    event::{self, event},
    window,
};
use crate::{
    block,
    found::{self, Held, constant, dates, list, note, number, one_for_all, run, text},
    lock::Shared,
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, sel, send},
};

#[derive(Default)]
struct App {
    delegate: Known,
    menu: Held,
    event: Held,
    running: Cell<bool>,
    stopped: Cell<bool>,
    launched: Cell<bool>,
    active: Cell<bool>,
    policy: Cell<isize>,
    /// Windows that alone are worked with, and what each was ended with.
    modal: core::cell::RefCell<Vec<(usize, Option<isize>)>>,
    other_menus: [Held; 3],
}
keeps!(App);

pub const CLASSES: &[Own] = &[
    Own { name: "NSApplication", parent: "NSResponder", keeps: keeping::<App>(), does: does! {
        "run" run_all; "stop:" stop; "terminate:" terminate; "finishLaunching" launch; "nextEventMatchingMask:untilDate:inMode:dequeue:" next_event; "sendEvent:" send_event; "postEvent:atStart:" post_event;
        "currentEvent" this_event; "updateWindows" block::nothing; "discardEventsMatchingMask:beforeEvent:" discard; "delegate" delegate; "setDelegate:" set_delegate; "mainMenu" main_menu; "setMainMenu:" set_main_menu;
        "setServicesMenu:" set_menu::<0>; "servicesMenu" get_menu::<0>; "setWindowsMenu:" set_menu::<1>; "windowsMenu" get_menu::<1>; "setHelpMenu:" set_menu::<2>; "helpMenu" get_menu::<2>; "setAppleMenu:" super::view::say_no;
        "windows" windows; "orderedWindows" windows; "orderedDocuments" documents; "keyWindow" key_window; "mainWindow" key_window; "windowWithWindowNumber:" window_numbered; "isActive" is_active; "isRunning" is_running; "isHidden" super::view::no;
        "activateIgnoringOtherApps:" activate; "activate" block::nothing; "deactivate" block::nothing; "hide:" super::view::say_no; "unhide:" super::view::say_no; "unhideAllApplications:" super::view::say_no;
        "hideOtherApplications:" super::view::say_no; "setActivationPolicy:" set_policy; "activationPolicy" policy; "sendAction:to:from:" send_action; "targetForAction:" target; "targetForAction:to:from:" target_of;
        "tryToPerform:with:" attempt; "runModalForWindow:" run_modal; "stopModal" stop_modal; "stopModalWithCode:" stop_modal_with; "abortModal" abort_modal; "modalWindow" modal_window;
        "beginSheet:modalForWindow:modalDelegate:didEndSelector:contextInfo:" begin_sheet; "endSheet:" end_sheet; "endSheet:returnCode:" end_sheet_with; "beginModalSessionForWindow:" session; "runModalSession:" session_step;
        "endModalSession:" session_end; "orderFrontStandardAboutPanel:" about; "orderFrontColorPanel:" show_colours; "arrangeInFront:" super::view::say_no; "miniaturizeAll:" super::view::say_no;
        "requestUserAttention:" zero; "applicationIconImage" found::none; "setApplicationIconImage:" super::view::say_no; "dockTile" found::none; "replyToApplicationShouldTerminate:" reply; "replyToOpenOrPrint:" zero_told; "presentError:" present_it; "presentError:modalForWindow:delegate:didPresentSelector:contextInfo:" present_it_in; "willPresentError:" block::same_with; "presentationOptions" zero;
        "changeWindowsItem:title:filename:" block::nothing; "addWindowsItem:title:filename:" block::nothing; "removeWindowsItem:" super::view::say_no; "effectiveAppearance" found::none; "setAppearance:" super::view::say_no;
        "occlusionState" seen; "reportException:" report; "wolfEndUnseen:" end_unseen; "isFullKeyboardAccessEnabled" super::view::yes; "preventWindowOrdering" block::nothing;
    }, class_does: does! { "sharedApplication" shared; "load" block::nothing; "detachDrawingThread:toTarget:withObject:" block::nothing; } },
    Own { name: "NSScreen", parent: "NSObject", keeps: None, does: does! { "frame" screen; "visibleFrame" screen; "backingScaleFactor" one; "depth" depth; "userSpaceScaleFactor" one; "deviceDescription" nothing_known; "colorSpace" found::none; },
        class_does: does! { "mainScreen" main_screen; "deepestScreen" main_screen; "screens" screens; } },
    Own { name: "NSRunningApplication", parent: "NSObject", keeps: None, does: does! { "activateWithOptions:" activate_too; "localizedName" own_name; "processIdentifier" own_number; "isActive" super::view::yes; },
        class_does: does! { "currentApplication" own_app; } },
    Own { name: "NSWorkspace", parent: "NSObject", keeps: None, does: does! { "openURL:" cannot; "openFile:" cannot; "iconForFile:" file_picture; "iconForFileType:" kind_picture; "notificationCenter" found::note::center; "accessibilityDisplayShouldReduceMotion" super::view::no; },
        class_does: does! { "sharedWorkspace" workspace; } },
    Own { name: "NSPasteboard", parent: "NSObject", keeps: keeping::<Board>(), does: does! {
        "clearContents" board_clear; "declareTypes:owner:" board_declare; "addTypes:owner:" board_promise; "name" board_name; "setData:forType:" board_set; "dataForType:" board_data;
        "setPropertyList:forType:" board_set; "propertyListForType:" board_value_of; "wolfGive:" board_give; "releaseGlobally" crate::block::nothing;
        "setString:forType:" board_set; "stringForType:" board_get; "writeObjects:" board_write; "types" board_types; "availableTypeFromArray:" board_which;
        "changeCount" board_count; "canReadObjectForClasses:options:" board_can; "pasteboardItems" board_items; "canReadItemWithDataConformingToTypes:" board_has; "readObjectsForClasses:options:" board_read;
    }, class_does: does! { "generalPasteboard" board; "pasteboardWithName:" board_named; "pasteboardWithUniqueName" board_alone; } },
    Own { name: "NSPasteboardItem", parent: "NSObject", keeps: keeping::<BoardItem>(), does: does! {
        "types" item_kinds; "availableTypeFromArray:" item_which; "setString:forType:" item_set; "setData:forType:" item_set; "setPropertyList:forType:" item_set; "stringForType:" item_get; "dataForType:" item_data;
        "propertyListForType:" item_list; "setDataProvider:forTypes:" item_promise; "writableTypesForPasteboard:" item_kinds_for; "pasteboardPropertyListForType:" item_value;
    }, class_does: &[] },
];

/// As programs have it: `NSApp`.
static APP: AtomicPtr<u8> = AtomicPtr::new(null_mut());
pub fn app() -> Id {
    APP.load(Acquire)
}
fn it() -> Option<&'static App> {
    let app = app();
    (!app.is_null()).then(|| kept::<App>(app))
}
extern "C" fn shared(class: Id, _: Sel) -> Id {
    if app().is_null() {
        let new = send!(send!(class, "alloc"), "init");
        APP.store(new, Release);
        if !desk::is_there() {
            crate::say(&alloc::format!("{}: there is no desktop for windows", found::program_name()));
        }
    }
    app()
}

/// Tell somebody of something, if they want to know.
pub fn tell(who: Id, what: &str, with: Id) {
    let name = objc::name(what.as_bytes());
    if objc::responds(who, name) {
        found::perform(who, name, name, with, null_mut());
    }
}
/// Ask somebody a question that is answered by yes or no.
pub fn ask(who: Id, what: &str, with: Id, else_: bool) -> bool {
    let name = objc::name(what.as_bytes());
    if objc::responds(who, name) { found::perform(who, name, name, with, null_mut()) as usize & 0xff != 0 } else { else_ }
}
/// A notification, to a delegate and to all who watch.
pub fn say_to(who: Id, what: &str, note: &str, about: Id) {
    objc::pooled(|| {
        let new = send!(objc::class("NSNotification").cast(), "notificationWithName:object:", text::make(note), about);
        tell(who, what, new);
        note::say(note, about);
    });
}
fn say(what: &str, note: &str) {
    let who = it().map_or(null_mut(), |it| it.delegate.get());
    say_to(who, what, note, app());
}

// The queue.

static QUEUE: Shared<Vec<usize>> = Shared::new(Vec::new());
#[derive(Clone, Copy)]
struct Mouse {
    pressed: usize,
    at: Point,
    /// The last click: when, where, with which button, and which of a row.
    last: (f64, Point, u32, isize),
}
static MOUSE: Shared<Mouse> = Shared::new(Mouse { pressed: 0, at: Point { x: 0., y: 0. }, last: (0., Point { x: 0., y: 0. }, 0, 0) });
/// Clicks that come within this time belong together.
pub const TWICE: f64 = 0.5;
pub fn pressed() -> usize {
    MOUSE.take().pressed
}
/// Its buttons are up, or another window has them: something is dragged.
pub fn let_go() {
    MOUSE.take().pressed = 0;
}
pub fn mouse() -> Point {
    MOUSE.take().at
}
pub fn put(event: Id, first: bool) {
    let mut queue = QUEUE.take();
    let event = objc::retain(event) as usize;
    if first { queue.insert(0, event) } else { queue.push(event) }
    drop(queue);
    if !found::on_main() {
        run::wake_main();
    }
}
/// Make events of what the desktop told. True if there are any.
pub fn take_news() -> bool {
    let all = desk::news();
    let any = !all.is_empty();
    objc::pooled(|| {
        for one in all {
            // The one before may have been what closed its window.
            if one.window().is_some_and(|window| !window::is_known(window)) {
                continue;
            }
            take_one(one);
        }
        window::display_all();
    });
    any || !QUEUE.take().is_empty()
}
/// What was still to come for a window that is gone comes for none.
pub fn forget(window: Id) {
    let mut queue = QUEUE.take();
    let now = it().map_or(0, |it| it.event.get() as usize);
    let gone: Vec<usize> = queue.extract_if(.., |one| event(*one as Id).window.get() == window).collect();
    drop(queue);
    if now != 0 && event(now as Id).window.get() == window {
        event(now as Id).window.set(null_mut());
    }
    gone.into_iter().for_each(|one| objc::release(one as Id));
}
fn take_one(news: News) {
    let place = |window: Id, at: (f64, f64)| {
        let at = window::place(window, at);
        MOUSE.take().at = window::to_screen(window, at);
        at
    };
    match news {
        News::Moved { window, at, held } => {
            let at = place(window, at);
            let pressed = pressed();
            let (kind, button) = match pressed {
                0 => (event::MOVED, 0),
                n if n & 1 != 0 => (event::DRAGGED, 0),
                n if n & 2 != 0 => (event::RIGHT_DRAGGED, 1),
                _ => (event::OTHER_DRAGGED, pressed.trailing_zeros() as isize),
            };
            // Of many places only the last counts.
            let last = QUEUE.take().last().copied();
            if let Some(last) = last.filter(|&last| event(last as Id).kind.get() == kind && event(last as Id).window.get() == window) {
                event(last as Id).at.set(at);
                return;
            }
            let new = event::new(kind, window, at, event::flags_of(held));
            event(new).button.set(button);
            put(new, false);
        }
        News::Left { window } => window::left(window),
        News::Button { window, at, button, down, held } => {
            let at = place(window, at);
            let number = match button {
                0x110 => 0,
                0x111 => 1,
                0x112 => 2,
                other => (other & 15) as isize,
            };
            let mut mouse = MOUSE.take();
            if down {
                mouse.pressed |= 1 << number;
                let now = found::up_time();
                let (when, before, which, count) = mouse.last;
                let near = (before.x - at.x).abs() < 4. && (before.y - at.y).abs() < 4.;
                mouse.last = (now, at, button, if now - when < TWICE && near && which == button { count + 1 } else { 1 });
            } else {
                mouse.pressed &= !(1 << number);
            }
            let clicks = mouse.last.3;
            drop(mouse);
            let kind = match (number, down) {
                (0, true) => event::DOWN,
                (0, false) => event::UP,
                (1, true) => event::RIGHT_DOWN,
                (1, false) => event::RIGHT_UP,
                (_, true) => event::OTHER_DOWN,
                (_, false) => event::OTHER_UP,
            };
            let new = event::new(kind, window, at, event::flags_of(held));
            event(new).button.set(number);
            event(new).clicks.set(clicks);
            put(new, false);
        }
        News::Wheel { window, at, by, held } => {
            let at = place(window, at);
            let new = event::new(event::WHEEL, window, at, event::flags_of(held));
            // Shift turns the wheel across.
            let by = if held & keys::held::SHIFT != 0 && by.0 == 0. { (by.1, 0.) } else { by };
            event(new).by.set(Point { x: by.0, y: by.1 });
            put(new, false);
        }
        News::Key { window, key, down, again, writes, plain, held } => {
            let flags = event::flags_of(held);
            let plain = keys::as_text(plain);
            // With the shift key Tab writes another one.
            let written = match writes {
                Some('\t') if flags & event::SHIFT != 0 => "\u{19}".into(),
                Some(ch) if flags & event::CONTROL != 0 => keys::as_text(Some(keys::with_control(ch))),
                other => keys::as_text(other),
            };
            let new = event::new(if down { event::KEY } else { event::KEY_UP }, window, Point::default(), flags | event::key_flags(&plain));
            let it = event(new);
            it.key.set(desk::number_of(key));
            it.text.set(text::make(&written));
            it.plain.set(text::make(&plain));
            it.again.set(again);
            put(new, false);
        }
        News::Held { window, key, held } => {
            let new = event::new(event::HELD, window, Point::default(), event::flags_of(held));
            event(new).key.set(desk::number_of(key));
            put(new, false);
        }
        News::Focus { window, on } => {
            window::set_key(window, on);
            let is = !window::key().is_null();
            if let Some(it) = it()
                && it.active.replace(is) != is
            {
                if is {
                    say("applicationDidBecomeActive:", "NSApplicationDidBecomeActiveNotification");
                } else {
                    say("applicationDidResignActive:", "NSApplicationDidResignActiveNotification");
                }
            }
        }
        News::Over { window, at, files } => {
            let at = place(window, at);
            drag::over(window, at, files);
        }
        News::Away { .. } => drag::left(),
        News::Given { window, at, files } => {
            let at = place(window, at);
            drag::given(window, at, files);
        }
        News::Ended { given } => drag::ended(given),
        News::Size { window, size } => window::sized(window, size),
        // What was typed before is still to be done.
        News::Close { window } => put(event::new(event::CLOSES, window, Point::default(), 0), false),
    }
}
/// The next event of these kinds, waiting for it until then.
pub fn next(mask: usize, until: f64, takes: bool) -> Id {
    loop {
        // What was left to do for others comes before waiting.
        run::turn(0.);
        let mut queue = QUEUE.take();
        if let Some(at) = queue.iter().position(|&one| mask >> event(one as Id).kind.get().min(63) & 1 != 0) {
            let found = if takes { queue.remove(at) } else { objc::retain(queue[at] as Id) as usize };
            return objc::autorelease(found as Id);
        }
        drop(queue);
        if dates::right_now() >= until {
            return null_mut();
        }
        run::turn(until);
    }
}
/// The next thing the mouse does while a button is held: true while it is.
pub fn follow(mut each: impl FnMut(Id) -> bool) {
    let mask = 1 << event::UP | 1 << event::DRAGGED | 1 << event::RIGHT_UP | 1 << event::RIGHT_DRAGGED;
    while objc::pooled(|| {
        let next = next(mask, f64::INFINITY, true);
        each(next) && !matches!(event(next).kind.get(), event::UP | event::RIGHT_UP)
    }) {}
}
extern "C" fn next_event(_: Id, _: Sel, mask: usize, until: Id, _: Id, takes: bool) -> Id {
    let next = next(mask, if until.is_null() { 0. } else { dates::seconds(until) }, takes);
    if takes && let Some(it) = it() {
        it.event.set(next);
    }
    next
}
/// Events that come again and again, while something is held.
static TICKS: AtomicUsize = AtomicUsize::new(0);
const TICK: usize = 16;
fn tick(every: f64, comes_again: bool, what: Id) {
    let timer = send!(objc::class("NSTimer").cast(), "scheduledTimerWithTimeInterval:repeats:block:", every, comes_again, what);
    TICKS.store(objc::retain(timer) as usize, Relaxed);
}
pub extern "C" fn begin_ticks(_: Id, _: Sel, after: f64, every: f64) {
    if TICKS.load(Relaxed) != 0 {
        found::raise("NSInternalInconsistencyException", "periodic events are already being generated");
    }
    let one = || put(event::new(TICK, null_mut(), Point::default(), 0), false);
    tick(after, false, crate::block::new(move |_| {
        one();
        end_ticks(null_mut(), core::ptr::null());
        tick(every.max(0.01), true, crate::block::new(move |_| one()));
    }));
}
pub extern "C" fn end_ticks(_: Id, _: Sel) {
    let timer = TICKS.swap(0, Relaxed) as Id;
    if !timer.is_null() {
        send!(timer, "invalidate"; ());
        objc::autorelease(timer);
    }
}
extern "C" fn post_event(_: Id, _: Sel, event: Id, first: bool) {
    put(event, first);
}
extern "C" fn discard(_: Id, _: Sel, mask: usize, _: Id) {
    let gone: Vec<usize> = {
        let mut queue = QUEUE.take();
        let (gone, stay) = queue.iter().partition(|&&one| mask >> event(one as Id).kind.get().min(63) & 1 != 0);
        *queue = stay;
        gone
    };
    gone.into_iter().for_each(|one| objc::release(one as Id));
}
extern "C" fn this_event(object: Id, _: Sel) -> Id {
    kept::<App>(object).event.get()
}

// Running.

extern "C" fn launch(object: Id, _: Sel) {
    if kept::<App>(object).launched.replace(true) {
        return;
    }
    say("applicationWillFinishLaunching:", "NSApplicationWillFinishLaunchingNotification");
    super::document::at_start(object);
    say("applicationDidFinishLaunching:", "NSApplicationDidFinishLaunchingNotification");
}
fn step(object: Id) {
    objc::pooled(|| {
        let next = send!(object, "nextEventMatchingMask:untilDate:inMode:dequeue:", usize::MAX, send!(objc::class("NSDate").cast(), "distantFuture"), text::make("kCFRunLoopDefaultMode"), true);
        if !next.is_null() {
            send!(object, "sendEvent:", next; ());
        }
        send!(object, "updateWindows"; ());
    });
}
extern "C" fn run_all(object: Id, _: Sel) {
    objc::pooled(|| send!(object, "finishLaunching"; ()));
    let it = kept::<App>(object);
    it.running.set(true);
    while !it.stopped.get() {
        step(object);
    }
    it.stopped.set(false);
    it.running.set(false);
}
extern "C" fn stop(object: Id, _: Sel, _: Id) {
    let it = kept::<App>(object);
    match it.modal.borrow_mut().last_mut() {
        Some(modal) => modal.1 = Some(-1000),
        None => it.stopped.set(true),
    }
}
/// The program ends, unless a person keeps what was changed or its delegate says no.
extern "C" fn terminate(object: Id, _: Sel, _: Id) {
    super::document::before_end(move |may| {
        if may {
            ask_and_end(object);
        }
    });
}
fn ask_and_end(object: Id) {
    let who = kept::<App>(object).delegate.get();
    let answer = if objc::responds(who, sel!("applicationShouldTerminate:")) { send!(who, "applicationShouldTerminate:", object; usize) } else { 1 };
    if answer == 1 {
        end();
    }
}
extern "C" fn zero_told(_: Id, _: Sel, _: usize) {}
/// Say what is wrong. True if the person chose something that puts it right.
pub fn present(error: Id) -> bool {
    if error.is_null() {
        return false;
    }
    let answer = send!(send!(objc::class("NSAlert").cast(), "alertWithError:", error), "runModal"; isize);
    let who = send!(error, "recoveryAttempter");
    objc::responds(who, sel!("attemptRecoveryFromError:optionIndex:")) && send!(who, "attemptRecoveryFromError:optionIndex:", error, (answer - 1000).max(0) as usize; bool)
}
pub fn present_in(error: Id, _: Id, who: Id, what: Sel, with: usize) {
    let done = present(error);
    if !who.is_null() && !what.is_null() {
        // SAFETY: that is what such a message is, as documented.
        let does: extern "C" fn(Id, Sel, bool, usize) = unsafe { core::mem::transmute(objc::msg_send as *const ()) };
        does(who, what, done, with);
    }
}
extern "C" fn present_it(object: Id, _: Sel, error: Id) -> bool {
    let who = kept::<App>(object).delegate.get();
    let error = if objc::responds(who, sel!("application:willPresentError:")) { send!(who, "application:willPresentError:", object, error) } else { error };
    present(error)
}
extern "C" fn present_it_in(_: Id, _: Sel, error: Id, parent: Id, who: Id, what: Sel, with: usize) {
    present_in(error, parent, who, what, with);
}
extern "C" fn reply(_: Id, _: Sel, ends: bool) {
    if ends {
        end();
    }
}
fn end() -> ! {
    say("applicationWillTerminate:", "NSApplicationWillTerminateNotification");
    crate::process::exit(0)
}
/// The last window is gone: some programs end then.
pub fn no_windows() {
    if let Some(it) = it()
        && ask(it.delegate.get(), "applicationShouldTerminateAfterLastWindowClosed:", app(), false)
    {
        terminate(app(), sel!("terminate:"), null_mut());
    }
}
/// The menus are in the windows here: a program without any can not be reached again,
/// so it ends as if it was told to, unless it shows another one soon or is one that
/// never had any.
pub fn nothing_shown() {
    const SOON: f64 = 2.;
    let object = app();
    if policy(object, core::ptr::null()) == 0 {
        send!(object, "performSelector:withObject:afterDelay:", sel!("wolfEndUnseen:"), null_mut::<u8>(), SOON; ());
    }
}
extern "C" fn end_unseen(object: Id, _: Sel, _: Id) {
    if !window::any_shown() {
        terminate(object, sel!("terminate:"), null_mut());
    }
}
extern "C" fn report(_: Id, _: Sel, thrown: Id) {
    crate::say(&found::described(thrown));
}

extern "C" fn send_event(object: Id, _: Sel, event: Id) {
    let it = event::event(event);
    let window = it.window.get();
    let kind = it.kind.get();
    if kind == event::CLOSES && !window.is_null() {
        return window::wants_to_close(window);
    }
    let modal = modal_window(object, core::ptr::null());
    if !modal.is_null() && !window.is_null() && window != modal && !window::is_sheet_of(modal, window) && !window::works_anyway(window) {
        // Only that window is worked with; it comes to the front.
        if matches!(kind, event::DOWN | event::KEY) {
            window::front(modal);
        }
        return;
    }
    if kind == event::KEY && !window.is_null() {
        let flags = it.flags.get();
        if flags & (event::COMMAND | event::CONTROL) != 0 || flags & 1 << 23 != 0 {
            if send!(window, "performKeyEquivalent:", event; bool) {
                return;
            }
            let menu = main_menu(object, core::ptr::null());
            if !menu.is_null() && send!(menu, "performKeyEquivalent:", event; bool) {
                return;
            }
        }
    }
    if !window.is_null() {
        send!(window, "sendEvent:", event; ());
    }
}

// Who and what there is.

extern "C" fn delegate(object: Id, _: Sel) -> Id {
    kept::<App>(object).delegate.get()
}
extern "C" fn set_delegate(object: Id, _: Sel, who: Id) {
    kept::<App>(object).delegate.set(who);
}
extern "C" fn main_menu(object: Id, _: Sel) -> Id {
    kept::<App>(object).menu.get()
}
extern "C" fn set_main_menu(object: Id, _: Sel, menu: Id) {
    kept::<App>(object).menu.set(menu);
    window::strips();
}
/// The menu of the program, if there is any.
pub fn its_menu() -> Id {
    it().map_or(null_mut(), |it| it.menu.get())
}
extern "C" fn get_menu<const N: usize>(object: Id, _: Sel) -> Id {
    kept::<App>(object).other_menus[N].get()
}
extern "C" fn set_menu<const N: usize>(object: Id, _: Sel, menu: Id) {
    kept::<App>(object).other_menus[N].set(menu);
}
extern "C" fn windows(_: Id, _: Sel) -> Id {
    list::make(&window::all())
}
extern "C" fn key_window(_: Id, _: Sel) -> Id {
    window::key()
}
extern "C" fn window_numbered(_: Id, _: Sel, number: isize) -> Id {
    window::numbered(number)
}
extern "C" fn is_active(object: Id, _: Sel) -> bool {
    kept::<App>(object).active.get()
}
extern "C" fn is_running(object: Id, _: Sel) -> bool {
    kept::<App>(object).running.get()
}
extern "C" fn activate(_: Id, _: Sel, _: bool) {}
extern "C" fn activate_too(_: Id, _: Sel, _: usize) -> bool {
    true
}
extern "C" fn set_policy(object: Id, _: Sel, policy: isize) -> bool {
    kept::<App>(object).policy.set(policy);
    true
}
extern "C" fn policy(object: Id, _: Sel) -> isize {
    kept::<App>(object).policy.get()
}
extern "C" fn zero(_: Id, _: Sel, _: usize) -> isize {
    0
}
extern "C" fn seen(_: Id, _: Sel) -> usize {
    2
}
extern "C" fn target(object: Id, name: Sel, what: Sel) -> Id {
    target_of(object, name, what, null_mut(), null_mut())
}
/// Who does an action: whom it is for, else the first from where the person is
/// on who can.
extern "C" fn target_of(object: Id, _: Sel, what: Sel, to: Id, _: Id) -> Id {
    if what.is_null() {
        return null_mut();
    }
    if !to.is_null() {
        return if objc::responds(to, what) { to } else { null_mut() };
    }
    let key = window::key();
    let mut at = if key.is_null() { key } else { window::first(key) };
    if at.is_null() {
        at = key;
    }
    while !at.is_null() {
        if objc::responds(at, what) {
            return at;
        }
        at = send!(at, "nextResponder");
    }
    let its = if key.is_null() { key } else { send!(key, "delegate") };
    let [document, all] = super::document::who_does(key);
    let above = if key.is_null() { key } else { send!(key, "windowController") };
    [its, above, document, object, kept::<App>(object).delegate.get(), all].into_iter().find(|&one| objc::responds(one, what)).unwrap_or(null_mut())
}
extern "C" fn send_action(object: Id, _: Sel, what: Sel, to: Id, from: Id) -> bool {
    let who = send!(object, "targetForAction:to:from:", what, to, from);
    if who.is_null() {
        return false;
    }
    found::perform(who, what, what, from, null_mut());
    true
}
/// Send an action, by the program's own object for it.
pub fn act(what: Sel, to: Id, from: Id) -> bool {
    if what.is_null() {
        return false;
    }
    let app = app();
    if app.is_null() {
        // Without one only who is named does it.
        if objc::responds(to, what) {
            found::perform(to, what, what, from, null_mut());
        }
        return !to.is_null();
    }
    send!(app, "sendAction:to:from:", what, to, from; bool)
}
extern "C" fn attempt(object: Id, _: Sel, what: Sel, with: Id) -> bool {
    let who = [object, kept::<App>(object).delegate.get()].into_iter().find(|&one| objc::responds(one, what));
    if let Some(who) = who {
        found::perform(who, what, what, with, null_mut());
    }
    who.is_some()
}

// Windows that alone are worked with.

pub fn modal(window: Id) -> isize {
    let Some(it) = it() else { return -1001 };
    it.modal.borrow_mut().push((window as usize, None));
    window::front(window);
    let answer = loop {
        // A window that nobody could show or that was closed is over.
        if !window::is_shown(window) {
            break -1001;
        }
        step(app());
        if let Some(answer) = it.modal.borrow().last().and_then(|last| last.1) {
            break answer;
        }
    };
    it.modal.borrow_mut().pop();
    answer
}
extern "C" fn run_modal(_: Id, _: Sel, window: Id) -> isize {
    modal(window)
}
extern "C" fn stop_modal(object: Id, name: Sel) {
    stop_modal_with(object, name, -1000);
}
pub extern "C" fn stop_modal_with(object: Id, _: Sel, answer: isize) {
    if let Some(last) = kept::<App>(object).modal.borrow_mut().last_mut() {
        last.1 = Some(answer);
    }
    // It ends after an event.
    put(event::new(15, null_mut(), Point::default(), 0), false);
}
extern "C" fn abort_modal(object: Id, name: Sel) {
    stop_modal_with(object, name, -1001);
}
extern "C" fn modal_window(object: Id, _: Sel) -> Id {
    kept::<App>(object).modal.borrow().last().map_or(null_mut(), |last| last.0 as Id)
}
extern "C" fn session(object: Id, _: Sel, window: Id) -> Id {
    kept::<App>(object).modal.borrow_mut().push((window as usize, None));
    window::front(window);
    window
}
extern "C" fn session_step(object: Id, _: Sel, _: Id) -> isize {
    let next = next(usize::MAX, 0., true);
    if !next.is_null() {
        send!(object, "sendEvent:", next; ());
    }
    kept::<App>(object).modal.borrow().last().and_then(|last| last.1).unwrap_or(-1002)
}
extern "C" fn session_end(object: Id, _: Sel, window: Id) {
    kept::<App>(object).modal.borrow_mut().retain(|one| one.0 != window as usize);
}
extern "C" fn begin_sheet(_: Id, _: Sel, sheet: Id, window: Id, who: Id, what: Sel, with: *mut u8) {
    window::begin_sheet(window, sheet, window::Then::Message(who as usize, what as usize, with as usize));
}
extern "C" fn end_sheet(object: Id, name: Sel, sheet: Id) {
    end_sheet_with(object, name, sheet, 0);
}
extern "C" fn end_sheet_with(_: Id, _: Sel, sheet: Id, answer: isize) {
    window::end_sheet(sheet, answer);
}

extern "C" fn about(_: Id, _: Sel, _: Id) {
    super::panel::about();
}
extern "C" fn show_colours(_: Id, _: Sel, sender: Id) {
    let panel = send!(objc::class("NSColorPanel").cast(), "sharedColorPanel");
    send!(panel, "makeKeyAndOrderFront:", sender; ());
}

// The screen, as far as windows can be.

extern "C" fn main_screen(_: Id, _: Sel) -> Id {
    one_for_all!("NSScreen")
}
extern "C" fn screens(_: Id, _: Sel) -> Id {
    list::make(&[one_for_all!("NSScreen")])
}
extern "C" fn screen(_: Id, _: Sel) -> wolfos_cocoa::shape::Rect {
    wolfos_cocoa::shape::Rect::new(0., 0., desk::most().0.into(), desk::most().1.into())
}
extern "C" fn one(_: Id, _: Sel) -> f64 {
    1.
}
extern "C" fn depth(_: Id, _: Sel) -> i32 {
    520
}
extern "C" fn nothing_known(_: Id, _: Sel) -> Id {
    found::table::make(&[])
}
extern "C" fn own_app(_: Id, _: Sel) -> Id {
    one_for_all!("NSRunningApplication")
}
extern "C" fn own_name(_: Id, _: Sel) -> Id {
    text::make(&found::program_name())
}
extern "C" fn own_number(_: Id, _: Sel) -> i32 {
    crate::process::getpid()
}
extern "C" fn workspace(_: Id, _: Sel) -> Id {
    one_for_all!("NSWorkspace")
}
extern "C" fn file_picture(_: Id, _: Sel, path: Id) -> Id {
    let mut is_folder = false;
    let is = !path.is_null() && send!(send!(objc::class("NSFileManager").cast(), "defaultManager"), "fileExistsAtPath:isDirectory:", path, &raw mut is_folder; bool);
    super::colour::sheet(is && is_folder)
}
extern "C" fn kind_picture(_: Id, _: Sel, _: Id) -> Id {
    super::colour::sheet(false)
}
/// Those of its windows, as they are.
extern "C" fn documents(object: Id, name: Sel) -> Id {
    let mut all: Vec<Id> = Vec::new();
    for window in list::items(windows(object, name)) {
        let one = send!(send!(window, "windowController"), "document");
        if !one.is_null() && !all.contains(&one) {
            all.push(one);
        }
    }
    list::make(&all)
}
extern "C" fn cannot(_: Id, _: Sel, _: Id) -> bool {
    false
}

// Clipboards. The one that others see too has text; what else is there, and
// what others are for, is known in this program only.

#[derive(Default)]
struct Board {
    count: Cell<isize>,
    /// Nothing for the one of all.
    name: Held,
    own: Held,
    /// Whose the clipboard was when `own` was put there, and when it was made empty.
    since: Cell<(u32, isize)>,
    empty: Cell<Option<(u32, isize)>>,
    /// Who gives the kinds that were promised, when they are asked for.
    owner: Held,
}
keeps!(Board);
pub const PLAIN: &str = "public.utf8-plain-text";
pub const DRAGGED: &str = "Apple CFPasteboard drag";
const GENERAL: &str = "Apple CFPasteboard general";
fn is_plain(kind: Id) -> bool {
    matches!(text::shown(kind).as_str(), PLAIN | "NSStringPboardType")
}
extern "C" fn board(_: Id, _: Sel) -> Id {
    one_for_all!("NSPasteboard")
}
static BOARDS: Shared<Vec<(alloc::string::String, usize)>> = Shared::new(Vec::new());
extern "C" fn board_named(object: Id, sel: Sel, name: Id) -> Id {
    let words = text::shown(name);
    if words == GENERAL {
        return board(object, sel);
    }
    let mut all = BOARDS.take();
    if let Some(one) = all.iter().find(|one| one.0 == words) {
        return one.1 as Id;
    }
    let new = objc::new("NSPasteboard");
    kept::<Board>(new).name.set(name);
    all.push((words, new as usize));
    new
}
extern "C" fn board_alone(object: Id, sel: Sel) -> Id {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    board_named(object, sel, text::make(&alloc::format!("CFPasteboardUnique-{}-{}", crate::process::getpid(), COUNT.fetch_add(1, Relaxed))))
}
extern "C" fn board_name(object: Id, _: Sel) -> Id {
    let own = kept::<Board>(object).name.get();
    if own.is_null() { text::make(GENERAL) } else { own }
}
impl Board {
    fn is_general(&self) -> bool {
        self.name.get().is_null()
    }
    /// What of this program's is still there.
    fn all(&self) -> Vec<(Id, Id)> {
        if self.own.get().is_null() || self.is_general() && self.since.get() != desk::whose() { Vec::new() } else { found::table::pairs(self.own.get()) }
    }
    /// Whether there is a text that others put there.
    fn has_others(&self) -> bool {
        self.is_general() && desk::has_text() && self.empty.get() != Some(desk::whose())
    }
    fn put(&self, kind: Id, value: Id) {
        let mut all = self.all();
        all.retain(|one| !found::alike(one.0, kind));
        all.push((kind, value));
        self.own.set(found::table::make(&all));
        self.since.set(desk::whose());
    }
}
extern "C" fn board_clear(object: Id, _: Sel) -> isize {
    let it = kept::<Board>(object);
    if it.is_general() {
        desk::take_back();
        it.empty.set(Some(desk::whose()));
    }
    it.own.set(null_mut());
    it.owner.set(null_mut());
    it.count.set(it.count.get() + 1);
    it.count.get()
}
extern "C" fn board_declare(object: Id, name: Sel, kinds: Id, owner: Id) -> isize {
    let count = board_clear(object, name);
    board_promise(object, name, kinds, owner);
    count
}
extern "C" fn board_promise(object: Id, _: Sel, kinds: Id, owner: Id) -> isize {
    let it = kept::<Board>(object);
    it.owner.set(owner);
    for kind in list::items(kinds) {
        it.put(kind, number::nothing());
        // Others can't ask the owner, so it gives this one as soon as it is done with telling.
        if is_plain(kind) && it.is_general() && !owner.is_null() {
            send!(object, "performSelector:withObject:afterDelay:", sel!("wolfGive:"), kind, 0f64; ());
        }
    }
    it.count.get()
}
extern "C" fn board_give(object: Id, _: Sel, kind: Id) {
    let it = kept::<Board>(object);
    let owner = it.owner.get();
    if it.all().iter().any(|one| found::alike(one.0, kind) && one.1 == number::nothing()) && !owner.is_null() && send!(owner, "respondsToSelector:", sel!("pasteboard:provideDataForType:"); bool) {
        send!(owner, "pasteboard:provideDataForType:", object, kind; ());
    }
}
extern "C" fn board_set(object: Id, _: Sel, value: Id, kind: Id) -> bool {
    let it = kept::<Board>(object);
    if value.is_null() {
        return false;
    }
    if is_plain(kind) && it.is_general() {
        let others = it.all();
        let words = if objc::is_kind(value, objc::class("NSData")) { alloc::string::String::from_utf8_lossy(&list::bytes_of(value)).into_owned() } else { text::shown(value) };
        desk::copy(&words);
        it.own.set(found::table::make(&others));
        it.since.set(desk::whose());
    }
    it.put(kind, value);
    true
}
/// What there is of a kind, as it was put there. Files have an old and a new name, and who
/// put them there under one may be asked for the other.
fn board_value(object: Id, kind: Id) -> Id {
    if kind.is_null() {
        return kind;
    }
    let own = board_own(object, kind);
    if !own.is_null() {
        return own;
    }
    match text::shown(kind).as_str() {
        drag::FILE => list::items(as_list(board_own(object, text::make(drag::FILES)))).first().map_or(own, |path| send!(found::address::make(&text::shown(*path)), "absoluteString")),
        drag::FILES => {
            let one = as_text(board_own(object, text::make(drag::FILE)));
            let path = if one.is_null() { one } else { send!(send!(objc::class("NSURL").cast(), "URLWithString:", one), "path") };
            if path.is_null() { path } else { list::make(&[path]) }
        }
        _ => own,
    }
}
fn board_own(object: Id, kind: Id) -> Id {
    board_give(object, core::ptr::null(), kind);
    let it = kept::<Board>(object);
    let own = it.all().into_iter().find(|one| (found::alike(one.0, kind) || is_plain(one.0) && is_plain(kind)) && one.1 != number::nothing()).map(|one| one.1);
    own.unwrap_or_else(|| if is_plain(kind) && it.has_others() { desk::paste().map_or(null_mut(), |text| text::make(&text)) } else { null_mut() })
}
extern "C" fn board_get(object: Id, _: Sel, kind: Id) -> Id {
    as_text(board_value(object, kind))
}
fn as_text(value: Id) -> Id {
    if !value.is_null() && objc::is_kind(value, objc::class("NSData")) {
        return text_of(value);
    }
    if value.is_null() || objc::is_kind(value, objc::class("NSString")) { value } else { null_mut() }
}
extern "C" fn board_data(object: Id, _: Sel, kind: Id) -> Id {
    as_data(board_value(object, kind))
}
fn as_data(value: Id) -> Id {
    if value.is_null() || objc::is_kind(value, objc::class("NSData")) {
        value
    } else if objc::is_kind(value, objc::class("NSString")) {
        list::data(text::shown(value).into_bytes())
    } else {
        send!(objc::class("NSPropertyListSerialization").cast(), "dataWithPropertyList:format:options:error:", value, 100usize, 0usize, null_mut::<u8>())
    }
}
extern "C" fn board_value_of(object: Id, _: Sel, kind: Id) -> Id {
    as_list(board_value(object, kind))
}
fn as_list(value: Id) -> Id {
    if !value.is_null() && objc::is_kind(value, objc::class("NSData")) {
        return send!(objc::class("NSPropertyListSerialization").cast(), "propertyListWithData:options:format:error:", value, 0usize, null_mut::<u8>(), null_mut::<u8>());
    }
    value
}
extern "C" fn board_write(object: Id, name: Sel, all: Id) -> bool {
    let mut done = false;
    for one in list::items(all) {
        if objc::is_kind(one, objc::class("NSString")) {
            done |= board_set(object, name, one, text::make(PLAIN));
        } else if objc::is_kind(one, objc::class("NSURL")) {
            done |= board_add_address(object, one);
        } else if send!(one, "respondsToSelector:", sel!("writableTypesForPasteboard:"); bool) {
            for kind in list::items(send!(one, "writableTypesForPasteboard:", object)) {
                let value = send!(one, "pasteboardPropertyListForType:", kind);
                let is_file = text::shown(kind) == drag::FILE && !value.is_null();
                done |= if is_file { board_add_address(object, send!(objc::class("NSURL").cast(), "URLWithString:", if objc::is_kind(value, objc::class("NSData")) { text_of(value) } else { value })) } else { board_set(object, name, value, kind) };
            }
        }
    }
    done
}
fn board_kinds(object: Id) -> Vec<Id> {
    let it = kept::<Board>(object);
    let mut all: Vec<Id> = it.all().into_iter().map(|one| one.0).collect();
    if it.has_others() && !all.iter().any(|&one| is_plain(one)) {
        all.push(text::make(PLAIN));
    }
    for (one, other) in [(drag::FILE, drag::FILES), (drag::FILES, drag::FILE)] {
        let has = |name: &str| all.iter().any(|&kind| found::alike(kind, text::make(name)));
        if has(one) && !has(other) {
            all.push(text::make(other));
        }
    }
    all
}
extern "C" fn board_types(object: Id, _: Sel) -> Id {
    list::make(&board_kinds(object))
}
extern "C" fn board_which(object: Id, _: Sel, kinds: Id) -> Id {
    let has = board_kinds(object);
    list::items(kinds).into_iter().find(|&kind| has.iter().any(|&one| found::alike(one, kind) || is_plain(one) && is_plain(kind))).unwrap_or(null_mut())
}
extern "C" fn board_count(object: Id, _: Sel) -> isize {
    let it = kept::<Board>(object);
    it.count.get() + if it.is_general() { desk::copied() } else { 0 }
}
extern "C" fn board_can(object: Id, _: Sel, classes: Id, _: Id) -> bool {
    let (kinds, classes) = (board_kinds(object), list::items(classes));
    let wants = |name| classes.contains(&objc::class(name).cast());
    kinds.iter().any(|&one| is_plain(one)) && wants("NSString") || kinds.iter().any(|&one| is_address(one)) && wants("NSURL") || !kinds.is_empty() && wants("NSPasteboardItem")
}
fn is_address(kind: Id) -> bool {
    matches!(text::shown(kind).as_str(), drag::FILE | drag::FILES | "public.url")
}
extern "C" fn board_has(object: Id, name: Sel, kinds: Id) -> bool {
    !board_which(object, name, kinds).is_null()
}
fn text_of(data: Id) -> Id {
    objc::autorelease(send!(send!(objc::class("NSString").cast(), "alloc"), "initWithData:encoding:", data, 4usize))
}
/// One more file, or an address of something else.
fn board_add_address(object: Id, one: Id) -> bool {
    if one.is_null() {
        return false;
    }
    let written = send!(one, "absoluteString");
    if !send!(one, "isFileURL"; bool) {
        kept::<Board>(object).put(text::make("public.url"), written);
        return true;
    }
    let it = kept::<Board>(object);
    let mut files = list::items(board_value(object, text::make(drag::FILES)));
    if files.is_empty() {
        it.put(text::make(drag::FILE), written);
    }
    files.push(send!(one, "path"));
    it.put(text::make(drag::FILES), list::make(&files));
    true
}
/// The addresses there are: of files, or one of something else.
fn board_addresses(object: Id) -> Vec<Id> {
    let class = objc::class("NSURL").cast();
    let files = list::items(board_value(object, text::make(drag::FILES)));
    if !files.is_empty() {
        return files.into_iter().map(|path| send!(class, "fileURLWithPath:", path)).collect();
    }
    [drag::FILE, "public.url"].into_iter().map(|kind| board_get(object, core::ptr::null(), text::make(kind))).filter(|one| !one.is_null()).take(1).map(|one| send!(class, "URLWithString:", one)).filter(|one| !one.is_null()).collect()
}
/// NSPasteboardItem: one thing in all its kinds.
#[derive(Default)]
struct BoardItem {
    all: Held,
    /// Who gives the others.
    from: Held,
}
keeps!(BoardItem);
fn item_all(object: Id) -> Vec<(Id, Id)> {
    let all = kept::<BoardItem>(object).all.get();
    if all.is_null() { Vec::new() } else { found::table::pairs(all) }
}
extern "C" fn item_kinds(object: Id, _: Sel) -> Id {
    list::make(&item_all(object).into_iter().map(|one| one.0).collect::<Vec<_>>())
}
extern "C" fn item_kinds_for(object: Id, name: Sel, _: Id) -> Id {
    item_kinds(object, name)
}
extern "C" fn item_which(object: Id, _: Sel, kinds: Id) -> Id {
    let has = item_all(object);
    list::items(kinds).into_iter().find(|&kind| has.iter().any(|one| found::alike(one.0, kind))).unwrap_or(null_mut())
}
extern "C" fn item_set(object: Id, _: Sel, value: Id, kind: Id) -> bool {
    if value.is_null() || kind.is_null() {
        return false;
    }
    let mut all = item_all(object);
    all.retain(|one| !found::alike(one.0, kind));
    all.push((kind, value));
    kept::<BoardItem>(object).all.set(found::table::make(&all));
    true
}
extern "C" fn item_promise(object: Id, name: Sel, who: Id, kinds: Id) -> bool {
    kept::<BoardItem>(object).from.set(who);
    list::items(kinds).into_iter().fold(false, |done, kind| item_set(object, name, number::nothing(), kind) || done)
}
fn item_find(object: Id, kind: Id) -> Id {
    item_all(object).into_iter().find(|one| found::alike(one.0, kind)).map_or(null_mut(), |one| one.1)
}
extern "C" fn item_value(object: Id, _: Sel, kind: Id) -> Id {
    let from = kept::<BoardItem>(object).from.get();
    if item_find(object, kind) == number::nothing() && objc::responds(from, sel!("pasteboard:item:provideDataForType:")) {
        send!(from, "pasteboard:item:provideDataForType:", null_mut::<u8>(), object, kind; ());
    }
    let value = item_find(object, kind);
    if value == number::nothing() { null_mut() } else { value }
}
extern "C" fn item_get(object: Id, name: Sel, kind: Id) -> Id {
    as_text(item_value(object, name, kind))
}
extern "C" fn item_data(object: Id, name: Sel, kind: Id) -> Id {
    as_data(item_value(object, name, kind))
}
extern "C" fn item_list(object: Id, name: Sel, kind: Id) -> Id {
    as_list(item_value(object, name, kind))
}
extern "C" fn board_items(object: Id, name: Sel) -> Id {
    let files = list::items(board_value(object, text::make(drag::FILES)));
    let new = |all: &[(Id, Id)]| {
        let item = objc::autorelease(objc::new("NSPasteboardItem"));
        for &(kind, value) in all {
            item_set(item, name, value, kind);
        }
        item
    };
    if !files.is_empty() {
        let kind = text::make(drag::FILE);
        return list::make(&files.into_iter().map(|path| new(&[(kind, send!(found::address::make(&text::shown(path)), "absoluteString"))])).collect::<Vec<_>>());
    }
    let all: Vec<(Id, Id)> = board_kinds(object).into_iter().map(|kind| (kind, board_value(object, kind))).filter(|one| !one.1.is_null()).collect();
    list::make(if all.is_empty() { Vec::new() } else { alloc::vec![new(&all)] }.as_slice())
}
extern "C" fn board_read(object: Id, name: Sel, classes: Id, options: Id) -> Id {
    if !board_can(object, name, classes, options) {
        return list::make(&[]);
    }
    let classes = list::items(classes);
    if classes.contains(&objc::class("NSURL").cast()) {
        let all = board_addresses(object);
        if !all.is_empty() {
            return list::make(&all);
        }
    }
    if classes.contains(&objc::class("NSPasteboardItem").cast()) && !classes.contains(&objc::class("NSString").cast()) {
        return board_items(object, name);
    }
    let text = board_get(object, name, text::make(PLAIN));
    list::make(if text.is_null() { &[] } else { core::slice::from_ref(&text) })
}

// Plain functions.

/// `main` of most programs: run by its first class, with what is in its folder.
extern "C" fn load() -> bool {
    true
}
extern "C" fn hint() {}
extern "C" fn beep() {}
extern "C" fn alike(a: Id, b: Id) -> isize {
    send!(a, "compare:", b; isize)
}

/// Texts whose value is their name.
const NAMED: &[&str] = &["NSEventTrackingRunLoopMode", "NSModalPanelRunLoopMode"];

pub fn find_name(name: &str) -> Option<*const ()> {
    let name = name.strip_prefix('_')?;
    if NAMED.contains(&name) || name.starts_with("NS") && name.ends_with("Notification") {
        return Some(constant(name));
    }
    if name.starts_with("NSPasteboardType") || name.starts_with("NS") && name.ends_with("PboardType") {
        // Those that programs write out themselves, too.
        return Some(constant(match name {
            "NSPasteboardTypeString" | "NSStringPboardType" => PLAIN,
            "NSPasteboardTypeFileURL" => drag::FILE,
            "NSPasteboardTypeURL" => "public.url",
            "NSPasteboardTypeRTF" => "public.rtf",
            "NSPasteboardTypeHTML" => "public.html",
            "NSPasteboardTypePDF" => "com.adobe.pdf",
            "NSPasteboardTypePNG" => "public.png",
            "NSPasteboardTypeTIFF" => "public.tiff",
            _ => name,
        }));
    }
    let board = match name.strip_prefix("NSPasteboardName").or_else(|| name.strip_prefix("NS")?.strip_suffix("Pboard")) {
        Some("General") => GENERAL,
        Some("Find") => "Apple CFPasteboard find",
        Some("Drag") => DRAGGED,
        Some("Font") => "Apple CFPasteboard font",
        Some("Ruler") => "Apple CFPasteboard ruler",
        _ => "",
    };
    if !board.is_empty() {
        return Some(constant(board));
    }
    Some(match name {
        "NSApp" => (&raw const APP).cast(),
        "NSAppKitVersionNumber" => found::value(2022.0f64),
        _ => crate::draw::names! { name;
            "NSApplicationMain" super::nib::main; "NSApplicationLoad" load; "NSDisableScreenUpdates" | "NSEnableScreenUpdates" hint; "NSBeep" beep;
            "NSCompareObjects" alike; "NSRunAlertPanel" super::panel::run_plain;
        },
    })
}
/// The way menus and others get to know who the program is.
pub fn title() -> alloc::string::String {
    let bundle = send!(objc::class("NSBundle").cast(), "mainBundle");
    ["CFBundleDisplayName", "CFBundleName"]
        .into_iter()
        .map(|key| send!(bundle, "objectForInfoDictionaryKey:", text::make(key)))
        .find(|&name| objc::is_kind(name, objc::class("NSString")) && send!(name, "length"; usize) > 0)
        .map_or_else(found::program_name, text::shown)
}
