//! Windows that Ring 3 programs own (ADR-0349).
//!
//! A program asks the desktop for a window; the desktop keeps the record
//! here: which process owns it, its size and title, and the input waiting
//! for it. A window is named to its program by a handle that carries the
//! slot and a generation, so a program can only reach a window it made,
//! and a handle kept after its window was destroyed (and the slot reused)
//! is refused. When the process ends, the desktop destroys all its
//! windows.
//!
//! Input reaches a program as 16-byte event records:
//!
//! | byte | KEY (1) | POINTER (2) / BUTTON (3) | CLOSE (4) | RESIZE (5) | FOCUS (6) | SCALE (7) |
//! |---|---|---|---|---|---|---|
//! | 0 | kind | kind | kind | kind | kind | kind |
//! | 1 | down | button down | | | focused | |
//! | 2-3 | HID usage | button | | | | |
//! | 4-5 | | x i16 | | width | | percent |
//! | 6-7 | | y i16 | | height | | |
//! | 8 | modifiers held | buttons held | | | modifiers held | |
//! | 9 | text length | | | | | |
//! | 10-13 | UTF-8 text | | | | | |
//! | 14 | events dropped so far, at most 255 (every kind) | | | | | |
//! | 15 | events still waiting after this one, at most 255 (every kind) | | | | | |
//!
//! The modifiers held are USB's: bit 0 is the left Ctrl, then Shift, Alt and
//! the GUI key, and the same four on the right. They are those after the event,
//! also of keys that were pressed in another window.
//!
//! WHEEL (8, ADR-0468) has the pointer's place and the buttons held as
//! POINTER has them, and in bytes 2-3 how many steps the wheel was turned,
//! i16, positive towards the user. It goes to the window under the pointer.
//!
//! LOOK (9, ADR-0505) says how the desktop looks: in bytes 2-3 the theme, 0
//! dark, 1 light, 2 high contrast, and 4 more if nothing should move by
//! itself; in bytes 4-5 how large text is, in percent. A program that hears
//! nothing is on a dark desktop with text at 100.
//!
//! DRAG (10, ADR-0585) is about what the person drags from one window to another: byte 2 is
//! `OVER`, `GIVEN`, `LEFT` or `ENDED`; the first two with the pointer's place and the
//! buttons as POINTER has them, and in byte 3 the kind, 0 for a text and 1 for names of
//! files. `ENDED` is for the window it came from, with 1 in byte 3 if it was given.
//!
//! SCALE (ADR-0457) says how many pixels a hundred units of the window have
//! now. What was drawn stays, as large as it was; a program that draws
//! itself again shows with the detail of the new scale. A new window has
//! 100, and hears of another first thing.

/// Windows that programs may have at once.
pub const SLOTS: usize = 4;
/// The largest (ADR-0563) and smallest content a program window can have.
pub const MAX_W: u32 = 1920;
pub const MAX_H: u32 = 1080;
/// The largest there is always memory for (ADR-0443).
pub const SURE_W: u32 = 1024;
pub const SURE_H: u32 = 768;
pub const MIN_W: u32 = 64;
pub const MIN_H: u32 = 48;
/// Longest window title.
pub const TITLE_BYTES: usize = 32;
/// Input waiting per window; older events stay, newer ones are dropped
/// once it is full: a program that is busy loses no word typed meanwhile.
pub const QUEUE: usize = 64;
pub const EVENT_BYTES: usize = 16;
/// Where the desktop puts the dropped and waiting counts in a record.
pub const DROPPED: usize = 14;
pub const WAITING: usize = 15;

pub const KEY: u8 = 1;
pub const POINTER: u8 = 2;
pub const BUTTON: u8 = 3;
pub const CLOSE: u8 = 4;
pub const RESIZE: u8 = 5;
pub const FOCUS: u8 = 6;
pub const SCALE: u8 = 7;
pub const WHEEL: u8 = 8;
pub const LOOK: u8 = 9;
pub const DRAG: u8 = 10;
/// What is dragged is over the window, was let go there, or is not over it any more.
pub const OVER: u8 = 0;
pub const GIVEN: u8 = 1;
pub const LEFT: u8 = 2;
/// What was dragged out of the window is not dragged any more.
pub const ENDED: u8 = 3;

/// One input event as a program reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Event {
    pub bytes: [u8; EVENT_BYTES],
}

