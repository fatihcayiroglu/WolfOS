//! One audio device shared by several streams.
//!
//! Every stream has its own bounded queue. Output is summed at full
//! precision and saturated once; the service has already applied each
//! program's volume and the master volume. Capture is copied to every
//! input stream, and one slow reader costs the others nothing. The device
//! sits behind the same `Backend` boundary and sees a single stream.
use crate::audio_service::{Backend, Direction, Error, STREAMS, StreamStats};

/// About 170 ms of input for one stream: more than any device ring holds,
/// so one late pump, or one late slice of its program, loses nothing.
pub const FIFO_BYTES: usize = 32 * 1024;
/// About 42 ms: the output one stream may have waiting. More would only
/// make the program's sound later.
pub const OUTPUT_BYTES: usize = 8192;
const BLOCK: usize = 512;
/// About 21 ms: what a sound gathers before it joins others.
const LEAD: usize = 4096;
/// About 85 ms of silence after the last sound. A device has taken a
/// sample from memory before its codec has played it, and stopping it
/// drops the difference: QEMU's codec holds up to 43 ms.
pub(crate) const TAIL: usize = 16 * 1024;
/// More than any device ring holds, so a pump always ends.
const MAX_BLOCKS: usize = 256;

/// A bounded byte queue, also for a device whose transfers are no ring of
/// their own.
pub struct Fifo { data: [u8; FIFO_BYTES], head: usize, len: usize }

impl Fifo {
    pub const EMPTY: Self = Self { data: [0; FIFO_BYTES], head: 0, len: 0 };

    pub const fn len(&self) -> usize { self.len }
    pub const fn is_empty(&self) -> bool { self.len == 0 }

    /// Drop everything, and leave no sample behind.
    pub fn wipe(&mut self) {
        self.data.fill(0);
        (self.head, self.len) = (0, 0);
    }

    /// All of `pcm` or, without room for it, none.
    pub fn push(&mut self, pcm: &[u8]) -> bool {
        if pcm.len() > FIFO_BYTES - self.len { return false; }
        let at = (self.head + self.len) % FIFO_BYTES;
        let first = pcm.len().min(FIFO_BYTES - at);
        self.data[at..at + first].copy_from_slice(&pcm[..first]);
        self.data[..pcm.len() - first].copy_from_slice(&pcm[first..]);
        self.len += pcm.len();
        true
    }

    pub fn peek(&self, pcm: &mut [u8]) -> usize {
        let n = pcm.len().min(self.len);
        let first = n.min(FIFO_BYTES - self.head);
        pcm[..first].copy_from_slice(&self.data[self.head..self.head + first]);
        pcm[first..n].copy_from_slice(&self.data[..n - first]);
        n
    }

    pub fn drop_oldest(&mut self, n: usize) {
        let n = n.min(self.len);
        self.head = (self.head + n) % FIFO_BYTES;
        self.len -= n;
    }
}

struct Slot {
    /// 0 while it is free, or the direction and one more: as an `Option` a
    /// free one would not be all zeros, and the image would hold every queue.
    used: u8,
    fifo: Fifo,
    /// Output: it has played something, and has not run dry since.
    playing: bool,
    /// Output: part of the block now being mixed.
    mixed: bool,
    /// Output: what others played since this one had data to play.
    held: usize,
    xruns: u32,
}

impl Slot {
    const EMPTY: Self = Self { used: 0, fifo: Fifo::EMPTY, playing: false, mixed: false, held: 0, xruns: 0 };

    fn direction(&self) -> Option<Direction> {
        [Direction::Output, Direction::Input].into_iter().find(|&direction| self.used == direction as u8 + 1)
    }

    fn reset(&mut self, direction: Option<Direction>) {
        self.used = direction.map_or(0, |direction| direction as u8 + 1);
        self.fifo.wipe();
        self.xruns = 0;
        (self.playing, self.mixed, self.held) = (false, false, 0);
    }

    /// Its sound stopped before it closed.
    fn gap(&mut self) {
        (self.playing, self.held) = (false, 0);
        self.xrun();
    }

