//! WolfOS SDK for desktop programs in Rust (ADR-0356): a `no_std`
//! runtime over the system call ABI (ADR-0347).
//!
//! It is a library crate, `wolfos`: a program says
//! `#[macro_use] extern crate wolfos;`, defines `fn main(args: Args) -> i32`
//! and calls `entry!(main)`. Build both for `x86_64-unknown-none` with
//! `-C code-model=small -C relocation-model=static -C panic=abort` and
//! link with `user/sdk/c/wolfos.ld` (build.rs does). That target uses no
//! floating point or vector registers; since ADR-0369 the kernel keeps
//! each program's x87, SSE and (where enabled) AVX registers across its
//! slices, so a program built for them would keep its values too.

#![no_std]

#[cfg(not(target_arch = "x86"))]
use core::arch::asm;

pub mod access;
pub mod look;
mod date;
pub use date::Date;

/// `Vec`, `String`, `Box` and the rest of the `alloc` library (ADR-0438).
pub extern crate alloc;

mod heap;
#[cfg(target_arch = "x86")]
mod short;
#[cfg(target_arch = "x86")]
pub use short::{SHORT_CODE, attach, call, detach, map, map_at, release, reserve, taken, unmap};

struct Mapped;

// SAFETY: MEM_MAP gives fresh zeroed pages of this program's own.
unsafe impl heap::Pages for Mapped {
    fn map(&self, pages: usize) -> *mut u8 {
        map(pages as u64, true).unwrap_or(core::ptr::null_mut())
    }
    unsafe fn unmap(&self, at: *mut u8, pages: usize) {
        // Refused only for pages that aren't mapped: nothing to do then.
        let _ = unmap(at, pages as u64);
    }
}

struct Memory(heap::Heap<Mapped>);

// SAFETY: `Heap` hands out aligned blocks of at least the layout's size,
// each to one owner until it is released.
unsafe impl core::alloc::GlobalAlloc for Memory {
    unsafe fn alloc(&self, layout: core::alloc::Layout) -> *mut u8 {
        self.0.allocate(layout)
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: core::alloc::Layout) {
        // SAFETY: the caller's promise is `release`'s.
        unsafe { self.0.release(at, layout) }
    }
}

#[global_allocator]
static MEMORY: Memory = Memory(heap::Heap::new(Mapped));

pub mod sys {
    pub const PUTC: u64 = 4;
    pub const OPEN: u64 = 6;
    pub const READ: u64 = 7;
    pub const CLOSE: u64 = 8;
    pub const EXIT_STATUS: u64 = 9;
    pub const YIELD: u64 = 20;
    pub const GETPID: u64 = 21;
    pub const TICKS: u64 = 22;
    pub const SLEEP: u64 = 23;
    pub const CREATE: u64 = 24;
    pub const WRITE: u64 = 25;
    pub const SEEK: u64 = 26;
    pub const LIST: u64 = 27;
    pub const WIN_CREATE: u64 = 30;
    pub const WIN_DRAW: u64 = 31;
    pub const WIN_EVENT: u64 = 32;
    pub const WIN_DESTROY: u64 = 33;
    pub const IMAGE_CREATE: u64 = 34;
    pub const IMAGE_WRITE: u64 = 35;
    pub const IMAGE_DESTROY: u64 = 36;
    pub const WIN_NOTICE: u64 = 37;
    pub const TRAPS: u64 = 38;
    pub const TRAP_RETURN: u64 = 39;
    pub const FS_BASE: u64 = 97;
    pub const TERM_READ: u64 = 98;
    pub const TERM_MODE: u64 = 99;
    pub const TERM_WRITE: u64 = 100;
    pub const MEM_MAP: u64 = 40;
    pub const MEM_UNMAP: u64 = 41;
    pub const MEM_PROTECT: u64 = 42;
    pub const PORT_CREATE: u64 = 50;
    pub const PORT_LOOKUP: u64 = 51;
    pub const PORT_SEND: u64 = 52;
    pub const PORT_RECEIVE: u64 = 53;
    pub const PORT_CLOSE: u64 = 54;
    pub const SHM_CREATE: u64 = 43;
    pub const SHM_GRANT: u64 = 44;
    pub const SHM_ATTACH: u64 = 45;
    pub const SHM_DETACH: u64 = 46;
    pub const AFFINITY_GET: u64 = 60;
    pub const AFFINITY_SET: u64 = 61;
    pub const CPU: u64 = 62;
    pub const SPAWN: u64 = 74;
    pub const WAIT: u64 = 75;
    pub const KILL: u64 = 76;
    pub const REMOVE: u64 = 77;
    pub const RENAME: u64 = 78;
    pub const MAKE_FOLDER: u64 = 79;
    pub const FILE_INFO: u64 = 80;
    pub const SYNC: u64 = 88;
    pub const WIN_ACCESS: u64 = 81;
    pub const WIN_TITLE: u64 = 93;
    pub const WIN_SIZE: u64 = 94;
    pub const CLIP_SET: u64 = 101;
    pub const CLIP_GET: u64 = 102;
    pub const MEM_LIMIT: u64 = 103;
    pub const WIN_MOST: u64 = 104;
    pub const VOLUME_ROOM: u64 = 105;
    pub const REST: u64 = 106;
    pub const PART: u64 = 107;
    pub const DRAG: u64 = 108;
    pub const DROPPED: u64 = 109;
    pub const FONTS: u64 = 95;
    pub const ASK: u64 = 96;
    pub const AUDIO_STATUS: u64 = 63;
    pub const AUDIO_OPEN: u64 = 64;
    pub const AUDIO_WRITE: u64 = 65;
    pub const AUDIO_READ: u64 = 66;
    pub const AUDIO_CLOSE: u64 = 67;
    pub const NET_STATUS: u64 = 68;
    pub const NET_CONNECT: u64 = 69;
    pub const NET_SEND: u64 = 70;
    pub const NET_RECEIVE: u64 = 71;
    pub const NET_CLOSE: u64 = 72;
    pub const NET_DATAGRAM: u64 = 83;
    pub const NET_LISTEN: u64 = 84;
    pub const NET_ACCEPT: u64 = 85;
    pub const NET_SEND_TO: u64 = 86;
    pub const NET_RECEIVE_FROM: u64 = 87;
    pub const TIME: u64 = 73;
    pub const RANDOM: u64 = 82;
    pub const CAMERA_STATUS: u64 = 89;
    pub const CAMERA_OPEN: u64 = 90;
    pub const CAMERA_READ: u64 = 91;
    pub const CAMERA_CLOSE: u64 = 92;
}

/// A system call: the result, or a negative errno.
#[cfg(not(target_arch = "x86"))]
#[inline(always)]
pub fn call(number: u64, a: u64, b: u64, c: u64) -> i64 {
    let result: i64;
    // SAFETY: INT 0x80 is WolfOS's system call gate; it keeps every
    // register but RAX and touches only memory the arguments name.
    unsafe {
        asm!("int 0x80", inlateout("rax") number as i64 => result,
             in("rdi") a, in("rsi") b, in("rdx") c, options(nostack));
    }
    result
}

/// A call's result as a `Result`: errno as a positive number.
pub fn check(value: i64) -> Result<u64, u64> {
    if value < 0 { Err(value.unsigned_abs()) } else { Ok(value as u64) }
}

pub fn exit(status: i32) -> ! {
    call(sys::EXIT_STATUS, status as u32 as u64, 0, 0);
    loop {}
}
pub fn pid() -> u64 { call(sys::GETPID, 0, 0, 0) as u64 }
pub fn ticks() -> u64 { call(sys::TICKS, 0, 0, 0) as u64 }

