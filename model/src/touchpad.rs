//! What fingers on a touchpad mean (ADR-0477): moving the pointer, tapping,
//! dragging, scrolling, and the gestures of two and three fingers.
//!
//! Places are in hundredths of a millimetre, so that a gesture is as long on
//! every pad, and times are in milliseconds of a clock that only goes forward.
//! Gestures are told as the keys that do the same, so the desktop has one way
//! to do each thing.
use crate::usb_input::{Event, Queue};

/// Fingers followed at once.
pub const FINGERS: usize = 5;

/// One finger on the pad. Its number stays the same until it is lifted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contact {
    pub id: u32,
    pub x: i32,
    pub y: i32,
}

/// A touch no longer and no farther than this is a tap.
const TAP_MS: u64 = 200;
const TAP_FAR: u32 = 150;
/// A touch this soon after a tap may drag.
const AGAIN_MS: u64 = 250;
/// A touch that begins this soon after a key was typed is a palm.
const TYPING_MS: u64 = 300;
/// Below this a finger is held still: skin moves as it is pressed.
const STILL: u32 = 40;
/// Two fingers scroll after this far, and then a step for every so much.
const SCROLL_FAR: u32 = 100;
const SCROLL_STEP: i32 = 300;
/// How much nearer or farther two fingers get for each step of a pinch.
const PINCH_STEP: i32 = 800;
const PINCH_FAR: u32 = 300;
const SWIPE_FAR: u32 = 1500;

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
const MIDDLE: u8 = 4;

const GUI: u16 = 0xe3;
const ALT: u16 = 0xe2;
const SHIFT: u16 = 0xe1;
const TAB: u16 = 0x2b;
const PLUS: u16 = 0x2e;
const MINUS: u16 = 0x2d;
const DOWN: u16 = 0x51;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meaning {
    /// Not yet clear; a tap, if it ends so.
    Open,
    Move,
    Scroll,
    Pinch,
    /// Done with, or never meant: nothing more until every finger is lifted.
    Over,
}

#[derive(Clone, Copy)]
struct Finger {
    now: Contact,
    from: (i32, i32),
}

pub struct Touchpad {
    fingers: [Option<Finger>; FINGERS],
    meaning: Meaning,
    /// When this touch began, the most fingers of it, and the farthest that
    /// any of them went.
    began: u64,
    most: usize,
    travel: u32,
    seen: u64,
    /// The pad's own button is down, for these buttons.
    pressed: u8,
    /// A tap and then a finger that moves: the left button is held.
    drag: bool,
    /// Until when a new touch goes on from the last tap.
    again: u64,
    /// This touch did, and a moving finger drags.
    second: bool,
    typed: u64,
    /// Parts of a pixel, in thousandths, and of a step.
    rest: (i32, i32),
    turned: i32,
}

fn far(dx: i32, dy: i32) -> u32 {
    let square = |v: i32| u64::from(v.unsigned_abs()).saturating_mul(v.unsigned_abs().into());
    square(dx).saturating_add(square(dy)).isqrt() as u32
}

impl Default for Touchpad {
    fn default() -> Self { Self::new() }
}

impl Touchpad {
    pub const fn new() -> Self {
        Self {
            fingers: [None; FINGERS], meaning: Meaning::Open, began: 0, most: 0, travel: 0, seen: 0, pressed: 0,
            drag: false, again: 0, second: false, typed: 0, rest: (0, 0), turned: 0,
        }
    }

    fn count(&self) -> usize { self.fingers.iter().flatten().count() }

    /// The buttons held now.
    pub fn buttons(&self) -> u8 { self.pressed | if self.drag { LEFT } else { 0 } }

    /// A key was typed on some keyboard.
    pub fn typed(&mut self, now: u64) { self.typed = now + TYPING_MS; }

    /// The pad is gone: nothing stays held.
    pub fn gone(&mut self, out: &mut Queue) {
        if self.buttons() != 0 { out.push(Event::Motion { dx: 0, dy: 0, buttons: 0 }); }
        *self = Self::new();
    }

