//! Guarded full-duplex finite PCM windows inside the sealed QEMU proof.
//! The two directions have disjoint descriptor tables, payload and guard
//! frames. Neither CPU nor user code touches a running lane's DMA memory.
use super::*;
use wolfos_model::audio_service::{
    Backend, CAPTURE, Controls, Direction, Error, FORMAT_PCM16_STEREO_48K, MAX_BYTES, MIC_ALLOWED,
    PLAYBACK, SYS_AUDIO_CLOSE, SYS_AUDIO_OPEN, SYS_AUDIO_READ, SYS_AUDIO_STATUS, SYS_AUDIO_WRITE,
    Service, UserMemory,
};

const BURST: usize = pcm::WindowProgress::DATA_BYTES;
const ENTRIES: usize = pcm::WindowProgress::ENTRIES;
use pcm::{WindowProgress, WindowStep};

#[derive(Clone, Copy)]
struct Lane {
    open: bool,
    active: Option<WindowProgress>,
    // Output: staged bytes. Input: unread bytes in a completed window.
    bytes: usize,
}
impl Lane {
    const EMPTY: Self = Self {
        open: false,
        active: None,
        bytes: 0,
    };
}

struct Runtime<'a> {
    frames: &'a Frames,
    output: usize,
    lanes: [Lane; 2],
    healthy: bool,
}
impl<'a> Runtime<'a> {
    fn new(frames: &'a Frames, output: usize) -> Self {
        Self {
            frames,
            output,
            lanes: [Lane::EMPTY; 2],
            healthy: true,
        }
    }
    fn index(direction: Direction) -> usize {
        if direction == Direction::Input { 0 } else { 1 }
    }
    fn lane(&self, direction: Direction) -> Lane {
        self.lanes[Self::index(direction)]
    }
    fn stream(&self, direction: Direction) -> usize {
        if direction == Direction::Input {
            STREAM
        } else {
            self.output
        }
    }
    fn roles(direction: Direction) -> [usize; 4] {
        if direction == Direction::Input {
            INPUT_DATA
        } else {
            OUTPUT_DATA
        }
    }
    fn guards(direction: Direction) -> [usize; 2] {
        if direction == Direction::Input {
            INPUT_GUARD
        } else {
            OUTPUT_GUARD
        }
    }
    fn table(direction: Direction) -> usize {
        if direction == Direction::Input {
            BDL
        } else {
            OUTPUT_BDL
        }
    }
    fn clear(&self, direction: Direction) {
        // Separate leases allow a stopped lane to be wiped while its peer
        // runs. Never touch a buffer or BDL of an active lane.
        for role in Self::roles(direction)
            .into_iter()
            .chain(Self::guards(direction))
        {
            self.frames.page(role).fill(0);
        }
        self.frames.page(Self::table(direction)).fill(0);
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
        // Both streams are stopped if possible. Leave all leased memory
        // untouched; the shared proof owns reset, revocation, quarantine.
        let _ = stop_stream(STREAM);
        let _ = stop_stream(self.output);
        self.healthy = false;
        self.lanes = [Lane::EMPTY; 2];
    }
    fn start(&mut self, direction: Direction) -> Result<(), &'static str> {
        let stream = self.stream(direction);
        if !stop_stream(stream) {
            return Err("audio_api_start_not_stopped");
        }
        let roles = Self::roles(direction);
        let guards = Self::guards(direction);
        if direction == Direction::Input {
            for role in roles.into_iter().chain(guards) {
                self.frames.page(role).fill(MARK);
            }
        } else {
            for role in guards {
                self.frames.page(role).fill(0);
            }
        }
        let table_role = Self::table(direction);
        let table = self.frames.dma[table_role];
        let all = [roles[0], roles[1], roles[2], roles[3], guards[0], guards[1]];
        if !pcm::encode_bdl(
            table,
            all.map(|r| self.frames.dma[r]),
            true,
            self.frames.page(table_role),
        ) {
            return Err("audio_api_bdl");
        }
        setup_window(
            stream,
            table,
            if direction == Direction::Input { 1 } else { 2 },
            ENTRIES,
        )?;
        let start = read32(WALCLK);
        fence(Ordering::SeqCst);
        write16(stream, RUN);
        if !wait(|| read16(stream) & RUN != 0) {
            return Err("audio_api_start");
        }
        self.lanes[Self::index(direction)].active = Some(WindowProgress::new(start));
        Ok(())
    }
    fn poll_lane(&mut self, direction: Direction) -> Result<(), &'static str> {
        let i = Self::index(direction);
        let lane = self.lanes[i];
        if !lane.open {
            return Ok(());
        }
        let Some(mut active) = lane.active else {
            let ready = match direction {
                Direction::Output => lane.bytes == BURST,
                Direction::Input => lane.bytes == 0,
            };
            return if ready { self.start(direction) } else { Ok(()) };
        };
        let stream = self.stream(direction);
        let position = read32(stream + 4) as usize;
        let clock = read32(WALCLK);
        if read16(stream) & RUN == 0 || read8(stream + 3) & 0x18 != 0 {
            return Err("audio_api_window_engine_fault");
        }
        let step = active.observe(position, clock);
        if step == WindowStep::Fault {
            return Err("audio_api_window_fault");
        }
        if step == WindowStep::Guard {
            if !stop_stream(stream) {
                return Err("audio_api_window_stop");
            }
            // The stopped position must still be inside the guard, never
            // past a cyclic wrap. No CPU buffer access occurs before this.
            let stopped = read32(stream + 4) as usize;
            if !active.stopped_in_guard(stopped) {
                return Err("audio_api_wrapped_on_stop");
            }
            self.lanes[i].active = None;
            if direction == Direction::Input {
                self.lanes[i].bytes = BURST;
            } else {
                self.clear(direction);
                self.lanes[i].bytes = 0;
            }
        } else {
            self.lanes[i].active = Some(active);
        }
        Ok(())
    }
    /// Poll outside service calls. Both independent engines can advance in
    /// one pass. A missed observation or an invalid cursor poisons the pair.
    fn poll(&mut self) -> Result<(), &'static str> {
        if !self.healthy {
            return Err("audio_api_poisoned");
        }
        for direction in [Direction::Output, Direction::Input] {
            if let Err(e) = self.poll_lane(direction) {
                self.poison();
                return Err(e);
            }
        }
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
    fn open(&mut self, _: usize, direction: Direction) -> Result<(), Error> {
        if !self.healthy {
            return Err(Error::NoDevice);
        }
        let i = Self::index(direction);
        if self.lanes[i].open {
            return Err(Error::Busy);
        }
        if read16(self.stream(direction)) & RUN != 0 {
            self.poison();
            return Err(Error::Io);
        }
        self.clear(direction);
        self.lanes[i] = Lane {
            open: true,
            ..Lane::EMPTY
        };
        Ok(())
    }
    fn close(&mut self, _: usize, direction: Direction) {
        let i = Self::index(direction);
        if !self.healthy || !self.lanes[i].open {
            return;
        }
        if !stop_stream(self.stream(direction)) {
            self.poison();
            return;
        }
        self.clear(direction);
        self.lanes[i] = Lane::EMPTY;
    }
    fn write(&mut self, _: usize, data: &[u8]) -> Result<(), Error> {
        let i = Self::index(Direction::Output);
        let lane = self.lanes[i];
        if !self.healthy || !lane.open {
            return Err(Error::NoDevice);
        }
        if data.is_empty() || data.len() % 4 != 0 || data.len() > MAX_BYTES {
            return Err(Error::Invalid);
        }
        if lane.active.is_some() || data.len() > BURST - lane.bytes {
            return Err(Error::Again);
        }
        self.write_pages(Direction::Output, lane.bytes, data);
        self.lanes[i].bytes += data.len();
        Ok(())
    }
    fn peek(&mut self, _: usize, data: &mut [u8]) -> Result<usize, Error> {
        let lane = self.lane(Direction::Input);
        if !self.healthy || !lane.open {
            return Err(Error::NoDevice);
        }
        if lane.active.is_some() || lane.bytes == 0 {
            return Err(Error::Again);
        }
        let n = data.len().min(lane.bytes);
        if n == 0 || n % 4 != 0 || n > MAX_BYTES {
            return Err(Error::Invalid);
        }
        self.read_pages(BURST - lane.bytes, &mut data[..n]);
        Ok(n)
    }
    fn consume(&mut self, _: usize, bytes: usize) {
        let i = Self::index(Direction::Input);
        let lane = self.lanes[i];
        if !self.healthy || !lane.open || lane.active.is_some() {
            return;
        }
        if bytes > lane.bytes || bytes % 4 != 0 {
            self.poison();
            return;
        }
        self.lanes[i].bytes -= bytes;
        if self.lanes[i].bytes == 0 {
            self.clear(Direction::Input);
        }
    }
}

