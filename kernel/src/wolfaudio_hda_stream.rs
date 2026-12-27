//! Playback and capture that never stop, inside the sealed QEMU proof.
//!
//! Each direction runs one cyclic descriptor list over six leased pages.
//! The CPU works in a page only where `audio_ring` says the engine is not:
//! ahead of it for playback, behind it for capture. The mixer above shares
//! the pair between programs. Nothing here admits a production device.
use super::*;
use wolfos_model::audio_ring::{PlayRing, RecordRing, RingError, Spans};
use wolfos_model::audio_service::*;

const PAGES: usize = 6;
const RING: usize = PAGES * pcm::PAGE_BYTES;
/// QEMU moves up to 10 ms (1920 bytes) at a time, more when it is late.
const MARGIN: usize = 2048;
const TARGET: usize = 16 * 1024;
const CLOCKS_PER_BYTE: u32 = 125; // 24 MHz over 192000 bytes a second
const INPUT: [usize; PAGES] = [INPUT_DATA[0], INPUT_DATA[1], INPUT_DATA[2], INPUT_DATA[3], INPUT_GUARD[0], INPUT_GUARD[1]];
const OUTPUT: [usize; PAGES] = [OUTPUT_DATA[0], OUTPUT_DATA[1], OUTPUT_DATA[2], OUTPUT_DATA[3], OUTPUT_GUARD[0], OUTPUT_GUARD[1]];

struct Lane {
    stream: usize,
    clock: u32,
    /// Started again after the CPU was away longer than a lap.
    restarts: u32,
}

/// The HDA device behind the mixer. Only a sealed proof can make one: it
/// needs that proof's leased and mapped frames.
pub(crate) struct Duplex<'a> {
    frames: &'a Frames,
    lanes: [Lane; 2],
    play: Option<PlayRing>,
    record: Option<RecordRing>,
    /// Why the device ended; it stays ended.
    fault: Option<&'static str>,
}

impl<'a> Duplex<'a> {
    pub(super) fn new(frames: &'a Frames, output: usize) -> Self {
        let lane = |stream| Lane { stream, clock: 0, restarts: 0 };
        Self { frames, lanes: [lane(output), lane(STREAM)], play: None, record: None, fault: None }
    }

    fn roles(direction: Direction) -> ([usize; PAGES], usize) {
        match direction { Direction::Output => (OUTPUT, OUTPUT_BDL), Direction::Input => (INPUT, BDL) }
    }

    /// Visit a ring span page by page, as (address, length). The engine is
    /// running, so no reference to these bytes may exist: raw copies only.
    fn each_piece(&self, roles: [usize; PAGES], spans: Spans, mut each: impl FnMut(*mut u8, usize)) {
        for (mut at, mut len) in spans {
            while len != 0 {
                let within = at % pcm::PAGE_BYTES;
                let n = len.min(pcm::PAGE_BYTES - within);
                let page = self.frames.hhdm + self.frames.phys[roles[at / pcm::PAGE_BYTES]];
                each((page + within as u64) as *mut u8, n);
                at += n;
                len -= n;
            }
        }
    }

    fn silence(&self, spans: Spans) {
        // SAFETY: played bytes of leased output pages, a margin behind the
        // engine; `each_piece` stays inside them.
        self.each_piece(OUTPUT, spans, |at, n| unsafe { core::ptr::write_bytes(at, 0, n) });
    }