impl Event {
    pub fn key(usage: u16, down: bool, held: u8, text: &[u8]) -> Self {
        let mut bytes = [0u8; EVENT_BYTES];
        bytes[0] = KEY;
        bytes[1] = u8::from(down);
        bytes[2..4].copy_from_slice(&usage.to_le_bytes());
        bytes[8] = held;
        let len = text.len().min(4);
        bytes[9] = len as u8;
        bytes[10..10 + len].copy_from_slice(&text[..len]);
        Self { bytes }
    }

    pub fn pointer(x: i32, y: i32, buttons: u8) -> Self {
        Self::at(POINTER, x, y, buttons, 0, false)
    }

    pub fn button(x: i32, y: i32, button: u8, down: bool, buttons: u8) -> Self {
        Self::at(BUTTON, x, y, buttons, button, down)
    }

    /// `dy` steps of the wheel over the window, positive towards the user.
    pub fn wheel(x: i32, y: i32, dy: i32, buttons: u8) -> Self {
        let mut event = Self::at(WHEEL, x, y, buttons, 0, false);
        event.set_steps(dy);
        event
    }

    /// What is dragged: how it is with it, and its kind or whether it was given.
    pub fn drag(how: u8, what: u8, x: i32, y: i32, buttons: u8) -> Self {
        let mut event = Self::at(DRAG, x, y, buttons, 0, false);
        event.bytes[2..4].copy_from_slice(&[how, what]);
        event
    }

    fn steps(&self) -> i32 {
        i32::from(i16::from_le_bytes([self.bytes[2], self.bytes[3]]))
    }

    fn set_steps(&mut self, steps: i32) {
        self.bytes[2..4].copy_from_slice(&(steps.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).to_le_bytes());
    }

    fn at(kind: u8, x: i32, y: i32, buttons: u8, button: u8, down: bool) -> Self {
        let mut bytes = [0u8; EVENT_BYTES];
        bytes[0] = kind;
        bytes[1] = u8::from(down);
        bytes[2..4].copy_from_slice(&u16::from(button).to_le_bytes());
        let clamp = |v: i32| v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        bytes[4..6].copy_from_slice(&clamp(x).to_le_bytes());
        bytes[6..8].copy_from_slice(&clamp(y).to_le_bytes());
        bytes[8] = buttons;
        Self { bytes }
    }

    pub fn close() -> Self {
        let mut bytes = [0u8; EVENT_BYTES];
        bytes[0] = CLOSE;
        Self { bytes }
    }

    pub fn resize(width: u32, height: u32) -> Self {
        let mut bytes = [0u8; EVENT_BYTES];
        bytes[0] = RESIZE;
        bytes[4..6].copy_from_slice(&(width as u16).to_le_bytes());
        bytes[6..8].copy_from_slice(&(height as u16).to_le_bytes());
        Self { bytes }
    }

    pub fn scale(percent: u16) -> Self {
        let mut bytes = [0u8; EVENT_BYTES];
        bytes[0] = SCALE;
        bytes[4..6].copy_from_slice(&percent.to_le_bytes());
        Self { bytes }
    }

    pub fn look(code: u16, text: u16) -> Self {
        let mut event = Self::scale(text);
        event.bytes[0] = LOOK;
        event.bytes[2..4].copy_from_slice(&code.to_le_bytes());
        event
    }

