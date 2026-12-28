//! The embedded controller of a laptop, spoken to as ACPI 6.5 chapter 12
//! says: a byte of its memory at a time, through a status and a data port
//! (ADR-0478). What it wants to tell is asked for with a query.

/// The two ports, and time.
pub trait Ports {
    fn status(&mut self) -> u8;
    fn data(&mut self) -> u8;
    fn send_command(&mut self, value: u8);
    fn send_data(&mut self, value: u8);
    /// Waits a little; false once the byte under way has waited for too long.
    fn patient(&mut self, tries: u32) -> bool;
}

const OUTPUT_FULL: u8 = 1 << 0;
const INPUT_FULL: u8 = 1 << 1;
const EVENT: u8 = 1 << 5;
const READ: u8 = 0x80;
const WRITE: u8 = 0x81;
const QUERY: u8 = 0x84;

/// Too many timeouts in a row: it is left alone.
const GIVE_UP: u8 = 3;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Controller {
    failed: u8,
}

impl Controller {
    pub const NEW: Self = Self { failed: 0 };

    /// Whether it still answers, as far as is known.
    pub const fn answers(&self) -> bool {
        self.failed < GIVE_UP
    }

    pub fn read(&mut self, ports: &mut dyn Ports, at: u8) -> Option<u8> {
        self.run(ports, READ, &[at], true)
    }

    pub fn write(&mut self, ports: &mut dyn Ports, at: u8, value: u8) -> bool {
        self.run(ports, WRITE, &[at, value], false).is_some()
    }

    /// The number of the next thing it wants to tell, none if there is none.
    pub fn query(&mut self, ports: &mut dyn Ports) -> Option<u8> {
        if !self.answers() || ports.status() & EVENT == 0 || ports.status() == 0xff {
            return None;
        }
        self.run(ports, QUERY, &[], true).filter(|&number| number != 0)
    }

    fn run(&mut self, ports: &mut dyn Ports, command: u8, sent: &[u8], answered: bool) -> Option<u8> {
        if !self.answers() {
            return None;
        }
        let done = Self::transaction(ports, command, sent, answered);
        self.failed = if done.is_some() { 0 } else { self.failed + 1 };
        done
    }

    fn transaction(ports: &mut dyn Ports, command: u8, sent: &[u8], answered: bool) -> Option<u8> {
        wait(ports, INPUT_FULL, 0)?;
        // A byte nobody fetched belongs to an exchange that is over.
        if ports.status() & OUTPUT_FULL != 0 {
            ports.data();
        }
        ports.send_command(command);
        for &byte in sent {
            wait(ports, INPUT_FULL, 0)?;
            ports.send_data(byte);
        }
        if answered {
            wait(ports, OUTPUT_FULL, OUTPUT_FULL)?;
            return Some(ports.data());
        }
        wait(ports, INPUT_FULL, 0)?;
        Some(0)
    }
}

fn wait(ports: &mut dyn Ports, mask: u8, wanted: u8) -> Option<()> {
    for tries in 0.. {
        let status = ports.status();
        // Nothing is there: every bit reads as one.
        if status == 0xff {
            return None;
        }
        if status & mask == wanted {
            return Some(());
        }
        if !ports.patient(tries) {
            return None;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::vec::Vec;

    /// A controller that takes `slow` looks for every byte.
    #[derive(Default)]
    struct Fake {
        memory: Vec<u8>,
        command: Option<u8>,
        given: Vec<u8>,
        output: Option<u8>,
        busy: u32,
        slow: u32,
        events: VecDeque<u8>,
        dead: bool,
        absent: bool,
        looks: u32,
    }

    impl Fake {
        fn new(slow: u32) -> Self {
            Self { memory: (0..=255).collect(), slow, ..Self::default() }
        }
        fn settle(&mut self) {
            match (self.command, &self.given[..]) {
                (Some(READ), &[at]) => self.output = Some(self.memory[usize::from(at)]),
                (Some(WRITE), &[at, value]) => self.memory[usize::from(at)] = value,
                (Some(QUERY), []) => self.output = Some(self.events.pop_front().unwrap_or(0)),
                _ => return,
            }
            (self.command, self.given) = (None, Vec::new());
        }
    }

    impl Ports for Fake {
        fn status(&mut self) -> u8 {
            self.looks += 1;
            if self.absent {
                return 0xff;
            }
            if self.busy > 0 && !self.dead {
                self.busy -= 1;
                if self.busy == 0 {
                    self.settle();
                }
            }
            u8::from(self.output.is_some()) | u8::from(self.busy > 0) << 1 | u8::from(!self.events.is_empty()) << 5
        }
        fn data(&mut self) -> u8 {
            self.output.take().unwrap_or(0xee)
        }
        fn send_command(&mut self, value: u8) {
            assert_eq!((self.busy, self.output), (0, None));
            (self.command, self.busy) = (Some(value), self.slow + 1);
        }
        fn send_data(&mut self, value: u8) {
            assert_eq!(self.busy, 0);
            self.given.push(value);
            self.busy = self.slow + 1;
        }
        fn patient(&mut self, tries: u32) -> bool {
            tries < 50
        }
    }

    #[test]
    fn bytes_are_read_and_written_however_long_it_takes() {
        for slow in [0, 1, 7] {
            let (mut controller, mut ports) = (Controller::NEW, Fake::new(slow));
            assert_eq!(controller.read(&mut ports, 0x42), Some(0x42));
            assert!(controller.write(&mut ports, 0x42, 9));
            assert_eq!(controller.read(&mut ports, 0x42), Some(9));
            // A byte left from before is not taken for the answer.
            ports.output = Some(0x55);
            assert_eq!(controller.read(&mut ports, 7), Some(7));
        }
    }

    #[test]
    fn what_it_wants_to_tell_is_asked_for() {
        let (mut controller, mut ports) = (Controller::NEW, Fake::new(2));
        assert_eq!(controller.query(&mut ports), None);
        ports.events.extend([0x11, 0x0b]);
        assert_eq!(core::array::from_fn(|_| controller.query(&mut ports)), [Some(0x11), Some(0x0b), None]);
    }

    #[test]
    fn one_that_does_not_answer_is_left_alone() {
        let (mut controller, mut ports) = (Controller::NEW, Fake::new(1));
        ports.dead = true;
        assert_eq!(core::array::from_fn(|_| controller.read(&mut ports, 1)), [None; 5]);
        assert!(!controller.answers());
        let looks = ports.looks;
        assert!(!controller.write(&mut ports, 1, 1) && controller.query(&mut ports).is_none());
        assert_eq!(ports.looks, looks);
        // Where there is none, no time is lost.
        let (mut controller, mut ports) = (Controller::NEW, Fake { absent: true, ..Fake::new(1) });
        assert_eq!((controller.read(&mut ports, 1), ports.looks), (None, 1));
    }
}
