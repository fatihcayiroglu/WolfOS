//! Isolated QEMU Intel HDA discovery using only immediate PIO codec verbs.
//! The discovery-only flavor enables no DMA. The separate playback flavor
//! confines stream DMA to an isolated QEMU fixture, never a production bind.

#[cfg(not(wolfaudio_translated))]
use crate::ioapic_probe::{map_device_page, unmap_device_page};
use crate::pci::{self, PciAddress};
use crate::qemu_pci_write::config_write_u16;
use crate::wolfaudio_hda::{self as hda, Reader, Route};
use crate::serial;
#[cfg(not(wolfaudio_translated))]
use limine::memmap::Entry;

const SLOT: u64 = 0x0000_4000_001d_0000;
const CLASS: u32 = 0x04_03_00;
const MASTER: u16 = 1 << 2;
const MEMORY: u16 = 1 << 1;
const INTX_DISABLED: u16 = 1 << 10;
const GCTL: usize = 0x08;
const STATESTS: usize = 0x0e;
const CORBCTL: usize = 0x4c;
const RIRBCTL: usize = 0x5c;
const ICW: usize = 0x60;
const IRR: usize = 0x64;
const ICS: usize = 0x68;
const ICB: u16 = 1;
const IRV: u16 = 2;
const WAIT: usize = 1_000_000;

// SAFETY: the dedicated register page is mapped uncached, supervisor-only
// and NX for this exclusive BSP proof. Offsets below are aligned HDA
// controller registers in the first 4 KiB.
fn read32(at: usize) -> u32 { unsafe { ((SLOT + at as u64) as *const u32).read_volatile() } }
fn write32(at: usize, value: u32) { unsafe { ((SLOT + at as u64) as *mut u32).write_volatile(value) } }
fn read16(at: usize) -> u16 { unsafe { ((SLOT + at as u64) as *const u16).read_volatile() } }
fn write16(at: usize, value: u16) { unsafe { ((SLOT + at as u64) as *mut u16).write_volatile(value) } }
fn read8(at: usize) -> u8 { unsafe { ((SLOT + at as u64) as *const u8).read_volatile() } }

fn wait(mut condition: impl FnMut() -> bool) -> bool {
    for _ in 0..WAIT {
        if condition() { return true; }
        core::hint::spin_loop();
    }
    condition()
}

fn command(function: PciAddress) -> u16 { pci::legacy_read_u32(function, 4) as u16 }

#[cfg(not(wolfaudio_translated))]
fn mmio_bar(function: PciAddress) -> Result<u64, &'static str> {
    let low = pci::legacy_read_u32(function, 0x10);
    let high = match low & 0xf {
        0 => 0,
        4 => pci::legacy_read_u32(function, 0x14),
        _ => return Err("bar_not_nonprefetchable_memory"),
    };
    let address = u64::from(high) << 32 | u64::from(low & !0xf);
    if address == 0 || address & 0xfff != 0 || address >= (1 << 52) {
        return Err("bar_invalid");
    }
    Ok(address)
}

#[cfg(not(wolfaudio_translated))]
fn find() -> Result<Option<PciAddress>, &'static str> {
    let mut found = None;
    for device in 0..32 {
        for function in 0..8 {
            let bdf = PciAddress { bus: 0, device, function };
            let id = pci::legacy_read_u32(bdf, 0);
            if id == u32::MAX || pci::legacy_read_u32(bdf, 8) >> 8 != CLASS { continue; }
            // Only the two documented QEMU Intel HDA models are admitted.
            if !matches!(id, 0x2668_8086 | 0x293e_8086) { return Err("unsupported_controller"); }
            if found.replace(bdf).is_some() { return Err("ambiguous_controller"); }
        }
    }
    Ok(found)
}

struct Immediate { codec: u8 }

