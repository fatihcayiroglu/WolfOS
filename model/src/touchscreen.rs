//! What fingers on a touch screen mean (ADR-0485). One finger is the pointer:
//! a tap clicks where it is, a finger that is held clicks right, one that
//! moves drags. With more, it is a touchpad's gestures (ADR-0477), at the
//! place where they are made.
use crate::touchpad::{Contact, Touchpad};
use crate::usb_input::{Event, Queue, place};

const LEFT: u8 = 1;
const RIGHT: u8 = 2;
/// A finger rolls a little as it is put down and lifted: 2 mm.
const STILL: u32 = 200;
/// Held for this long, it clicks right.
const HELD_MS: u64 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Free,
    /// One finger, which may still become anything.
    Down { first: Contact, last: Contact, since: u64 },
    /// It drags: this finger, where it was last.
    Drag { id: u32, at: (i32, i32) },
    /// Several fingers.
    Several,
    /// Done with: nothing more until every finger is lifted.
    Over,
}

pub struct Touchscreen {
    state: State,
    several: Touchpad,
    /// How large it is, in hundredths of a millimetre.
    size: (i32, i32),
}

impl Touchscreen {
    pub const fn new(size: (i32, i32)) -> Self {
        Self { state: State::Free, several: Touchpad::new(), size }
    }

    fn point(&self, (x, y): (i32, i32), buttons: u8, out: &mut Queue) {
        if let (Some(x), Some(y)) = (place(x, 0, self.size.0), place(y, 0, self.size.1)) {
            out.push(Event::Place { x, y, buttons });
        }
    }

    fn click(&self, at: (i32, i32), button: u8, out: &mut Queue) {
        // There first, so that what is under it knows before it is clicked.
        for buttons in [0, button, 0] { self.point(at, buttons, out); }
    }

    /// The screen is gone: nothing stays held.
    pub fn gone(&mut self, out: &mut Queue) {
        if let State::Drag { at, .. } = self.state { self.point(at, 0, out); }
        self.several.gone(out);
        self.state = State::Free;
    }

    /// Every finger on the screen now. A frame without any is told once.
    pub fn frame(&mut self, now: u64, contacts: &[Contact], out: &mut Queue) {
        self.state = match (self.state, contacts) {
            (State::Free, []) => State::Free,
            (State::Down { first, .. }, []) => {
                self.click((first.x, first.y), LEFT, out);
                State::Free
            }
            (State::Several, []) => {
                self.several.frame(now, &[], false, out);
                State::Free
            }
            (State::Over, []) => State::Free,
            (State::Free, &[one]) => State::Down { first: one, last: one, since: now },
            (State::Down { first, since, .. }, &[one]) if one.id == first.id => {
                let square = |a: i32, b: i32| u64::from(a.abs_diff(b)).pow(2);
                if square(one.x, first.x) + square(one.y, first.y) > u64::from(STILL).pow(2) {
                    self.point((first.x, first.y), 0, out);
                    self.point((first.x, first.y), LEFT, out);
                    self.point((one.x, one.y), LEFT, out);
                    State::Drag { id: one.id, at: (one.x, one.y) }
                } else {
                    State::Down { first, last: one, since }
                }
            }
            // Another finger without the first having been seen to leave.
            (State::Down { .. }, [_]) => State::Over,
            (State::Free | State::Down { .. }, several) => {
                // The gesture is for what is under the first finger.
                self.point((several[0].x, several[0].y), 0, out);
                self.several.frame(now, several, false, out);
                State::Several
            }
            (State::Drag { id, at }, contacts) => match contacts.iter().find(|contact| contact.id == id) {
                Some(contact) => {
                    self.point((contact.x, contact.y), LEFT, out);
                    State::Drag { id, at: (contact.x, contact.y) }
                }
                None => {
                    self.point(at, 0, out);
                    if contacts.is_empty() { State::Free } else { State::Over }
                }
            },
            (State::Several, contacts) => {
                self.several.frame(now, contacts, false, out);
                State::Several
            }
            (State::Over, _) => State::Over,
        };
    }

    /// Whether `tick` waits for something.
    pub fn waits(&self) -> bool {
        matches!(self.state, State::Down { .. })
    }