    /// Every finger on the pad now, and whether the pad itself is pressed.
    pub fn frame(&mut self, now: u64, contacts: &[Contact], pressed: bool, out: &mut Queue) {
        let contacts = &contacts[..contacts.len().min(FINGERS)];
        let passed = now.saturating_sub(self.seen).clamp(1, 50) as i32;
        self.seen = now;
        let before = self.count();
        if before == 0 && !contacts.is_empty() {
            (self.began, self.most, self.travel) = (now, 0, 0);
            self.second = now < self.again;
            self.meaning = if now < self.typed { Meaning::Over } else { Meaning::Open };
        }
        let (moved, same) = self.follow(contacts);
        self.most = self.most.max(contacts.len());
        self.button(pressed, contacts.len(), out);
        if contacts.is_empty() {
            if before != 0 { self.lifted(now, out); }
            return;
        }
        if !same {
            // Fingers came or went: what they did till then is no movement,
            // and a second one may begin to mean something else.
            if self.meaning == Meaning::Move && contacts.len() > 1 && self.buttons() == 0 { self.meaning = Meaning::Open; }
            for finger in self.fingers.iter_mut().flatten() { finger.from = (finger.now.x, finger.now.y); }
            self.turned = 0;
            return;
        }
        if self.pressed != 0 && self.meaning != Meaning::Over {
            // One finger presses while another moves.
            self.meaning = Meaning::Move;
        }
        match self.meaning {
            Meaning::Open => self.make_out(out),
            Meaning::Move if self.pressed != 0 || contacts.len() == 1 => self.push(moved, passed, out),
            Meaning::Scroll if contacts.len() == 2 => {
                self.turned += moved.1;
                // The page goes with the fingers.
                let steps = self.turned / SCROLL_STEP;
                self.turned -= steps * SCROLL_STEP;
                if steps != 0 { out.push(Event::Wheel { steps: -steps }); }
            }
            Meaning::Pinch if contacts.len() == 2 => {
                let steps = (self.apart(true) as i32 - self.apart(false) as i32 - self.turned) / PINCH_STEP;
                self.turned += steps * PINCH_STEP;
                for _ in 0..steps.unsigned_abs() { keys(out, &[GUI, if steps > 0 { PLUS } else { MINUS }]); }
            }
            _ => {}
        }
    }

    /// Take the contacts in. How far they moved (the one that moved most,
    /// or all of them on average with more than one and no button), and
    /// whether they are the same fingers as before.
    fn follow(&mut self, contacts: &[Contact]) -> ((i32, i32), bool) {
        let mut next = [None; FINGERS];
        let (mut same, mut sum, mut most) = (contacts.len() == self.count(), (0i32, 0i32), (0i32, 0i32));
        for (slot, &contact) in next.iter_mut().zip(contacts) {
            let old = self.fingers.iter().flatten().find(|finger| finger.now.id == contact.id);
            let from = old.map_or((contact.x, contact.y), |finger| finger.from);
            if let Some(old) = old {
                let (dx, dy) = (contact.x.saturating_sub(old.now.x), contact.y.saturating_sub(old.now.y));
                sum = (sum.0.saturating_add(dx), sum.1.saturating_add(dy));
                if far(dx, dy) > far(most.0, most.1) { most = (dx, dy); }
            } else {
                same = false;
            }
            self.travel = self.travel.max(far(contact.x.saturating_sub(from.0), contact.y.saturating_sub(from.1)));
            *slot = Some(Finger { now: contact, from });
        }
        self.fingers = next;
        let n = contacts.len().max(1) as i32;
        (if self.pressed != 0 { most } else { (sum.0 / n, sum.1 / n) }, same)
    }

    fn button(&mut self, pressed: bool, fingers: usize, out: &mut Queue) {
        if pressed == (self.pressed != 0) { return; }
        self.pressed = match (pressed, fingers) {
            (false, _) => 0,
            (true, 0 | 1) => LEFT,
            (true, 2) => RIGHT,
            _ => MIDDLE,
        };
        // What presses the pad is no tap when it is lifted, nor a scroll.
        self.drag = false;
        self.second = false;
        if self.meaning != Meaning::Over { self.meaning = if pressed { Meaning::Move } else { Meaning::Over }; }
        out.push(Event::Motion { dx: 0, dy: 0, buttons: self.buttons() });
        if !pressed && fingers == 1 { self.meaning = Meaning::Move; }
    }