    fn xrun(&mut self) { self.xruns = self.xruns.saturating_add(1); }
}

/// The queues of all streams. Too large for a kernel stack: keep it static.
pub struct Queues {
    slots: [Slot; STREAMS],
    generation: u64,
    /// By direction: the device's own stream is open.
    open: [bool; 2],
    device_xruns: [u32; 2],
    /// Silence written since the last playing stream closed.
    tail: usize,
}

impl Queues {
    pub const fn new() -> Self {
        Self { slots: [const { Slot::EMPTY }; STREAMS], generation: 0, open: [false; 2], device_xruns: [0; 2], tail: 0 }
    }

    /// The device plays or records, so it has to be followed.
    pub const fn sounding(&self) -> bool { self.open[0] || self.open[1] }
}

impl Default for Queues {
    fn default() -> Self { Self::new() }
}

/// The queues with the device they feed, for one call or one pump.
pub struct Mixer<'a, D: Backend + ?Sized> {
    pub queues: &'a mut Queues,
    pub device: &'a mut D,
}

impl<D: Backend + ?Sized> Mixer<'_, D> {
    fn sync(&mut self) {
        let now = self.device.generation();
        if self.queues.generation != now {
            // The old device tore its streams down itself.
            for slot in &mut self.queues.slots { slot.reset(None); }
            self.queues.open = [false; 2];
            self.queues.tail = 0;
            self.queues.generation = now;
        }
    }

    fn streams(&mut self, direction: Direction) -> impl Iterator<Item = &mut Slot> {
        self.queues.slots.iter_mut().filter(move |s| s.direction() == Some(direction))
    }

    /// Move audio between the queues and the device. Call it often enough
    /// that the device's own buffer never empties.
    pub fn pump(&mut self) {
        self.device.poll();
        self.sync();
        self.pump_output();
        self.pump_input();
    }

    /// Close the device now, without letting playback drain, and drop
    /// everything queued: the machine or the device is about to stop.
    pub fn stop(&mut self) {
        self.sync();
        for direction in [Direction::Output, Direction::Input] {
            if core::mem::replace(&mut self.queues.open[direction as usize], false) {
                self.device.close(0, direction);
            }
        }
        for slot in &mut self.queues.slots { slot.reset(None); }
        self.queues.tail = 0;
    }

    fn device_lost(&mut self, direction: Direction) -> bool {
        let now = self.device.stats(0, direction).xruns;
        core::mem::replace(&mut self.queues.device_xruns[direction as usize], now) != now
    }

    fn pump_output(&mut self) {
        if !self.queues.open[Direction::Output as usize] { return; }
        if self.device_lost(Direction::Output) {
            // The device ran out: a gap in every sound still going on.
            for s in self.streams(Direction::Output).filter(|s| s.playing) { s.gap(); }
        }
        for _ in 0..MAX_BLOCKS {
            let want = self.device.demand().min(BLOCK) & !3;
            // Then a program that has nothing ready is no longer waited for.
            let urgent = self.device.stats(0, Direction::Output).queued <= self.device.low();
            let active = self.streams(Direction::Output).any(|s| s.playing && (!urgent || s.fifo.len != 0));
            let (mut shortest, mut longest) = (usize::MAX, 0);
            for s in self.streams(Direction::Output) {
                // Joining others, a sound first gathers a little lead.
                let gathered = !active || s.fifo.len >= LEAD || s.held >= LEAD;
                s.mixed = s.playing || (s.fifo.len != 0 && gathered);
                if s.mixed {
                    shortest = shortest.min(s.fifo.len);
                    longest = longest.max(s.fifo.len);
                }
            }
            // While the device has enough, wait for the slowest program.
            let take = want.min(if urgent { longest } else { shortest.min(longest) });
            if take == 0 { break; }
            let mut sum = [0i32; BLOCK / 2];
            for s in self.streams(Direction::Output).filter(|s| s.mixed) {
                let mut pcm = [0u8; BLOCK];
                let n = s.fifo.peek(&mut pcm[..take]);
                for (sum, v) in sum.iter_mut().zip(pcm[..n].chunks_exact(2)) {
                    *sum += i32::from(i16::from_le_bytes([v[0], v[1]]));
                }
            }
            let mut pcm = [0u8; BLOCK];
            for (out, v) in pcm.chunks_exact_mut(2).zip(sum) {
                let v = v.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
                out.copy_from_slice(&v.to_le_bytes());
            }
            // Nothing leaves a queue until the device has all of it.
            if self.device.write(0, &pcm[..take]).is_err() { break; }
            for s in self.streams(Direction::Output) {
                if !s.mixed {
                    if s.fifo.len != 0 { s.held += take; }
                    continue;
                }
                s.playing = true;
                let short = s.fifo.len < take;
                s.fifo.drop_oldest(take);
                if short { s.gap(); }
            }
        }
        self.finish_output();
    }

    /// Once the last stream is gone, let what it wrote be heard, all the
    /// way through the codec, and then close the device.
    fn finish_output(&mut self) {
        if self.streams(Direction::Output).next().is_some() {
            self.queues.tail = 0;
            return;
        }
        while self.queues.tail < TAIL {
            let n = self.device.demand().min(BLOCK).min(TAIL - self.queues.tail) & !3;
            if n == 0 || self.device.write(0, &[0; BLOCK][..n]).is_err() { return; }
            self.queues.tail += n;
        }
        if self.device.stats(0, Direction::Output).queued == 0 {
            self.device.close(0, Direction::Output);
            self.queues.open[Direction::Output as usize] = false;
            self.queues.tail = 0;
        }
    }

    fn pump_input(&mut self) {
        if !self.queues.open[Direction::Input as usize] { return; }
        if self.device_lost(Direction::Input) {
            for s in self.streams(Direction::Input) { s.xrun(); }
        }
        for _ in 0..MAX_BLOCKS {
            let mut pcm = [0u8; BLOCK];
            let n = match self.device.peek(0, &mut pcm) {
                Ok(n) if n != 0 && n <= BLOCK && n % 4 == 0 => n,
                _ => break,
            };
            for s in self.streams(Direction::Input) {
                if !s.fifo.push(&pcm[..n]) {
                    // Drop half at once, so a late reader is told once.
                    s.fifo.drop_oldest(FIFO_BYTES / 2);
                    s.xrun();
                    s.fifo.push(&pcm[..n]);
                }
            }
            self.device.consume(0, n);
        }
    }
}

