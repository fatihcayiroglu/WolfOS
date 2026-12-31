//! `NSEvent`: what the person does, and what programs tell themselves.

use core::{
    cell::Cell,
    ptr::null_mut,
};

use wolfos_cocoa::{keys::held, shape::Point};

use super::{Known, desk, window};
use crate::{
    found::{self, Held, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept},
};

#[derive(Default)]
pub struct Event {
    pub kind: Cell<usize>,
    /// In its window, from the lower left corner of what is in it.
    pub at: Cell<Point>,
    pub flags: Cell<usize>,
    pub time: Cell<f64>,
    pub window: Known,
    pub key: Cell<u16>,
    pub text: Held,
    pub plain: Held,
    pub clicks: Cell<isize>,
    pub button: Cell<isize>,
    pub by: Cell<Point>,
    pub again: Cell<bool>,
    sub: Cell<i16>,
    data: Cell<(isize, isize)>,
    pub area: Held,
}
keeps!(Event);
impl Event {
    /// What its key writes without Control and the like.
    pub fn plain_char(&self) -> Option<char> {
        text::shown(self.plain.get()).chars().next()
    }
    pub fn plain_is(&self, ch: char) -> bool {
        self.plain_char() == Some(ch)
    }
}

pub const DOWN: usize = 1;
pub const UP: usize = 2;
pub const RIGHT_DOWN: usize = 3;
pub const RIGHT_UP: usize = 4;
pub const MOVED: usize = 5;
pub const DRAGGED: usize = 6;
pub const RIGHT_DRAGGED: usize = 7;
pub const KEY: usize = 10;
pub const KEY_UP: usize = 11;
pub const HELD: usize = 12;
/// NSEventTypeAppKitDefined: the person wants the window closed.
pub const CLOSES: usize = 13;
pub const WHEEL: usize = 22;
pub const OTHER_DOWN: usize = 25;
pub const OTHER_UP: usize = 26;
pub const OTHER_DRAGGED: usize = 27;

pub const CAPS: usize = 1 << 16;
pub const SHIFT: usize = 1 << 17;
pub const CONTROL: usize = 1 << 18;
pub const OPTION: usize = 1 << 19;
pub const COMMAND: usize = 1 << 20;
const BLOCK: usize = 1 << 21;
const FUNCTION: usize = 1 << 23;
/// Those that are held, without what the keys themselves are.
pub const ALL: usize = SHIFT | CONTROL | OPTION | COMMAND;

pub const CLASSES: &[Own] = &[Own { name: "NSEvent", parent: "NSObject", keeps: keeping::<Event>(), does: does! {
    "type" kind; "locationInWindow" place; "modifierFlags" flags; "timestamp" time; "window" its_window; "windowNumber" number; "keyCode" key; "characters" characters; "charactersIgnoringModifiers" plain;
    "clickCount" clicks; "buttonNumber" button; "deltaX" across; "deltaY" down; "deltaZ" none; "deviceDeltaX" across; "deviceDeltaY" down; "deviceDeltaZ" none; "scrollingDeltaX" across; "scrollingDeltaY" down; "hasPreciseScrollingDeltas" no; "isARepeat" again; "subtype" sub;
    "data1" data1; "data2" data2; "copyWithZone:" found::copy_is_itself; "userData" found::none; "trackingArea" area; "pressure" full; "phase" zero; "momentumPhase" zero; "isDirectionInvertedFromDevice" no;
    "eventNumber" zero; "context" found::none;
}, class_does: does! {
    "otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:" other; "keyEventWithType:location:modifierFlags:timestamp:windowNumber:context:characters:charactersIgnoringModifiers:isARepeat:keyCode:" new_key;
    "mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:" new_mouse; "pressedMouseButtons" pressed; "modifierFlags" held_now; "mouseLocation" mouse;
    "doubleClickInterval" twice; "startPeriodicEventsAfterDelay:withPeriod:" super::app::begin_ticks; "stopPeriodicEvents" super::app::end_ticks; "keyRepeatDelay" twice;
} }];