    fn start(&mut self, direction: Direction) -> Result<(), &'static str> {
        let stream = self.lanes[direction as usize].stream;
        if !stop_stream(stream) { return Err("audio_stream_not_stopped"); }
        let (roles, table) = Self::roles(direction);
        for role in roles { self.frames.page(role).fill(0); }
        if !pcm::encode_bdl(self.frames.dma[table], roles.map(|r| self.frames.dma[r]), true, self.frames.page(table)) {
            return Err("audio_stream_bdl");
        }
        setup_window(stream, self.frames.dma[table], if direction == Direction::Input { 1 } else { 2 }, PAGES)?;
        match direction {
            Direction::Output => self.play = PlayRing::new(RING, MARGIN, TARGET),
            Direction::Input => self.record = RecordRing::new(RING, MARGIN),
        }
        fence(Ordering::SeqCst);
        self.lanes[direction as usize].clock = read32(WALCLK);
        write16(stream, RUN);
        if wait(|| read16(stream) & RUN != 0) { Ok(()) } else { Err("audio_stream_start") }
    }

    /// Stop, then wipe. Capture must not outlive its last reader.
    fn stop(&mut self, direction: Direction) -> bool {
        if !stop_stream(self.lanes[direction as usize].stream) { return false; }
        let (roles, table) = Self::roles(direction);
        for role in roles { self.frames.page(role).fill(0); }
        self.frames.page(table).fill(0);
        match direction { Direction::Output => self.play = None, Direction::Input => self.record = None }
        true
    }

    fn running(&self, direction: Direction) -> bool {
        match direction { Direction::Output => self.play.is_some(), Direction::Input => self.record.is_some() }
    }

    /// The engines may still own memory: leave it to the proof's shutdown.
    fn poison(&mut self, why: &'static str) {
        for lane in &self.lanes { let _ = stop_stream(lane.stream); }
        (self.play, self.record, self.fault) = (None, None, Some(why));
        serial::write_fmt(format_args!("WOLFOS_AUDIO_DEVICE_FAILED reason={why}\n"));
    }

    /// Follow both engines. Being away for a lap is recovered by starting
    /// that lane again; an engine fault ends the device.
    fn follow(&mut self) -> Result<(), &'static str> {
        for direction in [Direction::Output, Direction::Input] {
            if !self.running(direction) { continue; }
            let lane = &mut self.lanes[direction as usize];
            let (control, status) = (read16(lane.stream), read8(lane.stream + 3));
            let position = read32(lane.stream + 4) as usize;
            let clock = read32(WALCLK);
            let elapsed = clock.wrapping_sub(lane.clock) / CLOCKS_PER_BYTE;
            lane.clock = clock;
            if control & RUN == 0 || status & 0x18 != 0 {
                return Err("audio_stream_engine_fault");
            }
            let followed = match (&mut self.play, &mut self.record, direction) {
                (Some(ring), _, Direction::Output) => ring.advance(position, elapsed.into()).map(Some),
                (_, Some(ring), Direction::Input) => ring.advance(position, elapsed.into()).map(|()| None),
                _ => Ok(None),
            };
            match followed {
                Ok(Some(played)) => self.silence(played),
                Ok(None) => {}
                Err(RingError::Lost) => {
                    let lost = match direction {
                        Direction::Output => self.play.map_or(0, |r| r.xruns()),
                        Direction::Input => self.record.map_or(0, |r| r.xruns()),
                    };
                    let lane = &mut self.lanes[direction as usize];
                    lane.restarts = lane.restarts.saturating_add(lost + 1);
                    serial::write_fmt(format_args!(
                        "WOLFOS_AUDIO_LANE_RESTART direction={} away_ms={}\n",
                        if direction == Direction::Output { "play" } else { "record" }, elapsed / 192,
                    ));
                    self.start(direction)?;
                }
                Err(RingError::Position) => return Err("audio_stream_position"),
            }
        }
        Ok(())
    }
}

impl Backend for Duplex<'_> {
    fn generation(&self) -> u64 { if self.fault.is_none() { 1 } else { 2 } }
    fn available(&self, _: Direction) -> bool { self.fault.is_none() }
    fn poll(&mut self) {
        if self.fault.is_none() && let Err(why) = self.follow() { self.poison(why); }
    }
    fn open(&mut self, _: usize, direction: Direction) -> Result<(), Error> {
        if self.fault.is_some() { return Err(Error::NoDevice); }
        if self.running(direction) { return Err(Error::Busy); }
        self.start(direction).map_err(|why| { self.poison(why); Error::Io })
    }
    fn close(&mut self, _: usize, direction: Direction) {
        if self.running(direction) && !self.stop(direction) { self.poison("audio_stream_not_stopped"); }
    }
    fn demand(&self) -> usize { self.play.map_or(0, |r| r.demand()) }
    fn write(&mut self, _: usize, data: &[u8]) -> Result<(), Error> {
        let spans = self.play.ok_or(Error::NoDevice)?.reserve(data.len()).ok_or(Error::Again)?;
        let mut rest = data;
        // SAFETY: unwritten bytes of leased output pages, ahead of the
        // engine; the pieces add up to `data.len()`.
        self.each_piece(OUTPUT, spans, |at, n| unsafe {
            core::ptr::copy_nonoverlapping(rest.as_ptr(), at, n);
            rest = &rest[n..];
        });
        fence(Ordering::SeqCst);
        if let Some(ring) = &mut self.play { ring.commit(data.len()); }
        Ok(())
    }
    fn peek(&mut self, _: usize, data: &mut [u8]) -> Result<usize, Error> {
        let spans = self.record.ok_or(Error::NoDevice)?.peek(data.len());
        let total = spans[0].1 + spans[1].1;
        if total == 0 { return Err(Error::Again); }
        fence(Ordering::SeqCst);
        let mut done = 0;
        // SAFETY: finished bytes of leased input pages, behind the engine;
        // the pieces add up to `total`, at most `data.len()`.
        self.each_piece(INPUT, spans, |at, n| unsafe {
            core::ptr::copy_nonoverlapping(at, data[done..done + n].as_mut_ptr(), n);
            done += n;
        });
        Ok(total)
    }
    fn consume(&mut self, _: usize, bytes: usize) {
        if let Some(ring) = &mut self.record { ring.consume(bytes); }
    }
    fn stats(&self, _: usize, direction: Direction) -> StreamStats {
        let (queued, xruns) = match direction {
            Direction::Output => self.play.map_or((0, 0), |r| (r.queued(), r.xruns())),
            Direction::Input => self.record.map_or((0, 0), |r| (r.ready(), r.xruns())),
        };
        StreamStats { queued, xruns: xruns.saturating_add(self.lanes[direction as usize].restarts) }
    }
}