/// Seconds since 1970 in UTC (ADR-0433); an errno without a clock. To
/// measure how long something took, use `ticks`.
pub fn time() -> Result<u64, u64> { check(call(sys::TIME, 0, 0, 0)) }
/// The same in hundredths of a second, which begin with the ticks.
pub fn exact_time() -> Result<u64, u64> { check(call(sys::TIME, 2, 0, 0)) }
/// The same as clocks where the user is show it.
pub fn local_time() -> Result<u64, u64> { check(call(sys::TIME, 1, 0, 0)) }

/// Fill `bytes` with random numbers fit for keys (ADR-0462). Err(19) on a
/// processor without a source of them: do without, never make some up.
pub fn random(bytes: &mut [u8]) -> Result<(), u64> {
    for part in bytes.chunks_mut(256) {
        check(call(sys::RANDOM, part.as_mut_ptr() as u64, part.len() as u64, 0))?;
    }
    Ok(())
}

pub fn sleep(ticks: u64) { call(sys::SLEEP, ticks.clamp(1, 1000), 0, 0); }

/// Rest until something happens: input for a window or the terminal, a message, the
/// end of a program this one started, something from the network; or for so many ticks.
/// Gives a number, which is `known` for the next call, 0 for the first. Look at everything
/// after each: what happened since then ends the next one at once.
pub fn rest(ticks: u64, known: u64) -> u64 { call(sys::REST, ticks.min(1000), known, 0) as u64 }

/// The CPUs this program may run on, bit per CPU, bit 0 the boot processor
/// (ADR-0365).
pub fn affinity() -> u64 { call(sys::AFFINITY_GET, 0, 0, 0) as u64 }
/// Run only on the CPUs in `mask` from now on; it must allow a CPU that
/// runs programs. Err is an errno.
pub fn set_affinity(mask: u64) -> Result<(), u64> { check(call(sys::AFFINITY_SET, 0, mask, 0)).map(|_| ()) }
/// The CPU this program runs on now.
pub fn cpu() -> u64 { call(sys::CPU, 0, 0, 0) as u64 }

/// WolfAudio fixed format: signed 16-bit LE stereo, 48 kHz.
pub mod audio {
    use super::{call, check, sys};
    pub const VOLUME_MASK: u64 = 127;
    pub const MUTED: u64 = 256;
    pub const OUTPUT: u64 = 512;
    pub const INPUT: u64 = 1024;
    pub const MIC_ALLOWED: u64 = 2048;
    pub fn status() -> Result<u64, u64> { check(call(sys::AUDIO_STATUS, 0, 0, 0)) }
    pub fn open(capture: bool) -> Result<u64, u64> { check(call(sys::AUDIO_OPEN, u64::from(capture), 1, 0)) }
    pub fn write(handle: u64, pcm: &[u8]) -> Result<usize, u64> {
        check(call(sys::AUDIO_WRITE, handle, pcm.as_ptr() as u64, pcm.len() as u64)).map(|n| n as usize)
    }
    pub fn read(handle: u64, pcm: &mut [u8]) -> Result<usize, u64> {
        check(call(sys::AUDIO_READ, handle, pcm.as_mut_ptr() as u64, pcm.len() as u64)).map(|n| n as usize)
    }
    pub fn close(handle: u64) -> Result<(), u64> { check(call(sys::AUDIO_CLOSE, handle, 0, 0)).map(|_| ()) }
    /// The program's own volume and `MUTED`, set by the user.
    pub fn volume() -> Result<u64, u64> { check(call(sys::AUDIO_STATUS, 1, 0, 0)) }
    /// Bytes waiting in a stream's queue; 192 are a millisecond.
    pub fn queued(handle: u64) -> Result<u64, u64> { check(call(sys::AUDIO_STATUS, 2, handle, 0)) }
    /// Times a stream ran dry, or lost unread input.
    pub fn xruns(handle: u64) -> Result<u64, u64> { check(call(sys::AUDIO_STATUS, 3, handle, 0)) }

    const EAGAIN: u64 = 11;
    /// Play all of `pcm`, sleeping while the queue is full.
    pub fn play(handle: u64, mut pcm: &[u8]) -> Result<(), u64> {
        while !pcm.is_empty() {
            match write(handle, &pcm[..pcm.len().min(1024)]) {
                Ok(n) => pcm = &pcm[n..],
                Err(EAGAIN) => super::sleep(1),
                Err(why) => return Err(why),
            }
        }
        Ok(())
    }
    /// Fill `pcm` with recorded frames, sleeping while there are none.
    pub fn record(handle: u64, pcm: &mut [u8]) -> Result<(), u64> {
        let mut at = 0;
        while at < pcm.len() {
            let end = pcm.len().min(at + 1024);
            match read(handle, &mut pcm[at..end]) {
                Ok(n) => at += n,
                Err(EAGAIN) => super::sleep(1),
                Err(why) => return Err(why),
            }
        }
        Ok(())
    }
    /// Wait until everything written has gone to the device; closing
    /// sooner drops what is still queued.
    pub fn drain(handle: u64) -> Result<(), u64> {
        while queued(handle)? > 0 { super::sleep(1); }
        Ok(())
    }
}

/// Ask the person (ADR-0536): the desktop shows them a question in a window of
/// its own, and only they answer it. Errors are errnos as positive numbers.
pub mod ask {
    use super::{call, check, sys};
    pub const NETWORK: u64 = 1;
    /// To be called by the computers of this network, and the network.
    pub const SERVE: u64 = 2;
    pub const MICROPHONE: u64 = 3;
    pub const CAMERA: u64 = 4;
    /// Install the package that is this file of the program's own folder, if
    /// it is from a publisher the person trusts; remove one, by its name.
    pub const INSTALL: u64 = 5;
    pub const REMOVE: u64 = 6;
    const EAGAIN: u64 = 11;

    /// What the answer is by now: Err(11) while there is none. `name` is the
    /// package's, or empty. An answer about a package is given once.
    pub fn now(kind: u64, name: &str) -> Result<(), u64> {
        check(call(sys::ASK, kind, name.as_ptr() as u64, name.len() as u64)).map(|_| ())
    }

    /// Ask and wait up to `ticks` for the answer.
    pub fn wait(kind: u64, name: &str, ticks: u64) -> Result<(), u64> {
        let start = super::ticks();
        loop {
            match now(kind, name) {
                Err(EAGAIN) if super::ticks() - start <= ticks => super::sleep(10),
                answer => return answer,
            }
        }
    }
}

/// The camera (ADR-0486), once the user typed `camera allow PID`. One program
/// at a time has it. Errors are errnos as positive numbers.
pub mod camera {
    use super::{call, check, sys};
    /// There is one; this program may use it; some program does.
    pub const PRESENT: u64 = 1;
    pub const ALLOWED: u64 = 2;
    pub const IN_USE: u64 = 4;
    pub fn status() -> Result<u64, u64> { check(call(sys::CAMERA_STATUS, 0, 0, 0)) }
    /// Switch it on, with its largest pictures within this size, or its
    /// smallest: the size they have.
    pub fn open((width, height): (u32, u32)) -> Result<(u32, u32), u64> {
        check(call(sys::CAMERA_OPEN, width.into(), height.into(), 0)).map(|size| (size as u32 & 0xffff, (size >> 16) as u32))
    }
    /// The newest picture, in YUY2: Y U Y V for two pixels, 2 bytes each.
    /// Its number, from 1; Err(11) while there is none after number `last`.
    pub fn read(yuyv: &mut [u8], last: u64) -> Result<u64, u64> {
        check(call(sys::CAMERA_READ, yuyv.as_mut_ptr() as u64, yuyv.len() as u64, last))
    }
    pub fn close() -> Result<(), u64> { check(call(sys::CAMERA_CLOSE, 0, 0, 0)).map(|_| ()) }
}

/// WolfTerminal output, through `core::fmt`.
pub struct Terminal;
impl core::fmt::Write for Terminal {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for b in s.bytes() {
            call(sys::PUTC, if b == b'\n' || b >= b' ' && b != 0x7f { b } else { b'?' } as u64, 0, 0);
        }
        Ok(())
    }
}

