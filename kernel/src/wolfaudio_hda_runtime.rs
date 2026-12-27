//! Service adapter for the sealed, emulator-only HDA DMA proof.
//! One direction and one two-page burst at a time: the BDL is shared.
//! No application pointers, arbitrary IOVAs, or production admission.
use super::*;
use wolfos_model::audio_service::{
    Backend, CAPTURE, Controls, Direction, Error, FORMAT_PCM16_STEREO_48K, MAX_BYTES, MIC_ALLOWED,
    PLAYBACK, SYS_AUDIO_CLOSE, SYS_AUDIO_OPEN, SYS_AUDIO_READ, SYS_AUDIO_STATUS, SYS_AUDIO_WRITE,
    Service, UserMemory,
};

const BURST: usize = pcm::STREAM_BYTES as usize;
const LIMIT: u32 = 4_800_000; // 200 ms on the HDA 24 MHz wall clock

#[derive(Clone, Copy)]
struct Active {
    start: u32,
    previous: u32,
    changes: u32,
}

struct Runtime<'a> {
    frames: &'a Frames,
    output: usize,
    direction: Option<Direction>,
    active: Option<Active>,
    // Output: staged bytes. Input: unread bytes in a completed burst.
    bytes: usize,
    healthy: bool,
}
impl<'a> Runtime<'a> {
    fn new(frames: &'a Frames, output: usize) -> Self {
        Self {
            frames,
            output,
            direction: None,
            active: None,
            bytes: 0,
            healthy: true,
        }
    }
    fn stream(&self, direction: Direction) -> usize {
        if direction == Direction::Input {
            STREAM
        } else {
            self.output
        }
    }
    fn roles(direction: Direction) -> [usize; 2] {
        if direction == Direction::Input {
            [READ_TARGET, SCRATCH]
        } else {
            [OUTPUT_A, OUTPUT_B]
        }
    }
    fn clear(&self, direction: Direction) {
        // Only after RUN has been proven clear; no simultaneous stream.
        for role in Self::roles(direction) {
            self.frames.page(role).fill(0);
        }
        self.frames.page(BDL).fill(0);
    }
    fn write_pages(&self, direction: Direction, offset: usize, data: &[u8]) {
        let mut at = offset;
        let mut rest = data;
        let roles = Self::roles(direction);
        while !rest.is_empty() {
            let within = at % pcm::PAGE_BYTES;
            let n = rest.len().min(pcm::PAGE_BYTES - within);
            self.frames.page(roles[at / pcm::PAGE_BYTES])[within..within + n]
                .copy_from_slice(&rest[..n]);
            at += n;
            rest = &rest[n..];
        }
    }
    fn read_pages(&self, offset: usize, data: &mut [u8]) {
        let mut at = offset;
        let mut rest = data;
        let roles = Self::roles(Direction::Input);
        while !rest.is_empty() {
            let within = at % pcm::PAGE_BYTES;
            let n = rest.len().min(pcm::PAGE_BYTES - within);
            rest[..n].copy_from_slice(
                &self.frames.page(roles[at / pcm::PAGE_BYTES])[within..within + n],
            );
            at += n;
            rest = &mut rest[n..];
        }
    }
    fn poison(&mut self) {
        // Leave all leased memory untouched. The shared proof owns reset,
        // domain revocation, and quarantine on a teardown failure.
        self.healthy = false;
        self.bytes = 0;
        self.active = None;
        self.direction = None;
    }
    fn start(&mut self, direction: Direction) -> Result<(), &'static str> {
        let stream = self.stream(direction);
        if !stop_stream(STREAM) || !stop_stream(self.output) {
            return Err("audio_api_start_not_stopped");
        }
        let roles = Self::roles(direction);
        if direction == Direction::Input {
            for role in roles {
                self.frames.page(role).fill(MARK);
            }
        }
        let table = self.frames.dma[BDL];
        if !pcm::encode_bdl(
            table,
            roles.map(|r| self.frames.dma[r]),
            true,
            self.frames.page(BDL),
        ) {
            return Err("audio_api_bdl");
        }
        setup(
            stream,
            table,
            if direction == Direction::Input { 1 } else { 2 },
        )?;
        let start = read32(WALCLK);
        fence(Ordering::SeqCst);
        write16(stream, RUN);
        if !wait(|| read16(stream) & RUN != 0) {
            return Err("audio_api_start");
        }
        self.active = Some(Active {
            start,
            previous: 0,
            changes: 0,
        });
        Ok(())
    }
    /// Poll outside the service calls; never wait for the next DMA period
    /// in a user transfer. Register transitions use the bounded HDA waits.
    fn poll(&mut self) -> Result<(), &'static str> {
        if !self.healthy {
            return Err("audio_api_poisoned");
        }
        let Some(direction) = self.direction else {
            return Ok(());
        };
        let Some(mut active) = self.active else {
            let ready = match direction {
                Direction::Output => self.bytes == BURST,
                Direction::Input => self.bytes == 0,
            };
            if ready {
                if let Err(e) = self.start(direction) {
                    self.poison();
                    return Err(e);
                }
            }
            return Ok(());
        };
        let stream = self.stream(direction);
        let position = read32(stream + 4);
        if read16(stream) & RUN == 0
            || read8(stream + 3) & 0x18 != 0
            || position >= pcm::STREAM_BYTES
            || read32(WALCLK).wrapping_sub(active.start) >= LIMIT
        {
            let _ = stop_stream(stream);
            self.poison();
            return Err("audio_api_period_fault");
        }
        if position != active.previous {
            active.changes = active.changes.saturating_add(1);
            if position < active.previous && active.changes >= 2 {
                if !stop_stream(stream) {
                    self.poison();
                    return Err("audio_api_period_stop");
                }
                self.active = None;
                if direction == Direction::Input {
                    self.bytes = BURST;
                } else {
                    self.clear(direction);
                    self.bytes = 0;
                }
                return Ok(());
            }
            active.previous = position;
        }
        self.active = Some(active);
        Ok(())
    }
}
impl Backend for Runtime<'_> {
    fn generation(&self) -> u64 {
        if self.healthy { 1 } else { 2 }
    }
    fn available(&self, _: Direction) -> bool {
        self.healthy
    }
    fn open(&mut self, direction: Direction) -> Result<(), Error> {
        if !self.healthy {
            return Err(Error::NoDevice);
        }
        if self.direction.is_some() {
            return Err(Error::Busy);
        }
        // Prior close/period completion proved stop. Initial proof calls
        // Runtime only after both earlier input and output have stopped.
        self.clear(direction);
        self.direction = Some(direction);
        self.bytes = 0;
        Ok(())
    }
    fn close(&mut self, direction: Direction) {
        if !self.healthy || self.direction != Some(direction) {
            return;
        }
        if self.active.is_some() && !stop_stream(self.stream(direction)) {
            self.poison();
            return;
        }
        self.active = None;
        self.clear(direction);
        self.bytes = 0;
        self.direction = None;
    }
    fn write(&mut self, data: &[u8]) -> Result<(), Error> {
        if !self.healthy || self.direction != Some(Direction::Output) {
            return Err(Error::NoDevice);
        }
        if data.is_empty() || data.len() % 4 != 0 || data.len() > MAX_BYTES {
            return Err(Error::Invalid);
        }
        if self.active.is_some() || data.len() > BURST - self.bytes {
            return Err(Error::Again);
        }
        self.write_pages(Direction::Output, self.bytes, data);
        self.bytes += data.len();
        Ok(())
    }
    fn peek(&mut self, data: &mut [u8]) -> Result<usize, Error> {
        if !self.healthy || self.direction != Some(Direction::Input) {
            return Err(Error::NoDevice);
        }
        if self.active.is_some() || self.bytes == 0 {
            return Err(Error::Again);
        }
        let n = data.len().min(self.bytes);
        if n == 0 || n % 4 != 0 || n > MAX_BYTES {
            return Err(Error::Invalid);
        }
        self.read_pages(BURST - self.bytes, &mut data[..n]);
        Ok(n)
    }
    fn consume(&mut self, bytes: usize) {
        if !self.healthy || self.direction != Some(Direction::Input) || self.active.is_some() {
            return;
        }
        if bytes > self.bytes || bytes % 4 != 0 {
            self.poison();
            return;
        }
        self.bytes -= bytes;
        if self.bytes == 0 {
            self.clear(Direction::Input);
        }
    }
}