#[cfg(not(protected_desktop))]
pub(super) use proof::prove;
#[cfg(not(protected_desktop))]
mod proof {
    use super::super::runtime::{Memory, err};
    use wolfos_model::audio_mixer::{Mixer, Queues};
    use super::*;

    /// Frames each program plays: one second, eight laps of the ring.
    const PLAYED: usize = 48_000;
    /// A fourth sound after everything ran dry.
    const RESUMED: usize = 4096;
    const BLOCK: usize = MAX_BYTES / 4;
    const PROGRAMS: usize = 3;

    /// What program `p` plays at frame `i`; the host script has the same table.
    fn tone(p: usize, i: usize) -> (i16, i16) {
        let ramp = |step: usize, period: usize, scale: i16| ((i * step % period) as i16 - (period / 2) as i16) * scale;
        match p {
            0 => (ramp(7, 12289, 1), ramp(1, 8191, 1)),
            1 => (ramp(3, 4099, 1), ramp(5, 6007, 1)),
            _ => (ramp(1, 977, 8), ramp(11, 1999, 1)),
        }
    }

    /// Checks that captured frames follow each other without a gap.
    struct Listener { phase: Option<usize>, frames: usize }
    impl Listener {
        fn hear(&mut self, data: &[u8], signal: bool) -> bool {
            data.chunks_exact(4).all(|pair| {
                let got = (i16::from_le_bytes([pair[0], pair[1]]), i16::from_le_bytes([pair[2], pair[3]]));
                self.frames += 1;
                if !signal { return got == (0, 0); }
                let at = match self.phase {
                    Some(at) => at,
                    None => match (0..64).find(|&i| pcm::sample(i) == got) { Some(at) => at, None => return false },
                };
                self.phase = Some((at + 1) % 64);
                got == pcm::sample(at)
            })
        }
    }

    static mut QUEUES: Queues = Queues::new();
    static mut SERVICE: Service<4> = Service::new();