pub fn event(object: Id) -> &'static Event {
    kept::<Event>(object)
}
/// What a Mac calls the keys that are held. Control is what Command is on a
/// Mac: it does what programs have it do. The logo key is Control.
pub fn flags_of(bits: u32) -> usize {
    [(held::SHIFT, SHIFT), (held::CAPS, CAPS), (held::CONTROL, COMMAND), (held::ALT, OPTION), (held::THIRD, OPTION), (held::LOGO, CONTROL)].iter().filter(|one| bits & one.0 != 0).fold(0, |all, one| all | one.1)
}
pub fn new(kind: usize, window: Id, at: Point, flags: usize) -> Id {
    let new = objc::create(objc::class("NSEvent"), 0);
    let it = event(new);
    it.kind.set(kind);
    it.window.set(window);
    it.at.set(at);
    it.flags.set(flags);
    it.time.set(found::up_time());
    objc::autorelease(new)
}
/// A key's flags also say what kind of a key it is.
pub fn key_flags(plain: &str) -> usize {
    match plain.chars().next() {
        Some('\u{f700}'..='\u{f703}') => FUNCTION | BLOCK,
        Some('\u{f704}'..='\u{f8ff}') => FUNCTION,
        _ => 0,
    }
}
#[allow(clippy::too_many_arguments)] // Apple's methods have as many.
extern "C" fn other(_: Id, _: Sel, kind: usize, at: Point, flags: usize, time: f64, _: isize, _: Id, sub: i16, data1: isize, data2: isize) -> Id {
    let new = new(kind, null_mut(), at, flags);
    let it = event(new);
    it.time.set(time);
    it.sub.set(sub);
    it.data.set((data1, data2));
    new
}
#[allow(clippy::too_many_arguments)]
extern "C" fn new_key(_: Id, _: Sel, kind: usize, at: Point, flags: usize, time: f64, number: isize, _: Id, written: Id, plain: Id, again: bool, key: u16) -> Id {
    let new = new(kind, window::numbered(number), at, flags);
    let it = event(new);
    it.time.set(time);
    it.text.set_copy(written);
    it.plain.set_copy(plain);
    it.again.set(again);
    it.key.set(key);
    new
}
#[allow(clippy::too_many_arguments)]
extern "C" fn new_mouse(_: Id, _: Sel, kind: usize, at: Point, flags: usize, time: f64, number: isize, _: Id, _: isize, clicks: isize, _: f32) -> Id {
    let new = new(kind, window::numbered(number), at, flags);
    event(new).time.set(time);
    event(new).clicks.set(clicks);
    new
}
extern "C" fn kind(object: Id, _: Sel) -> usize {
    event(object).kind.get()
}
extern "C" fn place(object: Id, _: Sel) -> Point {
    event(object).at.get()
}
extern "C" fn flags(object: Id, _: Sel) -> usize {
    event(object).flags.get()
}
extern "C" fn time(object: Id, _: Sel) -> f64 {
    event(object).time.get()
}
extern "C" fn its_window(object: Id, _: Sel) -> Id {
    event(object).window.get()
}
extern "C" fn number(object: Id, _: Sel) -> isize {
    window::number_of(event(object).window.get())
}
extern "C" fn key(object: Id, _: Sel) -> u16 {
    event(object).key.get()
}
fn text_or_none(held: &Held) -> Id {
    if held.get().is_null() { text::make("") } else { held.get() }
}
extern "C" fn characters(object: Id, _: Sel) -> Id {
    text_or_none(&event(object).text)
}
extern "C" fn plain(object: Id, _: Sel) -> Id {
    text_or_none(&event(object).plain)
}
extern "C" fn clicks(object: Id, _: Sel) -> isize {
    event(object).clicks.get()
}
extern "C" fn button(object: Id, _: Sel) -> isize {
    event(object).button.get()
}
extern "C" fn across(object: Id, _: Sel) -> f64 {
    event(object).by.get().x
}
extern "C" fn down(object: Id, _: Sel) -> f64 {
    event(object).by.get().y
}
extern "C" fn none(_: Id, _: Sel) -> f64 {
    0.
}
extern "C" fn full(_: Id, _: Sel) -> f32 {
    1.
}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn no(_: Id, _: Sel) -> bool {
    false
}
extern "C" fn again(object: Id, _: Sel) -> bool {
    event(object).again.get()
}
extern "C" fn sub(object: Id, _: Sel) -> i16 {
    event(object).sub.get()
}
extern "C" fn data1(object: Id, _: Sel) -> isize {
    event(object).data.get().0
}
extern "C" fn data2(object: Id, _: Sel) -> isize {
    event(object).data.get().1
}
extern "C" fn area(object: Id, _: Sel) -> Id {
    event(object).area.get()
}
extern "C" fn pressed(_: Id, _: Sel) -> usize {
    super::app::pressed()
}
extern "C" fn held_now(_: Id, _: Sel) -> usize {
    flags_of(desk::holds())
}
extern "C" fn mouse(_: Id, _: Sel) -> Point {
    super::app::mouse()
}
extern "C" fn twice(_: Id, _: Sel) -> f64 {
    super::app::TWICE
}
