//! Cursors over a cyclic PCM buffer that an audio engine never stops
//! reading (playback) or writing (capture).
//!
//! All positions are absolute byte counts; only a span handed out to the
//! caller is a buffer offset. The CPU stays `margin` bytes away from the
//! engine's reported position on both sides. Nothing here touches memory:
//! the owner copies and clears exactly the spans it is given.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RingError {
    /// The engine reported a position outside the buffer.
    Position,
    /// So much time passed that the engine may have gone round unseen.
    Lost,
}

/// Up to two pieces of the buffer, in order: (offset, length).
pub type Spans = [(usize, usize); 2];

#[derive(Clone, Copy, Debug)]
struct Cursor {
    size: u64,
    margin: u64,
    last: u64,
    at: u64,
}

impl Cursor {
    fn new(size: usize, margin: usize) -> Option<Self> {
        (size >= 4096 && size % 4 == 0 && margin >= 4 && margin % 4 == 0 && margin <= size / 8)
            .then_some(Self { size: size as u64, margin: margin as u64, last: 0, at: 0 })
    }

    /// `elapsed` is how many bytes the clock says could have passed since
    /// the previous call; a position alone cannot show a whole lap.
    fn advance(&mut self, position: usize, elapsed: u64) -> Result<(), RingError> {
        let position = position as u64;
        if position >= self.size { return Err(RingError::Position); }
        if elapsed >= self.size - 2 * self.margin { return Err(RingError::Lost); }
        let position = position & !3; // whole frames only
        self.at += (position + self.size - self.last) % self.size;
        self.last = position;
        Ok(())
    }

    fn spans(&self, from: u64, len: u64) -> Spans {
        let offset = from % self.size;
        let first = len.min(self.size - offset);
        [(offset as usize, first as usize), (0, (len - first) as usize)]
    }
}

/// Playback. What is not written yet must be silent, so the played part is
/// cleared again: running dry gives silence, never an old sample.
#[derive(Clone, Copy, Debug)]
pub struct PlayRing {
    cursor: Cursor,
    target: u64,
    written: u64,
    /// End of the last program data, not counting skipped silence.
    data: u64,
    clean: u64,
    xruns: u32,
    dry: bool,
}

impl PlayRing {
    /// For a cleared buffer and a stopped engine at position zero. `target`
    /// is how far ahead of the engine the ring is kept filled. After silence
    /// new data starts half of it ahead: an engine that reads in bursts must
    /// not pass the first sample while it is being written.
    pub fn new(size: usize, margin: usize, target: usize) -> Option<Self> {
        let cursor = Cursor::new(size, margin)?;
        (target % 4 == 0 && target >= 4 * margin && target <= size - 2 * margin).then_some(Self {
            cursor, target: target as u64, written: target as u64 / 2, data: 0, clean: 0, xruns: 0, dry: true,
        })
    }

    /// Follow the engine. The returned spans were played: clear them.
    pub fn advance(&mut self, position: usize, elapsed: u64) -> Result<Spans, RingError> {
        self.cursor.advance(position, elapsed)?;
        let next = self.cursor.at + self.cursor.margin;
        if self.written < next && !self.dry {
            // The engine is about to read what nobody wrote.
            self.xruns = self.xruns.saturating_add(1);
            self.dry = true;
        }
        if self.dry { self.written = self.written.max(self.cursor.at + self.target / 2); }
        let clean = self.cursor.at.saturating_sub(self.cursor.margin).max(self.clean);
        let spans = self.cursor.spans(self.clean, clean - self.clean);
        self.clean = clean;
        Ok(spans)
    }

    /// Bytes to add now to stay `target` ahead.
    pub fn demand(&self) -> usize {
        (self.cursor.at + self.target).saturating_sub(self.written) as usize
    }

    /// Where the next `len` bytes go, all or nothing. Copy, then `commit`.
    pub fn reserve(&self, len: usize) -> Option<Spans> {
        (len != 0 && len % 4 == 0 && len as u64 <= self.clean + self.cursor.size - self.written)
            .then(|| self.cursor.spans(self.written, len as u64))
    }

    pub fn commit(&mut self, len: usize) {
        debug_assert!(self.reserve(len).is_some());
        self.written += len as u64;
        self.data = self.written;
        self.dry = false;
    }