pub(super) struct Memory {
    pub(super) data: [u8; MAX_BYTES],
    writable: bool,
}
impl Memory {
    pub(super) fn new() -> Self {
        Self {
            data: [0; MAX_BYTES],
            writable: true,
        }
    }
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
pub(super) fn err(error: Error) -> u64 {
    (-(error as i64)) as u64
}

fn finish_windows(backend: &mut Runtime<'_>) -> Result<(), &'static str> {
    for _ in 0..20_000_000 {
        backend.poll()?;
        if backend.lanes.iter().all(|lane| lane.active.is_none()) {
            return Ok(());
        }
        core::hint::spin_loop();
    }
    backend.poison();
    Err("audio_api_poll_timeout")
}

// Distinct nonmusical data for each page. The host independently checks
// that the four pages arrive in order without replay or a missing page.
fn output_pair(page: usize, frame: usize) -> (i16, i16) {
    let (l, r) = pcm::sample(frame);
    (l + page as i16 * 8192, r - page as i16 * 4096)
}

/// Exercise the same service as the desktop, with actual translated DMA,
/// not a mocked Backend. The copy fixture is kernel-owned, not CPL3.
pub(super) fn prove(frames: &Frames, output: usize, signal: bool) -> Result<(), &'static str> {
    let mut backend = Runtime::new(frames, output);
    let mut service = Service::<2>::new();
    let mut memory = Memory::new();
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
    service
        .microphone(1, true, &mut backend)
        .map_err(|_| "audio_api_grant")?;
    let input = call!(1, SYS_AUDIO_OPEN, [1, FORMAT_PCM16_STEREO_48K, 0]);
    if out == 0
        || out > i64::MAX as u64
        || input == 0
        || input > i64::MAX as u64
        || call!(2, SYS_AUDIO_OPEN, [0, FORMAT_PCM16_STEREO_48K, 0]) != err(Error::Busy)
        || call!(2, SYS_AUDIO_WRITE, [out, 4096, 4]) != err(Error::BadHandle)
        || call!(2, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Denied)
        || call!(1, SYS_AUDIO_STATUS, [0, 0, 0]) != (status | MIC_ALLOWED)
        || call!(1, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Again)
    {
        return Err("audio_api_duplex_open");
    }

    for block in 0..BURST / MAX_BYTES {
        let page = block * MAX_BYTES / pcm::PAGE_BYTES;
        for (i, pair) in memory.data.chunks_exact_mut(4).enumerate() {
            let (l, r) = output_pair(page, i);
            pair[..2].copy_from_slice(&l.to_le_bytes());
            pair[2..].copy_from_slice(&r.to_le_bytes());
        }
        if call!(1, SYS_AUDIO_WRITE, [out, 4096, MAX_BYTES as u64]) != MAX_BYTES as u64 {
            return Err("audio_api_write");
        }
    }
    if call!(1, SYS_AUDIO_WRITE, [out, 4096, 4]) != err(Error::Again)
        || call!(1, SYS_AUDIO_WRITE, [out, 0, 4]) != err(Error::Fault)
    {
        return Err("audio_api_backpressure");
    }
    for (page, role) in OUTPUT_DATA.into_iter().enumerate() {
        for (i, pair) in frames.page(role).chunks_exact(4).enumerate() {
            let (l, r) = output_pair(page, i);
            if pair[..2] != (l / 2).to_le_bytes() || pair[2..] != (r / 2).to_le_bytes() {
                return Err("audio_api_gain");
            }
        }
    }
    backend.poll()?;
    if backend.lanes.iter().any(|lane| lane.active.is_none())
        || read16(STREAM) & RUN == 0
        || read16(output) & RUN == 0
        || call!(1, SYS_AUDIO_WRITE, [out, 4096, 4]) != err(Error::Again)
        || call!(1, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Again)
    {
        return Err("audio_api_duplex_running");
    }
    finish_windows(&mut backend)?;
    if backend.lane(Direction::Output).bytes != 0 || backend.lane(Direction::Input).bytes != BURST {
        return Err("audio_api_guarded_completion");
    }
    // All four payload pages must be complete, exact, same phase. The
    // capture guard pages aren't exposed to the user.
    let capture =
        pcm::classify_capture(frames.page(INPUT_DATA[0])).ok_or("audio_api_capture_data")?;
    if matches!(capture, pcm::Capture::Signal(_)) != signal
        || INPUT_DATA
            .into_iter()
            .any(|role| pcm::classify_capture(frames.page(role)) != Some(capture))
    {
        return Err("audio_api_source");
    }

    memory.writable = false;
    if call!(1, SYS_AUDIO_READ, [input, 4096, MAX_BYTES as u64]) != err(Error::Fault)
        || backend.lane(Direction::Input).bytes != BURST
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

    // Start a second, muted output window and a new capture. Revoke
    // capture after observable input progress, while playback remains live.
    controls.set_muted(true);
    for _ in 0..BURST / MAX_BYTES {
        if call!(1, SYS_AUDIO_WRITE, [out, 4096, MAX_BYTES as u64]) != MAX_BYTES as u64 {
            return Err("audio_api_muted_write");
        }
    }
    if OUTPUT_DATA
        .into_iter()
        .any(|role| frames.page(role).iter().any(|&b| b != 0))
    {
        return Err("audio_api_mute_data");
    }
    backend.poll()?;
    let mut progressed = false;
    for _ in 0..20_000_000 {
        backend.poll()?;
        if backend.lanes.iter().any(|lane| lane.active.is_none()) {
            break;
        }
        if read32(STREAM + 4) > 0 && read32(output + 4) > 0 {
            progressed = true;
            break;
        }
        core::hint::spin_loop();
    }
    if !progressed {
        return Err("audio_api_revoke_no_progress");
    }
    service
        .microphone(1, false, &mut backend)
        .map_err(|_| "audio_api_revoke")?;
    if !backend.healthy
        || backend.lane(Direction::Input).open
        || read16(STREAM) & RUN != 0
        || read16(output) & RUN == 0
        || backend.lane(Direction::Output).active.is_none()
        || INPUT_DATA
            .into_iter()
            .chain(INPUT_GUARD)
            .chain([BDL])
            .any(|role| frames.page(role).iter().any(|&b| b != 0))
        || call!(1, SYS_AUDIO_READ, [input, 4096, 4]) != err(Error::Denied)
    {
        return Err("audio_api_revoke_purge");
    }
    finish_windows(&mut backend)?;
    if call!(1, SYS_AUDIO_CLOSE, [out, 0, 0]) != 0 {
        return Err("audio_api_output_close");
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
        "WOLFOS_AUDIO_API_OK source={} playback_frames=4096 capture_frames=4096 gain=50 duplex=1 guard_stop=1 backpressure=1 copy_fault=1 revoked_running=1 peer_running=1 purged=1 fresh_handle=1 muted_window=1\n",
        if signal { "pattern" } else { "silence" },
    ));
    Ok(())
}