    /// Every finger was lifted.
    fn lifted(&mut self, now: u64, out: &mut Queue) {
        if core::mem::take(&mut self.drag) {
            out.push(Event::Motion { dx: 0, dy: 0, buttons: self.buttons() });
        } else if self.meaning == Meaning::Open && self.pressed == 0 && self.travel <= TAP_FAR && now.saturating_sub(self.began) <= TAP_MS {
            let buttons = match self.most { 1 => LEFT, 2 => RIGHT, _ => MIDDLE };
            for buttons in [buttons, 0] { out.push(Event::Motion { dx: 0, dy: 0, buttons }); }
            self.again = if self.most == 1 { now + AGAIN_MS } else { 0 };
        }
        (self.meaning, self.rest, self.turned) = (Meaning::Open, (0, 0), 0);
    }

    /// How far apart the first two fingers are now, or were at the start.
    fn apart(&self, now: bool) -> u32 {
        let mut fingers = self.fingers.iter().flatten().map(|f| if now { (f.now.x, f.now.y) } else { f.from });
        match (fingers.next(), fingers.next()) {
            (Some(a), Some(b)) => far(a.0.saturating_sub(b.0), a.1.saturating_sub(b.1)),
            _ => 0,
        }
    }

    /// See whether the touch means something by now.
    fn make_out(&mut self, out: &mut Queue) {
        let n = self.count() as i32;
        let sum = self.fingers.iter().flatten().fold((0i32, 0i32), |sum, f| {
            (sum.0.saturating_add(f.now.x.saturating_sub(f.from.0)), sum.1.saturating_add(f.now.y.saturating_sub(f.from.1)))
        });
        let (dx, dy) = (sum.0 / n, sum.1 / n);
        match n {
            1 if far(dx, dy) > STILL && self.most == 1 => {
                self.meaning = Meaning::Move;
                if core::mem::take(&mut self.second) {
                    self.drag = true;
                    out.push(Event::Motion { dx: 0, dy: 0, buttons: self.buttons() });
                }
            }
            2 if self.most == 2 => {
                let spread = self.apart(true).abs_diff(self.apart(false));
                if spread > PINCH_FAR && spread > far(dx, dy) {
                    self.meaning = Meaning::Pinch;
                } else if far(dx, dy) > SCROLL_FAR {
                    self.meaning = Meaning::Scroll;
                }
                self.turned = 0;
            }
            3.. if far(dx, dy) > SWIPE_FAR => {
                self.meaning = Meaning::Over;
                match (dx.unsigned_abs() > dy.unsigned_abs(), dx > 0, dy > 0) {
                    (true, true, _) => keys(out, &[ALT, TAB]),
                    (true, false, _) => keys(out, &[ALT, SHIFT, TAB]),
                    (false, _, false) => keys(out, &[GUI]),
                    (false, _, true) => keys(out, &[GUI, DOWN]),
                }
            }
            _ => {}
        }
    }

    /// Move the pointer: slowly pixel by pixel, fast across the screen.
    fn push(&mut self, (dx, dy): (i32, i32), passed: i32, out: &mut Queue) {
        let speed = far(dx, dy).min(10_000) as i32 / passed;
        let gain = (60 + 15 * speed).min(400);
        let along = |rest: &mut i32, by: i32| {
            let all = by.clamp(-20_000, 20_000) * gain + *rest;
            *rest = all % 1000;
            all / 1000
        };
        let (dx, dy) = (along(&mut self.rest.0, dx), along(&mut self.rest.1, dy));
        if (dx, dy) != (0, 0) { out.push(Event::Motion { dx, dy, buttons: self.buttons() }); }
    }
}

/// Press these keys one after another and let them go the other way round.
fn keys(out: &mut Queue, usages: &[u16]) {
    for &usage in usages { out.push(Event::Key { usage, down: true }); }
    for &usage in usages.iter().rev() { out.push(Event::Key { usage, down: false }); }
}

/// The frames of a pad that tells of some fingers a report: a frame is whole
/// when as many came as its first report said.
#[derive(Clone, Copy)]
pub struct Frames {
    contacts: [Contact; FINGERS],
    len: usize,
    left: u32,
}

impl Default for Frames {
    fn default() -> Self { Self::new() }
}

impl Frames {
    pub const fn new() -> Self { Self { contacts: [Contact { id: 0, x: 0, y: 0 }; FINGERS], len: 0, left: 0 } }