    /// Three programs play one unbroken second together, each at its own
    /// volume, while two record: one keeps up, one falls behind and is then
    /// refused the microphone. Then everything runs dry and starts again, and
    /// the CPU stays away for longer than a lap.
    pub(in super::super) fn prove(frames: &Frames, output: usize, signal: bool) -> Result<(), &'static str> {
        // SAFETY: this proof runs once, on the boot CPU, before any scheduler;
        // nothing else names these statics.
        let (queues, service) = unsafe { (&mut *(&raw mut QUEUES), &mut *(&raw mut SERVICE)) };
        let mut device = Duplex::new(frames, output);
        let mut memory = Memory::new();
        const IMAGE: &[u8] = b"sealed-audio-stream-fixture";
        let ok = |value: u64| i64::try_from(value).ok().filter(|&v| v > 0).map(|v| v as u64);
        macro_rules! call {
            ($pid:expr, $number:expr, $args:expr) => {
                service.call($pid as u64, $number, $args, Controls::new(),
                    &mut Mixer { queues: &mut *queues, device: &mut device }, &mut memory)
            };
        }
        macro_rules! pump {
            () => {{
                Mixer { queues: &mut *queues, device: &mut device }.pump();
                if let Some(why) = device.fault { return Err(why); }
            }};
        }
        let mut play = [0u64; PROGRAMS];
        for (p, handle) in play.iter_mut().enumerate() {
            service.enroll(p as u64 + 1, IMAGE, Some(IMAGE)).map_err(|_| "audio_stream_enroll")?;
            *handle = ok(call!(p + 1, SYS_AUDIO_OPEN, [0, FORMAT_PCM16_STEREO_48K, 0])).ok_or("audio_stream_open")?;
        }
        let mut half = Controls::new();
        half.set_volume(50);
        service.set_volume(3, half).map_err(|_| "audio_stream_volume")?;
        let mut mic = [0u64; 2];
        for (p, handle) in mic.iter_mut().enumerate() {
            service.microphone(p as u64 + 1, true, &mut Mixer { queues: &mut *queues, device: &mut device })
                .map_err(|_| "audio_stream_grant")?;
            *handle = ok(call!(p + 1, SYS_AUDIO_OPEN, [1, FORMAT_PCM16_STEREO_48K, 0])).ok_or("audio_stream_open_input")?;
        }

        let mut listener = Listener { phase: None, frames: 0 };
        let mut at = [0usize; PROGRAMS];
        let (mut dropped, mut after_revoke, mut turns) = (0, 0, 0u32);
        while at.iter().any(|&a| a < PLAYED) {
            turns += 1;
            if turns > 40_000_000 { return Err("audio_stream_stalled"); }
            for p in 0..PROGRAMS {
                while at[p] < PLAYED {
                    for (i, pair) in memory.data.chunks_exact_mut(4).enumerate() {
                        let (l, r) = tone(p, at[p] + i);
                        pair[..2].copy_from_slice(&l.to_le_bytes());
                        pair[2..].copy_from_slice(&r.to_le_bytes());
                    }
                    let bytes = (PLAYED - at[p]).min(BLOCK) * 4;
                    match call!(p + 1, SYS_AUDIO_WRITE, [play[p], 4096, bytes as u64]) {
                        n if n == bytes as u64 => at[p] += bytes / 4,
                        n if n == err(Error::Again) => break,
                        _ => return Err("audio_stream_write"),
                    }
                }
            }
            pump!();
            loop {
                let n = call!(1, SYS_AUDIO_READ, [mic[0], 4096, MAX_BYTES as u64]);
                if n == err(Error::Again) { break; }
                if n > MAX_BYTES as u64 || !listener.hear(&memory.data[..n as usize], signal) {
                    return Err("audio_stream_capture");
                }
                if dropped != 0 { after_revoke += n as usize / 4; }
            }
            // The second program never reads. Once it has lost input, take its
            // consent away; the first must not notice.
            if dropped == 0 && at[0] >= PLAYED / 2 {
                dropped = ok(call!(2, SYS_AUDIO_STATUS, [STATUS_XRUNS, mic[1], 0])).ok_or("audio_stream_no_overrun")?;
                service.microphone(2, false, &mut Mixer { queues: &mut *queues, device: &mut device })
                    .map_err(|_| "audio_stream_revoke")?;
                if call!(2, SYS_AUDIO_READ, [mic[1], 4096, 4]) != err(Error::Denied) || !device.running(Direction::Input) {
                    return Err("audio_stream_revoke_other");
                }
            }
        }
        if call!(1, SYS_AUDIO_STATUS, [STATUS_XRUNS, mic[0], 0]) != 0 || listener.frames < PLAYED / 2 || after_revoke == 0 {
            return Err("audio_stream_reader_lost_input");
        }
        // Nobody ran dry before the last sample was handed over.
        for (p, &handle) in play.iter().enumerate() {
            if call!(p + 1, SYS_AUDIO_STATUS, [STATUS_XRUNS, handle, 0]) != 0 { return Err("audio_stream_underrun"); }
        }
        let laps = device.play.map_or(0, |r| r.played()) as usize / RING;