impl Immediate {
    fn exchange(&mut self, word: u32) -> Result<u32, &'static str> {
        // The optional immediate path must never overlap CORB/RIRB traffic.
        if read8(CORBCTL) & 2 != 0 || read8(RIRBCTL) & 2 != 0 {
            return Err("command_dma_active");
        }
        if !wait(|| read16(ICS) & ICB == 0) { return Err("command_busy"); }
        write16(ICS, IRV); // W1C: invalidate a previous result before issuing.
        if read16(ICS) & IRV != 0 { return Err("stale_response"); }
        write32(ICW, word);
        write16(ICS, ICB);
        if !wait(|| read16(ICS) & (ICB | IRV) == IRV) { return Err("response_timeout"); }
        let response = read32(IRR);
        write16(ICS, IRV);
        if read16(ICS) & IRV != 0 { return Err("result_not_cleared"); }
        Ok(response)
    }
}

impl Reader for Immediate {
    fn read(&mut self, node: u8, verb: u16, payload: u8) -> Result<u32, &'static str> {
        let word = hda::read_command(self.codec, node, verb, payload).ok_or("verb_refused")?;
        self.exchange(word)
    }
}

#[cfg(feature = "wolfaudio-hda-playback-smoke")]
#[path = "wolfaudio_hda_playback.rs"]
mod playback;

#[cfg(wolfaudio_translated)]
#[path = "wolfaudio_hda_translated.rs"]
pub(crate) mod translated;

// Two distinct synthetic stereo sources exercise per-stream and master gain
// in the actual hardware playback path. The host checks every mixed pair.
#[cfg(any(feature = "wolfaudio-hda-playback-smoke", all(wolfaudio_translated, not(protected_desktop))))]
fn fill_mixed(page: &mut [u8; crate::wolfaudio_pcm::PAGE_BYTES]) -> Result<(), &'static str> {
    use crate::{wolfaudio_mixer as mixer, wolfaudio_pcm as pcm};
    let a = mixer::Gain::new(192).ok_or("mixer_gain")?;
    let b = mixer::Gain::new(96).ok_or("mixer_gain")?;
    let master = mixer::Gain::new(224).ok_or("mixer_master")?;
    for (i, frame) in page.chunks_exact_mut(4).enumerate() {
        let (left, right) = mixer::mix_frame(&[(pcm::sample(i), a), (pcm::sample(i * 3 + 17), b)], master)
            .ok_or("mixer_stream_count")?;
        frame[..2].copy_from_slice(&left.to_le_bytes());
        frame[2..].copy_from_slice(&right.to_le_bytes());
    }
    Ok(())
}


fn route_row(codec: u8, direction: &str, route: Option<Route>) {
    if let Some(route) = route {
        serial::write_fmt(format_args!(
            "WOLFOS_AUDIO_ROUTE codec={codec} direction={direction} group={} converter={} pin={} rate=48000 bits=16 channels=2 started=0\n",
            route.group, route.converter, route.pin,
        ));
    }
}