#[macro_export]
macro_rules! print {
    ($($t:tt)*) => {{ let _ = core::fmt::Write::write_fmt(&mut $crate::Terminal, format_args!($($t)*)); }};
}
#[macro_export]
macro_rules! println {
    () => {{ $crate::print!("\n"); }};
    ($($t:tt)*) => {{ $crate::print!($($t)*); $crate::print!("\n"); }};
}

/// What the user types in WolfTerminal (ADR-0551), for the program it waits for
/// and those that one started.
pub mod terminal {
    use super::{call, check, sys};
    /// Whole lines, which the user can still change; what is typed is shown.
    /// Both are so at the start.
    pub const LINES: u64 = 1;
    pub const ECHO: u64 = 2;
    /// Ctrl-C does not end the program but is counted.
    pub const NOTICE: u64 = 4;
    /// Ctrl-C is read like any other key.
    pub const KEY: u64 = 8;
    /// `\n` goes down only.
    pub const PLAIN: u64 = 16;
    const KEEP: u64 = u64::MAX;
    /// No input came in that time.
    pub const EAGAIN: u64 = 11;
    /// Ctrl-C was pressed: `state` says how often.
    pub const EINTR: u64 = 4;
    /// Nobody types for this program.
    pub const ENOTTY: u64 = 25;
    const MOST: usize = 1024;

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct State {
        pub mode: u64,
        pub columns: u16,
        pub rows: u16,
        /// How often Ctrl-C was pressed, modulo 256.
        pub stops: u8,
    }

    fn told(answer: i64) -> Result<State, u64> {
        check(answer).map(|told| State { mode: told & 0xffff, columns: (told >> 16) as u16, rows: (told >> 32) as u16, stops: (told >> 48) as u8 })
    }

    pub fn state() -> Result<State, u64> { told(call(sys::TERM_MODE, KEEP, 0, 0)) }
    pub fn set(mode: u64) -> Result<State, u64> { told(call(sys::TERM_MODE, mode, 0, 0)) }

    /// What was typed, a line at the most where lines are read, waiting up to
    /// `ticks` of at most 1000; 0 at the end (Ctrl-D).
    pub fn read(to: &mut [u8], ticks: u64) -> Result<usize, u64> {
        if to.is_empty() {
            return Ok(0);
        }
        check(call(sys::TERM_READ, to.as_mut_ptr() as u64, to.len() as u64, ticks)).map(|n| n as usize)
    }

    /// How much can be read, waiting as long.
    pub fn ready(ticks: u64) -> Result<usize, u64> { check(call(sys::TERM_READ, 0, 0, ticks)).map(|n| n as usize) }

    /// The next line without its end, or None after the last. One longer than
    /// `to` comes in pieces.
    pub fn line(to: &mut [u8]) -> Option<&str> {
        let n = loop {
            match read(to, 1000) {
                Ok(0) => return None,
                Ok(n) => break n,
                Err(EAGAIN | EINTR) => {}
                Err(_) => return None,
            }
        };
        let line = to[..n].strip_suffix(b"\n").unwrap_or(&to[..n]);
        Some(core::str::from_utf8(line).unwrap_or("?"))
    }

    /// Show all of it at once: also colours and the cursor's movements. The
    /// column and row the cursor then is in, from 0 on.
    pub fn write(bytes: &[u8]) -> (u16, u16) {
        let place = bytes.chunks(MOST).map(|part| call(sys::TERM_WRITE, part.as_ptr() as u64, part.len() as u64, 0)).last().unwrap_or(0);
        (place as u16, (place >> 16) as u16)
    }
    pub fn place() -> (u16, u16) {
        let place = call(sys::TERM_WRITE, b"".as_ptr() as u64, 0, 0);
        (place as u16, (place >> 16) as u16)
    }
}

/// Byte streams to a host's TCP port (ADR-0431), once the user typed
/// `net allow PID`. Errors are errnos as positive numbers.
pub mod net {
    use super::{call, check, sys};
    pub const DEVICE: u64 = 1;
    pub const LINK: u64 = 2;
    pub const ONLINE: u64 = 4;
    pub const ALLOWED: u64 = 8;
    /// It may be called: by this network, and by everybody.
    pub const SERVE: u64 = 16;
    pub const SERVE_ALL: u64 = 32;
    /// The most data in a datagram.
    pub const DATAGRAM: usize = 1232;
    const EAGAIN: u64 = 11;
    const EACCES: u64 = 13;

    /// `DEVICE`, `LINK`, `ONLINE`, `ALLOWED`, `SERVE` and `SERVE_ALL`.
    pub fn status() -> u64 { check(call(sys::NET_STATUS, 0, 0, 0)).unwrap_or(0) }

    /// Ask the user, by name, for the network and wait up to `ticks`.
    pub fn ask(program: &str, ticks: u64) -> Result<(), u64> {
        consent(program, "allow", ALLOWED, ticks)
    }

    /// Ask the user to let others call this program, as long.
    pub fn ask_to_serve(program: &str, ticks: u64) -> Result<(), u64> {
        consent(program, "serve", SERVE, ticks)
    }

    fn consent(program: &str, verb: &str, bit: u64, ticks: u64) -> Result<(), u64> {
        if status() & bit != 0 {
            return Ok(());
        }
        println!("{}: answer the question, or type net {} {}", program, verb, super::pid());
        super::ask::wait(if bit == SERVE { super::ask::SERVE } else { super::ask::NETWORK }, "", ticks).map_err(|_| EACCES)
    }

    /// A short reason for an errno of these calls.
    pub fn error(why: u64) -> &'static str {
        match why {
            2 => "no such host",
            EACCES => "not allowed",
            16 => "too many connections, or the port is taken",
            19 => "no network device",
            100 => "offline",
            101 => "host unreachable",
            104 => "connection refused or reset",
            110 => "no answer in time",
            _ => "failed",
        }
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum State {
        Connecting,
        Open,
        /// The other side has sent everything.
        Finished,
    }

    /// One connection; dropping it closes it, and what was sent still goes.
    pub struct Stream(u64);
    impl Stream {
        /// Start to connect to `host`, a name or an address.
        pub fn connect(host: &str, port: u16) -> Result<Self, u64> {
            check(call(sys::NET_CONNECT, host.as_ptr() as u64, host.len() as u64, port.into())).map(Self)
        }
        /// Connect, sleeping until the other side answered.
        pub fn open(host: &str, port: u16) -> Result<Self, u64> {
            let stream = Self::connect(host, port)?;
            while stream.state()? == State::Connecting { super::sleep(1); }
            Ok(stream)
        }
        /// The connection's state, or why it failed.
        pub fn state(&self) -> Result<State, u64> {
            Ok(match check(call(sys::NET_STATUS, 1, self.0, 0))? {
                0 => State::Connecting,
                1 => State::Open,
                _ => State::Finished,
            })
        }
        /// The other side's `n`-th address, the one in use first (ADR-0519):
        /// EAGAIN while its name is looked up, ENOENT if it has not so many.
        pub fn other(&self, n: u8) -> Result<Address, u64> { self.end(3 | u64::from(n) << 8) }
        /// This side's address.
        pub fn own(&self) -> Result<Address, u64> { self.end(4) }
        fn end(&self, what: u64) -> Result<Address, u64> {
            let mut who = Address([0; 24]);
            check(call(sys::NET_STATUS, what, self.0, who.0.as_mut_ptr() as u64)).map(|_| who)
        }
        /// This side has sent everything; the other may go on.
        pub fn finish(&self) -> Result<(), u64> { check(call(sys::NET_CLOSE, self.0, 1, 0)).map(|_| ()) }
        /// Bytes the other side has not acknowledged.
        pub fn unsent(&self) -> Result<usize, u64> { check(call(sys::NET_STATUS, 2, self.0, 0)).map(|n| n as usize) }
        /// Send all of `data`, sleeping while there is no room.
        pub fn write(&mut self, mut data: &[u8]) -> Result<(), u64> {
            while !data.is_empty() {
                match check(call(sys::NET_SEND, self.0, data.as_ptr() as u64, data.len().min(1024) as u64)) {
                    Ok(n) => data = &data[n as usize..],
                    Err(EAGAIN) => { super::sleep(1); }
                    Err(why) => return Err(why),
                }
            }
            Ok(())
        }
        /// Send what there is room for, or None if there is none now.
        pub fn try_write(&mut self, data: &[u8]) -> Result<Option<usize>, u64> {
            maybe(call(sys::NET_SEND, self.0, data.as_ptr() as u64, data.len().min(1024) as u64)).map(|n| n.map(|n| n as usize))
        }
        /// What has come, sleeping until something has; 0 at the end.
        pub fn read(&mut self, data: &mut [u8]) -> Result<usize, u64> {
            until(|| self.try_read(data))
        }
        /// What has come, or None if nothing has yet; 0 at the end.
        pub fn try_read(&mut self, data: &mut [u8]) -> Result<Option<usize>, u64> {
            maybe(call(sys::NET_RECEIVE, self.0, data.as_mut_ptr() as u64, data.len().min(1024) as u64)).map(|n| n.map(|n| n as usize))
        }
    }
    impl Drop for Stream {
        fn drop(&mut self) { call(sys::NET_CLOSE, self.0, 0, 0); }
    }