    /// Time went by: a screen need not tell of a finger that holds still.
    pub fn tick(&mut self, now: u64, out: &mut Queue) {
        if let State::Down { last, since, .. } = self.state
            && now >= since + HELD_MS
        {
            self.click((last.x, last.y), RIGHT, out);
            self.state = State::Over;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{vec, vec::Vec};

    /// 327.67 by 163.83 mm, so that one hundredth is one step across.
    const SIZE: (i32, i32) = (0x7fff, 0x3fff);

    struct Glass(Touchscreen, u64, Queue);

    impl Glass {
        fn new() -> Self { Self(Touchscreen::new(SIZE), 1000, Queue::new()) }
        fn at(&mut self, fingers: &[(u32, i32, i32)]) -> Vec<Event> {
            self.1 += 10;
            let contacts: Vec<_> = fingers.iter().map(|&(id, x, y)| Contact { id, x, y }).collect();
            self.0.frame(self.1, &contacts, &mut self.2);
            self.0.tick(self.1, &mut self.2);
            core::iter::from_fn(|| self.2.pop()).collect()
        }
        fn wait(&mut self, ms: u64) -> Vec<Event> {
            self.1 += ms;
            self.0.tick(self.1, &mut self.2);
            core::iter::from_fn(|| self.2.pop()).collect()
        }
    }

    fn there(x: u16, y: u16, buttons: u8) -> Event { Event::Place { x, y: (u32::from(y) * 0x7fff / 0x3fff) as u16, buttons } }

    #[test]
    fn a_tap_clicks_where_it_is() {
        let mut glass = Glass::new();
        assert!(glass.at(&[(3, 1000, 2000)]).is_empty());
        assert!(glass.at(&[(3, 1100, 2050)]).is_empty());
        assert_eq!(glass.at(&[]), [there(1000, 2000, 0), there(1000, 2000, LEFT), there(1000, 2000, 0)]);
        assert!(glass.at(&[]).is_empty());
        assert!(glass.wait(5000).is_empty());
    }

    #[test]
    fn a_finger_that_is_held_clicks_right_once() {
        let mut glass = Glass::new();
        assert!(!glass.0.waits());
        glass.at(&[(1, 500, 600)]);
        assert!(glass.wait(480).is_empty() && glass.0.waits());
        assert_eq!(glass.wait(30), [there(500, 600, 0), there(500, 600, RIGHT), there(500, 600, 0)]);
        assert!(glass.wait(5000).is_empty() && !glass.0.waits());
        assert!(glass.at(&[(1, 9000, 600)]).is_empty());
        assert!(glass.at(&[]).is_empty());
        glass.at(&[(1, 500, 600)]);
        assert_eq!(glass.at(&[]).len(), 3);
    }

    #[test]
    fn one_that_moves_drags_from_where_it_began() {
        let mut glass = Glass::new();
        glass.at(&[(1, 500, 600)]);
        assert_eq!(glass.at(&[(1, 800, 600)]), [there(500, 600, 0), there(500, 600, LEFT), there(800, 600, LEFT)]);
        assert!(glass.wait(5000).is_empty());
        // Others on the glass change nothing, whatever their order.
        assert_eq!(glass.at(&[(2, 9000, 9000), (1, 900, 700)]), [there(900, 700, LEFT)]);
        assert_eq!(glass.at(&[(2, 9000, 9000)]), [there(900, 700, 0)]);
        assert!(glass.at(&[(2, 100, 100)]).is_empty());
        assert!(glass.at(&[]).is_empty());
        // Pulled out while it drags.
        glass.at(&[(1, 500, 600)]);
        glass.at(&[(1, 800, 600)]);
        glass.0.gone(&mut glass.2);
        assert_eq!(glass.2.pop(), Some(there(800, 600, 0)));
    }

    #[test]
    fn several_fingers_are_a_touchpads_where_they_are() {
        let mut glass = Glass::new();
        glass.at(&[(1, 500, 600)]);
        assert_eq!(glass.at(&[(1, 500, 600), (2, 2500, 600)]), [there(500, 600, 0)]);
        assert_eq!(glass.at(&[]), [RIGHT, 0].map(|buttons| Event::Motion { dx: 0, dy: 0, buttons }));
        let mut turned = 0;
        for step in 0..40 {
            for event in glass.at(&[(1, 500, 6000 - 50 * step), (2, 2500, 6000 - 50 * step)]) {
                match event {
                    Event::Wheel { steps } => turned += steps,
                    Event::Place { buttons: 0, .. } if step == 0 => {}
                    other => panic!("{other:?}"),
                }
            }
        }
        assert!((4..=7).contains(&turned), "{turned}");
        // One finger that is left does not click, drag or scroll.
        assert!(glass.at(&[(1, 500, 4000)]).is_empty());
        assert!(glass.at(&[(1, 9000, 4000)]).is_empty());
        assert!(glass.wait(5000).is_empty());
        assert!(glass.at(&[]).is_empty());
    }

    /// Whatever the glass tells, nothing stays held once it is free or gone.
    #[test]
    fn random_fingers_leave_nothing_held() {
        let mut seed = 1u32;
        let mut random = |below: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % below
        };
        for _ in 0..300 {
            let (mut glass, mut held, mut keys) = (Glass::new(), (0, 0), vec![]);
            for step in 0..60 {
                let fingers: Vec<_> = (0..random(5)).map(|_| (random(4), random(70_000) as i32 - 100, random(20_000) as i32)).collect();
                let mut events = if step == 59 { glass.at(&[]) } else { glass.at(&fingers) };
                events.extend(glass.wait(random(300).into()));
                for event in events {
                    match event {
                        Event::Place { buttons, .. } => held.0 = buttons,
                        Event::Motion { buttons, .. } => held.1 = buttons,
                        Event::Key { usage, down: true } => keys.push(usage),
                        Event::Key { usage, down: false } => keys.retain(|key| *key != usage),
                        Event::Wheel { .. } => {}
                    }
                }
            }
            assert_eq!((held, keys), ((0, 0), vec![]));
        }
    }
}
