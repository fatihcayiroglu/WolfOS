//! What USB keyboards and pointers tell the desktop: a bounded queue of key
//! and pointer events, and the repeating of a held key, which a USB keyboard
//! leaves to its host (HID 1.11, 7.2.4) where a PS/2 one does it itself.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A key by its HID usage; again `down` while it repeats.
    Key { usage: u16, down: bool },
    /// A mouse moved by this much, and the buttons now held.
    Motion { dx: i32, dy: i32, buttons: u8 },
    /// A wheel was turned by this many steps, positive towards the user.
    Wheel { steps: i32 },
    /// A tablet is at this 32768th of the screen each way.
    Place { x: u16, y: u16, buttons: u8 },
}

const QUEUE: usize = 128;
const RELEASES: usize = 32;

/// Events in order. Movement joins the movement before it, so it cannot fill
/// the queue, but not the one that pressed or let go a button, which happens
/// where it did; a queue full all the same loses the newest and counts them.
pub struct Queue {
    events: [Event; QUEUE],
    first: usize,
    len: usize,
    lost: u32,
    /// The buttons after the last movement and the last place, and whether
    /// the last event changed them.
    buttons: [u8; 2],
    pressed: bool,
}

impl Queue {
    pub const fn new() -> Self {
        Self { events: [Event::Key { usage: 0, down: false }; QUEUE], first: 0, len: 0, lost: 0, buttons: [0; 2], pressed: false }
    }

    pub fn push(&mut self, event: Event) {
        if let Some(last) = self.len.checked_sub(1) {
            let last = &mut self.events[(self.first + last) % QUEUE];
            match (last, event) {
                (Event::Motion { dx, dy, buttons }, Event::Motion { dx: x, dy: y, buttons: now }) if *buttons == now && !self.pressed => {
                    (*dx, *dy) = (dx.saturating_add(x), dy.saturating_add(y));
                    return;
                }
                (Event::Wheel { steps }, Event::Wheel { steps: more }) => {
                    *steps = steps.saturating_add(more);
                    return;
                }
                (Event::Place { x, y, buttons }, Event::Place { x: to_x, y: to_y, buttons: now }) if *buttons == now && !self.pressed => {
                    (*x, *y) = (to_x, to_y);
                    return;
                }
                _ => {}
            }
        }
        // The last places are for keys let go: none may stay held down.
        let full = if matches!(event, Event::Key { down: false, .. }) { QUEUE } else { QUEUE - RELEASES };
        if self.len >= full {
            self.lost = self.lost.saturating_add(1);
            return;
        }
        self.events[(self.first + self.len) % QUEUE] = event;
        self.len += 1;
        self.pressed = match event {
            Event::Motion { buttons, .. } => core::mem::replace(&mut self.buttons[0], buttons) != buttons,
            Event::Place { buttons, .. } => core::mem::replace(&mut self.buttons[1], buttons) != buttons,
            _ => false,
        };
    }

    pub fn pop(&mut self) -> Option<Event> {
        let event = (self.len > 0).then(|| self.events[self.first])?;
        self.first = (self.first + 1) % QUEUE;
        self.len -= 1;
        Some(event)
    }

    pub const fn lost(&self) -> u32 {
        self.lost
    }
}

impl Default for Queue {
    fn default() -> Self {
        Self::new()
    }
}

/// The key that repeats: the last one pressed, half a second after that and
/// then 25 times a second, until it or another key changes. Times are in
/// milliseconds of any clock that only goes forward.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Repeat {
    held: Option<(u16, u64)>,
}

const DELAY: u64 = 500;
const PERIOD: u64 = 40;

impl Repeat {
    pub const fn new() -> Self {
        Self { held: None }
    }

    pub fn key(&mut self, usage: u16, down: bool, now: u64) {
        // Modifiers and the locks do not repeat.
        let repeats = !matches!(usage, 0xe0..=0xe7 | 0x39 | 0x47 | 0x53);
        if down && repeats {
            self.held = Some((usage, now + DELAY));
        } else if self.held.is_some_and(|(held, _)| held == usage) {
            self.held = None;
        }
    }

    /// Whether a key is held that repeats.
    pub fn running(&self) -> bool {
        self.held.is_some()
    }

    /// The key to press again now. One step at a time: a desktop that was
    /// busy for long does not type a burst.
    pub fn due(&mut self, now: u64) -> Option<u16> {
        let (usage, at) = self.held.as_mut()?;
        if now < *at {
            return None;
        }
        *at = now + PERIOD;
        Some(*usage)
    }
}

