//! Several sound devices as one (ADR-0471).
//!
//! The mixer knows a single device. Behind it, the first one that is there
//! plays and the first one with a microphone records: one plugged in takes
//! over what sounds now, while the one before it plays out what it was given,
//! and when it is pulled out the next one goes on. Only when no device is left for a
//! direction in use do all streams end, by the generation, as with one device
//! that is gone.
use crate::audio_mixer::TAIL;
use crate::audio_service::{Backend, Direction, Error, StreamStats};

const DIRECTIONS: [Direction; 2] = [Direction::Output, Direction::Input];

pub struct Route<'a, const N: usize> {
    /// The one to prefer first.
    devices: [&'a mut dyn Backend; N],
    /// Each device's generation when it was last looked at.
    seen: [u64; N],
    /// The device with the open stream, by direction.
    used: [Option<usize>; 2],
    /// The device that another took the output over from, and how much silence
    /// it was given after its last sound.
    leaving: Option<(usize, usize)>,
    generation: u64,
    /// Gaps counted by the devices used before, less what the present one had
    /// counted when it was opened.
    xruns: [u32; 2],
}

impl<'a, const N: usize> Route<'a, N> {
    pub fn new(devices: [&'a mut dyn Backend; N]) -> Self {
        let seen = core::array::from_fn(|at| devices[at].generation());
        // Never 0, which says that there never was a device.
        Self { devices, seen, used: [None; 2], leaving: None, generation: 1, xruns: [0; 2] }
    }

    fn device(&self, direction: Direction) -> Option<&dyn Backend> {
        self.used[direction as usize].map(|at| &*self.devices[at])
    }

    /// Whether the device ended its streams since it was last looked at.
    fn renewed(&mut self, at: usize) -> bool {
        let now = self.devices[at].generation();
        core::mem::replace(&mut self.seen[at], now) != now
    }

    /// Open the first device that lets itself be, of those before `end`.
    fn open_first(&mut self, direction: Direction, end: usize) -> Result<usize, Error> {
        let mut why = Error::NoDevice;
        for at in 0..end {
            if !self.devices[at].available(direction) { continue; }
            match self.devices[at].open(0, direction) {
                Ok(()) => return Ok(at),
                Err(error) => why = error,
            }
        }
        Err(why)
    }

    fn total(&self, direction: Direction) -> u32 {
        let now = self.device(direction).map_or(0, |device| device.stats(0, direction).xruns);
        self.xruns[direction as usize].wrapping_add(now)
    }

    /// `at` has the stream from now on. Going there is no gap a program could
    /// have kept from happening, so none is counted.
    fn use_device(&mut self, direction: Direction, at: usize, before: u32) {
        self.used[direction as usize] = Some(at);
        let now = self.devices[at].stats(0, direction).xruns;
        self.xruns[direction as usize] = before.wrapping_sub(now);
    }

    /// The device that is left plays to its end. What stays in one that is
    /// closed at once could be heard when it is opened again.
    fn play_out(&mut self) {
        let Some((at, mut tail)) = self.leaving else { return };
        while tail < TAIL {
            let n = self.devices[at].demand().min(512).min(TAIL - tail) & !3;
            if n == 0 || self.devices[at].write(0, &[0; 512][..n]).is_err() { break; }
            tail += n;
        }
        self.leaving = Some((at, tail));
        if tail >= TAIL && self.devices[at].stats(0, Direction::Output).queued == 0 { self.leave(); }
    }

    /// Close the device that was playing out.
    fn leave(&mut self) {
        if let Some((at, _)) = self.leaving.take()
            && self.devices[at].generation() == self.seen[at]
        {
            self.devices[at].close(0, Direction::Output);
        }
    }

    /// Follow a direction in use to the device that is to have it. False
    /// when there is none any more.
    fn follow(&mut self, direction: Direction, renewed: [bool; N]) -> bool {
        let Some(old) = self.used[direction as usize] else { return true };
        let before = self.total(direction);
        if renewed[old] {
            // It tore its stream down itself.
            self.used[direction as usize] = None;
            if direction == Direction::Output { self.leave(); }
            let Ok(at) = self.open_first(direction, N) else { return false };
            self.use_device(direction, at, before);
        } else if let Ok(at) = self.open_first(direction, old) {
            if direction == Direction::Output {
                self.leave();
                self.leaving = Some((old, 0));
            } else {
                self.devices[old].close(0, direction);
            }
            self.use_device(direction, at, before);
        }
        true
    }
}

impl<const N: usize> Backend for Route<'_, N> {
    fn generation(&self) -> u64 { self.generation }

    fn available(&self, direction: Direction) -> bool {
        self.devices.iter().any(|device| device.available(direction))
    }

