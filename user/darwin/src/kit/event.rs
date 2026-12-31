//! `NSEvent`: what the person did, or the program said to itself.

use core::cell::Cell;

use super::app;
use crate::{
    found::{Held, text},
    objc::{self, Id, Own, Sel, does, keeping, keeps, kept, send},
};
use wolfos_cocoa::{keys::held, shape::Point};

pub mod kind {
    pub const LEFT_DOWN: usize = 1;
    pub const LEFT_UP: usize = 2;
    pub const RIGHT_DOWN: usize = 3;
    pub const RIGHT_UP: usize = 4;
    pub const MOVED: usize = 5;
    pub const LEFT_DRAGGED: usize = 6;
    pub const RIGHT_DRAGGED: usize = 7;
    pub const ENTERED: usize = 8;
    pub const EXITED: usize = 9;
    pub const KEY_DOWN: usize = 10;
    pub const KEY_UP: usize = 11;
    pub const HELD: usize = 12;
    /// One of AppKit itself.
    pub const SYSTEM: usize = 13;
    pub const APPLICATION: usize = 15;
    pub const SCROLL: usize = 22;
    pub const OTHER_DOWN: usize = 25;
    pub const OTHER_UP: usize = 26;
    pub const OTHER_DRAGGED: usize = 27;
}
pub mod flag {
    pub const LOCK: usize = 1 << 16;
    pub const SHIFT: usize = 1 << 17;
    pub const CONTROL: usize = 1 << 18;
    pub const OPTION: usize = 1 << 19;
    pub const COMMAND: usize = 1 << 20;
}
/// What is held: the key that says Ctrl is what programs for macOS want Command
/// for, and the one with the logo is Control.
pub fn flags(now: u32) -> usize {
    [(held::LOCK, flag::LOCK), (held::SHIFT, flag::SHIFT), (held::LOGO, flag::CONTROL), (held::ALT, flag::OPTION), (held::CONTROL, flag::COMMAND)]
        .into_iter().filter(|one| now & one.0 != 0).map(|one| one.1).sum()
}

#[derive(Default)]
pub struct Event {
    pub kind: Cell<usize>,
    pub at: Cell<Point>,
    pub flags: Cell<usize>,
    pub time: Cell<f64>,
    pub window: Held,
    pub button: Cell<usize>,
    pub clicks: Cell<usize>,
    pub key: Cell<u16>,
    pub writes: Held,
    pub plain: Held,
    pub again: Cell<bool>,
    pub scroll: Cell<Point>,
    pub sub: Cell<i16>,
    pub data: Cell<[i64; 2]>,
}
keeps!(Event);

pub const CLASSES: &[Own] = &[
    Own { name: "NSEvent", parent: "NSObject", keeps: keeping::<Event>(), does: does! {
        "type" kind; "locationInWindow" at; "modifierFlags" flags_of; "timestamp" time; "window" window; "windowNumber" window_number; "buttonNumber" button; "clickCount" clicks; "keyCode" key;
        "characters" writes; "charactersIgnoringModifiers" plain; "isARepeat" again; "deltaX" delta_x; "deltaY" delta_y; "scrollingDeltaX" scroll_x; "scrollingDeltaY" scroll_y;
        "hasPreciseScrollingDeltas" super::yes; "phase" zero; "momentumPhase" zero; "subtype" sub; "data1" data::<0>; "data2" data::<1>; "copyWithZone:" crate::found::copy_is_itself;
        "context" super::nil; "pressure" pressure;
    }, class_does: does! {
        "otherEventWithType:location:modifierFlags:timestamp:windowNumber:context:subtype:data1:data2:" other;
        "mouseEventWithType:location:modifierFlags:timestamp:windowNumber:context:eventNumber:clickCount:pressure:" mouse;
        "pressedMouseButtons" pressed; "modifierFlags" now_held; "mouseLocation" now_at; "doubleClickInterval" double;
    } },
];

pub fn new(kind: usize) -> Id {
    let new = objc::create(objc::class("NSEvent"), 0);
    let kept = kept::<Event>(new);
    kept.kind.set(kind);
    kept.time.set(app::uptime());
    objc::autorelease(new)
}
pub fn of(event: Id) -> &'static Event {
    kept::<Event>(event)
}

