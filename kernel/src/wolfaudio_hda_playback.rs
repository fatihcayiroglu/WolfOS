//! Isolated QEMU playback proof. This feature is separate from the read-only
//! codec probe and is NOT a production DMA binding. No capture or user memory.

use super::*;
use crate::{pmm, wolfaudio_pcm as pcm};
use core::sync::atomic::{fence, Ordering};

const FRAME_COUNT: usize = 3;
const STREAM_BASE: usize = 0x80;
const STREAM_STRIDE: usize = 0x20;
const WALCLK: usize = 0x30;
const RUN: u16 = 2;
const SRST: u16 = 1;

struct Frames {
    phys: [u64; FRAME_COUNT],
    hhdm: u64,
    count: usize,
}

impl Frames {
    fn allocate(hhdm: u64) -> Result<Self, &'static str> {
        let mut frames = Self { phys: [0; FRAME_COUNT], hhdm, count: 0 };
        while frames.count < FRAME_COUNT {
            let Some(frame) = pmm::allocate_frame() else {
                let _ = frames.release();
                return Err("audio_frame_allocation");
            };
            frames.phys[frames.count] = frame;
            frames.count += 1;
        }
        Ok(frames)
    }

    fn page(&mut self, index: usize) -> &mut [u8; pcm::PAGE_BYTES] {
        assert!(index < self.count);
        // SAFETY: the frame is exclusively leased by this BSP proof,
        // connected through the HHDM, and not exposed to the controller yet
        // (or its bus mastering and reset were proven stopped).
        unsafe { &mut *((self.hhdm + self.phys[index]) as *mut [u8; pcm::PAGE_BYTES]) }
    }

    fn release(mut self) -> bool {
        let mut ok = true;
        for index in 0..self.count {
            self.page(index).fill(0);
            if pmm::free_frame(self.phys[index]).is_err() { ok = false; }
        }
        ok
    }
}

fn write8(at: usize, value: u8) {
    // SAFETY: same exclusive mapped HDA register page as super::write16.
    unsafe { ((SLOT + at as u64) as *mut u8).write_volatile(value) }
}

fn verb(transport: &mut Immediate, node: u8, code: u32) -> Result<u32, &'static str> {
    if transport.codec >= 15 || node >= 128 || code >= (1 << 20) {
        return Err("playback_verb_bounds");
    }
    transport.exchange(u32::from(transport.codec) << 28 | u32::from(node) << 20 | code)
}

fn configure_codec(transport: &mut Immediate, route: Route) -> Result<(), &'static str> {
    // Only the direct, negotiated 48 kHz stereo PCM output route is used.
    // No generic arbitrary verb interface is exposed outside this proof.
    verb(transport, route.converter, 0x20000 | u32::from(pcm::FORMAT))?;
    verb(transport, route.converter, 0x70610)?; // stream tag 1, channel 0.
    verb(transport, route.pin, 0x70740)?;       // output enable, no input bias.
    if verb(transport, route.converter, 0xa0000)? & 0xffff != u32::from(pcm::FORMAT)
        || verb(transport, route.converter, 0xf0600)? & 0xff != 0x10
        || verb(transport, route.pin, 0xf0700)? & 0x40 == 0
    {
        return Err("codec_programming_readback");
    }
    Ok(())
}

fn stream_setup(stream: usize, table: u64) -> Result<(), &'static str> {
    write16(stream, 0);
    if !wait(|| read16(stream) & RUN == 0) { return Err("stream_stop"); }
    write16(stream, SRST);
    if !wait(|| read16(stream) & SRST != 0) { return Err("stream_reset_enter"); }
    write16(stream, 0);
    if !wait(|| read16(stream) & SRST == 0) { return Err("stream_reset_leave"); }
    write8(stream + 3, 0x1c); // W1C: completion, FIFO and descriptor errors.
    write32(stream + 8, pcm::STREAM_BYTES);
    write16(stream + 0x0c, (pcm::BDL_ENTRIES - 1) as u16);
    write16(stream + 0x12, pcm::FORMAT);
    write32(stream + 0x18, table as u32);
    write32(stream + 0x1c, (table >> 32) as u32);
    write8(stream + 2, 0x10); // stream tag 1, no traffic priority or direction.
    if read32(stream + 8) != pcm::STREAM_BYTES
        || read16(stream + 0x0c) != (pcm::BDL_ENTRIES - 1) as u16
        || read16(stream + 0x12) != pcm::FORMAT
        || read32(stream + 0x18) != table as u32
        || read32(stream + 0x1c) != (table >> 32) as u32
        || read8(stream + 2) & 0xf0 != 0x10
    { return Err("stream_configuration_readback"); }
    Ok(())
}


