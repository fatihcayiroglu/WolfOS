//! WolfAudio's bounded, PID-scoped PCM service. The desktop owns the
//! service and its backend; neither userspace addresses nor permission
//! decisions enter a DMA descriptor.
use crate::app_permissions::{AppPermissions, Permission, PermissionError};

pub const SYS_AUDIO_STATUS: u64 = 63;
pub const SYS_AUDIO_OPEN: u64 = 64;
pub const SYS_AUDIO_WRITE: u64 = 65;
pub const SYS_AUDIO_READ: u64 = 66;
pub const SYS_AUDIO_CLOSE: u64 = 67;
pub const FORMAT_PCM16_STEREO_48K: u64 = 1;
pub const MAX_BYTES: usize = 1024;
/// Streams of all programs and both directions together, and after them the
/// desktop's own voice (ADR-0460), which no program can take the place of.
pub const STREAMS: usize = PROGRAM_STREAMS + 1;
const PROGRAM_STREAMS: usize = 12;
const VOICE: usize = PROGRAM_STREAMS;
/// Bytes of its sound it is asked for at once, 5 ms, and how much of it waits
/// for the device at most: little, so that it stops when it is told to.
pub const VOICE_BLOCK: usize = 960;
const VOICE_AHEAD: usize = 8 * VOICE_BLOCK;
/// Streams one program may hold in each direction.
pub const STREAMS_PER_APP: usize = 2;
/// What `SYS_AUDIO_STATUS` reports, in its first argument: the device and
/// master volume; the caller's own volume; or, for the handle in the second
/// argument, the bytes queued or the times it ran dry or dropped input.
pub const STATUS_DEVICE: u64 = 0;
pub const STATUS_APP: u64 = 1;
pub const STATUS_QUEUED: u64 = 2;
pub const STATUS_XRUNS: u64 = 3;
pub const MUTED: u64 = 1 << 8;
pub const PLAYBACK: u64 = 1 << 9;
pub const CAPTURE: u64 = 1 << 10;
pub const MIC_ALLOWED: u64 = 1 << 11;