    /// None instead of `EAGAIN`.
    fn maybe(answer: i64) -> Result<Option<u64>, u64> {
        match check(answer) {
            Ok(n) => Ok(Some(n)),
            Err(EAGAIN) => Ok(None),
            Err(why) => Err(why),
        }
    }

    /// Sleep until `step` gives something.
    fn until<T>(mut step: impl FnMut() -> Result<Option<T>, u64>) -> Result<T, u64> {
        loop {
            if let Some(done) = step()? { return Ok(done); }
            super::sleep(1);
        }
    }

    /// Another host's address and port, as the system calls take it.
    #[repr(C, align(8))]
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct Address([u8; 24]);
    impl Address {
        pub fn new(address: core::net::SocketAddr) -> Self {
            let mut out = [0; 24];
            out[2..4].copy_from_slice(&address.port().to_le_bytes());
            match address.ip() {
                core::net::IpAddr::V4(ip) => { out[0] = 4; out[8..12].copy_from_slice(&ip.octets()); }
                core::net::IpAddr::V6(ip) => { out[0] = 6; out[8..].copy_from_slice(&ip.octets()); }
            }
            Self(out)
        }
        pub fn get(&self) -> core::net::SocketAddr {
            let (mut four, mut six) = ([0; 4], [0; 16]);
            four.copy_from_slice(&self.0[8..12]);
            six.copy_from_slice(&self.0[8..]);
            let ip = if self.0[0] == 4 { four.into() } else { core::net::IpAddr::from(six) };
            core::net::SocketAddr::new(ip, u16::from_le_bytes([self.0[2], self.0[3]]))
        }
    }
    impl core::fmt::Display for Address {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result { self.get().fmt(f) }
    }

    /// Waits for callers on a port, once the user typed `net serve PID`.
    pub struct Listener(Stream);
    impl Listener {
        pub fn open(port: u16) -> Result<Self, u64> {
            check(call(sys::NET_LISTEN, 0, port.into(), 0)).map(|handle| Self(Stream(handle)))
        }
        /// The next caller, sleeping until there is one.
        pub fn accept(&self) -> Result<(Stream, Address), u64> { until(|| self.try_accept()) }
        /// The next caller, or None if nobody waits.
        pub fn try_accept(&self) -> Result<Option<(Stream, Address)>, u64> {
            let mut who = Address([0; 24]);
            let caller = maybe(call(sys::NET_ACCEPT, self.0.0, who.0.as_mut_ptr() as u64, 0))?;
            Ok(caller.map(|handle| (Stream(handle), who)))
        }
    }

    /// Datagrams to and from one host and port; nobody else is heard. They
    /// may be lost, doubled or late.
    pub struct Letters(Stream);
    impl Letters {
        /// Start to look for `host`; what is sent before it is found waits
        /// here, in `send`.
        pub fn connect(host: &str, port: u16) -> Result<Self, u64> {
            check(call(sys::NET_DATAGRAM, host.as_ptr() as u64, host.len() as u64, port.into())).map(|handle| Self(Stream(handle)))
        }
        /// Send a datagram of 1 to `DATAGRAM` bytes.
        pub fn send(&mut self, data: &[u8]) -> Result<(), u64> {
            until(|| maybe(call(sys::NET_SEND, self.0.0, data.as_ptr() as u64, data.len() as u64))).map(|_| ())
        }
        /// The next datagram, waiting up to `ticks`; None if none came.
        pub fn receive(&mut self, data: &mut [u8; DATAGRAM], ticks: u64) -> Result<Option<usize>, u64> {
            let start = super::ticks();
            loop {
                let came = maybe(call(sys::NET_RECEIVE, self.0.0, data.as_mut_ptr() as u64, DATAGRAM as u64))?;
                if came.is_some() || super::ticks() - start >= ticks { return Ok(came.map(|n| n as usize)); }
                super::sleep(1);
            }
        }
    }

    /// Datagrams with everybody, on a port, once the user typed `net serve
    /// PID`.
    pub struct Datagrams(Stream);
    impl Datagrams {
        pub fn listen(port: u16) -> Result<Self, u64> {
            check(call(sys::NET_LISTEN, 1, port.into(), 0)).map(|handle| Self(Stream(handle)))
        }
        /// The next datagram, sleeping until one came: from whom, and how long.
        pub fn receive(&mut self, data: &mut [u8; DATAGRAM]) -> Result<(Address, usize), u64> {
            let mut letter = [0u8; 24 + DATAGRAM];
            let length = until(|| maybe(call(sys::NET_RECEIVE_FROM, self.0.0, letter.as_mut_ptr() as u64, letter.len() as u64)))? as usize;
            let mut from = Address([0; 24]);
            from.0.copy_from_slice(&letter[..24]);
            data[..length].copy_from_slice(&letter[24..24 + length]);
            Ok((from, length))
        }
        /// Send a datagram of 1 to `DATAGRAM` bytes to `to`.
        pub fn send(&mut self, to: &Address, data: &[u8]) -> Result<(), u64> {
            let mut letter = [0u8; 24 + DATAGRAM];
            letter[..24].copy_from_slice(&to.0);
            letter.get_mut(24..24 + data.len()).ok_or(22u64)?.copy_from_slice(data);
            until(|| maybe(call(sys::NET_SEND_TO, self.0.0, letter.as_ptr() as u64, 24 + data.len() as u64))).map(|_| ())
        }
    }
}

/// A file opened for reading anywhere on the volume.
pub struct File(u64);
impl File {
    pub fn open(path: &str) -> Result<Self, u64> {
        check(call(sys::OPEN, path.as_ptr() as u64, path.len() as u64, 0)).map(File)
    }
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, u64> {
        check(call(sys::READ, self.0, buf.as_mut_ptr() as u64, buf.len() as u64)).map(|n| n as usize)
    }
    pub fn seek(&mut self, offset: i64, whence: u64) -> Result<u64, u64> {
        check(call(sys::SEEK, self.0, offset as u64, whence))
    }
}
impl Drop for File {
    fn drop(&mut self) { call(sys::CLOSE, self.0, 0, 0); }
}

