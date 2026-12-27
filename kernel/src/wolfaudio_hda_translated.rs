//! Isolated HDA input and mixed output over the sealed VT-d/AMD-Vi proof.
//! The input is an emulator-only silent or deterministic PCM fixture, never a real mic.
//! BDL and output samples are device-read-only; input is device-write-only. The
//! shared proof deliberately attempts writes outside and after revocation
//! of that domain. This is never a production binding or permission grant.

use super::*;
use crate::{pmm, wolfaudio_pcm as pcm};
use core::sync::atomic::{fence, Ordering};
#[cfg(not(protected_desktop))]
#[path = "wolfaudio_hda_runtime.rs"]
mod runtime;
#[path = "wolfaudio_hda_stream.rs"]
mod stream;

#[cfg(not(protected_desktop))]
pub(crate) const TAG: &str = "AUDIO";
pub(crate) const NAME: &str = "hda";
pub(crate) const CLASS: u32 = super::CLASS;
pub(crate) const PCI_COMMAND: u8 = 4;
pub(crate) const COMMAND_BUS_MASTER: u16 = MASTER;
pub(crate) const COMMAND_MEMORY: u16 = MEMORY;
pub(crate) const COMMAND_INTX_DISABLE: u16 = INTX_DISABLED;
#[cfg(not(protected_desktop))]
pub(crate) const IOMMU_SLOT: u64 = SLOT + pcm::PAGE_BYTES as u64;
const BDL: usize = 0;
pub(crate) const READ_TARGET: usize = 1;
pub(crate) const REVOKED: usize = 2;
const SCRATCH: usize = 3;
const OUTPUT_A: usize = 4;
const OUTPUT_B: usize = 5;
const INPUT_DATA: [usize; 4] = [READ_TARGET, SCRATCH, 6, 7];
const INPUT_GUARD: [usize; 2] = [8, 9];
const OUTPUT_DATA: [usize; 4] = [OUTPUT_A, OUTPUT_B, 10, 11];
const OUTPUT_GUARD: [usize; 2] = [12, 13];
const OUTPUT_BDL: usize = 14;
pub(crate) const FRAMES: usize = 15;
pub(crate) const ROLE_ACCESS: [(bool, bool); FRAMES] = [
    (true, false), (false, true), (false, true), (false, true),
    (true, false), (true, false), (false, true), (false, true),
    (false, true), (false, true), (true, false), (true, false),
    (true, false), (true, false), (true, false),
];
const STREAM: usize = 0x80; // first input descriptor, not an output stream
const WALCLK: usize = 0x30;
const RUN: u16 = 2;
const SRST: u16 = 1;
const MARK: u8 = 0xee;

pub(crate) struct Frames {
    pub(crate) phys: [u64; FRAMES],
    pub(crate) dma: [u64; FRAMES],
    hhdm: u64,
    count: usize,
}
impl Frames {
    pub(crate) fn allocate(hhdm: u64) -> Option<Self> {
        let mut frames = Self { phys: [0; FRAMES], dma: [0; FRAMES], hhdm, count: 0 };
        while frames.count < FRAMES {
            let Some(frame) = pmm::allocate_frame() else {
                let _ = frames.release();
                return None;
            };
            let role = frames.count;
            frames.phys[role] = frame;
            frames.dma[role] = frame;
            frames.count += 1;
            frames.page(role).fill(0);
        }
        Some(frames)
    }

    pub(crate) fn page(&self, role: usize) -> &'static mut [u8; pcm::PAGE_BYTES] {
        assert!(role < self.count);
        // SAFETY: this exclusively leased frame is in the HHDM. The shared
        // proof and input operation access it only before or after stopping
        // the stream, never hold overlapping references, and never free it
        // before the device and translation unit have shut down.
        unsafe { &mut *((self.hhdm + self.phys[role]) as *mut [u8; pcm::PAGE_BYTES]) }
    }

    /// Read a page byte by byte without a reference: an engine may run.
    #[cfg(not(protected_desktop))]
    fn page_bytes(&self, role: usize) -> impl Iterator<Item = u8> {
        assert!(role < self.count);
        let page = (self.hhdm + self.phys[role]) as *const u8;
        // SAFETY: a leased frame in the HHDM, for as long as `self`.
        (0..pcm::PAGE_BYTES).map(move |i| unsafe { page.add(i).read_volatile() })
    }

    pub(crate) fn release(&mut self) -> bool {
        let mut ok = true;
        while self.count != 0 {
            let role = self.count - 1;
            self.page(role).fill(0);
            self.count -= 1;
            ok &= pmm::free_frame(self.phys[role]).is_ok();
        }
        ok
    }
}