impl<D: Backend + ?Sized> Backend for Mixer<'_, D> {
    fn generation(&self) -> u64 { self.device.generation() }
    fn available(&self, direction: Direction) -> bool { self.device.available(direction) }

    fn open(&mut self, stream: usize, direction: Direction) -> Result<(), Error> {
        self.sync();
        if self.queues.slots.get(stream).ok_or(Error::Invalid)?.direction().is_some() { return Err(Error::Busy); }
        if self.queues.open[direction as usize] {
            // What was captured before belongs to the streams open then.
            if direction == Direction::Input { self.pump_input(); }
        } else {
            self.device.open(0, direction)?;
            self.queues.open[direction as usize] = true;
            self.queues.device_xruns[direction as usize] = self.device.stats(0, direction).xruns;
        }
        self.queues.slots[stream].reset(Some(direction));
        Ok(())
    }

    fn close(&mut self, stream: usize, direction: Direction) {
        self.sync();
        let Some(slot) = self.queues.slots.get_mut(stream) else { return };
        if slot.direction() != Some(direction) { return; }
        slot.reset(None);
        // Recording stops with its last reader; playback drains in pump.
        if direction == Direction::Input && self.streams(direction).next().is_none() {
            self.device.close(0, direction);
            self.queues.open[direction as usize] = false;
        }
    }

    fn write(&mut self, stream: usize, pcm: &[u8]) -> Result<(), Error> {
        self.sync();
        let slot = self.queues.slots.get_mut(stream).filter(|s| s.direction() == Some(Direction::Output));
        let fifo = &mut slot.ok_or(Error::NoDevice)?.fifo;
        if fifo.len + pcm.len() <= OUTPUT_BYTES && fifo.push(pcm) { Ok(()) } else { Err(Error::Again) }
    }

    fn peek(&mut self, stream: usize, pcm: &mut [u8]) -> Result<usize, Error> {
        self.sync();
        let slot = self.queues.slots.get(stream).filter(|s| s.direction() == Some(Direction::Input));
        match slot.ok_or(Error::NoDevice)?.fifo.peek(pcm) { 0 => Err(Error::Again), n => Ok(n) }
    }

    fn consume(&mut self, stream: usize, bytes: usize) {
        if let Some(s) = self.queues.slots.get_mut(stream).filter(|s| s.direction() == Some(Direction::Input)) {
            s.fifo.drop_oldest(bytes);
        }
    }

    fn stats(&self, stream: usize, direction: Direction) -> StreamStats {
        self.queues.slots.get(stream).filter(|s| s.direction() == Some(direction))
            .map_or(StreamStats::default(), |s| StreamStats { queued: s.fifo.len, xruns: s.xruns })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::{Input, Output};

    #[derive(Default)]
    struct Device {
        epoch: u64,
        open: [bool; 2],
        wants: usize,
        refuse: bool,
        heard: Vec<i16>,
        mic: Vec<u8>,
        queued: usize,
        xruns: [u32; 2],
    }
    impl Backend for Device {
        fn generation(&self) -> u64 { self.epoch }
        fn available(&self, _: Direction) -> bool { true }
        fn open(&mut self, stream: usize, d: Direction) -> Result<(), Error> {
            assert_eq!(stream, 0);
            assert!(!core::mem::replace(&mut self.open[d as usize], true));
            Ok(())
        }
        fn close(&mut self, stream: usize, d: Direction) {
            assert_eq!(stream, 0);
            assert!(core::mem::replace(&mut self.open[d as usize], false));
            if d == Input { self.mic.clear(); }
        }
        fn demand(&self) -> usize { self.wants }
        fn write(&mut self, _: usize, pcm: &[u8]) -> Result<(), Error> {
            assert!(self.open[0]);
            if self.refuse { return Err(Error::Again); }
            self.wants -= pcm.len();
            self.heard.extend(pcm.chunks_exact(2).map(|v| i16::from_le_bytes([v[0], v[1]])));
            Ok(())
        }
        fn peek(&mut self, _: usize, pcm: &mut [u8]) -> Result<usize, Error> {
            assert!(self.open[1]);
            let n = pcm.len().min(self.mic.len());
            pcm[..n].copy_from_slice(&self.mic[..n]);
            Ok(n)
        }
        fn consume(&mut self, _: usize, n: usize) { self.mic.drain(..n); }
        fn stats(&self, _: usize, d: Direction) -> StreamStats {
            StreamStats { queued: self.queued, xruns: self.xruns[d as usize] }
        }
    }
    fn device() -> Device { Device { epoch: 1, ..Default::default() } }
    fn pcm(value: i16, frames: usize) -> Vec<u8> { value.to_le_bytes().repeat(frames * 2) }
    macro_rules! mixer { ($q:ident, $d:ident) => { Mixer { queues: &mut $q, device: &mut $d } } }

    /// The desktop's voice (ADR-0460) through the same queues as programs.
    #[test]
    fn the_voice_is_heard_whole_waits_little_and_stops_at_once() {
        use crate::audio_service::{Controls, Service, VOICE_BLOCK};
        let (mut q, mut d) = (Queues::new(), device());
        let mut service = Service::<4>::new();
        let plain = [Controls::new(); 2];
        let mut told = 0i16;
        let mut source = |pcm: &mut [u8; VOICE_BLOCK]| {
            told += 1;
            pcm.copy_from_slice(&super::tests::pcm(told, VOICE_BLOCK / 4));
            told <= 20
        };
        // Every program's stream is in use: it has its own.
        for s in 0..audio_service_programs() {
            mixer!(q, d).open(s, Output).unwrap();
        }
        assert_eq!(service.speak(plain, false, &mut mixer!(q, d), &mut source), Some(8), "40 ms ahead and no more");
        assert_eq!(service.speak(plain, false, &mut mixer!(q, d), &mut source), Some(0));
        d.wants = 3 * VOICE_BLOCK;
        mixer!(q, d).pump();
        assert_eq!(service.speak(plain, false, &mut mixer!(q, d), &mut source), Some(3));
        for _ in 0..20 {
            d.wants = 4 * VOICE_BLOCK;
            mixer!(q, d).pump();
            service.speak(plain, false, &mut mixer!(q, d), &mut source);
        }
        let want: Vec<i16> = (1..=20).flat_map(|n| [n; VOICE_BLOCK / 2]).collect();
        assert_eq!(d.heard[..want.len()], want[..]);
        assert!(d.heard[want.len()..].iter().all(|&v| v == 0));
        // Hushed: what waited is not heard.
        let mut loud = |pcm: &mut [u8; VOICE_BLOCK]| { pcm.copy_from_slice(&super::tests::pcm(1000, VOICE_BLOCK / 4)); true };
        d.heard.clear();
        assert_eq!(service.speak([Controls::new().at(50), Controls::new().at(10)], false, &mut mixer!(q, d), &mut loud), Some(8));
        d.wants = VOICE_BLOCK;
        mixer!(q, d).pump();
        assert_eq!(service.speak(plain, true, &mut mixer!(q, d), &mut |_| false), Some(0));
        d.wants = 4 * VOICE_BLOCK;
        mixer!(q, d).pump();
        assert!(d.heard[..VOICE_BLOCK / 2].iter().all(|&v| v == 50), "both volumes count");
        assert!(d.heard[VOICE_BLOCK / 2..].iter().all(|&v| v == 0));
        // A new device: it goes on there, and the end closes it.
        d.epoch += 1;
        d.open = [false; 2];
        assert_eq!(service.speak(plain, false, &mut mixer!(q, d), &mut loud), Some(8));
        service.end_all(&mut mixer!(q, d));
        d.heard.clear();
        d.wants = 4 * VOICE_BLOCK;
        mixer!(q, d).pump();
        assert!(d.heard.iter().all(|&v| v == 0));
        // Without a device nothing is made.
        assert_eq!(service.speak(plain, false, &mut crate::audio_service::NoDevice, &mut |_| unreachable!()), None);
    }

    fn audio_service_programs() -> usize { STREAMS - 1 }

    #[test]
    fn streams_sum_saturate_and_wait_for_the_device() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        for (s, v) in [(0, 1000), (3, -300), (7, 32000)] {
            m.open(s, Output).unwrap();
            m.write(s, &pcm(v, 256)).unwrap();
        }
        m.pump();
        assert!(m.device.heard.is_empty()); // no demand yet
        m.device.wants = 1024;
        m.device.refuse = true;
        m.pump();
        assert_eq!(m.stats(0, Output).queued, 1024); // refused: nothing lost
        m.device.refuse = false;
        m.pump();
        assert_eq!(m.device.heard, vec![32700; 512]);
        for (s, v) in [(0, 1000), (7, 32000)] { m.write(s, &pcm(v, 64)).unwrap(); }
        m.device.wants = 256;
        m.pump();
        assert_eq!(m.device.heard[512..], vec![i16::MAX; 128]);
        assert_eq!([0, 3, 7].map(|s| m.stats(s, Output).xruns), [0, 1, 0]);
    }

    #[test]
    fn a_short_stream_is_silent_and_counted_once_while_others_go_on() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        for s in [0, 1, 2] { m.open(s, Output).unwrap(); }
        m.write(0, &pcm(10, 512)).unwrap();
        m.write(1, &pcm(5, 64)).unwrap();
        for _ in 0..4 { m.device.wants = 512; m.pump(); }
        let mut expected = vec![15i16; 128];
        expected.extend([10; 896]);
        assert_eq!(m.device.heard, expected);
        // Stream 2 never started, so it did not run dry.
        assert_eq!([0, 1, 2].map(|s| m.stats(s, Output).xruns), [0, 1, 0]);
        m.write(1, &pcm(7, 128)).unwrap();
        m.device.wants = 512;
        m.pump();
        assert_eq!(m.device.heard[1024..], [7; 256]);
        assert_eq!([0, 1, 2].map(|s| m.stats(s, Output).xruns), [1, 1, 0]);
        m.device.xruns[0] = 1; // the device ran out in spite of stream 1
        m.pump();
        assert_eq!([0, 1, 2].map(|s| m.stats(s, Output).xruns), [1, 2, 0]);
    }

    #[test]
    fn a_full_queue_pushes_back_and_order_survives_many_wraps() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        m.open(0, Output).unwrap();
        for _ in 0..OUTPUT_BYTES / 1024 { m.write(0, &pcm(1, 256)).unwrap(); }
        assert_eq!(m.write(0, &pcm(1, 1)), Err(Error::Again));
        m.device.wants = OUTPUT_BYTES;
        m.pump();
        m.device.heard.clear();
        let mut next = 0i16;
        for _ in 0..200 {
            let block: Vec<u8> = (0..230).flat_map(|i| (next + i).to_le_bytes()).collect();
            next += 230;
            m.write(0, &block).unwrap();
            m.device.wants = 460;
            m.pump();
            next %= 23000;
        }
        assert!(m.device.heard.iter().enumerate().all(|(i, &v)| v == (i % 23000) as i16));
        assert_eq!(m.device.heard.len(), 200 * 230);
    }

    #[test]
    fn every_reader_gets_the_input_and_a_slow_one_loses_only_its_own() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        m.open(0, Input).unwrap();
        m.device.mic = pcm(1, 100);
        m.open(1, Input).unwrap(); // must not hear what came before it
        assert_eq!((m.stats(0, Input).queued, m.stats(1, Input).queued), (400, 0));
        let mut out = [0u8; 1024];
        for i in 0..160 {
            m.device.mic = pcm(i, 128);
            m.pump();
            while let Ok(n) = m.peek(0, &mut out) { m.consume(0, n); }
        }
        assert_eq!(m.stats(0, Input), StreamStats { queued: 0, xruns: 0 });
        let slow = m.stats(1, Input);
        assert!(slow.xruns == 3 && slow.queued == FIFO_BYTES, "{slow:?}");
        // What is left is the newest input, unbroken.
        let mut values = vec![];
        while let Ok(n) = m.peek(1, &mut out) {
            values.extend(out[..n].chunks_exact(2).map(|v| i16::from_le_bytes([v[0], v[1]])));
            m.consume(1, n);
        }
        assert_eq!(values.last(), Some(&159));
        assert!(values.windows(2).all(|v| v[1] - v[0] == 0 || v[1] - v[0] == 1));
        assert_eq!(m.write(1, &out), Err(Error::NoDevice));
    }

    #[test]
    fn closing_wipes_and_playback_drains_but_recording_stops_at_once() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        for s in [0, 1] { m.open(s, Input).unwrap(); }
        m.device.mic = pcm(9, 64);
        m.pump();
        m.close(0, Input);
        assert!(m.device.open[1]);
        assert!(m.queues.slots[0].fifo.data.iter().all(|&b| b == 0));
        assert_eq!(m.stats(1, Input).queued, 256);
        m.close(1, Input);
        assert!(!m.device.open[1]);
        assert!(m.queues.slots.iter().all(|s| s.fifo.data.iter().all(|&b| b == 0)));

        m.open(2, Output).unwrap();
        m.write(2, &pcm(4, 8)).unwrap();
        m.device.wants = 32;
        m.pump();
        m.device.queued = 32;
        m.close(2, Output);
        m.pump();
        assert!(m.device.open[0]); // still playing the end of it
        // Memory is read, but the codec may still hold the end: silence
        // follows it before the device stops.
        m.device.queued = 0;
        m.device.wants = TAIL - 4;
        m.pump();
        assert!(m.device.open[0]);
        // Another sound during the silence plays on the same device, and
        // its own end gets the whole silence again.
        m.open(3, Output).unwrap();
        m.write(3, &pcm(6, 1)).unwrap();
        m.device.wants = 4;
        m.pump();
        m.close(3, Output);
        m.device.wants = TAIL + 100;
        m.device.queued = 4;
        m.pump();
        assert!(m.device.open[0]);
        assert_eq!(m.device.wants, 100);
        m.device.queued = 0;
        m.pump();
        assert!(!m.device.open[0]);
        let mut heard = vec![4; 16];
        heard.extend(vec![0; (TAIL - 4) / 2]);
        heard.extend([6, 6]);
        heard.extend(vec![0; TAIL / 2]);
        assert!(m.device.heard == heard);
        m.open(2, Output).unwrap();
        assert!(m.device.open[0]);
    }

    #[test]
    fn programs_that_write_a_little_at_a_time_never_leave_a_gap() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        m.open(0, Output).unwrap();
        m.write(0, &pcm(1, 64)).unwrap();
        m.device.wants = 16384;
        m.pump();
        // Alone it plays at once; the device's own lead covers the rest.
        assert_eq!((m.device.heard.len(), m.stats(0, Output)), (128, StreamStats::default()));
        // Another joins: it gathers a lead first, then is waited for.
        m.device.queued = 10000;
        m.open(1, Output).unwrap();
        m.write(1, &pcm(100, 64)).unwrap();
        m.write(0, &pcm(1, 64)).unwrap();
        m.pump();
        assert_eq!((m.device.heard.len(), m.stats(1, Output).queued), (256, 256));
        for _ in 0..15 { m.write(1, &pcm(100, 64)).unwrap(); }
        for _ in 0..64 {
            m.write(1, &pcm(100, 16)).unwrap();
            m.pump();
            m.write(0, &pcm(1, 16)).unwrap();
            m.pump();
        }
        assert!(m.device.heard[..256].iter().all(|&v| v == 1));
        assert!(m.device.heard[256..].iter().all(|&v| v == 101));
        assert_eq!((m.device.heard.len(), m.stats(0, Output)), (256 + 64 * 32, StreamStats::default()));
        // It stops writing. Once the device runs low the other goes on
        // alone, and the gap belongs to the one that stopped.
        m.pump();
        assert_eq!(m.stats(1, Output).queued, 4096);
        m.device.queued = m.device.low();
        m.pump();
        assert_eq!([0, 1].map(|s| m.stats(s, Output).xruns), [1, 0]);
        assert_eq!(m.device.heard.last(), Some(&100));
    }

    #[test]
    fn a_short_sound_joins_after_a_while_and_stopping_drops_everything() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        for s in [0, 1] { m.open(s, Output).unwrap(); }
        m.write(0, &pcm(1, 2048)).unwrap();
        m.device.wants = 512;
        m.pump();
        m.write(1, &pcm(100, 32)).unwrap();
        m.device.wants = 5000;
        m.pump();
        let joined = m.device.heard.iter().position(|&v| v == 101).unwrap();
        assert_eq!(joined, 256 + LEAD / 2);
        assert_eq!(m.device.heard.iter().filter(|&&v| v == 101).count(), 64);
        m.open(2, Input).unwrap();
        m.stop();
        assert_eq!(m.device.open, [false; 2]);
        assert!(m.queues.slots.iter().all(|s| s.direction().is_none() && s.fifo.data.iter().all(|&b| b == 0)));
        m.stop();
        m.open(0, Output).unwrap();
        assert!(m.device.open[0]);
    }

    #[test]
    fn a_replaced_device_starts_with_empty_queues() {
        let (mut q, mut d) = (Queues::new(), device());
        let mut m = mixer!(q, d);
        m.open(0, Output).unwrap();
        m.open(1, Input).unwrap();
        m.write(0, &pcm(4, 8)).unwrap();
        *m.device = Device { epoch: 2, ..Default::default() };
        m.pump();
        assert!(m.queues.slots.iter().all(|s| s.direction().is_none() && s.fifo.len == 0));
        assert_eq!(m.write(0, &pcm(4, 8)), Err(Error::NoDevice));
        m.close(0, Output); // an old close never reaches the new device
        m.open(0, Output).unwrap();
        assert_eq!(m.open(0, Output), Err(Error::Busy));
        assert_eq!(m.open(STREAMS, Output), Err(Error::Invalid));
    }
}