/// A new version of the file `name` in the program's own folder,
/// `data/PROGRAM/` (ADR-0345): complete once `save` returns. Dropped before
/// that, what was written is saved too, but nobody learns if it was not.
pub struct NewFile(u64);
impl NewFile {
    pub fn create(name: &str) -> Result<Self, u64> {
        check(call(sys::CREATE, name.as_ptr() as u64, name.len() as u64, 0)).map(NewFile)
    }
    /// Add all of `data`. A file may be as large as the disk has room for
    /// (ADR-0532).
    pub fn write(&mut self, mut data: &[u8]) -> Result<(), u64> {
        while !data.is_empty() {
            let n = check(call(sys::WRITE, self.0, data.as_ptr() as u64, data.len() as u64))?;
            data = &data[n as usize..];
        }
        Ok(())
    }
    /// Put it in place of the old version, in one transaction.
    pub fn save(self) -> Result<(), u64> {
        let fd = self.0;
        core::mem::forget(self);
        check(call(sys::CLOSE, fd, 0, 0)).map(|_| ())
    }
}
impl Drop for NewFile {
    fn drop(&mut self) { call(sys::CLOSE, self.0, 0, 0); }
}

/// Remove a file, or an empty folder, from the program's own folder
/// (ADR-0442).
pub fn remove(name: &str) -> Result<(), u64> {
    check(call(sys::REMOVE, name.as_ptr() as u64, name.len() as u64, 0)).map(|_| ())
}
/// Rename in the program's own folder; a file at `to` is replaced.
pub fn rename(from: &str, to: &str) -> Result<(), u64> {
    if from.len() > 0xffff || to.len() > 0xffff {
        return Err(22);
    }
    check(call(sys::RENAME, from.as_ptr() as u64, (from.len() | to.len() << 16) as u64, to.as_ptr() as u64)).map(|_| ())
}
/// Make a folder in the program's own folder.
pub fn make_folder(name: &str) -> Result<(), u64> {
    check(call(sys::MAKE_FOLDER, name.as_ptr() as u64, name.len() as u64, 0)).map(|_| ())
}
/// What is at a path, anywhere on the volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Info {
    pub size: u64,
    pub folder: bool,
    /// Whether this program may change it.
    pub own: bool,
    /// When it was last written, in seconds since 1970; 0 if not known.
    pub date: u64,
}
pub fn file_info(path: &str) -> Result<Info, u64> {
    let mut words = [0u64; 3];
    check(call(sys::FILE_INFO, path.as_ptr() as u64, path.len() as u64 | 1 << 16, words.as_mut_ptr() as u64))?;
    Ok(Info { size: words[0], folder: words[1] & 1 != 0, own: words[1] & 2 != 0, date: words[2] })
}
/// Wait at most `ticks` (0 to 1000, 100 a second) until every file saved before
/// is on the disk and stays there if the power goes (ADR-0482); saving one only
/// makes sure that a reader finds the old or the new one. `Err` 11 if it takes
/// longer, 5 if the disk failed, 19 if files are only in memory.
pub fn sync(ticks: u64) -> Result<(), u64> {
    check(call(sys::SYNC, ticks, 0, 0)).map(|_| ())
}

/// KiB of the volume programs write on: all, and free.
pub fn volume_room() -> Result<(u64, u64), u64> {
    Ok((check(call(sys::VOLUME_ROOM, 0, 0, 0))?, check(call(sys::VOLUME_ROOM, 1, 0, 0))?))
}

/// Each entry of a folder: its name and whether it is a folder.
pub fn each_entry(path: &str, mut each: impl FnMut(&str, bool)) -> Result<usize, u64> {
    /// The buffer has room for any name (ADR-0564).
    const WIDE: u64 = 1 << 32;
    let mut buf = [0u8; 1024];
    let mut count = 0usize;
    loop {
        let n = check(call(sys::LIST, path.as_ptr() as u64, path.len() as u64 | ((count as u64) << 16) | WIDE, buf.as_mut_ptr() as u64))? as usize;
        if n == 0 {
            return Ok(count);
        }
        for line in buf[..n].split(|&b| b == b'\n').filter(|l| !l.is_empty()) {
            let folder = line.ends_with(b"/");
            let name = &line[..line.len() - usize::from(folder)];
            each(core::str::from_utf8(name).unwrap_or("?"), folder);
            count += 1;
        }
    }
}

/// How many bytes the program may have mapped at once (ADR-0561): the machine's
/// memory decides, and it does not change while the program runs.
pub fn most_memory() -> u64 { call(sys::MEM_LIMIT, 0, 0, 0).max(0) as u64 * 4096 }

/// The kernel maps at most so many pages at once.
pub const AT_ONCE: u64 = 4096;

/// Where more than `AT_ONCE` pages come from and go to, for a program that has
/// a place for them (ADR-0574): `map` then has no limit but the program's.
#[cfg(not(target_arch = "x86"))]
#[derive(Clone, Copy)]
pub struct Large {
    pub map: fn(u64) -> Option<*mut u8>,
    pub unmap: fn(*mut u8, u64),
}
#[cfg(not(target_arch = "x86"))]
struct Place(core::cell::Cell<Option<Large>>);
// SAFETY: a program of WolfOS runs on one processor at a time, and a `Cell` is
// read and set in one step.
#[cfg(not(target_arch = "x86"))]
unsafe impl Sync for Place {}
#[cfg(not(target_arch = "x86"))]
static LARGE: Place = Place(core::cell::Cell::new(None));
#[cfg(not(target_arch = "x86"))]
pub fn set_large(large: Large) {
    LARGE.0.set(Some(large));
}

/// Pages from MEM_MAP: never executable, freed when the program ends.
#[cfg(not(target_arch = "x86"))]
pub fn map(pages: u64, writable: bool) -> Result<*mut u8, u64> {
    if let Some(large) = LARGE.0.get().filter(|_| pages > AT_ONCE) {
        let at = (large.map)(pages).ok_or(12u64)?;
        if !writable {
            check(call(sys::MEM_PROTECT, at as u64, pages, 1))?;
        }
        return Ok(at);
    }
    check(call(sys::MEM_MAP, pages, if writable { 3 } else { 1 }, 0)).map(|a| a as *mut u8)
}
#[cfg(not(target_arch = "x86"))]
pub fn unmap(at: *mut u8, pages: u64) -> Result<(), u64> {
    if let Some(large) = LARGE.0.get().filter(|_| pages > AT_ONCE) {
        (large.unmap)(at, pages);
        return Ok(());
    }
    check(call(sys::MEM_UNMAP, at as u64, pages, 0)).map(|_| ())
}

/// A program this one started (ADR-0439).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Child(u64);
impl Child {
    /// Start a built-in program by name, or an installed one as
    /// `apps/NAME.elf`, with its arguments. At most 4 at a time.
    pub fn start(program: &str, args: &[&str]) -> Result<Child, u64> {
        let mut command = [0u8; 192];
        let mut at = 0;
        for word in core::iter::once(&program).chain(args) {
            // Each word with a NUL after it, which is there already.
            let end = at + word.len();
            command.get_mut(at..end).ok_or(22u64)?.copy_from_slice(word.as_bytes());
            at = end + 1;
        }
        if at > command.len() {
            return Err(22);
        }
        check(call(sys::SPAWN, command.as_ptr() as u64, at as u64, 0)).map(Child)
    }
    pub fn pid(self) -> u64 { self.0 }
    /// Its exit status, once: -9 if it was ended, -1 after a fault, None
    /// if it still runs after `ticks` (0 to 1000).
    pub fn wait(self, ticks: u64) -> Result<Option<i32>, u64> {
        Ok(wait(self.0, ticks)?.map(|(_, status)| status))
    }
    /// End it; `wait` tells its end like any other.
    pub fn end(self) -> Result<(), u64> {
        check(call(sys::KILL, self.0, 0, 0)).map(|_| ())
    }
}
/// Whichever child ends first within `ticks`, and its exit status.
pub fn wait_any(ticks: u64) -> Result<Option<(Child, i32)>, u64> {
    Ok(wait(0, ticks)?.map(|(pid, status)| (Child(pid), status)))
}
fn wait(pid: u64, ticks: u64) -> Result<Option<(u64, i32)>, u64> {
    let ended = check(call(sys::WAIT, pid, ticks, 0))?;
    Ok((ended != 0).then_some((ended >> 32, ended as u32 as i32)))
}