pub(crate) fn register_pages(config: &[u8; 256]) -> Result<([(u64, u64); 4], usize), &'static str> {
    let dword = |at: usize| u32::from_le_bytes([config[at], config[at + 1], config[at + 2], config[at + 3]]);
    if !matches!(dword(0), 0x2668_8086 | 0x293e_8086) || dword(8) >> 8 != CLASS {
        return Err("unsupported_hda_controller");
    }
    let low = dword(0x10);
    let high = match low & 0xf {
        0 => 0,
        4 => dword(0x14),
        _ => return Err("hda_bar_not_memory"),
    };
    let address = u64::from(high) << 32 | u64::from(low & !0xf);
    if address == 0 || address & 0xfff != 0 || address >= (1 << 52) {
        return Err("hda_bar_invalid");
    }
    Ok(([(SLOT, address), (0, 0), (0, 0), (0, 0)], 1))
}

fn write8(at: usize, value: u8) {
    // SAFETY: exclusive UC HDA register mapping, byte-aligned in page.
    unsafe { ((SLOT + at as u64) as *mut u8).write_volatile(value) }
}

fn verb(transport: &mut Immediate, node: u8, value: u32) -> Result<u32, &'static str> {
    if transport.codec >= 15 || node >= 128 || value >= 1 << 20 {
        return Err("capture_verb_bounds");
    }
    transport.exchange(u32::from(transport.codec) << 28 | u32::from(node) << 20 | value)
}

fn configure(transport: &mut Immediate, route: Route, tag: u8, pin: u8) -> Result<(), &'static str> {
    verb(transport, route.converter, 0x20000 | u32::from(pcm::FORMAT))?;
    verb(transport, route.converter, 0x70600 | u32::from(tag << 4))?;
    // Known direct input/output pins only. No bias or microphone boost.
    verb(transport, route.pin, 0x70700 | u32::from(pin))?;
    if verb(transport, route.converter, 0xa0000)? & 0xffff != u32::from(pcm::FORMAT)
        || verb(transport, route.converter, 0xf0600)? & 0xff != u32::from(tag << 4)
        || verb(transport, route.pin, 0xf0700)? & 0x60 != u32::from(pin)
    {
        return Err("translated_codec_readback");
    }
    Ok(())
}

fn stop_stream(stream: usize) -> bool {
    write16(stream, 0);
    let stopped = wait(|| read16(stream) & RUN == 0);
    fence(Ordering::SeqCst);
    stopped
}

fn setup(stream: usize, table: u64, tag: u8) -> Result<(), &'static str> {
    setup_window(stream, table, tag, pcm::BDL_ENTRIES)
}

fn setup_window(stream: usize, table: u64, tag: u8, entries: usize) -> Result<(), &'static str> {
    if !(2..=256).contains(&entries) { return Err("capture_window_entries"); }
    let bytes = (entries * pcm::PAGE_BYTES) as u32;
    if !stop_stream(stream) { return Err("capture_stop"); }
    write16(stream, SRST);
    if !wait(|| read16(stream) & SRST != 0) { return Err("capture_reset_enter"); }
    write16(stream, 0);
    if !wait(|| read16(stream) & SRST == 0) { return Err("capture_reset_leave"); }
    write8(stream + 3, 0x1c);
    write32(stream + 8, bytes);
    write16(stream + 0x0c, (entries - 1) as u16);
    write16(stream + 0x12, pcm::FORMAT);
    write32(stream + 0x18, table as u32);
    write32(stream + 0x1c, (table >> 32) as u32);
    write8(stream + 2, tag << 4);
    if read32(stream + 8) != bytes
        || read16(stream + 0x0c) != (entries - 1) as u16
        || read16(stream + 0x12) != pcm::FORMAT
        || read32(stream + 0x18) != table as u32
        || read32(stream + 0x1c) != (table >> 32) as u32
        || read8(stream + 2) & 0xf0 != tag << 4
        || read8(CORBCTL) & 2 != 0 || read8(RIRBCTL) & 2 != 0
        || read32(0x70) & 1 != 0
    { return Err("translated_stream_readback"); }
    Ok(())
}

fn output_stream() -> Result<usize, &'static str> {
    let caps = read16(0);
    let inputs = usize::from((caps >> 8) & 0xf);
    let outputs = (caps >> 12) & 0xf;
    if inputs == 0 || outputs == 0 || caps & 1 == 0 {
        return Err("translated_stream_caps");
    }
    Ok(STREAM + inputs * 0x20)
}

