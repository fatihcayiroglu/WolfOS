//! Device-independent key events between an interrupt handler and the
//! foreground consumer (shell line, later the desktop's focused window).
//!
//! The PS/2 set-1 decoder and the USB boot keyboard decoder each turn their
//! device's bytes into the same three kinds of key. A handler pushes them
//! here with the device they came from; one consumer pops them in order.
//!
//! Unlike the raw scancode queue of the PS/2 IRQ proof, a full queue does not
//! stop input for good: decoded keys carry no make/break state that a loss
//! could corrupt. A loss is still never silent. The producer counts every key
//! it could not store, and the consumer gets one `Event::Lost(n)` in the
//! position of the loss, before the next key that was stored, so it can
//! discard a half-typed line instead of acting on it. No allocation, no locks: one
//! producer and one consumer at a time, each on its own CPU or context.

use core::sync::atomic::{AtomicU16, AtomicU32, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
pub enum Key {
    Character(u8),
    Enter,
    Backspace,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
pub enum Source {
    Ps2,
    Usb,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
pub struct KeyEvent {
    pub source: Source,
    pub key: Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
pub enum Event {
    Key(KeyEvent),
    /// This many keys were dropped here because the queue was full.
    Lost(u32),
}

// One slot: bit 15 marks a loss record (low 15 bits ignored; the count
// travels in `lost_at`), otherwise bit 8 is the source, bits 10..9 the kind
// and bits 7..0 the character.
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const LOSS: u16 = 1 << 15;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const USB: u16 = 1 << 8;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const KIND_SHIFT: u16 = 9;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const KIND_CHARACTER: u16 = 0;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const KIND_ENTER: u16 = 1;
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
const KIND_BACKSPACE: u16 = 2;

#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
fn encode(event: KeyEvent) -> u16 {
    let source = match event.source {
        Source::Ps2 => 0,
        Source::Usb => USB,
    };
    let (kind, byte) = match event.key {
        Key::Character(byte) => (KIND_CHARACTER, byte),
        Key::Enter => (KIND_ENTER, 0),
        Key::Backspace => (KIND_BACKSPACE, 0),
    };
    source | (kind << KIND_SHIFT) | u16::from(byte)
}

#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
fn decode(slot: u16) -> Option<KeyEvent> {
    let source = if slot & USB != 0 {
        Source::Usb
    } else {
        Source::Ps2
    };
    let key = match (slot >> KIND_SHIFT) & 0b11 {
        KIND_CHARACTER => Key::Character(slot as u8),
        KIND_ENTER => Key::Enter,
        KIND_BACKSPACE => Key::Backspace,
        _ => return None,
    };
    Some(KeyEvent { source, key })
}

/// Bounded single-producer, single-consumer queue of key events.
///
/// A loss record and the key after it go in together, so the record takes
/// its place before that key even when the consumer is slow.
#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
pub struct EventQueue<const CAP: usize> {
    slots: [AtomicU16; CAP],
    /// Count of the loss record in each slot (valid while that slot holds
    /// one).
    lost_at: [AtomicU32; CAP],
    head: AtomicU32,
    tail: AtomicU32,
    /// Producer only: keys dropped and not yet recorded in the queue.
    pending_loss: AtomicU32,
    /// Every key ever dropped.
    dropped: AtomicU32,
}

#[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
impl<const CAP: usize> EventQueue<CAP> {
    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    const CAPACITY: u32 = {
        assert!(CAP >= 2 && CAP <= 1 << 16, "queue needs 2..=65536 slots");
        CAP as u32
    };

    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    pub const fn new() -> Self {
        let _ = Self::CAPACITY;
        Self {
            slots: [const { AtomicU16::new(0) }; CAP],
            lost_at: [const { AtomicU32::new(0) }; CAP],
            head: AtomicU32::new(0),
            tail: AtomicU32::new(0),
            pending_loss: AtomicU32::new(0),
            dropped: AtomicU32::new(0),
        }
    }

    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    fn put(&self, tail: u32, slot: u16, lost: u32) -> u32 {
        let index = tail as usize % CAP;
        self.lost_at[index].store(lost, Ordering::Relaxed);
        self.slots[index].store(slot, Ordering::Relaxed);
        let next = tail.wrapping_add(1);
        self.tail.store(next, Ordering::Release);
        next
    }

    /// Producer. False when the key was dropped; the consumer will see the
    /// loss before any later key.
    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    pub fn push(&self, event: KeyEvent) -> bool {
        let tail = self.tail.load(Ordering::Relaxed);
        let used = tail.wrapping_sub(self.head.load(Ordering::Acquire));
        let pending = self.pending_loss.load(Ordering::Relaxed);
        let needed = if pending > 0 { 2 } else { 1 };
        if used + needed > Self::CAPACITY {
            self.pending_loss
                .store(pending.saturating_add(1), Ordering::Relaxed);
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        let tail = if pending > 0 {
            self.pending_loss.store(0, Ordering::Relaxed);
            self.put(tail, LOSS, pending)
        } else {
            tail
        };
        self.put(tail, encode(event), 0);
        true
    }

    /// Consumer: the oldest event, if any.
    #[cfg(any(test, all(feature = "xhci-smoke", not(feature = "usb-desktop-terminal-smoke"))))]
    pub fn pop(&self) -> Option<Event> {
        let head = self.head.load(Ordering::Relaxed);
        if head == self.tail.load(Ordering::Acquire) {
            return None;
        }
        let index = head as usize % CAP;
        let slot = self.slots[index].load(Ordering::Relaxed);
        let lost = self.lost_at[index].load(Ordering::Relaxed);
        self.head.store(head.wrapping_add(1), Ordering::Release);
        Some(if slot & LOSS != 0 {
            Event::Lost(lost)
        } else {
            // Only `encode` writes key slots, so every one decodes.
            Event::Key(decode(slot).expect("key slot written by encode"))
        })
    }

    #[cfg(test)]
    pub fn dropped(&self) -> u32 {
        self.dropped.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn usb(key: Key) -> KeyEvent {
        KeyEvent {
            source: Source::Usb,
            key,
        }
    }

    fn ps2(key: Key) -> KeyEvent {
        KeyEvent {
            source: Source::Ps2,
            key,
        }
    }

    fn drain<const N: usize>(queue: &EventQueue<N>) -> Vec<Event> {
        std::iter::from_fn(|| queue.pop()).collect()
    }

    #[test]
    fn every_key_and_source_round_trips() {
        let mut events = vec![usb(Key::Enter), ps2(Key::Backspace)];
        for byte in 0..=255u8 {
            events.push(usb(Key::Character(byte)));
            events.push(ps2(Key::Character(byte)));
        }
        for event in events {
            assert_eq!(decode(encode(event)), Some(event));
            assert_eq!(encode(event) & LOSS, 0);
        }
    }

    #[test]
    fn keys_come_out_in_order() {
        let queue = EventQueue::<8>::new();
        assert_eq!(queue.pop(), None);
        for byte in *b"help" {
            assert!(queue.push(usb(Key::Character(byte))));
        }
        assert!(queue.push(ps2(Key::Enter)));
        let want: Vec<Event> = b"help"
            .iter()
            .map(|&b| Event::Key(usb(Key::Character(b))))
            .chain([Event::Key(ps2(Key::Enter))])
            .collect();
        assert_eq!(drain(&queue), want);
        assert_eq!(queue.dropped(), 0);
    }

    #[test]
    fn a_full_queue_reports_its_loss_before_the_next_key() {
        let queue = EventQueue::<4>::new();
        for byte in *b"abcd" {
            assert!(queue.push(usb(Key::Character(byte))));
        }
        assert!(!queue.push(usb(Key::Character(b'e'))));
        assert!(!queue.push(usb(Key::Character(b'f'))));
        assert_eq!(queue.dropped(), 2);
        assert_eq!(queue.pop(), Some(Event::Key(usb(Key::Character(b'a')))));
        // One slot free: the loss and the key need two, so both wait.
        assert!(!queue.push(usb(Key::Character(b'g'))));
        assert_eq!(queue.pop(), Some(Event::Key(usb(Key::Character(b'b')))));
        assert!(queue.push(usb(Key::Enter)));
        assert_eq!(
            drain(&queue),
            [
                Event::Key(usb(Key::Character(b'c'))),
                Event::Key(usb(Key::Character(b'd'))),
                Event::Lost(3),
                Event::Key(usb(Key::Enter)),
            ]
        );
        assert_eq!(queue.dropped(), 3);
        // Nothing is held back once it has been reported.
        assert!(queue.push(ps2(Key::Character(b'x'))));
        assert_eq!(drain(&queue), [Event::Key(ps2(Key::Character(b'x')))]);
    }

    #[test]
    fn the_smallest_queue_still_reports_loss() {
        let queue = EventQueue::<2>::new();
        assert!(queue.push(usb(Key::Character(b'a'))));
        assert!(queue.push(usb(Key::Character(b'b'))));
        assert!(!queue.push(usb(Key::Character(b'c'))));
        assert_eq!(queue.pop(), Some(Event::Key(usb(Key::Character(b'a')))));
        assert!(!queue.push(usb(Key::Character(b'd'))));
        assert_eq!(queue.pop(), Some(Event::Key(usb(Key::Character(b'b')))));
        assert!(queue.push(usb(Key::Character(b'e'))));
        assert_eq!(
            drain(&queue),
            [Event::Lost(2), Event::Key(usb(Key::Character(b'e')))]
        );
    }

    #[test]
    fn indices_wrap_without_losing_order() {
        let queue = EventQueue::<3>::new();
        queue.head.store(u32::MAX - 1, Ordering::Relaxed);
        queue.tail.store(u32::MAX - 1, Ordering::Relaxed);
        for round in 0..10u8 {
            assert!(queue.push(usb(Key::Character(round))));
            assert!(queue.push(ps2(Key::Character(round))));
            assert_eq!(
                drain(&queue),
                [
                    Event::Key(usb(Key::Character(round))),
                    Event::Key(ps2(Key::Character(round))),
                ]
            );
        }
    }

    #[test]
    fn concurrent_producer_and_consumer_account_for_every_key() {
        const KEYS: u32 = 200_000;
        let queue = Arc::new(EventQueue::<16>::new());
        let producer = {
            let queue = Arc::clone(&queue);
            std::thread::spawn(move || {
                let mut stored = 0u32;
                for n in 0..KEYS {
                    if queue.push(usb(Key::Character(n as u8))) {
                        stored += 1;
                    }
                }
                stored
            })
        };
        let (mut keys, mut lost, mut expected) = (0u32, 0u32, 0u8);
        let mut done = false;
        loop {
            match queue.pop() {
                Some(Event::Key(event)) => {
                    let Key::Character(byte) = event.key else {
                        panic!("unexpected key {event:?}");
                    };
                    // Keys arrive in push order, gaps only where reported.
                    assert_eq!(byte, expected, "unreported gap");
                    expected = expected.wrapping_add(1);
                    keys += 1;
                }
                Some(Event::Lost(n)) => {
                    assert!(n > 0);
                    lost += n;
                    expected = expected.wrapping_add(n as u8);
                }
                None if done => break,
                None => done = producer.is_finished(),
            }
        }
        let stored = producer.join().unwrap();
        // A loss still pending after the last push is counted, not reported.
        let pending = queue.pending_loss.load(Ordering::Relaxed);
        assert_eq!(keys, stored);
        assert_eq!(keys + lost + pending, KEYS);
        assert_eq!(lost + pending, queue.dropped());
    }
}