/// Where in 32768 steps `value` is between `min` and `max`, as the report
/// descriptor gives them; outside is at the edge.
pub fn place(value: i32, min: i32, max: i32) -> Option<u16> {
    if max <= min {
        return None;
    }
    let (value, min, max) = (i64::from(value.clamp(min, max)), i64::from(min), i64::from(max));
    u16::try_from((value - min) * 0x7fff / (max - min)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn movement_joins_and_keys_stay_in_order() {
        let mut queue = Queue::new();
        for _ in 0..1000 {
            queue.push(Event::Motion { dx: 2, dy: -1, buttons: 0 });
        }
        queue.push(Event::Motion { dx: 1, dy: 1, buttons: 1 });
        queue.push(Event::Key { usage: 4, down: true });
        for steps in [3, -1] {
            queue.push(Event::Wheel { steps });
        }
        queue.push(Event::Place { x: 1, y: 2, buttons: 0 });
        queue.push(Event::Place { x: 3, y: 4, buttons: 0 });
        queue.push(Event::Place { x: 3, y: 4, buttons: 1 });
        for want in [
            Event::Motion { dx: 2000, dy: -1000, buttons: 0 },
            Event::Motion { dx: 1, dy: 1, buttons: 1 },
            Event::Key { usage: 4, down: true },
            Event::Wheel { steps: 2 },
            Event::Place { x: 3, y: 4, buttons: 0 },
            Event::Place { x: 3, y: 4, buttons: 1 },
        ] {
            assert_eq!(queue.pop(), Some(want));
        }
        assert_eq!((queue.pop(), queue.lost()), (None, 0));
    }

    #[test]
    fn a_button_is_pressed_and_let_go_where_it_was() {
        let mut queue = Queue::new();
        let motions = [(5, 0), (5, 0), (0, 1), (3, 1), (4, 1), (0, 0), (2, 0)];
        for (dx, buttons) in motions {
            queue.push(Event::Motion { dx, dy: 0, buttons });
        }
        for (dx, buttons) in [(10, 0), (0, 1), (7, 1), (0, 0), (2, 0)] {
            assert_eq!(queue.pop(), Some(Event::Motion { dx, dy: 0, buttons }));
        }
        for x in [1, 2, 3] {
            queue.push(Event::Place { x, y: 0, buttons: 1 });
        }
        for x in [1, 3] {
            assert_eq!(queue.pop(), Some(Event::Place { x, y: 0, buttons: 1 }));
        }
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn a_full_queue_keeps_what_it_has_and_lets_no_key_stay_held() {
        let mut queue = Queue::new();
        let room = (QUEUE - RELEASES) as u16;
        for usage in 0..room + 3 {
            queue.push(Event::Key { usage, down: true });
        }
        assert_eq!(queue.lost(), 3);
        for usage in 0..RELEASES as u16 + 1 {
            queue.push(Event::Key { usage, down: false });
        }
        assert_eq!(queue.lost(), 4);
        for usage in 0..room {
            assert_eq!(queue.pop(), Some(Event::Key { usage, down: true }));
        }
        for usage in 0..RELEASES as u16 {
            assert_eq!(queue.pop(), Some(Event::Key { usage, down: false }));
        }
        assert_eq!(queue.pop(), None);
        queue.push(Event::Key { usage: 9, down: false });
        assert_eq!(queue.pop(), Some(Event::Key { usage: 9, down: false }));
    }

    #[test]
    fn the_last_key_pressed_repeats_until_it_is_let_go() {
        let mut repeat = Repeat::new();
        assert_eq!(repeat.due(10_000), None);
        repeat.key(0xe1, true, 900);
        assert!(!repeat.running());
        repeat.key(4, true, 1000);
        assert!(repeat.running());
        assert_eq!((repeat.due(1499), repeat.due(1500), repeat.due(1539), repeat.due(1540)), (None, Some(4), None, Some(4)));
        // Shift does not take over; another key does.
        repeat.key(0xe1, true, 1550);
        assert_eq!(repeat.due(1580), Some(4));
        repeat.key(5, true, 1600);
        assert_eq!((repeat.due(1700), repeat.due(2100)), (None, Some(5)));
        // The first one's release does not stop the second.
        repeat.key(4, false, 2110);
        assert_eq!(repeat.due(2140), Some(5));
        repeat.key(5, false, 2150);
        assert_eq!(repeat.due(9999), None);
        assert!(!repeat.running());
    }

    #[test]
    fn a_long_pause_gives_one_repeat_not_a_burst() {
        let mut repeat = Repeat::new();
        repeat.key(4, true, 0);
        assert_eq!((repeat.due(60_000), repeat.due(60_001)), (Some(4), None));
    }

    #[test]
    fn a_place_is_a_part_of_the_tablets_own_range() {
        assert_eq!([0, 0x4000, 0x7fff].map(|at| place(at, 0, 0x7fff)), [Some(0), Some(0x4000), Some(0x7fff)]);
        assert_eq!([-200, -100, 0, 100, 200].map(|at| place(at, -100, 100)), [0, 0, 0x3fff, 0x7fff, 0x7fff].map(Some));
        assert_eq!(place(5, i32::MIN, i32::MAX), Some(0x3fff));
        assert_eq!((place(1, 3, 3), place(1, 3, 0)), (None, None));
    }
}