fn play(
    function: PciAddress, decode: u16, stream: usize, transport: &mut Immediate,
    route: Route, frames: &mut Frames, wide: bool,
) -> Result<u32, &'static str> {
    let table = frames.phys[0];
    let data = [frames.phys[1], frames.phys[2]];
    if !pcm::encode_bdl(table, data, wide, frames.page(0)) { return Err("bdl_geometry"); }
    fill_mixed(frames.page(1))?;
    fill_mixed(frames.page(2))?;
    configure_codec(transport, route)?;
    stream_setup(stream, table)?;
    // No CORB/RIRB or position buffer DMA. Only stream BDL+PCM frames.
    if read8(CORBCTL) & 2 != 0 || read8(RIRBCTL) & 2 != 0
        || read32(0x70) & 1 != 0 || command(function) & MASTER != 0
    { return Err("unexpected_dma_before_start"); }
    fence(Ordering::SeqCst);
    config_write_u16(function, 4, decode | MASTER);
    if command(function) & (MASTER | MEMORY) != MASTER | MEMORY { return Err("playback_master"); }
    write16(stream, RUN);
    if !wait(|| read16(stream) & RUN != 0) { return Err("stream_not_running"); }
    // HDA wall clock is 24 MHz. Observe at least 200 ms of actual progress
    // (several complete cyclic buffers), bounded by a finite spin budget.
    let start = read32(WALCLK);
    let mut previous = read32(stream + 4);
    let mut changes = 0u32;
    let mut elapsed = 0;
    for _ in 0..20_000_000 {
        if read8(stream + 3) & 0x18 != 0 { return Err("stream_fifo_or_descriptor_error"); }
        let position = read32(stream + 4);
        if position >= pcm::STREAM_BYTES { return Err("stream_position_outside_ring"); }
        if position != previous {
            changes = changes.saturating_add(1);
            previous = position;
        }
        elapsed = read32(WALCLK).wrapping_sub(start);
        if elapsed >= 4_800_000 { break; }
        core::hint::spin_loop();
    }
    if elapsed < 4_800_000 || changes < 2 { return Err("no_pcm_progress"); }
    Ok(changes)
}

pub(super) fn prove(
    function: PciAddress, decode: u16, hhdm: u64, codec: u8, inventory: hda::Inventory,
) -> Result<(), &'static str> {
    // The fixture is restricted to QEMU's direct output-only codec.
    // No production trust or IOMMU binding is changed.
    let route = inventory.playback.ok_or("no_pcm_playback_route")?;
    if inventory.vendor != 0x1af4_0011 || inventory.capture.is_some()
        || inventory.groups != 1 || inventory.widgets != 2
    { return Err("not_output_only_qemu_fixture"); }
    let caps = read16(0);
    let index = usize::from((caps >> 8) & 0xf);
    let stream = STREAM_BASE + index * STREAM_STRIDE;
    let before = pmm::statistics().allocated_frames;
    let mut frames = Frames::allocate(hhdm)?;
    let outcome = play(function, decode, stream, &mut Immediate { codec }, route, &mut frames, caps & 1 != 0);
    // Stop the stream, turn off bus mastering and reset the entire HDA
    // controller. If quiescence cannot be proven, quarantine the frames
    // instead of releasing them to another owner.
    write16(stream, 0);
    let stopped = wait(|| read16(stream) & RUN == 0);
    config_write_u16(function, 4, decode & !MASTER);
    let master_off = command(function) & MASTER == 0;
    write32(GCTL, 0);
    let reset = wait(|| read32(GCTL) & 1 == 0);
    fence(Ordering::SeqCst);
    if !stopped || !master_off || !reset { return Err("audio_dma_quarantined"); }
    if !frames.release() || pmm::statistics().allocated_frames != before {
        return Err("audio_frames_not_returned");
    }
    let changes = outcome?;
    serial::write_fmt(format_args!(
        "WOLFOS_AUDIO_PLAYBACK_OK rate=48000 bits=16 channels=2 ring_bytes={} positions={} mixed_streams=2 gains_q8=192,96 master_q8=224 frames_returned=3 bus_master=0 isolated=1\n",
        pcm::STREAM_BYTES, changes,
    ));
    Ok(())
}