    /// Program data the engine has not passed yet.
    pub fn queued(&self) -> usize { self.data.saturating_sub(self.cursor.at) as usize }
    pub fn played(&self) -> u64 { self.cursor.at }
    pub fn xruns(&self) -> u32 { self.xruns }
}

/// Capture. The reader that falls behind loses the oldest part, and is told.
#[derive(Clone, Copy, Debug)]
pub struct RecordRing {
    cursor: Cursor,
    read: u64,
    xruns: u32,
}

impl RecordRing {
    pub fn new(size: usize, margin: usize) -> Option<Self> {
        Some(Self { cursor: Cursor::new(size, margin)?, read: 0, xruns: 0 })
    }

    pub fn advance(&mut self, position: usize, elapsed: u64) -> Result<(), RingError> {
        self.cursor.advance(position, elapsed)?;
        // Unread data the engine is about to overwrite is given up early
        // and in one large piece, not sample by sample in a race with it.
        let c = &self.cursor;
        if c.at - self.read > c.size - 2 * c.margin {
            self.read = c.at - c.size / 2;
            self.xruns = self.xruns.saturating_add(1);
        }
        Ok(())
    }

    pub fn ready(&self) -> usize {
        self.cursor.at.saturating_sub(self.cursor.margin).saturating_sub(self.read) as usize
    }

    /// The oldest `len` unread bytes, or fewer if fewer are ready.
    pub fn peek(&self, len: usize) -> Spans {
        self.cursor.spans(self.read, (len & !3).min(self.ready()) as u64)
    }

    pub fn consume(&mut self, len: usize) {
        debug_assert!(len <= self.ready() && len % 4 == 0);
        self.read += len as u64;
    }

    pub fn captured(&self) -> u64 { self.cursor.at }
    pub fn xruns(&self) -> u32 { self.xruns }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SIZE: usize = 24 * 1024;
    const MARGIN: usize = 512;

    fn copy(spans: Spans, mut each: impl FnMut(usize)) {
        for (at, len) in spans { (at..at + len).step_by(4).for_each(&mut each); }
    }

    /// A model engine that reads the ring as the device would.
    struct Engine { buffer: Vec<u32>, position: usize, heard: Vec<u32> }
    impl Engine {
        fn new() -> Self { Self { buffer: vec![0; SIZE / 4], position: 0, heard: vec![] } }
        fn run(&mut self, bytes: usize) {
            for _ in 0..bytes / 4 {
                self.heard.push(self.buffer[self.position / 4]);
                self.position = (self.position + 4) % SIZE;
            }
        }
    }
    fn write(ring: &mut PlayRing, engine: &mut Engine, next: &mut u32, len: usize) {
        copy(ring.reserve(len).unwrap(), |at| { engine.buffer[at / 4] = *next; *next += 1; });
        ring.commit(len);
    }
    fn advance(ring: &mut PlayRing, engine: &mut Engine, elapsed: usize) {
        let spans = ring.advance(engine.position, elapsed as u64).unwrap();
        copy(spans, |at| engine.buffer[at / 4] = 0);
    }

    #[test]
    fn many_laps_are_gapless_whatever_the_poll_step() {
        for step in [4, 1000, 1024, 4092, 7000] {
            let mut ring = PlayRing::new(SIZE, MARGIN, 8192).unwrap();
            let (mut engine, mut next) = (Engine::new(), 1u32);
            for _ in 0..(20 * SIZE / step).min(3000) {
                while ring.demand() >= 4 {
                    let len = ring.demand().min(1024);
                    write(&mut ring, &mut engine, &mut next, len);
                }
                engine.run(step);
                advance(&mut ring, &mut engine, step);
            }
            assert_eq!(ring.xruns(), 0, "step {step}");
            let heard = &engine.heard[1024..]; // half the target is lead
            assert!(engine.heard[..1024].iter().all(|&v| v == 0));
            assert!(heard.iter().enumerate().all(|(i, &v)| v == i as u32 + 1), "step {step}");
        }
    }