extern "C" fn kind(object: Id, _: Sel) -> usize {
    of(object).kind.get()
}
extern "C" fn at(object: Id, _: Sel) -> Point {
    of(object).at.get()
}
extern "C" fn flags_of(object: Id, _: Sel) -> usize {
    of(object).flags.get()
}
extern "C" fn time(object: Id, _: Sel) -> f64 {
    of(object).time.get()
}
extern "C" fn window(object: Id, _: Sel) -> Id {
    of(object).window.get()
}
extern "C" fn window_number(object: Id, _: Sel) -> i64 {
    send!(of(object).window.get(), "windowNumber"; i64)
}
extern "C" fn button(object: Id, _: Sel) -> usize {
    of(object).button.get()
}
extern "C" fn clicks(object: Id, _: Sel) -> usize {
    of(object).clicks.get()
}
extern "C" fn key(object: Id, _: Sel) -> u16 {
    of(object).key.get()
}
extern "C" fn writes(object: Id, _: Sel) -> Id {
    of(object).writes.get()
}
extern "C" fn plain(object: Id, _: Sel) -> Id {
    of(object).plain.get()
}
extern "C" fn again(object: Id, _: Sel) -> bool {
    of(object).again.get()
}
/// In lines.
extern "C" fn delta_x(object: Id, _: Sel) -> f64 {
    of(object).scroll.get().x / 10.
}
extern "C" fn delta_y(object: Id, _: Sel) -> f64 {
    of(object).scroll.get().y / 10.
}
extern "C" fn scroll_x(object: Id, _: Sel) -> f64 {
    of(object).scroll.get().x
}
extern "C" fn scroll_y(object: Id, _: Sel) -> f64 {
    of(object).scroll.get().y
}
extern "C" fn zero(_: Id, _: Sel) -> usize {
    0
}
extern "C" fn pressure(object: Id, _: Sel) -> f32 {
    if matches!(of(object).kind.get(), kind::LEFT_DOWN | kind::LEFT_DRAGGED) { 1. } else { 0. }
}
extern "C" fn sub(object: Id, _: Sel) -> i16 {
    of(object).sub.get()
}
extern "C" fn data<const N: usize>(object: Id, _: Sel) -> i64 {
    of(object).data.get()[N]
}
#[allow(clippy::too_many_arguments)] // Apple's method has as many.
extern "C" fn other(_: Id, _: Sel, kind: usize, at: Point, flags: usize, time: f64, window: i64, _: Id, sub: i16, a: i64, b: i64) -> Id {
    let new = new(kind);
    let event = of(new);
    event.at.set(at);
    event.flags.set(flags);
    event.time.set(time);
    event.window.set(app::window_by(window));
    event.sub.set(sub);
    event.data.set([a, b]);
    new
}
#[allow(clippy::too_many_arguments)] // Apple's method has as many.
extern "C" fn mouse(_: Id, _: Sel, kind: usize, at: Point, flags: usize, time: f64, window: i64, _: Id, _: i64, clicks: i64, _: f32) -> Id {
    let new = new(kind);
    let event = of(new);
    event.at.set(at);
    event.flags.set(flags);
    event.time.set(time);
    event.window.set(app::window_by(window));
    event.clicks.set(clicks as usize);
    event.button.set(match kind { 3 | 4 | 7 => 1, 25..=27 => 2, _ => 0 });
    new
}
extern "C" fn pressed(_: Id, _: Sel) -> usize {
    app::state().buttons
}
extern "C" fn now_held(_: Id, _: Sel) -> usize {
    flags(app::state().held)
}
extern "C" fn now_at(_: Id, _: Sel) -> Point {
    let (window, at) = {
        let state = app::state();
        (state.under, state.at)
    };
    if window.is_null() { at } else { super::window::to_screen(window, at) }
}
extern "C" fn double(_: Id, _: Sel) -> f64 {
    app::DOUBLE
}
/// What it writes, as units.
pub fn units(event: Id) -> alloc::vec::Vec<u16> {
    text::units(of(event).writes.get())
}