pub const fn is_audio_call(number: u64) -> bool {
    number >= SYS_AUDIO_STATUS && number <= SYS_AUDIO_CLOSE
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Io = 5,
    BadHandle = 9,
    Again = 11,
    Denied = 13,
    Fault = 14,
    Busy = 16,
    NoDevice = 19,
    Invalid = 22,
    NotImplemented = 38,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Controls {
    volume: u8,
    muted: bool,
}

impl Default for Controls {
    fn default() -> Self { Self::new() }
}

impl Controls {
    pub const fn new() -> Self { Self { volume: 100, muted: false } }
    pub const fn volume(self) -> u8 { self.volume }
    pub const fn muted(self) -> bool { self.muted }
    pub const fn at(self, volume: u8) -> Self { Self { volume: if volume > 100 { 100 } else { volume }, ..self } }
    pub fn set_volume(&mut self, volume: u8) { self.volume = volume.min(100); }
    pub fn set_muted(&mut self, muted: bool) { self.muted = muted; }
    pub fn apply(self, pcm: &mut [u8]) {
        for sample in pcm.chunks_exact_mut(2) {
            let raw = i16::from_le_bytes([sample[0], sample[1]]);
            let gain = if self.muted { 0 } else { i32::from(self.volume) };
            sample.copy_from_slice(&((i32::from(raw) * gain / 100) as i16).to_le_bytes());
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction { Output, Input }

impl Direction {
    fn from_raw(raw: u64) -> Result<Self, Error> {
        match raw { 0 => Ok(Self::Output), 1 => Ok(Self::Input), _ => Err(Error::Invalid) }
    }
}

/// What a stream has queued and lost since it was opened.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StreamStats {
    /// Output: bytes not yet handed to the device. Input: bytes to read.
    pub queued: usize,
    /// Output: times the stream ran dry after it had started.
    /// Input: times unread capture was dropped to keep up.
    pub xruns: u32,
}

/// Only an admitted, kernel-owned backend implements this boundary.
/// Generation must change before a detached/replaced device is exposed.
/// A stream is the service's slot number, below [`STREAMS`]; a device
/// without a mixer serves one per direction and answers `Busy` to others.
/// open/close must discard the old stream's data, especially capture.
/// write is all-or-none; peek must not consume until consume is called.
/// All operations are bounded and nonblocking. No user address crosses it.
pub trait Backend {
    fn generation(&self) -> u64;
    fn available(&self, direction: Direction) -> bool;
    /// Follow the hardware. A device that has failed changes generation.
    fn poll(&mut self) {}
    fn open(&mut self, stream: usize, direction: Direction) -> Result<(), Error>;
    fn close(&mut self, stream: usize, direction: Direction);
    fn write(&mut self, stream: usize, pcm: &[u8]) -> Result<(), Error>;
    fn peek(&mut self, stream: usize, pcm: &mut [u8]) -> Result<usize, Error>;
    fn consume(&mut self, stream: usize, bytes: usize);
    /// Output bytes the device should be given now to go on playing.
    fn demand(&self) -> usize { usize::MAX }
    /// With no more output than this queued, about 32 ms, the device must
    /// be fed now or it will run dry.
    fn low(&self) -> usize { 6144 }
    fn stats(&self, _stream: usize, _direction: Direction) -> StreamStats { StreamStats::default() }
}

/// Normal boot has no admitted production DMA audio device yet.
pub struct NoDevice;
impl Backend for NoDevice {
    fn generation(&self) -> u64 { 0 }
    fn available(&self, _: Direction) -> bool { false }
    fn open(&mut self, _: usize, _: Direction) -> Result<(), Error> { Err(Error::NoDevice) }
    fn close(&mut self, _: usize, _: Direction) {}
    fn write(&mut self, _: usize, _: &[u8]) -> Result<(), Error> { Err(Error::NoDevice) }
    fn peek(&mut self, _: usize, _: &mut [u8]) -> Result<usize, Error> { Err(Error::NoDevice) }
    fn consume(&mut self, _: usize, _: usize) {}
}

pub trait UserMemory {
    fn read(&mut self, address: u64, dst: &mut [u8]) -> bool;
    fn write(&mut self, address: u64, src: &[u8]) -> bool;
}

#[derive(Clone, Copy)]
struct Stream { pid: u64, handle: u64, direction: Direction }

/// Handles, consent and volume. Whether streams share a device is the
/// backend's policy (`audio_mixer`), never an exchange of samples here.
pub struct Service<const SLOTS: usize> {
    permissions: AppPermissions<SLOTS>,
    /// A live process's own volume; none is full volume.
    volumes: [Option<(u64, Controls)>; SLOTS],
    streams: [Option<Stream>; PROGRAM_STREAMS],
    generation: u64,
    next: u64,
    /// The desktop's voice has its stream open.
    voice: bool,
}

impl<const SLOTS: usize> Service<SLOTS> {
    pub const fn new() -> Self {
        Self { permissions: AppPermissions::new(), volumes: [None; SLOTS],
            streams: [None; PROGRAM_STREAMS], generation: 0, next: 1, voice: false }
    }

    /// The process was admitted, not merely named by an untrusted caller.
    /// An optional static image is independently selected by trusted code.
    pub fn enroll(&mut self, pid: u64, admitted: &[u8], approved: Option<&'static [u8]>) -> Result<(), PermissionError> {
        self.permissions.enroll(pid)?;
        if let Some(approved) = approved {
            if let Err(error) = self.permissions.bind_verified_image(pid, admitted, approved) {
                let _ = self.permissions.retire(pid);
                return Err(error);
            }
        }
        Ok(())
    }

    /// The process runs an installed package that may be allowed the
    /// microphone (ADR-0536).
    pub fn vouch(&mut self, pid: u64) -> Result<(), PermissionError> {
        self.permissions.vouch(pid, Permission::Microphone)
    }

    /// Whether the program may record, or None if the person is to say.
    pub fn decided(&self, pid: u64) -> Option<bool> {
        if self.permissions.allows(pid, Permission::Microphone) { return Some(true) }
        (!self.permissions.grantable(pid, Permission::Microphone)).then_some(false)
    }

    /// Called exclusively by the trusted desktop consent action. Denial
    /// closes and purges a live input stream before returning.
    pub fn microphone(&mut self, pid: u64, allow: bool, backend: &mut (impl Backend + ?Sized)) -> Result<(), PermissionError> {
        self.sync(backend);
        if allow {
            self.permissions.grant(pid, Permission::Microphone)
        } else {
            self.permissions.revoke(pid, Permission::Microphone)?;
            self.end(backend, |s| s.pid == pid && s.direction == Direction::Input);
            Ok(())
        }
    }

    /// Trusted desktop action: one enrolled process's own volume. It scales
    /// what the process writes from now on, under the master volume.
    pub fn set_volume(&mut self, pid: u64, controls: Controls) -> Result<(), PermissionError> {
        if !self.permissions.enrolled(pid) { return Err(PermissionError::NotRegistered); }
        // As many slots as enrolled processes, and retire empties them.
        let slot = self.volumes.iter().position(|v| v.is_some_and(|(p, _)| p == pid))
            .or_else(|| self.volumes.iter().position(Option::is_none)).ok_or(PermissionError::Full)?;
        self.volumes[slot] = Some((pid, controls));
        Ok(())
    }

    pub fn volume(&self, pid: u64) -> Controls {
        self.volumes.iter().flatten().find(|(p, _)| *p == pid).map_or(Controls::new(), |v| v.1)
    }

    /// Every open stream's owner, direction and counters.
    pub fn each_stream(&self, backend: &(impl Backend + ?Sized), mut each: impl FnMut(u64, Direction, StreamStats)) {
        if self.generation != backend.generation() { return; }
        for (i, s) in self.streams.iter().enumerate() {
            if let Some(s) = s { each(s.pid, s.direction, backend.stats(i, s.direction)); }
        }
    }

    fn end(&mut self, backend: &mut (impl Backend + ?Sized), ends: impl Fn(&Stream) -> bool) {
        for (i, stream) in self.streams.iter_mut().enumerate() {
            if let Some(s) = stream.take_if(|s| ends(s)) { backend.close(i, s.direction); }
        }
    }

    pub fn retire(&mut self, pid: u64, backend: &mut (impl Backend + ?Sized)) {
        self.sync(backend);
        self.end(backend, |s| s.pid == pid);
        for v in &mut self.volumes { v.take_if(|(p, _)| *p == pid); }
        let _ = self.permissions.retire(pid);
    }

    /// End every stream, as before the machine stops. Handles are dead
    /// afterwards; consent and volumes stay.
    pub fn end_all(&mut self, backend: &mut (impl Backend + ?Sized)) {
        self.sync(backend);
        self.end(backend, |_| true);
        if core::mem::take(&mut self.voice) { backend.close(VOICE, Direction::Output); }
    }

    /// Go on with the desktop's own voice. `source` puts its next block of
    /// PCM into the buffer or has no more; `cut` drops what is not heard yet.
    /// Blocks taken, or none without a device: then nothing is asked for.
    pub fn speak(&mut self, volumes: [Controls; 2], cut: bool, backend: &mut (impl Backend + ?Sized), source: &mut dyn FnMut(&mut [u8; VOICE_BLOCK]) -> bool) -> Option<usize> {
        self.sync(backend);
        if cut && core::mem::take(&mut self.voice) { backend.close(VOICE, Direction::Output); }
        if self.generation == 0 || !backend.available(Direction::Output) { return None; }
        let mut blocks = 0;
        loop {
            let queued = if self.voice { backend.stats(VOICE, Direction::Output).queued } else { 0 };
            if queued + VOICE_BLOCK > VOICE_AHEAD { return Some(blocks); }
            let mut pcm = [0; VOICE_BLOCK];
            if !source(&mut pcm) {
                if queued == 0 && core::mem::take(&mut self.voice) { backend.close(VOICE, Direction::Output); }
                return Some(blocks);
            }
            volumes.iter().for_each(|volume| volume.apply(&mut pcm));
            if !self.voice {
                if backend.open(VOICE, Direction::Output).is_err() { return Some(blocks); }
                self.voice = true;
            }
            if backend.write(VOICE, &pcm).is_err() { return Some(blocks); }
            blocks += 1;
        }
    }

    fn sync(&mut self, backend: &(impl Backend + ?Sized)) {
        if self.generation != backend.generation() {
            // The backend has already torn down the old device; never
            // issue an old close against a new device.
            self.streams = [None; PROGRAM_STREAMS];
            self.voice = false;
            self.generation = backend.generation();
        }
    }

    fn stream(&self, pid: u64, handle: u64, direction: Option<Direction>) -> Result<(usize, Stream), Error> {
        self.streams.iter().enumerate().find_map(|(i, s)| s.filter(|s| s.pid == pid && s.handle == handle
            && direction.is_none_or(|d| d == s.direction)).map(|s| (i, s))).ok_or(Error::BadHandle)
    }

    fn status(&self, pid: u64, controls: Controls, backend: &(impl Backend + ?Sized)) -> u64 {
        u64::from(controls.volume())
            | if controls.muted() { MUTED } else { 0 }
            | if backend.available(Direction::Output) { PLAYBACK } else { 0 }
            | if backend.available(Direction::Input) { CAPTURE } else { 0 }
            | if self.permissions.allows(pid, Permission::Microphone) { MIC_ALLOWED } else { 0 }
    }

    pub fn call(&mut self, pid: u64, number: u64, args: [u64; 3], controls: Controls,
        backend: &mut (impl Backend + ?Sized), memory: &mut (impl UserMemory + ?Sized)) -> u64
    {
        self.sync(backend);
        self.execute(pid, number, args, controls, backend, memory)
            .unwrap_or_else(|error| (-(error as i64)) as u64)
    }

    fn execute(&mut self, pid: u64, number: u64, [a,b,c]: [u64; 3], controls: Controls,
        backend: &mut (impl Backend + ?Sized), memory: &mut (impl UserMemory + ?Sized)) -> Result<u64, Error>
    {
        if pid == 0 { return Err(Error::Denied); }
        match number {
            SYS_AUDIO_STATUS if a == STATUS_DEVICE && b == 0 && c == 0 => Ok(self.status(pid, controls, backend)),
            SYS_AUDIO_STATUS if a == STATUS_APP && b == 0 && c == 0 => {
                let own = self.volume(pid);
                Ok(u64::from(own.volume()) | if own.muted() { MUTED } else { 0 })
            }
            SYS_AUDIO_STATUS if (a == STATUS_QUEUED || a == STATUS_XRUNS) && c == 0 => {
                let (slot, stream) = self.stream(pid, b, None)?;
                let stats = backend.stats(slot, stream.direction);
                Ok(if a == STATUS_QUEUED { stats.queued as u64 } else { u64::from(stats.xruns) })
            }
            SYS_AUDIO_OPEN if b == FORMAT_PCM16_STEREO_48K && c == 0 => {
                let direction = Direction::from_raw(a)?;
                if direction == Direction::Input && !self.permissions.allows(pid, Permission::Microphone) {
                    return Err(Error::Denied);
                }
                if self.generation == 0 || !backend.available(direction) { return Err(Error::NoDevice); }
                // One program cannot take every stream the others share.
                let mine = self.streams.iter().flatten().filter(|s| s.pid == pid && s.direction == direction).count();
                let slot = self.streams.iter().position(Option::is_none).filter(|_| mine < STREAMS_PER_APP)
                    .ok_or(Error::Busy)?;
                let next = self.next.checked_add(1).filter(|n| *n <= i64::MAX as u64).ok_or(Error::Io)?;
                backend.open(slot, direction)?;
                let handle = self.next;
                self.next = next;
                self.streams[slot] = Some(Stream { pid, handle, direction });
                Ok(handle)
            }
            SYS_AUDIO_WRITE | SYS_AUDIO_READ => {
                let direction = if number == SYS_AUDIO_WRITE { Direction::Output } else { Direction::Input };
                // Check authorization even before handle lookup so capture
                // never discloses device or handle state to an ungranted app.
                if direction == Direction::Input && !self.permissions.allows(pid, Permission::Microphone) {
                    return Err(Error::Denied);
                }
                let (slot, _) = self.stream(pid, a, Some(direction))?;
                if !backend.available(direction) { return Err(Error::NoDevice); }
                if c == 0 || c > MAX_BYTES as u64 || c % 4 != 0 || b.checked_add(c).is_none() {
                    return Err(Error::Invalid);
                }
                let mut scratch = [0u8; MAX_BYTES];
                let pcm = &mut scratch[..c as usize];
                if direction == Direction::Output {
                    if !memory.read(b, pcm) { return Err(Error::Fault); }
                    self.volume(pid).apply(pcm);
                    controls.apply(pcm);
                    backend.write(slot, pcm)?;
                    Ok(c)
                } else {
                    let n = backend.peek(slot, pcm)?;
                    if n == 0 { return Err(Error::Again); }
                    if n > pcm.len() || n % 4 != 0 { return Err(Error::Io); }
                    if !memory.write(b, &pcm[..n]) { return Err(Error::Fault); }
                    backend.consume(slot, n);
                    Ok(n as u64)
                }
            }
            SYS_AUDIO_CLOSE if b == 0 && c == 0 => {
                let (slot, stream) = self.stream(pid, a, None)?;
                self.streams[slot] = None;
                backend.close(slot, stream.direction);
                Ok(0)
            }
            number if is_audio_call(number) => Err(Error::Invalid),
            _ => Err(Error::NotImplemented),
        }
    }
}

impl<const SLOTS: usize> Default for Service<SLOTS> {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory {
        bytes: [u8; MAX_BYTES],
        readable: bool,
        writable: bool,
        reads: usize,
        writes: usize,
    }
    impl Memory {
        fn new() -> Self { Self { bytes: [0; MAX_BYTES], readable: true, writable: true, reads: 0, writes: 0 } }
    }
    impl UserMemory for Memory {
        fn read(&mut self, at: u64, dst: &mut [u8]) -> bool {
            self.reads += 1;
            if at != 4096 || !self.readable { return false; }
            dst.copy_from_slice(&self.bytes[..dst.len()]);
            true
        }
        fn write(&mut self, at: u64, src: &[u8]) -> bool {
            self.writes += 1;
            if at != 4096 || !self.writable { return false; }
            self.bytes[..src.len()].copy_from_slice(src);
            true
        }
    }

    /// A synthetic kernel-owned device only for verifying the service.
    struct Device {
        epoch: u64,
        present: bool,
        active: [bool; 2],
        output: [u8; MAX_BYTES],
        input: [u8; MAX_BYTES],
        available_bytes: usize,
        played: usize,
        consumed: usize,
        refuse: bool,
        ran_out: u32,
    }
    impl Device {
        fn new() -> Self {
            Self { epoch: 1, present: true, active: [false; 2], output: [0; MAX_BYTES],
                input: [0; MAX_BYTES], available_bytes: 0, played: 0, consumed: 0, refuse: false, ran_out: 0 }
        }
        fn detach_and_replace(&mut self) { *self = Self { epoch: self.epoch + 1, ..Self::new() }; }
    }
    impl Backend for Device {
        fn generation(&self) -> u64 { self.epoch }
        fn available(&self, _: Direction) -> bool { self.present }
        fn open(&mut self, _: usize, direction: Direction) -> Result<(), Error> {
            if !self.present { return Err(Error::NoDevice); }
            // This device has no mixer: one stream per direction.
            if core::mem::replace(&mut self.active[direction as usize], true) { return Err(Error::Busy); }
            Ok(())
        }
        fn close(&mut self, _: usize, direction: Direction) {
            self.active[direction as usize] = false;
            if direction == Direction::Input {
                self.input.fill(0);
                self.available_bytes = 0;
            }
        }
        fn write(&mut self, _: usize, pcm: &[u8]) -> Result<(), Error> {
            assert!(self.active[0]);
            if self.refuse { return Err(Error::Again); }
            self.output[..pcm.len()].copy_from_slice(pcm);
            self.played += pcm.len();
            Ok(())
        }
        fn peek(&mut self, _: usize, pcm: &mut [u8]) -> Result<usize, Error> {
            assert!(self.active[1]);
            let n = self.available_bytes.min(pcm.len());
            pcm[..n].copy_from_slice(&self.input[..n]);
            Ok(n)
        }
        fn stats(&self, _: usize, _: Direction) -> StreamStats { StreamStats { queued: 0, xruns: self.ran_out } }
        fn consume(&mut self, _: usize, bytes: usize) {
            self.consumed += bytes;
            self.available_bytes -= bytes;
            self.input.copy_within(bytes.., 0);
            self.input[MAX_BYTES - bytes..].fill(0);
        }
    }

    const IMAGE: &[u8] = b"approved built-in ELF";
    fn error(e: Error) -> u64 { (-(e as i64)) as u64 }
    fn call(s: &mut Service<4>, pid: u64, number: u64, args: [u64; 3], d: &mut impl Backend, m: &mut Memory) -> u64 {
        s.call(pid, number, args, Controls::new(), d, m)
    }

    #[test]
    fn normal_boot_reports_no_device_and_no_implicit_microphone_consent() {
        let mut s = Service::<4>::new();
        let mut m = Memory::new();
        let mut d = NoDevice;
        s.enroll(1, IMAGE, Some(IMAGE)).unwrap();
        assert_eq!(call(&mut s, 1, SYS_AUDIO_STATUS, [0; 3], &mut d, &mut m), 100);
        assert_eq!(call(&mut s, 1, SYS_AUDIO_OPEN, [0,1,0], &mut d, &mut m), error(Error::NoDevice));
        assert_eq!(call(&mut s, 1, SYS_AUDIO_OPEN, [1,1,0], &mut d, &mut m), error(Error::Denied));
        assert_eq!(call(&mut s, 1, SYS_AUDIO_READ, [99,4096,4], &mut d, &mut m), error(Error::Denied));
        s.microphone(1, true, &mut d).unwrap();
        assert_eq!(call(&mut s, 1, SYS_AUDIO_STATUS, [0; 3], &mut d, &mut m), 100 | MIC_ALLOWED);
        assert_eq!(call(&mut s, 1, SYS_AUDIO_OPEN, [1,1,0], &mut d, &mut m), error(Error::NoDevice));
        assert_eq!((m.reads,m.writes), (0,0));
    }

    #[test]
    fn grant_requires_exact_approved_identity_and_expires_with_pid() {
        let mut s = Service::<4>::new();
        let mut d = Device::new();
        let mut m = Memory::new();
        assert_eq!(s.enroll(1, b"tampered", Some(IMAGE)), Err(PermissionError::ImageMismatch));
        assert_eq!(s.microphone(1, true, &mut d), Err(PermissionError::NotRegistered));
        s.enroll(2, IMAGE, None).unwrap();
        assert_eq!(s.microphone(2, true, &mut d), Err(PermissionError::UnverifiedImage));
        s.enroll(3, IMAGE, Some(IMAGE)).unwrap();
        s.microphone(3, true, &mut d).unwrap();
        let handle = call(&mut s, 3, SYS_AUDIO_OPEN, [1,1,0], &mut d, &mut m);
        assert_eq!(handle, 1);
        d.input[..4].copy_from_slice(b"test");
        d.available_bytes = 4;
        assert_eq!(call(&mut s, 2, SYS_AUDIO_READ, [handle,4096,4], &mut d, &mut m), error(Error::Denied));
        s.retire(3, &mut d);
        assert!(!d.active[1]);
        assert_eq!(d.available_bytes,0);
        assert!(d.input.iter().all(|v| *v == 0));
        assert_eq!(s.enroll(3, IMAGE, Some(IMAGE)), Err(PermissionError::StalePid));
        s.enroll(4, IMAGE, Some(IMAGE)).unwrap();
        assert_eq!(call(&mut s, 4, SYS_AUDIO_OPEN, [1,1,0], &mut d, &mut m), error(Error::Denied));
    }

    #[test]
    fn capture_reads_copy_only_authorized_complete_frames_and_revoke_purges() {
        let mut s = Service::<4>::new();
        let mut d = Device::new();
        let mut m = Memory::new();
        for pid in [1,2] {
            s.enroll(pid, IMAGE, Some(IMAGE)).unwrap();
            s.microphone(pid, true, &mut d).unwrap();
        }
        let h = call(&mut s,1,SYS_AUDIO_OPEN,[1,1,0],&mut d,&mut m);
        assert_eq!(call(&mut s,2,SYS_AUDIO_OPEN,[1,1,0],&mut d,&mut m), error(Error::Busy));
        assert_eq!(call(&mut s,2,SYS_AUDIO_READ,[h,4096,4],&mut d,&mut m), error(Error::BadHandle));
        d.input[..8].copy_from_slice(&[1,2,3,4,5,6,7,8]);
        d.available_bytes = 8;
        m.writable = false;
        assert_eq!(call(&mut s,1,SYS_AUDIO_READ,[h,4096,4],&mut d,&mut m), error(Error::Fault));
        assert_eq!(d.consumed,0);
        m.writable = true;
        assert_eq!(call(&mut s,1,SYS_AUDIO_READ,[h,4096,4],&mut d,&mut m), 4);
        assert_eq!(&m.bytes[..4], &[1,2,3,4]);
        assert_eq!(d.consumed,4);
        s.microphone(1,false,&mut d).unwrap();
        assert_eq!(d.available_bytes,0);
        assert_eq!(call(&mut s,1,SYS_AUDIO_READ,[h,4096,4],&mut d,&mut m), error(Error::Denied));
        let new = call(&mut s,2,SYS_AUDIO_OPEN,[1,1,0],&mut d,&mut m);
        assert_ne!(new,h);
        assert_eq!(call(&mut s,2,SYS_AUDIO_READ,[new,4096,4],&mut d,&mut m), error(Error::Again));
    }

    #[test]
    fn playback_is_copy_once_scaled_and_mute_is_real_not_a_ui_badge() {
        let mut s = Service::<4>::new();
        let mut d = Device::new();
        let mut m = Memory::new();
        s.enroll(1, IMAGE, Some(IMAGE)).unwrap();
        let h = call(&mut s,1,SYS_AUDIO_OPEN,[0,1,0],&mut d,&mut m);
        assert_eq!(h,1);
        assert_eq!(call(&mut s,2,SYS_AUDIO_WRITE,[h,4096,4],&mut d,&mut m), error(Error::BadHandle));
        for len in [0,1,7,1025,u64::MAX] {
            assert_eq!(call(&mut s,1,SYS_AUDIO_WRITE,[h,4096,len],&mut d,&mut m), error(Error::Invalid));
        }
        assert_eq!(call(&mut s,1,SYS_AUDIO_WRITE,[h,u64::MAX-2,4],&mut d,&mut m), error(Error::Invalid));
        assert_eq!(m.reads,0);
        m.bytes[..4].copy_from_slice(&[0x00,0x80,0xff,0x7f]);
        let mut audio = Controls::new();
        audio.set_volume(50);
        assert_eq!(s.call(1,SYS_AUDIO_WRITE,[h,4096,4],audio,&mut d,&mut m),4);
        assert_eq!(m.reads,1);
        assert_eq!(&d.output[..4], &[0x00,0xc0,0xff,0x3f]);
        assert_eq!(&m.bytes[..4], &[0,0x80,0xff,0x7f]);
        audio.set_muted(true);
        assert_eq!(s.call(1,SYS_AUDIO_WRITE,[h,4096,4],audio,&mut d,&mut m),4);
        assert_eq!(&d.output[..4], &[0;4]);
        m.readable = false;
        assert_eq!(call(&mut s,1,SYS_AUDIO_WRITE,[h,4096,4],&mut d,&mut m), error(Error::Fault));
        m.readable = true;
        d.refuse = true;
        assert_eq!(call(&mut s,1,SYS_AUDIO_WRITE,[h,4096,4],&mut d,&mut m), error(Error::Again));
        assert_eq!(d.played,8);
    }

    #[test]
    fn replacement_does_not_resurrect_handles_and_malformed_calls_do_not_open() {
        let mut s = Service::<4>::new();
        let mut d = Device::new();
        let mut m = Memory::new();
        s.enroll(1, IMAGE, Some(IMAGE)).unwrap();
        for args in [[2,1,0],[0,0,0],[0,1,1]] {
            assert_eq!(call(&mut s,1,SYS_AUDIO_OPEN,args,&mut d,&mut m), error(Error::Invalid));
        }
        assert_eq!(call(&mut s,0,SYS_AUDIO_OPEN,[0,1,0],&mut d,&mut m),error(Error::Denied));
        assert!(!d.active[0]);
        let h = call(&mut s,1,SYS_AUDIO_OPEN,[0,1,0],&mut d,&mut m);
        d.detach_and_replace();
        assert_eq!(call(&mut s,1,SYS_AUDIO_CLOSE,[h,0,0],&mut d,&mut m),error(Error::BadHandle));
        let next = call(&mut s,1,SYS_AUDIO_OPEN,[0,1,0],&mut d,&mut m);
        assert_ne!(next,h);
        assert_eq!(call(&mut s,1,SYS_AUDIO_CLOSE,[h,0,0],&mut d,&mut m),error(Error::BadHandle));
        assert!(d.active[0]);
        assert_eq!(call(&mut s,1,SYS_AUDIO_CLOSE,[next,0,0],&mut d,&mut m),0);
        assert!(!d.active[0]);
    }

    #[test]
    fn programs_share_a_mixed_device_with_their_own_volumes_and_a_quota() {
        use crate::audio_mixer::{Mixer, Queues};
        let (mut s, mut m, mut d, mut q) = (Service::<4>::new(), Memory::new(), Device::new(), Queues::new());
        let mut b = Mixer { queues: &mut q, device: &mut d };
        for pid in [1, 2, 3] { s.enroll(pid, IMAGE, Some(IMAGE)).unwrap(); }
        let one = call(&mut s, 1, SYS_AUDIO_OPEN, [0,1,0], &mut b, &mut m);
        let two = call(&mut s, 2, SYS_AUDIO_OPEN, [0,1,0], &mut b, &mut m);
        assert!(one != two && one < 100 && two < 100);
        let mut quiet = Controls::new();
        quiet.set_volume(25);
        s.set_volume(2, quiet).unwrap();
        assert_eq!(s.set_volume(9, quiet), Err(PermissionError::NotRegistered));
        m.bytes[..4].copy_from_slice(&[0, 4, 0, 8]); // 1024, 2048
        for (pid, handle) in [(1, one), (2, two)] {
            assert_eq!(call(&mut s, pid, SYS_AUDIO_WRITE, [handle,4096,4], &mut b, &mut m), 4);
            assert_eq!(call(&mut s, pid, SYS_AUDIO_STATUS, [STATUS_QUEUED,handle,0], &mut b, &mut m), 4);
        }
        // A program learns its own volume and counters, never another's.
        assert_eq!(call(&mut s, 1, SYS_AUDIO_STATUS, [STATUS_APP,0,0], &mut b, &mut m), 100);
        assert_eq!(call(&mut s, 2, SYS_AUDIO_STATUS, [STATUS_APP,0,0], &mut b, &mut m), 25);
        assert_eq!(call(&mut s, 1, SYS_AUDIO_STATUS, [STATUS_QUEUED,two,0], &mut b, &mut m), error(Error::BadHandle));
        assert_eq!(call(&mut s, 1, SYS_AUDIO_STATUS, [4,0,0], &mut b, &mut m), error(Error::Invalid));
        b.pump();
        assert_eq!(b.device.output[..4], [0, 5, 0, 10]); // 1024+256, 2048+512
        // An empty queue is not a gap; a device that ran out is, for both.
        assert_eq!(call(&mut s, 1, SYS_AUDIO_STATUS, [STATUS_XRUNS,one,0], &mut b, &mut m), 0);
        b.device.ran_out = 1;
        b.pump();
        assert_eq!(call(&mut s, 1, SYS_AUDIO_STATUS, [STATUS_XRUNS,one,0], &mut b, &mut m), 1);
        let mut seen = vec![];
        s.each_stream(&b, |pid, d, stats| seen.push((pid, d, stats.xruns)));
        assert_eq!(seen, [(1, Direction::Output, 1), (2, Direction::Output, 1)]);

        assert!(call(&mut s, 1, SYS_AUDIO_OPEN, [0,1,0], &mut b, &mut m) < 100);
        assert_eq!(call(&mut s, 1, SYS_AUDIO_OPEN, [0,1,0], &mut b, &mut m), error(Error::Busy));
        assert!(call(&mut s, 3, SYS_AUDIO_OPEN, [0,1,0], &mut b, &mut m) < 100);
        s.retire(1, &mut b);
        assert_eq!(call(&mut s, 2, SYS_AUDIO_WRITE, [two,4096,4], &mut b, &mut m), 4);
        s.retire(2, &mut b);
        assert_eq!(s.volume(2), Controls::new());
        assert_eq!(s.set_volume(2, quiet), Err(PermissionError::NotRegistered));
        assert!(b.device.active[0]); // program 3 still plays
        s.end_all(&mut b);
        b.stop();
        assert!(!b.device.active[0]);
        s.each_stream(&b, |_, _, _| panic!("a stream is left"));
    }

    #[test]
    fn revoking_one_program_leaves_the_other_recording() {
        use crate::audio_mixer::{Mixer, Queues};
        let (mut s, mut m, mut d, mut q) = (Service::<4>::new(), Memory::new(), Device::new(), Queues::new());
        let mut b = Mixer { queues: &mut q, device: &mut d };
        let mut handles = [0; 2];
        for pid in [1, 2] {
            s.enroll(pid, IMAGE, Some(IMAGE)).unwrap();
            s.microphone(pid, true, &mut b).unwrap();
            handles[pid as usize - 1] = call(&mut s, pid, SYS_AUDIO_OPEN, [1,1,0], &mut b, &mut m);
        }
        b.device.input[..4].copy_from_slice(b"mic!");
        b.device.available_bytes = 4;
        b.pump();
        s.microphone(1, false, &mut b).unwrap();
        assert!(b.device.active[1]);
        assert_eq!(call(&mut s, 1, SYS_AUDIO_READ, [handles[0],4096,4], &mut b, &mut m), error(Error::Denied));
        assert_eq!(call(&mut s, 2, SYS_AUDIO_READ, [handles[1],4096,4], &mut b, &mut m), 4);
        assert_eq!(&m.bytes[..4], b"mic!");
        s.microphone(2, false, &mut b).unwrap();
        assert!(!b.device.active[1]);
    }
}