fn probe(mut on_codec: impl FnMut(u8, hda::Inventory) -> Result<(), &'static str>) -> Result<(u16, usize), &'static str> {
    let caps = read16(0);
    let version = (read8(3), read8(2));
    if version.0 != 1 || caps == u16::MAX { return Err("controller_version"); }
    let output_streams = (caps >> 12) & 0xf;
    let input_streams = (caps >> 8) & 0xf;
    if output_streams == 0 { return Err("no_output_streams"); }
    // Reset the proof controller with DMA already denied by PCI COMMAND.
    write32(GCTL, 0);
    if !wait(|| read32(GCTL) & 1 == 0) { return Err("reset_enter"); }
    write32(GCTL, 1);
    if !wait(|| read32(GCTL) & 1 == 1) { return Err("reset_leave"); }
    // The no-codec fixture also must terminate after a bounded wait.
    let _ = wait(|| read16(STATESTS) & 0x7fff != 0);
    let mask = read16(STATESTS) & 0x7fff;
    #[cfg(any(feature = "wolfaudio-hda-playback-smoke", wolfaudio_translated))]
    if mask.count_ones() != 1 { return Err("stream_needs_single_codec"); }
    if read8(CORBCTL) & 2 != 0 || read8(RIRBCTL) & 2 != 0 {
        return Err("command_dma_active");
    }
    serial::write_fmt(format_args!(
        "WOLFOS_AUDIO_CONTROLLER version={}.{} inputs={input_streams} outputs={output_streams} codecs={mask:#06x} dma=0\n",
        version.0, version.1,
    ));
    let mut codecs = 0usize;
    for codec in 0..15u8 {
        if mask & (1 << codec) == 0 { continue; }
        let mut transport = Immediate { codec };
        let inventory = hda::discover(&mut transport)?;
        if inventory.capture.is_some() && input_streams == 0 { return Err("no_input_streams"); }
        serial::write_fmt(format_args!(
            "WOLFOS_AUDIO_CODEC address={codec} vendor={:#010x} revision={:#010x} groups={} widgets={}\n",
            inventory.vendor, inventory.revision, inventory.groups, inventory.widgets,
        ));
        route_row(codec, "playback", inventory.playback);
        route_row(codec, "capture", inventory.capture);
        codecs += 1;
        on_codec(codec, inventory)?;
    }
    Ok((mask, codecs))
}

#[cfg(not(wolfaudio_translated))]
fn run(hhdm: u64, entries: &[&Entry]) -> Result<(), &'static str> {
    x86_64::instructions::interrupts::disable();
    let Some(function) = find()? else {
        #[cfg(feature = "wolfaudio-hda-playback-smoke")]
        { return Err("playback_controller_required"); }
        #[cfg(not(feature = "wolfaudio-hda-playback-smoke"))]
        {
            serial::write_line("WOLFOS_AUDIO_OK present=0 codecs=0 bus_master=0 dma=0");
            return Ok(());
        }
    };
    let bar = mmio_bar(function)?;
    let original = command(function);
    // Disable bus mastering before mapping. The discovery-only flavor
    // never enables it; the isolated playback callback owns its teardown.
    let disabled = (original & !MASTER) | INTX_DISABLED;
    config_write_u16(function, 4, disabled);
    if command(function) & MASTER != 0 { return Err("bus_master_not_disabled"); }
    let id = pci::legacy_read_u32(function, 0);
    serial::write_fmt(format_args!(
        "WOLFOS_AUDIO_PCI vendor={:#06x} device={:#06x} bar={bar:#x} bus_master=0\n",
        id as u16, (id >> 16) as u16,
    ));
    if !crate::iommu_detect::pat_uc_mapping_supported() { return Err("pat_not_uc"); }
    // SAFETY: the exclusive BSP proof owns the temporary mapping.
    let mut mapper = unsafe { crate::paging::live_mapper(hhdm) }.ok_or("mapper")?;
    map_device_page(&mut mapper, hhdm, entries, SLOT, bar)?;
    config_write_u16(function, 4, disabled | MEMORY);
    if command(function) & (MASTER | MEMORY) != MEMORY {
        config_write_u16(function, 4, disabled);
        let _ = unmap_device_page(&mut mapper, SLOT, bar);
        return Err("memory_decode_or_master");
    }
    let outcome = {
        #[cfg(not(feature = "wolfaudio-hda-playback-smoke"))]
        { probe(|_, _| Ok(())) }
        #[cfg(feature = "wolfaudio-hda-playback-smoke")]
        { probe(|codec, inventory| playback::prove(function, disabled | MEMORY, hhdm, codec, inventory)) }
    };
    // Reset even on discovery/timeout failure. Prove the reset and PCI
    // bus-master-off before declaring success; never re-enable original BME.
    write32(GCTL, 0);
    let reset = wait(|| read32(GCTL) & 1 == 0);
    config_write_u16(function, 4, disabled);
    let off = command(function) & MASTER == 0;
    let unmapped = unmap_device_page(&mut mapper, SLOT, bar);
    if !reset || !off || !unmapped { return Err("teardown"); }
    let (mask, codecs) = outcome?;
    if mask.count_ones() as usize != codecs { return Err("codec_count"); }
    serial::write_fmt(format_args!("WOLFOS_AUDIO_OK present=1 codecs={codecs} bus_master=0 dma=0\n"));
    Ok(())
}

#[cfg(not(wolfaudio_translated))]
pub fn verify(hhdm: u64, entries: &[&Entry]) -> bool {
    match run(hhdm, entries) {
        Ok(()) => true,
        Err(reason) => {
            serial::write_fmt(format_args!("WOLFOS_AUDIO_ERROR reason={reason}\n"));
            false
        }
    }
}