    fn poll(&mut self) {
        for device in &mut self.devices { device.poll(); }
        let renewed = core::array::from_fn(|at| self.renewed(at));
        self.leaving.take_if(|(at, _)| renewed[*at]);
        // Not short of both: each has to go to its own next device.
        let whole = DIRECTIONS.map(|direction| self.follow(direction, renewed));
        // A device that failed as it was opened here is no news next time.
        for at in 0..N {
            if self.used.iter().all(|used| *used != Some(at)) && self.renewed(at) {
                self.leaving.take_if(|(left, _)| *left == at);
            }
        }
        if whole != [true; 2] {
            for direction in DIRECTIONS { self.close(0, direction); }
            self.generation += 1;
        }
        self.play_out();
    }

    fn open(&mut self, _: usize, direction: Direction) -> Result<(), Error> {
        if self.used[direction as usize].is_some() { return Err(Error::Busy); }
        let before = self.xruns[direction as usize];
        if direction == Direction::Output { self.leave(); }
        let at = self.open_first(direction, N)?;
        self.use_device(direction, at, before);
        Ok(())
    }

    fn close(&mut self, _: usize, direction: Direction) {
        let total = self.total(direction);
        if direction == Direction::Output { self.leave(); }
        if let Some(at) = self.used[direction as usize].take() {
            self.xruns[direction as usize] = total;
            // Ended and come back since the last poll, it has no such stream.
            if self.devices[at].generation() == self.seen[at] { self.devices[at].close(0, direction); }
        }
    }

    fn write(&mut self, _: usize, pcm: &[u8]) -> Result<(), Error> {
        let at = self.used[Direction::Output as usize].ok_or(Error::NoDevice)?;
        self.devices[at].write(0, pcm)
    }

    fn peek(&mut self, _: usize, pcm: &mut [u8]) -> Result<usize, Error> {
        let at = self.used[Direction::Input as usize].ok_or(Error::NoDevice)?;
        self.devices[at].peek(0, pcm)
    }

    fn consume(&mut self, _: usize, bytes: usize) {
        if let Some(at) = self.used[Direction::Input as usize] { self.devices[at].consume(0, bytes); }
    }

    fn demand(&self) -> usize { self.device(Direction::Output).map_or(0, |device| device.demand()) }
    fn low(&self) -> usize { self.device(Direction::Output).map_or(0, |device| device.low()) }