/// Message ports (ADR-0351): create (an empty name is unlisted), look up,
/// send, and receive with a timeout in ticks: the sender's pid and the
/// message's length, written into `message`.
pub fn port_create(name: &str) -> Result<u64, u64> {
    check(call(sys::PORT_CREATE, name.as_ptr() as u64, name.len() as u64, 0))
}
pub fn port_lookup(name: &str) -> Result<u64, u64> {
    check(call(sys::PORT_LOOKUP, name.as_ptr() as u64, name.len() as u64, 0))
}
pub fn port_send(port: u64, message: &[u8]) -> Result<(), u64> {
    check(call(sys::PORT_SEND, port, message.as_ptr() as u64, message.len() as u64)).map(|_| ())
}
pub fn port_receive(port: u64, message: &mut [u8; 64], timeout: u64) -> Result<Option<(u64, usize)>, u64> {
    let mut record = [0u8; 80];
    if check(call(sys::PORT_RECEIVE, port, record.as_mut_ptr() as u64, timeout))? == 0 {
        return Ok(None);
    }
    let word = |at: usize| u64::from_le_bytes(record[at..at + 8].try_into().unwrap_or([0; 8]));
    let len = (word(8) as usize).min(64);
    message[..len].copy_from_slice(&record[16..16 + len]);
    Ok(Some((word(0), len)))
}
pub fn port_close(port: u64) -> Result<(), u64> {
    check(call(sys::PORT_CLOSE, port, 0, 0)).map(|_| ())
}

/// Shared memory (ADR-0357): the owner creates a region, grants other
/// processes read or read-write use (or takes it back), and any process
/// it may use attaches it into its own window. Granted to process 0, it is for
/// all that are started from here, and by them (ADR-0542).
pub fn shm_create(pages: u64) -> Result<u64, u64> {
    check(call(sys::SHM_CREATE, pages, 0, 0))
}
pub fn shm_grant(region: u64, pid: u64, writable: Option<bool>) -> Result<(), u64> {
    let prot = match writable { None => 0, Some(false) => 1, Some(true) => 3 };
    check(call(sys::SHM_GRANT, region, pid, prot)).map(|_| ())
}
pub fn shm_attach(region: u64, writable: bool) -> Result<*mut u8, u64> {
    check(call(sys::SHM_ATTACH, region, if writable { 3 } else { 1 }, 0)).map(|a| a as *mut u8)
}
/// The same by a program that knows how many pages the region has: one of
/// 32-bit code finds the place itself (`short.rs`).
#[cfg(not(target_arch = "x86"))]
pub fn attach(region: u64, _pages: u64, writable: bool) -> Result<*mut u8, u64> { shm_attach(region, writable) }
pub fn shm_detach(at: *mut u8) -> Result<(), u64> {
    check(call(sys::SHM_DETACH, at as u64, 0, 0)).map(|_| ())
}

/// The fonts WolfOS starts with (ADR-0517): part of a TrueType collection from
/// `offset` on, as much as fits `to` and 64 KiB; how many bytes it was. ENODEV
/// (19) if there are none.
pub fn fonts(offset: u64, to: &mut [u8]) -> Result<usize, u64> {
    if to.is_empty() {
        return Ok(0);
    }
    check(call(sys::FONTS, offset, to.as_mut_ptr() as u64, to.len().min(64 * 1024) as u64)).map(|n| n as usize)
}
/// A large part of WolfBridge (ADR-0575), packed as it is in the kernel: number
/// `which`, from `offset` on, as `fonts` answers. ENODEV (19) if there is none.
pub fn part(which: u32, offset: u32, to: &mut [u8]) -> Result<usize, u64> {
    if to.is_empty() {
        return Ok(0);
    }
    check(call(sys::PART, u64::from(which) << 32 | u64::from(offset), to.as_mut_ptr() as u64, to.len().min(64 * 1024) as u64)).map(|n| n as usize)
}
/// How large it is, packed.
pub fn part_size(which: u32) -> Result<u64, u64> { check(call(sys::PART, u64::from(which) << 32, 0, 0)) }
/// How large that collection is.
pub fn fonts_size() -> Result<u64, u64> { check(call(sys::FONTS, 0, 0, 0)) }

/// A window of the program's own (ADR-0349).
pub struct Window(u64);

/// An input event (ADR-0349).
#[derive(Clone, Copy, Debug, Default)]
pub struct Event {
    pub kind: u8,
    pub down: bool,
    pub code: u16,
    pub x: i16,
    pub y: i16,
    /// Of keys and the focus: the modifiers held, a bit for each as USB has them,
    /// from the left Ctrl on.
    pub buttons: u8,
    pub text: [u8; 4],
    pub text_len: u8,
}
pub const EV_KEY: u8 = 1;
pub const EV_POINTER: u8 = 2;
pub const EV_BUTTON: u8 = 3;
pub const EV_CLOSE: u8 = 4;
pub const EV_RESIZE: u8 = 5;
pub const EV_FOCUS: u8 = 6;
/// The window has `x` pixels to a hundred units now (ADR-0457): 100 until
/// told. What was drawn stays; drawn again, it has the new detail.
pub const EV_SCALE: u8 = 7;
/// The wheel turned over the window at `x`, `y` (ADR-0468): see [`Event::wheel`].
pub const EV_WHEEL: u8 = 8;
/// The desktop looks as [`Event::look`] says now (ADR-0505); dark until told.
pub const EV_LOOK: u8 = 9;
/// Something is dragged from one window to another (ADR-0585): see [`Event::dragged`].
pub const EV_DRAG: u8 = 10;

/// What becomes of what the person drags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dragged {
    /// It is over this window, at the event's place; whether it is files.
    Over { files: bool },
    /// It was let go there: [`Window::dropped`] reads it.
    Given { files: bool },
    /// It is not over this window any more.
    Left,
    /// What was dragged out of this window is not dragged any more; whether another has it.
    Ended { given: bool },
}

impl Event {
    /// Its steps, positive towards the user; 0 for any other event.
    pub const fn wheel(&self) -> i16 {
        if self.kind == EV_WHEEL { self.code as i16 } else { 0 }
    }
    /// How it is with what is dragged, if that is what it tells.
    pub const fn dragged(&self) -> Option<Dragged> {
        let (how, what) = (self.code & 0xff, self.code >> 8 != 0);
        Some(match how {
            _ if self.kind != EV_DRAG => return None,
            0 => Dragged::Over { files: what },
            1 => Dragged::Given { files: what },
            2 => Dragged::Left,
            _ => Dragged::Ended { given: what },
        })
    }
    /// How the desktop looks, if that is what it tells.
    pub const fn look(&self) -> Option<look::Look> {
        if self.kind == EV_LOOK { Some(look::Look::told(self.code, self.x)) } else { None }
    }
}

/// The first pixel of unit `at` in a window with `percent` pixels to a
/// hundred units: what [`Gfx::stretch`] draws over units `a` to `b` is copied
/// pixel by pixel if it is `pixel(b) - pixel(a)` wide.
pub const fn pixel(at: u32, percent: u16) -> u32 {
    (at as u64 * percent as u64).div_ceil(100) as u32
}