#[cfg(not(protected_desktop))]
fn playback(frames: &Frames, stream: usize) -> Result<u32, &'static str> {
    if !stop_stream(STREAM) || !stop_stream(stream) {
        return Err("translated_output_not_stopped");
    }
    let table = frames.dma[BDL];
    if !pcm::encode_bdl(table, [frames.dma[OUTPUT_A], frames.dma[OUTPUT_B]], true, frames.page(BDL)) {
        return Err("translated_output_bdl");
    }
    fill_mixed(frames.page(OUTPUT_A))?;
    fill_mixed(frames.page(OUTPUT_B))?;
    setup(stream, table, 2)?;
    fence(Ordering::SeqCst);
    write16(stream, RUN);
    if !wait(|| read16(stream) & RUN != 0) { return Err("translated_output_not_running"); }
    let start = read32(WALCLK);
    let mut previous = read32(stream + 4);
    let mut changes = 0u32;
    let mut elapsed = 0u32;
    let mut error = false;
    for _ in 0..20_000_000 {
        let position = read32(stream + 4);
        if read8(stream + 3) & 0x18 != 0 || position >= pcm::STREAM_BYTES {
            error = true;
            break;
        }
        if position != previous {
            changes = changes.saturating_add(1);
            previous = position;
        }
        elapsed = read32(WALCLK).wrapping_sub(start);
        if elapsed >= 4_800_000 { break; }
        core::hint::spin_loop();
    }
    if !stop_stream(stream) { return Err("translated_output_not_quiesced"); }
    if error || elapsed < 4_800_000 || changes < 2 { return Err("translated_output_no_progress"); }
    Ok(changes)
}

pub(crate) struct Io<'a> {
    frames: &'a Frames,
    wide: bool,
    positions: u32,
    signal: Option<bool>,
}
impl Io<'_> {
    /// Capture two pages of PCM, with the target address selected by the
    /// sealed shared proof. Only it may pass an intentionally unmapped or
    /// revoked address. Never expose this operation as an application API.
    pub(crate) fn read(&mut self, target: u64) -> Result<u16, &'static str> {
        if !stop_stream(STREAM) || !stop_stream(output_stream()?) { return Err("capture_not_stopped"); }
        let table = self.frames.dma[BDL];
        let scratch = self.frames.dma[SCRATCH];
        if !pcm::encode_bdl(table, [target, scratch], self.wide, self.frames.page(BDL)) {
            return Err("capture_bdl");
        }
        self.frames.page(SCRATCH).fill(MARK);
        setup(STREAM, table, 1)?;
        fence(Ordering::SeqCst);
        write16(STREAM, RUN);
        if !wait(|| read16(STREAM) & RUN != 0) { return Err("capture_not_running"); }
        let start = read32(WALCLK);
        let mut previous = read32(STREAM + 4);
        let mut changes = 0u32;
        let mut wraps = 0u32;
        let mut status = 2u16;
        for _ in 0..20_000_000 {
            let errors = read8(STREAM + 3) & 0x18;
            if errors != 0 {
                status = u16::from(errors);
                break;
            }
            let position = read32(STREAM + 4);
            if position >= pcm::STREAM_BYTES {
                status = 3;
                break;
            }
            if position != previous {
                changes = changes.saturating_add(1);
                if position < previous { wraps += 1; }
                previous = position;
            }
            // A distinct change after crossing the cyclic boundary proves
            // both pages were consumed; stop quickly enough to bound faults.
            if wraps >= 1 && changes >= 2 {
                status = 0;
                break;
            }
            if read32(WALCLK).wrapping_sub(start) >= 4_800_000 { break; }
            core::hint::spin_loop();
        }
        if !stop_stream(STREAM) { return Err("capture_not_quiesced"); }
        self.positions = changes;
        if target == self.frames.dma[READ_TARGET] && status == 0 {
            let signal = matches!(capture(self.frames, READ_TARGET)?, pcm::Capture::Signal(_));
            if self.signal.is_some_and(|expected| expected != signal) {
                return Err("capture_source_changed");
            }
            self.signal = Some(signal);
        }
        Ok(status)
    }
}

/// Both pages must be completely written, with the same source and phase.
/// The active capture never holds a CPU reference to either DMA page.
fn capture(frames: &Frames, role: usize) -> Result<pcm::Capture, &'static str> {
    let first = pcm::classify_capture(frames.page(role)).ok_or("capture_data_mismatch")?;
    let second = pcm::classify_capture(frames.page(SCRATCH)).ok_or("capture_scratch_mismatch")?;
    if first != second { return Err("capture_discontinuous"); }
    Ok(first)
}

pub(crate) fn check_read(frames: &Frames, role: usize) -> Result<(), &'static str> {
    capture(frames, role).map(|_| ())
}