struct Memory {
    data: [u8; MAX_BYTES],
    writable: bool,
}
impl UserMemory for Memory {
    fn read(&mut self, address: u64, dst: &mut [u8]) -> bool {
        if address != 4096 || dst.len() > self.data.len() {
            return false;
        }
        dst.copy_from_slice(&self.data[..dst.len()]);
        true
    }
    fn write(&mut self, address: u64, src: &[u8]) -> bool {
        if address != 4096 || !self.writable || src.len() > self.data.len() {
            return false;
        }
        self.data[..src.len()].copy_from_slice(src);
        true
    }
}
fn err(error: Error) -> u64 {
    (-(error as i64)) as u64
}
fn finish_period(backend: &mut Runtime<'_>) -> Result<(), &'static str> {
    for _ in 0..20_000_000 {
        backend.poll()?;
        if backend.active.is_none() {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    backend.poison();
    Err("audio_api_poll_timeout")
}

/// Exercise the real service boundary against the hardware adapter, not a
/// mock. The copy fixture is kernel-owned, not a CPL3 process; the desktop
/// separately tests the real CPL3 ABI against the unadmitted backend.
pub(super) fn prove(frames: &Frames, output: usize, signal: bool) -> Result<(), &'static str> {
    let mut backend = Runtime::new(frames, output);
    let mut service = Service::<2>::new();
    let mut memory = Memory {
        data: [0; MAX_BYTES],
        writable: true,
    };
    let mut controls = Controls::new();
    controls.set_volume(50);
    const IMAGE: &[u8] = b"sealed-audio-api-fixture";
    service
        .enroll(1, IMAGE, Some(IMAGE))
        .map_err(|_| "audio_api_enroll")?;
    service
        .enroll(2, b"other", None)
        .map_err(|_| "audio_api_enroll_other")?;
    macro_rules! call {
        ($pid:expr, $number:expr, $args:expr) => {
            service.call($pid, $number, $args, controls, &mut backend, &mut memory)
        };
    }
    let status = call!(1, SYS_AUDIO_STATUS, [0, 0, 0]);
    if status != 50 | PLAYBACK | CAPTURE
        || call!(1, SYS_AUDIO_OPEN, [1, FORMAT_PCM16_STEREO_48K, 0]) != err(Error::Denied)
    {
        return Err("audio_api_initial_status");
    }
    let out = call!(1, SYS_AUDIO_OPEN, [0, FORMAT_PCM16_STEREO_48K, 0]);
    if out == 0 || out > i64::MAX as u64 {
        return Err("audio_api_output_open");
    }
    service
        .microphone(1, true, &mut backend)
        .map_err(|_| "audio_api_grant")?;
    if call!(1, SYS_AUDIO_OPEN, [1, FORMAT_PCM16_STEREO_48K, 0]) != err(Error::Busy)
        || call!(2, SYS_AUDIO_WRITE, [out, 4096, 4]) != err(Error::BadHandle)
    {
        return Err("audio_api_exclusive");
    }
    for (i, pair) in memory.data.chunks_exact_mut(4).enumerate() {
        let (l, r) = pcm::sample(i);
        pair[..2].copy_from_slice(&l.to_le_bytes());
        pair[2..].copy_from_slice(&r.to_le_bytes());
    }
    for _ in 0..BURST / MAX_BYTES {
        if call!(1, SYS_AUDIO_WRITE, [out, 4096, MAX_BYTES as u64]) != MAX_BYTES as u64 {
            return Err("audio_api_write");
        }
    }
    if call!(1, SYS_AUDIO_WRITE, [out, 4096, 4]) != err(Error::Again)
        || call!(1, SYS_AUDIO_WRITE, [out, 0, 4]) != err(Error::Fault)
    {
        return Err("audio_api_backpressure");
    }
    // The 50% volume is applied by Service, not by the fixture or HDA.
    for role in [OUTPUT_A, OUTPUT_B] {
        for (i, pair) in frames.page(role).chunks_exact(4).enumerate() {
            let (l, r) = pcm::sample(i);
            if pair[..2] != (l / 2).to_le_bytes() || pair[2..] != (r / 2).to_le_bytes() {
                return Err("audio_api_gain");
            }
        }
    }
    backend.poll()?;
    if backend.active.is_none() || call!(1, SYS_AUDIO_WRITE, [out, 4096, 4]) != err(Error::Again) {
        return Err("audio_api_output_running");
    }
    finish_period(&mut backend)?;
    if backend.bytes != 0 || call!(1, SYS_AUDIO_CLOSE, [out, 0, 0]) != 0 {
        return Err("audio_api_output_close");
    }

    let input = call!(1, SYS_AUDIO_OPEN, [1, FORMAT_PCM16_STEREO_48K, 0]);
    if input == 0
        || input > i64::MAX as u64
        || call!(1, SYS_AUDIO_STATUS, [0, 0, 0]) != (status | MIC_ALLOWED)
        || call!(2, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Denied)
        || call!(1, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Again)
    {
        return Err("audio_api_input_open");
    }
    backend.poll()?;
    if backend.active.is_none() {
        return Err("audio_api_input_start");
    }
    finish_period(&mut backend)?;
    let capture = capture(frames, READ_TARGET)?;
    if matches!(capture, pcm::Capture::Signal(_)) != signal {
        return Err("audio_api_source");
    }
    memory.writable = false;
    if call!(1, SYS_AUDIO_READ, [input, 4096, MAX_BYTES as u64]) != err(Error::Fault)
        || backend.bytes != BURST
    {
        return Err("audio_api_copy_fault");
    }
    memory.writable = true;
    for block in 0..BURST / MAX_BYTES {
        if call!(1, SYS_AUDIO_READ, [input, 4096, MAX_BYTES as u64]) != MAX_BYTES as u64 {
            return Err("audio_api_read");
        }
        for (i, pair) in memory.data.chunks_exact(4).enumerate() {
            let (l, r) = match capture {
                pcm::Capture::Silence => (0, 0),
                pcm::Capture::Signal(phase) => pcm::sample(phase + i + block * MAX_BYTES / 4),
            };
            if pair[..2] != l.to_le_bytes() || pair[2..] != r.to_le_bytes() {
                return Err("audio_api_copy_data");
            }
        }
    }
    if call!(1, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Again) {
        return Err("audio_api_input_drained");
    }
    // Revocation while DMA is active must stop the engine before zeroing.
    backend.poll()?;
    if backend.active.is_none() {
        return Err("audio_api_revoke_not_running");
    }
    // Require observable DMA progress, not merely a RUN bit set before
    // the device has transferred any bytes. Do not inspect active pages.
    let mut progressed = false;
    for _ in 0..20_000_000 {
        backend.poll()?;
        if backend.active.is_none() {
            break;
        }
        if read32(STREAM + 4) > 0 {
            progressed = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !progressed || read16(STREAM) & RUN == 0 {
        return Err("audio_api_revoke_no_progress");
    }
    service
        .microphone(1, false, &mut backend)
        .map_err(|_| "audio_api_revoke")?;
    if !backend.healthy
        || backend.active.is_some()
        || backend.direction.is_some()
        || read16(STREAM) & RUN != 0
        || [READ_TARGET, SCRATCH, BDL]
            .into_iter()
            .any(|role| frames.page(role).iter().any(|&b| b != 0))
        || call!(1, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Denied)
    {
        return Err("audio_api_revoke_purge");
    }
    service
        .microphone(1, true, &mut backend)
        .map_err(|_| "audio_api_regrant")?;
    let fresh = call!(1, SYS_AUDIO_OPEN, [1, FORMAT_PCM16_STEREO_48K, 0]);
    if fresh == input
        || fresh == 0
        || fresh > i64::MAX as u64
        || call!(1, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::BadHandle)
        || call!(1, SYS_AUDIO_READ, [fresh, 4096, 4]) != err(Error::Again)
        || call!(1, SYS_AUDIO_CLOSE, [fresh, 0, 0]) != 0
        || !backend.healthy
    {
        return Err("audio_api_regrant_fresh");
    }
    service.retire(1, &mut backend);
    service.retire(2, &mut backend);
    if frames.page(REVOKED).iter().any(|&b| b != MARK) {
        return Err("audio_api_revoked_frame_changed");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_AUDIO_API_OK source={} playback_frames=2048 capture_frames=2048 gain=50 exclusive=1 backpressure=1 copy_fault=1 revoked_running=1 purged=1 fresh_handle=1\n",
        if signal { "pattern" } else { "silence" },
    ));
    Ok(())
}