        // Everything runs dry once, and the ring then holds only silence.
        let drain = |device: &mut Duplex<'_>, queues: &mut Queues| -> Result<(), &'static str> {
            let start = read32(WALCLK);
            while read32(WALCLK).wrapping_sub(start) < 24_000_000 / 2 {
                Mixer { queues: &mut *queues, device: &mut *device }.pump();
                if let Some(why) = device.fault { return Err(why); }
            }
            if device.stats(0, Direction::Output).queued == 0 { Ok(()) } else { Err("audio_stream_not_drained") }
        };
        drain(&mut device, queues)?;
        for (p, &handle) in play.iter().enumerate() {
            if call!(p + 1, SYS_AUDIO_STATUS, [STATUS_XRUNS, handle, 0]) != 1 { return Err("audio_stream_dry_count"); }
        }
        let mut resumed = 0;
        while resumed < RESUMED {
            for (i, pair) in memory.data.chunks_exact_mut(4).enumerate() {
                let (l, r) = tone(1, resumed + i);
                pair[..2].copy_from_slice(&l.to_le_bytes());
                pair[2..].copy_from_slice(&r.to_le_bytes());
            }
            let n = call!(1, SYS_AUDIO_WRITE, [play[0], 4096, MAX_BYTES as u64]);
            if n == MAX_BYTES as u64 { resumed += BLOCK; } else if n != err(Error::Again) { return Err("audio_stream_resume"); }
            pump!();
        }
        drain(&mut device, queues)?;

        // Away for 150 ms: a lap is 128 ms. Both lanes must notice and restart.
        let before = [Direction::Output, Direction::Input].map(|d| device.stats(0, d).xruns);
        let start = read32(WALCLK);
        while read32(WALCLK).wrapping_sub(start) < 24_000 * 150 { core::hint::spin_loop(); }
        pump!();
        let after = [Direction::Output, Direction::Input].map(|d| device.stats(0, d).xruns);
        if after[0] != before[0] + 1 || after[1] != before[1] + 1 {
            return Err("audio_stream_stall_unnoticed");
        }
        for role in OUTPUT { if frames.page_bytes(role).any(|b| b != 0) { return Err("audio_stream_stale_output"); } }
        if call!(1, SYS_AUDIO_STATUS, [STATUS_XRUNS, mic[0], 0]) == 0 { return Err("audio_stream_stall_untold"); }

        // The programs end: no stream, no sample and no descriptor is left.
        for p in 1..=PROGRAMS { service.retire(p as u64, &mut Mixer { queues: &mut *queues, device: &mut device }); }
        // Capture stops at once; playback only after the silence that carries
        // the last sample through the codec.
        if device.running(Direction::Input) { return Err("audio_stream_capture_after_close"); }
        let start = read32(WALCLK);
        while device.running(Direction::Output) && read32(WALCLK).wrapping_sub(start) < 24_000_000 / 2 { pump!(); }
        if device.running(Direction::Output) || device.running(Direction::Input)
            || read16(STREAM) & RUN != 0 || read16(output) & RUN != 0
            || INPUT.into_iter().chain(OUTPUT).chain([BDL, OUTPUT_BDL]).any(|r| frames.page_bytes(r).any(|b| b != 0))
        { return Err("audio_stream_leftovers"); }
        serial::write_fmt(format_args!(
            "WOLFOS_AUDIO_STREAM_OK source={} programs={PROGRAMS} volumes=100,100,50 played={PLAYED} resumed={RESUMED} laps={laps} underruns=0 recorded={} slow_reader_drops={dropped} revoked_one=1 recorded_after_revoke=1 dry=1 stall_restarts=2 purged=1\n",
            if signal { "pattern" } else { "silence" }, listener.frames,
        ));
        Ok(())
    }
}

/// `desktop`, which runs until `halt`, with this device behind its mixer.
#[cfg(any(feature = "wolfaudio-desktop-smoke", protected_desktop))]
pub(super) fn run(
    frames: &Frames,
    output: usize,
    desktop: impl FnOnce(&mut dyn Backend) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let mut device = Duplex::new(frames, output);
    desktop(&mut device)?;
    if let Some(why) = device.fault { return Err(why); }
    if device.running(Direction::Output) || device.running(Direction::Input) { return Err("audio_desktop_left_running"); }
    let restarts = [Direction::Output, Direction::Input].map(|d| device.lanes[d as usize].restarts);
    serial::write_fmt(format_args!("WOLFOS_AUDIO_DESKTOP_OK play_restarts={} record_restarts={}\n", restarts[0], restarts[1]));
    Ok(())
}