    /// One report: `said` is its count of contacts in the frame, 0 in those
    /// that go on, and `slots` what each of its places for a finger holds,
    /// None for one that is lifted or is no finger. The frame, once whole.
    pub fn report(&mut self, said: u32, slots: impl Iterator<Item = Option<Contact>>) -> Option<&[Contact]> {
        if said != 0 || self.left == 0 { (self.len, self.left) = (0, said); }
        let mut read = 0;
        for slot in slots {
            // What is behind the last contact means nothing.
            if read == self.left { break; }
            read += 1;
            if let (Some(contact), Some(place)) = (slot, self.contacts.get_mut(self.len)) {
                *place = contact;
                self.len += 1;
            }
        }
        self.left -= read;
        (self.left == 0 || read == 0).then(|| {
            self.left = 0;
            &self.contacts[..self.len]
        })
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::{vec, vec::Vec};

    struct Pad { pad: Touchpad, out: Queue, now: u64 }

    impl Pad {
        fn new() -> Self { Self { pad: Touchpad::new(), out: Queue::new(), now: 1000 } }
        fn at(&mut self, places: &[(i32, i32)], pressed: bool) {
            self.now += 10;
            let contacts: Vec<_> = places.iter().enumerate().map(|(id, &(x, y))| Contact { id: id as u32, x, y }).collect();
            self.pad.frame(self.now, &contacts, pressed, &mut self.out);
        }
        /// Fingers that all go the same way, and are then lifted.
        fn stroke(&mut self, from: &[(i32, i32)], by: (i32, i32), steps: i32) {
            self.go(from, by, steps, false);
            self.at(&[], false);
        }
        fn go(&mut self, from: &[(i32, i32)], by: (i32, i32), steps: i32, pressed: bool) {
            for step in 0..=steps {
                let places: Vec<_> = from.iter().map(|&(x, y)| (x + by.0 * step, y + by.1 * step)).collect();
                self.at(&places, pressed);
            }
        }
        fn events(&mut self) -> Vec<Event> { core::iter::from_fn(|| self.out.pop()).collect() }
        fn tap(&mut self, fingers: usize) {
            let places: Vec<_> = (0..fingers as i32).map(|n| (1000 + 2000 * n, 1000)).collect();
            for _ in 0..5 { self.at(&places, false); }
            self.at(&[], false);
        }
    }

    fn motion(buttons: u8) -> Event { Event::Motion { dx: 0, dy: 0, buttons } }

    fn typed(events: &[Event]) -> Vec<(u16, bool)> {
        events.iter().map(|event| match *event { Event::Key { usage, down } => (usage, down), other => panic!("{other:?}") }).collect()
    }

    #[test]
    fn one_finger_moves_the_pointer_farther_the_faster_it_goes() {
        let across = |by: i32, steps: i32| {
            let mut pad = Pad::new();
            pad.stroke(&[(0, 0)], (by, -by / 2), steps);
            pad.events().iter().fold((0, 0), |sum, event| match *event {
                Event::Motion { dx, dy, buttons: 0 } => (sum.0 + dx, sum.1 + dy),
                other => panic!("{other:?}"),
            })
        };
        let (slow, fast) = (across(10, 400), across(200, 20));
        // 40 mm each: about 60 pixels a centimetre slowly, more in a hurry.
        assert!((200..=320).contains(&slow.0) && fast.0 > 3 * slow.0 && fast.0 < 1700, "{slow:?} {fast:?}");
        assert!((slow.0 / 2 + slow.1).abs() <= 6 && (fast.0 / 2 + fast.1).abs() <= 3);
        // A finger that only rests there moves nothing, whatever its tremor.
        let mut pad = Pad::new();
        for n in 0..100 { pad.at(&[(5000 + n % 3 * 10, 5000 - n % 2 * 15)], false); }
        pad.at(&[], false);
        assert_eq!(pad.events(), vec![]);
    }

    #[test]
    fn taps_click_by_the_number_of_fingers() {
        for (fingers, button) in [(1, 1), (2, 2), (3, 4), (4, 4)] {
            let mut pad = Pad::new();
            pad.tap(fingers);
            assert_eq!(pad.events(), vec![motion(button), motion(0)]);
        }
        // Two that do not come and go together are still two.
        let mut pad = Pad::new();
        pad.at(&[(0, 0)], false);
        pad.at(&[(0, 0), (3000, 0)], false);
        pad.at(&[(0, 0)], false);
        pad.at(&[], false);
        assert_eq!(pad.events(), vec![motion(2), motion(0)]);
        // Long, or a stroke: no click.
        for (by, steps) in [(0, 30), (30, 10)] {
            let mut pad = Pad::new();
            pad.stroke(&[(0, 0)], (by, 0), steps);
            assert!(pad.events().iter().all(|event| matches!(event, Event::Motion { buttons: 0, .. })));
        }
    }

    #[test]
    fn a_tap_and_a_moving_finger_drag_and_two_taps_click_twice() {
        let mut pad = Pad::new();
        pad.tap(1);
        pad.go(&[(0, 0)], (50, 0), 10, false);
        assert_eq!(pad.pad.buttons(), 1);
        pad.at(&[], false);
        let events = pad.events();
        assert_eq!((&events[..3], events.last()), (&[motion(1), motion(0), motion(1)][..], Some(&motion(0))));
        assert!(events[3..events.len() - 1].iter().all(|event| matches!(event, Event::Motion { dx: 1.., buttons: 1, .. })));
        pad.now += 1000;
        pad.tap(1);
        pad.tap(1);
        assert_eq!(pad.events(), [motion(1), motion(0)].repeat(2));
        // Later it only moves.
        pad.now += AGAIN_MS;
        pad.stroke(&[(0, 0)], (50, 0), 10);
        assert!(pad.events().iter().all(|event| matches!(event, Event::Motion { buttons: 0, .. })));
    }

    #[test]
    fn two_fingers_scroll_with_the_page_and_pinch() {
        let steps = |by| {
            let mut pad = Pad::new();
            pad.stroke(&[(1000, 4000), (3000, 4100)], by, 60);
            pad.events().iter().map(|event| match event { Event::Wheel { steps } => *steps, other => panic!("{other:?}") }).sum::<i32>()
        };
        // 30 mm up show what is below, and the other way round.
        assert_eq!((steps((0, -50)), steps((0, 50)), steps((50, 0))), (9, -9, 0));
        // The finger that is lifted last does not move the pointer.
        let mut pad = Pad::new();
        pad.go(&[(1000, 4000), (3000, 4000)], (0, -50), 30, false);
        pad.events();
        pad.go(&[(1000, 2500)], (80, 0), 30, false);
        pad.at(&[], false);
        assert_eq!(pad.events(), vec![]);
        for (by, key) in [(40, PLUS), (-40, MINUS)] {
            let mut pad = Pad::new();
            for step in 0..=30 { pad.at(&[(3000 - by * step, 3000), (6000 + by * step, 3000)], false); }
            pad.at(&[], false);
            let events = typed(&pad.events());
            let one = [(GUI, true), (key, true), (key, false), (GUI, false)];
            assert_eq!(events, one.repeat(events.len() / 4), "{by}");
            assert_eq!(events.len() / 4, 2400 / PINCH_STEP as usize);
        }
    }

    #[test]
    fn three_fingers_swipe_once() {
        for (by, usages) in [
            ((100, 10), &[ALT, TAB][..]),
            ((-100, 10), &[ALT, SHIFT, TAB]),
            ((10, -100), &[GUI]),
            ((-10, 100), &[GUI, DOWN]),
        ] {
            let mut pad = Pad::new();
            pad.stroke(&[(1000, 5000), (3000, 5000), (5000, 5000)], by, 40);
            let down = usages.iter().map(|&usage| (usage, true));
            let up = usages.iter().rev().map(|&usage| (usage, false));
            assert_eq!(typed(&pad.events()), down.chain(up).collect::<Vec<_>>());
        }
    }

    #[test]
    fn the_pads_own_button_presses_and_drags() {
        let mut pad = Pad::new();
        pad.go(&[(1000, 1000)], (0, 0), 3, false);
        pad.go(&[(1000, 1000)], (0, 0), 3, true);
        // Held by one finger, another one moves.
        pad.go(&[(1000, 1000), (4000, 1000)], (0, 0), 1, true);
        for step in 1..10 { pad.at(&[(1000, 1000), (4000 + 100 * step, 1000)], true); }
        pad.at(&[(1000, 1000)], true);
        pad.at(&[(1000, 1000)], false);
        pad.at(&[], false);
        let events = pad.events();
        assert_eq!((events[0], *events.last().unwrap()), (motion(1), motion(0)));
        assert!(matches!(events[1..events.len() - 1], [Event::Motion { dx: 100.., dy: 0, buttons: 1 }]), "{events:?}");
        for (fingers, button) in [(&[(0, 0), (2000, 0)][..], 2), (&[(0, 0), (2000, 0), (4000, 0)], 4)] {
            let mut pad = Pad::new();
            pad.at(fingers, false);
            pad.at(fingers, true);
            pad.at(fingers, false);
            pad.at(&[], false);
            assert_eq!(pad.events(), vec![motion(button), motion(0)]);
        }
        // Pulled out while it was held.
        let mut pad = Pad::new();
        pad.at(&[(0, 0)], true);
        pad.pad.gone(&mut pad.out);
        pad.pad.gone(&mut pad.out);
        assert_eq!(pad.events(), vec![motion(1), motion(0)]);
    }

    #[test]
    fn a_palm_while_typing_does_nothing() {
        let mut pad = Pad::new();
        pad.pad.typed(pad.now);
        pad.stroke(&[(0, 0)], (100, 0), 10);
        pad.tap(1);
        assert_eq!(pad.events(), vec![]);
        pad.now += TYPING_MS;
        pad.tap(1);
        assert_eq!(pad.events(), vec![motion(1), motion(0)]);
    }

    #[test]
    fn a_frame_in_several_reports_is_put_together() {
        let contact = |id| Contact { id, x: id as i32, y: 0 };
        let mut frames = Frames::new();
        assert_eq!(frames.report(3, [Some(contact(1)), Some(contact(2))].into_iter()), None);
        assert_eq!(frames.report(0, [Some(contact(3)), Some(contact(99))].into_iter()), Some(&[contact(1), contact(2), contact(3)][..]));
        // One of two is lifted; then none is left.
        assert_eq!(frames.report(2, [None, Some(contact(2))].into_iter()), Some(&[contact(2)][..]));
        assert_eq!(frames.report(1, [None].into_iter()), Some(&[][..]));
        // A new frame before the last was whole takes its place.
        assert_eq!(frames.report(4, [Some(contact(1))].into_iter()), None);
        assert_eq!(frames.report(1, [Some(contact(7))].into_iter()), Some(&[contact(7)][..]));
        // More than can be followed.
        assert_eq!(frames.report(9, (0..9).map(|id| Some(contact(id)))).map(<[_]>::len), Some(FINGERS));
        assert_eq!(frames.report(u32::MAX, core::iter::empty()).map(<[_]>::len), Some(0));
    }

    /// Whatever a pad tells, nothing overflows and no button or key stays
    /// down once no finger is there.
    #[test]
    fn any_frames_leave_nothing_held() {
        let mut seed = 0x2545_f491u32;
        let mut random = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for round in 0..300 {
            let mut pad = Pad::new();
            for _ in 0..80 {
                let wild = round % 3 == 0;
                let contacts: Vec<_> = (0..random() % 8).map(|_| Contact {
                    id: random() % 6,
                    x: if wild { random() as i32 } else { (random() % 10_000) as i32 },
                    y: if wild { random() as i32 } else { (random() % 6000) as i32 },
                }).collect();
                pad.now += u64::from(random() % 40);
                pad.pad.frame(pad.now, &contacts, random() % 4 == 0, &mut pad.out);
                if random() % 9 == 0 { pad.pad.typed(pad.now); }
                pad.events();
            }
            pad.pad.frame(pad.now, &[Contact { id: 1, x: 0, y: 0 }], false, &mut pad.out);
            pad.at(&[], false);
            assert_eq!(pad.pad.buttons(), 0);
            let mut down = Vec::new();
            for event in pad.events() {
                match event {
                    Event::Key { usage, down: true } => down.push(usage),
                    Event::Key { usage, down: false } => assert_eq!(down.pop(), Some(usage)),
                    _ => {}
                }
            }
            assert_eq!(down, vec![]);
        }
    }
}