impl Window {
    pub fn new(width: u32, height: u32, title: &str) -> Result<Self, u64> {
        check(call(sys::WIN_CREATE, ((width as u64) << 16) | height as u64, title.as_ptr() as u64, title.len() as u64))
            .map(Window)
    }
    pub fn draw(&self, list: &Gfx) -> Result<u64, u64> {
        check(call(sys::WIN_DRAW, self.0, list.bytes.as_ptr() as u64, list.len as u64))
    }
    /// Tell the screen reader and the magnifier what the window is made of
    /// and which part the keyboard is on (ADR-0460).
    pub fn describe(&self, access: &mut access::Access, focus: Option<usize>) -> Result<(), u64> {
        let list = access.list(focus);
        let done = check(call(sys::WIN_ACCESS, self.0, list.as_ptr() as u64, list.len() as u64)).map(|_| ());
        access.listed();
        done
    }
    /// Tell the person something under the window's title (ADR-0505), one line
    /// of up to 96 bytes. EAGAIN (11) within five seconds of the last.
    pub fn notice(&self, text: &str) -> Result<(), u64> {
        check(call(sys::WIN_NOTICE, self.0, text.as_ptr() as u64, text.len() as u64)).map(|_| ())
    }
    /// Another title, of 1 to 32 bytes (ADR-0517).
    pub fn title(&self, title: &str) -> Result<(), u64> {
        check(call(sys::WIN_TITLE, self.0, title.as_ptr() as u64, title.len() as u64)).map(|_| ())
    }
    /// Another size, as when the person drags its corner: it shows what it
    /// did until it is drawn again, and an EV_RESIZE says how large it became
    /// (ADR-0517).
    pub fn size(&self, width: u32, height: u32) -> Result<(), u64> {
        check(call(sys::WIN_SIZE, self.0, ((width as u64) << 16) | height as u64, 0)).map(|_| ())
    }
    /// The largest a window can be now, as wide and high (ADR-0563).
    pub fn most() -> (u32, u32) {
        let most = check(call(sys::WIN_MOST, 0, 0, 0)).unwrap_or((1024 << 16) | 768);
        ((most >> 16) as u32, (most & 0xffff) as u32)
    }
    /// Put `text` on the desktop's clipboard, at most 32 KiB, after the person
    /// did something in this window; EACCES (13) if they did not (ADR-0553).
    pub fn copy(&self, text: &str) -> Result<(), u64> {
        if text.len() > 32 * 1024 {
            return Err(22);
        }
        let mut at = 0u64;
        loop {
            let part = text.as_bytes()[at as usize..].chunks(4096).next().unwrap_or(b"");
            check(call(sys::CLIP_SET, self.0, part.as_ptr() as u64, at << 32 | part.len() as u64))?;
            at += part.len() as u64;
            if at as usize == text.len() {
                return Ok(());
            }
        }
    }
    /// What is on the clipboard, for `take`, a part at a time that may end within
    /// a letter: once the person pressed Ctrl+V or Shift+Insert in this window;
    /// EACCES (13) if they did not.
    pub fn paste(&self, mut take: impl FnMut(&[u8])) -> Result<(), u64> {
        let (mut part, mut at) = ([0u8; 1024], 0u64);
        loop {
            let len = check(call(sys::CLIP_GET, self.0, part.as_mut_ptr() as u64, at << 32 | part.len() as u64))?;
            if len == 0 {
                return Ok(());
            }
            take(&part[..(len as usize).min(part.len())]);
            at += len;
        }
    }
    /// Whether there is a text to paste.
    pub fn can_paste(&self) -> bool {
        call(sys::CLIP_GET, self.0, 0, 0) == 1
    }
    /// The person drags `text` out of this window, or files, by their paths on the volume,
    /// one a line: at most 4 KiB, and only while they hold a button that they pressed here;
    /// EACCES (13) if they do not. With no text: not any more (ADR-0585).
    pub fn drag(&self, files: bool, text: &str) -> Result<(), u64> {
        check(call(sys::DRAG, self.0, text.as_ptr() as u64, u64::from(files) << 32 | text.len() as u64)).map(|_| ())
    }
    /// What the person let go over this window, for `take`, a part at a time that may end
    /// within a letter; EACCES (13) if there is nothing.
    pub fn dropped(&self, mut take: impl FnMut(&[u8])) -> Result<(), u64> {
        let (mut part, mut at) = ([0u8; 1024], 0u64);
        loop {
            let len = check(call(sys::DROPPED, self.0, part.as_mut_ptr() as u64, at << 32 | part.len() as u64))?;
            if len == 0 {
                return Ok(());
            }
            take(&part[..(len as usize).min(part.len())]);
            at += len;
        }
    }
    /// The next event, waiting up to `timeout` ticks; None if none came.
    pub fn event(&self, timeout: u64) -> Result<Option<Event>, u64> {
        let mut r = [0u8; 16];
        if check(call(sys::WIN_EVENT, self.0, r.as_mut_ptr() as u64, timeout))? == 0 {
            return Ok(None);
        }
        Ok(Some(Event {
            kind: r[0],
            down: r[1] != 0,
            code: u16::from_le_bytes([r[2], r[3]]),
            x: i16::from_le_bytes([r[4], r[5]]),
            y: i16::from_le_bytes([r[6], r[7]]),
            buttons: r[8],
            text_len: r[9],
            text: [r[10], r[11], r[12], r[13]],
        }))
    }
}
impl Drop for Window {
    fn drop(&mut self) { call(sys::WIN_DESTROY, self.0, 0, 0); }
}

/// An image the program keeps in WolfGPU (ADR-0382), up to 256 x 256,
/// clear until written. Its lists draw it with [`Gfx::image`]; no other
/// program can.
pub struct Image {
    id: u64,
    width: u32,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Result<Self, u64> {
        check(call(sys::IMAGE_CREATE, ((width as u64) << 16) | height as u64, 0, 0)).map(|id| Image { id, width })
    }
    /// Whole rows from row `y`, 0xAARRGGBB, at most 1024 pixels a call.
    pub fn write(&self, y: u32, rows: &[u32]) -> Result<(), u64> {
        check(call(sys::IMAGE_WRITE, self.id, rows.as_ptr() as u64, ((y as u64) << 16) | rows.len() as u64)).map(|_| ())
    }
    /// Every row from `pixels`, `width` to a row, as many calls as it takes.
    pub fn fill(&self, pixels: &[u32]) -> Result<(), u64> {
        let rows = (1024 / self.width.max(1)).max(1) as usize;
        for (n, part) in pixels.chunks(rows * self.width as usize).enumerate() {
            self.write((n * rows) as u32, part)?;
        }
        Ok(())
    }
    pub fn id(&self) -> u32 { self.id as u32 }
}
impl Drop for Image {
    fn drop(&mut self) { call(sys::IMAGE_DESTROY, self.id, 0, 0); }
}