    fn stats(&self, _: usize, direction: Direction) -> StreamStats {
        let queued = self.device(direction).map_or(0, |device| device.stats(0, direction).queued);
        StreamStats { queued, xruns: self.total(direction) }
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::audio_mixer::{Mixer, Queues};
    use std::{boxed::Box, cell::RefCell, rc::Rc, vec, vec::Vec};

    /// A device that comes and goes, and what was heard on it.
    #[derive(Default)]
    struct Real {
        there: [bool; 2],
        open: [bool; 2],
        generation: u64,
        refuses: bool,
        played: Vec<u8>,
        said: Vec<u8>,
        xruns: u32,
        opened: u32,
        /// Bytes it has yet to play, if it takes time to.
        queued: Option<usize>,
    }

    #[derive(Clone, Default)]
    struct Fake(Rc<RefCell<Real>>);

    impl Fake {
        fn there(play: bool, record: bool) -> Self {
            let fake = Self::default();
            fake.plug(play, record);
            fake
        }
        fn plug(&self, play: bool, record: bool) {
            let mut real = self.0.borrow_mut();
            real.there = [play, record];
            real.open = [false; 2];
            real.generation += 1;
        }
        fn open(&self) -> [bool; 2] { self.0.borrow().open }
    }

    impl Backend for Fake {
        fn generation(&self) -> u64 { self.0.borrow().generation }
        fn available(&self, direction: Direction) -> bool { self.0.borrow().there[direction as usize] }
        fn open(&mut self, stream: usize, direction: Direction) -> Result<(), Error> {
            let mut real = self.0.borrow_mut();
            assert!(stream == 0 && real.there[direction as usize] && !real.open[direction as usize]);
            if real.refuses {
                // As a driver does whose device fails: it is gone.
                real.there = [false; 2];
                real.open = [false; 2];
                real.generation += 1;
                return Err(Error::Io);
            }
            real.open[direction as usize] = true;
            real.opened += 1;
            Ok(())
        }
        fn close(&mut self, _: usize, direction: Direction) {
            let was = core::mem::replace(&mut self.0.borrow_mut().open[direction as usize], false);
            assert!(was, "closed what was not open");
        }
        fn write(&mut self, _: usize, pcm: &[u8]) -> Result<(), Error> {
            let mut real = self.0.borrow_mut();
            if !real.open[0] { return Err(Error::NoDevice); }
            real.played.extend_from_slice(pcm);
            if let Some(queued) = &mut real.queued { *queued += pcm.len(); }
            Ok(())
        }
        fn peek(&mut self, _: usize, pcm: &mut [u8]) -> Result<usize, Error> {
            let real = self.0.borrow();
            if !real.open[1] { return Err(Error::NoDevice); }
            let n = pcm.len().min(real.said.len());
            pcm[..n].copy_from_slice(&real.said[..n]);
            if n == 0 { Err(Error::Again) } else { Ok(n) }
        }
        fn consume(&mut self, _: usize, bytes: usize) { self.0.borrow_mut().said.drain(..bytes); }
        fn demand(&self) -> usize { self.0.borrow().queued.map_or(512, |queued| 1024 - queued) }
        fn stats(&self, _: usize, _: Direction) -> StreamStats { let real = self.0.borrow(); StreamStats { queued: real.queued.unwrap_or(0), xruns: real.xruns } }
    }

    use Direction::{Input, Output};

    /// What was heard on it but silence.
    fn sound(fake: &Fake) -> Vec<u8> {
        fake.0.borrow().played.iter().copied().filter(|&byte| byte != 0).collect()
    }

    #[test]
    fn the_device_left_plays_out_what_it_was_given() {
        let (usb, built_in) = (Fake::default(), Fake::there(true, false));
        built_in.0.borrow_mut().queued = Some(0);
        let (mut a, mut b) = (usb.clone(), built_in.clone());
        let mut route = Route::new([&mut a, &mut b]);
        assert_eq!(route.open(0, Output), Ok(()));
        assert_eq!(route.write(0, &[1; 1024]), Ok(()));
        usb.plug(true, false);
        route.poll();
        assert_eq!(route.write(0, &[2; 4]), Ok(()));
        // Both are open until the first has played its last, and silence
        // through what is behind it.
        let mut polls = 0;
        while built_in.open()[0] {
            assert_eq!(usb.open(), [true, false]);
            built_in.0.borrow_mut().queued = Some(0);
            route.poll();
            polls += 1;
        }
        assert_eq!((polls, built_in.0.borrow().played.len()), (TAIL / 1024 + 1, 1024 + TAIL));
        // Back to it while it still plays out: one stream at a time.
        usb.plug(false, false);
        route.poll();
        usb.plug(true, false);
        route.poll();
        assert_eq!((usb.open()[0], built_in.open()[0]), (true, true));
        usb.plug(false, false);
        route.poll();
        assert_eq!(built_in.open(), [true, false]);
        usb.plug(true, false);
        route.poll();
        route.close(0, Output);
        assert_eq!((usb.open(), built_in.open(), route.generation()), ([false; 2], [false; 2], 1));
    }

    #[test]
    fn what_is_plugged_in_takes_over_and_leaves_again() {
        let (usb, built_in) = (Fake::default(), Fake::there(true, true));
        let (mut a, mut b) = (usb.clone(), built_in.clone());
        let mut route = Route::new([&mut a, &mut b]);
        assert_eq!(route.open(3, Output), Ok(()));
        assert_eq!(route.open(3, Output), Err(Error::Busy));
        assert_eq!(route.write(3, &[1; 4]), Ok(()));
        usb.plug(true, false);
        route.poll();
        assert_eq!((route.generation(), usb.open(), built_in.open()), (1, [true, false], [false; 2]));
        // Going there is not counted, but what it counts itself is.
        assert_eq!(route.stats(0, Output).xruns, 0);
        usb.0.borrow_mut().xruns += 3;
        assert_eq!(route.stats(0, Output).xruns, 3);
        // It has no microphone: the other's is used beside it.
        assert_eq!(route.open(0, Input), Ok(()));
        assert_eq!(built_in.open(), [false, true]);
        assert_eq!(route.write(3, &[2; 4]), Ok(()));
        route.poll();
        usb.plug(false, false);
        route.poll();
        assert_eq!((route.generation(), built_in.open(), route.stats(0, Output).xruns), (1, [true; 2], 3));
        assert_eq!(route.write(3, &[3; 4]), Ok(()));
        assert_eq!((&usb.0.borrow().played, sound(&built_in)), (&vec![2; 4], [[1; 4], [3; 4]].concat()));
        route.close(0, Output);
        route.close(0, Input);
        route.close(0, Input);
        assert_eq!((built_in.open(), route.write(3, &[4; 4])), ([false; 2], Err(Error::NoDevice)));
    }

    #[test]
    fn without_another_device_every_stream_ends() {
        let (usb, built_in) = (Fake::there(true, true), Fake::there(true, false));
        let (mut a, mut b) = (usb.clone(), built_in.clone());
        let mut route = Route::new([&mut a, &mut b]);
        for direction in DIRECTIONS { assert_eq!(route.open(0, direction), Ok(())); }
        usb.plug(false, false);
        route.poll();
        // Nothing records any more, so what played ends with it.
        assert_eq!((route.generation(), built_in.open()), (2, [false; 2]));
        assert_eq!((route.available(Output), route.available(Input)), (true, false));
        assert_eq!(route.open(0, Input), Err(Error::NoDevice));
        assert_eq!(route.peek(0, &mut [0; 4]), Err(Error::NoDevice));
        route.poll();
        assert_eq!(route.generation(), 2);
        // Nobody plays: a device that comes or goes ends nothing.
        usb.plug(true, true);
        route.poll();
        assert_eq!((route.generation(), usb.open()), (2, [false; 2]));
    }

    #[test]
    fn a_device_that_fails_as_it_is_opened_is_passed_over() {
        let (usb, built_in) = (Fake::there(true, true), Fake::there(true, true));
        usb.0.borrow_mut().refuses = true;
        let (mut a, mut b) = (usb.clone(), built_in.clone());
        let mut route = Route::new([&mut a, &mut b]);
        assert_eq!(route.open(0, Output), Ok(()));
        assert_eq!((built_in.open(), route.stats(0, Output).xruns), ([true, false], 0));
        usb.plug(true, true);
        for _ in 0..3 { route.poll(); }
        // Tried once more, as it is new, and what plays was not touched.
        assert_eq!((route.generation(), built_in.0.borrow().opened, route.stats(0, Output).xruns), (1, 1, 0));
        assert!(!usb.available(Output));
        // Replaced between two polls: its stream is not the old one.
        usb.0.borrow_mut().refuses = false;
        built_in.plug(true, true);
        route.close(0, Output);
        assert_eq!(built_in.open(), [false; 2]);
    }

    /// Any order of coming, going, opening and closing: the fakes refuse to
    /// close or open what they should not be asked to, and a stream is open
    /// in the first device that is there, or there is none.
    #[test]
    fn any_order_of_events_leaves_one_device_open() {
        let mut seed = 0x9e37_79b9u32;
        let mut random = move |n: u32| { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed % n };
        for _ in 0..400 {
            let fakes: [Fake; 3] = core::array::from_fn(|_| Fake::default());
            let mut held = fakes.clone();
            let [a, b, c] = &mut held;
            let mut route = Route::new([a, b, c]);
            let mut open = [false; 2];
            for _ in 0..60 {
                match random(5) {
                    0 | 1 => fakes[random(3) as usize].plug(random(2) == 0, random(2) == 0),
                    2 => fakes[random(3) as usize].0.borrow_mut().refuses = random(4) == 0,
                    3 => {
                        let direction = DIRECTIONS[random(2) as usize];
                        if !open[direction as usize] { open[direction as usize] = route.open(0, direction).is_ok(); }
                    }
                    _ => {
                        let direction = DIRECTIONS[random(2) as usize];
                        route.close(0, direction);
                        open[direction as usize] = false;
                    }
                }
                let before = route.generation();
                route.poll();
                if route.generation() != before { open = [false; 2]; }
                for direction in DIRECTIONS {
                    let d = direction as usize;
                    let which: Vec<usize> = (0..3).filter(|&at| fakes[at].open()[d]).collect();
                    assert_eq!(which.len(), usize::from(open[d]));
                    if let Some(&at) = which.first() {
                        assert!((0..at).all(|before| !fakes[before].available(direction)));
                    }
                }
            }
        }
    }

    #[test]
    fn a_sound_goes_on_through_the_mixer() {
        let (usb, built_in) = (Fake::default(), Fake::there(true, false));
        let (mut a, mut b) = (usb.clone(), built_in.clone());
        let mut route = Route::new([&mut a, &mut b]);
        let mut queues = Box::new(Queues::new());
        let mut mixer = Mixer { queues: &mut *queues, device: &mut route };
        mixer.pump();
        mixer.open(4, Output).unwrap();
        for block in 1..=6u8 {
            if block == 3 { usb.plug(true, false); }
            if block == 5 { usb.plug(false, false); }
            mixer.write(4, &[block; 512]).unwrap();
            mixer.pump();
        }
        let heard = |fake: &Fake| {
            let mut blocks = sound(fake);
            blocks.dedup();
            blocks
        };
        assert_eq!((heard(&built_in), heard(&usb)), (vec![1, 2, 5, 6], vec![3, 4]));
    }
}