    pub fn focus(focused: bool, held: u8) -> Self {
        let mut bytes = [0u8; EVENT_BYTES];
        bytes[0] = FOCUS;
        bytes[1] = u8::from(focused);
        bytes[8] = held;
        Self { bytes }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fail {
    /// Every slot is taken.
    Full,
    /// Smaller than `MIN_W` x `MIN_H` or larger than `MAX_W` x `MAX_H`.
    Size,
    /// Empty, too long or not UTF-8.
    Title,
    /// Not a window of this process.
    Handle,
}

#[derive(Clone, Copy)]
struct Slot {
    pid: u64,
    generation: u64,
    width: u32,
    height: u32,
    title: [u8; TITLE_BYTES],
    title_len: usize,
    queue: [Event; QUEUE],
    head: usize,
    len: usize,
    dropped: u64,
    /// How many events came.
    news: u64,
}

/// Every program window's record.
pub struct AppWindows {
    slots: [Option<Slot>; SLOTS],
    generation: u64,
}

impl AppWindows {
    pub const fn new() -> Self {
        Self { slots: [None; SLOTS], generation: 0 }
    }

    /// A new window for `pid`: its slot and handle.
    pub fn create(&mut self, pid: u64, width: u32, height: u32, title: &[u8]) -> Result<(usize, u64), Fail> {
        if !(MIN_W..=MAX_W).contains(&width) || !(MIN_H..=MAX_H).contains(&height) {
            return Err(Fail::Size);
        }
        if title.is_empty() || title.len() > TITLE_BYTES || core::str::from_utf8(title).is_err() {
            return Err(Fail::Title);
        }
        let slot = self.slots.iter().position(Option::is_none).ok_or(Fail::Full)?;
        self.generation += 1;
        let mut record = Slot {
            pid,
            generation: self.generation,
            width,
            height,
            title: [0; TITLE_BYTES],
            title_len: title.len(),
            queue: [Event::default(); QUEUE],
            head: 0,
            len: 0,
            dropped: 0,
            news: 0,
        };
        record.title[..title.len()].copy_from_slice(title);
        self.slots[slot] = Some(record);
        Ok((slot, handle(slot, self.generation)))
    }

    /// The slot of `pid`'s window `handle`.
    pub fn find(&self, pid: u64, handle: u64) -> Result<usize, Fail> {
        let slot = ((handle & 0xff) as usize).checked_sub(1).ok_or(Fail::Handle)?;
        match self.slots.get(slot) {
            Some(Some(record)) if record.pid == pid && self::handle(slot, record.generation) == handle => Ok(slot),
            _ => Err(Fail::Handle),
        }
    }

    pub fn destroy(&mut self, slot: usize) {
        if let Some(record) = self.slots.get_mut(slot) {
            *record = None;
        }
    }

    /// The process that owns the window in `slot`.
    pub fn owner(&self, slot: usize) -> Option<u64> {
        self.slots.get(slot)?.as_ref().map(|r| r.pid)
    }

    /// The slots `pid` owns.
    pub fn owned(&self, pid: u64) -> impl Iterator<Item = usize> + '_ {
        (0..SLOTS).filter(move |&slot| self.slots[slot].is_some_and(|r| r.pid == pid))
    }

    pub fn size(&self, slot: usize) -> Option<(u32, u32)> {
        self.slots.get(slot)?.as_ref().map(|r| (r.width, r.height))
    }

    /// The size, kept within the limits; what it became.
    pub fn set_size(&mut self, slot: usize, width: u32, height: u32) -> Option<(u32, u32)> {
        let record = self.slots.get_mut(slot)?.as_mut()?;
        record.width = width.clamp(MIN_W, MAX_W);
        record.height = height.clamp(MIN_H, MAX_H);
        Some((record.width, record.height))
    }

    pub fn title(&self, slot: usize) -> &[u8] {
        match self.slots.get(slot) {
            Some(Some(record)) => &record.title[..record.title_len],
            _ => b"",
        }
    }

    /// Another title; false if it is the one it had.
    pub fn set_title(&mut self, slot: usize, title: &[u8]) -> Result<bool, Fail> {
        if title.is_empty() || title.len() > TITLE_BYTES || core::str::from_utf8(title).is_err() {
            return Err(Fail::Title);
        }
        let Some(Some(record)) = self.slots.get_mut(slot) else { return Err(Fail::Handle) };
        if &record.title[..record.title_len] == title {
            return Ok(false);
        }
        record.title[..title.len()].copy_from_slice(title);
        record.title_len = title.len();
        Ok(true)
    }

    /// It changes when an event came for a window of `pid`'s (`rest.rs` of the model).
    pub fn news(&self, pid: u64) -> u64 {
        self.slots.iter().flatten().filter(|s| s.pid == pid).map(|s| s.news.wrapping_add(s.generation << 40)).fold(0, u64::wrapping_add)
    }

    /// Queue `event` for the window; false if it was dropped.
    pub fn push(&mut self, slot: usize, event: Event) -> bool {
        let Some(Some(record)) = self.slots.get_mut(slot) else { return false };
        record.news += 1;
        if record.len == QUEUE {
            record.dropped += 1;
            return false;
        }
        record.queue[(record.head + record.len) % QUEUE] = event;
        record.len += 1;
        true
    }

    /// Queue pointer motion or turns of the wheel, folding them into the
    /// same still waiting at the end of the queue, so neither ever crowds
    /// out keys and presses.
    pub fn push_motion(&mut self, slot: usize, mut event: Event) -> bool {
        let Some(Some(record)) = self.slots.get_mut(slot) else { return false };
        if record.len > 0 {
            let last = (record.head + record.len - 1) % QUEUE;
            let kind = event.bytes[0];
            if record.queue[last].bytes[0] == kind && (kind != DRAG || record.queue[last].bytes[2..4] == event.bytes[2..4]) {
                if kind == WHEEL {
                    event.set_steps(event.steps() + record.queue[last].steps());
                }
                record.queue[last] = event;
                record.news += 1;
                return true;
            }
        }
        self.push(slot, event)
    }

    /// The oldest waiting event.
    pub fn pop(&mut self, slot: usize) -> Option<Event> {
        let record = self.slots.get_mut(slot)?.as_mut()?;
        if record.len == 0 {
            return None;
        }
        let event = record.queue[record.head];
        record.head = (record.head + 1) % QUEUE;
        record.len -= 1;
        Some(event)
    }

    pub fn waiting(&self, slot: usize) -> usize {
        self.slots.get(slot).and_then(|r| r.as_ref()).map_or(0, |r| r.len)
    }

    /// Events dropped because the program did not read them.
    pub fn dropped(&self, slot: usize) -> u64 {
        self.slots.get(slot).and_then(|r| r.as_ref()).map_or(0, |r| r.dropped)
    }
}

/// Slot in the low byte (from 1), the generation above it.
fn handle(slot: usize, generation: u64) -> u64 {
    (generation << 8) | (slot as u64 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_folds_into_the_motion_still_waiting() {
        let mut w = AppWindows::new();
        let (slot, _) = w.create(3, 100, 80, b"demo").unwrap();
        assert!(w.push_motion(slot, Event::pointer(1, 1, 0)));
        assert!(w.push_motion(slot, Event::pointer(5, 6, 0)));
        assert_eq!(w.waiting(slot), 1);
        assert!(w.push(slot, Event::button(5, 6, 0, true, 1)));
        assert!(w.push_motion(slot, Event::pointer(7, 8, 1)));
        assert_eq!(w.waiting(slot), 3);
        assert_eq!(w.pop(slot), Some(Event::pointer(5, 6, 0)));
        assert_eq!(w.pop(slot), Some(Event::button(5, 6, 0, true, 1)));
        assert_eq!(w.pop(slot), Some(Event::pointer(7, 8, 1)));
    }

    #[test]
    fn a_window_belongs_to_its_process_and_its_handle() {
        let mut windows = AppWindows::new();
        let (slot, handle) = windows.create(7, 200, 100, b"Paint").unwrap();
        assert_eq!(windows.find(7, handle), Ok(slot));
        assert_eq!(windows.find(8, handle), Err(Fail::Handle));
        assert_eq!(windows.find(7, handle + 1), Err(Fail::Handle));
        assert_eq!(windows.find(7, 0), Err(Fail::Handle));
        assert_eq!(windows.title(slot), b"Paint");
        assert_eq!(windows.size(slot), Some((200, 100)));
        // Destroyed and the slot reused: the old handle stays refused.
        windows.destroy(slot);
        let (again, fresh) = windows.create(7, 100, 100, b"Paint").unwrap();
        assert_eq!(again, slot);
        assert_ne!(fresh, handle);
        assert_eq!(windows.find(7, handle), Err(Fail::Handle));
    }

    #[test]
    fn sizes_titles_and_slots_are_bounded() {
        let mut windows = AppWindows::new();
        assert_eq!(windows.create(1, MIN_W - 1, 100, b"x"), Err(Fail::Size));
        assert_eq!(windows.create(1, 100, MAX_H + 1, b"x"), Err(Fail::Size));
        assert_eq!(windows.create(1, 100, 100, b""), Err(Fail::Title));
        assert_eq!(windows.create(1, 100, 100, &[b'x'; TITLE_BYTES + 1]), Err(Fail::Title));
        assert_eq!(windows.create(1, 100, 100, &[0xff]), Err(Fail::Title));
        let (a, _) = windows.create(1, 100, 100, b"one").unwrap();
        let (b, _) = windows.create(2, 100, 100, b"two").unwrap();
        let rest: Vec<_> = (2..SLOTS).map(|_| windows.create(3, MAX_W, MAX_H, b"more").unwrap().0).collect();
        assert_eq!(windows.create(4, 100, 100, b"last"), Err(Fail::Full));
        assert_eq!(windows.owned(1).collect::<Vec<_>>(), [a]);
        assert_eq!(windows.owned(2).collect::<Vec<_>>(), [b]);
        assert_eq!(windows.owned(3).collect::<Vec<_>>(), rest);
        assert_eq!(windows.set_size(a, 10_000, 1), Some((MAX_W, MIN_H)));
    }

    #[test]
    fn an_event_is_news_for_its_owner_only() {
        let mut windows = AppWindows::new();
        let (slot, _) = windows.create(1, 100, 100, b"a").unwrap();
        windows.create(2, 100, 100, b"b").unwrap();
        let before = [windows.news(1), windows.news(2)];
        windows.push(slot, Event::key(0x04, true, 0, b"a"));
        let told = windows.news(1);
        assert!(told != before[0] && windows.news(2) == before[1]);
        windows.pop(slot);
        assert_eq!(windows.news(1), told);
        // Even one the queue has no room for.
        for _ in 0..2 * QUEUE {
            let known = windows.news(1);
            windows.push(slot, Event::key(0x04, true, 0, b"a"));
            assert_ne!(windows.news(1), known);
        }
    }

    #[test]
    fn events_queue_in_order_and_overflow_drops_the_newest() {
        let mut windows = AppWindows::new();
        let (slot, _) = windows.create(1, 100, 100, b"q").unwrap();
        assert!(windows.push(slot, Event::key(0x04, true, 0, b"a")));
        assert!(windows.push(slot, Event::button(-5, 70_000, 1, true, 1)));
        let key = windows.pop(slot).unwrap();
        assert_eq!(&key.bytes[..4], &[KEY, 1, 0x04, 0]);
        assert_eq!((key.bytes[9], key.bytes[10]), (1, b'a'));
        let press = windows.pop(slot).unwrap();
        assert_eq!(press.bytes[0], BUTTON);
        assert_eq!(i16::from_le_bytes([press.bytes[4], press.bytes[5]]), -5);
        assert_eq!(i16::from_le_bytes([press.bytes[6], press.bytes[7]]), i16::MAX);
        assert_eq!(windows.pop(slot), None);
        for i in 0..QUEUE {
            assert!(windows.push(slot, Event::resize(i as u32, 1)));
        }
        assert!(!windows.push(slot, Event::close()));
        assert_eq!((windows.waiting(slot), windows.dropped(slot)), (QUEUE, 1));
        assert_eq!(windows.pop(slot).unwrap(), Event::resize(0, 1));
        assert_eq!(Event::focus(true, 0).bytes[..2], [FOCUS, 1]);
        assert_eq!((Event::focus(true, 1).bytes[8], Event::key(0x10, true, 0x41, b"").bytes[8]), (1, 0x41));
        // A destroyed window takes nothing.
        windows.destroy(slot);
        assert!(!windows.push(slot, Event::close()));
        assert_eq!(windows.pop(slot), None);
    }

    #[test]
    fn turns_of_the_wheel_add_up_and_keep_their_order() {
        let mut windows = AppWindows::new();
        let (slot, _) = windows.create(1, 100, 100, b"w").unwrap();
        for steps in [1, 2, -1] {
            assert!(windows.push_motion(slot, Event::wheel(5, 6, steps, 0)));
        }
        windows.push_motion(slot, Event::pointer(7, 8, 0));
        windows.push_motion(slot, Event::wheel(7, 8, -40_000, 1));
        windows.push_motion(slot, Event::wheel(9, 8, -40_000, 1));
        let next = windows.pop(slot).unwrap();
        assert_eq!((next.bytes[..9].to_vec(), next.steps()), (vec![WHEEL, 0, 2, 0, 5, 0, 6, 0, 0], 2));
        assert_eq!(windows.pop(slot), Some(Event::pointer(7, 8, 0)));
        assert_eq!(windows.pop(slot), Some(Event::wheel(9, 8, i32::from(i16::MIN), 1)));
        assert_eq!(windows.pop(slot), None);
    }
}