/// A WolfGFX command list (ADR-0348).
pub struct Gfx {
    bytes: [u8; 4096],
    len: usize,
}
impl Gfx {
    pub const fn new() -> Self { Self { bytes: [0; 4096], len: 0 } }
    pub fn reset(&mut self) -> &mut Self { self.len = 0; self }
    fn put(&mut self, part: &[u8]) -> &mut Self {
        if self.len + part.len() <= self.bytes.len() {
            self.bytes[self.len..self.len + part.len()].copy_from_slice(part);
            self.len += part.len();
        }
        self
    }
    pub fn clear(&mut self, colour: u32) -> &mut Self { self.put(&[1]).put(&colour.to_le_bytes()) }
    pub fn rect(&mut self, x: i16, y: i16, w: u16, h: u16, colour: u32) -> &mut Self {
        self.put(&[2]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&w.to_le_bytes()).put(&h.to_le_bytes()).put(&colour.to_le_bytes())
    }
    pub fn line(&mut self, x0: i16, y0: i16, x1: i16, y1: i16, colour: u32) -> &mut Self {
        self.put(&[3]).put(&x0.to_le_bytes()).put(&y0.to_le_bytes()).put(&x1.to_le_bytes()).put(&y1.to_le_bytes()).put(&colour.to_le_bytes())
    }
    /// Pixels, `w` to a row and at most 1000 to a list.
    pub fn bitmap(&mut self, x: i16, y: i16, w: u8, colours: impl ExactSizeIterator<Item = u32>) -> &mut Self {
        let h = colours.len() / usize::from(w).max(1);
        self.put(&[5]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&[w, h as u8]);
        for colour in colours.take(h * usize::from(w)) {
            self.put(&colour.to_le_bytes());
        }
        self
    }
    /// How many bytes there is still room for.
    pub fn left(&self) -> usize { self.bytes.len() - self.len }
    pub fn text(&mut self, x: i16, y: i16, colour: u32, scale: u8, text: &str) -> &mut Self {
        let n = text.len().min(255);
        if self.len + 11 + n > self.bytes.len() {
            return self;
        }
        self.put(&[4]).put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&colour.to_le_bytes()).put(&[scale, n as u8]).put(&text.as_bytes()[..n])
    }
    /// Whether `n` more bytes fit: a command that doesn't is left out
    /// whole, never cut.
    fn room(&self, n: usize) -> bool { self.len + n <= self.bytes.len() }
    /// 3D (ADR-0359): depth testing on (the buffer cleared) or off.
    pub fn depth(&mut self, on: bool) -> &mut Self {
        if self.room(2) { self.put(&[7, on as u8]); }
        self
    }
    /// A triangle: on the window (`three` false: x, y, depth z) or in
    /// model space (`three` true: through the matrix and view). Each
    /// vertex is (x, y, z, colour, u, v).
    pub fn triangle(&mut self, three: bool, v: [(i16, i16, i16, u32, u8, u8); 3]) -> &mut Self {
        if self.room(37) {
            self.put(&[if three { 13 } else { 8 }]);
            for (x, y, z, colour, u, tv) in v {
                self.put(&x.to_le_bytes()).put(&y.to_le_bytes()).put(&z.to_le_bytes()).put(&colour.to_le_bytes()).put(&[u, tv]);
            }
        }
        self
    }
    /// Texture `slot` (0 to 3), `w` x `h` (1 to 16 each).
    pub fn texture(&mut self, slot: u8, w: u8, h: u8, colours: &[u32]) -> &mut Self {
        let n = usize::from(w) * usize::from(h);
        if colours.len() >= n && self.room(4 + 4 * n) {
            self.put(&[9, slot, w, h]);
            for c in &colours[..n] {
                self.put(&c.to_le_bytes());
            }
        }
        self
    }
    /// The fragment program triangles run from now on (`shader::compile`);
    /// an empty one goes back to their mixed colours.
    pub fn shader(&mut self, program: &[u8]) -> &mut Self {
        if program.len() % 4 == 0 && program.len() <= 256 && self.room(2 + program.len()) {
            self.put(&[10, (program.len() / 4) as u8]).put(program);
        }
        self
    }
    /// The 3x4 model-to-view matrix, row by row, 16.16 fixed point.
    pub fn matrix(&mut self, m: [i32; 12]) -> &mut Self {
        if self.room(49) {
            self.put(&[11]);
            for v in m {
                self.put(&v.to_le_bytes());
            }
        }
        self
    }
    /// Where the view's centre is on the window, and its focal length.
    pub fn view(&mut self, cx: i16, cy: i16, focal: u16) -> &mut Self {
        if self.room(7) { self.put(&[12]).put(&cx.to_le_bytes()).put(&cy.to_le_bytes()).put(&focal.to_le_bytes()); }
        self
    }
    /// ADR-0380: how triangles are drawn from now on, `RASTER_*` flags
    /// or'ed together; 0 draws as ADR-0359 does.
    pub fn raster(&mut self, flags: u8) -> &mut Self {
        if self.room(2) { self.put(&[14, flags]); }
        self
    }
    /// ADR-0382: the `w` x `h` part at (`sx`, `sy`) of `image`, drawn at
    /// (`x`, `y`) over what is there with each pixel's alpha.
    pub fn image(&mut self, image: &Image, part: (u16, u16, u16, u16), at: (i16, i16)) -> &mut Self {
        if self.room(17) {
            self.put(&[15]).put(&image.id().to_le_bytes());
            for v in [part.0, part.1, part.2, part.3] {
                self.put(&v.to_le_bytes());
            }
            self.put(&at.0.to_le_bytes()).put(&at.1.to_le_bytes());
        }
        self
    }
    /// ADR-0457: the same drawn over `over` units, larger or smaller.
    pub fn stretch(&mut self, image: &Image, part: (u16, u16, u16, u16), at: (i16, i16), over: (u16, u16)) -> &mut Self {
        if self.room(21) {
            let from = self.len;
            self.image(image, part, at).put(&over.0.to_le_bytes()).put(&over.1.to_le_bytes());
            self.bytes[from] = 16;
        }
        self
    }
}

/// Cut model-space triangles at the eye's near plane, drawing what is in
/// front, instead of skipping any that reach behind it.
pub const RASTER_CLIP: u8 = 1;
/// Mix colours, texture coordinates and depth correctly for perspective.
pub const RASTER_PERSPECTIVE: u8 = 2;
/// Draw triangles over what is behind them with their vertices' alpha.
pub const RASTER_BLEND: u8 = 4;

/// WolfShader: fragment programs from a readable form (ADR-0359).
#[path = "wolfshader.rs"]
pub mod shader;

/// The program's arguments: `argc` NUL-terminated strings (ADR-0344).
pub struct Args {
    argc: usize,
    argv: *const *const u8,
}
impl Args {
    pub fn len(&self) -> usize { self.argc }
    pub fn get(&self, i: usize) -> Option<&'static str> {
        if i >= self.argc {
            return None;
        }
        // SAFETY: the kernel placed argc pointers to NUL-terminated strings
        // on the stack page, which stays mapped while the program runs.
        unsafe {
            let p = *self.argv.add(i);
            let mut n = 0;
            while *p.add(n) != 0 {
                n += 1;
            }
            core::str::from_utf8(core::slice::from_raw_parts(p, n)).ok()
        }
    }
}

#[doc(hidden)]
pub fn start(argc: usize, argv: *const *const u8, main: fn(Args) -> i32) -> ! {
    exit(main(Args { argc, argv }))
}

/// `_start` for a program whose main is `fn(Args) -> i32`.
#[cfg(not(target_arch = "x86"))]
#[macro_export]
macro_rules! entry {
    ($main:path) => { $crate::entry!($main, 16); };
    // `pages` of stack for a program that needs more.
    ($main:path, $pages:literal) => {
        core::arch::global_asm!(
            ".section .text.start, \"ax\"",
            ".global _start",
            "_start:",
            // The kernel places the program at an offset of its choosing
            // and relocates nothing (ADR-0358): add that offset to each
            // data word build.rs listed. RDI and RSI are kept.
            "    lea rbx, [rip + _start]",
            "    sub rbx, [rip + __wolfos_link_start]",
            "    jz 2f",
            "    lea rcx, [rip + __wolfos_relocs]",
            "    mov rdx, [rcx]",
            "1:",
            "    test rdx, rdx",
            "    jz 2f",
            "    add rcx, 8",
            "    mov rax, [rcx]",
            "    add [rax + rbx], rbx",
            "    dec rdx",
            "    jmp 1b",
            "2:",
            // A stack of 16 pages with a guard page below it (ADR-0438)
            // in place of the one page a program starts on, if there is
            // memory for it: MEM_MAP(pages, read-write).
            "    mov r12, rdi",
            "    mov r13, rsi",
            "    mov eax, 40",
            "    mov edi, {pages}",
            "    mov esi, 3",
            "    xor edx, edx",
            "    int 0x80",
            "    test rax, rax",
            "    jle 3f",
            "    lea rsp, [rax + {pages} * 4096]",
            "3:",
            "    mov rdi, r12",
            "    mov rsi, r13",
            "    xor ebp, ebp",
            "    and rsp, -16",
            "    call {start}",
            "    ud2",
            start = sym __wolfos_start,
            pages = const $pages,
        );
        extern "C" fn __wolfos_start(argc: usize, argv: *const *const u8) -> ! {
            $crate::start(argc, argv, $main)
        }
        #[panic_handler]
        fn panic(info: &core::panic::PanicInfo) -> ! {
            $crate::println!("panic: {}", info.message());
            $crate::exit(101)
        }
    };
}