/// Find the one codec the proofs know, set both its converters up and
/// return the output stream's descriptor.
fn open() -> Result<usize, &'static str> {
    let mut found = None;
    probe(|codec, inventory| {
        if inventory.vendor != 0x1af4_0021
            || inventory.groups != 1 || inventory.widgets != 4
        { return Err("not_synthetic_capture_codec"); }
        let input = inventory.capture.ok_or("no_capture_route")?;
        let output = inventory.playback.ok_or("no_playback_route")?;
        found = Some((codec, input, output));
        Ok(())
    })?;
    let (codec, input, output) = found.ok_or("no_capture_codec")?;
    let output_stream = output_stream()?;
    let mut transport = Immediate { codec };
    configure(&mut transport, input, 1, 0x20)?;
    configure(&mut transport, output, 2, 0x40)?;
    Ok(output_stream)
}

/// Capture into both frames the probes will use, then `probes`. How often
/// the first capture's position moved, and whether its source had a signal.
fn probe_capture(
    frames: &Frames,
    probes: impl FnOnce(&mut Io<'_>, &Frames) -> Result<(), &'static str>,
) -> Result<(u32, bool), &'static str> {
    frames.page(READ_TARGET).fill(MARK);
    frames.page(REVOKED).fill(MARK);
    let mut io = Io { frames, wide: true, positions: 0, signal: None };
    if io.read(frames.dma[READ_TARGET])? != 0 { return Err("capture_no_progress"); }
    check_read(frames, READ_TARGET)?;
    let positions = io.positions;
    let signal = io.signal.ok_or("capture_source_missing")?;
    if io.read(frames.dma[REVOKED])? != 0
        || matches!(capture(frames, REVOKED)?, pcm::Capture::Signal(_)) != signal
    {
        return Err("capture_before_revocation");
    }
    probes(&mut io, frames)?;
    Ok((positions, signal))
}

/// `desktop` with the device behind its mixer, then `probes`.
#[cfg(protected_desktop)]
pub(crate) fn serve(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    desktop: impl FnOnce(&mut dyn wolfos_model::audio_service::Backend) -> Result<(), &'static str>,
    probes: impl FnOnce(&mut Io<'_>, &Frames) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let output_stream = open()?;
    *controller_was_enabled = true;
    stream::run(frames, output_stream, desktop)?;
    probe_capture(frames, probes).map(|_| ())
}

#[cfg(not(protected_desktop))]
pub(crate) struct Evidence { positions: u32, output_positions: u32, signal: bool }
#[cfg(not(protected_desktop))]
pub(crate) fn run(
    frames: &Frames,
    controller_was_enabled: &mut bool,
    probes: impl FnOnce(&mut Io<'_>, &Frames) -> Result<(), &'static str>,
) -> Result<Evidence, &'static str> {
    let output_stream = open()?;
    *controller_was_enabled = true;
    // The same BDL is used by only one stopped-at-boundary stream at a time.
    // Output buffers are device-read-only and capture buffers write-only.
    let output_positions = playback(frames, output_stream)?;
    let (positions, signal) = probe_capture(frames, probes)?;
    runtime::prove(frames, output_stream, signal)?;
    stream::prove(frames, output_stream, signal)?;
    #[cfg(feature = "wolfaudio-desktop-smoke")]
    stream::run(frames, output_stream, |device| {
        crate::desktop_session::run_prepared(device, &mut wolfos_model::net_service::NoDevice, None)
    })?;
    Ok(Evidence { positions, output_positions, signal })
}

pub(crate) fn quiesce(function: PciAddress, original: u16) -> bool {
    let stopped = stop_stream(STREAM)
        & output_stream().is_ok_and(stop_stream);
    config_write_u16(function, PCI_COMMAND, (original & !MASTER) | MEMORY | INTX_DISABLED);
    let off = command(function) & MASTER == 0;
    write32(GCTL, 0);
    let reset = wait(|| read32(GCTL) & 1 == 0);
    fence(Ordering::SeqCst);
    config_write_u16(function, PCI_COMMAND, (original & !MASTER) | INTX_DISABLED);
    stopped && off && reset && command(function) & MASTER == 0
}

#[cfg(not(protected_desktop))]
pub(crate) fn report(evidence: &Evidence, enabled: bool, (r, w, rw): (usize, usize, usize)) {
    serial::write_fmt(format_args!(
        "WOLFOS_AUDIO_IOMMU_DRIVER_OK rate=48000 bits=16 channels=2 source={} positions={} validated_frames=6144 output_positions={} mixed_streams=2 gains_q8=192,96 master_q8=224 controller_was_enabled={} mapped={} read_only={r} write_only={w} read_write={rw} faults_during_io=0\n",
        if evidence.signal { "pattern" } else { "silence" }, evidence.positions, evidence.output_positions, u8::from(enabled), FRAMES,
    ));
}