    #[test]
    fn running_dry_is_silence_counted_once_and_then_recovers() {
        let mut ring = PlayRing::new(SIZE, MARGIN, 8192).unwrap();
        let (mut engine, mut next) = (Engine::new(), 1u32);
        // Idle laps before any data are not an underrun.
        for _ in 0..30 { engine.run(2048); advance(&mut ring, &mut engine, 2048); }
        assert_eq!((ring.xruns(), ring.queued()), (0, 0));
        write(&mut ring, &mut engine, &mut next, 4096);
        assert_eq!(ring.queued(), 4096 + 4096);
        for _ in 0..40 { engine.run(2048); advance(&mut ring, &mut engine, 2048); }
        assert_eq!((ring.xruns(), ring.queued()), (1, 0));
        // Laps after the data never repeat it.
        let expected: Vec<u32> = (1..next).collect();
        assert_eq!(engine.heard.iter().copied().filter(|&v| v != 0).collect::<Vec<_>>(), expected);
        write(&mut ring, &mut engine, &mut next, 1024);
        for _ in 0..8 { engine.run(1024); advance(&mut ring, &mut engine, 1024); }
        assert_eq!(ring.xruns(), 2);
        assert_eq!(engine.heard.iter().filter(|&&v| v != 0).count() as u32, next - 1);
    }

    #[test]
    fn the_writer_never_reaches_the_engine() {
        let mut ring = PlayRing::new(SIZE, MARGIN, 8192).unwrap();
        assert_eq!(ring.reserve(SIZE), None);
        ring.commit(SIZE - 4096);
        assert_eq!(ring.reserve(4), None);
        assert_eq!(ring.demand(), 0);
        // Played bytes come back only once the engine is a margin past them.
        assert_eq!(ring.advance(MARGIN, 0).unwrap(), [(0, 0), (0, 0)]);
        assert_eq!(ring.reserve(4), None);
        assert_eq!(ring.advance(MARGIN + 8, 0).unwrap(), [(0, 8), (0, 0)]);
        assert_eq!(ring.reserve(8), Some([(0, 8), (0, 0)]));
        for bad in [0, 2, 12] { assert_eq!(ring.reserve(bad), None); }
    }

    #[test]
    fn bad_positions_and_unseen_laps_are_errors() {
        let mut ring = PlayRing::new(SIZE, MARGIN, 8192).unwrap();
        assert_eq!(ring.advance(SIZE, 0), Err(RingError::Position));
        assert_eq!(ring.advance(0, (SIZE - 2 * MARGIN) as u64), Err(RingError::Lost));
        assert!(ring.advance(1023, (SIZE - 2 * MARGIN) as u64 - 1).is_ok());
        assert_eq!(ring.played(), 1020);
        let mut record = RecordRing::new(SIZE, MARGIN).unwrap();
        assert_eq!(record.advance(usize::MAX, 0), Err(RingError::Position));
        assert_eq!(record.advance(0, u64::MAX), Err(RingError::Lost));
        for (size, margin) in [(0, 512), (4098, 512), (SIZE, 0), (SIZE, 6), (4096, 1024)] {
            assert!(RecordRing::new(size, margin).is_none());
        }
        for target in [0, 1024, 8190, SIZE] { assert!(PlayRing::new(SIZE, MARGIN, target).is_none()); }
    }

    #[test]
    fn capture_is_continuous_and_a_slow_reader_loses_the_oldest_part() {
        let mut ring = RecordRing::new(SIZE, MARGIN).unwrap();
        let mut buffer = vec![0u32; SIZE / 4];
        let (mut position, mut sample, mut got) = (0, 0u32, vec![]);
        let mut record = |ring: &mut RecordRing, buffer: &mut Vec<u32>, bytes: usize| {
            for _ in 0..bytes / 4 {
                sample += 1;
                buffer[position / 4] = sample;
                position = (position + 4) % SIZE;
            }
            ring.advance(position, bytes as u64).unwrap();
        };
        for _ in 0..200 {
            record(&mut ring, &mut buffer, 1500);
            while ring.ready() != 0 {
                let spans = ring.peek(1024);
                copy(spans, |at| got.push(buffer[at / 4]));
                ring.consume(spans[0].1 + spans[1].1);
            }
        }
        assert!(got.iter().enumerate().all(|(i, &v)| v == i as u32 + 1));
        assert_eq!(got.len() * 4 + MARGIN, ring.captured() as usize);
        assert_eq!(ring.xruns(), 0);
        for _ in 0..3 { record(&mut ring, &mut buffer, 8000); }
        assert_eq!(ring.xruns(), 1);
        assert_eq!(ring.ready(), SIZE / 2 - MARGIN);
        let (at, len) = ring.peek(4)[0];
        assert_eq!((len, u64::from(buffer[at / 4])), (4, (ring.captured() - SIZE as u64 / 2) / 4 + 1));
    }
}
